//! Text highlighted by its language, with syntect (the `highlight`
//! feature): its bundled syntaxes, a dark theme of its own, the colours
//! as each span's [`Role::Colour`].

use std::sync::OnceLock;

use syntect::easy::HighlightLines;
use syntect::highlighting::ThemeSet;
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

use crate::textview::{Document, Line, Role};

/// The syntaxes and themes, loaded once.
fn sets() -> &'static (SyntaxSet, ThemeSet) {
    static SETS: OnceLock<(SyntaxSet, ThemeSet)> = OnceLock::new();
    SETS.get_or_init(|| {
        (
            SyntaxSet::load_defaults_newlines(),
            ThemeSet::load_defaults(),
        )
    })
}

/// `text` highlighted as the language of files ending `extension`
/// (`rs`, `json`, `py`); none for a language it does not know.
#[must_use]
pub fn highlighted(text: &str, extension: &str) -> Option<Document> {
    let (syntaxes, themes) = sets();
    let syntax = syntaxes.find_syntax_by_extension(extension)?;
    let theme = themes.themes.get("base16-ocean.dark")?;
    let mut lines = HighlightLines::new(syntax, theme);
    let mut document = Document::default();
    for line in LinesWithEndings::from(text) {
        let ranges = lines.highlight_line(line, syntaxes).ok()?;
        let spans = ranges
            .into_iter()
            .map(|(style, part)| {
                let colour = style.foreground;
                (
                    part.trim_end_matches(['\n', '\r']).to_owned(),
                    Role::Colour(colour.r, colour.g, colour.b),
                )
            })
            .filter(|(part, _)| !part.is_empty())
            .collect();
        document.lines.push(Line { spans });
    }
    Some(document)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_language_is_coloured_and_an_unknown_one_is_not() {
        let Some(document) = highlighted("fn main() {}\n", "rs") else {
            panic!("Rust is known");
        };
        assert_eq!(document.lines.len(), 1);
        let colours: std::collections::HashSet<_> = document.lines[0]
            .spans
            .iter()
            .map(|(_, role)| *role)
            .collect();
        assert!(colours.len() > 1, "more than one colour: {document:?}");
        assert!(highlighted("x", "no-such-language").is_none());
    }
}
