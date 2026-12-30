//! The folders imux and its extensions keep things in, found one way
//! everywhere: as the XDG Base Directory spec says, a variable that is
//! empty or not an absolute path is as if unset, so that nothing is ever
//! read from, or written to, the folder a program happens to run in.
#![allow(
    clippy::disallowed_methods,
    reason = "the one door to folders and private files"
)]

use std::ffi::OsString;
use std::path::PathBuf;

/// What an environment variable holds, by name.
type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// The person's home folder: `$HOME`, else (Windows) `%USERPROFILE%`.
#[must_use]
pub fn home() -> Option<PathBuf> {
    home_in(&system)
}

/// The config folder: `$XDG_CONFIG_HOME`, else (Windows) `%APPDATA%`,
/// else `~/.config`.
#[must_use]
pub fn config_home() -> Option<PathBuf> {
    config_home_in(&system)
}

/// The state folder: `$XDG_STATE_HOME`, else (Windows) `%LOCALAPPDATA%`,
/// else `~/.local/state`.
#[must_use]
pub fn state_home() -> Option<PathBuf> {
    state_home_in(&system)
}

/// The data folder (what the person makes: notes): `$XDG_DATA_HOME`,
/// else (Windows) `%APPDATA%`, else `~/.local/share`.
#[must_use]
pub fn data_home() -> Option<PathBuf> {
    absolute(&system, "XDG_DATA_HOME")
        .or_else(|| windows(&system, "APPDATA"))
        .or_else(|| home_in(&system).map(|home| home.join(".local").join("share")))
}

/// The runtime folder (sockets): `$XDG_RUNTIME_DIR`.
#[must_use]
pub fn runtime_dir() -> Option<PathBuf> {
    folder_var("XDG_RUNTIME_DIR")
}

/// The folder of sessions' sockets: `$IMUX_DIR`, else
/// `$XDG_RUNTIME_DIR/imux`, else (as tmux's) `/tmp/imux-$USER`. Each by
/// the XDG rule (one empty or relative is as if unset). The person's
/// `IMUX_DIR` is theirs: kept as it is, refused unless it is theirs
/// alone. imux's own is made, and kept, its owner's alone: one someone
/// else made first is refused. The one way it is found (`imux`, and an
/// extension's own sockets beside its session's: imux mesh's door).
pub fn socket_dir() -> std::io::Result<PathBuf> {
    if let Some(named) = folder_var("IMUX_DIR") {
        own_dir(&named)?;
        return Ok(named);
    }
    let dir = runtime_dir().map_or_else(
        || {
            let user = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "user".to_owned());
            std::env::temp_dir().join(format!("imux-{user}"))
        },
        |runtime| runtime.join("imux"),
    );
    private_dir(&dir)?;
    Ok(dir)
}

/// `path`, given by a person somewhere other than where this program
/// runs (a pane's command, a layout file): `~` the home folder, and a
/// relative path taken from `base` (the folder of the pane it was given
/// in), never from this program's own (a server's is wherever it was
/// started). None when it needs a home folder or a base there is not.
/// The one way such a path is read.
#[must_use]
pub fn path_in(path: &str, base: Option<&std::path::Path>) -> Option<PathBuf> {
    let path = expand_home(path)?;
    if path.is_absolute() {
        Some(path)
    } else {
        base.map(|base| base.join(path))
    }
}

/// A folder environment variable `name` names (imux's own, `IMUX_DIR`;
/// Windows', `APPDATA`), by the same rule: none when it is unset, empty
/// or not absolute. The one way a folder is read from the environment
/// outside this module (a test fails on another).
#[must_use]
pub fn folder_var(name: &str) -> Option<PathBuf> {
    absolute(&system, name)
}

/// `path` with a leading `~` (`~`, `~/x`) the home folder, as it is
/// otherwise: none when it has one and there is no home folder (never
/// `~/x` taken as a folder named `~` where the program runs).
#[must_use]
pub fn expand_home(path: &str) -> Option<PathBuf> {
    expand_home_in(path, &system)
}

