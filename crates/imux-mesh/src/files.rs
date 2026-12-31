//! Files from one node to another (`imux cp`, `imux mesh cp`), content
//! addressed: each file cut where its content says (`FastCDC`, so an edit
//! moves only the cuts near it), each chunk named by its BLAKE3 hash. The
//! side that sends lists a tree's entries, each file's chunks with them;
//! the side that receives asks only for the chunks it has nowhere else
//! (the file it replaces, a copy cut short before), checks each one's
//! hash as it lands, and writes the file in order under a name of its own,
//! renamed over the target once whole. Whichever side opened the stream,
//! the one that receives drives it.
//!
//! The frames ([`crate::wire::send_frame`]), after the stream's header and
//! answer: the sender's [`ENTRY`] (JSON), for a file its [`CHUNKS`] (an
//! empty one ends them), the receiver's [`WANT`]s (an empty one ends them),
//! the sender's [`DATA`] for each wanted; at the end the sender's [`END`]
//! and the receiver's [`DONE`] (what came, what was there, what was
//! refused). Either side's [`FAIL`] ends it.

use std::collections::{HashMap, HashSet};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Component, Path, PathBuf};

use futures::{AsyncRead, AsyncWrite};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::wire;

/// The smallest chunk: one file's content is cut no finer.
pub const MIN: u32 = 16 * 1024;
/// The chunk size aimed at.
pub const AVG: u32 = 64 * 1024;
/// The largest chunk. The same three everywhere: chunks are reused only
/// between nodes that cut the same way.
pub const MAX: u32 = 256 * 1024;
/// The most chunks one file is taken in (a list of about 400 MB held):
/// at least 128 GiB, cut at its smallest.
pub const MOST_CHUNKS: usize = 1 << 23;

/// An entry: a file, a folder or a link (JSON).
pub const ENTRY: u8 = 1;
/// A file's chunks, each its hash and length (36 bytes); empty: the last.
pub const CHUNKS: u8 = 2;
/// The chunks wanted, each its hash (32 bytes); empty: the round's
/// last. A file's wants come in rounds, each answered before the next;
/// a round with none wanted ends the file.
pub const WANT: u8 = 3;
/// A wanted chunk: its hash, then its bytes.
pub const DATA: u8 = 4;
/// The sender's last frame: `{"files", "bytes", "refused",
/// "refused_more"}`, the last two what it could not send ([`Done`]).
pub const END: u8 = 5;
/// The receiver's last frame: what it took ([`Done`]).
pub const DONE: u8 = 6;
/// Either side's failure: `{"error"}`.
pub const FAIL: u8 = 7;
/// A chunk asked of another node ([`serve_chunks`]) that it does not
/// have: its hash.
pub const NONE: u8 = 8;

/// The tree's size, the sender's first frame: `{"files", "bytes"}`.
pub const SIZE: u8 = 9;

/// How far a transfer is: the bytes done of the tree's, told each time
/// they change (the one told keeps its own pace).
pub struct Tally {
    done: std::sync::atomic::AtomicU64,
    total: std::sync::atomic::AtomicU64,
    tell: Box<dyn Fn(u64, u64) + Send + Sync>,
}

impl Tally {
    /// A tally telling `tell` (done, total).
    pub fn new(tell: impl Fn(u64, u64) + Send + Sync + 'static) -> Self {
        Self {
            done: std::sync::atomic::AtomicU64::new(0),
            total: std::sync::atomic::AtomicU64::new(0),
            tell: Box::new(tell),
        }
    }

    /// The bytes done so far set, and told (a total of none: going on).
    pub fn set(&self, done: u64) {
        self.done.store(done, std::sync::atomic::Ordering::Relaxed);
        self.told();
    }

    /// The bytes done so far.
    #[must_use]
    pub fn done(&self) -> u64 {
        self.done.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// What it tells, as a test calls it.
    #[cfg(test)]
    pub(crate) fn tell_for_tests(&self) -> &(dyn Fn(u64, u64) + Send + Sync) {
        &*self.tell
    }

    fn told(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        (self.tell)(self.done.load(Relaxed), self.total.load(Relaxed));
    }
}

/// A transfer's tally, if anyone watches it.
pub type Tallied = Option<std::sync::Arc<Tally>>;

fn tally_total(tally: &Tallied, total: u64) {
    if let Some(tally) = tally {
        tally
            .total
            .store(total, std::sync::atomic::Ordering::Relaxed);
        tally.told();
    }
}

fn tally_add(tally: &Tallied, bytes: u64) {
    if let Some(tally) = tally {
        tally
            .done
            .fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
        tally.told();
    }
}

fn tally_set(tally: &Tallied, done: u64) {
    if let Some(tally) = tally {
        tally.done.store(done, std::sync::atomic::Ordering::Relaxed);
        tally.told();
    }
}

/// The most hashes one round asks for: a file's wants past it come in more
/// rounds (few in tests, for them to).
const MOST_ROUND: usize = if cfg!(test) { 64 } else { 1 << 20 };

/// What each entry landed counts against a transfer's most bytes, besides
/// its content: a block on the disk.
const ENTRY_COST: u64 = 4096;

/// A stream both ways: the main one, or another node's.
pub trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

/// Other nodes a file's chunks are asked of too ([`serve_chunks`]): one
/// that fails is asked no more.
pub type Others = Vec<Option<Box<dyn Duplex>>>;

/// Most chunks a [`CHUNKS`] frame lists, most hashes a [`WANT`] does.
const PER_FRAME: usize = 16 * 1024;

/// The smallest file whose chunks are looked for in the index, and kept
/// there: a smaller one costs more to look up than to send.
const INDEXED: u64 = 1 << 20;

/// Where a chunk was, as an index says: the file, where in it, and the
/// file as it was then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The file.
    pub path: PathBuf,
    /// The chunk in it.
    pub chunk: Chunk,
    /// The file as it was when its chunks were kept.
    pub stamp: Stamp,
}

/// A file as it is: its size, when it was changed, its inode. One whose
/// stamp changed is not the file an index kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    /// Its size in bytes.
    pub size: u64,
    /// When it was last changed, in nanoseconds since 1970.
    pub mtime_ns: i64,
    /// Its inode (0 where there is none).
    pub inode: u64,
}

impl Stamp {
    /// The file at `path` as it is now.
    #[must_use]
    pub fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        let mtime_ns = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|since| i64::try_from(since.as_nanos()).ok())?;
        #[cfg(unix)]
        let inode = std::os::unix::fs::MetadataExt::ino(&meta);
        #[cfg(not(unix))]
        let inode = 0;
        Some(Self {
            size: meta.len(),
            mtime_ns,
            inode,
        })
    }
}

/// Where chunks are on this machine, in any file: what a copy reuses
/// beyond the file it replaces. Only a help: one that answers nothing
/// costs a copy nothing but the chunks it then asks for.
pub trait Index: Send + Sync {
    /// Where each of `hashes` was kept, those it knows.
    fn find(&self, hashes: &[Hash]) -> Vec<(Hash, Place)>;
    /// File `path` (as `stamp`) is made of `chunks`.
    fn keep(&self, path: &Path, stamp: Stamp, chunks: &[Chunk]);
}

/// `index` as a peer's copy here may use it: only chunks in files inside
/// `shares`' folders, as [`serve_chunks`] gives them, never one of a file
/// kept elsewhere (a peer that knows its hashes would have it written
/// where it may read it).
#[must_use]
pub fn within(index: Indexed, shares: &Shares) -> Indexed {
    let index = index?;
    Some(std::sync::Arc::new(Within {
        index,
        shares: shares.clone(),
    }))
}

/// An index seen through a node's shares ([`within`]).
struct Within {
    index: std::sync::Arc<dyn Index>,
    shares: Shares,
}

impl Index for Within {
    fn find(&self, hashes: &[Hash]) -> Vec<(Hash, Place)> {
        self.index
            .find(hashes)
            .into_iter()
            .filter_map(|(hash, mut place)| {
                let real = self.shares.resolve(place.path.to_str()?, false).ok()?;
                place.path = real;
                Some((hash, place))
            })
            .collect()
    }

    fn keep(&self, path: &Path, stamp: Stamp, chunks: &[Chunk]) {
        self.index.keep(path, stamp, chunks);
    }
}

/// The index the store keeps (`store.chunks.*`), asked through the imux
/// program for session `session`. No store answering: asked no more.
pub struct StoreIndex {
    imux: PathBuf,
    session: Option<String>,
    off: std::sync::atomic::AtomicBool,
}

