//! `imux mesh ca` and `imux mesh cert`: the fleet's certificates made
//! and read (`docs/pki.md`). Keys here are software keys in files, mode
//! 0600, for development and CI; on a `YubiKey` they come later.

use std::path::{Path, PathBuf};

use crate::cert::{self, Cert, Kind, Signer};
use crate::config;
use crate::records::Chain;
use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};

/// The longest a certificate the CA signs may last, in days (a century):
/// durations are bounded where they are read, never left to wrap.
const MOST_DAYS: u64 = 36_500;
/// The longest a person's session certificate may last, in hours.
const MOST_HOURS: u64 = 8_760;

/// Whom codes are for, and what their certificates give them.
#[derive(Debug, clap::Args)]
pub(crate) struct EnrollArgs {
    /// The node's name
    pub(crate) name: String,
    /// The role its certificate gives: none, viewer, operator, admin
    #[arg(long, default_value = "viewer")]
    pub(crate) role: String,
    /// Its tags
    #[arg(long, value_delimiter = ',')]
    pub(crate) tags: Vec<String>,
    /// How many codes: NAME-1 to NAME-N
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=1000))]
    pub(crate) count: Option<u64>,
    /// How long the codes work, 1 to 24
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u64).range(1..=24))]
    pub(crate) hours: u64,
}

/// `imux mesh ca …`
#[derive(Debug, Subcommand)]
pub(crate) enum Ca {
    /// Make a root and a fleet CA (software keys, in the CA's folder);
    /// print the root's key, for `[ca] root` in every node's mesh.toml
    Init {
        /// With --pkcs11: the root's slot on the token too (else the root
        /// is a software key: in the system keychain, or with --dir in that
        /// folder, to keep offline)
        #[arg(long)]
        root_slot: Option<String>,
        /// The root's key, a file there already (the first CA's
        /// root.key): the root a second CA is signed by
        #[arg(long, value_name = "FILE", conflicts_with = "root_slot")]
        root_key: Option<PathBuf>,
        /// An issuing CA, for a node to enroll servers with (`[ca]
        /// issue`): its key in the keychain (with --dir, a file in that
        /// folder), whatever the token
        /// holds, the root's slot alone on it
        #[arg(long)]
        issuing: bool,
        /// How long the CA's certificate lasts, 1 to 36500 days [default:
        /// 1825, five years; 30 with --issuing]
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=MOST_DAYS))]
        days: Option<u64>,
    },
    /// Sign a certificate for a node or a person; print its chain (it,
    /// then the CA's), to give them
    Sign {
        /// Whose
        #[arg(value_enum)]
        kind: Subject,
        /// Their name (`web1`, `alice`)
        name: String,
        /// Their key: `ed25519:…`, `ecdsa:…`, or a node's peer ID
        #[arg(long)]
        key: String,
        /// The role it gives: none, viewer, operator, admin
        #[arg(long, default_value = "viewer")]
        role: String,
        /// The nodes it applies to, by tag (all, when none); a node's own
        /// tags, for a node
        #[arg(long, value_delimiter = ',')]
        tags: Vec<String>,
        /// The sessions it is an operator in
        #[arg(long, value_delimiter = ',')]
        sessions: Vec<String>,
        /// The command lines it may open panes with (`make test`, or
        /// `make *` for any arguments)
        #[arg(long, value_delimiter = ',')]
        open: Vec<String>,
        /// The mesh topics it may publish
        #[arg(long, value_delimiter = ',')]
        publish: Vec<String>,
        /// How long it lasts, 1 to 36500 days [default: 90 for a node,
        /// 365 for a person]
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=MOST_DAYS))]
        days: Option<u64>,
    },
    /// Enrollment codes from this session's node, whose `[ca] issue` names
    /// the issuing CA: each enrolls one server (`imux mesh enroll CODE`
    /// there) as node NAME, or NAME-1…NAME-N with --count, once, within
    /// --hours (docs/pki.md, enrollment)
    Enroll(EnrollArgs),
    /// Revoke certificates (by serial) or keys (by peer ID): the CA's
    /// signed list written again (`revocations` in the CA's folder), to
    /// give every node (`imux call mesh.revocations`)
    Revoke {
        /// Serials (hex, as `cert show` shows them) or peer IDs
        #[arg(required = true)]
        items: Vec<String>,
    },
}

