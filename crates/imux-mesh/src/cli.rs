//! `imux mesh`: a node of the mesh, as an extension of its session
//! (manifest `role = "admin"`: it calls the session's methods for its
//! peers, each call made with the peer's role, so the session refuses
//! what the peer may not do).
//!
//! It provides `mesh.peers` (this node's ID, where it listens, its
//! peers) and `mesh.call {node, method, params}` (a method of another
//! node, with at most the caller's role). `imux mesh id` prints this
//! machine's peer ID, the key made when there is none.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};

#[cfg(unix)]
use crate::door;
use crate::records::Records;
use crate::remote::RunKey;
use crate::trust::Trust;
use crate::{Ask, Audit, Config, Here, Local, Node, config, stored};
use crate::{edit, pki, remote, tree, vault};
use imux_kernel::client::{Session, imux_program};
use imux_kernel::{FromKernel, Role, ToKernel};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

/// A node of the imux mesh: sessions on many machines, over WireGuard
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// The session [default: the one this runs in, else 0]; before or
    /// after the command's name alike
    #[arg(short = 't', long = "target", global = true)]
    session: Option<String>,
    /// The mesh's configuration [default: ~/.config/imux/mesh.toml]
    #[arg(long)]
    config: Option<PathBuf>,
    /// The node's key, in a file [default: the system keychain's]
    #[arg(long)]
    key: Option<PathBuf>,
    /// The imux program [default: beside this one, else imux on PATH]
    #[arg(long, env = "IMUX_BIN")]
    imux: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print this node's peer ID (its key made when there is none), to
    /// put in other nodes' allow lists
    Id,
    /// Open this node's key, sealed to a `YubiKey`: its PIN asked here (not
    /// shown), then a touch; the session's node, locked, starts
    Unlock,
    /// An invitation for another machine's node to be peer NAME here:
    /// prints a code for `imux mesh accept` there (once, for --minutes)
    Invite {
        /// Its name here
        name: String,
        /// What it may do here: viewer, operator, admin, or none
        #[arg(long, default_value = "viewer")]
        role: String,
        /// How long the code works, 1 to 60
        #[arg(long, default_value_t = 15)]
        minutes: u64,
    },
    /// Accept an invitation (imux mesh invite's code): the inviting node
    /// added as a peer here, and this one there
    Accept {
        /// The code
        code: String,
        /// Its name here [default: the one it offers, its host's]
        #[arg(long)]
        name: Option<String>,
        /// What it may do here: viewer, operator, admin, or none
        #[arg(long, default_value = "viewer")]
        role: String,
    },
    /// The same as `imux mesh join CODE`: enroll this node with a fleet CA's issuing node (imux mesh ca
    /// enroll's code): it signs a certificate for this node's key, which
    /// joins the network with it and renews it from there
    Enroll {
        /// The code
        code: String,
    },
    /// The fleet's CA: made, and signing certificates (docs/pki.md)
    Ca {
        #[command(subcommand)]
        what: pki::Ca,
        /// The CA's folder [default: `$XDG_STATE_HOME/imux/mesh/ca`]
        #[arg(long, global = true)]
        dir: Option<PathBuf>,
        #[command(flatten)]
        token: pki::TokenArgs,
    },
    /// A person's keys: made, shown
    Key {
        #[command(subcommand)]
        what: pki::Keys,
        #[command(flatten)]
        token: pki::TokenArgs,
    },
    /// A session certificate for this machine's key, signed by a
    /// person's: their rights here for some hours (docs/pki.md)
    Login {
        #[command(flatten)]
        how: pki::LoginHow,
        #[command(flatten)]
        token: pki::TokenArgs,
    },
    /// Certificates: shown
    Cert {
        #[command(subcommand)]
        what: pki::Certs,
    },
    /// Print the audit log's last lines: every request this machine's
    /// nodes answered, or refused, a JSON line each
    Audit {
        /// How many
        #[arg(short = 'n', long, default_value_t = 100)]
        last: u32,
    },
    /// Print a new private network key (swarm.key): every node of the
    /// network names the same one (`pnet = "PATH"`); keep it secret
    PnetKey,
    /// The mesh's configuration as the session's node takes it (the
    /// store's while it runs, else mesh.toml's): shown, or a file's kept
    /// in the store
    Config {
        #[command(subcommand)]
        what: edit::ConfigWhat,
    },
    /// A peer of the configuration the store keeps: added or changed, or
    /// taken away; the node takes it at once
    Peer {
        #[command(subcommand)]
        what: edit::PeerWhat,
    },
    /// Let a new machine in: prints a code for `imux mesh join CODE` there,
    /// good once. This session's node signs its certificate as it joins
    /// (its `[ca] issue`; the same as `imux mesh ca enroll`)
    Admit(pki::EnrollArgs),
    /// Join a mesh network, by a code (imux mesh admit's) or by hand: its addresses, its private key, its CA and
    /// this node's chain, its peers; secrets read from files, kept in
    /// files of their own (mode 0600), never in the configuration
    Join(edit::JoinArgs),
    /// Leave the mesh network joined: its addresses, key and CA taken
    /// out, its secrets' files deleted
    Leave {
        /// Forget its peers too
        #[arg(long)]
        forget_peers: bool,
    },
    /// Connect stdin and stdout to a pane's stream on another node:
    /// `output` (what its program writes), `events`, or `input` (an
    /// operator's: stdin typed into it)
    Stream {
        /// The node: a peer's name in mesh.toml
        node: String,
        /// The stream
        #[arg(default_value = "output", value_parser = ["output", "events", "input", "gate"])]
        kind: String,
        /// The pane, by number [default: the focused one]
        #[arg(short = 'p', long)]
        pane: Option<u64>,
    },
    /// Connect stdin and stdout to a channel on another node: a stream of
    /// its own, JSON lines both ways (`{"topic": …, "data": …}`): what is
    /// published there under the topics comes out; each line in is
    /// published there, as far as that node lets this one publish
    Channel {
        /// The node: a peer's name in mesh.toml
        node: String,
        /// The topics (`crew.*`)
        #[arg(required = true)]
        topics: Vec<String>,
    },
    /// Run a command on another node, as ssh runs one: in a pane of its
    /// own there, its output here, its exit code this one's
    Run {
        /// The node: a peer's name in mesh.toml
        node: String,
        /// Stdin to it too, the terminal raw meanwhile (`-T`: `-t` is
        /// the session, as everywhere)
        #[arg(short = 'T', long)]
        tty: bool,
        /// The folder to run it in, there
        #[arg(long)]
        cwd: Option<String>,
        /// The command
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Forward a port here to a service on another node, as `ssh -L`
    /// does: `db1:5432` (the node's own localhost), `db1:10.0.0.5:5432`.
    /// Each connection made here goes to the node, which connects to the
    /// service where its `[forward]` lets it; until Ctrl+C. With -R, the
    /// other way, as `ssh -R`: the node listens on the port, where its
    /// `[forward] listen` lets it, and each connection to it reaches
    /// localhost:LOCAL here
    Forward {
        /// NODE:PORT, NODE:HOST:PORT or NODE:unix:PATH (with -R: where
        /// the node listens)
        to: String,
        /// The port or socket here [default: the service's port, with -R
        /// the node's]
        local: Option<String>,
        /// The address to listen on here [default: 127.0.0.1]
        #[arg(long)]
        bind: Option<String>,
        /// A port on the node reaching a service here (`ssh -R`)
        #[arg(short = 'R', long)]
        reverse: bool,
    },
    /// A SOCKS5 proxy into the mesh, for a program that takes one (a
    /// browser, curl): `web1.mesh:8080` is port 8080 on the node web1, its
    /// own localhost, where its `[forward]` lets it; until Ctrl+C. Give the
    /// program `socks5h://`, so names come here and not to DNS
    Proxy {
        /// The port or socket here
        #[arg(default_value = "1080")]
        local: String,
        /// The address to listen on here [default: 127.0.0.1]
        #[arg(long)]
        bind: Option<String>,
        /// Every address but NODE.mesh through this node (without it they
        /// are refused)
        #[arg(long, value_name = "NODE")]
        via: Option<String>,
    },
    /// Copy files to or from another node, as scp does: one side
    /// `NODE:PATH` (a peer's name in mesh.toml), the other here. Only the
    /// chunks the receiving side lacks are sent
    Cp {
        /// What to copy: a file or folder here, or `NODE:PATH`
        from: String,
        /// Where to: a folder takes it inside, else it is the new name
        to: String,
        /// Replace a file there with other content
        #[arg(short, long)]
        force: bool,
        /// Another node to take chunks from too, when pulling: each node
        /// a share of each large file, at once (it answers from files it
        /// has sent or taken, in folders it shares)
        #[arg(long = "from", value_name = "NODE")]
        also: Vec<String>,
    },
}

/// Where the node's key is kept: sealed in the store and the state folder
/// (`vault`).
fn key_place(cli: &Cli) -> Result<vault::Place, String> {
    Ok(vault::Place {
        imux: imux_program(cli.imux.clone()),
        session: cli.session.clone(),
        dir: config::state_dir()
            .ok_or_else(|| "neither XDG_STATE_HOME nor HOME is set".to_owned())?,
        pin: None,
        // The session's node starts with no one to ask.
        ask: cli.command.is_some(),
        keychain: crate::keychain::here(),
    })
}

/// The node's key: the file `--key` names, as it is (made there when
/// there is none, and said, so a path mistyped is seen); else the one
/// kept sealed (`vault`).
fn node_key(cli: &Cli) -> Result<crate::identity::Keypair, String> {
    if cli.key.is_none()
        && let Some(at) = crate::tokenkey::Where::read(&key_place(cli)?.dir)?
    {
        return Err(format!(
            "{} ({}, slot {}): it runs with a key made at each start, {}: imux mesh unlock",
            crate::tokenkey::ON_TOKEN,
            at.pkcs11.display(),
            at.slot,
            vault::LOCKED
        ));
    }
    match &cli.key {
        Some(file) => {
            let made = !file.exists();
            let key = config::key(file)?;
            if made {
                imux_kernel::complain!("imux mesh: a new key made at {}", file.display());
            }
            Ok(key)
        }
        None => key_place(cli)?.node_key(),
    }
}

/// `imux mesh unlock`, `imux mesh invite` and `imux mesh accept`.
fn invitations(cli: &Cli) -> Result<(), String> {
    match &cli.command {
        Some(Command::Unlock) => {
            println!("{}", unlock_node(cli)?);
            Ok(())
        }
        Some(Command::Invite {
            name,
            role,
            minutes,
        }) => {
            let imux = imux_program(cli.imux.clone());
            let params = json!({ "name": name, "role": role, "minutes": minutes });
            let made = stored::call_waiting(
                &imux,
                cli.session.as_deref(),
                "mesh.invite",
                &params,
                edit::CHANGE_WAIT,
            )?;
            imux_kernel::complain!(
                "imux mesh: on the other machine, within {} minutes: imux mesh accept CODE",
                made["minutes"]
            );
            println!("{}", made["code"].as_str().unwrap_or_default());
            Ok(())
        }
        Some(Command::Accept { code, name, role }) => {
            println!("{}", accept(cli, code, name.as_deref(), role)?);
            Ok(())
        }
        Some(
            Command::Admit(whom)
            | Command::Ca {
                what: pki::Ca::Enroll(whom),
                ..
            },
        ) => {
            let pki::EnrollArgs {
                name,
                role,
                tags,
                count,
                hours,
            } = whom;
            let imux = imux_program(cli.imux.clone());
            let params =
                json!({ "name": name, "role": role, "tags": tags, "count": count, "hours": hours });
            let made = stored::call_waiting(
                &imux,
                cli.session.as_deref(),
                "mesh.enrollment",
                &params,
                edit::CHANGE_WAIT,
            )?;
            imux_kernel::complain!(
                "imux mesh: on each server, within {} hours: imux mesh join CODE",
                made["hours"]
            );
            for code in made["codes"].as_array().into_iter().flatten() {
                println!(
                    "{}\t{}",
                    code["name"].as_str().unwrap_or_default(),
                    code["code"].as_str().unwrap_or_default()
                );
            }
            Ok(())
        }
        Some(
            Command::Enroll { code }
            | Command::Join(edit::JoinArgs {
                code: Some(code), ..
            }),
        ) => {
            println!("{}", enroll(cli, code)?);
            Ok(())
        }
        _ => Ok(()),
    }
}

/// This machine's name, as an invitation offers it to the other end.
fn host_name() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "inviter".to_owned())
}

/// A code of node `from` is for another machine than `me`.
fn not_its_own(from: &crate::identity::PeerId, me: &crate::identity::PeerId) -> Result<(), String> {
    if from == me {
        return Err("this node made that code: use it on the other machine".to_owned());
    }
    Ok(())
}

/// Whether an invitation `from` that node may be accepted by this one,
/// `me`, to be peer `name` here: refused before it is spent, and this
/// node added there.
fn may_accept(
    from: &crate::identity::PeerId,
    me: &crate::identity::PeerId,
    name: &str,
) -> Result<(), String> {
    not_its_own(from, me)?;
    config::good_name(name).map_err(|why| format!("{why}: --name another"))?;
    if let Some(records) = Records::here()
        && records.trust()?.revoked.contains(from)
    {
        return Err(crate::node::REVOKED_KEY.to_owned());
    }
    Ok(())
}

