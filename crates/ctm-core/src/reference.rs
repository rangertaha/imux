//! The book's reference pages that the code already holds the lists of:
//! the commands ([`Command`](crate::command::Command)'s variants, as
//! their docs say them) and the settings ([`Config::settings`]). Made by
//! the tests, never by the program: each test fails while its page is
//! out of date, and writes it with `BLESS=1`
//! (`BLESS=1 cargo test -p ctm-core reference`).

use std::fmt::Write as _;
use std::path::PathBuf;

use crate::config::Config;

/// The book's page `name` (under `docs/reference/`).
fn page(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../docs/reference/{name}"))
}

/// Page `name` checked against `made`, or written with `BLESS=1`.
fn check(name: &str, made: &str) {
    let path = page(name);
    if std::env::var_os("BLESS").is_some() {
        std::fs::write(&path, made).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        return;
    }
    let held = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        held == made,
        "docs/reference/{name} is out of date: BLESS=1 cargo test -p ctm-core reference"
    );
}

/// A table cell: `|` kept out of the table, lines joined.
fn cell(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('|', "\\|")
}

/// `text` with a capital first letter.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The settings page.
fn settings() -> String {
    let mut out = String::from(
        "# Settings\n\n\
         Each setting is a line of the config (`statusbars focused`), and\n\
         `:set NAME VALUE` changes it while you work (`:set` alone lists them\n\
         with their values now). How the config is read is in\n\
         [config](../guide/config.md).\n\n\
         <!-- Made from the code (Config::settings): BLESS=1 cargo test -p ctm-core reference -->\n\n\
         | setting | does | values | default |\n|---|---|---|---|\n",
    );
    for setting in Config::default().settings() {
        let values = if setting.choices.is_empty() {
            "see what it does".to_owned()
        } else {
            setting
                .choices
                .iter()
                .map(|choice| format!("`{choice}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        // A default that is the system's is said so, the same on every
        // system the page is made on.
        let default = match setting.name {
            "os" => "the system imux runs on".to_owned(),
            "glyphs" => "`unicode`; `basic` on `win`".to_owned(),
            _ => format!("`{}`", cell(&setting.value)),
        };
        let _ = writeln!(
            out,
            "| `{}` | {} | {values} | {default} |",
            setting.name,
            capital(&cell(setting.about)),
        );
    }
    out.push_str("\n**Next:** [commands](commands.md), or the [keys](../keys.md).\n");
    out
}

/// Each variant's doc comment of `enum Command` in `source`, joined.
fn command_docs(source: &str) -> Vec<String> {
    let body = source
        .split_once("pub enum Command {")
        .and_then(|(_, rest)| rest.split_once("\n}\n"))
        .map(|(body, _)| body)
        .unwrap_or_default();
    let mut docs = Vec::new();
    let mut doc = String::new();
    for line in body.lines() {
        let line = line.trim();
        if let Some(text) = line.strip_prefix("///") {
            doc.push(' ');
            doc.push_str(text.trim());
        } else if !doc.is_empty() && !line.starts_with("#[") {
            docs.push(doc.trim().to_owned());
            doc.clear();
        }
    }
    docs
}

/// A variant's doc as a row: the forms before the first `: `, what it
/// does after.
fn command_row(doc: &str) -> Option<(String, String)> {
    if !doc.starts_with('`') {
        return None;
    }
    let (forms, does) = doc.split_once(": ").unwrap_or((doc, ""));
    let forms = forms.trim_end_matches('.');
    Some((cell(forms), capital(&cell(does))))
}

/// The commands page.
fn commands() -> String {
    let mut out = String::from(
        "# Commands\n\n\
         Every command of imux's own: typed after `:` on the command line,\n\
         bound to a key (`bindsym $mod+f fullscreen toggle`), chained with\n\
         `;`, or sent from outside (`imux cmd …`). Scripts and extensions add\n\
         their own, listed by `:` and Tab. How the command line works is in\n\
         [the bar](../guide/bar.md).\n\n\
         <!-- Made from the code (enum Command's docs): BLESS=1 cargo test -p ctm-core reference -->\n\n\
         | command | does |\n|---|---|\n",
    );
    for (forms, does) in command_docs(include_str!("command.rs"))
        .iter()
        .filter_map(|doc| command_row(doc))
    {
        let _ = writeln!(out, "| {forms} | {does} |");
    }
    out.push_str(
        "\nVim's names work too, as their vim command does: `:q`, `:qa`, `:sp`,\n\
         `:vs`, `:tabnew`, `:tabnext`, `:bn`, `:Ex` and the rest.\n\n\
         **Next:** [settings](settings.md), or the [keys](../keys.md).\n",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reference_settings_page_is_the_code_s() {
        check("settings.md", &settings());
    }

    #[test]
    fn the_reference_commands_page_is_the_code_s() {
        let made = commands();
        check("commands.md", &made);
        // Every command word of ctm's is on it, or is vim's name for one.
        let missing: Vec<&str> = crate::command::WORDS
            .iter()
            .copied()
            .filter(|word| {
                let vim = word.len() <= 3
                    || word.starts_with("tab")
                    || word.starts_with('b')
                    || word.starts_with(|c: char| c.is_uppercase())
                    || [
                        "quit", "quitall", "qall", "qall!", "close", "vsplit", "vnew", "terminal",
                    ]
                    .contains(word);
                let said = ["`", "[", "|"]
                    .iter()
                    .any(|before| made.contains(&format!("{before}{word}")));
                !vim && !said
            })
            .collect();
        assert!(
            missing.is_empty(),
            "commands no doc comment on enum Command says: {missing:?}"
        );
    }
}
