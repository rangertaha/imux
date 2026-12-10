//! `imux mesh config` and `imux mesh peer`: the mesh's configuration as
//! the store keeps it, shown and changed through the session's mesh node
//! (`mesh.config`, `mesh.configure`), which checks it and takes it at
//! once. Without a store, mesh.toml is the configuration, edited as a
//! file.

use std::path::Path;

use crate::stored;
use clap::Subcommand;
use serde_json::{Value, json};

/// What `imux mesh config` does.
#[derive(Debug, Subcommand)]
pub(crate) enum ConfigWhat {
    /// Print the configuration the node takes, as mesh.toml's text, and
    /// where it is kept
    Show,
    /// Keep a file's configuration in the store (mesh.toml's, unless
    /// named), in place of what it keeps, and take it
    Import {
        /// The file [default: ~/.config/imux/mesh.toml]
        file: Option<std::path::PathBuf>,
    },
}

/// `imux mesh join`: a network's addresses and secrets, the secrets read
/// from files (never typed on a command line, where `ps` shows them).
#[derive(Debug, clap::Args)]
pub(crate) struct JoinArgs {
    /// A node of it to find the rest by (a multiaddr); repeat for more
    #[arg(long)]
    bootstrap: Vec<String>,
    /// A relay, for a node behind NAT; repeat for more
    #[arg(long)]
    relay: Vec<String>,
    /// Where to listen (a multiaddr); repeat for more [default: as
    /// before, else port 4001]
    #[arg(long)]
    listen: Vec<String>,
    /// The network's private key: a swarm.key file (imux mesh pnet-key)
    #[arg(long)]
    pnet_key: Option<std::path::PathBuf>,
    /// The CA's root key, as `imux mesh ca init` printed it
    #[arg(long)]
    ca_root: Option<String>,
    /// The most a CA-signed peer may be here [default: viewer]
    #[arg(long)]
    ca_most: Option<String>,
    /// This node's chain from that CA: a file (imux mesh ca sign node)
    #[arg(long)]
    chain: Option<std::path::PathBuf>,
    /// Find peers on the LAN too
    #[arg(long)]
    mdns: bool,
}

/// How long a join or a leave is waited for: the node stops and starts
/// again.
pub(crate) const CHANGE_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// `imux mesh join …`: the files read, `mesh.join` asked of the session's
/// node.
pub(crate) fn join(imux: &Path, session: Option<&str>, args: &JoinArgs) -> Result<String, String> {
    let read = |path: &Option<std::path::PathBuf>| {
        path.as_ref()
            .map(|path| {
                std::fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))
            })
            .transpose()
    };
    let mut params = json!({
        "bootstrap": args.bootstrap,
        "relays": args.relay,
        "listen": args.listen,
        "pnet_key": read(&args.pnet_key)?,
        "ca_root": args.ca_root,
        "ca_most": args.ca_most,
        "chain": read(&args.chain)?,
    });
    if args.mdns {
        params["mdns"] = json!(true);
    }
    stored::call_waiting(imux, session, "mesh.join", &params, CHANGE_WAIT)
        .map(|joined| joined.to_string())
}

/// What `imux mesh peer` does.
#[derive(Debug, Subcommand)]
pub(crate) enum PeerWhat {
    /// Add a peer, or change one: what is given replaces what it had, the
    /// rest kept
    Add {
        /// Its name
        name: String,
        /// Its peer ID (`imux mesh id` there)
        #[arg(long)]
        id: Option<String>,
        /// What it may do here: viewer, operator, admin, or none
        #[arg(long)]
        role: Option<String>,
        /// Where to reach it (a multiaddr); repeat for more
        #[arg(long)]
        addr: Vec<String>,
        /// Its tags (the tree groups by the first); repeat for more
        #[arg(long)]
        tag: Vec<String>,
    },
    /// Take a peer away: it is disconnected
    Rm {
        /// Its name
        name: String,
    },
}

/// The configuration the node takes, as the store keeps it (none: an
/// empty one).
fn current(imux: &Path, session: Option<&str>) -> Result<Value, String> {
    let answer = stored::call(imux, session, "mesh.config", &json!({}))?;
    Ok(match &answer["config"] {
        config @ Value::Object(_) => config.clone(),
        _ => json!({}),
    })
}

/// `config` kept and taken: said as the node says it.
fn configure(imux: &Path, session: Option<&str>, config: &Value) -> Result<String, String> {
    let taken = stored::call(
        imux,
        session,
        "mesh.configure",
        &json!({ "config": config }),
    )?;
    Ok(taken.to_string())
}

/// `imux mesh config …`.
pub(crate) fn config(
    imux: &Path,
    session: Option<&str>,
    what: &ConfigWhat,
    default: &Path,
) -> Result<String, String> {
    match what {
        ConfigWhat::Show => {
            let answer = stored::call(imux, session, "mesh.config", &json!({}))?;
            Ok(format!(
                "# kept in: {}\n{}",
                answer["kept"].as_str().unwrap_or("?"),
                answer["toml"].as_str().unwrap_or("# none\n").trim_end()
            ))
        }
        ConfigWhat::Import { file } => {
            let path = file.as_deref().unwrap_or(default);
            let text = std::fs::read_to_string(path)
                .map_err(|err| format!("{}: {err}", path.display()))?;
            stored::call(imux, session, "mesh.configure", &json!({ "toml": text }))
                .map(|taken| format!("{} kept in the store, and taken: {taken}", path.display()))
        }
    }
}

/// `imux mesh peer …`.
pub(crate) fn peer(imux: &Path, session: Option<&str>, what: &PeerWhat) -> Result<String, String> {
    let mut config = current(imux, session)?;
    match what {
        PeerWhat::Add {
            name,
            id,
            role,
            addr,
            tag,
        } => {
            let peer = &mut config["peer"][name.as_str()];
            if !peer.is_object() {
                *peer = json!({});
            }
            match (id, peer.get("id")) {
                (Some(id), _) => peer["id"] = id.as_str().into(),
                (None, Some(_)) => {}
                (None, None) => return Err(format!("peer {name}: a new peer needs --id")),
            }
            if let Some(role) = role {
                peer["role"] = role.as_str().into();
            }
            if !addr.is_empty() {
                peer["addr"] = json!(addr);
            }
            if !tag.is_empty() {
                peer["tags"] = json!(tag);
            }
        }
        PeerWhat::Rm { name } => {
            let gone = config
                .get_mut("peer")
                .and_then(Value::as_object_mut)
                .and_then(|peers| peers.remove(name));
            if gone.is_none() {
                return Err(format!("{name}: no such peer"));
            }
        }
    }
    configure(imux, session, &config)
}
