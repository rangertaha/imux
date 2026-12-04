//! `imux-mesh ca` and `imux-mesh cert`: the fleet's certificates made
//! and read (`docs/pki.md`). Keys here are software keys in files, mode
//! 0600, for development and CI; on a `YubiKey` they come later.

use std::path::{Path, PathBuf};

use clap::{Subcommand, ValueEnum};
use imux_mesh::cert::{self, Cert, Kind};
use imux_mesh::config;
use serde_json::{Value, json};

/// `imux-mesh ca …`
#[derive(Debug, Subcommand)]
pub(crate) enum Ca {
    /// Make a root and a fleet CA (software keys, in the CA's folder);
    /// print the root's key, for `[ca] root` in every node's mesh.toml
    Init,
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
        /// The programs it may open panes with
        #[arg(long, value_delimiter = ',')]
        open: Vec<String>,
        /// The mesh topics it may publish
        #[arg(long, value_delimiter = ',')]
        publish: Vec<String>,
        /// How long it lasts [default: 90 for a node, 365 for a person]
        #[arg(long)]
        days: Option<u64>,
    },
}

/// Whose certificate.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum Subject {
    /// A node: its libp2p key
    Node,
    /// A person: their key
    User,
}

/// `imux-mesh cert …`
#[derive(Debug, Subcommand)]
pub(crate) enum Certs {
    /// Show a chain's certificates, as JSON
    Show {
        /// The file (a certificate a line, leaf first)
        file: PathBuf,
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

/// `imux-mesh ca …`
pub(crate) fn ca(what: &Ca, dir: &Path) -> Result<String, String> {
    match what {
        Ca::Init => {
            if dir.join("ca.cert").exists() {
                return Err(format!("{}: a CA is there already", dir.display()));
            }
            // P-256, as a YubiKey holds them.
            let root = config::key_of_kind(&dir.join("root.key"), true)?;
            let ca = config::key_of_kind(&dir.join("ca.key"), true)?;
            let body = cert::body(Kind::Ca, "fleet", &ca.public(), "admin", now(), 5 * 365);
            let ca_cert = Cert::sign(&body, &root)?;
            write(&dir.join("ca.cert"), &(ca_cert.to_text() + "\n"))?;
            Ok(format!(
                "# In every node's mesh.toml; keep {} offline.\n[ca]\nroot = \"{}\"\n",
                dir.join("root.key").display(),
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
            let ca = config::key(&dir.join("ca.key"))?;
            let ca_cert = std::fs::read_to_string(dir.join("ca.cert")).map_err(|err| {
                format!(
                    "{}: {err} (imux-mesh ca init)",
                    dir.join("ca.cert").display()
                )
            })?;
            let (kind, days) = match kind {
                Subject::Node => (Kind::Node, days.unwrap_or(90)),
                Subject::User => (Kind::User, days.unwrap_or(365)),
            };
            let mut body = cert::body(kind, name, &cert::key_from_text(key)?, role, now(), days);
            body.tags.clone_from(tags);
            body.sessions.clone_from(sessions);
            body.open.clone_from(open);
            body.publish.clone_from(publish);
            Ok(format!(
                "{}\n{}",
                Cert::sign(&body, &ca)?.to_text(),
                ca_cert.trim()
            ))
        }
    }
}

/// `imux-mesh cert …`
pub(crate) fn certs(what: &Certs) -> Result<String, String> {
    match what {
        Certs::Show { file } => {
            let text = std::fs::read_to_string(file)
                .map_err(|err| format!("{}: {err}", file.display()))?;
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
    let key = libp2p::identity::PublicKey::try_decode_protobuf(&body.key).ok();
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
        "issuer": libp2p::PeerId::from_bytes(&body.issuer).map(|issuer| issuer.to_string()).ok(),
    })
}

/// Writes a new file only its owner may read.
fn write(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .map_err(|err| format!("{}: {err}", path.display()))
}
