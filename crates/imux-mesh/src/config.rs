//! The mesh's configuration (`~/.config/imux/mesh.toml`) and the node's
//! key (`$XDG_STATE_HOME/imux/mesh/key`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use imux_kernel::Role;
use libp2p::identity::Keypair;
use libp2p::{Multiaddr, PeerId};
use serde::Deserialize;

/// A peer's requests a second, at most, by default.
pub const RATE: f64 = 20.0;
/// How many requests a peer may send at once, by default.
pub const BURST: f64 = 40.0;
/// The bytes a second a peer may type, by default (a burst is sixteen
/// seconds' worth).
pub const TYPING: f64 = 4096.0;

/// The mesh's configuration: where it listens, who it lets in.
#[derive(Debug, Clone, Default)]
pub struct Config {
    /// The addresses it listens on: none, it listens on nothing.
    pub listen: Vec<Multiaddr>,
    /// The peers it allows, by name.
    pub peers: BTreeMap<String, Peer>,
}

/// A peer it allows.
#[derive(Debug, Clone)]
pub struct Peer {
    /// Its peer ID: the hash of its key.
    pub id: PeerId,
    /// What it may do here.
    pub role: Role,
    /// Where to reach it, for calls from here.
    pub addrs: Vec<Multiaddr>,
    /// Its requests a second, at most.
    pub rate: f64,
    /// How many it may send at once.
    pub burst: f64,
    /// The sessions it is an operator in (elsewhere a viewer): all, when
    /// none are named.
    pub sessions: Option<Vec<String>>,
    /// The programs it may open panes with; when named, it may type only
    /// into the panes it opened, and nothing else an operator may do.
    pub open: Option<Vec<String>>,
    /// The bytes a second it may type.
    pub typing: f64,
}

/// `mesh.toml` as written.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    listen: Vec<String>,
    #[serde(default)]
    peer: BTreeMap<String, PeerFile>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PeerFile {
    id: String,
    /// Viewer unless said: never the kernel's default role (admin, for
    /// the services the owner starts).
    #[serde(default = "viewer")]
    role: Role,
    #[serde(default)]
    addr: Vec<String>,
    rate: Option<f64>,
    burst: Option<f64>,
    sessions: Option<Vec<String>>,
    open: Option<Vec<String>>,
    typing: Option<f64>,
}

const fn viewer() -> Role {
    Role::Viewer
}

impl Config {
    /// The configuration in `text`, checked: every address and peer ID
    /// well formed, no peer named twice.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|err| err.to_string())?;
        let listen = file
            .listen
            .iter()
            .map(|addr| {
                addr.parse()
                    .map_err(|err| format!("listen {addr:?}: {err}"))
            })
            .collect::<Result<_, String>>()?;
        let mut peers = BTreeMap::new();
        for (name, peer) in file.peer {
            let id: PeerId = peer
                .id
                .parse()
                .map_err(|err| format!("peer.{name}: id {:?}: {err}", peer.id))?;
            if let Some((other, _)) = peers.iter().find(|(_, known): &(_, &Peer)| known.id == id) {
                return Err(format!("peer.{name}: the same id as peer.{other}"));
            }
            let addrs = peer
                .addr
                .iter()
                .map(|addr| {
                    addr.parse()
                        .map_err(|err| format!("peer.{name}: addr {addr:?}: {err}"))
                })
                .collect::<Result<_, String>>()?;
            let (rate, burst) = (peer.rate.unwrap_or(RATE), peer.burst.unwrap_or(BURST));
            let typing = peer.typing.unwrap_or(TYPING);
            if !(rate > 0.0 && burst >= 1.0 && typing > 0.0) {
                return Err(format!(
                    "peer.{name}: rate and typing must be above 0, burst at least 1"
                ));
            }
            if let Some(open) = &peer.open
                && open.iter().any(|program| program.trim().is_empty())
            {
                return Err(format!("peer.{name}: open names programs"));
            }
            peers.insert(
                name,
                Peer {
                    id,
                    role: peer.role,
                    addrs,
                    rate,
                    burst,
                    sessions: peer.sessions,
                    open: peer.open,
                    typing,
                },
            );
        }
        Ok(Self { listen, peers })
    }

    /// The configuration at `path`: none when there is no file (the mesh
    /// is off).
    pub fn load(path: &Path) -> Result<Option<Self>, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text)
                .map(Some)
                .map_err(|err| format!("{}: {err}", path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!("{}: {err}", path.display())),
        }
    }

    /// The peer named `name` (or with peer ID `name`).
    #[must_use]
    pub fn peer(&self, name: &str) -> Option<(&str, &Peer)> {
        self.peers
            .iter()
            .find(|(known, peer)| *known == name || peer.id.to_string() == name)
            .map(|(known, peer)| (known.as_str(), peer))
    }

    /// The name of the peer with `id`.
    #[must_use]
    pub fn name_of(&self, id: &PeerId) -> Option<&str> {
        self.peers
            .iter()
            .find(|(_, peer)| peer.id == *id)
            .map(|(name, _)| name.as_str())
    }
}