/// How [`private_file`] opens a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Private {
    /// A new file: an error when one is there (a key, a certificate).
    New,
    /// Written to its end, made when missing (a log).
    Append,
    /// A log begun afresh: emptied, then written from its start, made
    /// when missing. Never a file kept: a record goes by [`write_whole`],
    /// a person's own file by [`edit_theirs`], so a write cut short never
    /// empties it.
    Log,
}

// The policy, stated once, every function below keeping to it:
//
// * A folder imux names for itself (`…/imux`, its database, worktrees,
//   the mesh's state, `/tmp/imux-$USER`) is made its owner's alone
//   (0700), and one already there is made so: [`private_dir`].
// * A folder the person names (`IMUX_DIR`) is theirs, never changed: it
//   is refused unless it is already theirs alone: [`own_dir`].
// * A private file is its owner's alone (0600), whether made now or
//   there before (a log written world-readable by an older imux is made
//   private), and the folders above it are left as they are, those made
//   for it made 0700: [`private_file`].
// * Every check is of what was opened, never of a path that could be
//   changed between the check and the use: a link at the path is
//   refused, not followed.

/// Folder `dir`, imux's own: made (with those above it it needs) when
/// missing, its owner's alone (0700); one there must be a folder of this
/// user's, not a link, and is made its owner's alone. So a folder made
/// first by someone else (in `/tmp`) is an error, never written to.
/// On Windows, a user's own folders are private already.
pub fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    make_dirs(dir)?;
    folder_check(dir, Fix::Chmod)
}

/// Folder `dir`, named by the person: made when missing (0700), and one
/// there kept as it is, but refused unless it is a folder of this
/// user's, not a link, that only they can open.
pub fn own_dir(dir: &std::path::Path) -> std::io::Result<()> {
    make_dirs(dir)?;
    folder_check(dir, Fix::Refuse)
}

/// Folder `dir`, the person's, for what they asked to be put there (a
/// copy received): made when missing, with those above it, as a program
/// they run makes one (the umask's mode); one there kept as it is. A
/// link at `dir` is refused, never followed: what lands in it could land
/// anywhere.
pub fn their_dir(dir: &std::path::Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() => Err(std::io::Error::other(format!(
            "{}: a link, not a folder",
            dir.display()
        ))),
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(std::io::Error::other(format!(
            "{}: not a folder",
            dir.display()
        ))),
        Err(_) => std::fs::DirBuilder::new().recursive(true).create(dir),
    }
}

/// The folders above `path` that are missing made, its owner's alone
/// (0700); those there left as they are, links too: for a file moved to
/// `path`, as [`private_file`] makes them for one written.
pub fn folders_above(path: &std::path::Path) -> std::io::Result<()> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map_or(Ok(()), make_dirs)
}

