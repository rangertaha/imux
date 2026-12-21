//! Text measured in cells: how wide it is, and cut to fit.

use unicode_width::UnicodeWidthStr;

/// How many cells `text` takes.
#[must_use]
pub(crate) fn width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// `text` cut to at most `cells` cells, an ellipsis in its last cell
/// when something was cut.
#[must_use]
pub(crate) fn fit(text: &str, cells: usize) -> String {
    if width(text) <= cells {
        return text.to_owned();
    }
    // Measured as text, not added up character by character: a sequence
    // (an emoji and its variation selector) is wider than its parts, and
    // the cut must never give more cells than asked.
    let mut out = String::new();
    for c in text.chars() {
        let mut longer = out.clone();
        longer.push(c);
        if width(&longer) + 1 > cells {
            break;
        }
        out = longer;
    }
    if cells > 0 {
        out.push('…');
    }
    out
}