/// `imux mesh accept CODE`: this node's ID, key and addresses told to
/// the inviting node as the invitation's throwaway key, which checks them
/// and adds this node as its peer; then, the invitation taken, the
/// inviting node added as a peer here (with `role`). Nothing is added
/// before: a code expired, used, mistyped or forged leaves no peer.
fn accept(cli: &Cli, code: &str, name: Option<&str>, role: &str) -> Result<Value, String> {
    let code = crate::invite::Code::decode(code)?;
    // What would be refused here is, before the invitation is spent.
    if role != "none" {
        role.parse::<Role>()?;
    }
    let key = node_key(cli)?;
    let imux = imux_program(cli.imux.clone());
    let session = cli.session.clone();
    let name = name.unwrap_or(&code.name).to_owned();
    // Where this node listens: the inviting node calls it there.
    let here = stored::call(&imux, session.as_deref(), "mesh.peers", &json!({}))?;
    // The key signing is the session's node's own: else the inviting node
    // would add a node that is not this one.
    if here["id"].as_str() != Some(key.public().to_peer_id().to_string().as_str()) {
        return Err(format!(
            "this key ({}) is not the session's node's ({}): --key or --target another's?",
            key.public().to_peer_id(),
            here["id"].as_str().unwrap_or("none")
        ));
    }
    may_accept(&code.from, &key.public().to_peer_id(), &name)?;
    // A name another peer has here is never taken over (its tags and
    // channels would go to the new node): --name another.
    let taken = here["peers"].as_array().into_iter().flatten().any(|peer| {
        peer["peer"].as_str() == Some(name.as_str())
            && peer["id"].as_str() != Some(code.from.to_string().as_str())
    });
    if taken {
        return Err(format!(
            "{name} is another peer's name here: --name another"
        ));
    }
    // Those kept, not one a certificate alone lets in: that one is taken
    // under the name given.
    let kept = stored::call(&imux, session.as_deref(), "mesh.config", &json!({}))?;
    let other = kept["config"]["peer"]
        .as_object()
        .into_iter()
        .flatten()
        .find(|(other, peer)| {
            **other != name && peer["id"].as_str() == Some(code.from.to_string().as_str())
        });
    if let Some((other, _)) = other {
        return Err(format!(
            "that node is a peer here already, {other}: --name {other}, or imux mesh peer rm {other} first"
        ));
    }
    let addrs: Vec<String> = here["listening"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let throwaway = code.key()?;
    let params =
        crate::invite::accepted(&key, &code.from, &throwaway.public().to_peer_id(), &addrs)?;
    // A node of the throwaway key's own, knowing the inviting node alone.
    let dir = config::state_dir().ok_or("neither XDG_STATE_HOME nor HOME is set")?;
    let path = dir.join(format!("invite-{}.toml", std::process::id()));
    let mut peer = toml::Table::new();
    peer.insert("id".to_owned(), code.from.to_string().into());
    peer.insert("role".to_owned(), "none".into());
    peer.insert(
        "addr".to_owned(),
        toml::Value::Array(code.addrs.iter().map(|addr| addr.clone().into()).collect()),
    );
    let mut peers = toml::Table::new();
    peers.insert("inviter".to_owned(), toml::Value::Table(peer));
    let mut file = toml::Table::new();
    // A private network's node answers none without its key, one invited
    // no more than another.
    if let Some(pnet) = kept["config"]["pnet"].as_str() {
        file.insert("pnet".to_owned(), pnet.into());
    }
    file.insert("peer".to_owned(), toml::Value::Table(peers));
    config::write_private(&path, file.to_string().as_bytes())
        .map_err(|err| format!("{}: {err}", path.display()))?;
    let reach = remote::Reach {
        key: RunKey::Node(throwaway),
        path: path.clone(),
        door: false,
        named: false,
        keyed: false,
        session: session.clone(),
        imux: imux.clone(),
    };
    let answer = remote::invited(reach, "inviter", params);
    let _ = std::fs::remove_file(&path);
    let answer = answer?;
    let added =
        json!({ "name": name, "id": code.from.to_string(), "role": role, "addr": code.addrs });
    // A change, waited for as one (a store call, a reload, a retrust):
    // the invitation is spent there, so a slow answer is not a failure.
    stored::call_waiting(
        &imux,
        session.as_deref(),
        "mesh.peer",
        &added,
        edit::CHANGE_WAIT,
    )?;
    Ok(json!({
        "name": name,
        "id": code.from.to_string(),
        "role": role,
        "you": answer["name"],
    }))
}

/// `imux mesh leave`: the network left.
fn leave(cli: &Cli, forget_peers: bool) -> Result<(), String> {
    let imux = imux_program(cli.imux.clone());
    let params = json!({ "forget_peers": forget_peers });
    println!(
        "{}",
        stored::call_waiting(
            &imux,
            cli.session.as_deref(),
            "mesh.leave",
            &params,
            edit::CHANGE_WAIT
        )?
    );
    Ok(())
}

/// `imux mesh enroll CODE`: this node's ID and key, signed, sent to the
/// issuing node as the code's throwaway key; the chain it answers with
/// joined (the root, the chain, the issuer to renew from, the issuer as a
/// bootstrap node).
fn enroll(cli: &Cli, code: &str) -> Result<Value, String> {
    let code = crate::enroll::Code::decode(code)?;
    let key = node_key(cli)?;
    not_its_own(&code.from, &key.public().to_peer_id())?;
    let imux = imux_program(cli.imux.clone());
    let session = cli.session.clone();
    // Before the code is used, which it is once: a session to join.
    stored::call(&imux, session.as_deref(), "mesh.config", &json!({}))?;
    // Its node, when it runs one, is of the key the certificate is for.
    let here = stored::call(&imux, session.as_deref(), "mesh.peers", &json!({}))?;
    let id = here["id"].as_str().unwrap_or_default();
    if id.is_empty()
        && let Some(off) = here["off"].as_str().filter(|off| !off.is_empty())
    {
        return Err(format!("the session's node: {off}"));
    }
    if !id.is_empty() && id != key.public().to_peer_id().to_string() {
        return Err(format!(
            "this key ({}) is not the session's node's ({id}): restart the node if its key changed \
             (imux mesh stop; imux mesh start), or --key or --target another's?",
            key.public().to_peer_id(),
        ));
    }
    let throwaway = crate::invite::throwaway(code.seed)?;
    let params = crate::invite::accepted_under(
        crate::invite::ENROLLED,
        &key,
        &code.from,
        &throwaway.public().to_peer_id(),
        &[],
    )?;
    // A node of the throwaway key's own, knowing the issuer alone.
    let dir = config::state_dir().ok_or("neither XDG_STATE_HOME nor HOME is set")?;
    let path = dir.join(format!("enroll-{}.toml", std::process::id()));
    let mut peer = toml::Table::new();
    peer.insert("id".to_owned(), code.from.to_string().into());
    peer.insert("role".to_owned(), "none".into());
    peer.insert(
        "addr".to_owned(),
        toml::Value::Array(code.addrs.iter().map(|addr| addr.clone().into()).collect()),
    );
    let mut peers = toml::Table::new();
    peers.insert("issuer".to_owned(), toml::Value::Table(peer));
    let mut file = toml::Table::new();
    file.insert("peer".to_owned(), toml::Value::Table(peers));
    config::write_private(&path, file.to_string().as_bytes())
        .map_err(|err| format!("{}: {err}", path.display()))?;
    let reach = remote::Reach {
        key: RunKey::Node(throwaway),
        path: path.clone(),
        door: false,
        named: false,
        keyed: false,
        session: session.clone(),
        imux: imux.clone(),
    };
    let answer = remote::enrolled(reach, "issuer", params);
    let _ = std::fs::remove_file(&path);
    let answer = answer?;
    let chain = answer["chain"].as_str().ok_or("the issuer sent no chain")?;
    let issuer = code.from.to_string();
    let bootstrap: Vec<String> = code
        .addrs
        .iter()
        .map(|addr| format!("{addr}/p2p/{issuer}"))
        .chain(code.bootstrap)
        .collect();
    let joined = json!({
        "ca_root": code.root,
        "chain": chain,
        "issuer": issuer,
        "bootstrap": bootstrap,
        "relays": code.relays,
        "pnet_key": answer["pnet_key"],
    });
    let said = stored::call_waiting(
        &imux,
        session.as_deref(),
        "mesh.join",
        &joined,
        edit::CHANGE_WAIT,
    )
    .map_err(|why| {
        // The code is used: what it gave is kept, to join with later.
        let kept = dir.join(format!("enrolled-{}.json", std::process::id()));
        match config::write_private(&kept, joined.to_string().as_bytes()) {
            Ok(()) => format!(
                "{why}\nThe code is used, and what it gave kept. Once that is put right: \
                 imux call mesh.join - < {file}; then delete the file",
                file = kept.display()
            ),
            Err(err) => format!("{why} (and {}: {err})", kept.display()),
        }
    })?;
    let body = crate::cert::chain_from_text(chain)?
        .first()
        .ok_or("an empty chain")?
        .body()?;
    Ok(json!({
        "name": body.name,
        "tags": body.tags,
        "role": body.role,
        "issuer": issuer,
        "joined": said,
    }))
}

/// `imux mesh unlock`: the PIN asked here, given to the session's node,
/// which opens its key (a touch) and starts.
fn unlock_node(cli: &Cli) -> Result<Value, String> {
    let imux = imux_program(cli.imux.clone());
    let place = key_place(cli)?;
    let pin = if place.unlock()?.is_some() || crate::tokenkey::Where::read(&place.dir)?.is_some() {
        let pin = std::env::var("IMUX_PKCS11_PIN")
            .ok()
            .or_else(vault::ask_pin)
            .ok_or("the YubiKey's PIN: asked on a terminal, or IMUX_PKCS11_PIN")?;
        imux_kernel::complain!("imux mesh: touch the YubiKey when it blinks");
        Some(pin)
    } else {
        // Asked here first, where the person can unlock it: the node
        // then finds it open.
        place.node_key()?;
        None
    };
    stored::call_waiting(
        &imux,
        cli.session.as_deref(),
        "mesh.unlock",
        &json!({ "pin": pin }),
        std::time::Duration::from_secs(60),
    )
}

/// `imux mesh key list|export|import|seal`.
fn node_keys(cli: &Cli, what: &pki::Keys, token: &pki::TokenArgs) -> Result<String, String> {
    let place = key_place(cli)?;
    match what {
        pki::Keys::List => Ok(place.list().to_string()),
        pki::Keys::Export { file } => {
            let key = node_key(cli)?;
            let bytes = key.to_protobuf_encoding().map_err(|err| err.to_string())?;
            imux_kernel::dirs::private_file(file, imux_kernel::dirs::Private::New)
                .and_then(|mut out| std::io::Write::write_all(&mut out, &bytes))
                .map_err(|err| format!("{}: {err}", file.display()))?;
            Ok(json!({ "file": file.display().to_string(), "id": key.public().to_peer_id().to_string() })
                .to_string())
        }
        pki::Keys::Import { file } => {
            // Refused as a rotation is: the token's is the one used, and
            // the key taken in would never be.
            if cli.key.is_none() && crate::tokenkey::Where::read(&place.dir)?.is_some() {
                node_key(cli)?;
            }
            let key = match file {
                Some(file) => config::existing_key(file)?,
                None => place.next()?,
            };
            let was = put_node_key(cli, &place, &key)?;
            if file.is_none() {
                place.drop_next()?;
            }
            Ok(json!({
                "id": key.public().to_peer_id().to_string(),
                "was": was,
                "restart": "the node takes it at its next start: imux mesh stop; imux mesh start",
            })
            .to_string())
        }
        pki::Keys::Rotate { status } => rotate(cli, &place, *status).map(|said| said.to_string()),
        pki::Keys::Seal { named } => {
            let slot = token.slot_for(named.as_deref().unwrap_or("9d")).slot;
            if named.as_ref().is_some_and(|named| *named != slot) {
                return Err(format!(
                    "which slot: {}?",
                    [named.as_deref().unwrap_or_default(), &slot].join(" or ")
                ));
            }
            let module = token
                .pkcs11
                .as_ref()
                .ok_or("the YubiKey's module: --pkcs11 (libykcs11.so)")?;
            let key = node_key(cli)?;
            let unlock = vault::Unlock::token(module, &slot)?;
            // Sealed and opened again (a touch) before the unlock is
            // written and the open file goes.
            place.take_in(&unlock, &key)?;
            unlock.write(&place.dir.join(vault::UNLOCK))?;
            Ok(json!({
                "id": key.public().to_peer_id().to_string(),
                "yubikey": unlock.said(),
            })
            .to_string())
        }
        _ => Ok(String::new()),
    }
}

/// `imux mesh key …`: the node's own keys here; a person's in `pki`.
fn key_command(cli: &Cli, what: &pki::Keys, token: &pki::TokenArgs) -> Result<String, String> {
    match what {
        pki::Keys::Token { off } => key_on_token(cli, *off, &token.slot_for(crate::tokenkey::SLOT)),
        pki::Keys::List
        | pki::Keys::Export { .. }
        | pki::Keys::Import { .. }
        | pki::Keys::Rotate { .. }
        | pki::Keys::Seal { .. } => node_keys(cli, what, &token.slot_for(pki::PERSON_SLOT)),
        _ => pki::keys(what, &token.slot_for(pki::PERSON_SLOT)),
    }
}

/// `imux mesh key token`: the node's own key kept on the token `token`
/// names (its mark in the state folder), its key printed for the CA to
/// sign; with `off`, the mark taken away.
fn key_on_token(cli: &Cli, off: bool, token: &pki::TokenArgs) -> Result<String, String> {
    let dir = key_place(cli)?.dir;
    if off {
        let path = dir.join(crate::tokenkey::MARK);
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(
                json!({ "token": false, "restart": "imux mesh stop; imux mesh start" }).to_string(),
            ),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Ok(json!({ "token": false }).to_string())
            }
            Err(err) => Err(format!("{}: {err}", path.display())),
        };
    }
    let at = crate::tokenkey::Where {
        pkcs11: token
            .pkcs11
            .clone()
            .ok_or("the YubiKey's module: --pkcs11 (libykcs11.so)")?,
        slot: token.slot.clone(),
    };
    // Read before it is marked: a slot with no key never is.
    let public = at.public()?;
    at.write(&dir)?;
    Ok(json!({
        "key": crate::cert::key_to_text(&public),
        "slot": at.slot,
        "next": "imux mesh ca sign node NAME --key KEY, the chain in [ca] chain; then imux mesh unlock",
    })
    .to_string())
}

