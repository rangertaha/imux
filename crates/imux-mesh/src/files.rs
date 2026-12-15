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

/// An entry: a file, a folder or a link (JSON).
pub const ENTRY: u8 = 1;
/// A file's chunks, each its hash and length (36 bytes); empty: the last.
pub const CHUNKS: u8 = 2;
/// The chunks wanted, each its hash (32 bytes); empty: the last.
pub const WANT: u8 = 3;
/// A wanted chunk: its hash, then its bytes.
pub const DATA: u8 = 4;
/// The sender's last frame: `{"files", "bytes"}`.
pub const END: u8 = 5;
/// The receiver's last frame: what it took ([`Done`]).
pub const DONE: u8 = 6;
/// Either side's failure: `{"error"}`.
pub const FAIL: u8 = 7;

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

impl Index for StoreIndex {
    fn find(&self, hashes: &[Hash]) -> Vec<(Hash, Place)> {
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
    let mut chunks = Vec::new();
    for cut in fastcdc::v2020::StreamCDC::new(file, MIN, AVG, MAX) {
        let cut = cut.map_err(|err| format!("{}: {err}", path.display()))?;
        chunks.push(Chunk {
            hash: *blake3::hash(&cut.data).as_bytes(),
            offset: cut.offset,
            len: u32::try_from(cut.length).map_err(|err| err.to_string())?,
        });
    }
    Ok(chunks)
}

/// The tree at `root` (a file, a folder or a link), each entry named
/// from `root`'s own name, with where it is here. Links are listed, never
/// followed; anything else (a socket, a device) is left out.
pub fn walk(root: &Path) -> Result<Vec<(Entry, PathBuf)>, String> {
    let base = root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{}: no name to send it by", root.display()))?;
    Name::parse(base)?;
    let mut found = Vec::new();
    let mut todo = vec![(base.to_owned(), root.to_path_buf())];
    while let Some((name, path)) = todo.pop() {
        let meta =
            std::fs::symlink_metadata(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        let kind = meta.file_type();
        if kind.is_symlink() {
            let target = std::fs::read_link(&path)
                .map_err(|err| format!("{}: {err}", path.display()))?
                .to_string_lossy()
                .into_owned();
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
            let mut children: Vec<(String, PathBuf)> = std::fs::read_dir(&path)
                .map_err(|err| format!("{}: {err}", path.display()))?
                .flatten()
                .filter_map(|child| {
                    let file = child.file_name().to_str()?.to_owned();
                    Name::parse(&file).ok()?;
                    Some((format!("{name}/{file}"), child.path()))
                })
                .collect();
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
        }
    }
    Ok(found)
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
    /// Bytes found here already (the file replaced, a copy cut short).
    pub reused: u64,
    /// Files already as sent: left as they were.
    pub same: u64,
    /// Entries refused, each with why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
}

impl Done {
    /// In words, for the person.
    #[must_use]
    pub fn said(&self) -> String {
        use std::fmt::Write as _;
        let mut said = format!(
            "{} file{}, {} sent, {} already there",
            self.files,
            if self.files == 1 { "" } else { "s" },
            bytes(self.sent),
            bytes(self.reused),
        );
        if self.same > 0 {
            let _ = write!(said, ", {} unchanged", self.same);
        }
        for refused in &self.refused {
            let _ = write!(said, "\nrefused: {refused}");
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
    root: PathBuf,
    index: Indexed,
) -> Result<Done, String> {
    let sent = sending(io, root, &index).await;
    if let Err(why) = &sent {
        let _ = send(io, FAIL, &fail_frame(why)).await;
    }
    sent
}

async fn sending<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    root: PathBuf,
    index: &Indexed,
) -> Result<Done, String> {
    let entries = blocking(move || walk(&root)).await?;
    let (mut files, mut total) = (0u64, 0u64);
    for (entry, path) in entries {
        let text = serde_json::to_vec(&entry).map_err(|err| err.to_string())?;
        send(io, ENTRY, &text).await?;
        if entry.kind != Kind::File {
            continue;
        }
        files += 1;
        let at = path.clone();
        let chunks = blocking(move || chunks_of(&at)).await?;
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
        let mut wanted = Vec::new();
        loop {
            match next(io).await? {
                (WANT, hashes) if hashes.is_empty() => break,
                (WANT, hashes) if hashes.len() % 32 == 0 => {
                    wanted.extend(hashes.as_chunks::<32>().0.iter().copied());
                }
                (tag, _) => return Err(format!("a frame {tag} where wants were")),
            }
        }
        let by_hash: HashMap<Hash, Chunk> =
            chunks.iter().map(|chunk| (chunk.hash, *chunk)).collect();
        let mut file =
            std::fs::File::open(&path).map_err(|err| format!("{}: {err}", path.display()))?;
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
    }
    send(
        io,
        END,
        json!({ "files": files, "bytes": total })
            .to_string()
            .as_bytes(),
    )
    .await?;
    match next(io).await? {
        (DONE, said) => serde_json::from_slice(&said).map_err(|err| err.to_string()),
        (tag, _) => Err(format!("a frame {tag} where the end was")),
    }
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
}

/// Receives a tree over `io` from a side that sends it ([`send_tree`]),
/// landing as `landing` says: what it took.
pub async fn receive<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    landing: Landing,
) -> Result<Done, String> {
    let taken = receiving(io, &landing).await;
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

async fn receiving<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    landing: &Landing,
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
    let mut taken = 0u64;
    loop {
        let (tag, frame) = next(io).await?;
        match tag {
            END => return Ok(done),
            ENTRY => {}
            tag => return Err(format!("a frame {tag} where an entry was")),
        }
        let entry: Entry =
            serde_json::from_slice(&frame).map_err(|err| format!("an entry: {err}"))?;
        let name = Name::parse(&entry.name)?;
        let path = place(landing, into_folder, &name);
        let safe = through_no_link(&root, &path);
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
                    done.refused.push(format!("{}: {why}", name.as_str()));
                }
            }
            Kind::Link => {
                let target = entry.target.clone().unwrap_or_default();
                if let Err(why) = safe.and_then(|()| link(&path, &target, landing.force)) {
                    done.refused.push(format!("{}: {why}", name.as_str()));
                }
            }
            Kind::File => {
                let mut chunks = Vec::new();
                let mut offset = 0u64;
                loop {
                    match next(io).await? {
                        (CHUNKS, listed) if listed.is_empty() => break,
                        (CHUNKS, listed) if listed.len() % 36 == 0 => {
                            for one in listed.as_chunks::<36>().0 {
                                let mut hash = [0; 32];
                                hash.copy_from_slice(&one[..32]);
                                let len = u32::from_be_bytes([one[32], one[33], one[34], one[35]]);
                                if len == 0 || len > MAX {
                                    return Err("a chunk's length out of bounds".to_owned());
                                }
                                chunks.push(Chunk { hash, offset, len });
                                offset += u64::from(len);
                            }
                        }
                        (tag, _) => return Err(format!("a frame {tag} where chunks were")),
                    }
                }
                taken = taken.saturating_add(offset);
                let refusal = safe.err().or_else(|| {
                    landing
                        .most
                        .filter(|most| taken > *most)
                        .map(|most| format!("past the {} this node takes", bytes(most)))
                });
                if let Some(why) = refusal {
                    send(io, WANT, &[]).await?;
                    done.refused.push(format!("{}: {why}", name.as_str()));
                    continue;
                }
                file(io, &path, &chunks, entry.exec, landing, &mut done)
                    .await
                    .map_err(|why| format!("{}: {why}", name.as_str()))?;
            }
        }
    }
}

