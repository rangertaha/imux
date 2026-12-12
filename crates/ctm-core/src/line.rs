//! A line of text being typed, with a cursor in it: every finder's query,
//! the command line, a label, the chat, copy mode's search. One editor,
//! so a key edits the same everywhere, as readline's do:
//!
//! - a character goes in at the cursor;
//! - Backspace (or Ctrl+h) erases the character before it, Delete the
//!   one after;
//! - Left and Right move a character, Ctrl+Left and Ctrl+Right (Alt+b,
//!   Alt+f) a word;
//! - Home and End (Ctrl+a, Ctrl+e) go to either end;
//! - Ctrl+w erases back to the space before, Alt+Backspace the word
//!   before, Alt+d the word after, Ctrl+u back to the start.
//!
//! The cursor is a byte offset, always on a character's boundary: the
//! text is changed only through these methods.

use crate::keys::{Chord, Key};

/// A line being typed, and where the cursor is in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineEdit {
    text: String,
    /// A byte offset into `text`, on a character's boundary.
    at: usize,
}

/// Whether `c` is part of a word, for the word moves.
fn wordy(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl LineEdit {
    /// A line holding `text`, the cursor at its end.
    #[must_use]
    pub fn of(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            at: text.len(),
        }
    }

    /// What was typed.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether nothing is typed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Where the cursor is: a byte offset into [`Self::text`].
    #[must_use]
    pub fn cursor(&self) -> usize {
        self.at
    }

    /// The text before the cursor, and from it on.
    #[must_use]
    pub fn split(&self) -> (&str, &str) {
        self.text.split_at(self.at)
    }

    /// The line made `text`, the cursor at its end.
    pub fn set(&mut self, text: &str) {
        text.clone_into(&mut self.text);
        self.at = self.text.len();
    }

    /// Empties the line.
    pub fn clear(&mut self) {
        self.text.clear();
        self.at = 0;
    }

    /// Puts `text` in at the cursor (a paste), the cursor after it.
    pub fn insert(&mut self, text: &str) {
        self.text.insert_str(self.at, text);
        self.at += text.len();
    }

    /// The character before the cursor's start, if any.
    fn back(&self, from: usize) -> usize {
        self.text[..from]
            .char_indices()
            .next_back()
            .map_or(0, |(at, _)| at)
    }

    /// The character after the cursor's end, if any.
    fn forth(&self, from: usize) -> usize {
        self.text[from..]
            .chars()
            .next()
            .map_or(from, |c| from + c.len_utf8())
    }

    /// Where the word before `from` starts: past what is not a word,
    /// then back over the word.
    fn word_back(&self, from: usize) -> usize {
        let before = &self.text[..from];
        let end = before.trim_end_matches(|c| !wordy(c)).len();
        before[..end].trim_end_matches(wordy).len()
    }

    /// Where the word after `from` ends.
    fn word_forth(&self, from: usize) -> usize {
        let after = &self.text[from..];
        let skipped = after.len() - after.trim_start_matches(|c| !wordy(c)).len();
        let rest = &after[skipped..];
        from + skipped + (rest.len() - rest.trim_start_matches(wordy).len())
    }

    /// Where Ctrl+w erases back to: the spaces before the cursor, and the
    /// run of anything else before them.
    fn blank_back(&self, from: usize) -> usize {
        let before = self.text[..from].trim_end();
        before.trim_end_matches(|c: char| !c.is_whitespace()).len()
    }

    /// Erases `from..to`, the cursor at `from`.
    fn erase(&mut self, from: usize, to: usize) {
        self.text.replace_range(from..to, "");
        self.at = from;
    }

    /// Takes a key that edits the line or moves in it. True when the
    /// line changed or the cursor moved: a move with nowhere to go
    /// (Left at the start) is not taken, and is left to whatever else
    /// the key does there (a picker's tabs).
    pub fn key(&mut self, chord: Chord) -> bool {
        let before = (self.at, self.text.len());
        self.apply(chord);
        before != (self.at, self.text.len())
    }

    fn apply(&mut self, chord: Chord) {
        if chord.modifier {
            return;
        }
        if let Some(c) = chord.typed() {
            self.text.insert(self.at, c);
            self.at += c.len_utf8();
            return;
        }
        if chord.erases() {
            self.erase(self.back(self.at), self.at);
            return;
        }
        let at = self.at;
        match (chord.key, chord.ctrl, chord.alt) {
            (Key::Delete, false, false) => self.erase(at, self.forth(at)),
            (Key::Left, false, false) => self.at = self.back(at),
            (Key::Right, false, false) => self.at = self.forth(at),
            (Key::Left, true, _) | (Key::Left, _, true) | (Key::Char('b'), false, true) => {
                self.at = self.word_back(at);
            }
            (Key::Right, true, _) | (Key::Right, _, true) | (Key::Char('f'), false, true) => {
                self.at = self.word_forth(at);
            }
            (Key::Home, ..) | (Key::Char('a'), true, false) => self.at = 0,
            (Key::End, ..) | (Key::Char('e'), true, false) => self.at = self.text.len(),
            (Key::Char('w'), true, false) => self.erase(self.blank_back(at), at),
            (Key::Backspace, false, true) => self.erase(self.word_back(at), at),
            (Key::Char('d'), false, true) => {
                let to = self.word_forth(at);
                self.text.replace_range(at..to, "");
            }
            (Key::Char('u'), true, false) => self.erase(0, at),
            _ => {}
        }
    }
}