impl StoreIndex {
    /// The store's, through `imux` for `session`.
    #[must_use]
    pub const fn new(imux: PathBuf, session: Option<String>) -> Self {
        Self {
            imux,
            session,
            off: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn call(&self, method: &str, params: &Value) -> Option<Value> {
        use std::sync::atomic::Ordering;
        if self.off.load(Ordering::Relaxed) {
            return None;
        }
        match crate::stored::call(&self.imux, self.session.as_deref(), method, params) {
            Ok(answer) => Some(answer),
            Err(err) => {
                if crate::stored::absent(&err) || err.contains("no session") {
                    self.off.store(true, Ordering::Relaxed);
                }
                None
            }
        }
    }
}

fn hex(hash: &Hash) -> String {
    use std::fmt::Write as _;
    hash.iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

fn unhex(text: &str) -> Option<Hash> {
    let mut hash = [0; 32];
    if text.len() != 64 {
        return None;
    }
    for (at, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(at * 2..at * 2 + 2)?, 16).ok()?;
    }
    Some(hash)
}

impl StoreIndex {
    /// Where each of `hashes`, one call's, is.
    fn find_some(&self, hashes: &[Hash]) -> Vec<(Hash, Place)> {
        let asked: Vec<String> = hashes.iter().map(hex).collect();
        let Some(answer) = self.call("store.chunks.find", &json!({ "hashes": asked })) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for (hash, place) in answer["found"].as_object().into_iter().flatten() {
            let number = |key: &str| place[key].as_i64();
            let (
                Some(hash),
                Some(path),
                Some(offset),
                Some(len),
                Some(size),
                Some(mtime_ns),
                Some(inode),
            ) = (
                unhex(hash),
                place["path"].as_str(),
                number("offset").and_then(|n| u64::try_from(n).ok()),
                number("len").and_then(|n| u32::try_from(n).ok()),
                number("size").and_then(|n| u64::try_from(n).ok()),
                number("mtime_ns"),
                number("inode").and_then(|n| u64::try_from(n).ok()),
            )
            else {
                continue;
            };
            found.push((
                hash,
                Place {
                    path: PathBuf::from(path),
                    chunk: Chunk { hash, offset, len },
                    stamp: Stamp {
                        size,
                        mtime_ns,
                        inode,
                    },
                },
            ));
        }
        found
    }
}

impl Index for StoreIndex {
    fn find(&self, hashes: &[Hash]) -> Vec<(Hash, Place)> {
        // The store takes so many a call.
        hashes
            .chunks(32 * 1024)
            .flat_map(|some| self.find_some(some))
            .collect()
    }

    fn keep(&self, path: &Path, stamp: Stamp, chunks: &[Chunk]) {
        let Some(path) = path.to_str() else {
            return;
        };
        let listed: Vec<Value> = chunks
            .iter()
            .map(|chunk| json!([hex(&chunk.hash), chunk.offset, chunk.len]))
            .collect();
        let _ = self.call(
            "store.chunks.keep",
            &json!({
                "path": path,
                "size": stamp.size,
                "mtime_ns": stamp.mtime_ns,
                "inode": stamp.inode,
                "chunks": listed,
            }),
        );
    }
}

/// The index, if any, a side keeps and looks in.
pub type Indexed = Option<std::sync::Arc<dyn Index>>;

/// To `found`, the places `index` knows of the chunks of `chunks` it
/// lacks, in other files: each taken only while its file is as it was
/// kept (its hash checked again as it is read). A file smaller than
/// [`INDEXED`] is not looked for.
async fn found_elsewhere(
    index: &Indexed,
    chunks: &[Chunk],
    found: &mut HashMap<Hash, (PathBuf, Chunk)>,
) -> Result<(), String> {
    let size: u64 = chunks.iter().map(|chunk| u64::from(chunk.len)).sum();
    let missing: Vec<Hash> = chunks
        .iter()
        .map(|chunk| chunk.hash)
        .filter(|hash| !found.contains_key(hash))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let Some(index) = index.clone() else {
        return Ok(());
    };
    if missing.is_empty() || size < INDEXED {
        return Ok(());
    }
    let places = blocking(move || Ok(index.find(&missing))).await?;
    for (hash, place) in places {
        if Stamp::of(&place.path) == Some(place.stamp) {
            found.entry(hash).or_insert((place.path, place.chunk));
        }
    }
    Ok(())
}

/// Keeps file `path`'s `chunks` in `index` when it is large enough to.
async fn keep_in(index: &Indexed, path: &Path, chunks: &[Chunk]) {
    let Some(index) = index.clone() else {
        return;
    };
    let size: u64 = chunks.iter().map(|chunk| u64::from(chunk.len)).sum();
    if size < INDEXED {
        return;
    }
    let (path, chunks) = (path.to_path_buf(), chunks.to_vec());
    let _ = blocking(move || {
        if let Some(stamp) = Stamp::of(&path) {
            index.keep(&path, stamp, &chunks);
        }
        Ok(())
    })
    .await;
}

/// A chunk's hash.
pub type Hash = [u8; 32];

/// A name in a tree sent: a path relative to where the tree lands, each
/// part a plain name (no `..`, no `.`, nothing absolute, no `\`), so a
/// write never lands outside it. Only made checked ([`Name::parse`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name(String);

impl Name {
    /// `text` as a name, when it is one.
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = |why: &str| Err(format!("{text:?}: {why}"));
        if text.is_empty() || text.len() > 4096 {
            return bad("not a name");
        }
        if text.contains(['\\', '\0']) {
            return bad("a name holds no \\ or NUL");
        }
        for part in text.split('/') {
            if part.is_empty() || part == "." || part == ".." {
                return bad("each part a plain name (no .., no ., nothing absolute)");
            }
            // A drive (`C:`) or a Windows stream (`a:b`): never a plain name.
            if part.contains(':') {
                return bad("a name holds no :");
            }
        }
        Ok(Self(text.to_owned()))
    }

    /// Its first part (the tree's root) and the rest, if any.
    fn split_root(&self) -> (&str, Option<&str>) {
        match self.0.split_once('/') {
            Some((root, rest)) => (root, Some(rest)),
            None => (&self.0, None),
        }
    }

    /// As text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A file: its content in chunks.
    File,
    /// A folder.
    Dir,
    /// A symbolic link: its target as it is.
    Link,
}

/// An entry of a tree, as sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its name in the tree ([`Name`]).
    pub name: String,
    /// What it is.
    pub kind: Kind,
    /// Whether it may be run (a file's executable bit): the one mode kept.
    #[serde(default)]
    pub exec: bool,
    /// A file's size in bytes.
    #[serde(default)]
    pub size: u64,
    /// A link's target, as it is: never followed here or there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// A chunk of a file: its hash, where it starts, how long it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk {
    /// Its BLAKE3 hash.
    pub hash: Hash,
    /// Where it starts in its file.
    pub offset: u64,
    /// How many bytes.
    pub len: u32,
}

/// The chunks of the file at `path`, cut by content, each hashed.
pub fn chunks_of(path: &Path) -> Result<Vec<Chunk>, String> {
    let file = std::fs::File::open(path).map_err(|err| format!("{}: {err}", path.display()))?;
    chunks_in(file, path)
}

/// The chunks of `file` (at `path`, to say), cut by content, each hashed.
fn chunks_in(file: std::fs::File, path: &Path) -> Result<Vec<Chunk>, String> {
    let mut chunks = Vec::new();
    for cut in fastcdc::v2020::StreamCDC::new(file, MIN as usize, AVG as usize, MAX as usize) {
        let cut = cut.map_err(|err| format!("{}: {err}", path.display()))?;
        chunks.push(Chunk {
            hash: *blake3::hash(&cut.data).as_bytes(),
            offset: cut.offset,
            len: u32::try_from(cut.length).map_err(|err| err.to_string())?,
        });
    }
    Ok(chunks)
}

/// A tree walked: its entries, each with where it is here, and why each
/// left out was.
pub type Walked = (Vec<(Entry, PathBuf)>, Vec<String>);

/// The tree at `root` (a file, a folder or a link), each entry named
/// from `root`'s own name, with where it is here, and those it cannot
/// send (a name no [`Name`], a socket, a device), each with why. Links
/// are listed, never followed.
pub fn walk(root: &Path) -> Result<Walked, String> {
    walk_as(root, None)
}

/// The last name of `path` as it is written: none for `.`, `..` or `~`,
/// which name no file.
pub(crate) fn name_of(path: &str) -> Option<String> {
    if path.trim_end_matches('/') == "~" {
        return None;
    }
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
}

/// [`walk`], `root` sent by the name `named`, else its own.
fn walk_as(root: &Path, named: Option<&str>) -> Result<Walked, String> {
    let base = named
        .or_else(|| root.file_name().and_then(|name| name.to_str()))
        .ok_or_else(|| format!("{}: no name to send it by", root.display()))?;
    Name::parse(base)?;
    let mut found = Vec::new();
    let mut skipped = Vec::new();
    let mut todo = vec![(base.to_owned(), root.to_path_buf())];
    while let Some((name, path)) = todo.pop() {
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            // One of the tree's gone since: the rest is sent.
            Err(err) if path != root => {
                skipped.push(format!("{name}: not sent: {err}"));
                continue;
            }
            Err(err) => return Err(format!("{}: {err}", path.display())),
        };
        let kind = meta.file_type();
        if kind.is_symlink() {
            let target = match std::fs::read_link(&path) {
                Ok(target) => {
                    let Some(target) = target.to_str() else {
                        skipped.push(format!("{name}: not sent: its target is not UTF-8"));
                        continue;
                    };
                    target.to_owned()
                }
                Err(err) => {
                    skipped.push(format!("{name}: not sent: {err}"));
                    continue;
                }
            };
            found.push((
                Entry {
                    name,
                    kind: Kind::Link,
                    exec: false,
                    size: 0,
                    target: Some(target),
                },
                path,
            ));
        } else if kind.is_dir() {
            let mut children: Vec<(String, PathBuf)> = Vec::new();
            let listed = match std::fs::read_dir(&path) {
                Ok(listed) => listed,
                Err(err) if path != root => {
                    skipped.push(format!("{name}: not sent: {err}"));
                    continue;
                }
                Err(err) => return Err(format!("{}: {err}", path.display())),
            };
            for child in listed.flatten() {
                // Said, not left out unsaid: a copy that skips a file
                // says so.
                let Some(file) = child.file_name().to_str().map(str::to_owned) else {
                    skipped.push(format!(
                        "{}: not sent: its name is not UTF-8",
                        child.path().display()
                    ));
                    continue;
                };
                if let Err(why) = Name::parse(&file) {
                    skipped.push(format!("{name}/{file}: not sent: {why}"));
                    continue;
                }
                children.push((format!("{name}/{file}"), child.path()));
            }
            // Taken off the end: sorted backwards, sent in order.
            children.sort_by(|a, b| b.0.cmp(&a.0));
            found.push((
                Entry {
                    name,
                    kind: Kind::Dir,
                    exec: false,
                    size: 0,
                    target: None,
                },
                path,
            ));
            todo.extend(children);
        } else if kind.is_file() {
            found.push((
                Entry {
                    name,
                    kind: Kind::File,
                    exec: executable(&meta),
                    size: meta.len(),
                    target: None,
                },
                path,
            ));
        } else {
            skipped.push(format!("{name}: not sent: no file, folder or link"));
        }
    }
    Ok((found, skipped))
}

#[cfg(unix)]
fn executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
const fn executable(_: &std::fs::Metadata) -> bool {
    false
}

/// What the side that received took: told back to the side that sent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    /// Files written.
    pub files: u64,
    /// Bytes that came over the stream.
    pub sent: u64,
    /// Bytes that came from other nodes ([`serve_chunks`]).
    #[serde(default)]
    pub others: u64,
    /// Bytes found here already (the file replaced, a copy cut short).
    pub reused: u64,
    /// Files already as sent: left as they were.
    pub same: u64,
    /// Entries refused, each with why: the first [`MOST_REFUSED`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
    /// How many more were refused, past those said: a tree of thousands
    /// refused says each of the first, then their count (its answer one
    /// frame still, as it must be).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub refused_more: u64,
}

/// The most refusals a [`Done`] says each of.
pub const MOST_REFUSED: usize = 100;

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if"
)]
fn is_zero(count: &u64) -> bool {
    *count == 0
}

impl Done {
    /// Entry refused, `why`: said, or counted past [`MOST_REFUSED`].
    pub fn refuse(&mut self, why: String) {
        if self.refused.len() < MOST_REFUSED {
            self.refused.push(why);
        } else {
            self.refused_more += 1;
        }
    }

    /// In words, for the person: what was copied, then what was refused.
    #[must_use]
    pub fn said(&self) -> String {
        self.copied() + &self.refusals()
    }

    /// What was copied, in a line.
    #[must_use]
    pub fn copied(&self) -> String {
        use std::fmt::Write as _;
        let mut said = format!(
            "{} file{}, {} sent, {} already there",
            self.files,
            if self.files == 1 { "" } else { "s" },
            bytes(self.sent),
            bytes(self.reused),
        );
        if self.others > 0 {
            let _ = write!(said, ", {} from other nodes", bytes(self.others));
        }
        if self.same > 0 {
            let _ = write!(said, ", {} unchanged", self.same);
        }
        said
    }

    /// Those refused, each on a line after [`Done::copied`]'s.
    #[must_use]
    pub fn refusals(&self) -> String {
        use std::fmt::Write as _;
        let mut said = String::new();
        for refused in &self.refused {
            let _ = write!(said, "\nrefused: {refused}");
        }
        if self.refused_more > 0 {
            let _ = write!(said, "\nand {} more refused", self.refused_more);
        }
        said
    }
}

/// `count` bytes in words.
#[must_use]
pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    #[expect(clippy::cast_precision_loss, reason = "said to one decimal")]
    let mut size = count as f64;
    let mut unit = 0;
    while size >= 1000.0 && unit < UNITS.len() - 1 {
        size /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{count} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

/// Byte counts as `mesh.toml` writes them: `500`, `64K`, `10G` (powers
/// of 1024).
pub fn parse_bytes(text: &str) -> Result<u64, String> {
    let text = text.trim();
    let (digits, unit) = text.split_at(
        text.find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len()),
    );
    let number: u64 = digits
        .parse()
        .map_err(|_| format!("{text:?}: a size is a number and K, M, G or T"))?;
    let times: u64 = match unit.trim().to_ascii_uppercase().trim_end_matches('B') {
        "" => 1,
        "K" => 1 << 10,
        "M" => 1 << 20,
        "G" => 1 << 30,
        "T" => 1 << 40,
        _ => return Err(format!("{text:?}: a size is a number and K, M, G or T")),
    };
    number
        .checked_mul(times)
        .ok_or_else(|| format!("{text:?}: too large"))
}

fn fail_frame(why: &str) -> Vec<u8> {
    json!({ "error": why }).to_string().into_bytes()
}

async fn send<W: AsyncWrite + Unpin>(io: &mut W, tag: u8, bytes: &[u8]) -> Result<(), String> {
    wire::send_frame(io, tag, bytes)
        .await
        .map_err(|err| format!("the stream: {err}"))
}

