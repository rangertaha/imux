#![allow(clippy::unwrap_used, reason = "a test fails by it")]

use super::*;

struct Machine {
    dir: PathBuf,
    folders: Folders,
    keychain: Keychain,
}

impl Machine {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("imux-backup-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dirs::private_dir(&dir).unwrap();
        let folders = Folders(
            ["state", "data", "config"]
                .map(|root| (root, dir.join(root).join("imux")))
                .to_vec(),
        );
        let keychain = Keychain::Folder(dir.join("keychain"));
        Self {
            dir,
            folders,
            keychain,
        }
    }

    fn put(&self, path: &str, text: &str) {
        let (root, path) = path.split_once('/').unwrap();
        let path = self.folders.named(root).unwrap().join(path);
        dirs::private_dir(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self, path: &str) -> Option<String> {
        let (root, path) = path.split_once('/').unwrap();
        std::fs::read_to_string(self.folders.named(root).unwrap().join(path)).ok()
    }

    fn write(&self) -> PathBuf {
        let file = self.dir.join("it.age");
        write_to(&self.folders, &self.keychain, &file, &words()).unwrap();
        file
    }

    fn restore(&self, file: &Path, how: &Restore) -> Result<String, String> {
        refuse_over(&self.folders, how)?;
        restore_to(&self.folders, &self.keychain, file, how, &words())
    }

    fn secret(&self, name: &str) -> Option<String> {
        let secret = self.keychain.get(name, WAIT).unwrap()?;
        Some(String::from_utf8(secret.to_vec()).unwrap())
    }

    /// Every file under it, with what is in it.
    fn all(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut all = BTreeMap::new();
        let mut folders = vec![self.dir.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    all.insert(path.clone(), std::fs::read(&path).unwrap());
                }
            }
        }
        all
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn words() -> Passphrase {
    Passphrase::from("four plain words here".to_owned())
}

const PLAIN: Restore = Restore {
    list: false,
    replace: false,
    keep_config: false,
};

fn kept(name: &str) -> Machine {
    let old = Machine::new(name);
    old.put("state/work.json", "layout");
    old.put("state/mesh/revoked", "peers");
    old.put("data/notes/a.md", "a note");
    old.put("state/cloud/errored.tfstate", "relays");
    old.put("config/config", "keys i3");
    old.put("config/mesh.toml", "pnet = \"keychain:network-1\"");
    for not in [
        "state/work.json.lock",
        "state/ids/1.socket",
        "state/mesh/key.moved",
        "state/worktrees/app/main.rs",
        "state/cloud/bin/tofu",
    ] {
        old.put(not, "not kept");
    }
    #[cfg(feature = "mesh")]
    old.keychain
        .set("mesh/network/network-1", b"swarm", WAIT)
        .unwrap();
    old
}

#[test]
fn what_is_backed_up_comes_back_on_another_machine() {
    let old = kept("back-old");
    let file = old.write();
    let bytes = std::fs::read(&file).unwrap();
    assert!(!bytes.windows(6).any(|at| at == b"a note"));
    assert!(!bytes.windows(9).any(|at| at == b"work.json"));

    let new = Machine::new("back-new");
    let said = new.restore(&file, &PLAIN).unwrap();
    assert!(said.contains("6 files"), "{said}");
    assert_eq!(new.read("state/work.json").unwrap(), "layout");
    assert_eq!(new.read("state/mesh/revoked").unwrap(), "peers");
    assert_eq!(new.read("data/notes/a.md").unwrap(), "a note");
    assert_eq!(new.read("config/config").unwrap(), "keys i3");
    for not in [
        "state/work.json.lock",
        "state/ids/1.socket",
        "state/mesh/key.moved",
        "state/worktrees/app/main.rs",
        "state/cloud/bin/tofu",
    ] {
        assert_eq!(new.read(not), None, "{not}");
    }
    #[cfg(feature = "mesh")]
    assert_eq!(new.secret("mesh/network/network-1").unwrap(), "swarm");
    // Nothing of the unpacking is left.
    assert!(new.all().keys().all(|path| {
        let path = path.display().to_string();
        !path.contains(STAGED) && !path.contains(".part-")
    }));
}

#[test]
fn a_restore_over_something_is_refused_or_sets_it_aside() {
    let old = kept("over-old");
    let file = old.write();
    let new = Machine::new("over-new");
    new.put("state/work.json", "newer layout");
    new.put("config/config", "my own");
    new.put("state/worktrees/app/main.rs", "work under way");
    new.keychain
        .set("mesh/network/network-1", b"another", WAIT)
        .unwrap();
    let before = new.all();
    let refused = new.restore(&file, &PLAIN).unwrap_err();
    assert!(refused.contains("--replace"), "{refused}");
    assert_eq!(new.all(), before);

    let how = Restore {
        replace: true,
        keep_config: true,
        ..PLAIN
    };
    let said = new.restore(&file, &how).unwrap();
    assert_eq!(new.read("state/work.json").unwrap(), "layout");
    assert_eq!(new.read("config/config").unwrap(), "my own");
    assert_eq!(new.read("config/mesh.toml"), None);
    assert_eq!(
        new.read("state/worktrees/app/main.rs").unwrap(),
        "work under way"
    );
    let aside = said
        .lines()
        .find_map(|line| line.strip_prefix("What was here is in "))
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(Path::new(aside).join("work.json")).unwrap(),
        "newer layout"
    );
    #[cfg(feature = "mesh")]
    {
        let stamp = aside.rsplit_once(ASIDE).unwrap().1;
        assert_eq!(new.secret("mesh/network/network-1").unwrap(), "swarm");
        assert_eq!(
            new.secret(&format!("replaced/{stamp}/mesh/network/network-1"))
                .unwrap(),
            "another"
        );
    }
    // Again at once: what the first set aside is kept, in its own folder.
    for _ in 0..3 {
        new.restore(&file, &how).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(Path::new(aside).join("work.json")).unwrap(),
        "newer layout"
    );
    // What was set aside is not in the next backup.
    let said = open(&new.write(), &words(), |(_, path), _, _| {
        assert!(!path.display().to_string().contains(ASIDE), "{path:?}");
        Ok(())
    });
    assert!(said.is_ok());
}