/// Makes link `path` to `target` (a link there already with another
/// target replaced only when `force`).
#[cfg(unix)]
fn link(path: &Path, target: &str, force: bool) -> Result<(), String> {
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
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    path.with_file_name(format!(".{name}.imux-part"))
}

/// The chunks found here for a file landing at `path`: those of what is
/// there now and of a copy cut short before (`old_part`), each where.
fn found_here(path: &Path, old_part: &Path) -> HashMap<Hash, (PathBuf, Chunk)> {
    let mut found = HashMap::new();
    for source in [path, old_part] {
        if !std::fs::metadata(source).is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        for chunk in chunks_of(source).unwrap_or_default() {
            found
                .entry(chunk.hash)
                .or_insert_with(|| (source.to_path_buf(), chunk));
        }
    }
    found
}

/// Reads chunk `chunk` of file `path`, checked against its hash.
fn read_chunk(path: &Path, chunk: Chunk) -> Result<Vec<u8>, String> {
    let mut file = std::fs::File::open(path).map_err(|err| err.to_string())?;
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

/// What is at `path` for a file of `chunks` (`found` what of it is
/// there): a file with other content replaced only when `force`, a
/// folder or a link never.
fn in_the_way(
    path: &Path,
    chunks: &[Chunk],
    found: &HashMap<Hash, (PathBuf, Chunk)>,
    force: bool,
) -> There {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return There::Clear;
    };
    let same = meta.is_file()
        && meta.len() == chunks.iter().map(|chunk| u64::from(chunk.len)).sum::<u64>()
        && chunks
            .iter()
            .all(|chunk| found.get(&chunk.hash).is_some_and(|(from, _)| from == path));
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

/// Takes one file, `chunks` its content, landing at `path`.
async fn file<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    path: &Path,
    chunks: &[Chunk],
    exec: bool,
    landing: &Landing,
    done: &mut Done,
) -> Result<(), String> {
    let force = landing.force;
    let part = part_name(path);
    let old_part = part.with_extension("imux-part-old");
    // A copy cut short before: read from, never written over as it is.
    if std::fs::metadata(&part).is_ok() {
        let _ = std::fs::rename(&part, &old_part);
    }
    let (at, old) = (path.to_path_buf(), old_part.clone());
    let mut found = blocking(move || Ok(found_here(&at, &old))).await?;
    match in_the_way(path, chunks, &found, force) {
        There::Clear => {}
        There::Same => {
            send(io, WANT, &[]).await?;
            done.same += 1;
            let _ = std::fs::remove_file(&old_part);
            return Ok(());
        }
        There::Refused(why) => {
            send(io, WANT, &[]).await?;
            done.refused.push(why);
            return Ok(());
        }
    }
    found_elsewhere(&landing.index, chunks, &mut found).await?;
    let mut wanted = Vec::new();
    let mut asked = HashSet::new();
    for chunk in chunks {
        if !found.contains_key(&chunk.hash) && asked.insert(chunk.hash) {
            wanted.push(chunk.hash);
        }
    }
    for part in wanted.chunks(PER_FRAME) {
        send(io, WANT, &part.concat()).await?;
    }
    send(io, WANT, &[]).await?;
    let mut out =
        imux_kernel::dirs::new_theirs(&part).map_err(|err| format!("{}: {err}", part.display()))?;
    // Each chunk written once, where: one seen again is read back.
    let mut written: HashMap<Hash, Chunk> = HashMap::new();
    let mut at = 0u64;
    for chunk in chunks {
        let bytes = if let Some(earlier) = written.get(&chunk.hash).copied() {
            let from = part.clone();
            blocking(move || read_chunk(&from, earlier)).await?
        } else if let Some((from, there)) = found.get(&chunk.hash).cloned() {
            let bytes = blocking(move || read_chunk(&from, there)).await?;
            done.reused += u64::from(chunk.len);
            bytes
        } else {
            let (tag, framed) = next(io).await?;
            if tag != DATA || framed.len() < 32 || framed[..32] != chunk.hash {
                return Err("a chunk not the one wanted".to_owned());
            }
            let bytes = framed[32..].to_vec();
            if bytes.len() != chunk.len as usize || *blake3::hash(&bytes).as_bytes() != chunk.hash {
                return Err("a chunk whose hash is not its own".to_owned());
            }
            done.sent += u64::from(chunk.len);
            bytes
        };
        out = blocking(move || {
            use std::io::Write as _;
            out.write_all(&bytes).map_err(|err| err.to_string())?;
            Ok(out)
        })
        .await?;
        written.insert(
            chunk.hash,
            Chunk {
                hash: chunk.hash,
                offset: at,
                len: chunk.len,
            },
        );
        at += u64::from(chunk.len);
    }
    out.sync_all().map_err(|err| err.to_string())?;
    drop(out);
    set_exec(&part, exec)?;
    std::fs::rename(&part, path).map_err(|err| format!("{}: {err}", path.display()))?;
    let _ = std::fs::remove_file(&old_part);
    done.files += 1;
    keep_in(&landing.index, path, &laid_out(chunks)).await;
    Ok(())
}

#[cfg(unix)]
fn set_exec(path: &Path, exec: bool) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    let meta = std::fs::metadata(path).map_err(|err| err.to_string())?;
    let mode = meta.permissions().mode();
    // The executable bit as sent, where reading is let: the rest as the
    // umask made it.
    let mode = if exec {
        mode | ((mode & 0o444) >> 2)
    } else {
        mode & !0o111
    };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|err| err.to_string())
}

#[cfg(not(unix))]
fn set_exec(_: &Path, _: bool) -> Result<(), String> {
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

    async fn copy(from: PathBuf, landing: Landing) -> (Result<Done, String>, Result<Done, String>) {
        use tokio_util::compat::TokioAsyncReadCompatExt as _;
        let (a, b) = tokio::io::duplex(1 << 16);
        let sender = async move { send_tree(&mut a.compat(), from, None).await };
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
}
