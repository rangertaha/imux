//! `imux backup` and `imux restore`: what imux keeps on this machine as
//! one file, sealed with a passphrase.
//!
//! The file is a tar inside an age file (<https://age-encryption.org>), so
//! `age -d FILE | tar -x` opens it without imux. In it, `imux-backup.json`
//! first (what it is), then `secrets.json` (what the keychain keeps for
//! imux), then the files of the state, data and config folders under
//! `state/`, `data/` and `config/`, the database a copy of one moment.

use std::collections::BTreeMap;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use imux_kernel::dirs;
use imux_kernel::keychain::Keychain;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// The format this imux writes, and the newest it reads.
const FORMAT: u32 = 1;

const MANIFEST: &str = "imux-backup.json";
const SECRETS: &str = "secrets.json";

/// The fewest characters of a passphrase: the file may be taken, and
/// guessed at for as long as one likes.
const SHORTEST: usize = 12;

/// The work of one guess (scrypt's log2 N: 256 MB, about a second), as
/// the `age` program's; tests' is light.
const WORK: u8 = if cfg!(debug_assertions) { 10 } else { 18 };

/// The most work a file may ask for (1 GB).
const MOST_WORK: u8 = 20;

/// The person may have to unlock the keychain.
const WAIT: Duration = Duration::from_secs(60);

/// The databases, in the state folder: the store's, and imux's own.
const DATABASES: [&str; 2] = ["store/store.sqlite3", "kept/state.sqlite3"];

/// How a folder a restore makes in one of imux's begins.
const STAGED: &str = ".restoring-";
const ASIDE: &str = ".before-restore-";

/// The mode of a file its owner may run, in a backup and restored.
const RUNS: u32 = 0o700;

mod journal;

type Passphrase = age::secrecy::SecretString;

/// What a backup says of itself.
#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    format: u32,
    imux: String,
    at: String,
    /// The keychain entries named here that it no longer holds.
    #[serde(default)]
    missing: Vec<String>,
}

/// The secrets by entry, in base64.
type Secrets = BTreeMap<String, Zeroizing<String>>;

