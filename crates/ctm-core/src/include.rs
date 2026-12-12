//! `include`, as i3 has it: a config line that reads other files in its
//! place.
//!
//! ```text
//! include themes/ocean          # beside the file that includes it
//! include ~/.config/imux/conf.d/*.conf
//! ```
//!
//! The files are put in, line for line, where the `include` line was, so
//! a `$variable` set before it is known in them and one they set is
//! known after; a later line wins as ever. A path is the including file's
//! folder's unless it starts with `/` or `~`; a `*` or `?` in its last
//! part matches every file there that fits, in name order, none matching
//! said and nothing read. A file already read is not read again, so two
//! files that include each other end. What it reads is [`Expanded`]: the
//! text, and where each of its lines came from, for an error to name.
//! A file over [`LARGEST`] bytes, or includes that come to more, is an
//! error: no config is that big, and each change reads it again.

use std::io::Read as _;
use std::path::{Path, PathBuf};

/// The most bytes a config file, and all it includes together, may
/// hold: 4 MiB.
pub const LARGEST: u64 = 4 * 1024 * 1024;

/// How deep includes nest before the reading stops: a chain this long
/// is a mistake.
const DEEPEST: usize = 16;

/// A config file with its includes put in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Expanded {
    /// The lines, the included ones in their place.
    pub text: String,
    /// Every file read, the first (the one asked for) first.
    paths: Vec<PathBuf>,
    /// Each line's file (its index in `paths`) and number there (from
    /// 1), by the line's index: no path per line, so a long file costs
    /// a few bytes a line.
    origins: Vec<(u32, u32)>,
    /// What was said and left out: an include that found nothing.
    pub warnings: Vec<String>,
}

impl Expanded {
    /// The file and line (from 1) that line `line` (from 1) of
    /// [`Self::text`] came from.
    #[must_use]
    pub fn origin(&self, line: usize) -> Option<(&Path, usize)> {
        let (file, at) = self.origins.get(line.checked_sub(1)?)?;
        let path = self.paths.get(usize::try_from(*file).ok()?)?;
        Some((path.as_path(), usize::try_from(*at).ok()?))
    }

    /// Every file read, the first (the one asked for) first.
    #[must_use]
    pub fn files(&self) -> Vec<&Path> {
        self.paths.iter().map(PathBuf::as_path).collect()
    }
}

/// The pattern an `include` line names, if `line` is one: its first word
/// `include`, the rest the path (quotes taken off), a comment after it
/// left out.
#[must_use]
pub fn included(line: &str) -> Option<&str> {
    let line = crate::config::uncommented(line.trim());
    let rest = line.strip_prefix("include")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim();
    let unquoted = rest
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .or_else(|| {
            rest.strip_prefix('\'')
                .and_then(|inner| inner.strip_suffix('\''))
        })
        .unwrap_or(rest);
    (!unquoted.is_empty()).then_some(unquoted)
}

/// Reads `path` with every file it includes put in its place; `home` for
/// a path starting `~`.
///
/// # Errors
///
/// `path` does not read, an included file named outright does not read,
/// includes nest past [`DEEPEST`], or a file or all of them together
/// hold more than [`LARGEST`] bytes.
pub fn expand(path: &Path, home: Option<&Path>) -> Result<Expanded, String> {
    let mut expanded = Expanded::default();
    let mut seen = Vec::new();
    read_into(path, home, 0, &mut seen, &mut expanded)?;
    Ok(expanded)
}