async fn next<R: AsyncRead + Unpin>(io: &mut R) -> Result<(u8, Vec<u8>), String> {
    match wire::frame(io).await {
        Ok(Some((FAIL, bytes))) => Err(serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|failed| failed["error"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "the other side failed".to_owned())),
        Ok(Some(frame)) => Ok(frame),
        Ok(None) => Err("the other side went".to_owned()),
        Err(err) => Err(format!("the stream: {err}")),
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| err.to_string())?
}

/// Sends the tree at `root` over `io` to a side that receives it
/// ([`receive`]): what it took.
pub async fn send_tree<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    (root, named): (PathBuf, Option<String>),
    index: Indexed,
    tally: Tallied,
) -> Result<Done, String> {
    let sent = sending(io, (root, named), &index, &tally).await;
    if let Err(why) = &sent {
        let _ = send(io, FAIL, &fail_frame(why)).await;
    }
    sent
}

async fn sending<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    (root, named): (PathBuf, Option<String>),
    index: &Indexed,
    tally: &Tallied,
) -> Result<Done, String> {
    let (entries, skipped) = blocking(move || walk_as(&root, named.as_deref())).await?;
    let size: u64 = entries
        .iter()
        .filter(|(entry, _)| entry.kind == Kind::File)
        .map(|(entry, _)| entry.size)
        .sum();
    let count = entries
        .iter()
        .filter(|(entry, _)| entry.kind == Kind::File)
        .count();
    send(
        io,
        SIZE,
        json!({ "files": count, "bytes": size })
            .to_string()
            .as_bytes(),
    )
    .await?;
    tally_total(tally, size);
    let mut unsent = Done::default();
    for why in skipped {
        unsent.refuse(why);
    }
    let alone = entries.len() == 1;
    let (mut files, mut total, mut covered) = (0u64, 0u64, 0u64);
    for (entry, path) in entries {
        let text = serde_json::to_vec(&entry).map_err(|err| err.to_string())?;
        if entry.kind != Kind::File {
            send(io, ENTRY, &text).await?;
            continue;
        }
        // Opened once, as walked: a file there itself, never a link
        // swapped in since (by a put on another stream), read for its
        // chunks and its bytes alike.
        let at = path.clone();
        let read = blocking(move || {
            let file = open_no_link(&at)?;
            let chunks = chunks_in(
                file.try_clone()
                    .map_err(|err| format!("{}: {err}", at.display()))?,
                &at,
            )?;
            Ok::<_, String>((chunks, file))
        })
        .await;
        // One that does not read is said, and the rest sent; alone, it is
        // the copy that failed.
        let (chunks, file) = match read {
            Ok(read) => read,
            Err(why) if !alone => {
                unsent.refuse(format!("{}: not sent: {why}", entry.name));
                covered += entry.size;
                continue;
            }
            Err(why) => return Err(why),
        };
        send(io, ENTRY, &text).await?;
        files += 1;
        keep_in(index, &path, &chunks).await;
        for part in chunks.chunks(PER_FRAME) {
            let mut listed = Vec::with_capacity(part.len() * 36);
            for chunk in part {
                listed.extend_from_slice(&chunk.hash);
                listed.extend_from_slice(&chunk.len.to_be_bytes());
            }
            send(io, CHUNKS, &listed).await?;
        }
        send(io, CHUNKS, &[]).await?;
        let by_hash: HashMap<Hash, Chunk> =
            chunks.iter().map(|chunk| (chunk.hash, *chunk)).collect();
        let mut file = file;
        loop {
            let wanted = round_of_wants(io).await?;
            if wanted.is_empty() {
                break;
            }
            let before = total;
            (file, total) = answer(io, file, &path, &by_hash, wanted, total).await?;
            tally_add(tally, total - before);
        }
        covered += entry.size;
        tally_set(tally, covered);
    }
    send(
        io,
        END,
        json!({
            "files": files,
            "bytes": total,
            "refused": unsent.refused,
            "refused_more": unsent.refused_more,
        })
        .to_string()
        .as_bytes(),
    )
    .await?;
    match next(io).await? {
        // What was not sent among it: whichever side asked for the copy
        // is told.
        (DONE, said) => serde_json::from_slice(&said).map_err(|err| err.to_string()),
        (tag, _) => Err(format!("a frame {tag} where the end was")),
    }
}

/// One round of wants: the hashes asked, none when the round is empty.
async fn round_of_wants<R: AsyncRead + Unpin>(io: &mut R) -> Result<Vec<Hash>, String> {
    let mut wanted = Vec::new();
    loop {
        match next(io).await? {
            (WANT, hashes) if hashes.is_empty() => return Ok(wanted),
            (WANT, hashes) if hashes.len() % 32 == 0 => {
                wanted.extend(hashes.as_chunks::<32>().0.iter().copied());
                if wanted.len() > MOST_ROUND {
                    return Err(format!("more than {MOST_ROUND} chunks asked at once"));
                }
            }
            (tag, _) => return Err(format!("a frame {tag} where wants were")),
        }
    }
}

/// Sends the chunks `wanted` of file `file` (at `path`, its chunks
/// `by_hash`): the file back, and `total` with their bytes added.
async fn answer<W: AsyncWrite + Unpin>(
    io: &mut W,
    mut file: std::fs::File,
    path: &Path,
    by_hash: &HashMap<Hash, Chunk>,
    wanted: Vec<Hash>,
    mut total: u64,
) -> Result<(std::fs::File, u64), String> {
    for hash in wanted {
        let chunk = by_hash
            .get(&hash)
            .copied()
            .ok_or("a chunk wanted that this file does not have")?;
        let (back, read) = blocking(move || {
            let mut bytes = vec![0; chunk.len as usize];
            file.seek(SeekFrom::Start(chunk.offset))
                .and_then(|_| file.read_exact(&mut bytes))
                .map_err(|err| err.to_string())?;
            Ok((file, bytes))
        })
        .await?;
        file = back;
        if *blake3::hash(&read).as_bytes() != hash {
            return Err(format!("{}: changed while it was sent", path.display()));
        }
        let mut framed = Vec::with_capacity(32 + read.len());
        framed.extend_from_slice(&hash);
        framed.extend_from_slice(&read);
        send(io, DATA, &framed).await?;
        total += u64::from(chunk.len);
    }
    Ok((file, total))
}

/// How a tree that comes lands.
#[derive(Clone)]
pub struct Landing {
    /// Where: a folder there already takes the tree inside it, under its
    /// own name; anything else is the tree's root itself.
    pub dest: PathBuf,
    /// Whether a file there already with other content is replaced.
    pub force: bool,
    /// The most bytes taken: past it, refused.
    pub most: Option<u64>,
    /// Where chunks are on this machine besides: looked in for each file
    /// of [`INDEXED`] bytes or more, and what lands kept there.
    pub index: Indexed,
    /// Told how far it is.
    pub tally: Tallied,
}

/// Receives a tree over `io` from a side that sends it ([`send_tree`]),
/// landing as `landing` says: what it took.
pub async fn receive<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    landing: Landing,
) -> Result<Done, String> {
    receive_with(io, landing, Vec::new()).await
}

/// [`receive`], asking `others` too for the chunks of each file of
/// [`INDEXED`] bytes or more: each its share, at once; what they lack,
/// the side that sends.
pub async fn receive_with<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    landing: Landing,
    mut others: Others,
) -> Result<Done, String> {
    let taken = receiving(io, &landing, &mut others).await;
    for other in others.iter_mut().flatten() {
        // The empty round: asked no more.
        let _ = send(other, WANT, &[]).await;
        let _ = futures::AsyncWriteExt::close(other).await;
    }
    match &taken {
        Ok(done) => {
            let said = serde_json::to_vec(done).map_err(|err| err.to_string())?;
            send(io, DONE, &said).await?;
        }
        Err(why) => {
            let _ = send(io, FAIL, &fail_frame(why)).await;
        }
    }
    taken
}

/// Where entry `name` lands under `landing`.
fn place(landing: &Landing, into_folder: bool, name: &Name) -> PathBuf {
    if into_folder {
        return landing.dest.join(name.as_str());
    }
    match name.split_root().1 {
        Some(rest) => landing.dest.join(rest),
        None => landing.dest.clone(),
    }
}

/// Whether `path`, under `root`, is reached through no link: a link in
/// the way (one there already, or one the tree itself made) could put a
/// write anywhere.
fn through_no_link(root: &Path, path: &Path) -> Result<(), String> {
    let rest = path
        .strip_prefix(root)
        .map_err(|_| "outside where it lands".to_owned())?;
    let mut at = root.to_path_buf();
    let parts: Vec<Component<'_>> = rest.components().collect();
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        at.push(part);
        if std::fs::symlink_metadata(&at).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(format!("{}: a link in the way", at.display()));
        }
    }
    Ok(())
}

/// Whether `path`'s name is none of those a landing keeps for itself
/// beside a file (`.NAME.imux-part`, `-old`, `.NAME.imux-lock`): one
/// sent by that name could stand in for another's part.
fn not_ours(path: &Path) -> Result<(), String> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let kept = name.starts_with('.')
        && [".imux-part", ".imux-part-old", ".imux-lock"]
            .iter()
            .any(|end| name.ends_with(end));
    if kept {
        Err("a name imux keeps for a file landing".to_owned())
    } else {
        Ok(())
    }
}

/// A file's chunks as the side that sends lists them, and how far they
/// reach. Bounded as they come: chunks no shorter than MIN but the last
/// (as every node cuts), no more than [`MOST_CHUNKS`], and none kept past
/// `left`, what this node takes still: never a list held without end.
async fn listed_chunks<S: AsyncRead + Unpin>(
    io: &mut S,
    left: Option<u64>,
) -> Result<(Vec<Chunk>, u64), String> {
    let mut chunks = Vec::new();
    let mut offset = 0u64;
    let mut short = false;
    let mut count = 0usize;
    loop {
        match next(io).await? {
            (CHUNKS, listed) if listed.is_empty() => return Ok((chunks, offset)),
            (CHUNKS, listed) if listed.len() % 36 == 0 => {
                for one in listed.as_chunks::<36>().0 {
                    let mut hash = [0; 32];
                    hash.copy_from_slice(&one[..32]);
                    let len = u32::from_be_bytes([one[32], one[33], one[34], one[35]]);
                    if len == 0 || len > MAX || short {
                        return Err("a chunk's length out of bounds".to_owned());
                    }
                    short = len < MIN;
                    count += 1;
                    if count > MOST_CHUNKS {
                        return Err(format!("a file past {MOST_CHUNKS} chunks"));
                    }
                    if left.is_none_or(|left| offset < left) {
                        chunks.push(Chunk { hash, offset, len });
                    }
                    offset += u64::from(len);
                }
            }
            (tag, _) => return Err(format!("a frame {tag} where chunks were")),
        }
    }
}

