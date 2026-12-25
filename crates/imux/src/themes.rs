//! The theme files imux makes in its config folder: `themes/NAME`, each
//! a few config lines (`theme BASE` and `client.<role>` colours) for the
//! config to read with `include themes/NAME`, as i3 includes a file.
//!
//! The first time imux starts with no `themes` folder, it makes one with
//! every theme below and lists them in the config, commented out, to
//! uncomment one (the config imux writes when there is none,
//! [`crate::example_config`], holds the list already). A folder already there is never written to, nor is the config
//! again: a theme changed or taken away stays as it was left.

use std::path::Path;

/// Every theme: its name and its lines.
pub(crate) const THEMES: [(&str, &str); 7] = [
    ("tron", include_str!("themes/tron")),
    ("amber", include_str!("themes/amber")),
    ("mono", include_str!("themes/mono")),
    ("light", include_str!("themes/light")),
    ("ocean", include_str!("themes/ocean")),
    ("ember", include_str!("themes/ember")),
    ("forest", include_str!("themes/forest")),
];

/// The lines the config is given: every theme, commented out.
pub(crate) fn listed() -> String {
    let mut text = String::from(
        "\n# Themes: the files in themes/, read in place by include (as i3's).\n\
         # Uncomment one; a client.<role> line after it changes any colour.\n",
    );
    for (name, _) in THEMES {
        text.push_str("# include themes/");
        text.push_str(name);
        text.push('\n');
    }
    text
}

/// Makes `dir/themes` with every theme, and lists them in `dir/config`
/// commented out, unless `dir/themes` is there already. Whether it made
/// them.
///
/// # Errors
///
/// A folder or a file that could not be written.
pub(crate) fn install(dir: &Path) -> std::io::Result<bool> {
    let folder = dir.join("themes");
    if folder.exists() {
        return Ok(false);
    }
    for (name, text) in THEMES {
        write(&folder.join(name), text)?;
    }
    // A config linked from elsewhere (dotfiles) is written where the link
    // leads, the link kept; one unreadable is left alone.
    imux_kernel::dirs::edit_theirs(&dir.join("config"), |text| {
        if text.contains("include themes/") {
            return None;
        }
        let mut text = text.to_owned();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&listed());
        Some(text)
    })?;
    Ok(true)
}

/// `path` written whole with `text`, made (its folder too) when missing.
fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        imux_kernel::dirs::private_dir(parent)?;
    }
    imux_kernel::dirs::write_whole(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("imux-themes-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        dir
    }

    #[test]
    fn every_theme_reads_and_meets_the_contrast_the_built_in_ones_do() {
        use i3tui_tiles::config::Role;
        for (name, text) in THEMES {
            let mut config = i3tui_tiles::Config::default();
            assert_eq!(config.extend(text), Ok(()), "{name}");
            let theme = i3tui_tiles::Theme::of(&config);
            for role in [
                Role::Focused,
                Role::Selected,
                Role::Unfocused,
                Role::Indicator,
                Role::Text,
                Role::Muted,
                Role::Danger,
                Role::Warning,
                Role::Ok,
                Role::Info,
            ] {
                assert_eq!(theme.contrast_issue(role), None, "{name} {role:?}");
            }
            // What is read on a panel (help, a finder) reads there too.
            for (colour, least) in [
                (theme.text.colour(), 4.5),
                (theme.muted.colour(), 4.5),
                (theme.unfocused.colour(), 3.0),
            ] {
                let on = i3tui_tiles::contrast(colour, theme.panel.colour());
                assert!(on >= least, "{name}: {on:.1} on a panel");
            }
            // A chip's text on the focus, as every palette's.
            let chip = i3tui_tiles::Theme::chip(theme.focused);
            let (Some(fg), Some(bg)) = (chip.fg, chip.bg) else {
                panic!("{name}: a chip has colours");
            };
            assert!(
                i3tui_tiles::contrast(fg, bg) >= 4.5,
                "{name}: a chip's text"
            );
        }
    }

    #[test]
    fn the_themes_are_made_once_and_listed_in_the_config_commented_out() {
        let dir = folder("install");
        assert!(std::fs::write(dir.join("config"), "set $mod Mod1").is_ok());
        assert!(matches!(install(&dir), Ok(true)));
        for (name, _) in THEMES {
            assert!(dir.join("themes").join(name).is_file(), "{name}");
        }
        let config = std::fs::read_to_string(dir.join("config")).unwrap_or_default();
        assert!(config.starts_with("set $mod Mod1\n"), "{config}");
        assert!(config.contains("# include themes/ocean"), "{config}");
        // Read as it is, it changes nothing: every include commented out.
        let mut read = i3tui_tiles::Config::default();
        assert_eq!(read.extend(&config), Ok(()));
        // A theme changed stays changed, the config not listed again.
        assert!(std::fs::write(dir.join("themes/ocean"), "theme amber\n").is_ok());
        assert!(matches!(install(&dir), Ok(false)));
        assert_eq!(
            std::fs::read_to_string(dir.join("themes/ocean")).unwrap_or_default(),
            "theme amber\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("config")).unwrap_or_default(),
            config
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_config_not_there_is_made_with_the_list_alone() {
        let dir = folder("fresh");
        assert!(matches!(install(&dir), Ok(true)));
        let config = std::fs::read_to_string(dir.join("config")).unwrap_or_default();
        assert!(config.contains("# include themes/tron"), "{config}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_included_theme_colours_the_session() {
        let dir = folder("included");
        assert!(matches!(install(&dir), Ok(true)));
        let config = dir.join("config");
        assert!(std::fs::write(&config, "include themes/ocean\nclient.text #ffffff\n").is_ok());
        let Ok(read) = i3tui_tiles::include::expand(&config, None) else {
            panic!("it reads");
        };
        let mut settings = i3tui_tiles::Config::default();
        assert_eq!(settings.extend(&read.text), Ok(()));
        let theme = i3tui_tiles::Theme::of(&settings);
        assert_eq!(
            theme.focused,
            i3tui_tiles::theme::Fg::new(ratatui::style::Color::Rgb(0xff, 0xd1, 0x66))
        );
        assert_eq!(
            theme.text,
            i3tui_tiles::theme::Fg::new(ratatui::style::Color::Rgb(0xff, 0xff, 0xff)),
            "after it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