/// `key` made this node's, in place of the one it had (sealed to the
/// `YubiKey` when one is set up): the ID it had, when there was one.
fn put_key(place: &vault::Place, key: &crate::identity::Keypair) -> Result<Option<String>, String> {
    // The key it had, read as it is (never made, no PIN asked): the
    // open file's, else the keychain's or the store's sealed one (its
    // ID is kept beside it).
    let open = place.dir.join(vault::NODE_PLAIN);
    let was = config::existing_key(&open)
        .ok()
        .map(|was| was.public().to_peer_id().to_string())
        .or_else(|| place.kept_id().ok().flatten().map(|id| id.to_string()))
        .or_else(|| place.sealed_id());
    // The new key kept first; the old one goes only as it is
    // replaced (take_in removes the open file once the sealed copy
    // opens, keep the keychain's), so a failure on the
    // way (a PIN, a touch, a disk full) leaves the old key there.
    match place.unlock()? {
        Some(unlock) => place.take_in(&unlock, key)?,
        None if place.dir.join(vault::NODE_SEALED).exists() => {
            return Err(format!(
                "{}: a key sealed to a YubiKey is here, and no YubiKey is set up for it: remove it, or set the YubiKey up again (key seal)",
                place.dir.join(vault::NODE_SEALED).display()
            ));
        }
        None => place.keep(key)?,
    }
    Ok(was)
}

/// Puts `key` where the node takes its key: the file `--key` names,
/// written whole, else kept sealed or open ([`put_key`]). The ID of the
/// key it had, when known.
fn put_node_key(
    cli: &Cli,
    place: &vault::Place,
    key: &crate::identity::Keypair,
) -> Result<Option<String>, String> {
    let Some(file) = &cli.key else {
        return put_key(place, key);
    };
    let was = config::existing_key(file)
        .ok()
        .map(|was| was.public().to_peer_id().to_string());
    let bytes = key.to_protobuf_encoding().map_err(|err| err.to_string())?;
    imux_kernel::dirs::write_whole(file, &bytes)
        .map_err(|err| format!("{}: {err}", file.display()))?;
    Ok(was)
}

/// Where a rotation's new key waits when `--key` names the node's file:
/// beside it.
fn next_key_file(file: &std::path::Path) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(".next");
    file.with_file_name(name)
}

/// A rotation's new key kept until it is in place, where the node's own
/// is: how it is imported from there.
fn keep_next(
    cli: &Cli,
    place: &vault::Place,
    key: &crate::identity::Keypair,
) -> Result<String, String> {
    let Some(file) = &cli.key else {
        place.keep_next(key)?;
        return Ok("imux mesh key import".to_owned());
    };
    let next = next_key_file(file);
    let bytes = key.to_protobuf_encoding().map_err(|err| err.to_string())?;
    imux_kernel::dirs::write_whole(&next, &bytes)
        .map_err(|err| format!("{}: {err}", next.display()))?;
    Ok(format!("imux mesh key import {}", next.display()))
}

/// The key [`keep_next`] kept, no longer waiting.
fn drop_next(cli: &Cli, place: &vault::Place) {
    let dropped = match &cli.key {
        Some(file) => std::fs::remove_file(next_key_file(file)).map_err(|err| err.to_string()),
        None => place.drop_next(),
    };
    if let Err(err) = dropped {
        imux_kernel::complain!("imux mesh: the rotation's key, kept until now: {err}");
    }
}

/// How long `key rotate` waits for the peers' answers.
const ROTATE_WAIT: Duration = Duration::from_secs(40);