async fn receiving<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    landing: &Landing,
    others: &mut Others,
) -> Result<Done, String> {
    let into_folder = std::fs::metadata(&landing.dest).is_ok_and(|meta| meta.is_dir());
    let root = if into_folder {
        landing.dest.clone()
    } else {
        landing
            .dest
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
    };
    let mut done = Done::default();
    let (mut taken, mut covered) = (0u64, 0u64);
    loop {
        let (tag, frame) = next(io).await?;
        match tag {
            END => {
                // What the side that sends left out is said on both.
                let end: Value = serde_json::from_slice(&frame).unwrap_or_default();
                for why in end["refused"].as_array().into_iter().flatten() {
                    done.refuse(why.as_str().unwrap_or_default().to_owned());
                }
                done.refused_more += end["refused_more"].as_u64().unwrap_or(0);
                return Ok(done);
            }
            ENTRY => {}
            SIZE => {
                let size: Value = serde_json::from_slice(&frame).unwrap_or_default();
                tally_total(&landing.tally, size["bytes"].as_u64().unwrap_or(0));
                continue;
            }
            tag => return Err(format!("a frame {tag} where an entry was")),
        }
        let entry: Entry =
            serde_json::from_slice(&frame).map_err(|err| format!("an entry: {err}"))?;
        let name = Name::parse(&entry.name)?;
        let path = place(landing, into_folder, &name);
        let mut safe = through_no_link(&root, &path).and_then(|()| not_ours(&path));
        // Each entry a block of what a transfer may bring: folders, links
        // and empty files, made by the million, are not free.
        taken = taken.saturating_add(ENTRY_COST);
        if let Some(most) = landing.most.filter(|most| taken > *most) {
            safe = safe.and_then(|()| Err(format!("past the {} this node takes", bytes(most))));
        }
        match entry.kind {
            Kind::Dir => {
                let made = safe.and_then(|()| {
                    if std::fs::symlink_metadata(&path)
                        .is_ok_and(|meta| meta.file_type().is_symlink())
                    {
                        return Err("a link there".to_owned());
                    }
                    imux_kernel::dirs::their_dir(&path).map_err(|err| err.to_string())
                });
                if let Err(why) = made {
                    done.refuse(format!("{}: {why}", name.as_str()));
                }
            }
            Kind::Link => {
                let target = entry.target.clone().unwrap_or_default();
                if let Err(why) = safe.and_then(|()| link(&path, &target, landing.force)) {
                    done.refuse(format!("{}: {why}", name.as_str()));
                }
            }
            Kind::File => {
                let left = landing.most.map(|most| most.saturating_sub(taken));
                let (chunks, offset) = listed_chunks(io, left).await?;
                taken = taken.saturating_add(offset);
                let refusal = safe.err().or_else(|| {
                    landing
                        .most
                        .filter(|most| taken > *most)
                        .map(|most| format!("past the {} this node takes", bytes(most)))
                });
                covered += offset;
                if let Some(why) = refusal {
                    send(io, WANT, &[]).await?;
                    done.refuse(format!("{}: {why}", name.as_str()));
                    tally_set(&landing.tally, covered);
                    continue;
                }
                let to = Landed {
                    root: &root,
                    path: &path,
                    chunks: &chunks,
                    exec: entry.exec,
                };
                file(io, others, to, landing, &mut done)
                    .await
                    .map_err(|why| format!("{}: {why}", name.as_str()))?;
                tally_set(&landing.tally, covered);
            }
        }
    }
}

/// Makes link `path` to `target` (a link there already with another
/// target replaced only when `force`).
#[cfg(unix)]
fn link(path: &Path, target: &str, force: bool) -> Result<(), String> {
    // Its part is a file's part's name: held as a file landing is, so
    // neither takes the other's from under it.
    let Some(_held) = land_lock(path)? else {
        return Err("another copy lands there now".to_owned());
    };
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        let same = meta.file_type().is_symlink()
            && std::fs::read_link(path).is_ok_and(|now| now == Path::new(target));
        if same {
            return Ok(());
        }
        if !force {
            return Err("there already (--force to replace it)".to_owned());
        }
        if meta.is_dir() {
            return Err("a folder there".to_owned());
        }
    }
    let part = part_name(path);
    let _ = std::fs::remove_file(&part);
    std::os::unix::fs::symlink(target, &part).map_err(|err| err.to_string())?;
    std::fs::rename(&part, path).map_err(|err| err.to_string())
}

#[cfg(not(unix))]
fn link(_: &Path, _: &str, _: bool) -> Result<(), String> {
    Err("links are not made on this system".to_owned())
}

/// Where file `path` is written until it is whole: `.NAME.imux-part`
/// beside it.
fn part_name(path: &Path) -> PathBuf {
    path.with_file_name(format!(".{}.imux-part", short_name(path)))
}

/// The longest a file's name is on most systems, in bytes.
const NAME_MOST: usize = 255;

/// `path`'s name, as a name made of it holds it (`.NAME.imux-part-old`
/// the longest): one too long for that cut, with a hash of the whole in
/// place of the rest.
fn short_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let most = NAME_MOST - "..imux-part-old".len();
    if name.len() <= most {
        return name;
    }
    let whole = blake3::hash(name.as_bytes()).to_hex();
    let cut = name.floor_char_boundary(most - 1 - 16);
    format!("{}-{}", &name[..cut], &whole[..16])
}

/// Chunks found, by hash: each in what file, where.
type Found = HashMap<Hash, (PathBuf, Chunk)>;

/// What is here for a file landing at `path`: the chunks of what is
/// there now and of a copy cut short before (`old_part`), each where;
/// and the chunks of the file at `path`, in order. Each a file itself,
/// never one a link there leads to.
fn found_here(path: &Path, old_part: &Path) -> (Found, Option<Vec<Chunk>>) {
    let mut found = HashMap::new();
    let mut there = None;
    for source in [path, old_part] {
        let Ok(file) = open_no_link(source) else {
            continue;
        };
        let chunks = chunks_in(file, source).unwrap_or_default();
        for chunk in &chunks {
            found
                .entry(chunk.hash)
                .or_insert_with(|| (source.to_path_buf(), *chunk));
        }
        if source == path {
            there = Some(chunks);
        }
    }
    (found, there)
}

/// The file at `path` opened, when it is a file there itself: not one a
/// link at `path` leads to.
#[expect(
    clippy::disallowed_methods,
    reason = "a file read, never made: no private file to make"
)]
fn open_no_link(path: &Path) -> Result<std::fs::File, String> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    // Not through a link, and not held open by a pipe waiting on a writer.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
        options.custom_flags(flags.bits().cast_signed());
    }
    let file = options
        .open(path)
        .map_err(|err| format!("{}: {err}", path.display()))?;
    // Opened, then looked at without following: the same file, and a
    // file, or a link (or one swapped in since) was opened.
    if file.metadata().is_ok_and(|meta| meta.is_file()) && still_at(&file, path) {
        Ok(file)
    } else {
        Err(format!("{}: not a file there", path.display()))
    }
}

/// Reads chunk `chunk` of file `path`, checked against its hash.
fn read_chunk(path: &Path, chunk: Chunk) -> Result<Vec<u8>, String> {
    let mut file = open_no_link(path)?;
    let mut bytes = vec![0; chunk.len as usize];
    file.seek(SeekFrom::Start(chunk.offset))
        .and_then(|_| file.read_exact(&mut bytes))
        .map_err(|err| err.to_string())?;
    if *blake3::hash(&bytes).as_bytes() == chunk.hash {
        Ok(bytes)
    } else {
        Err(format!("{}: changed while read", path.display()))
    }
}

/// What is at a file's place before it lands.
enum There {
    /// Nothing, or a file it may replace.
    Clear,
    /// The same content already.
    Same,
    /// Something it may not replace: why.
    Refused(String),
}

/// What is at `path` for a file of `chunks` (`there` the chunks of the
/// file at `path`, in order): a file with other content replaced only
/// when `force`, a folder or a link never.
fn in_the_way(path: &Path, chunks: &[Chunk], there: Option<&[Chunk]>, force: bool) -> There {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return There::Clear;
    };
    // The same chunks in the same order, each as long: the same content,
    // not merely chunks that are somewhere in it.
    let same = meta.is_file()
        && meta.len() == chunks.iter().map(|chunk| u64::from(chunk.len)).sum::<u64>()
        && there.is_some_and(|there| {
            there.len() == chunks.len()
                && there
                    .iter()
                    .zip(chunks)
                    .all(|(here, sent)| here.hash == sent.hash && here.len == sent.len)
        });
    if same {
        There::Same
    } else if meta.is_dir() || meta.file_type().is_symlink() {
        There::Refused(format!("{}: there already", path.display()))
    } else if force {
        There::Clear
    } else {
        There::Refused(format!(
            "{}: there already (--force to replace it)",
            path.display()
        ))
    }
}

/// `chunks` as they lie in their file, one after another: each at its
/// offset.
fn laid_out(chunks: &[Chunk]) -> Vec<Chunk> {
    chunks
        .iter()
        .scan(0u64, |at, chunk| {
            let here = Chunk {
                offset: *at,
                ..*chunk
            };
            *at += u64::from(chunk.len);
            Some(here)
        })
        .collect()
}

/// Answers another node's rounds of wants (`file.chunks`) from `index`:
/// each chunk it knows of in a file inside one of `shares`' folders, that
/// file as it was kept and the chunk's hash its own, else [`NONE`]. Ends
/// at an empty round.
pub async fn serve_chunks<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    index: Indexed,
    shares: Shares,
) -> Result<u64, String> {
    let shares = std::sync::Arc::new(shares);
    let mut given = 0;
    loop {
        let wanted = round_of_wants(io).await?;
        if wanted.is_empty() {
            return Ok(given);
        }
        let (asked, index, shares) = (wanted.clone(), index.clone(), shares.clone());
        let places = blocking(move || Ok(have(index.as_deref(), &shares, &asked))).await?;
        let places = std::sync::Arc::new(places);
        for hash in wanted {
            // Each read as it is sent: a round of a million chunks is
            // never held whole.
            let at = places.clone();
            let read = blocking(move || {
                Ok(at
                    .get(&hash)
                    .and_then(|(real, chunk)| read_chunk(real, *chunk).ok()))
            })
            .await?;
            match read {
                Some(bytes) => {
                    given += bytes.len() as u64;
                    let mut framed = Vec::with_capacity(32 + bytes.len());
                    framed.extend_from_slice(&hash);
                    framed.extend_from_slice(&bytes);
                    send(io, DATA, &framed).await?;
                }
                None => send(io, NONE, &hash).await?,
            }
        }
    }
}

/// Of `wanted`, where the chunks `index` knows of inside `shares`'
/// folders are, each file as it was kept: by hash.
fn have(
    index: Option<&dyn Index>,
    shares: &Shares,
    wanted: &[Hash],
) -> HashMap<Hash, (PathBuf, Chunk)> {
    let Some(index) = index else {
        return HashMap::new();
    };
    let mut have = HashMap::new();
    for (hash, place) in index.find(wanted) {
        let Some(asked) = place.path.to_str() else {
            continue;
        };
        let Ok(real) = shares.resolve(asked, false) else {
            continue;
        };
        if Stamp::of(&real) != Some(place.stamp) {
            continue;
        }
        have.insert(hash, (real, place.chunk));
    }
    have
}

/// A file that lands: under what, where, its content, whether it runs.
#[derive(Clone, Copy)]
struct Landed<'a> {
    /// What it lands under: no link between it and `path`.
    root: &'a Path,
    path: &'a Path,
    chunks: &'a [Chunk],
    exec: bool,
}

/// Where each chunk of `chunks` goes in its file (every place it is),
/// and its length.
type Spots = HashMap<Hash, (u32, Vec<u64>)>;

fn spots(chunks: &[Chunk]) -> Spots {
    let mut spots: Spots = HashMap::new();
    for chunk in laid_out(chunks) {
        spots
            .entry(chunk.hash)
            .or_insert_with(|| (chunk.len, Vec::new()))
            .1
            .push(chunk.offset);
    }
    spots
}

/// Writes `bytes` at `offset` in `file`, as many times as asked.
fn write_at(file: &std::fs::File, offset: u64, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::write_all_at(file, bytes, offset)
    }
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < bytes.len() {
            let wrote = std::os::windows::fs::FileExt::seek_write(
                file,
                &bytes[done..],
                offset + done as u64,
            )?;
            if wrote == 0 {
                return Err(std::io::ErrorKind::WriteZero.into());
            }
            done += wrote;
        }
        Ok(())
    }
}