/// Stepping back through what was typed before into the same line, as
/// vim's command line does: only the lines beginning with what was typed
/// when the first step was taken, and back to that at the end.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recall {
    /// What was typed before the first step, and how many steps back.
    from: Option<(String, usize)>,
}

impl Recall {
    /// Whether the line is one stepped to: Up and Down go on through the
    /// history.
    #[must_use]
    pub const fn recalling(&self) -> bool {
        self.from.is_some()
    }

    /// One step back (`back`) or forth through `history` (the oldest
    /// first), the line made the one stepped to.
    pub fn step(&mut self, line: &mut LineEdit, back: bool, history: &[String]) {
        let (typed, depth) = self
            .from
            .take()
            .unwrap_or_else(|| (line.text().to_owned(), 0));
        let matching: Vec<&String> = history
            .iter()
            .rev()
            .filter(|old| old.starts_with(typed.trim_end()))
            .collect();
        // Held to the history as it is now, either way: one shorter since
        // the last step (lines let go of meanwhile) never steps past it.
        let depth = if back {
            depth + 1
        } else {
            depth.saturating_sub(1)
        }
        .min(matching.len());
        line.set(match depth {
            0 => &typed,
            n => matching[n - 1],
        });
        self.from = Some((typed, depth));
    }

    /// The line was edited: the next step starts from what it holds.
    pub fn reset(&mut self) {
        self.from = None;
    }

