//! `imux state clean`: the files an older imux kept things in, renamed
//! `.moved` as what they held went into the database or the keychain,
//! listed and, once the person says so, deleted.

use std::io::{BufRead, IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};

use imux_kernel::dirs;

/// A file moved from.
#[derive(Debug, PartialEq, Eq)]
struct Moved {
    path: PathBuf,
    bytes: u64,
    /// It holds a private key.
    key: bool,
}

/// Where imux kept files, `*` a name in it: in the state folder, then in
/// the data folder. Only these are looked for: a `.moved` file elsewhere
/// (an agent's worktree, an extension's folder) is not imux's.
const STATE: [&str; 12] = [
    "*.json",
    "fleet.toml",
    "agents/*.json",
    "chat/me.json",
    "dag/runs/*/*.json",
    "mesh/*.chain",
    "mesh/audit.log",
    "mesh/audit.log.1",
    "mesh/config.json",
    "mesh/handovers",
    "mesh/revocations",
    "mesh/revoked",
];
const KEYS: [&str; 4] = [
    "mesh/key",
    "mesh/network-*.pnet",
    "mesh/ca/ca.key",
    "mesh/ca/root.key",
];
const DATA: [&str; 1] = ["notes/*.md"];

/// imux's database, in the state folder.
const DATABASE: &str = "kept/state.sqlite3";

/// `imux state clean`: deleted when `yes`, or when the person answers so.
pub(crate) fn run(yes: bool) -> Result<(), String> {
    let folder = |home: Option<PathBuf>| home.map(|home| home.join("imux"));
    let state = folder(dirs::state_home()).ok_or("neither XDG_STATE_HOME nor HOME is set")?;
    let mut found = find(&state, &STATE);
    found.extend(find(&state, &KEYS));
    if let Some(data) = folder(dirs::data_home()) {
        found.extend(find(&data, &DATA));
    }
    if found.is_empty() {
        println!("Nothing to clean: no file an older imux kept is left.");
        return Ok(());
    }
    // Locked or lost, it may be that these are all there is. Looked for
    // first: opened, one that is not there is made.
    let shut = |why| format!("imux's database does not open, so nothing is deleted: {why}");
    if !state.join(DATABASE).exists() || crate::kept::state(&state).map_err(shut)?.is_none() {
        return Err("imux has no database here, so nothing is deleted".to_owned());
    }
    let (gone, kept) = apart(found, in_keychain);
    for (file, why) in &kept {
        println!("{}  stays: {why}", file.path.display());
    }
    if gone.is_empty() {
        return Ok(());
    }
    for file in &gone {
        let key = if file.key { ", a private key" } else { "" };
        println!("{}  ({}{key})", file.path.display(), size(file.bytes));
    }
    let total = gone.iter().map(|file| file.bytes).sum();
    let files = if gone.len() == 1 { "file" } else { "files" };
    println!(
        "{} {files}, {}, moved into imux's database or the keychain.",
        gone.len(),
        size(total)
    );
    if !yes && !std::io::stdin().is_terminal() {
        println!("`imux state clean --yes` deletes them.");
        return Ok(());
    }
    if !yes && !agreed(&mut std::io::stdin().lock())? {
        println!("Nothing deleted.");
        return Ok(());
    }
    delete(&gone)?;
    println!("Deleted.");
    if gone
        .iter()
        .any(|file| file.path.ends_with("mesh/key.moved"))
    {
        println!(
            "A deleted file can sometimes be read off the disk still: `imux mesh key rotate` gives the node a new key."
        );
    }
    Ok(())
}

/// The files moved from at `places` in `folder`, sorted.
fn find(folder: &Path, places: &[&str]) -> Vec<Moved> {
    let mut found = Vec::new();
    for place in places {
        let (within, name) = place.rsplit_once('/').unwrap_or(("", place));
        for dir in folders(folder, within) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let is = entry
                    .file_name()
                    .to_str()
                    .and_then(moved_from)
                    .is_some_and(|from| matches(name, from));
                // A link is the person's, and what it leads to.
                let file = std::fs::symlink_metadata(entry.path()).ok();
                if let Some(file) = file.filter(|file| is && file.is_file()) {
                    found.push(Moved {
                        path: entry.path(),
                        bytes: file.len(),
                        key: KEYS.contains(place),
                    });
                }
            }
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

/// The folders `within` names under `folder`, a `*` each there.
fn folders(folder: &Path, within: &str) -> Vec<PathBuf> {
    let mut at = vec![folder.to_owned()];
    for part in within.split('/').filter(|part| !part.is_empty()) {
        at = at
            .iter()
            .flat_map(|dir| {
                if part == "*" {
                    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
                    entries.map(|entry| entry.path()).collect()
                } else {
                    vec![dir.join(part)]
                }
            })
            .filter(|dir| std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()))
            .collect();
    }
    at
}