#[test]
fn a_wrong_passphrase_or_a_damaged_file_changes_nothing() {
    let old = kept("bad-old");
    let file = old.write();
    let new = Machine::new("bad-new");
    let bytes = std::fs::read(&file).unwrap();
    let bad = new.dir.join("bad.age");
    let mut flipped = bytes.clone();
    let middle = flipped.len() / 2;
    flipped[middle] ^= 1;
    for (what, bytes) in [
        ("flipped", flipped.as_slice()),
        ("cut short", &bytes[..bytes.len() - 1]),
        ("not one", b"hello"),
    ] {
        std::fs::write(&bad, bytes).unwrap();
        let before = new.all();
        assert!(new.restore(&bad, &PLAIN).is_err(), "{what}");
        assert_eq!(new.all(), before, "{what}");
    }
    std::fs::remove_file(&bad).unwrap();
    let wrong = Passphrase::from("four other words here".to_owned());
    let said = restore_to(&new.folders, &new.keychain, &file, &PLAIN, &wrong).unwrap_err();
    assert!(said.contains("another passphrase"), "{said}");
    assert!(new.all().is_empty());
}

/// Sealed with the right passphrase and still not to be followed out of
/// imux's folders.
#[test]
fn a_backup_naming_a_file_elsewhere_is_refused() {
    let new = Machine::new("out");
    for name in ["state/../../out", "other/x", "state"] {
        let mut tar = tar::Builder::new(Vec::new());
        let manifest = br#"{"format":1,"imux":"0","at":"now"}"#;
        tar.append_data(&mut header(manifest.len() as u64), MANIFEST, &manifest[..])
            .unwrap();
        let mut odd = header(1);
        odd.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        odd.set_cksum();
        tar.append(&odd, &b"x"[..]).unwrap();
        let mut recipient = age::scrypt::Recipient::new(words());
        recipient.set_work_factor(WORK);
        let sealed = age::encrypt(&recipient, &tar.into_inner().unwrap()).unwrap();
        let file = new.dir.join("odd.age");
        std::fs::write(&file, sealed).unwrap();
        let said = new.restore(&file, &PLAIN).unwrap_err();
        assert!(said.contains("not imux's"), "{name}: {said}");
        std::fs::remove_file(&file).unwrap();
        assert!(new.all().is_empty(), "{name}");
    }
}

#[cfg(feature = "mesh")]
#[test]
fn a_key_the_keychain_lost_is_said_and_a_locked_keychain_stops_it() {
    let old = kept("lost");
    old.keychain.delete("mesh/network/network-1", WAIT).unwrap();
    let file = old.dir.join("it.age");
    let said = write_to(&old.folders, &old.keychain, &file, &words()).unwrap();
    assert!(
        said.contains("MISSING: key mesh/network/network-1"),
        "{said}"
    );
    std::fs::write(old.dir.join("keychain/LOCKED"), "").unwrap();
    let file = old.dir.join("locked.age");
    assert!(write_to(&old.folders, &old.keychain, &file, &words()).is_err());
    assert!(!file.exists());
}