/// File `path`, the person's, new: made only where nothing is (never a
/// link followed, never a file written over), as a program they run
/// makes one (the umask's mode). The one way a file of theirs is made
/// whole: a copy received is written so, then moved over its place.
pub fn new_theirs(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

/// As [`new_theirs`], for a file to take the place of the one at `over`:
/// never open to more than that one is, not even as it is written. With
/// no file there (a link is none), as the umask says.
pub fn new_theirs_over(
    path: &std::path::Path,
    over: &std::path::Path,
) -> std::io::Result<std::fs::File> {
    let mut how = std::fs::OpenOptions::new();
    how.write(true).create_new(true);
    #[cfg(unix)]
    if let Some(was) = std::fs::symlink_metadata(over)
        .ok()
        .filter(std::fs::Metadata::is_file)
    {
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        how.mode(was.permissions().mode() & 0o666);
    }
    #[cfg(not(unix))]
    let _ = over;
    how.open(path)
}

/// File `path`, opened as `how` says, its owner's alone (0600) whether
/// made now or there before; a link at `path` is refused, not followed.
/// The folders above it that are missing are made 0700; those there are
/// left as they are (a folder the person named keeps its mode). The one
/// way a private file is written: no call site picks a mode.
pub fn private_file(path: &std::path::Path, how: Private) -> std::io::Result<std::fs::File> {
    folders_above(path)?;
    open_private(path, how)
}

/// Writes `bytes` as private file `path`, whole or not at all: written
/// beside it, then moved over it, so a write cut short (a full disk, a
/// kill) leaves the record as it was, never half of it. The one way a
/// kept record (a revocation list) is written.
pub fn write_whole(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    // A name of this call's own, made new (never one there): no other
    // writer, in this process or another, touches it.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut beside = path.as_os_str().to_owned();
    beside.push(format!(
        ".new-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let beside = std::path::PathBuf::from(beside);
    let written = private_file(&beside, Private::New).and_then(|mut file| {
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()
    });
    match written.and_then(|()| std::fs::rename(&beside, path)) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = std::fs::remove_file(&beside);
            Err(err)
        }
    }
}

/// Changes the person's own file `path` (a config, a manifest, a layout
/// they named) by `change`, given what it holds (none yet is empty; one
/// unreadable an error, never taken for empty and written over), and
/// writes its answer whole ([`write_whole`]); `None` leaves it as it is.
/// A link is followed (dotfiles): the file it leads to is written, the
/// link kept; a file there keeps its mode, a new one is 0600. What is
/// there must be a file of at most [`THEIRS_LARGEST`] bytes, read no
/// further (never a device, a FIFO or a folder, nor a link to one). The
/// one way a person's file is written. Whether it was.
pub fn edit_theirs(
    path: &std::path::Path,
    change: impl FnOnce(&str) -> Option<String>,
) -> std::io::Result<bool> {
    let real = match std::fs::canonicalize(path) {
        Ok(real) => real,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => dangling_target(path),
        Err(err) => return Err(err),
    };
    let (text, mode) = match read_theirs(&real) {
        Ok((text, mode)) => (text, Some(mode)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (String::new(), None),
        Err(err) => return Err(err),
    };
    let Some(text) = change(&text) else {
        return Ok(false);
    };
    if let Some(parent) = real
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        make_dirs(parent)?;
    }
    write_whole(&real, text.as_bytes())?;
    if let Some(mode) = mode {
        std::fs::set_permissions(&real, mode)?;
    }
    Ok(true)
}

/// The most bytes a person's file [`edit_theirs`] changes may hold: a
/// config's cap ([`i3tui_core::include::LARGEST`]), none of theirs imux
/// writes being bigger.
pub const THEIRS_LARGEST: u64 = i3tui_core::include::LARGEST;

/// What person's file `real` (a link's end) holds, and its mode: a file,
/// opened without waiting (a FIFO refused, never waited on), of at most
/// [`THEIRS_LARGEST`] bytes, read no further than that.
fn read_theirs(real: &std::path::Path) -> std::io::Result<(String, std::fs::Permissions)> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        rustix::fs::OFlags::NONBLOCK.bits().cast_signed(),
    );
    let file = options.open(real)?;
    let meta = file.metadata()?;
    let refused = |why: String| std::io::Error::other(format!("{}: {why}", real.display()));
    if !meta.is_file() {
        return Err(refused("not a file".to_owned()));
    }
    let too_big = || refused(format!("over {} MiB", THEIRS_LARGEST / (1024 * 1024)));
    if meta.len() > THEIRS_LARGEST {
        return Err(too_big());
    }
    let mut text = String::new();
    std::io::Read::read_to_string(
        &mut std::io::Read::take(file, THEIRS_LARGEST + 1),
        &mut text,
    )?;
    if text.len() as u64 > THEIRS_LARGEST {
        return Err(too_big());
    }
    Ok((text, meta.permissions()))
}

/// Where `path`, none there, is to be made: a link leading nowhere yet
/// (dotfiles not checked out) leads there, followed link by link (a few
/// at most) and kept; else `path`.
fn dangling_target(path: &std::path::Path) -> std::path::PathBuf {
    let mut at = path.to_path_buf();
    for _ in 0..8 {
        let Ok(to) = std::fs::read_link(&at) else {
            return at;
        };
        at = match at.parent() {
            Some(parent) if to.is_relative() => parent.join(to),
            _ => to,
        };
    }
    at
}