fn read_into(
    path: &Path,
    home: Option<&Path>,
    depth: usize,
    seen: &mut Vec<PathBuf>,
    out: &mut Expanded,
) -> Result<(), String> {
    if depth > DEEPEST {
        return Err(format!(
            "{}: includes nest past {DEEPEST} deep",
            path.display()
        ));
    }
    let known = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if seen.contains(&known) {
        return Ok(());
    }
    seen.push(known);
    let text = read_bounded(path, LARGEST.saturating_sub(out.text.len() as u64))?;
    // A file saved by Notepad and its kin starts with a byte-order mark:
    // no part of its first line.
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let folder = path.parent().unwrap_or_else(|| Path::new("."));
    let file = u32::try_from(out.paths.len()).map_err(|_| "too many files".to_owned())?;
    out.paths.push(path.to_path_buf());
    for (index, line) in text.lines().enumerate() {
        let Some(pattern) = included(line) else {
            out.text.push_str(line);
            out.text.push('\n');
            // Under `LARGEST` bytes, so under `u32::MAX` lines.
            out.origins
                .push((file, u32::try_from(index + 1).unwrap_or(u32::MAX)));
            continue;
        };
        let files = matching(&resolved(pattern, folder, home));
        if files.is_empty() {
            out.warnings.push(format!(
                "{} line {}: include {pattern}: nothing there",
                path.display(),
                index + 1
            ));
        }
        for file in files {
            read_into(&file, home, depth + 1, seen, out)?;
        }
    }
    Ok(())
}

/// `path`'s text, an error if it holds more than `room` bytes: its size
/// asked first, and the reading stopped past `room` all the same, so a
/// file that grows (or a device) is no bigger.
fn read_bounded(path: &Path, room: u64) -> Result<String, String> {
    let too_big = || {
        format!(
            "{}: over {} MiB: too big for a config (with what it includes)",
            path.display(),
            LARGEST / (1024 * 1024)
        )
    };
    let named = |err: std::io::Error| format!("{}: {err}", path.display());
    let file = std::fs::File::open(path).map_err(named)?;
    if file.metadata().map_err(named)?.len() > room {
        return Err(too_big());
    }
    let mut text = String::new();
    file.take(room.saturating_add(1))
        .read_to_string(&mut text)
        .map_err(named)?;
    if text.len() as u64 > room {
        return Err(too_big());
    }
    Ok(text)
}

/// `pattern` as a path: `~` the home folder, a relative one in `folder`.
fn resolved(pattern: &str, folder: &Path, home: Option<&Path>) -> PathBuf {
    if let Some(rest) = pattern.strip_prefix("~/")
        && let Some(home) = home
    {
        return home.join(rest);
    }
    if pattern == "~"
        && let Some(home) = home
    {
        return home.to_path_buf();
    }
    let path = Path::new(pattern);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        folder.join(path)
    }
}

/// The files `path` names: itself when its last part has no `*` or `?`
/// and it is there, else every file in its folder whose name fits, in
/// name order.
fn matching(path: &Path) -> Vec<PathBuf> {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Vec::new();
    };
    if !name.contains(['*', '?']) {
        return if path.is_file() {
            vec![path.to_path_buf()]
        } else {
            Vec::new()
        };
    }
    let folder = path.parent().unwrap_or_else(|| Path::new("."));
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|candidate| candidate.is_file())
        .filter(|candidate| {
            candidate
                .file_name()
                .and_then(|file| file.to_str())
                .is_some_and(|file| fits(name, file))
        })
        .collect();
    found.sort();
    found
}