/// A node is a peer by its certificate's name: named as one added is.
fn well_named(kind: Subject, name: &str) -> Result<(), String> {
    match kind {
        Subject::Node => crate::config::good_name(name),
        Subject::User => Ok(()),
    }
}

/// Whose certificate.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum Subject {
    /// A node: its key
    Node,
    /// A person: their key
    User,
}

/// `imux mesh key …`
#[derive(Debug, Subcommand)]
pub(crate) enum Keys {
    /// Make a person's key (P-256, as a `YubiKey` holds them) in a file
    /// of its own (mode 0600), or (--yubikey) on the `YubiKey`, in --slot;
    /// print its public key, for `ca sign`
    New {
        /// The file (not with --yubikey)
        #[arg(required_unless_present = "yubikey", conflicts_with = "yubikey")]
        file: Option<PathBuf>,
        /// Make it on the `YubiKey`, in --slot: it never leaves it
        #[arg(long)]
        yubikey: bool,
        /// Its name in the slot's certificate [default: the slot's]
        #[arg(long, requires = "yubikey")]
        name: Option<String>,
        /// When the `YubiKey` asks its PIN: never, once (a session), always
        #[arg(long, default_value = "once", requires = "yubikey")]
        pin_policy: String,
        /// When it asks a touch: never, always, cached (15 seconds)
        #[arg(long, default_value = "always", requires = "yubikey")]
        touch_policy: String,
        /// Put it in place of a key the slot holds (that one gone for good)
        #[arg(long, requires = "yubikey")]
        force: bool,
        /// Which `YubiKey`, when more than one is in
        #[arg(long, requires = "yubikey")]
        serial: Option<u32>,
    },
    /// A chain kept on the `YubiKey`, in --slot's certificate: `put` one
    /// (`ca sign`'s, for the key there), `show` the one there
    Chain {
        #[command(subcommand)]
        what: Chains,
    },
    /// What each PIV slot of the `YubiKey` holds: a key, a certificate, a
    /// chain
    Slots {
        /// Which `YubiKey`, when more than one is in
        #[arg(long)]
        serial: Option<u32>,
    },
    /// Print a key's public key: a file's, or (--pkcs11) a token's
    Show {
        /// The file
        file: Option<PathBuf>,
    },
    /// This node's keys: the keychain's, the store's (sealed) and the
    /// state folder's
    List,
    /// Write this node's key, open, to a new file (mode 0600): to move it
    /// to another machine, or keep it somewhere safe
    Export {
        /// The file, made new
        file: PathBuf,
    },
    /// Give this node a new key its peers follow it to: each is handed
    /// it over, signed by both keys, now and as it connects; the node runs
    /// the old key until it restarts (imux mesh stop; imux mesh start)
    Rotate {
        /// Only how far the handover under way has got
        #[arg(long)]
        status: bool,
    },
    /// Make the key in a file this node's (sealed to the `YubiKey` when
    /// one is set up). Its peer ID changes: peers know it by the old one
    Import {
        /// The file (as `export` writes, or an old `key`); none: the key a
        /// rotation kept and could not put in place
        file: Option<PathBuf>,
    },
    /// Keep this node's own key on a `YubiKey` (--pkcs11 MODULE, --slot,
    /// 9e by default; ykman piv keys generate --touch-policy CACHED 9e):
    /// it never leaves it, and signs a day's session certificate for a key
    /// the node makes at each start (imux mesh unlock: its PIN, a touch).
    /// Prints its key, for `ca sign node NAME --key`
    Token {
        /// Back to the node's key in the state folder
        #[arg(long)]
        off: bool,
    },
    /// Seal this node's key to a `YubiKey` (--pkcs11 MODULE): kept in the
    /// store, opened with its PIN and a touch; the open key file removed
    Seal {
        /// The PIV slot holding the key (ykman piv keys generate
        /// --touch-policy ALWAYS 9d), as --slot says it [default: 9d]
        #[arg(value_name = "SLOT")]
        named: Option<String>,
    },
}

/// `imux mesh key chain …`
#[derive(Debug, Subcommand)]
pub(crate) enum Chains {
    /// Keep the chain in FILE in --slot's certificate on the `YubiKey`:
    /// its PIN and a touch
    Put {
        /// The chain (`ca sign`'s)
        file: PathBuf,
        /// Which `YubiKey`, when more than one is in
        #[arg(long)]
        serial: Option<u32>,
    },
    /// Print the chain in --slot (--pkcs11 MODULE): no PIN asked
    Show,
}

