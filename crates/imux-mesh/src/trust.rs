//! What a node holds beyond its configuration: the peers revoked here
//! (`mesh.revoke`), the revocation lists taken (each the list and the
//! CA's certificate, two lines), and the handovers peers gave it (their
//! keys changed: [`crate::handover`]). Kept in imux's own database
//! ([`crate::records`]), which is there whether or not a store runs, and
//! in imux store's too while it does (`store.mesh.trust`): the first is
//! never older than the second, so a node that finds no store (stopped,
//! not up yet, another session's) never lets a revoked peer back in.
//! On a machine with no keychain they are the state folder's files
//! (`revoked`, a peer ID a line; `revocations`; `handovers`, one a line).
//!
//! Only ever added to: what is read is joined to what is known, never
//! put in its place, so no write that did not know of a revocation
//! loses it (the files' under a lock, [`Trust::keep_in`], as the store
//! joins its own), and a record that cannot be read refuses the node's
//! start rather than being taken for fewer revocations.

use std::collections::BTreeSet;
use std::path::Path;

use crate::identity::PeerId;
use serde_json::{Value, json};

/// The revocations a node holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trust {
    /// The peers revoked here.
    pub revoked: BTreeSet<PeerId>,
    /// The revocation lists taken, each its list and the CA's
    /// certificate, as text.
    pub revocations: Vec<String>,
    /// The handovers taken, each as text, in the order taken.
    pub handovers: Vec<String>,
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
        let (_, text) = read("handovers")?;
        Ok(Self {
            revoked,
            revocations: lines.chunks(2).map(|pair| pair.join("\n") + "\n").collect(),
            handovers: text
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect(),
        })
    }

    /// Joined to what the state folder `dir` keeps, and kept there: read,
    /// joined and written under the folder's lock (`trust.lock`), so two
    /// sessions writing at once each add, neither replaces. What it holds
    /// now, all of it.
    pub fn keep_in(&self, dir: &Path) -> Result<Self, String> {
        let _lock = lock(dir)?;
        let mut kept = Self::read(Some(dir))?;
        let had = kept.clone();
        kept.join(self.clone());
        if kept != had {
            kept.write(dir)?;
        }
        Ok(kept)
    }

    /// Kept in the state folder `dir`, each file written whole: a write
    /// cut short leaves it as it was. Only under its lock ([`Trust::keep_in`]).
    fn write(&self, dir: &Path) -> Result<(), String> {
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
        .map_err(|err| format!("{}: {err}", dir.join("revocations").display()))?;
        let mut text = self.handovers.join("\n");
        if !text.is_empty() {
            text.push('\n');
        }
        imux_kernel::dirs::write_whole(&dir.join("handovers"), text.as_bytes())
            .map_err(|err| format!("{}: {err}", dir.join("handovers").display()))
    }

    /// As the store keeps it.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let revoked: Vec<String> = self.revoked.iter().map(ToString::to_string).collect();
        json!({
            "revoked": revoked,
            "revocations": self.revocations,
            "handovers": self.handovers,
        })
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
            handovers: list("handovers")?,
        })
    }

    /// `other`'s revocations and handovers joined to these.
    pub fn join(&mut self, other: Self) {
        self.revoked.extend(other.revoked);
        for list in other.revocations {
            let list = kept_form(&list);
            if !self.revocations.contains(&list) {
                self.revocations.push(list);
            }
        }
        for handover in other.handovers {
            let handover = handover.trim().to_owned();
            if !self.handovers.contains(&handover) {
                self.handovers.push(handover);
            }
        }
    }
}