/// Chunk `hash`'s `bytes`, checked, written everywhere it goes in `out`.
async fn put(
    out: &std::sync::Arc<std::fs::File>,
    spots: &std::sync::Arc<Spots>,
    tally: &Tallied,
    hash: Hash,
    bytes: Vec<u8>,
) -> Result<u64, String> {
    let Some((len, _)) = spots.get(&hash) else {
        return Err("a chunk not of this file".to_owned());
    };
    if bytes.len() != *len as usize || *blake3::hash(&bytes).as_bytes() != hash {
        return Err("a chunk whose hash is not its own".to_owned());
    }
    let (out, spots) = (out.clone(), spots.clone());
    let wrote = blocking(move || {
        for offset in &spots[&hash].1 {
            write_at(&out, *offset, &bytes).map_err(|err| err.to_string())?;
        }
        Ok(bytes.len() as u64)
    })
    .await?;
    tally_add(tally, wrote);
    Ok(wrote)
}

/// Sends `hashes` as one round of wants.
async fn ask<W: AsyncWrite + Unpin>(io: &mut W, hashes: &[Hash]) -> Result<(), String> {
    for part in hashes.chunks(PER_FRAME) {
        send(io, WANT, &part.concat()).await?;
    }
    send(io, WANT, &[]).await
}

/// `hashes` asked of the side that sends, [`MOST_ROUND`] a round, each
/// written as it comes: their bytes.
async fn round<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    out: &std::sync::Arc<std::fs::File>,
    spots: &std::sync::Arc<Spots>,
    tally: &Tallied,
    hashes: Vec<Hash>,
) -> Result<u64, String> {
    let mut sent = 0;
    for asked in hashes.chunks(MOST_ROUND) {
        ask(io, asked).await?;
        for hash in asked {
            let (tag, framed) = next(io).await?;
            if tag != DATA || framed.len() < 32 || framed[..32] != *hash {
                return Err("a chunk not the one wanted".to_owned());
            }
            sent += put(out, spots, tally, *hash, framed[32..].to_vec()).await?;
        }
    }
    Ok(sent)
}

/// `hashes` asked of another node: the bytes it gave, and the hashes it
/// lacked (all it had not given when it failed: then it is let go).
async fn from_other(
    other: &mut Option<Box<dyn Duplex>>,
    out: &std::sync::Arc<std::fs::File>,
    spots: &std::sync::Arc<Spots>,
    tally: &Tallied,
    hashes: Vec<Hash>,
) -> (u64, Vec<Hash>) {
    let Some(io) = other.as_mut() else {
        return (0, hashes);
    };
    let mut given = 0;
    let mut lacked = Vec::new();
    let mut at = 0;
    'rounds: for asked in hashes.chunks(MOST_ROUND) {
        if ask(io, asked).await.is_err() {
            break;
        }
        for hash in asked {
            let got = match next(io).await {
                Ok((NONE, framed)) if framed[..] == *hash => {
                    lacked.push(*hash);
                    at += 1;
                    continue;
                }
                Ok((DATA, framed)) if framed.len() >= 32 && framed[..32] == *hash => {
                    put(out, spots, tally, *hash, framed[32..].to_vec()).await
                }
                Ok((tag, _)) => Err(format!("a frame {tag} where a chunk was")),
                Err(why) => Err(why),
            };
            match got {
                Ok(bytes) => given += bytes,
                Err(_) => break 'rounds,
            }
            at += 1;
        }
    }
    if at < hashes.len() {
        lacked.extend_from_slice(&hashes[at..]);
        *other = None;
    }
    (given, lacked)
}

/// Writes in `out` the chunks `found` here (each where `spots` puts it):
/// their bytes, and the hashes of those whose file changed since.
fn fill_found(
    out: &std::fs::File,
    found: &HashMap<Hash, (PathBuf, Chunk)>,
    spots: &Spots,
) -> Result<(u64, Vec<Hash>), String> {
    let (mut reused, mut changed) = (0, Vec::new());
    for (hash, (from, there)) in found {
        let Some((_, offsets)) = spots.get(hash) else {
            continue;
        };
        let Ok(bytes) = read_chunk(from, *there) else {
            changed.push(*hash);
            continue;
        };
        for offset in offsets {
            write_at(out, *offset, &bytes).map_err(|err| err.to_string())?;
            reused += u64::from(there.len);
        }
    }
    Ok((reused, changed))
}

/// A file being landed on, held while it is written: an exclusive lock
/// on `.NAME.imux-lock` beside it, the system's (gone with the process,
/// whatever ends it), its file removed as it is let go.
struct LandLock {
    /// Held open, so held: let go as it closes, after its file is removed.
    _held: std::fs::File,
    path: PathBuf,
}

impl Drop for LandLock {
    fn drop(&mut self) {
        // Removed while still held: one opened before sees it gone
        // ([`land_lock`]), and takes a new one.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// `path` held to land on, or none: another copy lands there now. Never
/// through a link at the lock's place ([`imux_kernel::dirs::private_file`]).
fn land_lock(path: &Path) -> Result<Option<LandLock>, String> {
    let at = path.with_file_name(format!(".{}.imux-lock", short_name(path)));
    // A bare name's folder is the one it is in: here.
    let folder = at
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !folder.is_dir() {
        return Err(format!("{}: no folder to land in", path.display()));
    }
    for _ in 0..3 {
        let file = imux_kernel::dirs::private_file(&at, imux_kernel::dirs::Private::Append)
            .map_err(|err| format!("{}: {err}", at.display()))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(err)) => {
                return Err(format!("{}: {err}", at.display()));
            }
        }
        // Held, and still the file at its place: not one its holder
        // removed as this one opened it.
        if still_at(&file, &at) {
            return Ok(Some(LandLock {
                _held: file,
                path: at,
            }));
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn still_at(file: &std::fs::File, at: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (file.metadata(), std::fs::symlink_metadata(at)) {
        (Ok(held), Ok(there)) => held.dev() == there.dev() && held.ino() == there.ino(),
        _ => false,
    }
}

/// Windows removes no file another holds open: the one at its place.
#[cfg(not(unix))]
fn still_at(_file: &std::fs::File, at: &Path) -> bool {
    at.exists()
}

/// A copy cut short before (`part`) set aside as `old_part`: read from,
/// never written over as it is. One set aside before and there yet was
/// not read to its end, so it has all `part` does and more: it stays.
/// Anything else by its name (a link) is no copy: let go.
fn set_aside(part: &Path, old_part: &Path) {
    let kept = std::fs::symlink_metadata(old_part).is_ok_and(|meta| meta.is_file());
    match std::fs::symlink_metadata(part) {
        Ok(_) if kept => {
            let _ = std::fs::remove_file(part);
        }
        Ok(meta) if meta.is_file() => {
            let _ = std::fs::rename(part, old_part);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(part);
        }
        Err(_) => {}
    }
}

/// Takes one file, landing as `to` says: what is here already written
/// where it goes, the rest asked of the side that sends and of `others`
/// (each a share, at once), what they lacked of the side that sends.
#[expect(
    clippy::too_many_lines,
    reason = "a file's landing, step after step, each checked again"
)]
async fn file<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    others: &mut Others,
    to: Landed<'_>,
    landing: &Landing,
    done: &mut Done,
) -> Result<(), String> {
    let Landed {
        root,
        path,
        chunks,
        exec,
    } = to;
    // Looked at again: its chunks were listed since, and another stream
    // may have made a link on its way meanwhile.
    if let Err(why) = through_no_link(root, path) {
        send(io, WANT, &[]).await?;
        done.refuse(format!("{}: {why}", path.display()));
        return Ok(());
    }
    // One copy lands on a file at a time: a second would rename the
    // first's part from under it, and one of them publish a file half
    // written.
    let held = land_lock(path).and_then(|held| {
        held.ok_or_else(|| format!("{}: another copy lands there now", path.display()))
    });
    let _held = match held {
        Ok(held) => held,
        // This file's alone: those after it land all the same.
        Err(why) => {
            send(io, WANT, &[]).await?;
            done.refuse(why);
            return Ok(());
        }
    };
    let part = part_name(path);
    let old_part = part.with_extension("imux-part-old");
    set_aside(&part, &old_part);
    let (at, old) = (path.to_path_buf(), old_part.clone());
    let (mut found, there) = blocking(move || Ok(found_here(&at, &old))).await?;
    match in_the_way(path, chunks, there.as_deref(), landing.force) {
        There::Clear => {}
        There::Same => {
            send(io, WANT, &[]).await?;
            // The content as sent; its mode may not be: made runnable or
            // not as the copy says (a file there, never a link: in_the_way).
            if let Err(why) = set_exec(path, exec) {
                done.refuse(format!("{}: {why}", path.display()));
            } else {
                done.same += 1;
            }
            let _ = std::fs::remove_file(&old_part);
            return Ok(());
        }
        There::Refused(why) => {
            send(io, WANT, &[]).await?;
            done.refuse(why);
            // The copy cut short put back as it was, for the next.
            let _ = std::fs::rename(&old_part, &part);
            return Ok(());
        }
    }
    found_elsewhere(&landing.index, chunks, &mut found).await?;
    let size: u64 = chunks.iter().map(|chunk| u64::from(chunk.len)).sum();
    let out = imux_kernel::dirs::new_theirs_over(&part, path)
        .and_then(|out| out.set_len(size).map(|()| out))
        .map_err(|err| format!("{}: {err}", part.display()))?;
    let out = std::sync::Arc::new(out);
    let spots = std::sync::Arc::new(spots(chunks));
    let mut filled: HashSet<Hash> = found.keys().copied().collect();
    let (here, laid) = (out.clone(), spots.clone());
    let (reused, changed) = blocking(move || fill_found(&here, &found, &laid)).await?;
    // All of the copy cut short is in this one now.
    let _ = std::fs::remove_file(&old_part);
    done.reused += reused;
    tally_add(&landing.tally, reused);
    for hash in &changed {
        filled.remove(hash);
    }
    let mut wanted: Vec<Hash> = spots
        .keys()
        .filter(|hash| !filled.contains(*hash))
        .copied()
        .collect();
    wanted.sort_unstable_by_key(|hash| spots[hash].1[0]);
    let alive = others.iter().filter(|other| other.is_some()).count();
    let lacked = if alive > 0 && size >= INDEXED && wanted.len() > 1 {
        // Each its share, the side that sends one of them.
        let mut shares = vec![Vec::new(); alive + 1];
        for (at, hash) in wanted.into_iter().enumerate() {
            shares[at % (alive + 1)].push(hash);
        }
        let mine = shares.remove(0);
        let asked = others
            .iter_mut()
            .filter(|other| other.is_some())
            .zip(shares)
            .map(|(other, share)| from_other(other, &out, &spots, &landing.tally, share));
        let (main, theirs) = futures::future::join(
            round(io, &out, &spots, &landing.tally, mine),
            futures::future::join_all(asked),
        )
        .await;
        done.sent += main?;
        let mut lacked = Vec::new();
        for (given, missing) in theirs {
            done.others += given;
            lacked.extend(missing);
        }
        lacked
    } else {
        wanted
    };
    if !lacked.is_empty() {
        done.sent += round(io, &out, &spots, &landing.tally, lacked).await?;
    }
    // The empty round: the file's end.
    send(io, WANT, &[]).await?;
    let out = std::sync::Arc::try_unwrap(out).map_err(|_| "the file still in use".to_owned())?;
    if let Err(why) = whole(out, (exec, landing.force), root, &part, path)? {
        done.refuse(format!("{}: {why}", path.display()));
        return Ok(());
    }
    done.files += 1;
    keep_in(&landing.index, path, &laid_out(chunks)).await;
    Ok(())
}

/// File `path` made runnable or not, when it is a file there itself.
fn set_exec(path: &Path, exec: bool) -> Result<(), String> {
    set_exec_of(&open_no_link(path)?, exec)
}

