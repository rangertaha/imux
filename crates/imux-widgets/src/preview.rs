//! Previews of files, for a browser's third column: a folder's listing,
//! a JSON file laid out, a zip's or a tar's members, text (highlighted,
//! with the `highlight` feature), or a binary file's size.
//!
//! [`Files`] is a [`TreeSource`] over a folder (folders first, hidden
//! files left out); [`FilePreviewer`] previews its leaves with
//! [`of_file`]. Archives are listed from their own headers (a zip's
//! central directory, a tar's 512-byte headers): no dependency is
//! needed, and a compressed tar (`.tar.gz`) says what it is instead.
//!
//! ```
//! use imux_widgets::preview::{listing_of_zip, of_text};
//!
//! let text = of_text("fn main() {}\n", Some("rs"));
//! assert_eq!(text.lines.len(), 1);
//! assert!(listing_of_zip(b"not a zip").is_none());
//! ```

use std::fs;
use std::path::{Path, PathBuf};

use crate::miller::Previewer;
use crate::textview::{Document, Line, Role};
use crate::tree::{Node, TreeSource};

/// The most of a file read for its preview.
pub const READ: usize = 64 * 1024;

/// The files under a folder: folders first, then files, by name; hidden
/// ones (a leading `.`) left out.
#[derive(Debug, Clone)]
pub struct Files {
    root: PathBuf,
}

impl Files {
    /// The files under `root`.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Where `path` (keys from the root) is on disk.
    #[must_use]
    pub fn at(&self, path: &[String]) -> PathBuf {
        path.iter()
            .fold(self.root.clone(), |at, part| at.join(part))
    }
}

impl TreeSource for Files {
    fn children(&self, path: &[String]) -> Vec<Node> {
        let Ok(read) = fs::read_dir(self.at(path)) else {
            return Vec::new();
        };
        let mut nodes: Vec<Node> = read
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let folder = entry.file_type().ok()?.is_dir();
                (!name.starts_with('.')).then(|| Node::new(&name, &name, folder))
            })
            .collect();
        nodes.sort_by(|a, b| b.branch.cmp(&a.branch).then_with(|| a.key.cmp(&b.key)));
        nodes
    }
}

/// Previews [`Files`]' leaves by what they hold; with the `images`
/// feature and `FilePreviewer::with_pictures`, images drawn (the last
/// one read kept).
pub struct FilePreviewer {
    files: Files,
    #[cfg(feature = "images")]
    pictures: Option<crate::image::Pictures>,
    #[cfg(feature = "images")]
    shown: std::cell::RefCell<Option<(PathBuf, Result<crate::image::Picture, String>)>>,
}

impl FilePreviewer {
    /// Previews of the files under `root`.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            files: Files::new(root),
            #[cfg(feature = "images")]
            pictures: None,
            #[cfg(feature = "images")]
            shown: std::cell::RefCell::new(None),
        }
    }

    /// Images drawn as `pictures` draws them.
    #[cfg(feature = "images")]
    #[must_use]
    pub fn with_pictures(mut self, pictures: crate::image::Pictures) -> Self {
        self.pictures = Some(pictures);
        self
    }
}

impl Previewer for FilePreviewer {
    fn preview(&self, path: &[String], _node: &Node) -> Document {
        of_file(&self.files.at(path))
    }

    /// An image, drawn; anything else, its text.
    #[cfg(feature = "images")]
    fn draw(
        &self,
        path: &[String],
        node: &Node,
        area: ratatui::layout::Rect,
        buf: &mut ratatui::buffer::Buffer,
    ) -> bool {
        let Some(pictures) = &self.pictures else {
            return false;
        };
        if !crate::image::is_image(&node.key) {
            return false;
        }
        let at = self.files.at(path);
        let mut shown = self.shown.borrow_mut();
        if shown.as_ref().is_none_or(|(was, _)| *was != at) {
            *shown = Some((at.clone(), pictures.open(&at)));
        }
        match shown.as_mut().map(|(_, picture)| picture) {
            Some(Ok(picture)) => {
                crate::image::PictureView::new(picture).render(area, buf);
                true
            }
            _ => false,
        }
    }
}

/// A line of `text` in `role`.
fn line(text: &str, role: Role) -> Line {
    Line {
        spans: vec![(text.to_owned(), role)],
    }
}