/// The state folder `dir`'s lock (`trust.lock`), held until dropped: who
/// writes or moves its record files has it.
pub(crate) fn lock(dir: &Path) -> Result<std::fs::File, String> {
    imux_kernel::dirs::private_dir(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let path = dir.join("trust.lock");
    let lock = imux_kernel::dirs::private_file(&path, imux_kernel::dirs::Private::Append)
        .map_err(|err| format!("{}: {err}", path.display()))?;
    lock.lock()
        .map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(lock)
}

/// A revocation list's text as it is kept, and compared: its lines, each
/// ended. The file holds the lists one after another, so a list given
/// without its last line's end (a shell's `$(cat list)`) never runs into
/// the next, nor reads back as another list each time.
#[must_use]
pub fn kept_form(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .fold(String::new(), |mut kept, line| {
            kept.push_str(line);
            kept.push('\n');
            kept
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Keypair;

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
            handovers: vec!["imux-handover-1:a".to_owned()],
        };
        assert_eq!(trust.keep_in(&dir).unwrap(), trust);
        assert_eq!(Trust::read(Some(&dir)).unwrap(), trust);
        // Kept by another that knew less: joined, never fewer.
        let other = Trust {
            revoked: BTreeSet::from([id()]),
            revocations: Vec::new(),
            handovers: vec!["imux-handover-1:b".to_owned()],
        };
        let both = other.keep_in(&dir).unwrap();
        assert_eq!(both.revoked.len(), 3);
        assert_eq!(Trust::read(Some(&dir)).unwrap(), both);
        assert_eq!(both.revocations, trust.revocations);
        assert_eq!(both.handovers, ["imux-handover-1:a", "imux-handover-1:b"]);
        assert_eq!(Trust::from_value(&trust.to_value()).unwrap(), trust);
        // A line no peer ID refuses it, never taken for fewer.
        std::fs::write(dir.join("revoked"), "nope\n").unwrap();
        assert!(Trust::read(Some(&dir)).is_err());
        assert!(Trust::from_value(&json!({ "revoked": ["nope"] })).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "tests")]
    fn sessions_keeping_at_once_lose_no_revocation() {
        let dir = std::env::temp_dir().join(format!("imux-trust-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ids: Vec<PeerId> = (0..16).map(|_| id()).collect();
        std::thread::scope(|scope| {
            for one in &ids {
                let dir = &dir;
                scope.spawn(move || {
                    let mine = Trust {
                        revoked: BTreeSet::from([*one]),
                        revocations: Vec::new(),
                        handovers: Vec::new(),
                    };
                    mine.keep_in(dir).unwrap();
                });
            }
        });
        let kept = Trust::read(Some(&dir)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kept.revoked, ids.into_iter().collect::<BTreeSet<_>>());
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "tests")]
    fn a_list_without_its_last_line_s_end_is_kept_once_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("imux-trust-end-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        imux_kernel::dirs::private_dir(&dir).unwrap();
        let given = |text: &str| Trust {
            revoked: BTreeSet::new(),
            revocations: vec![text.to_owned()],
            handovers: Vec::new(),
        };
        given("A\nB").keep_in(&dir).unwrap();
        let size = std::fs::metadata(dir.join("revocations")).unwrap().len();
        given("A\nB").keep_in(&dir).unwrap();
        given("C\nD\n").keep_in(&dir).unwrap();
        let kept = Trust::read(Some(&dir)).unwrap();
        let again = std::fs::metadata(dir.join("revocations")).unwrap().len();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kept.revocations, ["A\nB\n", "C\nD\n"]);
        assert_eq!(again, size * 2, "kept once, the next after it");
    }

    #[test]
    fn joined_never_loses_a_revocation() {
        let (one, two) = (id(), id());
        let mut known = Trust {
            revoked: BTreeSet::from([one]),
            revocations: vec!["a\n".to_owned()],
            handovers: Vec::new(),
        };
        known.join(Trust {
            revoked: BTreeSet::from([two]),
            revocations: vec!["a\n".to_owned(), "b\n".to_owned()],
            handovers: Vec::new(),
        });
        assert_eq!(known.revoked, BTreeSet::from([one, two]));
        assert_eq!(known.revocations, ["a\n", "b\n"]);
    }
}