/// imux's folders and the names they have in a backup.
struct Folders(Vec<(&'static str, PathBuf)>);

impl Folders {
    fn here() -> Result<Self, String> {
        let homes = [
            ("state", dirs::state_home()),
            ("data", dirs::data_home()),
            ("config", dirs::config_home()),
        ];
        homes
            .into_iter()
            .map(|(name, home)| Some((name, home?.join("imux"))))
            .collect::<Option<_>>()
            .map(Self)
            .ok_or_else(|| "HOME is not set: which folders are imux's is not known".to_owned())
    }

    fn state(&self) -> &Path {
        &self.0[0].1
    }

    fn named(&self, name: &str) -> Option<&Path> {
        self.0
            .iter()
            .find(|(root, _)| *root == name)
            .map(|(_, path)| path.as_path())
    }
}

fn at(path: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |err| format!("{}: {err}", path.display())
}

/// The most folders looked in: far past what a config holds.
const MOST_FOLDERS: usize = 10_000;

/// The files of folder `root` (named `name` in a backup) worth keeping,
/// each by its path in it, sorted. Not: what only a running session has
/// use of (locks, sockets, ids), an old key file set aside, the databases
/// (copied apart), agents' worktrees (their repositories'), what `imux
/// cloud` downloaded and works in.
fn files(name: &str, root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    // Each with the folders it is in, by their real paths (a link back to
    // one of them, or to a folder `root` is in, is not followed).
    let mut folders = vec![(PathBuf::new(), Vec::new())];
    // Folders linking to one another are each in every other.
    let mut seen = 0;
    while let Some((folder, mut above)) = folders.pop() {
        let here = root.join(&folder);
        let entries = match std::fs::read_dir(&here) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            entries => entries.map_err(at(&here))?,
        };
        let real = std::fs::canonicalize(&here).map_err(at(&here))?;
        if above.iter().any(|above: &PathBuf| above.starts_with(&real)) {
            continue;
        }
        seen += 1;
        if above.len() > 32 || seen > MOST_FOLDERS {
            return Err(format!(
                "{}: nested too deep, or too many folders",
                here.display()
            ));
        }
        above.push(real);
        for entry in entries {
            let entry = entry.map_err(at(&here))?;
            let path = folder.join(entry.file_name());
            if left_out(name, &path) {
                continue;
            }
            // The config's links are followed (dotfiles kept elsewhere);
            // one that leads nowhere is nothing to keep.
            let full = entry.path();
            let kind = if name == "config" {
                std::fs::metadata(&full)
            } else {
                std::fs::symlink_metadata(&full)
            };
            let kind = match kind {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                // A link to itself.
                Err(err)
                    if full.is_symlink() && err.kind() != std::io::ErrorKind::PermissionDenied =>
                {
                    continue;
                }
                kind => kind.map_err(at(&full))?,
            };
            if kind.is_file() {
                found.push(path);
            } else if kind.is_dir() {
                folders.push((path, above.clone()));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// The state of `imux cloud`'s relays when it could not be kept in the
/// database: taken in by its next run, the only copy until then.
const CLOUD_LEFT: &str = "cloud/errored.tfstate";

/// Whether `file` is one being written ([`dirs::write_whole`]: its name,
/// then `.new-PID-N`), never a session with `.new-` in its name.
fn half_written(file: &str) -> bool {
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    file.rsplit_once(".new-")
        .and_then(|(_, end)| end.split_once('-'))
        .is_some_and(|(process, n)| number(process) && number(n))
}

fn left_out(name: &str, path: &Path) -> bool {
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    if file.starts_with(STAGED) || file.starts_with(ASIDE) {
        return true;
    }
    name == "state"
        && (path == Path::new("ids")
            || path == Path::new(journal::FILE)
            || path == Path::new("worktrees")
            || (path.starts_with("cloud")
                && path != Path::new("cloud")
                && path != Path::new(CLOUD_LEFT))
            || DATABASES
                .iter()
                .any(|database| path.to_string_lossy().starts_with(database))
            || half_written(&file)
            || [".lock", ".sock", ".socket", ".moved"]
                .iter()
                .any(|end| file.ends_with(end)))
}

/// `imux backup FILE`.
pub(crate) fn write(file: &Path, stdin: bool) -> Result<(), String> {
    if file.exists() {
        return Err(format!("{}: there already", file.display()));
    }
    let passphrase = if stdin { given()? } else { new_passphrase()? };
    long_enough(&passphrase)?;
    let said = write_to(&Folders::here()?, &Keychain::here(), file, &passphrase)?;
    print!("{said}");
    Ok(())
}

fn write_to(
    folders: &Folders,
    keychain: &Keychain,
    file: &Path,
    passphrase: &Passphrase,
) -> Result<String, String> {
    let snapshot = Snapshot::take(folders.state())?;
    let (secrets, missing) = secrets(folders, keychain, &snapshot)?;
    // Beside it, then in its place once read back: never a file that
    // looks like a backup and is half of one.
    let mut part = file.as_os_str().to_owned();
    part.push(format!(".part-{}", std::process::id()));
    let part = Removed(PathBuf::from(part));
    let manifest = Manifest {
        format: FORMAT,
        imux: env!("CARGO_PKG_VERSION").to_owned(),
        at: chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        missing,
    };
    let wrote = seal(folders, &snapshot, &secrets, &manifest, &part.0, passphrase)?;
    let read = open(&part.0, passphrase, |_, _, _| Ok(()))
        .map_err(|err| format!("the backup does not read back: {err}"))?;
    if read.files != wrote || read.secrets.len() != secrets.len() {
        return Err("the backup does not read back as it was written".to_owned());
    }
    // A link, not a rename: a file made there meanwhile is not lost.
    if std::fs::hard_link(&part.0, file).is_err() {
        if file.exists() {
            return Err(format!("{}: there already", file.display()));
        }
        std::fs::rename(&part.0, file).map_err(at(file))?;
    }
    let mut said = format!("{}: ", file.display());
    said.push_str(&read.said());
    if sealed_to_token(folders) {
        said.push_str(
            "The mesh's key is sealed to your YubiKey: a restore needs that YubiKey too.\n",
        );
    }
    if std::fs::read_dir(folders.state().join("worktrees"))
        .is_ok_and(|mut dir| dir.next().is_some())
    {
        said.push_str("Agents' worktrees are not in it: commit and push what is worth keeping.\n");
    }
    said.push_str("Without the passphrase nobody can open it, you included.\n");
    Ok(said)
}

/// A path gone once dropped.
struct Removed(PathBuf);

impl Drop for Removed {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The databases copied, encrypted as they are, until the backup is
/// written.
#[derive(Default)]
struct Snapshot {
    /// Each copy, and which it is of.
    files: Vec<(Removed, &'static str)>,
    keys: Vec<String>,
    mesh: Option<String>,
}

impl Snapshot {
    #[cfg(feature = "store")]
    fn take(state: &Path) -> Result<Self, String> {
        use imux_store::backup::{copy, copy_state};
        let mut taken = Self::default();
        for (database, copy) in DATABASES.into_iter().zip([copy, copy_state]) {
            let file = state.join(database);
            let folder = file.parent().unwrap_or(state);
            let to = file.with_extension(format!("sqlite3.copy-{}", std::process::id()));
            let to = Removed(to);
            let _ = std::fs::remove_file(&to.0);
            if let Some(copied) = copy(folder, &to.0)? {
                taken.files.push((to, database));
                taken.keys.extend(copied.key);
                taken.mesh = taken.mesh.or(copied.mesh);
            }
        }
        Ok(taken)
    }

    #[cfg(not(feature = "store"))]
    fn take(state: &Path) -> Result<Self, String> {
        for database in DATABASES {
            if state.join(database).exists() {
                return Err(format!(
                    "{}: this imux was built without the store, and cannot copy its database",
                    state.join(database).display()
                ));
            }
        }
        Ok(Self::default())
    }
}

/// The keychain's secrets that are this imux's, and the entries named
/// here that it does not hold.
fn secrets(
    folders: &Folders,
    keychain: &Keychain,
    snapshot: &Snapshot,
) -> Result<(Secrets, Vec<String>), String> {
    let (mut held, mut missing) = (Secrets::new(), Vec::new());
    let mut names = mesh_secrets(folders, snapshot);
    names.extend(snapshot.keys.iter().cloned());
    for name in names {
        match keychain.get(&name, WAIT)? {
            Some(secret) => {
                let text = base64::engine::general_purpose::STANDARD.encode(&*secret);
                held.insert(name, Zeroizing::new(text));
            }
            None => missing.push(name),
        }
    }
    Ok((held, missing))
}

#[cfg(feature = "mesh")]
fn mesh_secrets(folders: &Folders, snapshot: &Snapshot) -> Vec<String> {
    let toml = folders
        .named("config")
        .and_then(|config| std::fs::read_to_string(config.join("mesh.toml")).ok());
    let configs: Vec<String> = toml.into_iter().chain(snapshot.mesh.clone()).collect();
    imux_mesh::backup::secrets(&folders.state().join("mesh"), &configs)
}

#[cfg(not(feature = "mesh"))]
fn mesh_secrets(_: &Folders, snapshot: &Snapshot) -> Vec<String> {
    let _ = &snapshot.mesh;
    Vec::new()
}

fn sealed_to_token(folders: &Folders) -> bool {
    #[cfg(feature = "mesh")]
    return imux_mesh::backup::sealed(&folders.state().join("mesh"));
    #[cfg(not(feature = "mesh"))]
    {
        let _ = folders;
        false
    }
}

/// The backup written to the new file `to`: how many files are in it.
fn seal(
    folders: &Folders,
    snapshot: &Snapshot,
    secrets: &Secrets,
    manifest: &Manifest,
    to: &Path,
    passphrase: &Passphrase,
) -> Result<usize, String> {
    let mut recipient = age::scrypt::Recipient::new(passphrase.clone());
    recipient.set_work_factor(WORK);
    let sealer = age::Encryptor::with_recipients(std::iter::once(&recipient as _))
        .map_err(|err| err.to_string())?;
    let out = dirs::private_file(to, dirs::Private::New).map_err(at(to))?;
    let out = sealer.wrap_output(BufWriter::new(out)).map_err(at(to))?;
    let mut tar = tar::Builder::new(out);
    let mut add = |name: &str, bytes: &[u8], runs: bool| {
        let mut header = header(bytes.len() as u64);
        if runs {
            header.set_mode(RUNS);
        }
        tar.append_data(&mut header, name, bytes).map_err(at(to))
    };
    let json = |err: serde_json::Error| err.to_string();
    add(
        MANIFEST,
        &serde_json::to_vec_pretty(manifest).map_err(json)?,
        false,
    )?;
    let plain: BTreeMap<&str, &str> = secrets
        .iter()
        .map(|(name, secret)| (name.as_str(), secret.as_str()))
        .collect();
    add(
        SECRETS,
        &Zeroizing::new(serde_json::to_vec(&plain).map_err(json)?),
        false,
    )?;
    let mut count = 0;
    let own = std::fs::canonicalize(to).map_err(at(to))?;
    for (name, root) in &folders.0 {
        for path in files(name, root)? {
            let full = root.join(&path);
            // Written into one of the folders: not a part of itself.
            if std::fs::canonicalize(&full).is_ok_and(|full| full == own) {
                continue;
            }
            // Read whole: one still written to (a log) is as long as it
            // was when read.
            let bytes = match std::fs::read(&full) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                bytes => bytes.map_err(at(&full))?,
            };
            add(&in_tar(name, &path)?, &bytes, runs(&full))?;
            count += 1;
        }
    }
    for (copy, database) in &snapshot.files {
        let file = std::fs::File::open(&copy.0).map_err(at(&copy.0))?;
        let size = file.metadata().map_err(at(&copy.0))?.len();
        tar.append_data(&mut header(size), format!("state/{database}"), file)
            .map_err(at(to))?;
        count += 1;
    }
    let out = tar.into_inner().map_err(at(to))?;
    let out = out.finish().map_err(at(to))?;
    let out = out.into_inner().map_err(|err| at(to)(err.into_error()))?;
    out.sync_all().map_err(at(to))?;
    Ok(count)
}

/// Whether its owner may run file `path` (a script beside a plugin).
#[cfg(unix)]
fn runs(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).is_ok_and(|file| file.permissions().mode() & 0o100 != 0)
}

#[cfg(not(unix))]
fn runs(_: &Path) -> bool {
    false
}

/// A private file of `size` bytes, as a tar says it.
fn header(size: u64) -> tar::Header {
    let mut header = tar::Header::new_gnu();
    header.set_size(size);
    header.set_mode(0o600);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    header.set_mtime(now);
    header
}

/// `path` of folder `name` as a tar names it: `/` between, everywhere.
fn in_tar(name: &str, path: &Path) -> Result<String, String> {
    let mut named = name.to_owned();
    for part in path {
        let part = part
            .to_str()
            .ok_or_else(|| format!("{}: its name is not UTF-8", path.display()))?;
        named.push('/');
        named.push_str(part);
    }
    Ok(named)
}

/// `count` of `what`, as it is said.
fn counted(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

/// A backup read to its end.
struct Contents {
    manifest: Manifest,
    secrets: Secrets,
    files: usize,
    bytes: u64,
    /// How many files of each folder, and which databases.
    folders: BTreeMap<String, usize>,
    databases: Vec<&'static str>,
}

impl Contents {
    fn said(&self) -> String {
        use std::fmt::Write as _;
        let mut said = String::new();
        let _ = writeln!(
            said,
            "{}, {} KB, and {}, from imux {} on {}",
            counted(self.files, "file"),
            self.bytes.div_ceil(1024),
            counted(self.secrets.len(), "key"),
            self.manifest.imux,
            self.manifest.at
        );
        for (name, count) in &self.folders {
            let _ = writeln!(said, "  {name}: {}", counted(*count, "file"));
        }
        for database in &self.databases {
            said.push_str(if *database == DATABASES[0] {
                "  the store's database: the history, the mesh's records\n"
            } else {
                "  imux's database: layouts and notes\n"
            });
        }
        for name in self.secrets.keys() {
            let _ = writeln!(said, "  key {name}");
        }
        for name in &self.manifest.missing {
            let _ = writeln!(
                said,
                "  MISSING: key {name}, which the system keychain no longer holds"
            );
        }
        said
    }
}

/// Backup `file` read to its end, each of its files given to `take` by
/// the folder it is of and its path there. An error at any point: what
/// `take` was given is not to be trusted to be all.
fn open(
    file: &Path,
    passphrase: &Passphrase,
    mut take: impl FnMut((&str, &Path), bool, &mut dyn Read) -> Result<(), String>,
) -> Result<Contents, String> {
    let input = BufReader::new(std::fs::File::open(file).map_err(at(file))?);
    let sealed = age::Decryptor::new_buffered(input)
        .map_err(|err| format!("{}: not a backup ({err})", file.display()))?;
    let mut identity = age::scrypt::Identity::new(passphrase.clone());
    identity.set_max_work_factor(MOST_WORK);
    let plain = sealed
        .decrypt(std::iter::once(&identity as _))
        .map_err(|err| match err {
            age::DecryptError::DecryptionFailed | age::DecryptError::NoMatchingKeys => {
                format!("{}: another passphrase opens it", file.display())
            }
            err => format!("{}: {err}", file.display()),
        })?;
    let mut tar = tar::Archive::new(plain);
    let mut read = Contents {
        manifest: Manifest {
            format: 0,
            imux: String::new(),
            at: String::new(),
            missing: Vec::new(),
        },
        secrets: Secrets::new(),
        files: 0,
        bytes: 0,
        folders: BTreeMap::new(),
        databases: Vec::new(),
    };
    for entry in tar.entries().map_err(at(file))? {
        let mut entry = entry.map_err(at(file))?;
        let path = entry.path().map_err(at(file))?.into_owned();
        let not_ours = || format!("{}: {}: not imux's", file.display(), path.display());
        if !entry.header().entry_type().is_file() {
            return Err(not_ours());
        }
        if path == Path::new(MANIFEST) {
            read.manifest = serde_json::from_reader(&mut entry).map_err(|err| err.to_string())?;
            if read.manifest.format > FORMAT {
                return Err(format!(
                    "{}: written by a newer imux ({}): restore it with that one",
                    file.display(),
                    read.manifest.imux
                ));
            }
            continue;
        }
        // The manifest is first: anything before it is no backup.
        if read.manifest.format == 0 {
            return Err(not_ours());
        }
        if path == Path::new(SECRETS) {
            let mut text = Zeroizing::new(String::new());
            entry.read_to_string(&mut text).map_err(at(file))?;
            let plain: BTreeMap<String, String> =
                serde_json::from_str(&text).map_err(|err| err.to_string())?;
            read.secrets = plain
                .into_iter()
                .map(|(name, secret)| (name, Zeroizing::new(secret)))
                .collect();
            continue;
        }
        let mut parts = path.components();
        let folder = match parts.next() {
            Some(Component::Normal(name)) => name.to_string_lossy().into_owned(),
            _ => return Err(not_ours()),
        };
        let inner = parts.as_path();
        let plain = parts
            .clone()
            .all(|part| matches!(part, Component::Normal(_)));
        if !["state", "data", "config"].contains(&folder.as_str())
            || !plain
            || inner.as_os_str().is_empty()
        {
            return Err(not_ours());
        }
        read.files += 1;
        read.bytes += entry.size();
        if folder == "state"
            && let Some(database) = DATABASES.iter().find(|name| inner == Path::new(name))
        {
            read.databases.push(database);
        } else {
            *read.folders.entry(folder.clone()).or_default() += 1;
        }
        let runs = entry.header().mode().map_err(at(file))? & 0o100 != 0;
        take((&folder, inner), runs, &mut entry)?;
    }
    if read.manifest.format == 0 {
        return Err(format!("{}: not a backup of imux's", file.display()));
    }
    // To the very end: a file cut short is told only there.
    std::io::copy(&mut tar.into_inner(), &mut std::io::sink()).map_err(at(file))?;
    Ok(read)
}

/// How a backup is restored.
pub(crate) struct Restore {
    pub(crate) list: bool,
    pub(crate) replace: bool,
    pub(crate) keep_config: bool,
}

/// `imux restore FILE`, the sessions' sockets in `sockets`.
pub(crate) fn restore(
    sockets: &Path,
    file: &Path,
    how: &Restore,
    stdin: bool,
) -> Result<(), String> {
    if how.list {
        print!("{}", open(file, &asked(stdin)?, |_, _, _| Ok(()))?.said());
        return Ok(());
    }
    let running: Vec<String> = crate::paths::sessions(sockets)
        .into_iter()
        .filter(|name| crate::transport::answers(&crate::paths::socket(sockets, name)))
        .collect();
    if !running.is_empty() {
        return Err(format!(
            "sessions run here ({}), and would write over what is restored: end them first (imux kill --keep -t NAME)",
            running.join(", ")
        ));
    }
    let folders = Folders::here()?;
    refuse_over(&folders, how)?;
    let said = restore_to(&folders, &Keychain::here(), file, how, &asked(stdin)?)?;
    print!("{said}");
    Ok(())
}

/// The files a restore would take the place of, by folder.
fn there(folders: &Folders, how: &Restore) -> Result<Vec<(&'static str, Vec<PathBuf>)>, String> {
    let mut there = Vec::new();
    for (name, root) in &folders.0 {
        if how.keep_config && *name == "config" {
            continue;
        }
        let mut found = files(name, root)?;
        if *name == "state" {
            // Each with its log: of no use one without the other.
            for database in DATABASES {
                found.extend(
                    ["", "-wal", "-shm"]
                        .iter()
                        .map(|end| PathBuf::from(format!("{database}{end}")))
                        .filter(|path| root.join(path).exists()),
                );
            }
        }
        there.push((*name, found));
    }
    Ok(there)
}

/// Refused while a store has the database open, or, unless told to
/// replace it, over anything kept here.
fn refuse_over(folders: &Folders, how: &Restore) -> Result<(), String> {
    #[cfg(feature = "store")]
    if imux_store::backup::in_use(&folders.state().join("store"))? {
        return Err("a session's store has the database open: end that session first".to_owned());
    }
    if how.replace {
        return Ok(());
    }
    let mut kept = Vec::new();
    for (name, found) in there(folders, how)? {
        if let (false, Some(root)) = (found.is_empty(), folders.named(name)) {
            kept.push(format!(
                "{} ({})",
                root.display(),
                counted(found.len(), "file")
            ));
        }
    }
    if kept.is_empty() {
        return Ok(());
    }
    Err(format!(
        "imux keeps things here already: {}. --replace sets them aside and restores; --keep-config leaves the config folder as it is",
        kept.join(", ")
    ))
}

/// The folders a restore unpacks into, gone once dropped.
struct Staged(Vec<PathBuf>);

impl Drop for Staged {
    fn drop(&mut self) {
        for folder in &self.0 {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// What restores cut short left unpacked, taken away: all but `staged`.
fn sweep(folders: &Folders, staged: &Staged) {
    for (_, root) in &folders.0 {
        for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with(STAGED) && !staged.0.contains(&path)
            {
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }
}

/// `paths` in `root` as they are set aside: those in a linked folder by
/// the link, so what it leads to (dotfiles kept elsewhere) stays whole.
fn unlinked(root: &Path, paths: Vec<PathBuf>) -> std::collections::BTreeSet<PathBuf> {
    paths
        .into_iter()
        .map(|path| {
            let mut above = PathBuf::new();
            for part in &path {
                above.push(part);
                if root.join(&above).is_symlink() {
                    return above;
                }
            }
            path
        })
        .collect()
}

/// Puts back what was here before a restore that was cut short, if one
/// was: called before anything reads imux's folders.
pub(crate) fn recover() -> Result<(), String> {
    let Some(state) = dirs::state_home().map(|home| home.join("imux")) else {
        return Ok(());
    };
    if journal::recover(&state, &Keychain::here())? {
        imux_kernel::complain!("imux: a restore was cut short: what was here before it is back");
    }
    Ok(())
}

/// No session may open the database in `state` while this is held; an
/// error when one has it.
#[cfg(feature = "store")]
fn unused(state: &Path) -> Result<imux_state::state::Unused, String> {
    imux_state::state::Unused::hold(&state.join(imux_state::kept::FOLDER))?.ok_or_else(|| {
        "a session has imux's database open: end it first (imux kill --keep -t NAME)".to_owned()
    })
}

/// A backup unpacked beside what it is to replace, and that written down.
struct Ready {
    read: Contents,
    stamp: String,
    /// The folders what was here goes to.
    aside: Vec<PathBuf>,
    journal: journal::Journal,
    staged: Staged,
    #[cfg(feature = "store")]
    _unused: imux_state::state::Unused,
}

fn ready(
    folders: &Folders,
    keychain: &Keychain,
    file: &Path,
    how: &Restore,
    passphrase: &Passphrase,
) -> Result<Ready, String> {
    // Another's, made this second, holds what that one set aside.
    let now = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let free = |stamp: &String| {
        let mut roots = folders.0.iter().map(|(_, root)| root);
        !roots.any(|root| root.join(format!("{ASIDE}{stamp}")).exists())
    };
    let stamp = std::iter::once(now.clone())
        .chain((2..100).map(|n| format!("{now}-{n}")))
        .find(free)
        .unwrap_or(now);
    // Unpacked whole, inside each folder (so on its disk), before
    // anything here is touched.
    let staging = format!("{STAGED}{}", std::process::id());
    let staged = Staged(
        folders
            .0
            .iter()
            .map(|(_, root)| root.join(&staging))
            .collect(),
    );
    let mut placed = Vec::new();
    let mut left = (0, 0);
    let mut read = open(file, passphrase, |(name, path), runs, bytes| {
        if how.keep_config && name == "config" {
            left.0 += 1;
            left.1 += std::io::copy(bytes, &mut std::io::sink()).map_err(|err| err.to_string())?;
            return Ok(());
        }
        let root = folders.named(name).ok_or("no such folder")?;
        let to = root.join(&staging).join(path);
        let mut out = dirs::private_file(&to, dirs::Private::New).map_err(at(&to))?;
        std::io::copy(bytes, &mut out).map_err(at(&to))?;
        #[cfg(unix)]
        if runs {
            use std::os::unix::fs::PermissionsExt as _;
            out.set_permissions(std::fs::Permissions::from_mode(RUNS))
                .map_err(at(&to))?;
        }
        #[cfg(not(unix))]
        let _ = runs;
        out.flush().and_then(|()| out.sync_all()).map_err(at(&to))?;
        placed.push((to.into(), root.join(path).into()));
        Ok(())
    })?;
    // Said to be restored: what was.
    if how.keep_config {
        read.folders.remove("config");
        read.files -= left.0;
        read.bytes -= left.1;
    }
    // From here on, wherever a session's socket is; one that has the
    // database is not written under.
    #[cfg(feature = "store")]
    let unused = unused(folders.state())?;
    sweep(folders, &staged);
    let mut aside = Vec::new();
    let mut moved = Vec::new();
    for (name, found) in there(folders, how)? {
        let root = folders.named(name).ok_or("no such folder")?;
        if found.is_empty() {
            continue;
        }
        let to = root.join(format!("{ASIDE}{stamp}"));
        for path in unlinked(root, found) {
            moved.push((root.join(&path).into(), to.join(&path).into()));
        }
        aside.push(to);
    }
    // A keychain that is locked is told of now, with nothing to undo.
    if let Some(name) = read.secrets.keys().next() {
        keychain.get(name, WAIT)?;
    }
    let journal = journal::Journal::begin(
        folders.state().join(journal::FILE),
        &folders.state().join(&staging).join(journal::FILE),
        journal::Plan {
            stamp: stamp.clone(),
            roots: folders.0.iter().map(|(_, root)| root.into()).collect(),
            staged: staging,
            secrets: read.secrets.keys().cloned().collect(),
            aside: moved,
            placed,
        },
    )?;
    Ok(Ready {
        read,
        stamp,
        aside,
        journal,
        staged,
        #[cfg(feature = "store")]
        _unused: unused,
    })
}

fn restore_to(
    folders: &Folders,
    keychain: &Keychain,
    file: &Path,
    how: &Restore,
    passphrase: &Passphrase,
) -> Result<String, String> {
    use std::fmt::Write as _;
    let ready = ready(folders, keychain, file, how, passphrase)?;
    let (read, journal) = (&ready.read, ready.journal);
    let done =
        put_secrets(keychain, &read.secrets, &ready.stamp).and_then(|()| journal.go(usize::MAX));
    if let Err(why) = done {
        return Err(match journal.undo(keychain).and_then(|()| journal.over()) {
            Ok(()) => format!("{why}: nothing restored, what was here is as it was"),
            Err(err) => {
                // The next one needs what was unpacked.
                std::mem::forget(ready.staged);
                format!(
                    "{why}; and putting back what was here failed: {err}: tried again the next time imux runs"
                )
            }
        });
    }
    journal.over()?;
    let mut said = format!("Restored {}", read.said());
    for folder in &ready.aside {
        let _ = writeln!(said, "What was here is in {}", folder.display());
    }
    if read
        .secrets
        .keys()
        .any(|name| name.starts_with("mesh/node/"))
    {
        said.push_str(
            "This machine is now the mesh node the backup was made on: never run both.\n",
        );
    }
    Ok(said)
}

/// The keychain's name for the `name` a restore at `stamp` replaced.
fn replaced(stamp: &str, name: &str) -> String {
    format!("replaced/{stamp}/{name}")
}

/// The backup's secrets put in the keychain; another one there by the
/// same name is kept as `replaced/STAMP/NAME`.
fn put_secrets(keychain: &Keychain, secrets: &Secrets, stamp: &str) -> Result<(), String> {
    for (name, text) in secrets {
        let secret = base64::engine::general_purpose::STANDARD
            .decode(text.as_bytes())
            .map(Zeroizing::new)
            .map_err(|err| format!("{name}: {err}"))?;
        match keychain.get(name, WAIT)? {
            Some(kept) if *kept == *secret => continue,
            Some(other) => keychain.set(&replaced(stamp, name), &other, WAIT)?,
            None => {}
        }
        keychain.set(name, &secret, WAIT)?;
    }
    Ok(())
}

/// The passphrase of a backup there is.
fn asked(stdin: bool) -> Result<Passphrase, String> {
    if stdin {
        given()
    } else {
        typed("The backup's passphrase: ")
    }
}

/// A new backup's, typed twice.
fn new_passphrase() -> Result<Passphrase, String> {
    use age::secrecy::ExposeSecret as _;
    let first = typed("A passphrase for the backup: ")?;
    long_enough(&first)?;
    let again = typed("The same again: ")?;
    if first.expose_secret() == again.expose_secret() {
        Ok(first)
    } else {
        Err("the two differ: no backup written".to_owned())
    }
}

fn long_enough(passphrase: &Passphrase) -> Result<(), String> {
    use age::secrecy::ExposeSecret as _;
    if passphrase.expose_secret().chars().count() < SHORTEST {
        return Err(format!(
            "at least {SHORTEST} characters: a few words do well"
        ));
    }
    Ok(())
}

/// Stdin's first line.
fn given() -> Result<Passphrase, String> {
    let mut line = Zeroizing::new(Vec::new());
    imux_kernel::read::line(&mut std::io::stdin().lock(), &mut line, 4096)
        .map_err(|err| format!("the passphrase: {err}"))?;
    let end = line
        .iter()
        .position(|byte| matches!(byte, b'\r' | b'\n'))
        .unwrap_or(line.len());
    text(&line[..end])
}

/// A passphrase typed on the terminal, not shown.
fn typed(prompt: &str) -> Result<Passphrase, String> {
    use std::io::IsTerminal as _;
    if !std::io::stdin().is_terminal() {
        return Err("no terminal to type the passphrase on: --passphrase-stdin".to_owned());
    }
    eprint!("{prompt}");
    crossterm::terminal::enable_raw_mode().map_err(|err| err.to_string())?;
    let line = hidden(std::io::stdin().lock());
    let _ = crossterm::terminal::disable_raw_mode();
    imux_kernel::complain!("");
    let line = line.ok_or("no passphrase given")?;
    text(&line)
}

fn text(line: &[u8]) -> Result<Passphrase, String> {
    std::str::from_utf8(line)
        .map(|line| Passphrase::from(line.to_owned()))
        .map_err(|_| "the passphrase is not UTF-8".to_owned())
}

/// A line as typed on a terminal in raw mode; none when given up (Ctrl+C,
/// Ctrl+D) or empty.
fn hidden(input: impl std::io::BufRead) -> Option<Zeroizing<Vec<u8>>> {
    let mut line = Zeroizing::new(Vec::with_capacity(256));
    for byte in input.bytes() {
        match byte {
            Ok(b'\r' | b'\n') | Err(_) => break,
            Ok(3 | 4) => return None,
            // One character back, all its bytes.
            Ok(8 | 127) => while line.pop().is_some_and(|byte| byte & 0xc0 == 0x80) {},
            // Ctrl+U: begun again.
            Ok(21) => line.clear(),
            Ok(byte) => line.push(byte),
        }
    }
    (!line.is_empty()).then_some(line)
}

#[cfg(test)]
#[path = "backup/tests.rs"]
mod tests;