/// A key on a token, instead of in a file.
#[derive(Debug, Clone, clap::Args)]
pub(crate) struct TokenArgs {
    /// A PKCS#11 module: the key is on a token (a `YubiKey`:
    /// `libykcs11.so`), its PIN in `IMUX_PKCS11_PIN`
    #[arg(long, global = true)]
    pub(crate) pkcs11: Option<PathBuf>,
    /// The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c
    /// for a CA's, 9a for a person's]
    #[arg(long = "slot", global = true, value_name = "SLOT")]
    given_slot: Option<String>,
    /// The slot used: --slot's, else the command's own
    /// ([`TokenArgs::slot_for`]).
    #[arg(skip)]
    pub(crate) slot: String,
}

/// A CA's slot on a `YubiKey`, PIV's "digital signature" slot.
pub(crate) const CA_SLOT: &str = "9c";
/// A person's, PIV's "authentication" slot: never the CA's, which one
/// default for both would write over.
pub(crate) const PERSON_SLOT: &str = "9a";

impl TokenArgs {
    /// These, the slot `--slot` named, else `default`: each command says
    /// its own, so a person's key never lands in the CA's slot unasked.
    pub(crate) fn slot_for(&self, default: &str) -> Self {
        let mut args = self.clone();
        args.slot = self
            .given_slot
            .clone()
            .unwrap_or_else(|| default.to_owned());
        args
    }
}

/// The key that signs: on the token `token` names (in `slot`, else its
/// own), or in `file`.
pub(crate) fn signer(
    token: &TokenArgs,
    slot: Option<&str>,
    file: &Path,
) -> Result<Box<dyn Signer>, String> {
    if let Some(module) = &token.pkcs11 {
        let pin = std::env::var("IMUX_PKCS11_PIN")
            .map_err(|_| "the token's PIN: set IMUX_PKCS11_PIN".to_owned())?;
        return Ok(Box::new(crate::token::Token::open(
            module,
            slot.unwrap_or(&token.slot),
            Some(&pin),
        )?));
    }
    if crate::vault::ours(file) && crate::vault::has_ca_key(file) {
        return Ok(Box::new(crate::vault::ca_key(file)?));
    }
    if !file.exists() {
        return Err(format!(
            "{}: no key there (on a token? --pkcs11 MODULE --slot SLOT)",
            file.display()
        ));
    }
    Ok(Box::new(config::key(file)?))
}

/// `imux mesh login`: a session certificate for this machine's key.
#[derive(Debug, clap::Args)]
pub(crate) struct LoginHow {
    /// The person's key (`imux mesh key new`), unless on a token
    #[arg(long, required_unless_present = "pkcs11")]
    pub(crate) user_key: Option<PathBuf>,
    /// The person's chain (`imux mesh ca sign user`) [default: the one in
    /// the token's slot, with --pkcs11]
    #[arg(long, required_unless_present = "pkcs11")]
    pub(crate) user_chain: Option<PathBuf>,
    /// How long it lasts, 1 to 8760 hours (a year)
    #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u64).range(1..=MOST_HOURS))]
    pub(crate) hours: u64,
    /// The role it asks for: never more than the person's
    #[arg(long, default_value = "admin")]
    pub(crate) role: String,
    /// A file the chain goes to [default: kept by imux, as `kept:session`]:
    /// what `[ca] chain` names
    #[arg(long)]
    pub(crate) out: Option<PathBuf>,
}

/// `imux mesh cert …`
#[derive(Debug, Subcommand)]
pub(crate) enum Certs {
    /// Show a chain's certificates, as JSON
    Show {
        /// The file (a certificate a line, leaf first), or `kept:NAME`
        file: String,
    },
}

/// Seconds since the Unix epoch.
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// The CA's folder: `ca` in the mesh's state folder, or `dir`.
pub(crate) fn ca_dir(dir: Option<&Path>) -> Result<PathBuf, String> {
    dir.map(Path::to_path_buf)
        .or_else(|| config::state_dir().map(|state| state.join("ca")))
        .ok_or_else(|| "neither XDG_STATE_HOME nor HOME is set".to_owned())
}

