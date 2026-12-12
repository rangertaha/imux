//! Folders and private files are reached one way, by `imux_kernel::dirs`.
//!
//! Clippy holds most of the rule, by type: clippy.toml's
//! `disallowed-methods` refuses writing a file, making a folder, picking
//! a mode, a raw `Read::read` and a process group outside the kernel,
//! an exception stated at its call with `#[expect(..., reason)]`. What
//! clippy cannot see is which variable `var_os` reads: this test reads
//! every crate's code and fails on a folder variable read raw (an empty
//! or relative one is the folder a program runs in), and, as a second
//! net, on `create_dir_all(` or a mode picked at a call site.
//!
//! Code past a file's first `#[cfg(test)]` (its tests) is not read. The
//! `ctm` crates, the UI below imux that takes no kernel, are not either:
//! they read `HOME` only to show a path as `~/…`.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

use std::path::{Path, PathBuf};

/// What only `dirs.rs` may say.
const OTHER_WAYS: [&str; 10] = [
    "var_os(\"HOME\")",
    "var(\"HOME\")",
    "var_os(\"XDG_",
    "var(\"XDG_",
    "var_os(\"IMUX_DIR\")",
    "var_os(\"APPDATA\")",
    "var_os(\"LOCALAPPDATA\")",
    "var_os(\"USERPROFILE\")",
    "create_dir_all(",
    "OpenOptionsExt::mode(",
];

fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn folders_and_private_files_are_reached_only_by_dirs() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&crates).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("ctm") {
            rust_files(&entry.path().join("src"), &mut files);
        }
    }
    assert!(files.len() > 20, "the crates' code was not found");
    let mut other_ways = Vec::new();
    for file in files {
        if file.ends_with("imux-kernel/src/dirs.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        // Up to the tests (`#[cfg(test)]`, `#[cfg(all(test, unix))]`).
        let tests = ["#[cfg(test)]", "#[cfg(all(test"]
            .iter()
            .filter_map(|mark| text.find(mark))
            .min()
            .unwrap_or(text.len());
        let code = &text[..tests];
        for (at, line) in code.lines().enumerate() {
            if let Some(way) = OTHER_WAYS.iter().find(|way| line.contains(**way)) {
                other_ways.push(format!("{}:{}: {way}", file.display(), at + 1));
            }
        }
    }
    assert!(
        other_ways.is_empty(),
        "reach folders and private files by imux_kernel::dirs \
         (folder_var, home, config_home, state_home, runtime_dir, private_dir, private_file):\n{}",
        other_ways.join("\n")
    );
}
