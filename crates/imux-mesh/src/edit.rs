//! `imux-mesh config` and `imux-mesh peer`: the mesh's configuration as
//! the store keeps it, shown and changed through the session's mesh node
//! (`mesh.config`, `mesh.configure`), which checks it and takes it at
//! once. Without a store, mesh.toml is the configuration, edited as a
//! file.

use std::path::Path;

use clap::Subcommand;
use imux_mesh::stored;
use serde_json::{Value, json};

/// What `imux-mesh config` does.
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

/// What `imux-mesh peer` does.
#[derive(Debug, Subcommand)]
pub(crate) enum PeerWhat {
    /// Add a peer, or change one: what is given replaces what it had, the
    /// rest kept
    Add {
        /// Its name
        name: String,
        /// Its peer ID (`imux-mesh id` there)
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

/// `imux-mesh config …`.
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

/// `imux-mesh peer …`.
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