/// File `out`, written whole at `part`, made to last and runnable or
/// not, then renamed to `path`: refused (why) when a link is on its way
/// there by now, or a file is and it is not to be replaced (`force`).
fn whole(
    out: std::fs::File,
    (exec, force): (bool, bool),
    root: &Path,
    part: &Path,
    path: &Path,
) -> Result<Result<(), String>, String> {
    out.sync_all().map_err(|err| err.to_string())?;
    // A file replaced keeps who may read it: a private one (0600) is not
    // made readable by all for the umask.
    keep_mode_of(&out, path)?;
    // Its mode set on the file written, never on what its name may lead
    // to now.
    set_exec_of(&out, exec)?;
    drop(out);
    // Looked at a last time before it takes its name: the rounds took
    // as long as the side that sends liked.
    if let Err(why) = through_no_link(root, path) {
        return Ok(Err(why));
    }
    if !force && std::fs::symlink_metadata(path).is_ok() {
        return Ok(Err(
            "there by now, made as it was copied (--force to replace it)".to_owned(),
        ));
    }
    std::fs::rename(part, path).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(Ok(()))
}

#[cfg(unix)]
fn set_exec_of(file: &std::fs::File, exec: bool) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    let meta = file.metadata().map_err(|err| err.to_string())?;
    let mode = meta.permissions().mode();
    // The executable bit as sent, where reading is let: the rest as the
    // umask made it.
    let mode = if exec {
        mode | ((mode & 0o444) >> 2)
    } else {
        mode & !0o111
    };
    // Left as it is when it already is: a file another owns, the same,
    // needs no change it may not make.
    if mode == meta.permissions().mode() {
        return Ok(());
    }
    file.set_permissions(std::fs::Permissions::from_mode(mode))
        .map_err(|err| err.to_string())
}

/// `out` given the read and write bits of the file at `path`, when one
/// is there itself (never a link's).
#[cfg(unix)]
fn keep_mode_of(out: &std::fs::File, path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    match std::fs::symlink_metadata(path) {
        Ok(was) if was.is_file() => {
            let mode = was.permissions().mode() & 0o666;
            out.set_permissions(std::fs::Permissions::from_mode(mode))
                .map_err(|err| err.to_string())
        }
        _ => Ok(()),
    }
}

#[cfg(not(unix))]
fn keep_mode_of(_: &std::fs::File, _: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(not(unix))]
fn set_exec_of(_: &std::fs::File, _: bool) -> Result<(), String> {
    Ok(())
}

/// The shares of a node (`[files]` in mesh.toml).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shares {
    /// The folders it lets peers read from and write to: none, none.
    pub folders: Vec<PathBuf>,
    /// The least role that may.
    pub role: imux_kernel::Role,
    /// The most bytes one transfer brings here.
    pub most: Option<u64>,
}

impl Shares {
    /// Whether `now` lets a peer do less than this.
    #[must_use]
    pub fn narrowed_to(&self, now: &Self) -> bool {
        self.folders.iter().any(|was| !now.folders.contains(was)) || self.role < now.role
    }
}

impl Default for Shares {
    fn default() -> Self {
        Self {
            folders: Vec::new(),
            role: imux_kernel::Role::Admin,
            most: None,
        }
    }
}

/// `path` with a leading `~` as `home`.
#[must_use]
pub fn expand(path: &str, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(path),
    }
}