/// A preview of the file at `path`, by what it holds.
#[must_use]
pub fn of_file(path: &Path) -> Document {
    let Ok(meta) = fs::metadata(path) else {
        return Document::plain("cannot be read");
    };
    if meta.is_dir() {
        let names: Vec<Node> = Files::new(path).children(&[]);
        return Document {
            lines: names
                .iter()
                .map(|node| {
                    line(
                        &if node.branch {
                            format!("{}/", node.key)
                        } else {
                            node.key.clone()
                        },
                        if node.branch {
                            Role::Heading(3)
                        } else {
                            Role::Plain
                        },
                    )
                })
                .collect(),
        };
    }
    // A pipe, a socket, a device: nothing to show, and never opened (a
    // named pipe's open waits for a writer, the browser with it).
    if !meta.is_file() {
        return Document::plain("not a file: nothing to show");
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let Ok(bytes) = read_head(path) else {
        return Document::plain("cannot be read");
    };
    if named(&name, ".tar.gz") || named(&name, ".tgz") || named(&name, ".gz") {
        return Document::plain(&format!(
            "compressed, {}: listed once unpacked",
            size_text(meta.len())
        ));
    }
    // Archives listed from their headers read where they are: never the
    // whole file, which may be gigabytes, read a frame.
    if named(&name, ".zip")
        && let Some(listing) = fs::File::open(path)
            .ok()
            .and_then(|mut file| zip_listing_of(&mut file, meta.len()))
    {
        return listing;
    }
    if named(&name, ".tar")
        && let Some(listing) = fs::File::open(path)
            .ok()
            .and_then(|mut file| tar_listing_of(&mut file))
    {
        return listing;
    }
    if bytes.contains(&0) {
        return Document::plain(&format!("binary, {}", size_text(meta.len())));
    }
    let text = String::from_utf8_lossy(&bytes);
    if named(&name, ".json")
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
    {
        return of_text(
            &serde_json::to_string_pretty(&value).unwrap_or_default(),
            Some("json"),
        );
    }
    let extension = path.extension().and_then(|extension| extension.to_str());
    of_text(&text, extension)
}

/// Whether file `name` ends in `suffix` (`.tar.gz`), case ignored.
fn named(name: &str, suffix: &str) -> bool {
    name.len()
        .checked_sub(suffix.len())
        .and_then(|from| name.get(from..))
        .is_some_and(|end| end.eq_ignore_ascii_case(suffix))
}

/// The first [`READ`] bytes of the file at `path`.
fn read_head(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;
    let mut bytes = Vec::with_capacity(READ);
    fs::File::open(path)?
        .take(READ as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// `bytes` as people read a size: `812 B`, `3.4 KiB`, `1.2 MiB`.
#[must_use]
pub fn size_text(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let size = bytes as f64;
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KiB", size / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MiB", size / 1_048_576.0),
        _ => format!("{:.1} GiB", size / 1_073_741_824.0),
    }
}

/// `text`, highlighted as its `extension`'s language says (with the
/// `highlight` feature), else plain.
#[must_use]
pub fn of_text(text: &str, extension: Option<&str>) -> Document {
    #[cfg(feature = "highlight")]
    if let Some(document) =
        extension.and_then(|extension| crate::highlight::highlighted(text, extension))
    {
        return document;
    }
    let _ = extension;
    Document::plain(text)
}

/// A little-endian number of `N` bytes at `at` in `bytes`.
fn number<const N: usize>(bytes: &[u8], at: usize) -> Option<u64> {
    let part = bytes.get(at..at + N)?;
    Some(
        part.iter()
            .rev()
            .fold(0, |sum, byte| (sum << 8) | u64::from(*byte)),
    )
}

/// A zip's members, from its central directory: each its size and name.
#[must_use]
pub fn listing_of_zip(bytes: &[u8]) -> Option<Document> {
    zip_listing_of(&mut std::io::Cursor::new(bytes), bytes.len() as u64)
}

/// The most of a zip's end read for its end record (the record and the
/// longest comment), and of its central directory.
const ZIP_TAIL: u64 = 22 + 65_535;
const ZIP_DIRECTORY: u64 = 16 << 20;

/// A zip of `len` bytes in `file`, listed from its end record and its
/// central directory, the rest never read.
fn zip_listing_of(file: &mut (impl std::io::Read + std::io::Seek), len: u64) -> Option<Document> {
    use std::io::{Read as _, SeekFrom};
    let tail_from = len.saturating_sub(ZIP_TAIL);
    file.seek(SeekFrom::Start(tail_from)).ok()?;
    let mut tail = Vec::new();
    file.take(ZIP_TAIL).read_to_end(&mut tail).ok()?;
    // The end of central directory record: its signature, from the end.
    let end = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|at| tail[*at..].starts_with(&[0x50, 0x4b, 0x05, 0x06]))?;
    let count = usize::try_from(number::<2>(&tail, end + 10)?).ok()?;
    let size = number::<4>(&tail, end + 12)?.min(ZIP_DIRECTORY);
    let from = number::<4>(&tail, end + 16)?;
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut bytes = Vec::new();
    file.take(size).read_to_end(&mut bytes).ok()?;
    let bytes = bytes.as_slice();
    let mut at = 0;
    let mut lines = vec![line(&format!("zip, {count} members"), Role::Muted)];
    for _ in 0..count {
        if !bytes.get(at..)?.starts_with(&[0x50, 0x4b, 0x01, 0x02]) {
            return None;
        }
        let size = number::<4>(bytes, at + 24)?;
        let name_len = usize::try_from(number::<2>(bytes, at + 28)?).ok()?;
        let extra = usize::try_from(number::<2>(bytes, at + 30)?).ok()?;
        let comment = usize::try_from(number::<2>(bytes, at + 32)?).ok()?;
        let name = String::from_utf8_lossy(bytes.get(at + 46..at + 46 + name_len)?);
        lines.push(Line {
            spans: vec![
                (format!("{:>10}  ", size_text(size)), Role::Muted),
                (name.into_owned(), Role::Plain),
            ],
        });
        at += 46 + name_len + extra + comment;
    }
    Some(Document { lines })
}

