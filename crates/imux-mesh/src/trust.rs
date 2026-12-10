//! What a node holds beyond its configuration: the peers revoked here
//! (`mesh.revoke`), and the revocation lists taken (each the list and the
//! CA's certificate, two lines). Kept in imux store's database while it
//! runs (`store.mesh.trust`); in the state folder's files (`revoked`, a
//! peer ID a line; `revocations`) only when no store answers.
//!
//! Only ever added to: what is read is joined to what is known, never
//! put in its place, so no write that did not know of a revocation
//! loses it, and a record that cannot be read refuses the node's start
//! rather than being taken for fewer revocations.

use std::collections::BTreeSet;
use std::path::Path;

use libp2p::PeerId;
use serde_json::{Value, json};

/// The revocations a node holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trust {
    /// The peers revoked here.
    pub revoked: BTreeSet<PeerId>,
    /// The revocation lists taken, each its list and the CA's
    /// certificate, as text.
    pub revocations: Vec<String>,
}

impl Trust {
    /// What the state folder `dir` keeps: none, nothing.
    pub fn read(dir: Option<&Path>) -> Result<Self, String> {
        let Some(dir) = dir else {
            return Ok(Self::default());
        };
        let read = |name: &str| {
            let path = dir.join(name);
            imux_kernel::dirs::read_kept(&path)
                .map_err(|err| format!("{}: {err}", path.display()))
                .map(|text| (path, text))
        };
        let (path, text) = read("revoked")?;
        let revoked = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| {
                line.parse().map_err(|_| {
                    format!("{}: {line:?} is no peer ID: mend it first", path.display())
                })
            })
            .collect::<Result<_, String>>()?;
        let (_, text) = read("revocations")?;
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        Ok(Self {
            revoked,
            revocations: lines.chunks(2).map(|pair| pair.join("\n") + "\n").collect(),
        })
    }

    /// Kept in the state folder `dir`, each file written whole: a write
    /// cut short leaves it as it was.
    pub fn write(&self, dir: &Path) -> Result<(), String> {
        let revoked: Vec<String> = self.revoked.iter().map(ToString::to_string).collect();
        let mut text = revoked.join("\n");
        if !text.is_empty() {
            text.push('\n');
        }
        imux_kernel::dirs::write_whole(&dir.join("revoked"), text.as_bytes())
            .map_err(|err| format!("{}: {err}", dir.join("revoked").display()))?;
        imux_kernel::dirs::write_whole(
            &dir.join("revocations"),
            self.revocations.concat().as_bytes(),
        )
        .map_err(|err| format!("{}: {err}", dir.join("revocations").display()))
    }

    /// As the store keeps it.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let revoked: Vec<String> = self.revoked.iter().map(ToString::to_string).collect();
        json!({ "revoked": revoked, "revocations": self.revocations })
    }

    /// As the store keeps it, read strictly.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let list = |key: &str| -> Result<Vec<String>, String> {
            match &value[key] {
                Value::Null => Ok(Vec::new()),
                Value::Array(items) => items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .map(str::to_owned)
                            .ok_or_else(|| format!("the store's {key}: a list of text"))
                    })
                    .collect(),
                _ => Err(format!("the store's {key}: a list of text")),
            }
        };
        let revoked = list("revoked")?
            .iter()
            .map(|id| {
                id.parse()
                    .map_err(|_| format!("the store's revoked: {id:?} is no peer ID"))
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            revoked,
            revocations: list("revocations")?,
        })
    }

    /// `other`'s revocations joined to these.
    pub fn join(&mut self, other: Self) {
        self.revoked.extend(other.revoked);
        for list in other.revocations {
            if !self.revocations.contains(&list) {
                self.revocations.push(list);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libp2p::identity::Keypair;

    fn id() -> PeerId {
        Keypair::generate_ed25519().public().to_peer_id()
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "tests")]
    fn kept_in_files_and_in_the_store_alike() {
        let dir = std::env::temp_dir().join(format!("imux-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        imux_kernel::dirs::private_dir(&dir).unwrap();
        assert_eq!(
            Trust::read(Some(&dir)).unwrap(),
            Trust::default(),
            "none yet"
        );
        let trust = Trust {
            revoked: BTreeSet::from([id(), id()]),
            revocations: vec!["list\ncert\n".to_owned()],
        };
        trust.write(&dir).unwrap();
        assert_eq!(Trust::read(Some(&dir)).unwrap(), trust);
        assert_eq!(Trust::from_value(&trust.to_value()).unwrap(), trust);
        // A line no peer ID refuses it, never taken for fewer.
        std::fs::write(dir.join("revoked"), "nope\n").unwrap();
        assert!(Trust::read(Some(&dir)).is_err());
        assert!(Trust::from_value(&json!({ "revoked": ["nope"] })).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn joined_never_loses_a_revocation() {
        let (one, two) = (id(), id());
        let mut known = Trust {
            revoked: BTreeSet::from([one]),
            revocations: vec!["a\n".to_owned()],
        };
        known.join(Trust {
            revoked: BTreeSet::from([two]),
            revocations: vec!["a\n".to_owned(), "b\n".to_owned()],
        });
        assert_eq!(known.revoked, BTreeSet::from([one, two]));
        assert_eq!(known.revocations, ["a\n", "b\n"]);
    }
}
