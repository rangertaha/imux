//! The config imux writes the first time it starts with none: every
//! setting there is, at its default, commented out. Read as it is, it
//! changes nothing; a line uncommented and changed is the one setting
//! changed. A file there already, even an empty one, is never written.

use std::path::Path;

/// `text` with every line that does something commented out; comments and
/// blank lines kept as they are.
fn commented(text: &str) -> String {
    text.lines().fold(String::new(), |mut out, line| {
        let trimmed = line.trim_start();
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            out.push_str("# ");
        }
        out.push_str(line);
        out.push('\n');
        out
    })
}

/// imux's own lines: what i3tui leaves to it.
fn own() -> String {
    let lines = |names: &[&str], word: &str| {
        names.iter().fold(String::new(), |mut out, name| {
            out.push_str("# service ");
            out.push_str(name);
            out.push(' ');
            out.push_str(word);
            out.push('\n');
            out
        })
    };
    let built_ins = lines(&crate::ext::BUILT_INS, "off");
    let off_by_default = lines(&crate::OFF_BY_DEFAULT, "on");
    format!(
        "\
# ----- imux's own settings -----
#
# The lines a terminal keeps of what scrolled off its top (terminals
# opened from then on).
# set $scrollback {scrollback}
# How long a pane no view shows is kept: 30m, 24h, 7d; 0 keeps it
# for ever.
# set $unshown_ttl 24h
# An imux mesh proxy (its port, or HOST:PORT) that programs in new panes
# use for everything but this machine (ALL_PROXY).
# set $mesh_proxy off
#
# The built-in services, each on unless switched off:
{built_ins}# and those off unless switched on (dag runs a plan's commands):
{off_by_default}#
# An extension of your own, a program the session runs and talks to
# (docs/extending.md):
# exec-service NAME COMMAND ARGS...
",
        scrollback = crate::term::SCROLLBACK,
    )
}

/// The whole example: imux's own settings, i3tui's defaults, imux's keys
/// over them and the themes, every line commented out.
pub(crate) fn text() -> String {
    format!(
        "\
# imux's config, in i3's grammar (docs/usage.md, \"Config\").
#
# imux wrote this the first time it started: every setting, at its
# default, commented out. Read as it is, it changes nothing. To change
# one, uncomment its line and change it; a line read later wins, so a
# line at the end changes what is above. `:set NAME VALUE` changes a
# setting from inside a session and keeps it here.

{own}
# ----- i3tui's defaults: the keys, the modes, the bar, the panes -----
#
{i3tui}
# ----- imux's keys and panes, over i3tui's -----
#
{imux}{themes}",
        own = own(),
        i3tui = commented(i3tui_tiles::DEFAULT_CONFIG),
        imux = commented(crate::DEFAULTS),
        themes = crate::themes::listed(),
    )
}

/// Writes the example at `path` when nothing is there (a link to a file
/// not there yet is written where it leads). Whether it wrote it.
///
/// # Errors
///
/// A folder or the file that could not be written.
pub(crate) fn write_if_missing(path: &Path) -> std::io::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        imux_kernel::dirs::private_dir(parent)?;
    }
    imux_kernel::dirs::edit_theirs(path, |text| text.is_empty().then(text_once))
}

/// [`text`], for a closure that takes no argument.
fn text_once() -> String {
    text()
}

#[cfg(test)]
mod tests {
    use super::{commented, text, write_if_missing};

    #[test]
    fn the_example_changes_nothing_and_shows_every_default() {
        let example = text();
        // Read as it is, it reads and changes nothing.
        let mut read = i3tui_tiles::Config::default();
        assert_eq!(read.extend(crate::DEFAULTS), Ok(()));
        let before = format!("{:?}", i3tui_tiles::Theme::of(&read));
        assert_eq!(read.extend(&example), Ok(()));
        assert_eq!(format!("{:?}", i3tui_tiles::Theme::of(&read)), before);
        // Every line of i3tui's and imux's defaults is in it, commented.
        for line in i3tui_tiles::DEFAULT_CONFIG
            .lines()
            .chain(crate::DEFAULTS.lines())
            .filter(|line| !line.trim().is_empty())
        {
            let shown = if line.trim_start().starts_with('#') {
                line.to_owned()
            } else {
                format!("# {line}")
            };
            assert!(example.contains(&shown), "{line}");
        }
        for word in [
            "set $scrollback 2000",
            "set $unshown_ttl 24h",
            "set $mesh_proxy off",
            "service dag on",
        ] {
            assert!(example.contains(word), "{word}");
        }
        assert!(example.contains("# include themes/ocean"));
        // Only the lines that do something are commented: taking the
        // added "# " off gives the defaults back.
        for (line, shown) in crate::DEFAULTS
            .lines()
            .zip(commented(crate::DEFAULTS).lines())
        {
            let added = !line.trim().is_empty() && !line.trim_start().starts_with('#');
            assert_eq!(
                shown.strip_prefix("# ").filter(|_| added).unwrap_or(shown),
                line
            );
        }
    }

    #[test]
    fn it_is_written_once_and_never_over_a_file_there() {
        let dir = std::env::temp_dir().join(format!("imux-example-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("imux").join("config");
        assert!(matches!(write_if_missing(&path), Ok(true)));
        let written = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(written, text());
        assert!(matches!(write_if_missing(&path), Ok(false)));
        // One there, even empty, is left as it is.
        assert!(std::fs::write(&path, "").is_ok());
        assert!(matches!(write_if_missing(&path), Ok(false)));
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
