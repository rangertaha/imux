//! What an agent's CLI says it used, read from the files the CLI keeps
//! of its own sessions: exact counts, never guessed from its screen.
//!
//! Claude Code writes each session to
//! `~/.claude/projects/PROJECT/SESSION.jsonl` (`$CLAUDE_CONFIG_DIR` in
//! place of `~/.claude`), and the agents a session starts beside it, in
//! `SESSION/subagents/*.jsonl`. Each reply is a line with its message's
//! `usage`; a reply of several parts is several lines of the same
//! message `id`, counted once: the most any of them says.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Where a CLI keeps what it used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Usage {
    /// Claude Code's session files: the agent started with
    /// `--session-id`, so its file is known.
    Claude,
}

/// Tokens used, by kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tokens {
    /// Input not read from the cache, nor written to it.
    pub input: u64,
    /// Output, thinking included.
    pub output: u64,
    /// Input written to the cache.
    pub cache_write: u64,
    /// Input read from the cache.
    pub cache_read: u64,
}

impl Tokens {
    /// Every token, of every kind: what a token budget counts.
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_write)
            .saturating_add(self.cache_read)
    }

    /// What these are more than `before`, by kind.
    const fn past(&self, before: &Self) -> Self {
        Self {
            input: self.input.saturating_sub(before.input),
            output: self.output.saturating_sub(before.output),
            cache_write: self.cache_write.saturating_sub(before.cache_write),
            cache_read: self.cache_read.saturating_sub(before.cache_read),
        }
    }

    /// As `agent.list` says it.
    #[must_use]
    pub fn to_value(&self) -> serde_json::Value {
        serde_json::json!({
            "input": self.input,
            "output": self.output,
            "cache_write": self.cache_write,
            "cache_read": self.cache_read,
            "total": self.total(),
        })
    }

    fn add(&mut self, other: &Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
    }
}

/// Claude Code's folder: `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
#[must_use]
pub fn claude_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| imux_kernel::dirs::home().map(|home| home.join(".claude")))
}

/// What one agent's session used so far, read a little more each time:
/// only what was written since the last read.
#[derive(Debug, Default)]
pub struct Reader {
    /// Each file read, and how far.
    read: BTreeMap<PathBuf, u64>,
    /// The messages counted.
    seen: BTreeMap<String, Tokens>,
    tokens: Tokens,
    /// The project folder the session's own file was found in: looked in
    /// alone from then on, never every project again.
    project: Option<PathBuf>,
    /// Read for the last time (its agent ended): never read again.
    closed: bool,
}

impl Reader {
    /// What it used: read on from where the last read stopped, in the
    /// files of session `session` under Claude Code's folder `dir`.
    pub fn update(&mut self, dir: &Path, session: &str) -> Tokens {
        self.read_on(dir, session, false)
    }

    /// [`Reader::update`]; `last`, a line with no end to it is read too.
    fn read_on(&mut self, dir: &Path, session: &str, last: bool) -> Tokens {
        if self.closed {
            return self.tokens;
        }
        let files = if let Some(project) = &self.project {
            project_files(project, session)
        } else {
            let files = session_files(dir, session);
            let own = format!("{session}.jsonl");
            self.project = files
                .iter()
                .find(|file| file.file_name().is_some_and(|name| *name == *own))
                .and_then(|file| file.parent())
                .map(Path::to_path_buf);
            files
        };
        for file in files {
            let from = self.read.get(&file).copied().unwrap_or(0);
            let (lines, to) = new_lines(&file, from, last);
            self.read.insert(file, to);
            for line in lines.lines() {
                if let Some((id, tokens)) = message_usage(line) {
                    // Said again, a part of it written so far: what it says
                    // more than before.
                    let before = self.seen.entry(id).or_default();
                    self.tokens.add(&tokens.past(before));
                    before.add(&tokens.past(before));
                }
            }
        }
        self.tokens
    }

    /// What it used, as last read.
    #[must_use]
    pub const fn tokens(&self) -> Tokens {
        self.tokens
    }