/// `imux mesh ca …`
pub(crate) fn ca(what: &Ca, dir: &Path, token: &TokenArgs) -> Result<String, String> {
    match what {
        Ca::Init {
            root_slot,
            root_key,
            issuing,
            days,
        } => {
            if dir.join("ca.cert").exists() {
                return Err(format!("{}: a CA is there already", dir.display()));
            }
            // P-256, as a YubiKey holds them: on the token, in the
            // keychain, or in the files of a folder the person names.
            let make = |file: &str| -> Result<Box<dyn Signer>, String> {
                Ok(Box::new(crate::vault::make_ca_key(&dir.join(file))?))
            };
            // The fleet's root: on the token, or a file there already. Made
            // only for the first CA, never for an issuing one, which a
            // root no node trusts would leave signing for no one.
            let root: Box<dyn Signer> = match (&token.pkcs11, root_slot, root_key) {
                (Some(_), Some(slot), _) => signer(token, Some(slot), &dir.join("root.key"))?,
                (_, _, Some(file)) => Box::new(crate::vault::ca_key(file)?),
                (None, Some(_), None) => {
                    return Err("--root-slot is a slot of --pkcs11's token".to_owned());
                }
                (_, _, None) if *issuing => {
                    return Err(
                        "an issuing CA is signed by the fleet's root: --root-key FILE, or --pkcs11 with --root-slot"
                            .to_owned(),
                    );
                }
                _ => make("root.key")?,
            };
            // The CA's key once its root is found: a refusal leaves none.
            let ca = match token.pkcs11 {
                Some(_) if !issuing => signer(token, None, &dir.join("ca.key"))?,
                _ => make("ca.key")?,
            };
            let days = days.unwrap_or(if *issuing { 30 } else { 5 * 365 });
            let name = if *issuing {
                crate::enroll::ISSUING
            } else {
                "fleet"
            };
            let body = cert::body(Kind::Ca, name, &ca.public(), "admin", now(), days);
            let ca_cert = Cert::sign(&body, root.as_ref())?;
            write(&dir.join("ca.cert"), &(ca_cert.to_text() + "\n"))?;
            Ok(format!(
                "# In every node's mesh.toml; the root's key is {}.\n[ca]\nroot = \"{}\"\n",
                match (root_slot, root_key) {
                    (Some(_), _) if token.pkcs11.is_some() => "on the token".to_owned(),
                    (_, Some(file)) => format!("{}: keep it offline", file.display()),
                    _ if crate::vault::ours(&dir.join("root.key")) => {
                        "in the system keychain (--dir FOLDER keeps it in a file, to put offline)"
                            .to_owned()
                    }
                    _ => format!("{}: keep it offline", dir.join("root.key").display()),
                },
                cert::key_to_text(&root.public())
            ))
        }
        Ca::Sign {
            kind,
            name,
            key,
            role,
            tags,
            sessions,
            open,
            publish,
            days,
        } => {
            if role != "none" {
                role.parse::<imux_kernel::Role>()?;
            }
            for line in open {
                crate::guard::Allowance::parse(line).map_err(|err| format!("--open: {err}"))?;
            }
            well_named(*kind, name)?;
            let ca_cert = by_hand(dir)?;
            let ca = signer(token, None, &dir.join("ca.key"))?;
            let (kind, days) = match kind {
                Subject::Node => (Kind::Node, days.unwrap_or(90)),
                Subject::User => (Kind::User, days.unwrap_or(365)),
            };
            let mut body = cert::body(kind, name, &cert::key_from_text(key)?, role, now(), days);
            // No longer than the CA's own: it would stop being taken
            // then, whatever it says.
            let ends = Cert::from_text(ca_cert.trim())?.body()?.not_after;
            if ends < body.not_after {
                body.not_after = ends;
                imux_kernel::complain!(
                    "imux mesh: it lasts {}, not {days} days: the CA's certificate ends then",
                    lasting(ends)
                );
            }
            body.tags.clone_from(tags);
            body.sessions.clone_from(sessions);
            body.open.clone_from(open);
            body.publish.clone_from(publish);
            Ok(format!(
                "{}\n{}",
                Cert::sign(&body, ca.as_ref())?.to_text(),
                ca_cert.trim()
            ))
        }
        Ca::Revoke { items } => revoke(dir, items, token),
        Ca::Enroll(_) => Err("imux mesh ca enroll asks the session's node".to_owned()),
    }
}

/// A serial written as hex, as bytes.
fn serial_of(hex: &str) -> Option<Vec<u8>> {
    (hex.len() == 32 && hex.chars().all(|c| c.is_ascii_hexdigit())).then(|| {
        (0..hex.len())
            .step_by(2)
            .filter_map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok())
            .collect()
    })
}