/// A tar's members, from its 512-byte headers (as far as `bytes` go):
/// each its size and name.
#[must_use]
pub fn listing_of_tar(bytes: &[u8]) -> Option<Document> {
    tar_listing_of(&mut std::io::Cursor::new(bytes))
}

/// The most members of a tar listed.
const TAR_MEMBERS: usize = 10_000;

/// A tar in `file`, listed from its headers, each read where it is (the
/// members between never read), the first [`TAR_MEMBERS`] of them.
fn tar_listing_of(file: &mut (impl std::io::Read + std::io::Seek)) -> Option<Document> {
    use std::io::SeekFrom;
    let mut header_at = |at: u64| -> Option<[u8; 512]> {
        let mut header = [0; 512];
        file.seek(SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut header).ok()?;
        Some(header)
    };
    let first = header_at(0)?;
    // The `ustar` mark of the first header.
    if first.get(257..262) != Some(b"ustar") {
        return None;
    }
    let field = |header: &[u8], from: usize, to: usize| -> String {
        let raw = &header[from..to];
        let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
        String::from_utf8_lossy(&raw[..end]).trim().to_owned()
    };
    let mut lines = Vec::new();
    let mut at = 0u64;
    let mut more = false;
    while let Some(header) = header_at(at) {
        let name = field(&header, 0, 100);
        if name.is_empty() {
            break;
        }
        if lines.len() == TAR_MEMBERS {
            more = true;
            break;
        }
        let size = u64::from_str_radix(&field(&header, 124, 136), 8).unwrap_or(0);
        lines.push(Line {
            spans: vec![
                (format!("{:>10}  ", size_text(size)), Role::Muted),
                (name, Role::Plain),
            ],
        });
        at = at.saturating_add(512 * (1 + size.div_ceil(512)));
    }
    let said = if more {
        format!("tar, its first {TAR_MEMBERS} members")
    } else {
        format!("tar, {} members", lines.len())
    };
    lines.insert(0, line(&said, Role::Muted));
    Some(Document { lines })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zip of `members` (name, stored bytes), made by hand.
    fn zip(members: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in members {
            let offset = u32::try_from(out.len()).unwrap_or(0);
            let size = u32::try_from(data.len()).unwrap_or(0);
            let name_len = u16::try_from(name.len()).unwrap_or(0);
            out.extend([0x50, 0x4b, 0x03, 0x04]);
            out.extend([0; 14]);
            out.extend(size.to_le_bytes());
            out.extend(size.to_le_bytes());
            out.extend(name_len.to_le_bytes());
            out.extend([0, 0]);
            out.extend(name.as_bytes());
            out.extend(*data);
            central.extend([0x50, 0x4b, 0x01, 0x02]);
            central.extend([0; 16]);
            central.extend(size.to_le_bytes());
            central.extend(size.to_le_bytes());
            central.extend(name_len.to_le_bytes());
            central.extend([0; 12]);
            central.extend(offset.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let start = u32::try_from(out.len()).unwrap_or(0);
        let count = u16::try_from(members.len()).unwrap_or(0);
        let length = u32::try_from(central.len()).unwrap_or(0);
        out.extend(&central);
        out.extend([0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
        out.extend(count.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(length.to_le_bytes());
        out.extend(start.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    /// A tar of `members` (name, bytes), its headers made by hand.
    fn tar(members: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, data) in members {
            let mut header = [0_u8; 512];
            header[..name.len()].copy_from_slice(name.as_bytes());
            let size = format!("{:011o}", data.len());
            header[124..135].copy_from_slice(size.as_bytes());
            header[257..262].copy_from_slice(b"ustar");
            out.extend(header);
            out.extend(*data);
            out.resize(out.len().div_ceil(512) * 512, 0);
        }
        out.extend([0; 1024]);
        out
    }

    fn texts(document: &Document) -> Vec<String> {
        document.lines.iter().map(Line::text).collect()
    }

    #[test]
    #[cfg(unix)]
    fn a_named_pipe_is_never_opened() {
        let Ok(dir) = tempfile::tempdir() else {
            return;
        };
        let fifo = dir.path().join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if !made.is_ok_and(|made| made.success()) {
            return;
        }
        // Opened, it would wait here for a writer for ever.
        let shown = of_file(&fifo);
        assert_eq!(shown.lines.len(), 1);
    }

    #[test]
    fn a_zip_and_a_tar_list_their_members() {
        let listed = listing_of_zip(&zip(&[("a.txt", b"hello"), ("dir/b.json", b"{}")]));
        assert_eq!(
            listed.as_ref().map(texts),
            Some(vec![
                "zip, 2 members".to_owned(),
                "       5 B  a.txt".to_owned(),
                "       2 B  dir/b.json".to_owned(),
            ])
        );
        let listed = listing_of_tar(&tar(&[("notes.md", &[b'x'; 600]), ("b", b"")]));
        assert_eq!(
            listed.as_ref().map(texts),
            Some(vec![
                "tar, 2 members".to_owned(),
                "     600 B  notes.md".to_owned(),
                "       0 B  b".to_owned()
            ])
        );
        assert!(listing_of_tar(b"plain text").is_none());
    }

    #[test]
    fn files_are_previewed_by_what_they_hold() {
        let Ok(folder) = tempfile::tempdir() else {
            panic!("a folder");
        };
        let write = |name: &str, bytes: &[u8]| {
            let _ = fs::write(folder.path().join(name), bytes);
        };
        write("story.json", br#"{"title":"Port deal","sources":6}"#);
        write("blob.bin", &[0, 1, 2, 3]);
        write("notes.txt", b"one\ntwo");
        // Archives past the head read for text: listed whole.
        let big = vec![b'x'; 100_000];
        write(
            "big.tar",
            &tar(&[("first", &big), ("second", b"2"), ("third", b"")]),
        );
        write("big.zip", &zip(&[("first", &big), ("second", b"2")]));
        let _ = fs::create_dir(folder.path().join("sub"));
        let preview = |name: &str| texts(&of_file(&folder.path().join(name)));
        assert_eq!(preview("story.json")[1].trim(), "\"title\": \"Port deal\",");
        assert_eq!(preview("blob.bin"), ["binary, 4 B"]);
        assert_eq!(preview("notes.txt"), ["one", "two"]);
        assert_eq!(preview("big.tar")[0], "tar, 3 members");
        assert_eq!(preview("big.zip")[0], "zip, 2 members");
        assert!(preview("big.zip")[2].ends_with("second"));
        let listed = Files::new(folder.path()).children(&[]);
        let keys: Vec<&str> = listed.iter().map(|node| node.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "sub",
                "big.tar",
                "big.zip",
                "blob.bin",
                "notes.txt",
                "story.json"
            ],
            "folders first"
        );
    }

    #[test]
    fn sizes_read_as_people_read_them() {
        assert_eq!(size_text(812), "812 B");
        assert_eq!(size_text(3_500), "3.4 KiB");
        assert_eq!(size_text(5_000_000), "4.8 MiB");
    }
}
