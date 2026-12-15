//! Where the chunks of files sent or taken by `imux cp` are (`imux mesh`'s
//! `files.rs`): so a copy reuses what is on this machine already, in any
//! file, not only the one it replaces. Each place is kept with the file as
//! it was (its size, modified time, inode); the one that asks checks it
//! still is, and each chunk's hash, before taking it. Paths are the
//! person's: an admin's alone.

use serde_json::{Value, json};

use crate::database::Database;
use crate::entity::file_chunk;

/// The methods, and the role each needs.
pub(crate) const METHODS: [(&str, imux_kernel::Role); 2] = [
    ("store.chunks.find", imux_kernel::Role::Admin),
    ("store.chunks.keep", imux_kernel::Role::Admin),
];

/// The most places kept: past it, the oldest let go (about 100 bytes a
/// place: some 400 MB at most, for 256 TB of files in chunks of 64 KB).
const MOST: u64 = 4_000_000;

/// The most hashes one `find` asks for.
const MOST_ASKED: usize = 65_536;

/// Answers `method`, if it is one of these: `store.chunks.find`
/// (`{"hashes": [hex…]}`) gives `{"found": {hex: {"path", "offset",
/// "len", "size", "mtime_ns", "inode"}}}`; `store.chunks.keep` (`{"path",
/// "size", "mtime_ns", "inode", "chunks": [[hex, offset, len]…]}`) keeps
/// a file's, in place of what it had.
pub(crate) fn call(db: &Database, method: &str, params: &Value) -> Option<Result<Value, String>> {
    Some(match method {
        "store.chunks.find" => find(db, params),
        "store.chunks.keep" => keep(db, params),
        _ => return None,
    })
}

fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn find(db: &Database, params: &Value) -> Result<Value, String> {
    let hashes: Vec<String> = params["hashes"]
        .as_array()
        .ok_or("which hashes? (\"hashes\")")?
        .iter()
        .filter_map(Value::as_str)
        .filter(|hash| is_hash(hash))
        .map(str::to_ascii_lowercase)
        .collect();
    if hashes.len() > MOST_ASKED {
        return Err(format!("at most {MOST_ASKED} hashes at once"));
    }
    let mut found = serde_json::Map::new();
    for row in db.find_chunks(hashes)? {
        found.insert(
            row.hash.clone(),
            json!({
                "path": row.path,
                "offset": row.offset,
                "len": row.len,
                "size": row.size,
                "mtime_ns": row.mtime_ns,
                "inode": row.inode,
            }),
        );
    }
    Ok(json!({ "found": found }))
}

fn keep(db: &Database, params: &Value) -> Result<Value, String> {
    let path = params["path"].as_str().ok_or("which file? (\"path\")")?;
    if !std::path::Path::new(path).is_absolute() {
        return Err(format!("{path}: a path from /"));
    }
    let number = |key: &str| {
        params[key]
            .as_i64()
            .ok_or_else(|| format!("{key}: a number"))
    };
    let (size, mtime_ns, inode) = (number("size")?, number("mtime_ns")?, number("inode")?);
    let at_ms = i64::try_from(crate::cli::now_ms()).unwrap_or(i64::MAX);
    let mut rows = Vec::new();
    for chunk in params["chunks"]
        .as_array()
        .ok_or("its chunks? (\"chunks\")")?
    {
        let (Some(hash), Some(offset), Some(len)) = (
            chunk[0].as_str().filter(|hash| is_hash(hash)),
            chunk[1].as_i64(),
            chunk[2].as_i64(),
        ) else {
            return Err("a chunk is [hex, offset, len]".to_owned());
        };
        rows.push(file_chunk::Model {
            hash: hash.to_ascii_lowercase(),
            path: path.to_owned(),
            offset,
            len,
            size,
            mtime_ns,
            inode,
            at_ms,
        });
    }
    let kept = rows.len();
    db.keep_chunks(path.to_owned(), rows, MOST)?;
    Ok(json!({ "kept": kept }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_admin_reads_or_keeps_where_files_are() {
        for (method, role) in METHODS {
            assert_eq!(role, imux_kernel::Role::Admin, "{method}");
        }
    }

    #[test]
    fn a_hash_is_64_hex_digits() {
        assert!(is_hash(&"ab".repeat(32)));
        assert!(!is_hash("ab"));
        assert!(!is_hash(&"zz".repeat(32)));
    }
}
