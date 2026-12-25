//! Where the mesh's records are: its trust ([`Trust`]) and its audit log,
//! in imux's own encrypted database ([`imux_store::state`]), or in the
//! mesh's state folder's files on a machine with no keychain, where that
//! database cannot be.
//!
//! In the database a trust record is a row, only ever added: two nodes
//! adding at once each add theirs, and neither takes the other's away.
//! What an older imux left in files is put in, read back, and the files
//! renamed `.moved`. One that cannot be read (a locked keychain, a line
//! that is no peer ID) is an error, never taken for fewer revocations.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use imux_kernel::dirs::{read_kept, set_aside};
use imux_kernel::keychain::Keychain;
use imux_store::state::{Kept, State};
use serde_json::Value;

use crate::trust::{self, Trust};

const REVOKED: &str = "mesh.revoked";
const REVOCATIONS: &str = "mesh.revocations";
const HANDOVERS: &str = "mesh.handovers";
const AUDIT: &str = "mesh.audit";

/// The files each trust record was in, and is in without the database.
const FILES: [&str; 3] = ["revoked", "revocations", "handovers"];

/// The audit log's files, the older first.
const LOGS: [&str; 2] = ["audit.log.1", "audit.log"];

/// How much of the audit log is kept in the database (bytes of text).
pub const AUDIT_MOST: u64 = 32 << 20;

/// The mesh's records, on this machine.
#[derive(Debug, Clone)]
pub struct Records {
    /// The mesh's state folder.
    dir: PathBuf,
    keychain: fn(&Path) -> Option<Keychain>,
}

/// What [`Records::seen`] compares: another once a record was added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// How many records the database has, and how many files an older
    /// imux wrote beside it.
    Database(u64, usize),
    /// Each file's time and size.
    Files(Vec<Option<(Option<std::time::SystemTime>, u64)>>),
}

impl Records {
    /// This machine's; none with neither `XDG_STATE_HOME` nor `HOME`.
    #[must_use]
    pub fn here() -> Option<Self> {
        #[cfg_attr(not(test), expect(clippy::unnecessary_wraps, reason = "none in tests"))]
        fn keychain(_: &Path) -> Option<Keychain> {
            #[cfg(test)]
            return None;
            #[cfg(not(test))]
            Some(Keychain::here())
        }
        crate::config::state_dir().map(|dir| Self { dir, keychain })
    }

    /// Those of the mesh's state folder `dir`, the database's key in what
    /// `keychain` gives for the folder above it.
    #[must_use]
    pub fn of(dir: &Path, keychain: fn(&Path) -> Option<Keychain>) -> Self {
        Self {
            dir: dir.to_owned(),
            keychain,
        }
    }

    /// The database, opened when it was not; none where files are used.
    fn database(&self) -> Result<Option<Arc<State>>, String> {
        let folder = self.dir.parent().unwrap_or(&self.dir);
        imux_store::kept::state(folder, self.keychain)
            .map_err(|why| format!("the mesh's records are in imux's database: {why}"))
    }

    /// The revocations and handovers held.
    pub fn trust(&self) -> Result<Trust, String> {
        self.join(&Trust::default())
    }

    /// `more` added to the revocations and handovers held: all of them
    /// now.
    pub fn join(&self, more: &Trust) -> Result<Trust, String> {
        let Some(state) = self.database()? else {
            return if *more == Trust::default() {
                Trust::read(Some(&self.dir))
            } else {
                more.keep_in(&self.dir)
            };
        };
        if self.files(&FILES).next().is_some() {
            self.move_trust(&state)?;
        }
        add(&state, more)?;
        kept(&state)
    }