/// Private file `path`'s bytes, opened as [`read_kept`] opens one (a
/// link refused, only its owner's file read); one not there is an error
/// (`NotFound`), told apart from one that cannot be read.
pub fn read_private(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut open_read(path)?, &mut bytes)?;
    Ok(bytes)
}

/// `path` renamed `PATH.moved`: what it held is in the database now, and
/// it is the person's to delete. One set aside before is written over
/// only by the same bytes; else this one takes a number.
pub fn set_aside(path: &std::path::Path) -> std::io::Result<()> {
    let named = |end: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        PathBuf::from(name)
    };
    let mut to = named(".moved");
    let mut n = 1;
    while to.exists() && std::fs::read(&to)? != std::fs::read(path)? {
        n += 1;
        to = named(&format!(".{n}.moved"));
    }
    std::fs::rename(path, to)
}

/// Record `path`, which does not read, renamed `PATH.unreadable`, else the
/// first of `PATH.unreadable-2`, `-3`, … not there: one set aside before
/// is never written over. Where it went.
pub fn set_unreadable_aside(path: &std::path::Path) -> std::io::Result<PathBuf> {
    for n in 1..=1000_u32 {
        let mut aside = path.as_os_str().to_owned();
        aside.push(".unreadable");
        if n > 1 {
            aside.push(format!("-{n}"));
        }
        let aside = PathBuf::from(aside);
        // Linked under the new name only if none is there, then let go
        // of under the old: never a rename over one there.
        match std::fs::hard_link(path, &aside) {
            Ok(()) => {
                std::fs::remove_file(path)?;
                return Ok(aside);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "1000 records set aside already",
    ))
}

/// Kept record `path`'s text: none yet is empty; one unreadable is an
/// error, never taken for an empty record (what it held lost). The one
/// way a kept record is read; its lines are its reader's to check, each,
/// strictly.
/// Read as a private file is written: a link at `path` refused, not
/// followed, and only its owner's file read (never a FIFO waited on).
pub fn read_kept(path: &std::path::Path) -> std::io::Result<String> {
    match open_read(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(err),
        Ok(mut file) => {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut file, &mut text)?;
            Ok(text)
        }
    }
}

/// What [`folder_check`] does with a folder others can open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fix {
    Chmod,
    Refuse,
}

/// Makes `dir` and those above it it needs, each 0700; none when there.
fn make_dirs(dir: &std::path::Path) -> std::io::Result<()> {
    if dir.exists() {
        return Ok(());
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

#[cfg(unix)]
fn folder_check(dir: &std::path::Path, fix: Fix) -> std::io::Result<()> {
    use rustix::fs::{FileType, Mode, OFlags};
    let refused = |why: &str| std::io::Error::other(format!("{}: {why}", dir.display()));
    let fd = rustix::fs::open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|err| refused(&format!("not a folder of its own (a link, a file): {err}")))?;
    let stat = rustix::fs::fstat(&fd)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
        return Err(refused("not a folder"));
    }
    if stat.st_uid != rustix::process::getuid().as_raw() {
        return Err(refused("not this user's"));
    }
    if stat.st_mode & 0o077 != 0 {
        match fix {
            Fix::Chmod => rustix::fs::fchmod(&fd, Mode::from_raw_mode(0o700))?,
            Fix::Refuse => {
                return Err(refused(&format!(
                    "others can open it ({:o}): make it 0700",
                    stat.st_mode & 0o777
                )));
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn folder_check(dir: &std::path::Path, _: Fix) -> std::io::Result<()> {
    if std::fs::symlink_metadata(dir)?.is_dir() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "{}: not a folder",
            dir.display()
        )))
    }
}