    /// Read once more, for the last time: its agent ended, so nothing
    /// more is written, and it is never looked for again (one that never
    /// wrote a file included).
    pub fn close(&mut self, dir: &Path, session: &str) -> Tokens {
        let tokens = self.read_on(dir, session, true);
        self.closed = true;
        tokens
    }

    /// Whether it was read for the last time ([`Reader::close`]).
    #[must_use]
    pub const fn closed(&self) -> bool {
        self.closed
    }
}

/// Session `session`'s files: its own, in whichever project folder, and
/// its agents'.
fn session_files(dir: &Path, session: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(projects) = std::fs::read_dir(dir.join("projects")) else {
        return files;
    };
    for project in projects.flatten() {
        files.extend(project_files(&project.path(), session));
    }
    files.sort();
    files
}

/// Session `session`'s files in project folder `project`: its own and
/// its agents'.
fn project_files(project: &Path, session: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let own = project.join(format!("{session}.jsonl"));
    if own.is_file() {
        files.push(own);
    }
    if let Ok(agents) = std::fs::read_dir(project.join(session).join("subagents")) {
        files.extend(
            agents
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl")),
        );
    }
    files.sort();
    files
}

/// The whole lines file `file` has past byte `from`, and where they end:
/// a line still being written is left for the next read, when there is
/// one (not `last`).
fn new_lines(file: &Path, from: u64, last: bool) -> (String, u64) {
    let Ok(mut opened) = std::fs::File::open(file) else {
        return (String::new(), from);
    };
    let len = opened.metadata().map_or(0, |meta| meta.len());
    // Shorter than read: written again from the start.
    let from = if len < from { 0 } else { from };
    if opened.seek(SeekFrom::Start(from)).is_err() {
        return (String::new(), from);
    }
    let mut bytes = Vec::new();
    if opened.read_to_end(&mut bytes).is_err() {
        return (String::new(), from);
    }
    if !last {
        let end = bytes.iter().rposition(|&byte| byte == b'\n');
        bytes.truncate(end.map_or(0, |end| end + 1));
    }
    let to = from + bytes.len() as u64;
    (String::from_utf8_lossy(&bytes).into_owned(), to)
}

/// A reply's message id and what it used, if `line` is one.
fn message_usage(line: &str) -> Option<(String, Tokens)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let message = &value["message"];
    let usage = &message["usage"];
    if !usage.is_object() {
        return None;
    }
    let id = message["id"]
        .as_str()
        .or_else(|| value["uuid"].as_str())?
        .to_owned();
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    Some((
        id,
        Tokens {
            input: count("input_tokens"),
            output: count("output_tokens"),
            cache_write: count("cache_creation_input_tokens"),
            cache_read: count("cache_read_input_tokens"),
        },
    ))
}

