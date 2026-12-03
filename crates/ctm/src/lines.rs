//! Box-drawing lines by their arms: each glyph of light and heavy lines
//! as the four arms it has (up, right, down, left; none, light or
//! heavy), so a line can be made heavy along a path and each cell given
//! the glyph with exactly the arms it now has (a faint pane's `┐` the
//! outline turns right and down from becomes `┲`).
//!
//! The table is Unicode's box drawings U+2500 to U+257F, light and heavy
//! (no double, dashed or rounded), read from their names.

/// No arm (a weight: none 0, light 1, heavy 2).
#[cfg(test)]
const NONE: u8 = 0;
/// A light arm.
#[cfg(test)]
const LIGHT: u8 = 1;
/// A heavy arm.
pub(crate) const HEAVY: u8 = 2;

/// A glyph's arms: up, right, down, left.
pub(crate) type Arms = [u8; 4];

/// Each light-and-heavy glyph and its arms.
const GLYPHS: [(char, Arms); 80] = [
    ('─', [0, 1, 0, 1]),
    ('━', [0, 2, 0, 2]),
    ('│', [1, 0, 1, 0]),
    ('┃', [2, 0, 2, 0]),
    ('┌', [0, 1, 1, 0]),
    ('┍', [0, 2, 1, 0]),
    ('┎', [0, 1, 2, 0]),
    ('┏', [0, 2, 2, 0]),
    ('┐', [0, 0, 1, 1]),
    ('┑', [0, 0, 1, 2]),
    ('┒', [0, 0, 2, 1]),
    ('┓', [0, 0, 2, 2]),
    ('└', [1, 1, 0, 0]),
    ('┕', [1, 2, 0, 0]),
    ('┖', [2, 1, 0, 0]),
    ('┗', [2, 2, 0, 0]),
    ('┘', [1, 0, 0, 1]),
    ('┙', [1, 0, 0, 2]),
    ('┚', [2, 0, 0, 1]),
    ('┛', [2, 0, 0, 2]),
    ('├', [1, 1, 1, 0]),
    ('┝', [1, 2, 1, 0]),
    ('┞', [2, 1, 1, 0]),
    ('┟', [1, 1, 2, 0]),
    ('┠', [2, 1, 2, 0]),
    ('┡', [2, 2, 1, 0]),
    ('┢', [1, 2, 2, 0]),
    ('┣', [2, 2, 2, 0]),
    ('┤', [1, 0, 1, 1]),
    ('┥', [1, 0, 1, 2]),
    ('┦', [2, 0, 1, 1]),
    ('┧', [1, 0, 2, 1]),
    ('┨', [2, 0, 2, 1]),
    ('┩', [2, 0, 1, 2]),
    ('┪', [1, 0, 2, 2]),
    ('┫', [2, 0, 2, 2]),
    ('┬', [0, 1, 1, 1]),
    ('┭', [0, 1, 1, 2]),
    ('┮', [0, 2, 1, 1]),
    ('┯', [0, 2, 1, 2]),
    ('┰', [0, 1, 2, 1]),
    ('┱', [0, 1, 2, 2]),
    ('┲', [0, 2, 2, 1]),
    ('┳', [0, 2, 2, 2]),
    ('┴', [1, 1, 0, 1]),
    ('┵', [1, 1, 0, 2]),
    ('┶', [1, 2, 0, 1]),
    ('┷', [1, 2, 0, 2]),
    ('┸', [2, 1, 0, 1]),
    ('┹', [2, 1, 0, 2]),
    ('┺', [2, 2, 0, 1]),
    ('┻', [2, 2, 0, 2]),
    ('┼', [1, 1, 1, 1]),
    ('┽', [1, 1, 1, 2]),
    ('┾', [1, 2, 1, 1]),
    ('┿', [1, 2, 1, 2]),
    ('╀', [2, 1, 1, 1]),
    ('╁', [1, 1, 2, 1]),
    ('╂', [2, 1, 2, 1]),
    ('╃', [2, 1, 1, 2]),
    ('╄', [2, 2, 1, 1]),
    ('╅', [1, 1, 2, 2]),
    ('╆', [1, 2, 2, 1]),
    ('╇', [2, 2, 1, 2]),
    ('╈', [1, 2, 2, 2]),
    ('╉', [2, 1, 2, 2]),
    ('╊', [2, 2, 2, 1]),
    ('╋', [2, 2, 2, 2]),
    ('╴', [0, 0, 0, 1]),
    ('╵', [1, 0, 0, 0]),
    ('╶', [0, 1, 0, 0]),
    ('╷', [0, 0, 1, 0]),
    ('╸', [0, 0, 0, 2]),
    ('╹', [2, 0, 0, 0]),
    ('╺', [0, 2, 0, 0]),
    ('╻', [0, 0, 2, 0]),
    ('╼', [0, 2, 0, 1]),
    ('╽', [1, 0, 2, 0]),
    ('╾', [0, 1, 0, 2]),
    ('╿', [2, 0, 1, 0]),
];

/// The arms of `symbol`, if it is a light or heavy line.
pub(crate) fn arms_of(symbol: &str) -> Option<Arms> {
    let mut chars = symbol.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    GLYPHS
        .iter()
        .find(|(glyph, _)| *glyph == c)
        .map(|(_, arms)| *arms)
}

/// The glyph with exactly `arms`, if there is one.
pub(crate) fn glyph_of(arms: Arms) -> Option<char> {
    GLYPHS
        .iter()
        .find(|(_, these)| *these == arms)
        .map(|(glyph, _)| *glyph)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_light_corner_the_outline_turns_from_takes_its_heavy_arms() {
        // `┐` (light down, light left), the outline going right and down.
        let mut arms = arms_of("┐").unwrap_or_default();
        arms[1] = HEAVY;
        arms[2] = HEAVY;
        assert_eq!(glyph_of(arms), Some('┲'));
        assert_eq!(arms_of("━"), Some([NONE, HEAVY, NONE, HEAVY]));
        assert_eq!(glyph_of([LIGHT, LIGHT, LIGHT, LIGHT]), Some('┼'));
        assert_eq!(arms_of("═"), None, "a double line is no light or heavy one");
    }
}