/// Opens `path` as `flags` say, the one way a private file is opened: a
/// link refused, not followed; opened without waiting (a FIFO there is
/// refused, never waited on for a reader or writer), then found to be a
/// regular file of this user's before anything is done with it.
#[cfg(unix)]
fn open_checked(
    path: &std::path::Path,
    flags: rustix::fs::OFlags,
) -> std::io::Result<(rustix::fd::OwnedFd, rustix::fs::Stat)> {
    use rustix::fs::{FileType, Mode, OFlags};
    let fd = rustix::fs::open(
        path,
        flags | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::from_raw_mode(0o600),
    )?;
    let stat = rustix::fs::fstat(&fd)?;
    let refused = |why: &str| std::io::Error::other(format!("{}: {why}", path.display()));
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(refused("not a file"));
    }
    if stat.st_uid != rustix::process::getuid().as_raw() {
        return Err(refused("not this user's"));
    }
    rustix::fs::fcntl_setfl(&fd, rustix::fs::fcntl_getfl(&fd)? - OFlags::NONBLOCK)?;
    Ok((fd, stat))
}

#[cfg(unix)]
fn open_read(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    open_checked(path, rustix::fs::OFlags::RDONLY).map(|(fd, _)| std::fs::File::from(fd))
}

#[cfg(not(unix))]
fn open_read(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    std::fs::File::open(path)
}

#[cfg(unix)]
fn open_private(path: &std::path::Path, how: Private) -> std::io::Result<std::fs::File> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::WRONLY
        | match how {
            Private::New => OFlags::CREATE | OFlags::EXCL,
            Private::Append => OFlags::CREATE | OFlags::APPEND,
            Private::Log => OFlags::CREATE,
        };
    let (fd, stat) = open_checked(path, flags)?;
    if stat.st_mode & 0o077 != 0 {
        rustix::fs::fchmod(&fd, Mode::from_raw_mode(0o600))?;
    }
    if how == Private::Log {
        // Emptied only once it is known to be ours.
        rustix::fs::ftruncate(&fd, 0)?;
    }
    Ok(std::fs::File::from(fd))
}

#[cfg(not(unix))]
fn open_private(path: &std::path::Path, how: Private) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    match how {
        Private::New => options.write(true).create_new(true),
        // Readable too: a file opened to append alone has no read or
        // write access as Windows counts it, and LockFileEx (File::lock,
        // which every lock file here takes) refuses it, "Access is
        // denied". Its writes still go to its end.
        Private::Append => options.read(true).append(true).create(true),
        Private::Log => options.write(true).create(true).truncate(true),
    };
    options.open(path)
}

