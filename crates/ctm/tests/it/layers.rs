//! The layer guard of ctm's crates, one table for all of them: each
//! depends only on the ctm crates before it ([`LAYERS`]), none on a gns
//! crate or gnstui, only those from `ctm-data` on run a runtime, and
//! `ctm-core` is pure, free of the terminal. Each rule reads the
//! manifests and sources, so a dependency or an import that breaks a
//! layer fails here, not in review.

use std::path::{Path, PathBuf};

use crate::support::ok;

/// ctm's crates, in their order: each may depend on those before it.
const LAYERS: [&str; 5] = ["ctm-core", "ctm", "ctm-data", "ctm-widgets", "ctm-app"];

/// The crates from which on a runtime is allowed (tokio, built in).
const FIRST_WITH_A_RUNTIME: &str = "ctm-data";

/// What no ctm crate names: gns's crates and the app built on ctm.
const NEVER: [&str; 7] = [
    "client", "service", "crawl", "topics", "spiders", "gns", "gnstui",
];

/// Runtimes, which a crate before [`FIRST_WITH_A_RUNTIME`] does not run.
const RUNTIMES: [&str; 5] = ["tokio", "async-std", "smol", "futures", "async-trait"];

/// The folder of ctm crate `name`, beside this one's.
fn crate_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(PathBuf::new, |crates| crates.join(name))
}

/// Crate `name`'s dependencies, from its manifest.
fn dependencies_of(name: &str) -> Vec<String> {
    let manifest = ok(
        std::fs::read_to_string(crate_dir(name).join("Cargo.toml")),
        "a ctm crate's manifest reads",
    );
    dependencies(&manifest)
}

/// The names in the manifest's `[dependencies]` table.
fn dependencies(manifest: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut inside = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[dependencies]";
            continue;
        }
        if inside
            && !line.starts_with('#')
            && let Some((name, _)) = line.split_once('=')
        {
            // `ratatui.workspace = true` and `slotmap = { … }` alike.
            let name = name.trim();
            names.push(name.split('.').next().unwrap_or(name).to_owned());
        }
    }
    names
}

/// Every `.rs` file under `folder`.
fn sources(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in ok(std::fs::read_dir(&folder), "a source folder reads") {
            let path = ok(entry, "an entry reads").path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn each_crate_names_only_the_ctm_crates_before_it_and_nothing_of_gns() {
    for (at, name) in LAYERS.iter().enumerate() {
        let names = dependencies_of(name);
        for dependency in &names {
            assert!(
                !NEVER.contains(&dependency.as_str()),
                "{name} depends on {dependency}"
            );
            if dependency.starts_with("ctm") {
                let before = LAYERS[..at].contains(&dependency.as_str());
                assert!(before, "{name} depends on {dependency}, not before it");
            }
        }
        // A crate before the first with a runtime runs none.
        let runtime_allowed = LAYERS
            .iter()
            .position(|layer| *layer == FIRST_WITH_A_RUNTIME)
            .is_some_and(|first| at >= first);
        if !runtime_allowed {
            let found: Vec<&String> = names
                .iter()
                .filter(|dependency| RUNTIMES.contains(&dependency.as_str()))
                .collect();
            assert!(found.is_empty(), "{name} runs a runtime: {found:?}");
        }
    }
}

#[test]
fn every_ctm_crate_is_in_the_table() {
    let crates = crate_dir("");
    let mut found: Vec<String> = ok(std::fs::read_dir(&crates), "crates/ reads")
        .filter_map(|entry| Some(entry.ok()?.file_name().to_str()?.to_owned()))
        .filter(|name| name.starts_with("ctm"))
        .collect();
    found.sort();
    let mut listed: Vec<String> = LAYERS.iter().map(|name| (*name).to_owned()).collect();
    listed.sort();
    assert_eq!(found, listed, "a ctm crate not in LAYERS, or one gone");
}

#[test]
fn the_core_names_no_terminal() {
    let files = sources(&crate_dir("ctm-core").join("src"));
    assert!(files.len() > 5, "the core is read: {files:?}");
    for file in files {
        let text = ok(std::fs::read_to_string(&file), "a core file reads");
        for word in ["ratatui", "crossterm"] {
            assert!(
                !text.contains(word),
                "{} names {word}: the core is pure",
                file.display()
            );
        }
    }
    let names = dependencies_of("ctm-core");
    assert!(
        names
            .iter()
            .all(|name| ["serde", "slotmap"].contains(&name.as_str())),
        "the core depends on {names:?}"
    );
}