/// The name `name` was before it was set aside (`NAME.moved`, or
/// `NAME.2.moved`: [`dirs::set_aside`]).
fn moved_from(name: &str) -> Option<&str> {
    let name = name.strip_suffix(".moved")?;
    match name.rsplit_once('.') {
        Some((before, n)) if n != "1" && n.parse::<u32>().is_ok() => Some(before),
        _ => Some(name),
    }
}

/// Whether `name` is `pattern`, whose `*` is any name.
fn matches(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        Some((begin, end)) => {
            name.len() > begin.len() + end.len() && name.starts_with(begin) && name.ends_with(end)
        }
        None => name == pattern,
    }
}

/// `found` apart: those to delete, and those that stay, each with why. A
/// key `held` does not find in the keychain may be the only one.
fn apart(
    found: Vec<Moved>,
    held: impl Fn(&Path) -> Result<bool, String>,
) -> (Vec<Moved>, Vec<(Moved, String)>) {
    let (mut gone, mut kept) = (Vec::new(), Vec::new());
    for file in found {
        match if file.key { held(&file.path) } else { Ok(true) } {
            Ok(true) => gone.push(file),
            Ok(false) => kept.push((
                file,
                "the keychain does not have this key, so it may be the only copy".to_owned(),
            )),
            Err(why) => kept.push((file, why)),
        }
    }
    (gone, kept)
}

#[cfg(feature = "mesh")]
fn in_keychain(path: &Path) -> Result<bool, String> {
    imux_mesh::vault::in_keychain(path)
}

#[cfg(not(feature = "mesh"))]
fn in_keychain(_: &Path) -> Result<bool, String> {
    Err("this imux is built without the mesh, whose key it is".to_owned())
}

/// Whether the person says yes on `input`: only `y` or `yes` is.
fn agreed(input: &mut impl BufRead) -> Result<bool, String> {
    print!("Delete them? [y/N] ");
    std::io::stdout().flush().map_err(|err| err.to_string())?;
    let mut line = Vec::new();
    imux_kernel::read::line(input, &mut line, 64).map_err(|err| err.to_string())?;
    let line = String::from_utf8_lossy(&line).trim().to_lowercase();
    Ok(line == "y" || line == "yes")
}

fn delete(files: &[Moved]) -> Result<(), String> {
    for file in files {
        std::fs::remove_file(&file.path)
            .map_err(|err| format!("{}: {err}", file.path.display()))?;
    }
    Ok(())
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} bytes"),
        1024..1_048_576 => format!("{} KB", bytes / 1024),
        _ => format!("{} MB", bytes / 1_048_576),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test fails by it")]

    use super::*;

    #[test]
    fn only_what_imux_set_aside_where_it_kept_it_is_found() {
        let dir = std::env::temp_dir().join(format!("imux-clean-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let write = |name: &str| {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        };
        let ours = [
            "a.b.json.moved",
            "a.json.2.moved",
            "agents/id.json.moved",
            "dag/runs/id/plan-1.json.moved",
            "mesh/audit.log.1.moved",
            "mesh/session.chain.moved",
        ];
        let keys = ["mesh/key.moved", "mesh/network-1f.pnet.moved"];
        ours.iter().chain(&keys).for_each(|name| write(name));
        for not in [
            "a.json",
            "mesh/key",
            "mesh/notes.moved",
            "worktrees/w/a.json.moved",
            "other/a.json.moved",
            ".json.moved",
        ] {
            write(not);
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("a.json"), dir.join("link.json.moved")).unwrap();
        let found = find(&dir, &STATE);
        let names: Vec<_> = found
            .iter()
            .map(|file| file.path.strip_prefix(&dir).unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, ours);

        let mut all = find(&dir, &KEYS);
        assert!(all.len() == 2 && all.iter().all(|file| file.key));
        all.extend(found);
        let (gone, kept) = apart(all, |path| Ok(path.ends_with("mesh/key.moved")));
        assert_eq!(kept.len(), 1, "a key found nowhere else");
        delete(&gone).unwrap();
        assert!(dir.join("a.json").exists() && find(&dir, &STATE).is_empty());
        let left = find(&dir, &KEYS);
        assert!(left.len() == 1 && left[0].path.ends_with("network-1f.pnet.moved"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_a_plain_yes_deletes() {
        for (said, is) in [
            ("y\n", true),
            ("YES\n", true),
            ("\n", false),
            ("", false),
            ("yep\n", false),
        ] {
            assert_eq!(agreed(&mut said.as_bytes()), Ok(is), "{said:?}");
        }
    }
}