#[test]
fn a_restore_that_fails_part_way_puts_back_what_was_here() {
    let old = kept("part-old");
    let file = old.write();
    let new = Machine::new("part-new");
    new.put("state/work.json", "newer layout");
    // Folders where a file is to go, one not left empty of them.
    new.put("config/config/odd", "in the way");
    dirs::private_dir(&new.dir.join("config/imux/config/empty")).unwrap();
    let how = Restore {
        replace: true,
        ..PLAIN
    };
    let said = new.restore(&file, &how).unwrap_err();
    assert!(said.contains("as it was"), "{said}");
    assert_eq!(new.read("state/work.json").unwrap(), "newer layout");
    assert_eq!(new.read("config/config/odd").unwrap(), "in the way");
}

/// Killed at each step of the way, then undone by the next imux.
#[cfg(unix)]
#[test]
fn a_restore_cut_short_anywhere_is_undone() {
    let old = kept("cut-old");
    old.put("config/plugins/deploy.sh", "#!/bin/sh");
    let file = old.write();
    let how = Restore {
        replace: true,
        ..PLAIN
    };
    let new = Machine::new("cut-new");
    new.put("state/work.json", "newer layout");
    new.put("config/config", "my own");
    // Not UTF-8, as a file's name may be.
    let odd = {
        use std::os::unix::ffi::OsStrExt as _;
        let odd = std::ffi::OsStr::from_bytes(b"odd-\xff");
        new.dir.join("config/imux").join(odd)
    };
    std::fs::write(odd, "odd").unwrap();
    let dotfiles = new.dir.join("dotfiles");
    dirs::private_dir(&dotfiles).unwrap();
    std::fs::write(dotfiles.join("mine.rn"), "mine").unwrap();
    let link = new.dir.join("config/imux/plugins");
    std::os::unix::fs::symlink(&dotfiles, &link).unwrap();
    new.keychain
        .set("mesh/network/network-1", b"another", WAIT)
        .unwrap();
    // The database's lock is made by the first.
    #[cfg(feature = "store")]
    drop(unused(new.folders.state()).unwrap());
    let before = new.all();
    let undone = || journal::recover(new.folders.state(), &new.keychain);
    // Let go of: a program another test starts holds the lock too, from
    // its fork to its exec.
    let let_go = || {
        for _ in 0..200 {
            match undone() {
                Err(why) if why.contains("running") => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                done => return done,
            }
        }
        undone()
    };
    assert_eq!(undone(), Ok(false));

    let cut = |secrets: bool, moves: usize| {
        let ready = ready(&new.folders, &new.keychain, &file, &how, &words()).unwrap();
        if secrets {
            put_secrets(&new.keychain, &ready.read.secrets, &ready.stamp).unwrap();
        }
        ready.journal.go(moves).unwrap();
        let all = ready.journal.len();
        // A kill cleans nothing up, and lets the locks go.
        let Ready {
            journal, staged, ..
        } = ready;
        std::mem::forget(staged);
        assert!(undone().unwrap_err().contains("running"));
        drop(journal);
        all
    };
    let all = cut(false, 0);
    assert!(all > 8, "{all}");
    assert_eq!(let_go(), Ok(true));
    assert_eq!(new.all(), before);
    for moves in 0..=all {
        cut(true, moves);
        assert_ne!(new.all(), before);
        assert_eq!(let_go(), Ok(true), "after {moves}");
        assert_eq!(new.all(), before, "after {moves}");
        assert!(link.is_symlink(), "after {moves}");
        assert_eq!(undone(), Ok(false));
    }
    // One that cannot be undone yet is tried again.
    #[cfg(feature = "mesh")]
    {
        cut(true, all);
        let locked = new.dir.join("keychain/LOCKED");
        std::fs::write(&locked, "").unwrap();
        assert!(undone().unwrap_err().contains("cut short"));
        std::fs::remove_file(&locked).unwrap();
        assert_eq!(undone(), Ok(true));
        assert_eq!(new.all(), before);
    }
    // One that fails with the keychain locked changes nothing, and leaves
    // nothing to undo.
    #[cfg(feature = "mesh")]
    {
        let locked = new.dir.join("keychain/LOCKED");
        std::fs::write(&locked, "").unwrap();
        new.restore(&file, &how).unwrap_err();
        assert_eq!(undone(), Ok(false));
        std::fs::remove_file(&locked).unwrap();
        assert_eq!(new.all(), before);
    }
    // Nor does one whose files unpacked are gone take what is here for them.
    cut(false, 0);
    for (_, root) in &new.folders.0 {
        for entry in std::fs::read_dir(root).unwrap().flatten() {
            if entry.file_name().to_string_lossy().starts_with(STAGED) {
                std::fs::remove_dir_all(entry.path()).unwrap();
            }
        }
    }
    assert_eq!(undone(), Ok(true));
    assert_eq!(new.all(), before);
    // And then it restores.
    new.restore(&file, &how).unwrap();
    assert_eq!(new.read("state/work.json").unwrap(), "layout");
    assert_eq!(undone(), Ok(false));
}

