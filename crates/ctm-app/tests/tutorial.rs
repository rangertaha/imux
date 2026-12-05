//! The tutorial's code is the examples' code: each code block in
//! `docs/ui-tutorial.rst` follows a comment naming where it is from,
//!
//! - `.. from: PATH#REGION`: the lines between `// [tutorial:REGION]` and
//!   `// [/tutorial:REGION]` in PATH, exactly, or
//! - `.. from: PATH`: lines found in PATH as they are, one after another,
//!
//! the region markers left out of both. A block that no longer reads as
//! its source fails here, so the page cannot drift from the code.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

use std::path::{Path, PathBuf};

/// The repository's root, from this crate's folder.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Whether `line` is a region's marker.
fn marker(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("// [tutorial:") || line.starts_with("// [/tutorial:")
}

/// `lines` without their common indent.
fn dedented(lines: &[&str]) -> String {
    let indent = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start().len())
        .min()
        .unwrap_or(0);
    lines
        .iter()
        .map(|line| line.get(indent..).unwrap_or("").trim_end())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Region `name` of `text`, its inner markers left out.
fn region(text: &str, name: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines
        .iter()
        .position(|line| line.trim() == format!("// [tutorial:{name}]"))?;
    let end = lines
        .iter()
        .position(|line| line.trim() == format!("// [/tutorial:{name}]"))?;
    let inside: Vec<&str> = lines
        .get(start + 1..end)?
        .iter()
        .copied()
        .filter(|line| !marker(line))
        .collect();
    Some(dedented(&inside))
}

/// The page's code blocks: where each says it is from, and its text.
fn blocks(page: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = page.lines().collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let Some(from) = lines[at].strip_prefix(".. from: ") else {
            at += 1;
            continue;
        };
        // The code block after it: past its directive and options.
        at += 1;
        while at < lines.len() && !lines[at].starts_with(".. code-block::") {
            at += 1;
        }
        at += 1;
        while at < lines.len() && lines[at].trim_start().starts_with(':') {
            at += 1;
        }
        let mut body = Vec::new();
        while at < lines.len() && (lines[at].trim().is_empty() || lines[at].starts_with("   ")) {
            body.push(lines[at]);
            at += 1;
        }
        while body.first().is_some_and(|line| line.trim().is_empty()) {
            body.remove(0);
        }
        while body.last().is_some_and(|line| line.trim().is_empty()) {
            body.pop();
        }
        found.push((from.trim().to_owned(), dedented(&body)));
    }
    found
}

/// Whether `block` is lines of `text` one after another, as they are
/// but for their common indent, its markers left out.
fn excerpt(text: &str, block: &str) -> bool {
    let kept: Vec<&str> = text.lines().filter(|line| !marker(line)).collect();
    let count = block.lines().count();
    (0..kept.len()).any(|at| {
        kept.get(at..at + count)
            .is_some_and(|lines| dedented(lines) == block)
    })
}

#[test]
fn every_code_block_reads_as_its_source() {
    // A packaged crate has no docs beside it: nothing to check there.
    let Ok(page) = std::fs::read_to_string(root().join("docs/ui-tutorial.rst")) else {
        return;
    };
    let blocks = blocks(&page);
    assert!(blocks.len() > 10, "the page's blocks are found");
    for (from, block) in blocks {
        let (path, name) = from
            .split_once('#')
            .map_or((from.as_str(), None), |(path, name)| (path, Some(name)));
        let text = std::fs::read_to_string(root().join(path))
            .unwrap_or_else(|_| panic!("{path} is there"));
        if let Some(name) = name {
            let source = region(&text, name).unwrap_or_else(|| panic!("{from} is a region"));
            assert_eq!(block, source, "{from}: the block is the region as it is");
        } else {
            assert!(
                excerpt(&text, &block),
                "{from}: the block is lines of the file as they are\n{block}"
            );
        }
    }
}