fn system(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

fn absolute(env: Env<'_>, name: &str) -> Option<PathBuf> {
    env(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn windows(env: Env<'_>, name: &str) -> Option<PathBuf> {
    absolute(env, name).filter(|_| cfg!(windows))
}

fn home_in(env: Env<'_>) -> Option<PathBuf> {
    absolute(env, "HOME").or_else(|| windows(env, "USERPROFILE"))
}

fn config_home_in(env: Env<'_>) -> Option<PathBuf> {
    absolute(env, "XDG_CONFIG_HOME")
        .or_else(|| windows(env, "APPDATA"))
        .or_else(|| home_in(env).map(|home| home.join(".config")))
}

fn state_home_in(env: Env<'_>) -> Option<PathBuf> {
    absolute(env, "XDG_STATE_HOME")
        .or_else(|| windows(env, "LOCALAPPDATA"))
        .or_else(|| home_in(env).map(|home| home.join(".local").join("state")))
}

fn expand_home_in(path: &str, env: Env<'_>) -> Option<PathBuf> {
    let rest = match path.strip_prefix('~') {
        Some("") => "",
        Some(rest) if rest.starts_with('/') || rest.starts_with(std::path::MAIN_SEPARATOR) => {
            &rest[1..]
        }
        _ => return Some(PathBuf::from(path)),
    };
    let home = home_in(env)?;
    Some(if rest.is_empty() {
        home
    } else {
        home.join(rest)
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_file_to_take_a_private_ones_place_is_private_as_it_is_made() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("imux-dirs-over-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (key, part) = (dir.join("key"), dir.join("part"));
        assert!(private_dir(&dir).is_ok() && private_file(&key, Private::New).is_ok());
        let made = new_theirs_over(&part, &key).and_then(|part| part.metadata());
        assert_eq!(
            made.ok().map(|meta| meta.permissions().mode() & 0o777),
            Some(0o600)
        );
        assert!(
            new_theirs_over(&part, &key).is_err(),
            "never over one there"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn env(pairs: &[(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs = pairs.to_vec();
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[cfg(unix)]
    #[test]
    #[expect(clippy::unwrap_used, reason = "tests")]
    fn a_kept_record_is_read_as_it_is_written_no_link_followed() {
        let dir = std::env::temp_dir().join(format!("imux-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        private_dir(&dir).unwrap();
        let record = dir.join("record");
        assert_eq!(read_kept(&record).unwrap(), "", "none yet");
        write_whole(&record, b"one\n").unwrap();
        assert_eq!(read_kept(&record).unwrap(), "one\n");
        let elsewhere = dir.join("elsewhere");
        std::fs::write(&elsewhere, b"not the record\n").unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        assert!(read_kept(&link).is_err(), "a link refused, not followed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn a_link_leading_nowhere_yet_is_kept_and_its_target_made() {
        let base = std::env::temp_dir().join(format!("imux-dangling-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        assert!(std::fs::create_dir_all(base.join("dotfiles")).is_ok());
        let link = base.join("config");
        assert!(std::os::unix::fs::symlink("dotfiles/imux", &link).is_ok());
        assert!(matches!(
            edit_theirs(&link, |_| Some("hints off\n".to_owned())),
            Ok(true)
        ));
        assert!(std::fs::symlink_metadata(&link).is_ok_and(|meta| meta.file_type().is_symlink()));
        assert_eq!(
            std::fs::read_to_string(base.join("dotfiles/imux"))
                .ok()
                .as_deref(),
            Some("hints off\n")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    #[cfg(unix)]
    fn a_file_too_big_or_no_file_is_refused_unread_and_unwritten() {
        let base = std::env::temp_dir().join(format!("imux-theirs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        assert!(std::fs::create_dir_all(&base).is_ok());
        let big = base.join("big");
        assert!(
            std::fs::File::create(&big)
                .and_then(|file| file.set_len(THEIRS_LARGEST + 1))
                .is_ok()
        );
        let mut asked = false;
        assert!(
            edit_theirs(&big, |_| {
                asked = true;
                Some(String::new())
            })
            .is_err()
        );
        assert!(!asked, "never given what it read");
        assert_eq!(
            std::fs::metadata(&big).map(|meta| meta.len()).ok(),
            Some(THEIRS_LARGEST + 1)
        );
        // A link to a device that never ends, a FIFO and a folder: refused.
        let zero = base.join("zero");
        assert!(std::os::unix::fs::symlink("/dev/zero", &zero).is_ok());
        let fifo = base.join("fifo");
        // mkfifo(1): rustix has no mknodat or mkfifoat on macOS.
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .is_ok_and(|status| status.success())
        );
        for there in [zero.as_path(), fifo.as_path(), base.as_path()] {
            assert!(
                edit_theirs(there, |_| Some("hints off\n".to_owned())).is_err(),
                "{}",
                there.display()
            );
        }
        assert!(std::fs::symlink_metadata(&zero).is_ok_and(|meta| meta.file_type().is_symlink()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_variable_empty_or_relative_is_as_if_unset() {
        let set = env(&[("HOME", "/home/a"), ("XDG_CONFIG_HOME", "/cfg")]);
        assert_eq!(config_home_in(&set), Some(PathBuf::from("/cfg")));
        for bad in ["", "relative/cfg", "."] {
            let pairs = [
                ("HOME", "/home/a"),
                ("XDG_CONFIG_HOME", bad),
                ("XDG_STATE_HOME", bad),
            ];
            let set = env(&pairs);
            assert_eq!(
                config_home_in(&set),
                Some(PathBuf::from("/home/a/.config")),
                "{bad:?}"
            );
            assert_eq!(
                state_home_in(&set),
                Some(PathBuf::from("/home/a/.local/state")),
                "{bad:?}"
            );
        }
        let homeless = env(&[("HOME", ""), ("XDG_CONFIG_HOME", "x")]);
        assert_eq!(home_in(&homeless), None);
        assert_eq!(config_home_in(&homeless), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_leading_tilde_is_the_home_folder_and_nothing_else_is() {
        let set = env(&[("HOME", "/home/a")]);
        let expanded = |path| expand_home_in(path, &set);
        assert_eq!(expanded("~/src/x"), Some(PathBuf::from("/home/a/src/x")));
        assert_eq!(expanded("~"), Some(PathBuf::from("/home/a")));
        assert_eq!(expanded("~other/x"), Some(PathBuf::from("~other/x")));
        assert_eq!(expanded("/srv/~/x"), Some(PathBuf::from("/srv/~/x")));
        // No home: none, never `~/x` where the program runs.
        let homeless = env(&[("HOME", "relative")]);
        assert_eq!(expand_home_in("~/x", &homeless), None);
        assert_eq!(
            expand_home_in("/abs", &homeless),
            Some(PathBuf::from("/abs"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_private_file_is_its_owners_alone_and_so_are_the_folders_made_for_it() {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("imux-private-{}", std::process::id()));
        let path = base.join("made/key");
        let mode = |path: &std::path::Path| {
            std::fs::metadata(path).map_or(0, |meta| meta.permissions().mode() & 0o777)
        };
        assert!(private_file(&path, Private::New).is_ok());
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&base.join("made")), 0o700);
        assert!(
            private_file(&path, Private::New).is_err(),
            "a new file is new"
        );
        for how in [Private::Append, Private::Append] {
            let wrote = private_file(&path, how).and_then(|mut file| file.write_all(b"x"));
            assert!(wrote.is_ok());
        }
        assert_eq!(std::fs::read(&path).unwrap_or_default(), b"xx");
        let wrote = private_file(&path, Private::Log).and_then(|mut file| file.write_all(b"y"));
        assert!(wrote.is_ok());
        assert_eq!(std::fs::read(&path).unwrap_or_default(), b"y");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn a_private_folder_is_made_owner_only_and_a_link_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("imux-dirs-{}", std::process::id()));
        let dir = base.join("a/b");
        assert!(private_dir(&dir).is_ok());
        let mode = |path: &std::path::Path| {
            std::fs::metadata(path).map_or(0, |meta| meta.permissions().mode() & 0o777)
        };
        assert_eq!(mode(&dir), 0o700);
        // One there, too open: made its owner's alone.
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755));
        assert!(private_dir(&dir).is_ok());
        assert_eq!(mode(&dir), 0o700);
        // A link (where someone else's folder would be): refused.
        let link = base.join("link");
        let _ = std::os::unix::fs::symlink(&dir, &link);
        assert!(private_dir(&link).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_the_person_named_is_never_changed_and_refused_when_open() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("imux-own-{}", std::process::id()));
        assert!(own_dir(&dir).is_ok(), "made when missing");
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755));
        let refused = own_dir(&dir)
            .err()
            .map(|err| err.to_string())
            .unwrap_or_default();
        assert!(refused.contains("make it 0700"), "{refused}");
        let mode = std::fs::metadata(&dir).map_or(0, |meta| meta.permissions().mode() & 0o777);
        assert_eq!(mode, 0o755, "left as it was");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_private_file_there_before_is_made_private_and_a_link_is_not_followed() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("imux-pf-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&base);
        let log = base.join("audit.log");
        let _ = std::fs::write(&log, "old\n");
        let _ = std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o644));
        assert!(private_file(&log, Private::Append).is_ok());
        let mode = std::fs::metadata(&log).map_or(0, |meta| meta.permissions().mode() & 0o777);
        assert_eq!(mode, 0o600);
        // A link planted where the file goes: refused, its target untouched.
        let target = base.join("target");
        let _ = std::fs::write(&target, "keep");
        let link = base.join("revocations");
        let _ = std::os::unix::fs::symlink(&target, &link);
        assert!(private_file(&link, Private::Log).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap_or_default(), "keep");
        let _ = std::fs::remove_dir_all(&base);
    }
}