#[cfg(unix)]
#[test]
fn a_script_still_runs_and_a_linked_folder_is_not_emptied() {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let old = kept("runs-old");
    old.put("config/plugins/deploy.sh", "#!/bin/sh");
    let script = old.dir.join("config/imux/plugins/deploy.sh");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let file = old.write();

    let new = Machine::new("runs-new");
    let dotfiles = new.dir.join("dotfiles");
    dirs::private_dir(&dotfiles).unwrap();
    std::fs::write(dotfiles.join("mine.rn"), "mine").unwrap();
    new.put("config/config", "my own");
    let config = new.dir.join("config/imux");
    std::os::unix::fs::symlink(&dotfiles, config.join("plugins")).unwrap();
    // Left by a restore cut short.
    new.put(&format!("state/{STAGED}1/work.json"), "half");
    let how = Restore {
        replace: true,
        ..PLAIN
    };
    new.restore(&file, &how).unwrap();
    assert_eq!(mode(&config.join("plugins/deploy.sh")), 0o700);
    assert_eq!(mode(&config.join("config")), 0o600);
    assert!(!config.join("plugins").is_symlink());
    let mine = std::fs::read_to_string(dotfiles.join("mine.rn")).unwrap();
    assert_eq!(mine, "mine");
    assert_eq!(std::fs::read_dir(&dotfiles).unwrap().count(), 1);
    assert!(!new.dir.join(format!("state/imux/{STAGED}1")).exists());
}

#[cfg(unix)]
#[test]
fn links_going_round_and_the_backup_itself_are_not_kept() {
    let old = kept("loop-old");
    let config = old.dir.join("config/imux");
    std::os::unix::fs::symlink(&config, config.join("imux")).unwrap();
    std::os::unix::fs::symlink("round", config.join("round")).unwrap();
    std::os::unix::fs::symlink("..", config.join("up")).unwrap();
    let file = config.join("it.age");
    write_to(&old.folders, &old.keychain, &file, &words()).unwrap();
    let new = Machine::new("loop-new");
    let said = new.restore(&file, &PLAIN).unwrap();
    assert!(said.contains("6 files"), "{said}");
}

#[cfg(feature = "store")]
#[test]
fn a_restore_under_an_open_database_is_refused() {
    let old = kept("open-old");
    let file = old.write();
    let new = Machine::new("open-new");
    let folder = new.folders.state().join(imux_state::kept::FOLDER);
    let state = imux_state::state::State::open(&folder, &new.keychain, WAIT).unwrap();
    let how = Restore {
        replace: true,
        ..PLAIN
    };
    let said = new.restore(&file, &how).unwrap_err();
    assert!(said.contains("database open"), "{said}");
    assert_eq!(new.read("state/work.json"), None);
    drop(state);
    new.restore(&file, &how).unwrap();
    assert_eq!(new.read("state/work.json").unwrap(), "layout");
}

#[test]
fn a_hidden_line_is_edited_as_it_is_typed() {
    let line = |bytes: &[u8]| hidden(bytes).map(|line| String::from_utf8(line.to_vec()).unwrap());
    assert_eq!(line(b"words\rmore").unwrap(), "words");
    assert_eq!(line("ab\u{e9}\u{7f}c\r".as_bytes()).unwrap(), "abc");
    assert_eq!(line(b"wrong\x15right\r").unwrap(), "right");
    assert_eq!(line(b"words\x03"), None);
    assert_eq!(line(b"\r"), None);
}

/// Every session is backed up, whatever its name: only a file half written
/// is left out.
#[test]
fn a_session_named_like_a_file_half_written_is_kept() {
    let left = |file: &str| left_out("state", Path::new(file));
    assert!(!left("api.new-ui.json"));
    assert!(!left("api.new-ui.kept"));
    assert!(!left("restoring.json"));
    assert!(left("web.json.new-4711-0"));
    assert!(left(journal::FILE));
    assert!(!crate::paths::valid_name(
        journal::FILE.trim_end_matches(".json")
    ));
}