/// `imux mesh key rotate`: a new key made, handed over by the session's
/// node (running) to its peers, then put in place; the node goes on
/// with the old key until it restarts, handing over to each peer as it
/// connects. Handed over first: a node that cannot (not running, on
/// another key) leaves the key as it was. The new key is kept on disk
/// before any peer is told of it, so it is never lost once they are
/// (put in place failing: imported from there). With `status`, only how
/// far the handover under way has got.
fn rotate(cli: &Cli, place: &vault::Place, status: bool) -> Result<Value, String> {
    let imux = imux_program(cli.imux.clone());
    let session = cli.session.as_deref();
    let under_way = stored::call(&imux, session, "mesh.rotate", &json!({}));
    if status {
        return under_way;
    }
    match under_way {
        Ok(said) => {
            return Err(format!(
                "a handover to {} is under way: restart the node to finish it (imux mesh stop; imux mesh start), --status for who has it",
                said["new"].as_str().unwrap_or("?")
            ));
        }
        Err(err) if err.contains("no handover under way") => {}
        Err(err) => return Err(format!("the session's node: {err}")),
    }
    let old = node_key(cli)?;
    let new = crate::identity::Keypair::generate_ed25519();
    let at_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let text = crate::handover::make(&old, &new, at_s)?;
    let import = keep_next(cli, place, &new)?;
    let handed = stored::call_waiting(
        &imux,
        session,
        "mesh.rotate",
        &json!({ "text": text }),
        edit::CHANGE_WAIT,
    );
    if let Err(err) = handed {
        // Refused, or not answered in time: the node says which. The new
        // key goes only when no peer can have been told of it.
        let id = new.public().to_peer_id().to_string();
        let asked =
            stored::call_waiting(&imux, session, "mesh.rotate", &json!({}), edit::CHANGE_WAIT);
        match asked {
            Ok(said) if said["new"] == id.as_str() => {}
            Ok(_) => {
                drop_next(cli, place);
                return Err(err);
            }
            Err(why) if why.contains("no handover under way") => {
                drop_next(cli, place);
                return Err(err);
            }
            Err(_) => {
                return Err(format!(
                    "{err}; the peers may have been handed {id}, so its key is kept: {import}"
                ));
            }
        }
    }
    if let Err(err) = put_node_key(cli, place, &new) {
        return Err(format!(
            "the peers are handed {id}, but it was not put in place: {err}; it is kept: {import}",
            id = new.public().to_peer_id(),
        ));
    }
    drop_next(cli, place);
    // The peers' answers, a while: those not reached have it as they
    // connect, until the node restarts.
    let deadline = Instant::now() + ROTATE_WAIT;
    let mut said = json!({ "new": new.public().to_peer_id().to_string(), "waiting": null });
    loop {
        // The new key is in place: a session slow to answer is asked
        // again, never a failure.
        if let Ok(now) = stored::call(&imux, session, "mesh.rotate", &json!({})) {
            said = now;
        }
        let told = said["waiting"].as_array().is_some_and(Vec::is_empty);
        if told || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    said["was"] = old.public().to_peer_id().to_string().into();
    said["restart"] =
        "the node runs the old key until it restarts (imux mesh stop; imux mesh start): restart it once its peers took the handover (--status); a peer that did not knows it no more".into();
    Ok(said)
}

/// A `mesh.call` answered: its number, the answer.
type Answered = (u64, Result<Value, String>);

/// The session's side: its calls served, the node's calls made.
struct Extension {
    session: Session,
    /// The node, when the mesh is configured.
    node: Option<mpsc::Sender<Ask>>,
    /// Why it is off, when it is.
    off: String,
    id: String,
    runtime: tokio::runtime::Runtime,
    answers: (std_mpsc::Sender<Answered>, std_mpsc::Receiver<Answered>),
    /// When each peer last typed into each pane: told of once, and again
    /// only after [`TYPED_QUIET`].
    typed: HashMap<(String, Option<u64>), Instant>,
    /// The configuration's place, read again by `mesh.reload`.
    path: PathBuf,
    /// This session's events sent to the mesh.
    share: Vec<String>,
    /// The imux program, for the tree's pane.
    imux: PathBuf,
    /// The tree (`:mesh`), when it is open.
    tree: Option<tree::Tree>,
    /// The fleet-wide events each node sent, for the tree.
    events: tree::Events,
    /// Nodes' panes, as they answer, for the tree.
    fetched: (std_mpsc::Sender<Fetched>, std_mpsc::Receiver<Fetched>),
    /// Peers' calls sent to the session and not yet answered, by id: the
    /// method, where its answer goes, when it was sent. Answered as their
    /// replies come, so one slow method holds up no other call.
    asked: HashMap<u64, (String, oneshot::Sender<crate::Answer>, Instant)>,
    /// The channels kept open to peers, by peer: one each, started for
    /// every peer the configuration names channels of, at the start and
    /// at each reload; each ends when its peer has none.
    kept: HashMap<String, tokio::task::JoinHandle<()>>,
    /// This machine's key: the node is started with it, at the start or
    /// when a configuration first comes (the store's, `mesh.reload`).
    /// None while it is locked: sealed to a `YubiKey`, no PIN given yet.
    key: Option<crate::identity::Keypair>,
    /// Where that key is kept sealed (none: a file `--key` named, as it
    /// is): sealed into the store as the store comes up.
    keys: Option<vault::Place>,
    /// Its own key on a token (`tokenkey`): the token, and the session
    /// certificate signed at unlocking for the key it runs with.
    token: Option<(crate::tokenkey::NodeToken, crate::cert::Cert)>,
    /// What the node tells the session goes here.
    to_session: mpsc::Sender<Local>,
    /// Whether imux store keeps the mesh's records: its configuration,
    /// revocations, audit trail, peers' state and door. The files keep
    /// the configuration, revocations and audit trail all the same, so
    /// they are never older than the store.
    stored: bool,
    /// The configuration taken, as the store keeps it (mesh.toml's own
    /// fields, as JSON).
    configured: Option<Value>,
    /// The state folder's revocations' files as last looked at (when
    /// changed, size), and when ([`Extension::watch_trust`]).
    trust_seen: Option<crate::records::Seen>,
    trust_looked: Instant,
    /// Until when the revocations are left, a read or a write of them
    /// having failed.
    trust_rests: Option<Instant>,
    /// Why they could not be read, last: said once.
    trust_failed: Option<String>,
    /// Revocations the node holds that could not be kept yet.
    trust_owed: Option<Trust>,
    /// The configuration's copy in this machine's records, as looked at
    /// last ([`Self::watch_config`]), and how many looks at it are left
    /// until it is what the node has.
    config_seen: Option<(Value, u8)>,
    /// Where the machine's shell commands reach the node, while it runs.
    #[cfg(unix)]
    door: Option<door::Door>,
    /// Set when it is asked to end (SIGTERM): it ends at its next turn
    /// ([`Extension::end`]).
    asked_to_end: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// How giving the node the revocations went.
#[derive(Debug, PartialEq, Eq)]
enum Given {
    /// It has them (or there is no node to give them).
    Taken,
    /// Its queue full: to be given them again.
    Busy,
    /// They could not be read, or the node stopped: why.
    Failed(String),
}

/// `trust` given to `node`, without waiting.
fn give(node: &mpsc::Sender<Ask>, trust: Trust) -> Given {
    match node.try_send(Ask::Trust { trust }) {
        Ok(()) => Given::Taken,
        Err(mpsc::error::TrySendError::Full(_)) => Given::Busy,
        Err(mpsc::error::TrySendError::Closed(_)) => Given::Failed("the node stopped".to_owned()),
    }
}

/// A node's panes, as it answered: for the tree.
type Fetched = (String, Result<Value, String>);

/// How long a peer types nothing into a pane before its typing there is
/// told of again.
const TYPED_QUIET: Duration = Duration::from_mins(5);
/// How many looks a configuration kept on this machine is given to be the
/// node's.
const CONFIG_LOOKS: u8 = 30;
/// Said when the node's queue has no room for what is asked of it.
const BUSY: &str = "the node is busy or stopped";
/// How often this machine's revocations and configuration are looked at
/// for another session's.
const TRUST_LOOK: Duration = Duration::from_secs(1);

/// How long after they could not be read, or kept, the revocations are
/// tried again.
const TRUST_AGAIN: Duration = Duration::from_secs(10);

/// The topics the node acts on itself (a peer revoked, a revocation
/// list): told by its admin's methods alone.
const NODES_TOPICS: [&str; 2] = ["revoke", "revocations"];

/// Whether `mesh.publish` may tell topic `topic`: what the node acts on
/// itself is told by the admin's own methods, never published as an
/// operator's event.
fn publishable(topic: &str) -> Result<(), String> {
    if NODES_TOPICS.contains(&topic) {
        return Err(format!(
            "mesh.publish: {topic} is the node's own (mesh.revoke, mesh.revocations)"
        ));
    }
    Ok(())
}

/// The methods it provides, and the role each needs of its caller.
const METHODS: [(&str, Role); 21] = [
    ("mesh.unlock", Role::Admin),
    ("mesh.invite", Role::Admin),
    ("mesh.enrollment", Role::Admin),
    ("mesh.config", Role::Operator),
    ("mesh.configure", Role::Admin),
    ("mesh.peer", Role::Admin),
    ("mesh.join", Role::Admin),
    ("mesh.leave", Role::Admin),
    ("mesh.revocations", Role::Admin),
    ("command.mesh", Role::Viewer),
    ("command.cp", Role::Operator),
    ("command.forward", Role::Operator),
    ("command.proxy", Role::Operator),
    ("mesh.peers", Role::Viewer),
    ("mesh.transfers", Role::Operator),
    ("mesh.call", Role::Viewer),
    ("mesh.publish", Role::Operator),
    ("mesh.say", Role::Operator),
    ("mesh.revoke", Role::Admin),
    ("mesh.rotate", Role::Admin),
    ("mesh.reload", Role::Admin),
];

/// The session's topics it hears for itself, shared or not.
const HEARD: [&str; 4] = [
    "pane.closed",
    "pane.key",
    "store.ready",
    "store.mesh.changed",
];

/// `path`, a leading `~` the home folder.
fn at_home(path: String) -> Result<String, String> {
    if !path.starts_with('~') {
        return Ok(path);
    }
    imux_kernel::dirs::expand_home(&path)
        .map(|at| at.display().to_string())
        .ok_or_else(|| format!("{path}: no home folder"))
}

/// The commands it gives the `:` line, and what each says of itself.
const COMMANDS: [(&str, &str); 4] = [
    ("mesh", "the mesh as a tree: its nodes, their panes"),
    (
        "cp",
        "FROM TO: files to or from a node (NODE:PATH), in a pane of its own",
    ),
    (
        "forward",
        "NODE:[HOST:]PORT [LOCAL]: a port here reaching a node's service, while its pane is open",
    ),
    (
        "proxy",
        "[PORT] [--via NODE]: a SOCKS5 proxy into the mesh, while its pane is open",
    ),
];

impl Extension {
    /// Asks the node, and waits for its answer.
    fn ask<T>(&self, make: impl FnOnce(oneshot::Sender<T>) -> Ask) -> Result<T, String> {
        let Some(node) = &self.node else {
            return Err(format!("the mesh is off: {}", self.off));
        };
        let (reply, answer) = oneshot::channel();
        node.try_send(make(reply)).map_err(|_| BUSY.to_owned())?;
        self.runtime
            .block_on(answer)
            .map_err(|_| "the node stopped".to_owned())
    }

    /// `:cp`, `:forward` and `:proxy ARGS`: `imux mesh NAME ARGS` in a
    /// pane of its own, in the folder of the pane it was typed in, held
    /// when it ends (to read). A copy's progress is that pane's bar and
    /// the progress list's; a forward or a proxy lasts as long as its
    /// pane: closing it stops it.
    fn in_a_pane(&mut self, name: &str, params: &Value) -> Result<Value, String> {
        let (fewest, usage) = match name {
            "cp" => (2, "cp FROM TO: one of them NODE:PATH"),
            "proxy" => (0, "proxy [PORT] [--via NODE] [--bind ADDRESS]"),
            _ => (1, "forward NODE:[HOST:]PORT [LOCAL] [--bind ADDRESS]"),
        };
        // The words after the name, as the command line gives them (one
        // text), or listed.
        let words: Vec<String> = match &params["args"] {
            Value::String(line) => imux_kernel::params::split_line(line),
            Value::Array(words) => words
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        };
        if words.len() < fewest {
            return Err(usage.to_owned());
        }
        // No shell reads them: the home folder's `~` is read here.
        let words = if name == "cp" {
            words.into_iter().map(at_home).collect::<Result<_, _>>()?
        } else {
            words
        };
        let title = [&[name.to_owned()], &words[..]].concat().join(" ");
        // No session named: the pane's own is found whatever its name is by
        // the time it is brought back.
        let mut command = vec![
            self.imux.display().to_string(),
            "mesh".to_owned(),
            name.to_owned(),
        ];
        command.extend(words);
        let mut asked = json!({ "command": command, "name": title, "hold": true });
        if let Some(cwd) = params["cwd"].as_str() {
            asked["cwd"] = cwd.into();
        }
        let opened = self.session.call("pane.open", asked)?;
        Ok(json!({ "pane": opened["pane"] }))
    }

    /// `:mesh`: the tree, opened (or focused) and drawn.
    fn show_tree(&mut self) -> Result<(), String> {
        if let Some(tree) = &self.tree {
            let pane = tree.pane;
            return self
                .session
                .call("pane.focus", json!({ "pane": pane }))
                .map(|_| ());
        }
        let opened = self.session.call(
            "pane.open",
            json!({ "kind": "feed", "name": "mesh", "owned": true }),
        )?;
        let pane = opened["pane"]
            .as_u64()
            .ok_or("pane.open answered no pane")?;
        self.tree = Some(tree::Tree::new(&self.imux, &self.session.name, pane)?);
        self.draw_tree()
    }

    /// The tree drawn again, at its pane's size.
    fn draw_tree(&mut self) -> Result<(), String> {
        let Some(pane) = self.tree.as_ref().map(|tree| tree.pane) else {
            return Ok(());
        };
        let peers = self
            .ask(|reply| Ask::Peers { reply })
            .unwrap_or_else(|_| json!({ "id": null, "peers": [] }));
        let listed = self.session.call("pane.list", json!({}))?;
        let status = listed
            .as_array()
            .and_then(|panes| panes.iter().find(|listed| listed["pane"] == pane))
            .map(|listed| listed["status"].clone())
            .unwrap_or_default();
        let size =
            |key: &str, or: u64| usize::try_from(status[key].as_u64().unwrap_or(or)).unwrap_or(80);
        let (rows, cols) = (size("rows", 24), size("cols", 80));
        if !self.events.seeded() {
            // The store's, if one runs: what came before the tree opened.
            let kept = self
                .session
                .call(
                    "store.events",
                    json!({ "topic": "mesh.event.", "limit": 500 }),
                )
                .unwrap_or(Value::Null);
            self.events.seed(&kept);
        }
        match &mut self.tree {
            Some(tree) => tree.draw(&peers, &self.events, rows, cols),
            None => Ok(()),
        }
    }

    /// Asks `node` for its panes, for the tree.
    fn fetch(&self, node: String) {
        let Some(asks) = self.node.clone() else {
            return;
        };
        let fetched = self.fetched.0.clone();
        self.runtime.spawn(async move {
            let (reply, answer) = oneshot::channel();
            let ask = Ask::Call {
                node: node.clone(),
                method: "pane.list".to_owned(),
                params: json!({}),
                // A look: among the peer's reads there.
                role: Some(Role::Viewer),
                reply,
            };
            let result = match asks.send(ask).await {
                Ok(()) => answer
                    .await
                    .unwrap_or_else(|_| Err("the node stopped".to_owned())),
                Err(_) => Err("the node stopped".to_owned()),
            };
            let _ = fetched.send((node, result));
        });
    }

    /// The tree drawn again; one that cannot be (its pane closed, its
    /// feed gone) let go. The tree is a view: never the node's end.
    fn redraw_tree(&mut self) {
        if self.draw_tree().is_err() {
            self.tree = None;
        }
    }

    /// A key pressed in the tree's pane: what it asks refused or failing
    /// is said there, never the node's end.
    fn tree_key(&mut self, key: &str) {
        let Some(action) = self.tree.as_mut().and_then(|tree| tree.key(key)) else {
            return;
        };
        match action {
            tree::Action::Draw => {}
            tree::Action::Fetch(node) => self.fetch(node),
            tree::Action::Again => {
                for node in self
                    .tree
                    .as_ref()
                    .map(tree::Tree::open_nodes)
                    .unwrap_or_default()
                {
                    self.fetch(node);
                }
            }
            tree::Action::Watch(node, pane) => {
                // Handed to the session to run: a path, not this
                // process's /proc/self/exe.
                let mut command = crate::command(&["stream", &node]);
                command.extend(["-p".to_owned(), pane.to_string()]);
                if let Err(err) = self.session.call(
                    "pane.open",
                    json!({
                        "command": command,
                        "name": format!("{node}:{pane}"),
                    }),
                ) {
                    let _ = self.session.call(
                        "notice.send",
                        json!({ "level": "error", "text": format!("{node}:{pane}: {err}") }),
                    );
                }
            }
            tree::Action::Close => {
                if let Some(tree) = self.tree.take() {
                    let _ = self
                        .session
                        .call("pane.close", json!({ "pane": tree.pane }));
                }
                return;
            }
        }
        self.redraw_tree();
    }

    /// `config` with the network key an older imux left in a file moved
    /// to the keychain, and kept so; as it was when it cannot be.
    fn network_key_moved(&mut self, config: Value) -> Value {
        let Some(records) = Records::here() else {
            return config;
        };
        let moved = crate::join::moved(&config, records.dir()).and_then(|moved| {
            let Some((now, file)) = moved else {
                return Ok(None);
            };
            if let Err(why) = self.keep(&now) {
                // Left for a store that may keep the configuration yet.
                if !imux_kernel::client::unanswered(&why) {
                    crate::join::forget(
                        &crate::join::replaced(Some(&now), &config, &records),
                        &records,
                    );
                }
                return Err(why);
            }
            let aside = vault::put_aside(&file)?;
            imux_kernel::complain!(
                "imux mesh: the network's key is in the system keychain now; the old file is {}, delete it once the mesh runs",
                aside.display()
            );
            Ok(Some(now))
        });
        match moved {
            Ok(now) => now.unwrap_or(config),
            Err(why) => {
                imux_kernel::complain!("imux mesh: the network's key stays in its file: {why}");
                config
            }
        }
    }

    /// The configuration taken (the store's, else mesh.toml's: one the
    /// store has none of is kept there from now) and the node started
    /// with it; off, saying why, when there is none.
    fn begin(&mut self) -> Result<(), String> {
        if self.key.is_none() {
            let on_token = self.keys.as_ref().is_some_and(|place| {
                matches!(crate::tokenkey::Where::read(&place.dir), Ok(Some(_)))
            });
            let sealed = self
                .keys
                .as_ref()
                .is_some_and(|place| !matches!(place.unlock(), Ok(None)));
            let off = match (on_token, sealed) {
                (true, _) => "locked: its key is on a YubiKey; imux mesh unlock (its PIN, a touch)",
                (_, true) => {
                    "locked: its key is sealed to a YubiKey; imux mesh unlock (its PIN, a touch)"
                }
                _ => "locked: its key is in the system keychain, which is locked; imux mesh unlock",
            };
            off.clone_into(&mut self.off);
            return Ok(());
        }
        let configured = match self.configured() {
            // mesh.toml and the store both changed while apart: off until
            // the person says which to keep.
            Err(why) if stored::both_changed(&why) => {
                imux_kernel::complain!("imux mesh: {why}");
                self.off = why;
                return Ok(());
            }
            configured => configured?,
        };
        let configured = configured.map(|value| self.network_key_moved(value));
        self.configured.clone_from(&configured);
        let Some(value) = configured else {
            self.off = format!(
                "no configuration: none in the store, no {}",
                self.path.display()
            );
            return Ok(());
        };
        let config = Config::from_value(&value)?;
        let trust = self.trust()?;
        self.start(config, trust)
    }

    /// mesh.toml's configuration, read as written.
    fn file_config(&self) -> Result<Option<Value>, String> {
        stored::file_config(&self.path)
    }

    /// The store's configuration `value` copied into this machine's records,
    /// for when no store answers ([`stored::fallback`]).
    fn keep_copy(&self, value: &Value) -> Result<(), String> {
        let records = Records::here().ok_or("no state folder")?;
        stored::keep_copy(value, &self.path, &records)
    }

    /// The configuration: the store's while it runs (mesh.toml's kept
    /// there when it has none, or when it was changed while no store
    /// answered: [`stored::settle`]), else mesh.toml's. Which it was is
    /// [`Extension::stored`]. The store's is copied into this machine's
    /// records too: what a node takes when no store answers is never older than
    /// the store (a peer taken away there stays away), nor the store's
    /// than what was changed while it was away. When both changed, neither
    /// is taken: refused.
    fn configured(&mut self) -> Result<Option<Value>, String> {
        match self.session.call("store.mesh.config", json!({})) {
            Ok(answer) => {
                self.stored = true;
                if answer["config"].is_object() {
                    let records = Records::here();
                    let settled = stored::settle(&answer["config"], &self.path, records.as_ref())
                        .inspect_err(|_| self.stored = false)?;
                    let value = match settled {
                        stored::Settled::Store(value) => {
                            if let Err(err) = self.keep_copy(&value) {
                                imux_kernel::complain!(
                                    "imux mesh: the store's configuration not copied: {err}"
                                );
                            }
                            value
                        }
                        stored::Settled::Files(value) => {
                            Config::from_value(&value)
                                .map_err(|err| format!("{}: {err}", self.path.display()))?;
                            let records = records.ok_or("no state folder")?;
                            let (session, path) = (&mut self.session, &self.path);
                            stored::keep_stored(&value, path, &records, |value| {
                                session
                                    .call("store.mesh.configure", json!({ "config": value }))
                                    .map(drop)
                            })?;
                            imux_kernel::complain!(
                                "imux mesh: {} was changed while no store answered: kept in the store, in place of its older one",
                                self.path.display()
                            );
                            value
                        }
                    };
                    return Ok(Some(value));
                }
                let value = self.file_config()?;
                if let Some(value) = &value {
                    self.session
                        .call("store.mesh.configure", json!({ "config": value }))?;
                    imux_kernel::complain!(
                        "imux mesh: {} kept in the store: the store's is the configuration from now (imux mesh config, imux mesh peer)",
                        self.path.display()
                    );
                }
                Ok(value)
            }
            Err(err) if stored::absent(&err) => {
                self.stored = false;
                stored::fallback(&self.path, Records::here().as_ref())
            }
            Err(err) => Err(err),
        }
    }

    /// The revocations held: this machine's ([`Records`]), and the
    /// store's while it runs, joined, and kept in both: never fewer, in
    /// either.
    fn trust(&mut self) -> Result<Trust, String> {
        let records = Records::here();
        let mut trust = match &records {
            Some(records) => records.trust()?,
            None => Trust::default(),
        };
        if self.stored {
            match self.session.call("store.mesh.trust", json!({})) {
                Ok(kept) => {
                    let kept = Trust::from_value(&kept)?;
                    let had = kept.clone();
                    trust.join(kept);
                    if trust != had {
                        self.session.call("store.mesh.trusted", trust.to_value())?;
                    }
                }
                // Stopped since: this machine's alone, as with none.
                Err(err) if stored::absent(&err) => self.stored = false,
                Err(err) => return Err(err),
            }
        }
        match records {
            Some(records) => records.join(&trust),
            None => Ok(trust),
        }
    }

    /// The revocations the node holds now, kept: with this machine's
    /// records always (joined to what they have), and in the store while
    /// it runs.
    fn keep_trust(&mut self, mut trust: Trust) {
        let first = self.trust_owed.is_none();
        if let Some(owed) = self.trust_owed.take() {
            trust.join(owed);
        }
        let mut not = None;
        match Records::here() {
            Some(records) => not = records.join(&trust).err(),
            None => {
                imux_kernel::complain!("imux mesh: no state folder: the revocations are not kept");
            }
        }
        if self.stored {
            match self.session.call("store.mesh.trusted", trust.to_value()) {
                Ok(_) => {}
                Err(err) if stored::absent(&err) => self.stored = false,
                Err(err) => not = Some(format!("the store: {err}")),
            }
        }
        // Not kept, they would be forgotten as the node ends: the person
        // told, and they are kept as soon as they can be.
        if let Some(why) = not {
            if first {
                imux_kernel::complain!("imux mesh: the revocations are not kept yet: {why}");
                let text = format!(
                    "mesh: revoked, but not kept yet, tried again until it is (it holds till the mesh stops): {why}"
                );
                let about = json!({ "text": text, "level": "warn" });
                let _ = self.session.call("notice.send", about);
            }
            self.trust_owed = Some(trust);
        }
    }

    /// The revocations read again (this machine's, and the store's
    /// while it runs) and given to the node: what another session's node
    /// revoked since, taken (it only ever adds). Nothing when it is off.
    fn retrust(&mut self) -> Result<(), String> {
        match self.give_trust() {
            Given::Taken => Ok(()),
            Given::Busy => Err("the node is busy".to_owned()),
            Given::Failed(err) => Err(err),
        }
    }

    /// [`Self::retrust`], how it went said apart: a node too busy to
    /// take them now is to be given them again.
    fn give_trust(&mut self) -> Given {
        let Some(node) = self.node.clone() else {
            return Given::Taken;
        };
        match self.trust() {
            Ok(trust) => give(&node, trust),
            // The store's not known: this machine's are given all the same.
            Err(err) => {
                if let Some(Ok(trust)) = Records::here().map(|records| records.trust()) {
                    let _ = give(&node, trust);
                }
                Given::Failed(err)
            }
        }
    }

    /// Every [`TRUST_LOOK`], while the node runs: when this machine's
    /// records changed (another session's node revoked a peer, or
    /// took a list), the node takes them.
    fn watch_trust(&mut self) {
        if self.node.is_none() || self.trust_looked.elapsed() < TRUST_LOOK {
            return;
        }
        self.trust_looked = Instant::now();
        let Some(records) = Records::here() else {
            return;
        };
        self.watch_config(&records);
        if self.trust_rests.is_some_and(|until| Instant::now() < until) {
            return;
        }
        self.trust_rests = None;
        if let Some(owed) = self.trust_owed.take() {
            self.trust_owed = Some(Trust::default());
            self.keep_trust(owed);
            if self.trust_owed.is_some() {
                self.trust_rests = Some(Instant::now() + TRUST_AGAIN);
            }
        }
        let now = match records.seen() {
            Ok(now) => now,
            Err(err) => {
                imux_kernel::complain!("imux mesh: the revocations read again: {err}");
                return;
            }
        };
        if self.trust_seen.as_ref() == Some(&now) {
            return;
        }
        // Seen once the node took them: one busy now is given them at the
        // next look, and what could not be read is read again in a while,
        // or a revocation would wait for the next change.
        match self.give_trust() {
            Given::Taken => {
                self.trust_seen = Some(now);
                self.trust_failed = None;
            }
            Given::Busy => {}
            Given::Failed(err) => {
                if self.trust_failed.as_ref() != Some(&err) {
                    imux_kernel::complain!("imux mesh: the revocations read again: {err}");
                }
                self.trust_failed = Some(err);
                self.trust_rests = Some(Instant::now() + TRUST_AGAIN);
            }
        }
    }

    /// With each look at the revocations: when the configuration kept on
    /// this machine is another (a peer taken away or its role lowered in
    /// another session, whose store tells that session alone), the node
    /// takes it.
    fn watch_config(&mut self, records: &Records) {
        let copy = match records.copy() {
            Ok(Some(copy)) => json!([copy["config"], copy["changed"]]),
            Ok(None) => return,
            Err(err) => {
                imux_kernel::complain!("imux mesh: the configuration read again: {err}");
                return;
            }
        };
        let left = match &self.config_seen {
            Some((seen, left)) if *seen == copy => *left,
            _ => CONFIG_LOOKS,
        };
        if left == 0 {
            return;
        }
        let taken = self.configured().and_then(|now| {
            if now.is_some() && now != self.configured {
                self.reload().map(drop)
            } else {
                Ok(())
            }
        });
        if let (Err(err), CONFIG_LOOKS) = (&taken, left) {
            imux_kernel::complain!("imux mesh: the configuration read again: {err}");
        }
        // Looked at again until the node has it: the copy is written before
        // the store, which may have answered with the one before. Not for
        // ever: another folder's mesh.toml is never what the copy says.
        let left = if copy[1].is_null() && self.configured.as_ref() == Some(&copy[0]) {
            0
        } else if taken.is_err_and(|err| err == BUSY) {
            left
        } else {
            left - 1
        };
        self.config_seen = Some((copy, left));
    }

    /// The store told of a change of the mesh's access
    /// (`store.mesh.changed`), whoever made it (an admin's call straight
    /// to the store as much as this node's own): the revocations given to
    /// the node, or the configuration taken (and copied) when it is not
    /// the one taken already.
    fn store_changed(&mut self, data: &Value) -> Result<(), String> {
        if data["what"] == "trust" {
            return self.retrust();
        }
        let answer = self.session.call("store.mesh.config", json!({}))?;
        if Some(&answer["config"]) == self.configured.as_ref() {
            return Ok(());
        }
        self.reload().map(drop)
    }

    /// `mesh.peer {name, id?, role?, addr?, tags?}` (added or changed) or
    /// `{name, rm: true}` (taken away): made here, on the configuration as
    /// it is kept now, one change at a time (never two commands each
    /// sending back a whole configuration, one losing the other's
    /// change); kept and taken as [`Extension::configure`] does.
    fn peer(&mut self, params: &Value) -> Result<Value, String> {
        let mut value = self.configured()?.unwrap_or_else(|| json!({}));
        // Its key revoked: kept, it would be let in never, nothing said.
        if let Some(id) = imux_kernel::params::text(params, "id")?
            && let Ok(id) = id.parse()
            && self.trust()?.revoked.contains(&id)
        {
            return Err(crate::node::REVOKED_KEY.to_owned());
        }
        if let Some(id) = imux_kernel::params::text(params, "id")?
            && json!(self.id) == json!(id)
        {
            return Err(crate::node::OWN_KEY.to_owned());
        }
        edit::change_peer(&mut value, params)?;
        Config::from_value(&value)?;
        self.keep(&value)?;
        self.reload()
    }

    /// The store come up (`store.ready`): the mesh's records moved to
    /// it (the configuration, when it has none; the revocations, joined;
    /// its peers' state), the files from then a fallback; the node
    /// started, when the store gives it its first configuration. Done
    /// whenever it comes, each step as good done twice: a store killed
    /// and started again was never seen to go.
    fn store_ready(&mut self) -> Result<(), String> {
        let configured = self.configured()?;
        if !self.stored {
            return Ok(());
        }
        // The node's key sealed while no store ran: its copy given to
        // the store now (no touch: it stays sealed).
        if let Some(keys) = &self.keys
            && let Some(key) = &self.key
            && let Err(err) = keys.give_store(key)
        {
            imux_kernel::complain!("imux mesh: its sealed key given to the store: {err}");
        }
        if self.node.is_some() {
            self.retrust()?;
            self.tell_door(true);
            if configured != self.configured {
                self.reload()?;
            }
            // Its peers as they are now: a store come up (again) forgot
            // what this session's node said of them before.
            if let Ok(peers) = self.ask(|reply| Ask::Peers { reply }) {
                for peer in peers["peers"].as_array().into_iter().flatten() {
                    let state = json!({
                        "name": peer["peer"],
                        "id": peer["id"],
                        "connected": peer["connected"],
                        "at_ms": crate::node::now_ms(),
                    });
                    let _ = self.session.publish("mesh.peer", state);
                }
            }
        } else if configured.is_some() {
            self.begin()?;
        }
        Ok(())
    }

    /// The node started with `config`, holding `trust`: its door opened,
    /// its channels kept.
    fn start(&mut self, config: Config, trust: Trust) -> Result<(), String> {
        let key = self.key.clone().ok_or("locked: imux mesh unlock")?;
        let share = config.share.clone();
        if !share.is_empty() {
            self.session.send(&ToKernel::Subscribe {
                topics: share.clone(),
            })?;
        }
        self.share = share;
        let audit = match Records::here() {
            Some(records) => Audit::of(&records)?,
            None => Audit::open(None)?,
        };
        let here = Here {
            session: self.session.name.clone(),
            imux: Some(self.imux.clone()),
            trust,
            token: self.token.clone(),
        };
        let started = self.runtime.block_on(Node::start(
            config,
            key,
            here,
            self.to_session.clone(),
            audit,
        ))?;
        for addr in &started.listening {
            imux_kernel::complain!("imux mesh: {} listening on {addr}", self.id);
        }
        // The machine's shell commands reach the mesh through this node,
        // while it runs.
        #[cfg(unix)]
        match door::Door::open(
            &self.runtime,
            &self.session.name,
            started.asks.clone(),
            self.id.clone(),
            self.token.is_some(),
            &self.path,
        ) {
            Ok(door) => self.door = Some(door),
            Err(err) => imux_kernel::complain!("imux mesh: no door: {err}"),
        }
        self.node = Some(started.asks);
        self.off.clear();
        self.tell_door(true);
        if let Err(err) = self.keep_channels() {
            imux_kernel::complain!("imux mesh: the channels kept: {err}");
        }
        Ok(())
    }

    /// The store told where the door is (`open`), or that it is gone.
    #[cfg_attr(
        not(unix),
        expect(clippy::unused_self, reason = "doors are only on unix")
    )]
    fn tell_door(&mut self, open: bool) {
        #[cfg(unix)]
        if self.stored
            && let Some(door) = &self.door
        {
            let told = json!({
                "path": door.path().display().to_string(),
                "id": self.id,
                "open": open,
            });
            if let Err(err) = self.session.call("store.mesh.door", told) {
                imux_kernel::complain!("imux mesh: the store did not keep the door: {err}");
            }
        }
        #[cfg(not(unix))]
        let _ = open;
    }

    /// `mesh.config`: the configuration taken, where it is kept, as
    /// mesh.toml's text too.
    fn config(&self) -> Result<Value, String> {
        let text = self.configured.as_ref().map(Config::toml_of).transpose()?;
        // None taken because the file does not read: said, not "none".
        let unread = self
            .configured
            .is_none()
            .then(|| stored::file_config(&self.path).err())
            .flatten();
        Ok(json!({
            "unread": unread,
            "config": self.configured,
            "toml": text,
            "kept": if self.stored { "store".to_owned() } else { self.path.display().to_string() },
        }))
    }

    /// `mesh.configure {config | toml}`: a configuration checked, kept in
    /// the store, and taken (`mesh.reload`). Without a store, mesh.toml is
    /// the configuration: edited as a file.
    fn configure(&mut self, params: &Value) -> Result<Value, String> {
        let value = match (
            params.get("config"),
            imux_kernel::params::text(params, "toml")?,
        ) {
            (Some(config), None) if config.is_object() => config.clone(),
            (None, Some(text)) => Config::value_of(&text)?,
            _ => return Err("mesh.configure takes {config} (as JSON) or {toml}".to_owned()),
        };
        Config::from_value(&value)?;
        self.keep(&value)?;
        self.reload()
    }

    /// `mesh.join {bootstrap?, relays?, listen?, mdns?, pnet_key?, ca_root?,
    /// ca_most?, chain?, peers?}`: a network joined ([`crate::join`]): its
    /// key in the keychain, its chain with the records, the configuration kept and
    /// taken. What it answers names no secret.
    fn join(&mut self, params: &Value) -> Result<Value, String> {
        let join = crate::join::Join::from_params(params)?;
        let records = Records::here().ok_or("no state folder for the network's secrets")?;
        let before = self.configured()?;
        let joined = crate::join::join(before.clone(), &join, &records)?;
        let kept = Config::from_value(&joined.config).and_then(|_| self.keep(&joined.config));
        if let Err(why) = kept {
            // A store late, or gone as it answered, may keep the configuration yet: the secrets
            // it names are left for it.
            if imux_kernel::client::unanswered(&why) {
                return Err(format!(
                    "{why}: the network may be joined yet (imux mesh status); if not, join it again"
                ));
            }
            crate::join::forget(&joined.written, &records);
            return Err(why);
        }
        // The secrets this join replaced: its configuration's, no longer
        // named (never another session's).
        crate::join::forget(
            &crate::join::replaced(before.as_ref(), &joined.config, &records),
            &records,
        );
        let taken = self.restart()?;
        Ok(json!({ "network": joined.said, "node": taken }))
    }

    /// `mesh.leave {forget_peers?}`: the network left: its addresses, key
    /// and CA taken out of the configuration (its peers too, when asked),
    /// its secrets deleted.
    fn leave(&mut self, params: &Value) -> Result<Value, String> {
        let forget = imux_kernel::params::flag(params, "forget_peers")?;
        let current = self
            .configured()?
            .ok_or("no network to leave: the mesh has no configuration")?;
        let records = Records::here().ok_or("no state folder")?;
        let (config, secrets) = crate::join::leave(current, forget, &records);
        Config::from_value(&config)?;
        self.keep(&config)?;
        crate::join::forget(&secrets, &records);
        let taken = self.restart()?;
        Ok(json!({ "left": true, "secrets_deleted": secrets.len(), "node": taken }))
    }

    /// The node started again on the configuration kept: what a join or a
    /// leave changes (where it listens, its key, its CA) a reload takes
    /// only at a restart. A node not running is started.
    fn restart(&mut self) -> Result<Value, String> {
        if let Some(node) = self.node.take() {
            self.tell_door(false);
            #[cfg(unix)]
            {
                self.door = None;
            }
            // The channels kept to the old node end with it: the new one
            // keeps its own.
            for (_, kept) in self.kept.drain() {
                kept.abort();
            }
            let (reply, stopped) = oneshot::channel();
            let asked = self.runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(5), node.send(Ask::Stop { reply })).await
            });
            if matches!(asked, Ok(Ok(()))) {
                let _ = self.runtime.block_on(async {
                    tokio::time::timeout(Duration::from_secs(5), stopped).await
                });
            }
        }
        // Its sockets may take some seconds to be let go (QUIC's endpoint
        // closes after its connections, a relay's not answering among
        // them): its addresses asked again.
        let mut tries = 0;
        loop {
            match self.reload() {
                Err(why) if tries < 40 && why.contains("in use") => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(why) => {
                    self.off = format!("restarting failed: {why}");
                    return Err(format!(
                        "the configuration is kept, but the node did not start again: {why}"
                    ));
                }
                Ok(taken) => return Ok(taken),
            }
        }
    }

    /// Keeps configuration `value`: in the store when one answers (asked
    /// each time: one come up since is used), its copy in the records
    /// first and put back when the store does not take it
    /// ([`stored::keep_stored`]); else as mesh.toml.
    fn keep(&mut self, value: &Value) -> Result<(), String> {
        let Some(records) = Records::here() else {
            return self.keep_file(value);
        };
        let (session, path) = (&mut self.session, &self.path);
        let kept = stored::keep_stored(value, path, &records, |value| {
            session
                .call("store.mesh.configure", json!({ "config": value }))
                .map(drop)
        });
        match kept {
            Ok(()) => {
                self.stored = true;
                Ok(())
            }
            Err(err) if stored::absent(&err) => {
                self.stored = false;
                self.keep_file(value)?;
                // The session whose store holds it takes the file's.
                if let Err(err) = stored::tell_changed(&records) {
                    imux_kernel::complain!("imux mesh: the other sessions are not told: {err}");
                }
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    /// Configuration `value` written as mesh.toml, over what the file
    /// says: its comments and order kept ([`Config::toml_over`]).
    fn keep_file(&self, value: &Value) -> Result<(), String> {
        // Checked before the file is touched: a value that makes no
        // mesh.toml leaves it as it is.
        Config::toml_of(value)?;
        // The person's file: where a link points (their folder as they
        // made it, linked or 0755: it is read from there as it is), its
        // mode kept; its folder made when missing.
        imux_kernel::dirs::edit_theirs(&self.path, |was| Config::toml_over(was, value).ok())
            .map(drop)
            .map_err(|err| format!("{}: {err}", self.path.display()))
    }

    /// `mesh.reload`: the configuration read again (the store's, else
    /// mesh.toml's); the topics shared follow it. The node started, when
    /// it was off.
    /// `mesh.invite {name, role?, minutes?}`: an invitation for a node to
    /// be peer `name` here with `role` (a viewer unless said), for
    /// `minutes` (15 unless said): its code, for `imux mesh accept` there.
    fn invite(&mut self, params: &Value) -> Result<Value, String> {
        let usage = "mesh.invite takes {name, role?, minutes?}";
        let name = imux_kernel::params::text(params, "name")?.ok_or(usage)?;
        let role =
            imux_kernel::params::text(params, "role")?.unwrap_or_else(|| "viewer".to_owned());
        if role != "none" {
            role.parse::<Role>()?;
        }
        let minutes = imux_kernel::params::count(params, "minutes")?.unwrap_or(15);
        let made = self.ask(|reply| Ask::Invite {
            name: name.clone(),
            role: role.clone(),
            minutes,
            reply,
        })?;
        if let Some(err) = made["error"].as_str() {
            return Err(err.to_owned());
        }
        let seed: Vec<u8> = made["seed"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .filter_map(|byte| u8::try_from(byte).ok())
            .collect();
        let code = crate::invite::Code {
            from: made["from"]
                .as_str()
                .and_then(|id| id.parse().ok())
                .ok_or("the node's ID")?,
            addrs: made["addrs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            seed: <[u8; 32]>::try_from(seed.as_slice()).map_err(|_| "the invitation's seed")?,
            name: host_name(),
        };
        Ok(json!({
            "code": code.encode(),
            "name": name,
            "role": role,
            "minutes": made["minutes"],
        }))
    }

    /// `mesh.enrollment {name, role?, tags?, count?, hours?}`: enrollment
    /// codes from this node, as `[ca] issue` lets it: one for node
    /// `name`, or `name-1`…`name-N` for `count`.
    fn enrollment(&mut self, params: &Value) -> Result<Value, String> {
        let usage = "mesh.enrollment takes {name, role?, tags?, count?, hours?}";
        let name = imux_kernel::params::text(params, "name")?.ok_or(usage)?;
        let role =
            imux_kernel::params::text(params, "role")?.unwrap_or_else(|| "viewer".to_owned());
        if role != "none" {
            role.parse::<Role>()?;
        }
        let tags = imux_kernel::params::words(params, "tags")?;
        let count = params["count"].as_u64();
        let hours = params["hours"].as_u64().unwrap_or(crate::enroll::HOURS);
        let names: Vec<String> = match count {
            None => vec![name],
            Some(count) => (1..=count.clamp(1, 1000))
                .map(|at| format!("{name}-{at}"))
                .collect(),
        };
        names.iter().try_for_each(|name| config::good_name(name))?;
        let grants = names
            .into_iter()
            .map(|name| crate::enroll::Grant {
                name,
                tags: tags.clone(),
                role: role.clone(),
            })
            .collect();
        let made = self.ask(|reply| Ask::Enroll {
            grants,
            hours,
            reply,
        })?;
        if let Some(err) = made["error"].as_str() {
            return Err(err.to_owned());
        }
        let from: crate::identity::PeerId = made["from"]
            .as_str()
            .and_then(|id| id.parse().ok())
            .ok_or("the node's ID")?;
        let addrs: Vec<String> = made["addrs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let root = made["root"].as_str().ok_or("the root's key")?.to_owned();
        let mut codes = Vec::new();
        let network = |key: &str| crate::enroll::words(&made[key]).unwrap_or_default();
        let (bootstrap, relays) = (network("bootstrap"), network("relays"));
        for made in made["codes"].as_array().into_iter().flatten() {
            let seed: Vec<u8> = made["seed"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .filter_map(|byte| u8::try_from(byte).ok())
                .collect();
            let code = crate::enroll::Code {
                from,
                addrs: addrs.clone(),
                bootstrap: bootstrap.clone(),
                relays: relays.clone(),
                root: root.clone(),
                seed: <[u8; 32]>::try_from(seed.as_slice()).map_err(|_| "a code's seed")?,
            };
            codes.push(json!({ "name": made["name"], "code": code.encode() }));
        }
        Ok(json!({ "codes": codes, "hours": made["hours"], "role": role, "tags": tags }))
    }

    /// `mesh.unlock {pin}`: the node's key opened with the `YubiKey`'s PIN
    /// (and a touch), and the node started with it.
    fn unlock(&mut self, params: &Value) -> Result<Value, String> {
        if self.key.is_some() {
            // Its key on a token whose PIN was refused since (changed):
            // another taken, and tried at the next renewal, soon.
            if let Some((token, _)) = &self.token
                && let Some(why) = token.refused()
            {
                let pin = imux_kernel::params::text(params, "pin")?
                    .ok_or_else(|| format!("mesh.unlock takes {{pin}}: {why}"))?;
                token.give_pin(pin);
            }
            // Open, but a network key in a keychain that was locked had
            // kept the node from starting.
            if self.node.is_none() {
                self.begin()?;
            }
            return Ok(json!({ "id": self.id, "unlocked": true, "off": self.off }));
        }
        let pin = imux_kernel::params::text(params, "pin")?;
        let need = "mesh.unlock takes {pin}: imux mesh unlock asks for it";
        let mut place = self
            .keys
            .clone()
            .ok_or("its key is a file (--key): nothing to unlock")?;
        if let Some(at) = crate::tokenkey::Where::read(&place.dir)? {
            // Its own key on the token: a key made now, for this run, and
            // its day's session certificate signed there (the PIN, a touch).
            let key = crate::identity::Keypair::generate_ed25519();
            let token = crate::tokenkey::NodeToken::new(at, pin.ok_or(need)?);
            let session = token.sign(&key.public(), crate::node::now_ms() / 1000)?;
            self.id = key.public().to_peer_id().to_string();
            self.key = Some(key);
            self.token = Some((token, session));
            self.begin()?;
            return Ok(json!({ "id": self.id, "unlocked": true, "off": self.off }));
        }
        if pin.is_none() && place.unlock()?.is_some() {
            return Err(need.to_owned());
        }
        place.pin = pin;
        place.ask = false;
        let key = place.node_key()?;
        self.id = key.public().to_peer_id().to_string();
        self.key = Some(key);
        self.begin()?;
        Ok(json!({ "id": self.id, "unlocked": true, "off": self.off }))
    }

    fn reload(&mut self) -> Result<Value, String> {
        let value = self.configured()?.ok_or_else(|| {
            format!(
                "no configuration: none in the store, no {}: to stop the mesh, stop imux mesh",
                self.path.display()
            )
        })?;
        let config = Config::from_value(&value)?;
        let taken = value.clone();
        if self.node.is_none() {
            self.configured = Some(taken);
            let trust = self.trust()?;
            self.start(config, trust)?;
            return Ok(json!({ "started": true }));
        }
        let (before, after) = (std::mem::take(&mut self.share), config.share.clone());
        let gone: Vec<String> = before
            .iter()
            .filter(|topic| !after.contains(topic) && !HEARD.contains(&topic.as_str()))
            .cloned()
            .collect();
        if !gone.is_empty() {
            self.session.send(&ToKernel::Unsubscribe { topics: gone })?;
        }
        self.session.send(&ToKernel::Subscribe {
            topics: after.clone(),
        })?;
        self.share = after;
        // Taken once the node has it: one too busy is given it again at the
        // next look ([`Self::watch_config`]).
        self.config_seen = None;
        let changed = self.ask(|reply| Ask::Reload {
            config: Box::new(config),
            reply,
        })?;
        self.configured = Some(taken);
        // The revocations read again too: another session's, kept since.
        self.retrust()?;
        // The reload is made: a busy node here is said, not a failed reload
        // (the next reload starts the channels left).
        if let Err(err) = self.keep_channels() {
            imux_kernel::complain!("imux mesh: the channels kept: {err}");
        }
        Ok(changed)
    }

    /// This session's event, to the mesh when its topic is shared.
    fn share_event(&self, topic: &str, data: &Value) {
        if let Some(node) = &self.node
            && self.share.iter().any(|shared| shared == topic)
        {
            let (reply, _) = oneshot::channel();
            let _ = node.try_send(Ask::Publish {
                topic: topic.to_owned(),
                data: data.clone(),
                reply,
            });
        }
    }

    /// A channel kept open to every peer the node names channels of now
    /// and none is kept to yet: those kept already take their peer's new
    /// grant at their next link (a changed peer is disconnected), and end
    /// when it has none.
    fn keep_channels(&mut self) -> Result<(), String> {
        if self.node.is_none() {
            return Ok(());
        }
        let bridged = self.ask(|reply| Ask::Channels { reply })?;
        self.kept.retain(|_, kept| !kept.is_finished());
        for peer in bridged.into_keys() {
            if self.kept.contains_key(&peer) {
                continue;
            }
            let Some(asks) = self.node.clone() else {
                break;
            };
            let task = keep_channel(
                asks,
                self.imux.clone(),
                self.session.name.clone(),
                peer.clone(),
            );
            self.kept.insert(peer, self.runtime.spawn(task));
        }
        Ok(())
    }

    fn call(&mut self, id: u64, method: &str, params: &Value, role: Role) -> Result<(), String> {
        if let Some((_, needs)) = METHODS.iter().find(|(name, _)| *name == method)
            && role < *needs
        {
            let refused = Err(format!("{method} needs the {} role", needs.name()));
            return self.session.send(&ToKernel::Reply {
                id,
                result: refused,
            });
        }
        // Text at `key`, which the method needs: `usage` when not given.
        let need = |key: &str, usage: &str| {
            imux_kernel::params::text(params, key)?.ok_or_else(|| usage.to_owned())
        };
        let answer = match method {
            "mesh.publish" => need("topic", "mesh.publish takes {topic, data}")
                .and_then(|topic| {
                    publishable(&topic)?;
                    self.ask(|reply| Ask::Publish {
                        topic,
                        data: params.get("data").cloned().unwrap_or(Value::Null),
                        reply,
                    })
                })
                .and_then(|published| published.map(|()| json!({}))),
            "mesh.say" => need("text", "mesh.say takes {text}")
                .and_then(|said| {
                    self.ask(|reply| Ask::Publish {
                        topic: "message".to_owned(),
                        data: json!({ "text": said }),
                        reply,
                    })
                })
                .and_then(|published| published.map(|()| json!({}))),
            "mesh.revoke" => need("peer", "mesh.revoke takes {peer, why?}")
                .and_then(|peer| {
                    let why = imux_kernel::params::text(params, "why")?.unwrap_or_default();
                    self.ask(|reply| Ask::Revoke { peer, why, reply })
                })
                .and_then(|revoked| revoked),
            // Its parameter read inside the answer, as every method's: a
            // wrong one is the caller's error, never the node's end.
            "mesh.rotate" => imux_kernel::params::text(params, "text")
                .and_then(|text| self.ask(|reply| Ask::Rotate { text, reply }))
                .and_then(|said| said),
            "mesh.unlock" => self.unlock(params),
            "mesh.invite" => self.invite(params),
            "mesh.enrollment" => self.enrollment(params),
            "mesh.reload" => self.reload(),
            "mesh.config" => self.config(),
            "mesh.configure" => self.configure(params),
            "mesh.peer" => self.peer(params),
            "mesh.join" => self.join(params),
            "mesh.leave" => self.leave(params),
            "mesh.revocations" => need(
                "text",
                "mesh.revocations takes {text}: imux mesh ca revoke's list",
            )
            .and_then(|text| self.ask(|reply| Ask::Revocations { text, reply }))
            .and_then(|taken| taken),
            "command.mesh" => self.show_tree().map(|()| json!({})),
            "command.cp" => self.in_a_pane("cp", params),
            "command.forward" => self.in_a_pane("forward", params),
            "command.proxy" => self.in_a_pane("proxy", params),
            "mesh.transfers" => match &self.node {
                Some(_) => self.ask(|reply| Ask::Transfers { reply }),
                None => Ok(json!({ "transfers": [] })),
            },
            "mesh.peers" => match &self.node {
                Some(node) => {
                    let (reply, answer) = oneshot::channel();
                    match node.try_send(Ask::Peers { reply }) {
                        Ok(()) => self
                            .runtime
                            .block_on(answer)
                            .map_err(|_| "the node stopped".to_owned()),
                        Err(_) => Err("the node is busy or stopped".to_owned()),
                    }
                }
                None => Ok(json!({"id": self.id, "off": self.off, "listening": [], "peers": []})),
            },
            "mesh.call" => return self.remote(id, params, role),
            _ => Err(format!("{method}: not a mesh method")),
        };
        self.session.send(&ToKernel::Reply { id, result: answer })
    }

    /// `mesh.call`: answered when the other node answers.
    fn remote(&mut self, id: u64, params: &Value, role: Role) -> Result<(), String> {
        let Some(node) = &self.node else {
            let off = Err(format!("the mesh is off: {}", self.off));
            return self.session.send(&ToKernel::Reply { id, result: off });
        };
        let text = |key: &str| imux_kernel::params::text(params, key);
        let asked = (|| {
            let (Some(to), Some(method)) = (text("node")?, text("method")?) else {
                return Err("mesh.call takes {node, method, params?, role?}".to_owned());
            };
            let asked = match text("role")? {
                Some(asked) => asked.parse::<Role>()?.min(role),
                None => role,
            };
            Ok((to, method, asked))
        })();
        let (to, method, asked) = match asked {
            Ok(asked) => asked,
            Err(err) => {
                return self.session.send(&ToKernel::Reply {
                    id,
                    result: Err(err),
                });
            }
        };
        let (reply, answer) = oneshot::channel();
        let ask = Ask::Call {
            node: to,
            method,
            params: params.get("params").cloned().unwrap_or_else(|| json!({})),
            role: Some(asked),
            reply,
        };
        let node = node.clone();
        let answers = self.answers.0.clone();
        self.runtime.spawn(async move {
            let result = match node.send(ask).await {
                Ok(()) => answer
                    .await
                    .unwrap_or_else(|_| Err("the node stopped".to_owned())),
                Err(_) => Err("the node stopped".to_owned()),
            };
            let _ = answers.send((id, result));
        });
        Ok(())
    }

    /// What the node asks of the session: peers' calls made with their
    /// roles, audit entries and events published, the person told.
    fn local(&mut self, asked: Local) -> Result<(), String> {
        match asked {
            Local::Call {
                method,
                params,
                role,
                reply,
            } => match self.session.call_later(&method, params, Some(role)) {
                Ok(id) => {
                    self.asked.insert(id, (method, reply, Instant::now()));
                }
                Err(err) => {
                    let _ = reply.send(Err(err));
                }
            },
            Local::Audited(entry) => self.session.publish("mesh.audit", entry)?,
            Local::Trust(trust) => self.keep_trust(trust),
            Local::Peer(state) => {
                self.session.publish("mesh.peer", state)?;
                // A node come or gone: an open tree shows it at once,
                // no `r` needed. No tree, no work.
                if self.tree.is_some() {
                    self.redraw_tree();
                }
            }
            Local::Notice(text) => {
                let _ = self.session.call("notice.send", json!({ "text": text }));
            }
            Local::Invited(peer) => {
                let name = peer["name"].as_str().unwrap_or("?").to_owned();
                match self.peer(&peer) {
                    Ok(_) => {
                        let text = format!("mesh: {name} joined by invitation");
                        let _ = self.session.call("notice.send", json!({ "text": text }));
                    }
                    Err(err) => {
                        // The invitation is spent, and it was told it is in.
                        imux_kernel::complain!("imux mesh: {name}, invited, not added: {err}");
                        let text = format!(
                            "mesh: {name} accepted its invitation but is not added: {err}; imux mesh peer add {name} --id {} --role {} adds it",
                            peer["id"].as_str().unwrap_or("?"),
                            peer["role"].as_str().unwrap_or("viewer"),
                        );
                        let about = json!({ "text": text, "level": "warn" });
                        let _ = self.session.call("notice.send", about);
                    }
                }
            }
            Local::Typed { peer, pane } => {
                // The person is told who types, and where.
                let pane = pane.as_u64();
                let text = match pane {
                    Some(pane) => format!("mesh: {peer} types into pane {pane}"),
                    None => format!("mesh: {peer} types into a pane"),
                };
                let last = self.typed.insert((peer, pane), Instant::now());
                if last.is_none_or(|at| at.elapsed() >= TYPED_QUIET) {
                    let about = json!({ "text": text, "pane": pane });
                    if self.session.call("notice.send", about).is_err() {
                        // The pane closed since: told all the same.
                        let _ = self.session.call("notice.send", json!({ "text": text }));
                    }
                }
            }
            Local::Event { topic, data } => {
                if topic == "message" {
                    // A message to every node (U6): a notice.
                    let said = data["data"]["text"].as_str().unwrap_or_default();
                    let from = data["from"].as_str().unwrap_or("?");
                    let text = format!("mesh: {from} says: {said}");
                    let _ = self.session.call("notice.send", json!({ "text": text }));
                }
                self.events.add(&topic, &data, crate::node::now_ms());
                self.session.publish(&format!("mesh.event.{topic}"), data)?;
                if self.tree.is_some() {
                    self.redraw_tree();
                }
            }
        }
        Ok(())
    }

    /// What has had its time: typing long quiet forgotten; a peer's call
    /// the session never answered, failed.
    fn expire(&mut self) {
        self.typed.retain(|_, at| at.elapsed() < TYPED_QUIET);
        // A peer's call the session never answered.
        let late: Vec<u64> = self
            .asked
            .iter()
            .filter(|(_, (_, _, at))| at.elapsed() >= imux_kernel::client::CALL)
            .map(|(id, _)| *id)
            .collect();
        for id in late {
            if let Some((method, reply, _)) = self.asked.remove(&id) {
                let _ = reply.send(Err(format!("{method}: the session did not answer")));
            }
        }
    }

    /// Ending, asked to (SIGTERM; its session gives it 2 seconds): its
    /// door taken away, what the node told kept (the revocations, the
    /// audit entries), the node stopped (its peers' connections closed,
    /// what it still held told), and that kept too. Within a second and
    /// a half however the node does.
    fn end(&mut self, local: &mut mpsc::Receiver<Local>) {
        self.tell_door(false);
        #[cfg(unix)]
        {
            self.door = None;
        }
        for (_, kept) in self.kept.drain() {
            kept.abort();
        }
        while let Ok(asked) = local.try_recv() {
            let _ = self.local(asked);
        }
        if let Some(node) = self.node.take() {
            let (reply, stopped) = oneshot::channel();
            let _ = self.runtime.block_on(async {
                tokio::time::timeout(Duration::from_millis(1200), async {
                    if node.send(Ask::Stop { reply }).await.is_ok() {
                        let _ = stopped.await;
                    }
                })
                .await
            });
        }
        while let Ok(asked) = local.try_recv() {
            let _ = self.local(asked);
        }
    }

    /// Serves the session until it is asked to end, the session ends or
    /// serving fails: however it stops, it ends as [`Self::end`] says (its
    /// node stopped, its peers told it is going, what it holds kept).
    fn serve(&mut self, mut local: mpsc::Receiver<Local>) -> Result<(), String> {
        let served = self.serving(&mut local);
        self.end(&mut local);
        served
    }

    fn serving(&mut self, local: &mut mpsc::Receiver<Local>) -> Result<(), String> {
        self.session.send(&ToKernel::Provide {
            methods: METHODS.iter().map(|(name, _)| (*name).to_owned()).collect(),
            roles: METHODS
                .iter()
                .map(|(name, role)| ((*name).to_owned(), *role))
                .collect(),
        })?;
        for (name, help) in COMMANDS {
            self.session
                .call("command.register", json!({ "name": name, "help": help }))?;
        }
        loop {
            if self.asked_to_end.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(());
            }
            // Peers' calls, made of the session with their roles.
            while let Ok(asked) = local.try_recv() {
                self.local(asked)?;
            }
            self.expire();
            self.watch_trust();
            while let Ok((id, result)) = self.answers.1.try_recv() {
                self.session.send(&ToKernel::Reply { id, result })?;
            }
            let mut redraw = false;
            while let Ok((node, panes)) = self.fetched.1.try_recv() {
                if let Some(tree) = &mut self.tree {
                    tree.panes.insert(node, panes);
                    redraw = true;
                }
            }
            if redraw {
                self.redraw_tree();
            }
            let next = self.session.next(Duration::from_millis(20));
            if let Some(FromKernel::Event { topic, data }) = &next {
                self.share_event(topic, data);
            }
            match next {
                Some(FromKernel::Call {
                    id,
                    method,
                    params,
                    role,
                }) => self.call(id, &method, &params, role)?,
                Some(FromKernel::Reply { id, result }) => {
                    if let Some((method, reply, _)) = self.asked.remove(&id) {
                        let _ = reply.send(result.map_err(|err| format!("{method}: {err}")));
                    }
                }
                Some(FromKernel::Event { topic, .. }) if topic == "store.ready" => {
                    if let Err(err) = self.store_ready() {
                        imux_kernel::complain!("imux mesh: moving its records to the store: {err}");
                    }
                }
                Some(FromKernel::Event { topic, data }) if topic == "store.mesh.changed" => {
                    if let Err(err) = self.store_changed(&data) {
                        imux_kernel::complain!("imux mesh: the store's change taken: {err}");
                    }
                }
                Some(FromKernel::Event { topic, data }) if topic == "pane.closed" => {
                    if let (Some(node), Some(pane)) = (&self.node, data["pane"].as_u64()) {
                        let _ = node.try_send(Ask::Closed { pane });
                    }
                    if self
                        .tree
                        .as_ref()
                        .is_some_and(|tree| data["pane"] == tree.pane)
                    {
                        self.tree = None;
                    }
                }
                Some(FromKernel::Event { topic, data })
                    if topic == "pane.key"
                        && self
                            .tree
                            .as_ref()
                            .is_some_and(|tree| data["pane"] == tree.pane) =>
                {
                    self.tree_key(data["key"].as_str().unwrap_or_default());
                }
                None if self.session.gone() => {
                    self.tell_door(false);
                    return Err("the session ended".to_owned());
                }
                _ => {}
            }
        }
    }
}

/// The key a command runs with: the node's; none for the session's node
/// while locked; on a token, one of its own for a command that reaches
/// the mesh through the session's node.
fn run_key(cli: &Cli) -> Result<Option<RunKey>, String> {
    Ok(match node_key(cli) {
        Ok(key) => Some(RunKey::Node(key)),
        // The session's node, its key sealed to a YubiKey and no PIN to
        // open it with, or its keychain locked: it starts locked, for
        // imux mesh unlock.
        Err(err)
            if cli.command.is_none()
                && (err.contains(vault::LOCKED) || err.contains(crate::keychain::CLOSED)) =>
        {
            None
        }
        // On a token, a command reaches the mesh through the session's
        // node (its door): a key of its own for the call alone. Not one
        // that says who this node is.
        Err(err)
            if err.contains(crate::tokenkey::ON_TOKEN)
                && !matches!(
                    cli.command,
                    Some(
                        Command::Id
                            | Command::Accept { .. }
                            | Command::Enroll { .. }
                            | Command::Join(edit::JoinArgs { code: Some(_), .. })
                    )
                ) =>
        {
            Some(RunKey::StandIn(crate::identity::Keypair::generate_ed25519()))
        }
        Err(err) => return Err(err),
    })
}

fn run(cli: &Cli) -> Result<(), String> {
    match &cli.command {
        Some(Command::Audit { last }) => {
            let records = Records::here().ok_or("neither XDG_STATE_HOME nor HOME is set")?;
            for line in records.audited(*last)? {
                println!("{line}");
            }
            return Ok(());
        }
        Some(Command::PnetKey) => {
            print!("{}", crate::netkey::NetworkKey::generate().to_text());
            return Ok(());
        }
        Some(Command::Config { what }) => {
            let default = config_path(cli.config.clone())?;
            let imux = imux_program(cli.imux.clone());
            println!(
                "{}",
                edit::config(&imux, cli.session.as_deref(), what, &default)?
            );
            return Ok(());
        }
        Some(Command::Peer { what }) => {
            let imux = imux_program(cli.imux.clone());
            println!("{}", edit::peer(&imux, cli.session.as_deref(), what)?);
            return Ok(());
        }
        Some(
            Command::Unlock
            | Command::Invite { .. }
            | Command::Accept { .. }
            | Command::Enroll { .. }
            | Command::Admit(_)
            | Command::Join(edit::JoinArgs { code: Some(_), .. })
            | Command::Ca {
                what: pki::Ca::Enroll(_),
                ..
            },
        ) => {
            return invitations(cli);
        }
        Some(Command::Join(args)) => {
            let imux = imux_program(cli.imux.clone());
            println!("{}", edit::join(&imux, cli.session.as_deref(), args)?);
            return Ok(());
        }
        Some(Command::Leave { forget_peers }) => return leave(cli, *forget_peers),
        Some(Command::Ca { what, dir, token }) => {
            let token = token.slot_for(pki::CA_SLOT);
            println!("{}", pki::ca(what, &pki::ca_dir(dir.as_deref())?, &token)?);
            return Ok(());
        }
        Some(Command::Cert { what }) => {
            println!("{}", pki::certs(what)?);
            return Ok(());
        }
        Some(Command::Key { what, token }) => {
            println!("{}", key_command(cli, what, token)?);
            return Ok(());
        }
        Some(Command::Login { how, token }) => {
            let token = token.slot_for(pki::PERSON_SLOT);
            println!("{}", pki::login(how, &token, &node_key(cli)?)?);
            return Ok(());
        }
        _ => {}
    }
    let key = run_key(cli)?;
    if cli.command.is_none() {
        let path = config_path(cli.config.clone())?;
        return extension(cli, key.map(RunKey::key), path);
    }
    let key = key.ok_or("the node's key: locked")?;
    let id = key.id();
    if matches!(cli.command, Some(Command::Id)) {
        println!("{id}");
        return Ok(());
    }
    let path = config_path(cli.config.clone())?;
    match &cli.command {
        Some(Command::Stream { node, kind, pane }) => {
            return remote::stream(reach(cli, key, path), node, kind, *pane);
        }
        Some(Command::Channel { node, topics }) => {
            return remote::channel(reach(cli, key, path), node, topics);
        }
        _ => {}
    }
    extension(cli, Some(key.key()), path)
}

/// How a shell command of `cli` reaches the mesh: through its session's
/// node (the one it runs in, or the one named, else any), unless another
/// key or configuration is named than that node's.
fn reach(cli: &Cli, key: RunKey, path: PathBuf) -> remote::Reach {
    remote::Reach {
        key,
        path,
        imux: imux_program(cli.imux.clone()),
        door: true,
        named: cli.config.is_some(),
        keyed: cli.key.is_some(),
        session: cli.session.clone(),
    }
}

/// The mesh's configuration: the one `given`, which must be there, else
/// the usual one (its absence the mesh off).
fn config_path(given: Option<PathBuf>) -> Result<PathBuf, String> {
    match given {
        Some(path) if !path.exists() => Err(format!("{}: no such file", path.display())),
        Some(path) => Ok(path),
        None => config::default_path()
            .ok_or_else(|| "neither XDG_CONFIG_HOME nor HOME is set".to_owned()),
    }
}

/// The node as its session's extension: started with the configuration
/// at `path` (off, saying so, when there is none), answering until the
/// session ends.
fn extension(
    cli: &Cli,
    key: Option<crate::identity::Keypair>,
    path: PathBuf,
) -> Result<(), String> {
    let id = key
        .as_ref()
        .map(|key| key.public().to_peer_id().to_string())
        .unwrap_or_default();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    let imux = imux_program(cli.imux.clone());
    let target = cli.session.clone();
    // The topics it shares come with its configuration.
    let session = Session::join(&imux, target.as_deref(), "mesh", &HEARD)?;
    let (to_session, local) = mpsc::channel(256);
    let mut extension = Extension {
        session,
        node: None,
        off: String::new(),
        id,
        runtime,
        answers: std_mpsc::channel(),
        typed: HashMap::new(),
        path,
        share: Vec::new(),
        imux,
        tree: None,
        events: tree::Events::default(),
        fetched: std_mpsc::channel(),
        asked: HashMap::new(),
        kept: HashMap::new(),
        key,
        keys: if cli.key.is_none() {
            key_place(cli).ok()
        } else {
            None
        },
        token: None,
        to_session,
        stored: false,
        configured: None,
        trust_seen: None,
        trust_looked: Instant::now(),
        trust_rests: None,
        trust_failed: None,
        trust_owed: None,
        config_seen: None,
        #[cfg(unix)]
        door: None,
        asked_to_end: std::sync::Arc::default(),
    };
    // Asked to end, it ends at its next turn (20 ms at most), its peers
    // left and what it holds kept, rather than at once with it lost.
    #[cfg(unix)]
    signal_hook::flag::register(
        signal_hook::consts::SIGTERM,
        std::sync::Arc::clone(&extension.asked_to_end),
    )
    .map_err(|err| format!("SIGTERM: {err}"))?;
    // A node that cannot start (a joined key's file gone, its address
    // taken) stays, off and saying why: mesh.leave, mesh.join and
    // mesh.configure still answer, to put it right.
    if let Err(why) = extension.begin() {
        imux_kernel::complain!("imux mesh: not started: {why}");
        extension.off = format!("not started: {why}");
    }
    extension.serve(local)
}

/// Keeps a channel open to `peer`, bridged to session `session`: opened
/// again, a little later each time, whenever it ends (the peer not up
/// yet, restarted, the link lost, its grant changed). Each link takes
/// the peer's channels and what it may publish here as the node has them
/// now (reloaded, revoked, narrowed); a peer left with no channels ends
/// it.
async fn keep_channel(
    asks: tokio::sync::mpsc::Sender<crate::Ask>,
    imux: PathBuf,
    session: String,
    peer: String,
) {
    let mut wait = Duration::from_secs(1);
    // The session's side, kept across links: what it publishes while
    // the link is down is sent when it is up again, not lost.
    let mut held: Option<(Vec<String>, crate::node::Held)> = None;
    loop {
        let (reply, answer) = oneshot::channel();
        if asks.send(Ask::Channels { reply }).await.is_err() {
            return;
        }
        let Ok(mut now) = answer.await else {
            return;
        };
        let Some((topics, publish)) = now.remove(&peer) else {
            imux_kernel::complain!("imux mesh: no channels to {peer} now: none kept");
            return;
        };
        let bridged = async {
            // Its topics changed: the session's side heard afresh.
            if held
                .as_ref()
                .is_none_or(|(heard, held)| *heard != topics || held.ended())
            {
                held = Some((
                    topics.clone(),
                    crate::node::Held::start(&imux, &session, &topics)?,
                ));
            }
            let stream =
                remote::ask_open(&asks, &peer, "channel", json!({ "topics": topics })).await?;
            imux_kernel::complain!("imux mesh: channel {} to {peer} open", topics.join(" "));
            match held.as_mut() {
                // Kept: the serving side's end of input is the link's end, to
                // link again.
                Some((_, held)) => crate::node::bridge(held, stream, &publish, true).await,
                None => Err("no session side".to_owned()),
            }
        };
        let began = Instant::now();
        if let Err(err) = bridged.await {
            imux_kernel::complain!("imux mesh: channel {} to {peer}: {err}", topics.join(" "));
        }
        if asks.is_closed() {
            return;
        }
        // Up a good while: it was the link, not the peer; at once again.
        wait = if began.elapsed() > Duration::from_secs(30) {
            Duration::from_secs(1)
        } else {
            (wait * 2).min(Duration::from_secs(30))
        };
        tokio::time::sleep(wait).await;
    }
}

/// `imux mesh run`: its command's exit code.
fn run_there(cli: &Cli) -> Result<i32, String> {
    let Some(Command::Run {
        node,
        tty,
        cwd,
        command,
    }) = &cli.command
    else {
        return Ok(0);
    };
    let key = run_key(cli)?.ok_or("the node's key: locked")?;
    let path = cli
        .config
        .clone()
        .or_else(config::default_path)
        .ok_or_else(|| "neither XDG_CONFIG_HOME nor HOME is set".to_owned())?;
    remote::run(reach(cli, key, path), node, cwd.as_deref(), *tty, command)
}

/// `imux mesh cp`: what it copied, said; an error when anything was
/// refused.
fn copy_there(cli: &Cli) -> Result<(), String> {
    let Some(Command::Cp {
        from,
        to,
        force,
        also,
    }) = &cli.command
    else {
        return Ok(());
    };
    let key = run_key(cli)?.ok_or("the node's key: locked")?;
    let path = cli
        .config
        .clone()
        .or_else(config::default_path)
        .ok_or_else(|| "neither XDG_CONFIG_HOME nor HOME is set".to_owned())?;
    let began = std::time::Instant::now();
    let done = remote::copy(reach(cli, key, path), from, to, *force, also)?;
    let secs = began.elapsed().as_secs_f64().max(0.001);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "a rate, said"
    )]
    let rate = (done.sent as f64 / secs) as u64;
    imux_kernel::complain!(
        "{} in {secs:.1} s ({}/s){}",
        done.copied(),
        crate::files::bytes(rate),
        done.refusals()
    );
    if done.refused.is_empty() {
        Ok(())
    } else {
        Err(format!("{} refused", done.refused.len()))
    }
}

/// `imux mesh proxy`: listens here, warned when others on the network can
/// use it.
fn proxy_here(cli: &Cli, local: &str, bind: Option<&str>, via: Option<&str>) -> Result<(), String> {
    let host = bind.unwrap_or("127.0.0.1");
    let here = crate::forward::here(local, host, false)?;
    let ours = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|at| at.is_loopback());
    if !ours && matches!(here, crate::forward::Service::Tcp { .. }) {
        imux_kernel::complain!(
            "imux mesh proxy: anyone who reaches {host} reaches the mesh as this node: it asks no password"
        );
    }
    // As `forward`: on a token, a key of its own.
    let key = run_key(cli)?.ok_or("the node's key: locked")?;
    let path = cli
        .config
        .clone()
        .or_else(config::default_path)
        .ok_or("neither XDG_CONFIG_HOME nor HOME is set")?;
    remote::proxy(reach(cli, key, path), &here, via)
}

/// `imux mesh ARGS` (`args` its words, the first the program's name):
/// the node as its session's extension when no command is given.
pub fn main(args: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    // Found now, before a rebuild can replace the binary.
    let _ = imux_kernel::process::program_path();
    let cli = Cli::parse_from(args);
    if let Some(Command::Forward {
        to,
        local,
        bind,
        reverse,
    }) = &cli.command
    {
        let forwarded = crate::forward::Asked::parse(to).and_then(|asked| {
            // As `run` and `cp`: on a token, a key of its own for the
            // forward, which goes through the session's node.
            let key = run_key(&cli)?.ok_or("the node's key: locked")?;
            let path = cli
                .config
                .clone()
                .or_else(config::default_path)
                .ok_or_else(|| "neither XDG_CONFIG_HOME nor HOME is set".to_owned())?;
            // The end here: as said, else the service's port (a socket
            // there has none to borrow).
            let udp = asked.service.is_udp();
            let here = |host: &str| match (local, &asked.service) {
                (Some(local), _) => crate::forward::here(local, host, udp),
                (
                    None,
                    crate::forward::Service::Tcp { port, .. }
                    | crate::forward::Service::Udp { port, .. },
                ) => crate::forward::here(&port.to_string(), host, udp),
                (None, crate::forward::Service::Unix(_)) => {
                    Err("a socket there: say the port or socket here after it".to_owned())
                }
            };
            match (reverse, bind) {
                (true, Some(_)) => Err(
                    "--bind is where to listen here; with -R the node listens, where NODE:HOST:PORT says"
                        .to_owned(),
                ),
                (true, None) => remote::forward_back(reach(&cli, key, path), &asked, &here("localhost")?),
                (false, bind) => remote::forward(
                    reach(&cli, key, path),
                    &asked,
                    &here(bind.as_deref().unwrap_or("127.0.0.1"))?,
                ),
            }
        });
        return match forwarded {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                imux_kernel::complain!("imux forward: {err}");
                ExitCode::FAILURE
            }
        };
    }
    if let Some(Command::Proxy { local, bind, via }) = &cli.command {
        return match proxy_here(&cli, local, bind.as_deref(), via.as_deref()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                imux_kernel::complain!("imux mesh proxy: {err}");
                ExitCode::FAILURE
            }
        };
    }
    if matches!(cli.command, Some(Command::Cp { .. })) {
        return match copy_there(&cli) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                imux_kernel::complain!("imux cp: {err}");
                ExitCode::FAILURE
            }
        };
    }
    if matches!(cli.command, Some(Command::Run { .. })) {
        return match run_there(&cli) {
            Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
            Err(err) => {
                imux_kernel::complain!("imux mesh: {err}");
                ExitCode::from(255)
            }
        };
    }
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            imux_kernel::complain!("imux mesh: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `key rotate --key FILE` puts the new key in that file, the one the
    /// node starts with; a handover the node refuses leaves the file as
    /// it was, and no new key lying about.
    #[cfg(unix)]
    #[test]
    fn a_rotated_key_lands_where_the_node_takes_it_and_a_refused_one_nowhere() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("imux-mesh-rotate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = imux_kernel::dirs::private_dir(&dir);
        // A stand-in session: no handover until one is given, then none
        // waiting; or, with REFUSE there, every handover refused.
        let imux = dir.join("imux");
        let script = format!(
            "#!/bin/sh\nparams=$(cat)\ncase \"$params\" in\n*text*) [ -e {d}/REFUSE ] && {{ echo 'another key' >&2; exit 1; }}; touch {d}/given; echo '{{\"new\":\"x\"}}';;\n*) [ -e {d}/given ] && echo '{{\"waiting\":[]}}' || {{ echo 'no handover under way' >&2; exit 1; }};;\nesac\n",
            d = dir.display()
        );
        assert!(std::fs::write(&imux, script).is_ok());
        assert!(std::fs::set_permissions(&imux, std::fs::Permissions::from_mode(0o700)).is_ok());
        let file = dir.join("node.key");
        let old = crate::identity::Keypair::generate_ed25519();
        let bytes = old.to_protobuf_encoding().unwrap_or_default();
        assert!(imux_kernel::dirs::write_whole(&file, &bytes).is_ok());
        let cli = Cli::parse_from([
            "imux-mesh".as_ref(),
            "--imux".as_ref(),
            imux.as_os_str(),
            "--key".as_ref(),
            file.as_os_str(),
        ]);
        let place = vault::Place {
            imux: imux.clone(),
            session: None,
            dir: dir.join("state"),
            pin: None,
            ask: false,
            keychain: crate::keychain::Keychain::Folder(dir.join("keychain")),
        };
        let id = |path: &std::path::Path| {
            config::existing_key(path).map(|key| key.public().to_peer_id().to_string())
        };
        let was = id(&file);
        assert!(std::fs::write(dir.join("REFUSE"), "").is_ok());
        assert!(rotate(&cli, &place, false).is_err());
        assert_eq!(id(&file), was, "refused: the key as it was");
        assert!(!dir.join("node.key.next").exists(), "no new key left");
        assert!(std::fs::remove_file(dir.join("REFUSE")).is_ok());
        let said = rotate(&cli, &place, false);
        assert!(said.is_ok(), "{said:?}");
        let now = id(&file);
        assert!(
            now.is_ok() && now != was,
            "the new key where the node takes it"
        );
        assert!(!dir.join("node.key.next").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn publish_never_tells_the_topics_the_node_acts_on_itself() {
        for own in ["revoke", "revocations"] {
            assert!(publishable(own).is_err(), "{own}");
        }
        for open in ["message", "crew.done", "revoked"] {
            assert!(publishable(open).is_ok(), "{open}");
        }
    }

    #[test]
    fn revocations_a_busy_node_could_not_take_are_given_again() {
        let (node, mut asked) = mpsc::channel(1);
        assert_eq!(give(&node, Trust::default()), Given::Taken);
        // Its queue full: not done, so the next look gives them again.
        let busy = give(&node, Trust::default());
        assert_eq!(busy, Given::Busy);
        assert_eq!(busy, Given::Busy);
        assert!(asked.try_recv().is_ok());
        assert_eq!(give(&node, Trust::default()), Given::Taken);
        drop(asked);
        let stopped = give(&node, Trust::default());
        assert!(matches!(stopped, Given::Failed(_)));
    }

    #[test]
    fn t_names_the_session_wherever_it_is_and_t_capital_the_tty() {
        let run = |args: &[&str]| {
            let cli = Cli::try_parse_from(args).map_err(|err| err.to_string())?;
            match cli.command {
                Some(Command::Run { node, tty, .. }) => Ok((cli.session, node, tty)),
                other => Err(format!("{other:?}")),
            }
        };
        let session = |name: &str| Ok((Some(name.to_owned()), "web1".to_owned(), false));
        assert_eq!(
            run(&["imux-mesh", "run", "-t", "build", "web1", "--", "make"]),
            session("build")
        );
        assert_eq!(
            run(&["imux-mesh", "-t", "build", "run", "web1", "--", "make"]),
            session("build")
        );
        assert_eq!(
            run(&["imux-mesh", "run", "-T", "web1", "--", "htop"]),
            Ok((None, "web1".to_owned(), true))
        );
        assert_eq!(
            run(&["imux-mesh", "run", "--tty", "-t", "b", "web1", "--", "htop"]),
            Ok((Some("b".to_owned()), "web1".to_owned(), true))
        );
    }

    #[test]
    fn a_configuration_named_that_is_not_there_is_an_error() {
        let missing = PathBuf::from("/nonexistent/imux/mesh.toml");
        assert_eq!(
            config_path(Some(missing)),
            Err("/nonexistent/imux/mesh.toml: no such file".to_owned())
        );
    }
}