/// The certificate (as text), valid now, of the CA in `dir` that signs
/// and revokes by hand: the fleet's, never an issuing CA's. An issuing CA's key is a
/// file on a machine online; what it signs comes by enrollment alone, to
/// a node's own key, and it revokes nothing (nodes take no list it signs:
/// one taken from it could bar the whole fleet for good).
fn by_hand(dir: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(dir.join("ca.cert")).map_err(|err| {
        format!(
            "{}: {err} (imux mesh ca init)",
            dir.join("ca.cert").display()
        )
    })?;
    let body = Cert::from_text(&text)?.body()?;
    if now() < body.not_before || now() > body.not_after {
        return Err(format!(
            "{}: the CA's certificate is not valid now, and no node takes what it signs: \
             make the next (ca init, with this root's key)",
            dir.display()
        ));
    }
    if body.name == crate::enroll::ISSUING {
        return Err(format!(
            "{}: an issuing CA signs by enrollment only (ca enroll), and revokes nothing: the fleet's CA does",
            dir.display()
        ));
    }
    Ok(text)
}

/// `imux mesh ca revoke`: `items` added to the CA's list, the list signed
/// again.
fn revoke(dir: &Path, items: &[String], token: &TokenArgs) -> Result<String, String> {
    let ca_cert = Cert::from_text(&by_hand(dir)?)?;
    let ca = signer(token, None, &dir.join("ca.key"))?;
    let listed = dir.join("revoked");
    let out = dir.join("revocations");
    // What was revoked before stays revoked: the CA's record read
    // strictly (none yet is an empty list; one unreadable, or a line in
    // it neither a serial nor a peer ID, is an error, never taken for
    // nothing and written over), and what the signed list says too.
    let read = |path: &Path| {
        imux_kernel::dirs::read_kept(path).map_err(|err| format!("{}: {err}", path.display()))
    };
    let well_formed =
        |item: &str| serial_of(item).is_some() || item.parse::<crate::identity::PeerId>().is_ok();
    let mut revoked: Vec<String> = Vec::new();
    // The list's version: after the one before it always, a clock read
    // in whole seconds or set back notwithstanding (two lists in one
    // second: the second was refused as not newer, everywhere).
    let mut after = 0;
    for line in read(&listed)?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if !well_formed(line) {
            return Err(format!(
                "{}: {line:?} is neither a serial nor a peer ID: mend it first",
                listed.display()
            ));
        }
        revoked.push(line.to_owned());
    }
    let signed = read(&out)?;
    if !signed.trim().is_empty() {
        let before =
            cert::listed_revocations(&signed).map_err(|err| format!("{}: {err}", out.display()))?;
        after = before.issued;
        let carried = before.serials.iter().map(|serial| cert::hex(serial)).chain(
            before
                .keys
                .iter()
                .filter_map(|key| crate::identity::PeerId::from_bytes(key).ok())
                .map(|peer| peer.to_string()),
        );
        for item in carried {
            if !revoked.contains(&item) {
                revoked.push(item);
            }
        }
    }
    for item in items {
        if !well_formed(item) {
            return Err(format!("{item}: a serial (32 hex digits) or a peer ID"));
        }
        if !revoked.contains(item) {
            revoked.push(item.clone());
        }
    }
    let mut list = cert::RevocationList {
        issued: now().max(after.saturating_add(1)),
        ..cert::RevocationList::default()
    };
    for item in &revoked {
        match (serial_of(item), item.parse::<crate::identity::PeerId>()) {
            (Some(serial), _) => list.serials.push(serial),
            (None, Ok(peer)) => list.keys.push(peer.to_bytes()),
            (None, Err(_)) => {}
        }
    }
    let text = cert::sign_revocations(&list, ca.as_ref(), &ca_cert)?;
    // The list is the CA's own record: its owner's alone. The signed
    // revocations are for every node, but kept as the CA's files are.
    let replace = |path: &Path, text: &str| {
        imux_kernel::dirs::write_whole(path, text.as_bytes())
            .map_err(|err| format!("{}: {err}", path.display()))
    };
    replace(&listed, &(revoked.join("\n") + "\n"))?;
    replace(&out, &text)?;
    Ok(format!(
        "{} revoked; give every node {}: imux call mesh.revocations \"$(jq -Rs '{{text: .}}' {})\"",
        revoked.len(),
        out.display(),
        out.display()
    ))
}