/// Whether `name` fits `pattern`: `*` any run of characters, `?` one;
/// a name starting with `.` only a pattern that does (as a shell's and
/// i3's: `conf.d/*` never reads an editor's `.x.conf.swp`).
fn fits(pattern: &str, name: &str) -> bool {
    if name.starts_with('.') && !pattern.starts_with('.') {
        return false;
    }
    let (pattern, name): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), name.chars().collect());
    // The last `*` seen and where in the name it began to match.
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(c) if *c == '?' || *c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((at, from)) => {
                    p = at + 1;
                    n = from + 1;
                    star = Some((at, from + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for a test, empty.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ctm-include-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        dir
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            assert!(std::fs::create_dir_all(parent).is_ok());
        }
        assert!(std::fs::write(path, text).is_ok());
    }

    #[test]
    fn an_include_line_is_its_first_word_and_a_path() {
        assert_eq!(included("include themes/ocean"), Some("themes/ocean"));
        assert_eq!(included("  include \"a b\"  # mine"), Some("a b"));
        assert_eq!(included("include"), None);
        assert_eq!(included("includes x"), None);
        assert_eq!(included("# include themes/ocean"), None);
        assert_eq!(included("bindsym x include"), None);
    }

    #[test]
    fn included_files_are_read_in_place_and_their_lines_named() {
        let dir = folder("place");
        let main = dir.join("config");
        write(&main, "set $a 1\ninclude parts/one\nlast line\n");
        write(&dir.join("parts/one"), "from one\ninclude two\n");
        write(&dir.join("parts/two"), "from two\n");
        let Ok(read) = expand(&main, None) else {
            panic!("it reads");
        };
        assert_eq!(read.text, "set $a 1\nfrom one\nfrom two\nlast line\n");
        assert_eq!(read.origin(1), Some((main.as_path(), 1)));
        assert_eq!(read.origin(3), Some((dir.join("parts/two").as_path(), 1)));
        assert_eq!(read.origin(4), Some((main.as_path(), 3)));
        assert_eq!(read.files().len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_byte_order_mark_is_no_part_of_the_first_line() {
        let dir = folder("bom");
        let main = dir.join("config");
        write(&main, "\u{feff}theme tron\r\ninclude part\n");
        write(&dir.join("part"), "\u{feff}hints off\n");
        let Ok(read) = expand(&main, None) else {
            panic!("it reads");
        };
        assert_eq!(read.text, "theme tron\nhints off\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pattern_reads_every_file_that_fits_in_name_order_and_none_is_said() {
        let dir = folder("glob");
        let main = dir.join("config");
        write(&main, "include conf.d/*.conf\ninclude nowhere/*\n");
        write(&dir.join("conf.d/b.conf"), "b\n");
        write(&dir.join("conf.d/a.conf"), "a\n");
        write(&dir.join("conf.d/skip.txt"), "no\n");
        let Ok(read) = expand(&main, None) else {
            panic!("it reads");
        };
        assert_eq!(read.text, "a\nb\n");
        assert_eq!(read.warnings.len(), 1, "{:?}", read.warnings);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_is_read_once_so_files_that_include_each_other_end() {
        let dir = folder("cycle");
        let main = dir.join("config");
        write(&main, "include other\nmain\n");
        write(&dir.join("other"), "include config\nother\n");
        let Ok(read) = expand(&main, None) else {
            panic!("it reads");
        };
        assert_eq!(read.text, "other\nmain\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_home_path_is_the_home_folder_s() {
        let dir = folder("home");
        let main = dir.join("etc/config");
        write(&main, "include ~/mine\n");
        write(&dir.join("mine"), "mine\n");
        let Ok(read) = expand(&main, Some(&dir)) else {
            panic!("it reads");
        };
        assert_eq!(read.text, "mine\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_too_big_is_refused_and_lines_cost_no_path_each() {
        let dir = folder("big");
        let main = dir.join("config");
        let big = usize::try_from(LARGEST).unwrap_or(usize::MAX) + 1;
        write(&main, &"\n".repeat(big));
        let Err(err) = expand(&main, None) else {
            panic!("a file over the cap is refused");
        };
        assert!(err.contains("too big"), "{err}");
        // Two files under the cap each but over it together.
        let half = usize::try_from(LARGEST / 2).unwrap_or(0) + 1;
        write(&main, "include a\ninclude b\n");
        write(&dir.join("a"), &"\n".repeat(half));
        write(&dir.join("b"), &"\n".repeat(half));
        assert!(expand(&main, None).is_err(), "together over the cap");
        // Under it: every line still names its file.
        write(&dir.join("b"), "last\n");
        let Ok(read) = expand(&main, None) else {
            panic!("it reads");
        };
        assert_eq!(read.origin(half + 1), Some((dir.join("b").as_path(), 1)));
        assert_eq!(read.files().len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn patterns_fit_as_a_shell_s_do() {
        assert!(fits("*.conf", "a.conf"));
        assert!(fits("a*b*c", "aXbYc"));
        assert!(fits("?.conf", "a.conf"));
        assert!(!fits("*.conf", "a.conf.bak"));
        assert!(!fits("?.conf", "ab.conf"));
        assert!(fits("*", "anything"));
        // A hidden file, only by a pattern that names its dot.
        assert!(!fits("*", ".x.conf.swp"));
        assert!(!fits("*.conf", ".hidden.conf"));
        assert!(fits(".*.conf", ".hidden.conf"));
    }
}
