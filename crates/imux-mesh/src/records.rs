//! Where the mesh's records are: its trust ([`Trust`]), its audit log,
//! this node's chains and the copy of the store's configuration. In imux's
//! own encrypted database ([`imux_store::state`]), or in the mesh's state
//! folder's files on a machine with no keychain, where that database
//! cannot be.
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
const CHAINS: &str = "mesh.chain";
const CONFIG: &str = "mesh.config";
/// The one name [`CONFIG`] has.
const COPY: &str = "copy";
/// The file the configuration's copy was in, and is in without the
/// database.
const COPY_FILE: &str = "config.json";

/// How the configuration names a chain kept here: `kept:NAME`.
pub const KEPT: &str = "kept:";

/// The chain `imux mesh login` keeps.
pub const SESSION: &str = "session";

/// What the chain of a joined network is kept as starts with.
pub const NETWORK: &str = "network-";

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

    /// The mesh's state folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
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

    /// The copy of the store's configuration ([`crate::stored`]), when
    /// one was kept.
    pub fn copy(&self) -> Result<Option<Value>, String> {
        let text = self.text(CONFIG, COPY, &self.dir.join(COPY_FILE))?;
        Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
    }

    /// `copy` kept in place of the one there; none, none kept.
    pub fn keep_copy(&self, copy: Option<&Value>) -> Result<(), String> {
        let file = self.dir.join(COPY_FILE);
        match copy {
            Some(copy) => self.keep_text(CONFIG, COPY, &file, &copy.to_string()),
            None => self.forget_text(CONFIG, COPY, &file),
        }
    }

    /// This node's chain kept as `name`.
    pub fn chain(&self, name: &str) -> Result<Option<String>, String> {
        self.text(CHAINS, name, &self.chain_file(name))
    }

    /// Chain `text` kept as `name`, whole over the last: never a moment
    /// with none.
    pub fn keep_chain(&self, name: &str, text: &str) -> Result<(), String> {
        let text = format!("{}\n", text.trim());
        self.keep_text(CHAINS, name, &self.chain_file(name), &text)
    }

    /// No chain kept as `name` any more.
    pub fn forget_chain(&self, name: &str) -> Result<(), String> {
        self.forget_text(CHAINS, name, &self.chain_file(name))
    }

    fn chain_file(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.chain"))
    }

    /// The text kept as `name` of `kind`; `file` is where it is without
    /// the database, and where an older imux left it.
    fn text(&self, kind: &str, name: &str, file: &Path) -> Result<Option<String>, String> {
        let text = if let Some(state) = self.database()? {
            self.move_text(&state, kind, name, file)?;
            state.get(kind, name)?.map(|kept| kept.text)
        } else {
            Some(read_kept(file).map_err(|err| format!("{}: {err}", file.display()))?)
        };
        Ok(text.filter(|text| !text.is_empty()))
    }

    fn keep_text(&self, kind: &str, name: &str, file: &Path, text: &str) -> Result<(), String> {
        if let Some(state) = self.database()? {
            // An older imux's file first: left there, it would be taken
            // for a newer one the next time.
            self.move_text(&state, kind, name, file)?;
            return state.put(kind, name, text, crate::node::now_ms());
        }
        imux_kernel::dirs::private_dir(&self.dir)
            .and_then(|()| imux_kernel::dirs::write_whole(file, text.as_bytes()))
            .map_err(|err| format!("{}: {err}", file.display()))
    }

    fn forget_text(&self, kind: &str, name: &str, file: &Path) -> Result<(), String> {
        if let Some(state) = self.database()? {
            state.delete(kind, name)?;
        }
        match std::fs::remove_file(file) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("{}: {err}", file.display()))
            }
            _ => Ok(()),
        }
    }

    /// `file`, when an older imux wrote one, put in the database over what
    /// is there (it is the later) and set aside once read back.
    fn move_text(&self, state: &State, kind: &str, name: &str, file: &Path) -> Result<(), String> {
        if !file.exists() {
            return Ok(());
        }
        let _lock = trust::lock(&self.dir)?;
        let failed = |err: std::io::Error| format!("{}: {err}", file.display());
        // Another session moved it while the lock was waited for.
        if !file.exists() {
            return Ok(());
        }
        let text = read_kept(file).map_err(failed)?;
        state.put(kind, name, &text, crate::node::now_ms())?;
        if state.get(kind, name)?.is_none_or(|kept| kept.text != text) {
            return Err(format!(
                "imux's database did not give {} back as it was",
                file.display()
            ));
        }
        set_aside(file).map_err(failed)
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

/// Where this node's chain is, as `[ca] chain` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chain {
    /// A file of the person's.
    File(PathBuf),
    /// Kept here, by this name.
    Kept(String),
}

impl Chain {
    /// What `named` names: `kept:NAME`, or a file. The path an older imux
    /// kept a chain at (`session.chain`, `network-N.chain` in the state
    /// folder) names the one kept here now, so a mesh.toml with it in
    /// still holds.
    pub fn named(named: &str) -> Result<Self, String> {
        if let Some(name) = named.strip_prefix(KEPT) {
            let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
            if name.is_empty() || !name.chars().all(plain) {
                return Err(format!("{named}: letters, digits, - and _ after {KEPT}"));
            }
            return Ok(Self::Kept(name.to_owned()));
        }
        let path = imux_kernel::dirs::expand_home(named)
            .ok_or_else(|| format!("{named}: no home folder"))?;
        let dir = crate::config::state_dir();
        Ok(match dir.and_then(|dir| ours(&path, &dir)) {
            Some(name) => Self::Kept(name),
            None => Self::File(path),
        })
    }

