//! An OpenTofu of imux's own, for who has none: one version, downloaded
//! once the person said so, and used only if it is, to the byte, the one
//! named here.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use imux_kernel::dirs;
use sha2::Digest as _;

/// The version, and what `tofu_VERSION_SHA256SUMS` of its release says of
/// each archive.
pub const VERSION: &str = "1.13.13";
const ARCHIVES: [(&str, &str, &str); 4] = [
    (
        "linux-x86_64",
        "linux_amd64",
        "a3abfbe70027d0fe860b3c47d8fb4cdc7c306a74cc7ffaf1761cd7a99234088f",
    ),
    (
        "linux-aarch64",
        "linux_arm64",
        "379df860e3b0961bb78d25762a6ef2b670a461cf40df4da9684221b4d9625a8e",
    ),
    (
        "macos-x86_64",
        "darwin_amd64",
        "a6af28fad7da89039391e2b5f9b1fc98ea022c974f839f00b12caee41a102530",
    ),
    (
        "macos-aarch64",
        "darwin_arm64",
        "adc367bc4250e6654d937750c45c9d07eab312ada42dabbb9c5d52faaa0e1268",
    ),
];

/// The most the archive, and the program in it, may be.
const MOST: u64 = 512 << 20;

/// How to install it oneself.
pub const INSTALL: &str = "https://opentofu.org/docs/intro/install";

/// Where the one downloaded is, in `dir`.
fn place(dir: &Path) -> PathBuf {
    dir.join(format!("tofu-{VERSION}"))
}

/// The one downloaded before into `dir`.
#[must_use]
pub fn here(dir: &Path) -> Option<PathBuf> {
    Some(place(dir)).filter(|path| path.is_file())
}

/// This machine's archive: its address and its SHA-256.
pub fn archive() -> Result<(String, &'static str), String> {
    let machine = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let (_, name, sha256) = ARCHIVES
        .into_iter()
        .find(|(is, ..)| *is == machine)
        .ok_or_else(|| format!("no OpenTofu to download for {machine}: see {INSTALL}"))?;
    let address = format!(
        "https://github.com/opentofu/opentofu/releases/download/v{VERSION}/tofu_{VERSION}_{name}.tar.gz"
    );
    Ok((address, sha256))
}

/// Downloads it into `dir`, checked: where it is.
pub fn get(dir: &Path) -> Result<PathBuf, String> {
    let (address, sha256) = archive()?;
    imux_kernel::complain!("getting {address}");
    let got = Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--retry",
            "3",
            "--max-filesize",
        ])
        .arg(MOST.to_string())
        .arg(&address)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|err| format!("curl: {err}: see {INSTALL}"))?;
    if !got.status.success() {
        return Err(format!(
            "curl did not get it ({}): see {INSTALL}",
            got.status
        ));
    }
    unpack(&got.stdout, sha256, &place(dir))
}

/// The `tofu` in `archive` put at `to`, if the archive is the one whose
/// SHA-256 is `sha256`: nothing in it is looked at before.
fn unpack(archive: &[u8], sha256: &str, to: &Path) -> Result<PathBuf, String> {
    let is = hash(archive);
    if is != sha256 {
        return Err(format!(
            "what came is not OpenTofu {VERSION} as released, and was thrown away: \
             its SHA-256 is {is}, not {sha256}"
        ));
    }
    let said = |err: std::io::Error| format!("the OpenTofu downloaded: {err}");
    let mut files = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for file in files.entries().map_err(said)? {
        let file = file.map_err(said)?;
        if file.path().map_err(said)?.as_os_str() != "tofu" {
            continue;
        }
        let mut program = Vec::new();
        file.take(MOST).read_to_end(&mut program).map_err(said)?;
        // Under another name until it can run: one there is a whole one.
        let new = to.with_extension("new");
        dirs::write_whole(&new, &program).map_err(said)?;
        runs(&new)
            .and_then(|()| std::fs::rename(&new, to))
            .map_err(said)?;
        return Ok(to.to_owned());
    }
    Err("the OpenTofu downloaded has no tofu in it".to_owned())
}

/// The SHA-256 of `bytes`, as `sha256sum` writes it.
fn hash(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// Makes `path` a program, its owner's alone.
#[cfg_attr(
    not(unix),
    expect(clippy::unnecessary_wraps, reason = "can fail on unix")
)]
fn runs(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;

    fn packed(name: &str, text: &[u8]) -> Vec<u8> {
        let packing = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(packing);
        for (name, text) in [("LICENSE", &b"MPL"[..]), (name, text)] {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, name, text).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn only_the_very_archive_is_unpacked_and_its_tofu_can_run() {
        let dir = std::env::temp_dir().join(format!("imux-tofu-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = packed("tofu", b"#!/bin/sh\necho it runs\n");
        let mut other = good.clone();
        *other.last_mut().unwrap() ^= 1;
        let refused = unpack(&other, &hash(&good), &place(&dir)).unwrap_err();
        assert!(refused.contains("thrown away"), "{refused}");
        assert_eq!(here(&dir), None);
        let without = packed("other", b"x");
        assert!(unpack(&without, &hash(&without), &place(&dir)).is_err());
        assert_eq!(here(&dir), None);

        let at = unpack(&good, &hash(&good), &place(&dir)).unwrap();
        assert_eq!(here(&dir), Some(at.clone()));
        #[cfg(unix)]
        assert_eq!(Command::new(at).output().unwrap().stdout, b"it runs\n");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