    /// Those of `names` there as files in the state folder.
    fn files(&self, names: &'static [&'static str]) -> impl Iterator<Item = PathBuf> {
        names
            .iter()
            .map(|name| self.dir.join(name))
            .filter(|path| path.exists())
    }

    /// The trust files' records put in the database, and the files set
    /// aside once it gives them all back. Under the files' lock: an older
    /// imux writes them under it too.
    fn move_trust(&self, state: &State) -> Result<(), String> {
        let _lock = trust::lock(&self.dir)?;
        let filed = Trust::read(Some(&self.dir))?;
        add(state, &filed)?;
        let mut all = kept(state)?;
        let had = all.clone();
        all.join(filed);
        if all != had {
            return Err(
                "imux's database did not give the revocations back as they were".to_owned(),
            );
        }
        for path in self.files(&FILES) {
            set_aside(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        }
        Ok(())
    }

    /// What tells whether a record was added since (they are never taken
    /// away): another session's node revoked a peer, or took a list.
    /// Little to ask, every few seconds.
    pub fn seen(&self) -> Result<Seen, String> {
        if let Some(state) = self.database()? {
            let kinds = [REVOKED, REVOCATIONS, HANDOVERS];
            let held = kinds
                .iter()
                .map(|kind| state.count(kind))
                .sum::<Result<u64, String>>()?;
            return Ok(Seen::Database(held, self.files(&FILES).count()));
        }
        Ok(Seen::Files(
            FILES
                .iter()
                .map(|name| {
                    std::fs::metadata(self.dir.join(name))
                        .ok()
                        .map(|meta| (meta.modified().ok(), meta.len()))
                })
                .collect(),
        ))
    }

    /// Where the audit log is written: the database on a connection of
    /// its own, which waits for no disk; none where it is a file.
    pub(crate) fn audit_writer(&self) -> Result<Option<Log>, String> {
        let Some(shared) = self.database()? else {
            return Ok(None);
        };
        drop(shared);
        let folder = self.dir.parent().unwrap_or(&self.dir);
        let Some(keychain) = (self.keychain)(folder) else {
            return Ok(None);
        };
        let state = State::open(
            &folder.join(imux_store::kept::FOLDER),
            &keychain,
            std::time::Duration::from_secs(3),
        )?;
        state.unhurried()?;
        Ok(Some(Log {
            state,
            records: self.clone(),
        }))
    }

    /// The audit log's file, where it is one.
    pub(crate) fn audit_file(&self) -> PathBuf {
        self.dir.join("audit.log")
    }

    /// The audit log's last `most` lines, the oldest first.
    pub fn audited(&self, most: u32) -> Result<Vec<String>, String> {
        let mut lines = Vec::new();
        if let Some(state) = self.database()? {
            lines = state
                .logged(AUDIT, most)?
                .into_iter()
                .map(|kept| kept.text)
                .collect();
        }
        // Files not taken in yet (no node has run since), the older lines.
        let mut filed = Vec::new();
        for path in self.files(&LOGS) {
            let text = read_kept(&path).map_err(|err| format!("{}: {err}", path.display()))?;
            filed.extend(text.lines().map(str::to_owned));
        }
        filed.append(&mut lines);
        let first = filed
            .len()
            .saturating_sub(usize::try_from(most).unwrap_or(usize::MAX));
        Ok(filed.split_off(first))
    }
}

/// `trust`'s records put in the database, those there already left.
fn add(state: &State, trust: &Trust) -> Result<(), String> {
    let hash = |text: &str| blake3::hash(text.as_bytes()).to_hex().to_string();
    let now = crate::node::now_ms();
    for id in &trust.revoked {
        state.put_new(REVOKED, &id.to_string(), "", now)?;
    }
    for list in &trust.revocations {
        let list = trust::kept_form(list);
        state.put_new(REVOCATIONS, &hash(&list), &list, now)?;
    }
    // In the order taken, which a later one of the same key goes by.
    for (at_ms, handover) in (now..).zip(&trust.handovers) {
        let handover = handover.trim();
        state.put_new(HANDOVERS, &hash(handover), handover, at_ms)?;
    }
    Ok(())
}

/// Every trust record in the database.
fn kept(state: &State) -> Result<Trust, String> {
    let texts = |kind: &str| -> Result<Vec<String>, String> {
        Ok(state
            .all(kind)?
            .into_iter()
            .map(|(_, kept)| kept.text)
            .collect())
    };
    let revoked = state
        .names(REVOKED)?
        .iter()
        .map(|(id, _)| {
            id.parse()
                .map_err(|_| format!("imux's database: {id:?}, revoked, is no peer ID"))
        })
        .collect::<Result<_, String>>()?;
    Ok(Trust {
        revoked,
        revocations: texts(REVOCATIONS)?,
        handovers: texts(HANDOVERS)?,
    })
}

/// The audit log in the database, for its writer.
pub(crate) struct Log {
    state: State,
    records: Records,
}

impl Log {
    /// The log's files' lines put in, before any other, and the files set
    /// aside.
    pub(crate) fn move_in(&self) -> Result<(), String> {
        let _lock = trust::lock(&self.records.dir)?;
        for path in self.records.files(&LOGS) {
            let text = read_kept(&path).map_err(|err| format!("{}: {err}", path.display()))?;
            let lines: Vec<(String, u64)> = text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| {
                    let at = serde_json::from_str::<Value>(line)
                        .ok()
                        .and_then(|line| line["at_ms"].as_u64());
                    (line.to_owned(), at.unwrap_or(0))
                })
                .collect();
            self.add(&lines)?;
            let last: Vec<Kept> = self
                .state
                .logged(AUDIT, u32::try_from(lines.len()).unwrap_or(u32::MAX))?;
            if !last
                .iter()
                .map(|kept| &kept.text)
                .eq(lines.iter().map(|(text, _)| text))
            {
                return Err("the database did not give the lines back as they were".to_owned());
            }
            set_aside(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        }
        self.trim()
    }