/// `imux mesh key …`
pub(crate) fn keys(what: &Keys, token: &TokenArgs) -> Result<String, String> {
    match what {
        Keys::New {
            file: Some(file), ..
        } => {
            if file.exists() {
                return Err(format!("{}: there is a key there already", file.display()));
            }
            Ok(cert::key_to_text(
                &config::key_of_kind(file, true)?.public(),
            ))
        }
        Keys::New {
            file: None,
            name,
            pin_policy,
            touch_policy,
            force,
            serial,
            ..
        } => yubikey_key(
            token,
            name.as_deref(),
            pin_policy,
            touch_policy,
            *force,
            *serial,
        ),
        Keys::Chain {
            what: Chains::Put { file, serial },
        } => {
            let chain = std::fs::read_to_string(file)
                .map_err(|err| format!("{}: {err}", file.display()))?;
            yubikey_chain(token, &chain, *serial)
        }
        Keys::Chain { what: Chains::Show } => {
            let module = token
                .pkcs11
                .as_ref()
                .ok_or("--pkcs11 MODULE: the token to read")?;
            let chain = crate::token::chain_in(module, &token.slot)?;
            let shown = cert::chain_from_text(&chain)?
                .iter()
                .map(|cert| cert.body().map(|body| shown(&body)))
                .collect::<Result<Vec<Value>, _>>()?;
            serde_json::to_string_pretty(&shown).map_err(|err| err.to_string())
        }
        Keys::Slots { serial } => yubikey_slots(*serial),
        Keys::Show { file } => {
            let file = file.clone().unwrap_or_default();
            Ok(cert::key_to_text(&signer(token, None, &file)?.public()))
        }
        Keys::List
        | Keys::Export { .. }
        | Keys::Import { .. }
        | Keys::Rotate { .. }
        | Keys::Seal { .. }
        | Keys::Token { .. } => {
            Err("the node's keys are its session's: imux mesh key list|export|import".to_owned())
        }
    }
}

/// The PIN for the `YubiKey`: `IMUX_PKCS11_PIN`, else asked on the
/// terminal.
#[cfg(feature = "piv")]
fn yubikey_pin() -> Result<String, String> {
    std::env::var("IMUX_PKCS11_PIN")
        .ok()
        .or_else(crate::vault::ask_pin)
        .ok_or_else(|| {
            "the YubiKey's PIN: set IMUX_PKCS11_PIN, or run this in a terminal".to_owned()
        })
}

/// `imux mesh key new --yubikey`.
#[cfg(feature = "piv")]
fn yubikey_key(
    token: &TokenArgs,
    name: Option<&str>,
    pins: &str,
    touches: &str,
    force: bool,
    serial: Option<u32>,
) -> Result<String, String> {
    let name = name.unwrap_or(&token.slot);
    let public = crate::piv::new_key(
        serial,
        &token.slot,
        pins,
        touches,
        name,
        force,
        &yubikey_pin()?,
    )?;
    Ok(cert::key_to_text(&public))
}

/// `imux mesh key chain put`.
#[cfg(feature = "piv")]
fn yubikey_chain(token: &TokenArgs, chain: &str, serial: Option<u32>) -> Result<String, String> {
    crate::piv::put_chain(serial, &token.slot, chain, &yubikey_pin()?)
}

/// `imux mesh key slots`.
#[cfg(feature = "piv")]
fn yubikey_slots(serial: Option<u32>) -> Result<String, String> {
    serde_json::to_string_pretty(&crate::piv::slots(serial)?).map_err(|err| err.to_string())
}

/// What a build without the `piv` feature says.
#[cfg(not(feature = "piv"))]
const NO_PIV: &str = "this imux was built without the YubiKey's PIV over PC/SC (the piv feature)";

#[cfg(not(feature = "piv"))]
fn yubikey_key(
    _: &TokenArgs,
    _: Option<&str>,
    _: &str,
    _: &str,
    _: bool,
    _: Option<u32>,
) -> Result<String, String> {
    Err(NO_PIV.to_owned())
}

#[cfg(not(feature = "piv"))]
fn yubikey_chain(_: &TokenArgs, _: &str, _: Option<u32>) -> Result<String, String> {
    Err(NO_PIV.to_owned())
}

