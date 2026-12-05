//! This crate parses a terminal byte stream and provides an in-memory
//! representation of the rendered contents.
//!
//! # Overview
//!
//! This is essentially the terminal parser component of a graphical terminal
//! emulator pulled out into a separate crate. Although you can use this crate
//! to build a graphical terminal emulator, it also contains functionality
//! necessary for implementing terminal applications that want to run other
//! terminal applications - programs like `screen` or `tmux` for example.
//!
//! # Synopsis
//!
//! ```
//! let mut parser = vt100::Parser::default();
//!
//! let screen = parser.screen().clone();
//! parser.process(b"this text is \x1b[31mRED\x1b[m");
//! assert_eq!(
//!     parser.screen().cell(0, 13).unwrap().fgcolor(),
//!     vt100::Color::Idx(1),
//! );
//!
//! let screen = parser.screen().clone();
//! parser.process(b"\x1b[3D\x1b[32mGREEN");
//! assert_eq!(
//!     parser.screen().contents_formatted(),
//!     "\x1b[?25h\x1b[m\x1b[H\x1b[Jthis text is \x1b[32mGREEN",
//! );
//! assert_eq!(
//!     parser.screen().contents_diff(&screen),
//!     "\x1b[1;14H\x1b[32mGREEN",
//! );
//! ```

#![cfg_attr(not(feature = "std"), no_std)]
#![warn(missing_docs)]
#![warn(clippy::cargo)]
#![warn(clippy::pedantic)]
#![warn(clippy::nursery)]
#![warn(clippy::as_conversions)]
#![warn(clippy::get_unwrap)]
#![allow(clippy::cognitive_complexity)]
#![allow(clippy::missing_const_for_fn)]
#![allow(clippy::similar_names)]
#![allow(clippy::struct_excessive_bools)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::too_many_lines)]
#![allow(clippy::type_complexity)]

#[macro_use]
extern crate alloc;

mod attrs;
mod callbacks;
pub mod capture;
mod cell;
mod grid;
mod parser;
mod perform;
mod row;
mod screen;
mod term;

pub use attrs::Color;
pub use callbacks::Callbacks;
pub use cell::Cell;
pub use parser::Parser;
pub use screen::{
    CursorStyle, MouseProtocolEncoding, MouseProtocolMode, Screen,
};

#[cfg(test)]
mod imux_tests {
    use core::num::NonZeroU16;

    /// A character made wide in the last column (U+FE0F) has no cell
    /// after it: writing next to it goes on, as no panic (vt100 0.18.1's
    /// own `text_cleanup` panicked here; found by fuzzing against it).
    #[test]
    fn a_character_made_wide_in_the_last_column_is_no_panic() {
        let (rows, cols) = (NonZeroU16::new(7).unwrap(), NonZeroU16::new(3).unwrap());
        let mut parser = crate::Parser::new(rows, cols, 50);
        parser.process("\x1b[6;3HnrR❤\u{fe0f}❤\u{fe0f}\r\n\x1b8f*yRmu?l|yO88{".as_bytes());
        assert!(!parser.screen().contents().is_empty());
    }

    /// Short lines scrolled through a full scrollback: every row the
    /// screen shows is what was written, none left over from a row reused.
    #[test]
    fn rows_reused_through_the_scrollback_come_back_blank() {
        let (rows, cols) = (NonZeroU16::new(3).unwrap(), NonZeroU16::new(10).unwrap());
        let mut parser = crate::Parser::new(rows, cols, 2);
        parser.process(b"0123456789\r\nabcdefghij\r\n");
        for n in 0..10 {
            parser.process(format!("{n}\r\n").as_bytes());
        }
        assert_eq!(parser.screen().contents(), "8\n9");
        parser.screen_mut().set_scrollback(2);
        assert_eq!(parser.screen().contents(), "6\n7\n8");
    }
}
