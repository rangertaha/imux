//! What a backup takes of the mesh besides its files: which of the
//! keychain's secrets are this machine's, as its files and configuration
//! name them.

use std::path::Path;

use crate::identity::PeerId;
use crate::keychain::NAMED;
use crate::{join, vault};

/// The keychain's entries the state folder `dir` names (the node's key,
/// one a rotation has made, the CAs') and `configs` do (networks' keys,
/// `keychain:NAME`): sorted, each once.
#[must_use]
pub fn secrets(dir: &Path, configs: &[String]) -> Vec<String> {
    let id =
        |path: &Path| -> Option<PeerId> { std::fs::read_to_string(path).ok()?.trim().parse().ok() };
    let mut names: Vec<String> = [vault::NODE_ID, vault::NEXT]
        .iter()
        .filter_map(|file| id(&dir.join(file)))
        .map(vault::entry)
        .collect();
    let cas = std::fs::read_dir(dir.join("ca")).into_iter().flatten();
    names.extend(
        cas.flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "id"))
            .filter_map(|path| id(&path))
            .map(vault::ca_entry),
    );
    for config in configs {
        // A config's text, not its fields: a `pnet` commented out for now
        // names a key worth keeping too.
        names.extend(config.split(NAMED).skip(1).filter_map(|rest| {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
                .unwrap_or(rest.len());
            (end > 0).then(|| join::entry(&rest[..end]))
        }));
    }
    names.sort();
    names.dedup();
    names
}

/// Whether a key here is sealed to a token: a backup has it sealed, and
/// only the same token opens it.
#[must_use]
pub fn sealed(dir: &Path) -> bool {
    dir.join(vault::UNLOCK).exists()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test fails by it")]

    use super::*;

    #[test]
    fn the_secrets_named_by_files_and_configs_are_found() {
        let dir = std::env::temp_dir().join(format!("imux-mesh-backup-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("ca")).unwrap();
        let id = || {
            crate::identity::Keypair::generate_ed25519()
                .public()
                .to_peer_id()
        };
        let (node, ca) = (id(), id());
        std::fs::write(dir.join("node.id"), format!("{node}\n")).unwrap();
        std::fs::write(dir.join("node.next"), "imux-sealed-1:piv:abc").unwrap();
        std::fs::write(dir.join("ca/ca.id"), format!("{ca}\n")).unwrap();
        let toml = "# pnet = \"keychain:network-1\"\npnet = \"keychain:network-2f\"\n".to_owned();
        let json = r#"{"pnet":"keychain:network-2f"}"#.to_owned();
        assert_eq!(
            secrets(&dir, &[toml, json]),
            [
                format!("mesh/ca/{ca}"),
                "mesh/network/network-1".to_owned(),
                "mesh/network/network-2f".to_owned(),
                format!("mesh/node/{node}"),
            ]
        );
        assert!(!sealed(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