#[cfg(not(feature = "piv"))]
fn yubikey_slots(_: Option<u32>) -> Result<String, String> {
    Err(NO_PIV.to_owned())
}

/// From now to `ends`, in days, hours or minutes.
fn lasting(ends: u64) -> String {
    let left = ends.saturating_sub(now());
    match left {
        0..7200 => format!("{} minutes", left / 60),
        7200..172_800 => format!("{} hours", left / 3600),
        _ => format!("{} days", left / 86400),
    }
}

/// `imux mesh login`: a session certificate for `node`'s key, signed by
/// the person's, its chain written where `[ca] chain` reads it.
pub(crate) fn login(
    how: &LoginHow,
    token: &TokenArgs,
    node: &crate::identity::Keypair,
) -> Result<String, String> {
    if how.role != "none" {
        how.role.parse::<imux_kernel::Role>()?;
    }
    let person = signer(token, None, &how.user_key.clone().unwrap_or_default())?;
    let text = match (&how.user_chain, &token.pkcs11) {
        (Some(file), _) => {
            std::fs::read_to_string(file).map_err(|err| format!("{}: {err}", file.display()))?
        }
        (None, Some(module)) => crate::token::chain_in(module, &token.slot)?,
        (None, None) => {
            return Err("--user-chain, or --pkcs11 with the chain on the token".to_owned());
        }
    };
    let chain = cert::chain_from_text(&text)?;
    let user = chain.first().ok_or("an empty chain")?.body()?;
    if user.kind != Kind::User as i32 || user.key != person.public().encode_protobuf() {
        return Err("the chain is not this person's key's".to_owned());
    }
    let ends = cert::chain_end(&chain).ok_or("a chain that does not read")?;
    if ends <= now() {
        return Err(
            "the person's chain has ended, and no node takes it: have a new one signed \
             (imux mesh ca sign user); the last login is left as it was"
                .to_owned(),
        );
    }
    let host = crate::tokenkey::host();
    let mut body = cert::body(
        Kind::Session,
        &format!("{}@{host}", user.name),
        &node.public(),
        &how.role,
        now(),
        0,
    );
    body.not_after = now()
        .saturating_add(how.hours.saturating_mul(3600))
        .min(ends);
    let lasts = if body.not_after == ends {
        format!("{} (its chain ends then)", lasting(ends))
    } else {
        format!("{} hours", how.hours)
    };
    let session = Cert::sign(&body, person.as_ref())?;
    let out = match &how.out {
        Some(file) => Chain::File(file.clone()),
        None => Chain::Kept(crate::records::SESSION.to_owned()),
    };
    // Whole over the last: never a moment with no chain, which would stop
    // the node's config reading.
    out.write(&format!("{}\n{}", session.to_text(), text.trim()))?;
    Ok(format!(
        "{} for {lasts}: {out} (`[ca] chain`; imux call mesh.reload)",
        user.name,
    ))
}

/// `imux mesh cert …`
pub(crate) fn certs(what: &Certs) -> Result<String, String> {
    match what {
        Certs::Show { file } => {
            let text = Chain::named(file)?.read()?;
            let shown = cert::chain_from_text(&text)?
                .iter()
                .map(|cert| cert.body().map(|body| shown(&body)))
                .collect::<Result<Vec<Value>, _>>()?;
            serde_json::to_string_pretty(&shown).map_err(|err| err.to_string())
        }
    }
}

/// A certificate's body, as a person reads it.
fn shown(body: &cert::Body) -> Value {
    let hex = cert::hex;
    let key = crate::identity::PublicKey::try_decode_protobuf(&body.key).ok();
    json!({
        "kind": Kind::try_from(body.kind).map_or("?", Kind::name),
        "name": body.name,
        "serial": hex(&body.serial),
        "key": key.as_ref().map(cert::key_to_text),
        "peer": key.as_ref().map(|key| key.to_peer_id().to_string()),
        "role": body.role,
        "tags": body.tags,
        "sessions": body.sessions,
        "open": body.open,
        "publish": body.publish,
        "not_before": body.not_before,
        "not_after": body.not_after,
        "issuer": crate::identity::PeerId::from_bytes(&body.issuer).map(|issuer| issuer.to_string()).ok(),
    })
}

/// Writes a new file only its owner may read.
fn write(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    imux_kernel::dirs::private_file(path, imux_kernel::dirs::Private::New)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .map_err(|err| format!("{}: {err}", path.display()))
}