/// `~/.config/imux/mesh.toml`, under `$XDG_CONFIG_HOME` when it is set.
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|config| config.join("imux/mesh.toml"))
}

/// The mesh's state folder: `$XDG_STATE_HOME/imux/mesh`, else
/// `~/.local/state/imux/mesh`.
#[must_use]
pub fn state_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .map(|state| state.join("imux/mesh"))
}

/// The node's key at `path`, made (Ed25519, mode 0600) when there is
/// none. A key others may read is refused, as ssh refuses one.
pub fn key(path: &Path) -> Result<Keypair, String> {
    let shown = path.display();
    match std::fs::read(path) {
        Ok(bytes) => {
            refuse_open(path)?;
            Keypair::from_protobuf_encoding(&bytes).map_err(|err| format!("{shown}: {err}"))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let key = Keypair::generate_ed25519();
            let bytes = key
                .to_protobuf_encoding()
                .map_err(|err| format!("{shown}: {err}"))?;
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
            }
            write_private(path, &bytes).map_err(|err| format!("{shown}: {err}"))?;
            Ok(key)
        }
        Err(err) => Err(format!("{shown}: {err}")),
    }
}

#[cfg(unix)]
#[expect(clippy::verbose_bit_mask, reason = "permission bits, read as such")]
fn refuse_open(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(path)
        .map_err(|err| format!("{}: {err}", path.display()))?
        .permissions()
        .mode();
    // Group's and others' bits: none.
    if mode & 0o077 == 0 {
        Ok(())
    } else {
        Err(format!(
            "{}: others may read this key (mode {:o}): chmod 600 it",
            path.display(),
            mode & 0o777
        ))
    }
}

#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "the same as on unix")]
fn refuse_open(_: &Path) -> Result<(), String> {
    Ok(())
}

/// Writes a new file only its owner may read.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;

    #[test]
    fn peers_are_read_and_checked() {
        let one = Keypair::generate_ed25519().public().to_peer_id();
        let config = Config::parse(&format!(
            "listen = [\"/ip4/0.0.0.0/udp/4001/quic-v1\"]\n\
             [peer.laptop]\nid = \"{one}\"\nrole = \"operator\"\n\
             addr = [\"/ip4/10.0.0.2/udp/4001/quic-v1\"]\nrate = 5.0\n"
        ))
        .unwrap();
        let (name, peer) = config.peer("laptop").unwrap();
        assert_eq!(
            (name, peer.role, peer.rate, peer.burst),
            ("laptop", Role::Operator, 5.0, BURST)
        );
        assert_eq!(config.peer(&one.to_string()).unwrap().0, "laptop");
        assert_eq!(config.name_of(&one), Some("laptop"));

        // A viewer unless said; nothing unknown, nothing malformed.
        let viewer = Config::parse(&format!("[peer.dash]\nid = \"{one}\"\n")).unwrap();
        assert_eq!(viewer.peers["dash"].role, Role::Viewer);
        assert!(viewer.listen.is_empty(), "listens on nothing unless told");
        for bad in [
            "[peer.x]\nid = \"nope\"\n".to_owned(),
            format!("[peer.x]\nid = \"{one}\"\nrole = \"root\"\n"),
            format!("[peer.x]\nid = \"{one}\"\n[peer.y]\nid = \"{one}\"\n"),
            format!("[peer.x]\nid = \"{one}\"\nrate = 0.0\n"),
            format!("[peer.x]\nid = \"{one}\"\nsudo = true\n"),
            "listen = [\"0.0.0.0:4001\"]\n".to_owned(),
        ] {
            assert!(Config::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_key_is_made_once_and_kept_private() {
        let dir = std::env::temp_dir().join(format!("imux-mesh-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("mesh/key");
        let made = key(&path).unwrap();
        assert_eq!(
            key(&path).unwrap().public(),
            made.public(),
            "the same key again"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let meta = std::fs::metadata(&path).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(key(&path).unwrap_err().contains("chmod 600"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