/// A new session id: a random UUID (version 4), as `--session-id` takes.
#[must_use]
pub fn new_session() -> String {
    use std::hash::{BuildHasher, Hasher};
    let half = |salt: u64| {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(salt);
        hasher.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos()),
        );
        hasher.write_u32(std::process::id());
        hasher.finish()
    };
    let bits = (u128::from(half(1)) << 64) | u128::from(half(2));
    // Version 4, variant 1.
    let bits = (bits & !(0xf << 76) | (0x4 << 76)) & !(0x3 << 62) | (0x2 << 62);
    let hex = format!("{bits:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(id: &str, input: u64, output: u64, write: u64, read: u64) -> String {
        format!(
            "{{\"type\":\"assistant\",\"message\":{{\"id\":\"{id}\",\"usage\":{{\"input_tokens\":{input},\"output_tokens\":{output},\"cache_creation_input_tokens\":{write},\"cache_read_input_tokens\":{read}}}}}}}\n"
        )
    }

    #[test]
    fn a_session_is_counted_once_a_message_and_read_on_from_where_it_stopped() {
        let dir = std::env::temp_dir().join(format!("imux-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let project = dir.join("projects/-work-repo");
        let Ok(()) = std::fs::create_dir_all(project.join("s1/subagents")) else {
            panic!("the folders");
        };
        let file = project.join("s1.jsonl");
        // One reply in two parts (one message, the first said as it began),
        // a line not a reply, and
        // half a line still being written.
        let text = format!(
            "{}{}{{\"type\":\"user\"}}\n{}",
            reply("m1", 2, 1, 100, 1000),
            reply("m1", 2, 10, 100, 1000),
            "{\"type\":\"assist"
        );
        let Ok(()) = std::fs::write(&file, text) else {
            panic!("the session file");
        };
        let mut reader = Reader::default();
        let tokens = reader.update(&dir, "s1");
        assert_eq!(
            tokens,
            Tokens {
                input: 2,
                output: 10,
                cache_write: 100,
                cache_read: 1000
            }
        );
        assert_eq!(tokens.total(), 1112);
        // The half line finished, a reply more, and an agent it started.
        let Ok(mut open) = std::fs::OpenOptions::new().append(true).open(&file) else {
            panic!("the session file");
        };
        let Ok(()) = std::io::Write::write_all(
            &mut open,
            format!("ant\"}}\n{}", reply("m2", 1, 5, 0, 50)).as_bytes(),
        ) else {
            panic!("written");
        };
        let Ok(()) = std::fs::write(
            project.join("s1/subagents/agent-a.jsonl"),
            reply("m3", 3, 7, 0, 0),
        ) else {
            panic!("the agent's file");
        };
        assert_eq!(reader.update(&dir, "s1").total(), 1112 + 56 + 10);
        // Read again, nothing new: the same.
        assert_eq!(reader.update(&dir, "s1").total(), 1178);
        // Another session's files are not its.
        assert_eq!(Reader::default().update(&dir, "s2"), Tokens::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn its_project_is_looked_in_alone_once_found_and_a_closed_one_is_read_no_more() {
        let dir = std::env::temp_dir().join(format!("imux-usage-close-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let project = dir.join("projects/-work-repo");
        let Ok(()) = std::fs::create_dir_all(&project) else {
            panic!("the folders");
        };
        let Ok(()) = std::fs::write(project.join("s1.jsonl"), reply("m1", 1, 1, 0, 0)) else {
            panic!("the session file");
        };
        let mut reader = Reader::default();
        assert_eq!(reader.update(&dir, "s1").total(), 2);
        assert_eq!(reader.project.as_deref(), Some(project.as_path()));
        // A file of the same name in another project is not looked for.
        let other = dir.join("projects/-elsewhere");
        let Ok(()) = std::fs::create_dir_all(&other) else {
            panic!("the other folder");
        };
        let Ok(()) = std::fs::write(other.join("s1.jsonl"), reply("m9", 100, 0, 0, 0)) else {
            panic!("the other file");
        };
        assert_eq!(reader.update(&dir, "s1").total(), 2);
        // Closed: read once more, then never again.
        let Ok(()) = std::fs::write(
            project.join("s1.jsonl"),
            // The last line with no end to it.
            format!("{}{}", reply("m1", 1, 1, 0, 0), reply("m2", 3, 0, 0, 0)).trim_end(),
        ) else {
            panic!("written");
        };
        assert_eq!(reader.close(&dir, "s1").total(), 5);
        assert!(reader.closed());
        let Ok(()) = std::fs::write(
            project.join("s1.jsonl"),
            format!(
                "{}{}{}",
                reply("m1", 1, 1, 0, 0),
                reply("m2", 3, 0, 0, 0),
                reply("m3", 7, 0, 0, 0)
            ),
        ) else {
            panic!("written");
        };
        assert_eq!(reader.update(&dir, "s1").total(), 5);
        // One that never wrote a file is closed all the same.
        let mut never = Reader::default();
        assert_eq!(never.close(&dir, "s3").total(), 0);
        assert!(never.closed());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_session_is_a_version_4_uuid() {
        let one = new_session();
        assert_eq!(one.len(), 36);
        assert_eq!(&one[14..15], "4");
        assert!(matches!(&one[19..20], "8" | "9" | "a" | "b"), "{one}");
        assert_ne!(one, new_session());
    }
}