    /// `lines`, each with when it was, added: all or none.
    pub(crate) fn add(&self, lines: &[(String, u64)]) -> Result<(), String> {
        self.state.log(AUDIT, lines)
    }

    /// Its oldest lines past [`AUDIT_MOST`] taken away.
    pub(crate) fn trim(&self) -> Result<(), String> {
        self.state.trim_log(AUDIT, AUDIT_MOST)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test fails by it")]

    use std::collections::BTreeSet;

    use super::*;
    use crate::identity::{Keypair, PeerId};

    fn id() -> PeerId {
        Keypair::generate_ed25519().public().to_peer_id()
    }

    /// A state folder of its own, and the records of its mesh; `keychain`
    /// or none.
    fn records(name: &str, keychain: bool) -> (PathBuf, Records) {
        let base = std::env::temp_dir().join(format!("imux-records-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("mesh");
        imux_kernel::dirs::private_dir(&dir).unwrap();
        imux_kernel::dirs::private_dir(&base.join("keychain")).unwrap();
        let of = if keychain {
            |base: &Path| Some(Keychain::Folder(base.join("keychain")))
        } else {
            |_: &Path| None
        };
        (base, Records::of(&dir, of))
    }

    fn trust(handover: &str) -> Trust {
        Trust {
            revoked: BTreeSet::from([id()]),
            revocations: vec![format!("list of {handover}\ncert\n")],
            handovers: vec![handover.to_owned()],
        }
    }

    #[test]
    fn the_files_records_move_to_the_database_and_none_is_lost() {
        let (base, records) = records("moves", true);
        let (filed, more) = (trust("imux-handover-1:b"), trust("imux-handover-1:a"));
        filed.keep_in(&records.dir).unwrap();
        assert_eq!(records.trust().unwrap(), filed);
        for name in FILES {
            assert!(!records.dir.join(name).exists(), "{name}");
            assert!(records.dir.join(format!("{name}.moved")).exists(), "{name}");
        }
        let seen = records.seen().unwrap();
        let all = records.join(&more).unwrap();
        assert_ne!(records.seen().unwrap(), seen);
        assert_eq!(all.revoked.len(), 2);
        assert_eq!(all.handovers, ["imux-handover-1:b", "imux-handover-1:a"]);
        // Known already: nothing added.
        let seen = records.seen().unwrap();
        assert_eq!(records.join(&filed).unwrap(), all);
        assert_eq!(records.seen().unwrap(), seen);
        // An older imux's node, running still, writes the file again.
        let late = trust("imux-handover-1:c");
        late.keep_in(&records.dir).unwrap();
        assert_ne!(records.seen().unwrap(), seen);
        assert_eq!(records.trust().unwrap().revoked.len(), 3);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn records_that_cannot_be_read_are_never_taken_for_none() {
        let (base, records) = records("unread", true);
        std::fs::write(records.dir.join("revoked"), "nope\n").unwrap();
        assert!(records.trust().unwrap_err().contains("no peer ID"));
        assert!(records.dir.join("revoked").exists(), "left to be mended");
        std::fs::remove_dir_all(&base).unwrap();

        let (base, records) = super::tests::records("locked", true);
        std::fs::write(base.join("keychain/LOCKED"), "").unwrap();
        assert!(records.trust().is_err());
        assert!(records.join(&trust("imux-handover-1:a")).is_err());
        assert!(!records.dir.join("revoked").exists(), "nothing in the open");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn with_no_keychain_the_records_are_files() {
        let (base, records) = records("files", false);
        let given = trust("imux-handover-1:a");
        assert_eq!(records.join(&given).unwrap(), given);
        assert!(records.dir.join("revoked").exists());
        assert_eq!(records.trust().unwrap(), given);
        assert!(records.audit_writer().unwrap().is_none());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_audit_logs_files_go_first_and_its_last_lines_are_given() {
        let (base, records) = records("audit", true);
        let line = |n: u32| format!("{{\"at_ms\":{n},\"n\":{n}}}");
        std::fs::write(records.dir.join("audit.log.1"), line(1) + "\n").unwrap();
        std::fs::write(records.dir.join("audit.log"), line(2) + "\n").unwrap();
        assert_eq!(records.audited(9).unwrap(), [line(1), line(2)], "files yet");
        let mut audit = crate::Audit::of(&records).unwrap();
        audit.write(&serde_json::json!({ "at_ms": 3, "n": 3 }));
        drop(audit);
        assert_eq!(records.audited(9).unwrap(), [line(1), line(2), line(3)]);
        assert_eq!(records.audited(2).unwrap(), [line(2), line(3)]);
        assert!(!records.dir.join("audit.log").exists());
        assert!(records.dir.join("audit.log.1.moved").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