    /// The chain's text.
    pub fn read(&self) -> Result<String, String> {
        match self {
            Self::File(path) => std::fs::read_to_string(path).map_err(|err| err.to_string()),
            Self::Kept(name) => records()?.chain(name)?.ok_or_else(|| {
                "none kept: `imux mesh login`, or join the network again".to_owned()
            }),
        }
        .map_err(|err| format!("{self}: {err}"))
    }

    /// `text` kept as the chain, whole over the last.
    pub fn write(&self, text: &str) -> Result<(), String> {
        match self {
            Self::File(path) => {
                let text = format!("{}\n", text.trim());
                imux_kernel::dirs::write_whole(path, text.as_bytes()).map_err(|err| err.to_string())
            }
            Self::Kept(name) => records()?.keep_chain(name, text),
        }
        .map_err(|err| format!("{self}: {err}"))
    }
}

impl std::fmt::Display for Chain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File(path) => write!(f, "{}", path.display()),
            Self::Kept(name) => write!(f, "{KEPT}{name}"),
        }
    }
}

fn records() -> Result<Records, String> {
    Records::here().ok_or_else(|| "neither XDG_STATE_HOME nor HOME is set".to_owned())
}

/// The name the chain at `path` is kept by, when it is one imux itself
/// wrote into the state folder `dir`. A link there is the person's.
pub(crate) fn ours(path: &Path, dir: &Path) -> Option<String> {
    if path.parent() != Some(dir) || path.extension()? != "chain" || path.is_symlink() {
        return None;
    }
    let name = path.file_stem()?.to_str()?;
    (name == SESSION || name.starts_with(NETWORK)).then(|| name.to_owned())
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
        assert!(records.copy().is_err());
        assert!(records.keep_chain(SESSION, "one").is_err());
        assert!(!records.dir.join("session.chain").exists());
        assert!(!records.dir.join("revoked").exists(), "nothing in the open");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn an_older_imuxs_chain_and_configuration_move_in_and_a_later_one_counts() {
        let (base, records) = records("chains", true);
        let chain = records.dir.join("session.chain");
        let write = |text: &str| imux_kernel::dirs::write_whole(&chain, text.as_bytes()).unwrap();
        assert_eq!(records.chain(SESSION).unwrap(), None);
        write("one\n");
        assert_eq!(records.chain(SESSION).unwrap().unwrap(), "one\n");
        assert!(!chain.exists());
        assert!(records.dir.join("session.chain.moved").exists());
        records.keep_chain(SESSION, "two").unwrap();
        assert_eq!(records.chain(SESSION).unwrap().unwrap(), "two\n");
        assert!(!chain.exists(), "kept in the database alone");
        // An older imux's login since: the later word, until the next.
        write("three\n");
        assert_eq!(records.chain(SESSION).unwrap().unwrap(), "three\n");
        write("four\n");
        records.keep_chain(SESSION, "five").unwrap();
        assert_eq!(records.chain(SESSION).unwrap().unwrap(), "five\n");
        write("six\n");
        records.forget_chain(SESSION).unwrap();
        assert_eq!(records.chain(SESSION).unwrap(), None);

        let config = serde_json::json!({ "config": { "mdns": true } });
        std::fs::write(records.dir.join(COPY_FILE), config.to_string()).unwrap();
        assert_eq!(records.copy().unwrap(), Some(config));
        assert!(!records.dir.join(COPY_FILE).exists());
        records.keep_copy(None).unwrap();
        assert_eq!(records.copy().unwrap(), None);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_chain_is_named_by_what_keeps_it() {
        let dir = Path::new("/state/imux/mesh");
        let ours = |path: &str| ours(Path::new(path), dir);
        assert_eq!(ours("/state/imux/mesh/session.chain").unwrap(), "session");
        assert_eq!(
            ours("/state/imux/mesh/network-1f.chain").unwrap(),
            "network-1f"
        );
        assert_eq!(ours("/state/imux/mesh/web1.chain"), None, "the person's");
        assert_eq!(ours("/srv/session.chain"), None);
        let kept = Chain::named("kept:network-1f").unwrap();
        assert_eq!(kept, Chain::Kept("network-1f".to_owned()));
        assert_eq!(kept.to_string(), "kept:network-1f");
        assert_eq!(
            Chain::named("/srv/hub.chain").unwrap(),
            Chain::File("/srv/hub.chain".into())
        );
        for bad in ["kept:", "kept:../key", "kept:a/b"] {
            assert!(Chain::named(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn with_no_keychain_the_records_are_files() {
        let (base, records) = records("files", false);
        let given = trust("imux-handover-1:a");
        assert_eq!(records.join(&given).unwrap(), given);
        assert!(records.dir.join("revoked").exists());
        assert_eq!(records.trust().unwrap(), given);
        assert!(records.audit_writer().unwrap().is_none());
        records.keep_chain(SESSION, "one").unwrap();
        assert!(records.dir.join("session.chain").exists());
        assert_eq!(records.chain(SESSION).unwrap().unwrap(), "one\n");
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