impl Shares {
    /// Where `asked` (a peer's path) is here, when it is inside a folder
    /// shared: one read must be there already; one written, its folder.
    pub fn resolve(&self, asked: &str, writing: bool) -> Result<PathBuf, String> {
        if self.folders.is_empty() {
            return Err("this node shares no folders ([files] folders in mesh.toml)".to_owned());
        }
        let home = imux_kernel::dirs::home();
        let path = expand(asked, home.as_deref());
        if !path.is_absolute() {
            return Err(format!("{asked}: a path from / or ~"));
        }
        let real = match std::fs::canonicalize(&path) {
            Ok(real) => real,
            Err(_) if writing => {
                let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                    return Err(format!("{asked}: nowhere to write"));
                };
                std::fs::canonicalize(parent)
                    .map_err(|err| format!("{asked}: {err}"))?
                    .join(name)
            }
            Err(err) => return Err(format!("{asked}: {err}")),
        };
        let inside = self.folders.iter().any(|folder| {
            std::fs::canonicalize(folder).is_ok_and(|folder| real.starts_with(folder))
        });
        if inside {
            Ok(real)
        } else {
            Err(format!("{asked}: not in a folder this node shares"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_as_long_as_may_be_leaves_room_for_the_names_made_of_it() {
        let longest = "\u{65e5}".repeat(85);
        let part = part_name(Path::new(&longest)).with_extension("imux-part-old");
        let made = part.to_string_lossy().into_owned();
        assert!(made.len() <= NAME_MOST, "{}", made.len());
        assert!(not_ours(Path::new(&made)).is_err());
        // Two alike up to where they are cut are not one.
        let other = "\u{65e5}".repeat(84) + "abc";
        assert_ne!(
            short_name(Path::new(&longest)),
            short_name(Path::new(&other))
        );
        assert_eq!(short_name(Path::new("a/short")), "short");
    }

    #[test]
    fn a_name_is_plain_parts_only() {
        for good in ["a", "a/b", "notes.md", "dir/sub/file.txt", ".hidden"] {
            assert!(Name::parse(good).is_ok(), "{good}");
        }
        for bad in [
            "", "/etc", "a/../b", "..", "a/./b", "a//b", "a\\b", "C:x", "a/", "x\0",
        ] {
            assert!(Name::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_copy_cut_short_again_keeps_the_first_ones_part() {
        let dir = std::env::temp_dir().join(format!("imux-files-aside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let (part, old) = (dir.join("part"), dir.join("old"));
        assert!(std::fs::write(&part, "most of it").is_ok());
        set_aside(&part, &old);
        assert!(!part.exists());
        // The next one cut short as it was read from.
        assert!(std::fs::write(&part, "a little").is_ok());
        set_aside(&part, &old);
        assert!(std::fs::read_to_string(&old).is_ok_and(|text| text == "most of it"));
        assert!(!part.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sizes_read_as_mesh_toml_writes_them() {
        assert_eq!(parse_bytes("500"), Ok(500));
        assert_eq!(parse_bytes("64K"), Ok(64 * 1024));
        assert_eq!(parse_bytes("10G"), Ok(10 << 30));
        assert_eq!(parse_bytes("2 MB"), Ok(2 << 20));
        assert!(parse_bytes("ten").is_err());
        assert!(parse_bytes("5X").is_err());
    }

    #[test]
    fn a_shared_folder_takes_only_whats_inside_it() {
        let dir = std::env::temp_dir().join(format!("imux-files-shares-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(()) = std::fs::create_dir_all(dir.join("shared/sub")) else {
            panic!("folders");
        };
        let Ok(()) = std::fs::write(dir.join("shared/sub/a.txt"), "a") else {
            panic!("a file");
        };
        let Ok(()) = std::fs::write(dir.join("secret"), "s") else {
            panic!("a file");
        };
        let shares = Shares {
            folders: vec![dir.join("shared")],
            ..Shares::default()
        };
        let at = |path: &str| dir.join(path).display().to_string();
        assert!(shares.resolve(&at("shared/sub/a.txt"), false).is_ok());
        assert!(shares.resolve(&at("shared/sub/new.txt"), true).is_ok());
        assert!(
            shares.resolve(&at("shared/sub/new.txt"), false).is_err(),
            "read: must be there"
        );
        assert!(shares.resolve(&at("secret"), false).is_err());
        assert!(shares.resolve(&at("shared/../secret"), false).is_err());
        assert!(shares.resolve("relative", false).is_err());
        #[cfg(unix)]
        {
            let Ok(()) = std::os::unix::fs::symlink(dir.join("secret"), dir.join("shared/out"))
            else {
                panic!("a link");
            };
            assert!(
                shares.resolve(&at("shared/out"), false).is_err(),
                "a link out is out"
            );
        }
        assert!(
            Shares::default()
                .resolve(&at("shared/sub/a.txt"), false)
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            let Ok(()) = std::fs::create_dir_all(parent) else {
                panic!("{}", parent.display());
            };
        }
        let Ok(()) = std::fs::write(path, bytes) else {
            panic!("{}", path.display());
        };
    }

    /// Bytes that cut into many chunks: not all alike.
    fn content(seed: u64, len: usize) -> Vec<u8> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state.to_le_bytes()[0]
            })
            .collect()
    }

    /// A file copied again with the same content but made runnable since
    /// lands runnable: the content left as it was, its mode not.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_made_runnable_since_lands_runnable_its_content_left() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("imux-files-exec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir.join("src/run.sh"), &content(5, 70_000));
        assert!(std::fs::create_dir_all(dir.join("dest")).is_ok());
        let landing = Landing {
            dest: dir.join("dest/run.sh"),
            force: false,
            most: None,
            index: None,
            tally: None,
        };
        let runnable = |path: &Path| {
            std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o100 != 0)
        };
        let (sent, taken) = copy(dir.join("src/run.sh"), landing.clone()).await;
        assert!(sent.is_ok() && taken.is_ok_and(|done| done.files == 1));
        assert!(!runnable(&dir.join("dest/run.sh")));
        let chmod = |mode| {
            std::fs::set_permissions(
                dir.join("src/run.sh"),
                std::fs::Permissions::from_mode(mode),
            )
        };
        assert!(chmod(0o755).is_ok());
        let (sent, taken) = copy(dir.join("src/run.sh"), landing.clone()).await;
        assert!(sent.is_ok() && taken.is_ok_and(|done| done.same == 1));
        assert!(runnable(&dir.join("dest/run.sh")), "made runnable");
        assert!(chmod(0o644).is_ok());
        let (_, taken) = copy(dir.join("src/run.sh"), landing).await;
        assert!(taken.is_ok_and(|done| done.same == 1));
        assert!(!runnable(&dir.join("dest/run.sh")), "made not runnable");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A private file replaced (--force) stays private: the copy takes
    /// its read and write bits, never the umask's.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_private_file_replaced_stays_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("imux-files-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir.join("src/key"), &content(6, 5_000));
        write(&dir.join("dest/key"), &content(7, 5_000));
        let mode = |path: &Path| {
            std::fs::metadata(path).map_or(0, |meta| meta.permissions().mode() & 0o777)
        };
        assert!(
            std::fs::set_permissions(dir.join("dest/key"), std::fs::Permissions::from_mode(0o600))
                .is_ok()
        );
        let landing = Landing {
            dest: dir.join("dest/key"),
            force: true,
            most: None,
            index: None,
            tally: None,
        };
        let (sent, taken) = copy(dir.join("src/key"), landing).await;
        assert!(sent.is_ok() && taken.is_ok_and(|done| done.files == 1));
        assert_eq!(
            std::fs::read(dir.join("dest/key")).ok(),
            Some(content(6, 5_000))
        );
        assert_eq!(mode(&dir.join("dest/key")), 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Thousands refused (a tree sent again without --force): each of
    /// the first said, the rest counted, the answer one frame still.
    #[test]
    fn a_tree_of_thousands_refused_is_answered_in_one_frame() {
        let mut done = Done::default();
        for at in 0..10_000 {
            done.refuse(format!(
                "{}/file-{at}: there already, other content",
                "deep/".repeat(20)
            ));
        }
        assert_eq!(done.refused.len(), MOST_REFUSED);
        assert_eq!(done.refused_more, 10_000 - MOST_REFUSED as u64);
        let said = serde_json::to_vec(&done).unwrap_or_default();
        assert!(said.len() < crate::wire::MOST_FRAME, "{}", said.len());
        assert!(
            done.said().ends_with("and 9900 more refused"),
            "{}",
            done.said()
        );
    }

    /// A second copy to a file another lands on now is refused, never
    /// run beside it (each renaming the other's part, one publishing a
    /// file half written); let go, the file is landed on again.
    #[tokio::test]
    async fn a_second_copy_to_a_file_landing_now_is_refused() {
        let dir = std::env::temp_dir().join(format!("imux-files-twice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir.join("src/f"), &content(3, 300_000));
        assert!(std::fs::create_dir_all(dir.join("dest")).is_ok());
        let landing = Landing {
            dest: dir.join("dest/f"),
            force: false,
            most: None,
            index: None,
            tally: None,
        };
        let held = land_lock(&dir.join("dest/f")).ok().flatten();
        assert!(held.is_some());
        assert!(
            matches!(land_lock(&dir.join("dest/f")), Ok(None)),
            "held once"
        );
        let (sent, taken) = copy(dir.join("src/f"), landing.clone()).await;
        let refused = taken
            .as_ref()
            .map(|done| done.refused.join(" "))
            .unwrap_or_default();
        assert!(
            sent.is_ok() && refused.contains("another copy lands there now"),
            "{taken:?}"
        );
        assert!(!dir.join("dest/f").exists());
        drop(held);
        assert!(!dir.join("dest/.f.imux-lock").exists(), "removed as let go");
        let (sent, taken) = copy(dir.join("src/f"), landing).await;
        assert!(sent.is_ok() && taken.is_ok_and(|done| done.files == 1));
        assert_eq!(
            std::fs::read(dir.join("dest/f")).ok(),
            Some(content(3, 300_000))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A sender listing chunks without end is stopped as it lists: a
    /// short chunk (fewer bytes than MIN) is only ever the last, so a
    /// list of them is refused at its second, never held.
    #[tokio::test]
    async fn a_sender_listing_short_chunks_without_end_is_refused_as_it_lists() {
        use tokio_util::compat::TokioAsyncReadCompatExt as _;
        let dir = std::env::temp_dir().join(format!("imux-files-endless-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let landing = Landing {
            dest: dir.join("f"),
            force: false,
            most: None,
            index: None,
            tally: None,
        };
        let (a, b) = tokio::io::duplex(1 << 16);
        let sender = async move {
            let mut io = a.compat();
            let entry = serde_json::to_vec(&json!({"name": "f", "kind": "file", "size": u64::MAX}))
                .unwrap_or_default();
            send(&mut io, ENTRY, &entry).await?;
            // One-byte chunks, a frame of them after another, forever.
            let mut one = [0u8; 36];
            one[35] = 1;
            let frame: Vec<u8> = one.repeat(1000);
            for _ in 0..1_000_000 {
                send(&mut io, CHUNKS, &frame).await?;
            }
            Ok::<(), String>(())
        };
        let receiver = async move { receive(&mut b.compat(), landing).await };
        let (_, taken) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(sender, receiver)
        })
        .await
        .unwrap_or_else(|_| panic!("the receiver held the list without end"));
        let why = taken.err().unwrap_or_default();
        assert!(why.contains("out of bounds"), "{why}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn copy(from: PathBuf, landing: Landing) -> (Result<Done, String>, Result<Done, String>) {
        use tokio_util::compat::TokioAsyncReadCompatExt as _;
        let (a, b) = tokio::io::duplex(1 << 16);
        let sender = async move { send_tree(&mut a.compat(), (from, None), None, None).await };
        let receiver = async move { receive(&mut b.compat(), landing).await };
        tokio::join!(sender, receiver)
    }

    /// An index in memory: what the store's keeps, without a store.
    #[derive(Default)]
    struct Memory(std::sync::Mutex<Vec<(PathBuf, Stamp, Vec<Chunk>)>>);

    impl Index for Memory {
        fn find(&self, hashes: &[Hash]) -> Vec<(Hash, Place)> {
            let kept = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut found = Vec::new();
            for hash in hashes {
                let place = kept.iter().rev().find_map(|(path, stamp, chunks)| {
                    let chunk = chunks.iter().find(|chunk| chunk.hash == *hash)?;
                    Some(Place {
                        path: path.clone(),
                        chunk: *chunk,
                        stamp: *stamp,
                    })
                });
                found.extend(place.map(|place| (*hash, place)));
            }
            found
        }

        fn keep(&self, path: &Path, stamp: Stamp, chunks: &[Chunk]) {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((path.to_path_buf(), stamp, chunks.to_vec()));
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chunks_in_another_file_here_are_taken_from_it_while_it_is_unchanged() {
        let dir = std::env::temp_dir().join(format!("imux-files-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let big = content(11, 3 << 20);
        write(&dir.join("src/one.bin"), &big);
        let index: std::sync::Arc<Memory> = std::sync::Arc::default();
        let landing = |dest: PathBuf| Landing {
            dest,
            force: false,
            most: None,
            index: Some(index.clone()),
            tally: None,
        };
        // The first copy: all of it sent, and kept in the index.
        let (sent, taken) = copy(dir.join("src/one.bin"), landing(dir.join("a.bin"))).await;
        assert!(sent.is_ok(), "{sent:?}");
        let Ok(first) = taken else {
            panic!("{taken:?}")
        };
        assert_eq!(first.sent, big.len() as u64, "{first:?}");
        // The same content to another place: none of it sent.
        let (sent, taken) = copy(dir.join("src/one.bin"), landing(dir.join("b.bin"))).await;
        assert!(sent.is_ok(), "{sent:?}");
        let Ok(second) = taken else {
            panic!("{taken:?}")
        };
        assert_eq!(
            (second.sent, second.reused),
            (0, big.len() as u64),
            "{second:?}"
        );
        assert_eq!(std::fs::read(dir.join("b.bin")).ok(), Some(big.clone()));
        // The files it knew changed since: not taken, sent again.
        for name in ["a.bin", "b.bin"] {
            let Ok(()) = std::fs::write(dir.join(name), b"other") else {
                panic!("write");
            };
        }
        let (sent, taken) = copy(dir.join("src/one.bin"), landing(dir.join("c.bin"))).await;
        assert!(sent.is_ok(), "{sent:?}");
        let Ok(third) = taken else {
            panic!("{taken:?}")
        };
        assert_eq!(third.sent, big.len() as u64, "{third:?}");
        assert_eq!(std::fs::read(dir.join("c.bin")).ok(), Some(big));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What another node gave, when its side ends.
    type Served = tokio::task::JoinHandle<Result<u64, String>>;

    /// Another node's side of `file.chunks`, serving from `index` inside
    /// `folder`.
    fn other_node(
        index: std::sync::Arc<Memory>,
        folder: PathBuf,
    ) -> (Option<Box<dyn Duplex>>, Served) {
        use tokio_util::compat::TokioAsyncReadCompatExt as _;
        let (near, far) = tokio::io::duplex(1 << 16);
        let shares = Shares {
            folders: vec![folder],
            ..Shares::default()
        };
        let index: Indexed = Some(index);
        let served =
            tokio::spawn(async move { serve_chunks(&mut far.compat(), index, shares).await });
        (Some(Box::new(near.compat())), served)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn other_nodes_give_their_share_and_the_sender_what_they_lack() {
        use tokio_util::compat::TokioAsyncReadCompatExt as _;
        let dir = std::env::temp_dir().join(format!("imux-files-others-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let big = content(13, 4 << 20);
        write(&dir.join("src/one.bin"), &big);
        // One node has the same file in a folder it shares; one has it
        // only outside; one has nothing.
        let (shared, hidden) = (dir.join("b/shared"), dir.join("c/private"));
        write(&shared.join("one.bin"), &big);
        write(&hidden.join("one.bin"), &big);
        let index_of = |path: &Path| {
            let index: std::sync::Arc<Memory> = std::sync::Arc::default();
            let Ok(chunks) = chunks_of(path) else {
                panic!("chunks");
            };
            let Some(stamp) = Stamp::of(path) else {
                panic!("stamp");
            };
            index.keep(path, stamp, &chunks);
            index
        };
        let (b, b_served) = other_node(index_of(&shared.join("one.bin")), dir.join("b/shared"));
        let (c, c_served) = other_node(index_of(&hidden.join("one.bin")), dir.join("c/shared"));
        let (d, d_served) = other_node(std::sync::Arc::default(), dir.join("d"));
        let landing = Landing {
            dest: dir.join("a.bin"),
            force: false,
            most: None,
            index: None,
            tally: None,
        };
        let (main, far) = tokio::io::duplex(1 << 16);
        let from = dir.join("src/one.bin");
        let sender = async move { send_tree(&mut far.compat(), (from, None), None, None).await };
        let receiver =
            async move { receive_with(&mut main.compat(), landing, vec![b, c, d]).await };
        let (sent, taken) = tokio::join!(sender, receiver);
        assert!(sent.is_ok(), "{sent:?}");
        let Ok(done) = taken else { panic!("{taken:?}") };
        assert_eq!(std::fs::read(dir.join("a.bin")).ok(), Some(big.clone()));
        assert!(done.others > 0, "{done:?}");
        assert_eq!(done.sent + done.others, big.len() as u64, "{done:?}");
        let given = |served: Served| async move {
            match served.await {
                Ok(Ok(given)) => given,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(given(b_served).await, done.others, "b gave them all");
        assert_eq!(
            given(c_served).await,
            0,
            "c's file is outside what it shares"
        );
        assert_eq!(given(d_served).await, 0, "d has none");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tree_is_never_sent_by_the_name_of_no_file() {
        for (path, name) in [
            ("~", None),
            ("~/", None),
            ("..", None),
            ("~/current", Some("current")),
            ("/srv/app/", Some("app")),
        ] {
            assert_eq!(name_of(path).as_deref(), name, "{path}");
        }
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_cannot_be_read_is_said_and_the_rest_sent() {
        use std::os::unix::fs::PermissionsExt as _;
        use tokio_util::compat::TokioAsyncReadCompatExt as _;
        let dir = std::env::temp_dir().join(format!("imux-files-unread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for name in ["src/t/a", "src/t/b", "src/t/shut/c", "src/t/z"] {
            write(&dir.join(name), b"hello");
        }
        let shut = ["src/t/b", "src/t/shut"].map(|name| dir.join(name));
        let mode = |mode: u32| {
            for path in &shut {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
            }
        };
        mode(0);
        if std::fs::read(&shut[0]).is_ok() {
            // Root reads everything.
            return;
        }
        let landing = Landing {
            dest: dir.join("to"),
            force: false,
            most: None,
            index: None,
            tally: None,
        };
        let (a, b) = tokio::io::duplex(1 << 16);
        let from = dir.join("src/t");
        let sender = async move { send_tree(&mut a.compat(), (from, None), None, None).await };
        let receiver = async move { receive_with(&mut b.compat(), landing, Vec::new()).await };
        let (sent, taken) = tokio::join!(sender, receiver);
        mode(0o700);
        assert!(sent.is_ok(), "{sent:?}");
        let Ok(done) = taken else { panic!("{taken:?}") };
        assert_eq!(done.refused.len(), 2, "{done:?}");
        for name in ["a", "z"] {
            assert!(dir.join("to").join(name).exists(), "{name}: {done:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn both_sides_tally_up_to_the_trees_size() {
        use std::sync::{Arc, Mutex};
        use tokio_util::compat::TokioAsyncReadCompatExt as _;
        let dir = std::env::temp_dir().join(format!("imux-files-tally-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir.join("src/t/big.bin"), &content(5, 900_000));
        write(&dir.join("src/t/small"), b"hello");
        let watched = || {
            let seen: Arc<Mutex<Vec<(u64, u64)>>> = Arc::default();
            let into = seen.clone();
            let tally = Arc::new(Tally::new(move |done, total| {
                into.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push((done, total));
            }));
            (seen, tally)
        };
        let (sent_seen, sent_tally) = watched();
        let (taken_seen, taken_tally) = watched();
        let landing = Landing {
            dest: dir.join("dest"),
            force: false,
            most: None,
            index: None,
            tally: Some(taken_tally),
        };
        let (a, b) = tokio::io::duplex(1 << 16);
        let from = dir.join("src/t");
        let sender =
            async move { send_tree(&mut a.compat(), (from, None), None, Some(sent_tally)).await };
        let receiver = async move { receive(&mut b.compat(), landing).await };
        let (sent, taken) = tokio::join!(sender, receiver);
        assert!(sent.is_ok() && taken.is_ok(), "{sent:?} {taken:?}");
        for seen in [sent_seen, taken_seen] {
            let seen = seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_eq!(seen.last(), Some(&(900_005, 900_005)), "{seen:?}");
            assert!(
                seen.windows(2).all(|two| two[0].0 <= two[1].0),
                "never back: {seen:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_socket_in_a_tree_is_said_not_to_be_sent() {
        let dir = std::env::temp_dir().join(format!("imux-files-sock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir.join("src/a.txt"), b"a");
        let Ok(_socket) = std::os::unix::net::UnixListener::bind(dir.join("src/s")) else {
            panic!("a socket");
        };
        let landing = Landing {
            dest: dir.join("out"),
            force: false,
            most: None,
            index: None,
            tally: None,
        };
        let (Ok(sent), Ok(took)) = copy(dir.join("src"), landing).await else {
            panic!("the copy");
        };
        assert_eq!(took.files, 1);
        for done in [sent, took] {
            assert_eq!(done.refused, ["src/s: not sent: no file, folder or link"]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tree_lands_whole_and_again_sends_only_what_changed() {
        let dir = std::env::temp_dir().join(format!("imux-files-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src/build");
        let big = content(7, 600_000);
        write(&src.join("big.bin"), &big);
        write(&src.join("sub/small.txt"), b"hello");
        write(&src.join("empty"), b"");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let Ok(()) = std::fs::set_permissions(
                src.join("sub/small.txt"),
                std::fs::Permissions::from_mode(0o755),
            ) else {
                panic!("mode");
            };
            let Ok(()) = std::os::unix::fs::symlink("/etc/passwd", src.join("link")) else {
                panic!("a link");
            };
        }
        let out = dir.join("out");
        let Ok(()) = std::fs::create_dir_all(&out) else {
            panic!("out");
        };
        let landing = Landing {
            dest: out.clone(),
            force: false,
            most: None,
            index: None,
            tally: None,
        };
        let (sent, took) = copy(src.clone(), landing.clone()).await;
        let (Ok(sent), Ok(took)) = (sent, took) else {
            panic!("the copy");
        };
        assert_eq!(sent, took);
        assert_eq!(took.files, 3);
        assert_eq!(took.sent, 600_005);
        assert_eq!(
            std::fs::read(out.join("build/big.bin")).ok(),
            Some(big.clone())
        );
        assert_eq!(
            std::fs::read(out.join("build/sub/small.txt")).ok(),
            Some(b"hello".to_vec())
        );
        assert_eq!(
            std::fs::read(out.join("build/empty")).ok(),
            Some(Vec::new())
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(out.join("build/sub/small.txt"))
                .map(|meta| meta.permissions().mode())
                .unwrap_or_default();
            assert_ne!(mode & 0o100, 0, "the executable bit kept");
            assert_eq!(
                std::fs::read_link(out.join("build/link")).ok(),
                Some(PathBuf::from("/etc/passwd")),
                "a link kept as a link"
            );
        }
        // Again, unchanged: nothing sent.
        let (_, took) = copy(src.clone(), landing.clone()).await;
        let Ok(took) = took else {
            panic!("again");
        };
        assert_eq!((took.sent, took.same), (0, 3));
        // The middle of the big file changed: refused without --force,
        // then only the chunks near the change sent.
        let mut changed = big.clone();
        changed[300_000..300_010].copy_from_slice(b"0123456789");
        write(&src.join("big.bin"), &changed);
        let (_, took) = copy(src.clone(), landing.clone()).await;
        let Ok(took) = took else {
            panic!("refused");
        };
        assert_eq!(took.refused.len(), 1, "{took:?}");
        assert_eq!(std::fs::read(out.join("build/big.bin")).ok(), Some(big));
        let forced = Landing {
            force: true,
            ..landing
        };
        let (_, took) = copy(src.clone(), forced).await;
        let Ok(took) = took else {
            panic!("forced");
        };
        assert_eq!(std::fs::read(out.join("build/big.bin")).ok(), Some(changed));
        assert!(took.sent > 0 && took.sent <= u64::from(MAX) * 2, "{took:?}");
        assert!(took.reused >= 600_000 - u64::from(MAX) * 2, "{took:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_file_lands_under_a_new_name_and_never_through_a_link() {
        let dir = std::env::temp_dir().join(format!("imux-files-one-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir.join("notes.md"), b"notes");
        let (_, took) = copy(
            dir.join("notes.md"),
            Landing {
                dest: dir.join("renamed.md"),
                force: false,
                most: None,
                index: None,
                tally: None,
            },
        )
        .await;
        assert!(took.is_ok(), "{took:?}");
        assert_eq!(
            std::fs::read(dir.join("renamed.md")).ok(),
            Some(b"notes".to_vec())
        );
        // Past the most taken: refused, nothing written.
        let (_, took) = copy(
            dir.join("notes.md"),
            Landing {
                dest: dir.join("capped.md"),
                force: false,
                most: Some(2),
                index: None,
                tally: None,
            },
        )
        .await;
        assert!(took.is_ok_and(|took| took.refused.len() == 1));
        assert!(!dir.join("capped.md").exists());
        #[cfg(unix)]
        {
            // A folder whose name is a link out: nothing written through it.
            write(&dir.join("tree/inner/x.txt"), b"x");
            let outside = dir.join("outside");
            let Ok(()) = std::fs::create_dir_all(&outside) else {
                panic!("outside");
            };
            let land = dir.join("land");
            let Ok(()) = std::fs::create_dir_all(land.join("tree")) else {
                panic!("land");
            };
            let Ok(()) = std::os::unix::fs::symlink(&outside, land.join("tree/inner")) else {
                panic!("a link");
            };
            let (_, took) = copy(
                dir.join("tree"),
                Landing {
                    dest: land,
                    force: true,
                    most: None,
                    index: None,
                    tally: None,
                },
            )
            .await;
            assert!(took.is_ok_and(|took| !took.refused.is_empty()));
            assert!(
                !outside.join("x.txt").exists(),
                "never written through the link"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_file_with_its_chunks_elsewhere_in_it_is_not_the_same() {
        let dir = std::env::temp_dir().join(format!("imux-files-same-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Sent: all zeros. There: as long, half zeros, half not: every
        // chunk sent is somewhere in it, the content is not the same.
        let zeros = vec![0; 1 << 20];
        let mut there = vec![0; 1 << 19];
        there.extend(content(3, 1 << 19));
        write(&dir.join("src/disk.img"), &zeros);
        write(&dir.join("dest/disk.img"), &there);
        let (_, took) = copy(
            dir.join("src/disk.img"),
            Landing {
                dest: dir.join("dest/disk.img"),
                force: true,
                most: None,
                index: None,
                tally: None,
            },
        )
        .await;
        assert!(took.as_ref().is_ok_and(|took| took.same == 0), "{took:?}");
        assert_eq!(std::fs::read(dir.join("dest/disk.img")).ok(), Some(zeros));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_link_at_a_files_part_is_never_read_from() {
        let dir = std::env::temp_dir().join(format!("imux-files-part-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let secret = content(5, 1 << 18);
        write(&dir.join("secret"), &secret);
        write(&dir.join("src/f"), &secret);
        let Ok(()) = std::fs::create_dir_all(dir.join("dest")) else {
            panic!("dest");
        };
        // A part planted as a link to a file the sender may not read.
        let Ok(()) = std::os::unix::fs::symlink(dir.join("secret"), dir.join("dest/.f.imux-part"))
        else {
            panic!("a link");
        };
        let (_, took) = copy(
            dir.join("src/f"),
            Landing {
                dest: dir.join("dest/f"),
                force: false,
                most: None,
                index: None,
                tally: None,
            },
        )
        .await;
        let took = took.unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(took.reused, 0, "nothing taken from the link's file");
        assert_eq!(took.sent, secret.len() as u64);
        assert_eq!(std::fs::read(dir.join("dest/f")).ok(), Some(secret));
        assert!(dir.join("secret").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_file_of_more_chunks_than_a_round_comes_whole() {
        let dir = std::env::temp_dir().join(format!("imux-files-rounds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // No two chunks alike: MOST_ROUND here, at the largest each.
        let blocks = MOST_ROUND * MAX as usize * 2 / 64;
        let content: Vec<u8> = (0..blocks)
            .flat_map(|at| *blake3::hash(&at.to_le_bytes()).as_bytes())
            .collect();
        write(&dir.join("big"), &content);
        let landing = Landing {
            dest: dir.join("dest"),
            force: false,
            most: None,
            index: None,
            tally: None,
        };
        let (sent, took) = copy(dir.join("big"), landing).await;
        assert!(sent.is_ok(), "{sent:?}");
        assert!(took.is_ok(), "{took:?}");
        assert!(std::fs::read(dir.join("dest")).is_ok_and(|came| came == content));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_name_that_cannot_be_sent_is_said_not_left_out() {
        let dir = std::env::temp_dir().join(format!("imux-files-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir.join("logs/plain.log"), b"a");
        write(&dir.join("logs/at-10:00.log"), b"b");
        let (sent, took) = copy(
            dir.join("logs"),
            Landing {
                dest: dir.join("dest"),
                force: false,
                most: None,
                index: None,
                tally: None,
            },
        )
        .await;
        // On the side that sends and the side that takes: either may be
        // the person's.
        for done in [sent, took] {
            let done = done.unwrap_or_else(|why| panic!("{why}"));
            assert_eq!(done.files, 1);
            let said = done.refused.iter();
            let said = said.filter(|why| why.contains("at-10:00.log")).count();
            assert_eq!(said, 1, "{done:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_index_within_shares_finds_only_their_files() {
        let dir = std::env::temp_dir().join(format!("imux-files-within-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir.join("shared/a"), b"a");
        write(&dir.join("private/b"), b"b");
        let memory: std::sync::Arc<Memory> = std::sync::Arc::default();
        let chunk = |byte: u8| Chunk {
            hash: [byte; 32],
            offset: 0,
            len: 1,
        };
        for (path, byte) in [("shared/a", 1), ("private/b", 2)] {
            let at = dir.join(path);
            let Some(stamp) = Stamp::of(&at) else {
                panic!("{path}");
            };
            memory.keep(&at, stamp, &[chunk(byte)]);
        }
        let shares = Shares {
            folders: vec![dir.join("shared")],
            ..Shares::default()
        };
        let Some(seen) = within(Some(memory), &shares) else {
            panic!("an index");
        };
        let found = seen.find(&[[1; 32], [2; 32]]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, [1; 32]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file is cut where every imux before this one cut it: nodes of
    /// two versions find the chunks they share, and send only the rest.
    #[test]
    fn a_file_is_cut_where_it_always_was() {
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        let bytes: Vec<u8> = (0..600_001)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x.to_le_bytes()[0]
            })
            .collect();
        let path = std::env::temp_dir().join(format!("imux-cuts-{}", std::process::id()));
        assert!(std::fs::write(&path, bytes).is_ok());
        let chunks = chunks_of(&path).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        let lens: Vec<u32> = chunks.iter().map(|chunk| chunk.len).collect();
        assert_eq!(
            lens,
            [96_993, 169_265, 45_787, 64_402, 66_790, 88_956, 67_808]
        );
    }
}