    /// Whether a key steps through the history of a line whose plain Up
    /// and Down move a list: Ctrl+Up back, Ctrl+Down forth.
    #[must_use]
    pub fn key_of(chord: Chord) -> Option<bool> {
        if !chord.ctrl || chord.alt || chord.modifier {
            return None;
        }
        match chord.key {
            Key::Up => Some(true),
            Key::Down => Some(false),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(line: &mut LineEdit, keys: &str) {
        for key in keys.split_whitespace() {
            let chord: Chord = key.parse().unwrap_or_else(|err| panic!("{key}: {err}"));
            line.key(chord);
        }
    }

    fn shown(line: &LineEdit) -> String {
        let (a, b) = line.split();
        format!("{a}|{b}")
    }

    #[test]
    fn stepping_forth_through_a_history_shorter_since_stays_in_it() {
        let lines = |all: &[&str]| {
            all.iter()
                .map(|line| (*line).to_owned())
                .collect::<Vec<_>>()
        };
        let mut line = LineEdit::default();
        line.set("git");
        let mut recall = Recall::default();
        let long = lines(&["git a", "git b", "git c", "git d"]);
        for _ in 0..4 {
            recall.step(&mut line, true, &long);
        }
        assert_eq!(line.text(), "git a");
        // Lines let go of meanwhile: the next step is in what is left.
        recall.step(&mut line, false, &lines(&["git d"]));
        assert_eq!(line.text(), "git d");
        recall.step(&mut line, false, &lines(&["git d"]));
        assert_eq!(line.text(), "git");
    }

    #[test]
    fn characters_go_in_at_the_cursor() {
        let mut line = LineEdit::of("ac");
        press(&mut line, "Left b");
        assert_eq!(shown(&line), "ab|c");
        press(&mut line, "Home x End y");
        assert_eq!(shown(&line), "xabcy|");
    }

    #[test]
    fn backspace_and_delete_erase_either_side() {
        let mut line = LineEdit::of("héllo");
        press(&mut line, "Left Left Left Backspace");
        assert_eq!(shown(&line), "h|llo");
        press(&mut line, "Delete");
        assert_eq!(shown(&line), "h|lo");
        press(&mut line, "Ctrl+h");
        assert_eq!(shown(&line), "|lo");
    }

    #[test]
    fn words_are_moved_over_and_erased() {
        let mut line = LineEdit::of("git commit --amend");
        press(&mut line, "Ctrl+Left");
        assert_eq!(shown(&line), "git commit --|amend");
        press(&mut line, "Alt+b");
        assert_eq!(shown(&line), "git |commit --amend");
        press(&mut line, "Alt+f");
        assert_eq!(shown(&line), "git commit| --amend");
        press(&mut line, "Alt+Backspace");
        assert_eq!(shown(&line), "git | --amend");
        press(&mut line, "Alt+d");
        assert_eq!(shown(&line), "git |");
        let mut line = LineEdit::of("cd ~/src/imux ");
        press(&mut line, "Ctrl+w");
        assert_eq!(shown(&line), "cd |", "back over the spaces and the path");
    }

    #[test]
    fn ctrl_u_erases_back_to_the_start_and_ctrl_a_e_go_to_the_ends() {
        let mut line = LineEdit::of("one two");
        press(&mut line, "Ctrl+a");
        assert_eq!(line.cursor(), 0);
        press(&mut line, "Ctrl+e Alt+b Ctrl+u");
        assert_eq!(shown(&line), "|two");
    }

    #[test]
    fn a_move_with_nowhere_to_go_is_not_taken() {
        let mut line = LineEdit::of("ab");
        assert!(!line.key("Right".parse().unwrap_or_else(|_| unreachable!())));
        assert!(line.key("Left".parse().unwrap_or_else(|_| unreachable!())));
        let mut empty = LineEdit::default();
        assert!(!empty.key("Left".parse().unwrap_or_else(|_| unreachable!())));
        assert!(!empty.key("Backspace".parse().unwrap_or_else(|_| unreachable!())));
    }

    #[test]
    fn recall_steps_through_the_lines_that_begin_as_this_one() {
        let history: Vec<String> = ["git log", "ls", "git push"].map(String::from).to_vec();
        let mut line = LineEdit::of("git");
        let mut recall = Recall::default();
        recall.step(&mut line, true, &history);
        assert_eq!(line.text(), "git push");
        recall.step(&mut line, true, &history);
        recall.step(&mut line, true, &history);
        assert_eq!(line.text(), "git log", "no further back");
        recall.step(&mut line, false, &history);
        recall.step(&mut line, false, &history);
        assert_eq!(line.text(), "git", "back to what was typed");
    }

    #[test]
    fn set_and_insert_leave_the_cursor_after_the_text() {
        let mut line = LineEdit::default();
        line.set("ls");
        press(&mut line, "Left");
        line.insert("XY");
        assert_eq!(shown(&line), "lXY|s");
    }
}
