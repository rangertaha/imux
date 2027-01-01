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
pub use parser::{OSC_BYTES, Parser};
pub use screen::{CursorStyle, MouseProtocolEncoding, MouseProtocolMode, Screen};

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

    /// `sent` on a screen of 3 by 5: what it shows.
    fn shown(sent: &str) -> String {
        let mut parser = screen(3, 5);
        parser.process(sent.as_bytes());
        parser.screen().contents()
    }

    #[test]
    fn a_cursor_saved_and_put_back_as_ansi_sys_says_it() {
        assert_eq!(shown("ab\x1b[s\x1b[3;1Hx\x1b[uc"), "abc\n\nx");
        // With parameters, or marks, it is something else.
        assert_eq!(shown("ab\x1b[s\x1b[3;1Hx\x1b[>1uy"), "ab\n\nxy");
    }

    #[test]
    fn text_past_the_last_column_stays_on_it_with_no_wrap() {
        assert_eq!(shown("\x1b[?7labcdefg"), "abcdg");
        assert_eq!(shown("\x1b[?7labcdefg\x1b[?7hhi"), "abcdhi");
        assert_eq!(shown("\x1b[?7labcd\u{4e2d}\u{6587}"), "abc\u{6587}");
        assert_eq!(shown("\x1b[?7labcdef\r\nx"), "abcdf\nx");
        assert_eq!(shown("\x1b[?7labcd\u{2764}\u{fe0f}z"), "abcdz");
    }

    #[test]
    fn a_box_is_drawn_with_the_line_drawing_characters() {
        assert_eq!(shown("\x1b(0lqk\x1b(Bq"), "┌─┐q");
        // In G1, by SO and SI.
        assert_eq!(shown("\x1b)0\x0ex\x0fx"), "│x");
        // Saved and put back with the cursor.
        assert_eq!(shown("\x1b7\x1b(0q\x1b8\x1b[Cq"), "─q");
    }

    #[test]
    fn a_line_down_and_the_next_line() {
        assert_eq!(shown("a\x1bEb\x1bDc"), "a\nb\n c");
    }

    fn screen(rows: u16, cols: u16) -> crate::Parser {
        crate::Parser::new(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
            10,
        )
    }

    /// Where `X` is on the screen.
    fn find_x(parser: &crate::Parser) -> (u16, u16) {
        let (rows, cols) = parser.screen().size();
        for row in 0..rows.get() {
            for col in 0..cols.get() {
                if parser.screen().cell(row, col).unwrap().contents() == "X" {
                    return (row, col);
                }
            }
        }
        panic!("no X on the screen");
    }

    /// A row scrolled in takes the background in use, not its underline
    /// or inverse (as xterm and tmux); an erase likewise.
    #[test]
    fn a_blank_takes_the_background_alone() {
        let mut parser = screen(2, 6);
        parser.process(b"a\r\nb\x1b[4;7;44mX\r\n\x1b[m");
        let cell = parser.screen().cell(1, 3).unwrap();
        assert_eq!(cell.bgcolor(), crate::Color::Idx(4));
        assert!(!cell.underline() && !cell.inverse());
        parser.process(b"\x1b[1;31;4;7;42m\x1b[K\x1b[2X\x1b[J");
        let cell = parser.screen().cell(1, 0).unwrap();
        assert_eq!(cell.bgcolor(), crate::Color::Idx(2));
        assert_eq!(cell.fgcolor(), crate::Color::Default);
        assert!(!cell.underline() && !cell.inverse() && !cell.bold());
    }

    /// `ESC 7` on the alternate screen keeps its attributes there: leaving
    /// it restores those saved on entering.
    #[test]
    fn the_alternate_screen_saves_attributes_of_its_own() {
        let mut parser = screen(5, 5);
        parser.process(b"\x1b[?1049h\x1b[44m\x1b7\x1b[m\x1b[?1049l\r\n\r\n\r\nX");
        assert_eq!(parser.screen().bgcolor(), crate::Color::Default);
        assert_eq!(
            parser.screen().cell(3, 0).unwrap().bgcolor(),
            crate::Color::Default
        );
    }

    /// A screen asked for one column has two, and a character widened
    /// then combined at its edge is no panic.
    #[test]
    fn one_column_is_two_and_no_panic() {
        let mut parser = screen(3, 1);
        assert_eq!(parser.screen().size().1.get(), 2);
        parser.process("\u{2764}\u{fe0f}\u{301}".as_bytes());
        parser.set_size(NonZeroU16::new(3).unwrap(), NonZeroU16::new(1).unwrap());
        assert_eq!(parser.screen().size().1.get(), 2);
        parser.process("\u{2764}\u{fe0f}\u{301}\u{2764}\u{fe0f}\u{301}".as_bytes());
    }

    /// REP repeats no further than the line's end, as tmux.
    #[test]
    fn rep_stops_at_the_end_of_the_line() {
        let mut parser = screen(3, 10);
        parser.process(b"abc\x1b[65535b");
        assert_eq!(parser.screen().contents(), "abcccccccc");
        assert_eq!(parser.screen().cursor_position(), (0, 10));
        parser.process(b"\x1b[65535b");
        assert_eq!(parser.screen().contents(), "abcccccccc");
    }

    /// Stops set by a program reach past the screen's width: widened, the
    /// screen still has every eighth; HTS with a wrap pending sets the
    /// last column.
    #[test]
    fn tab_stops_reach_past_a_resize() {
        let mut parser = screen(2, 20);
        parser.process(b"\x1b[5G\x1bH\r");
        parser.set_size(NonZeroU16::new(2).unwrap(), NonZeroU16::new(40).unwrap());
        parser.process(b"\t1\t2\t3\t4");
        let row: alloc::string::String = (0..40)
            .map(|col| parser.screen().cell(0, col).unwrap().contents())
            .map(|c| if c.is_empty() { " " } else { c })
            .collect();
        assert_eq!(row.trim_end(), "    1   2       3       4");

        let mut parser = screen(2, 10);
        parser.process(b"\x1b[3g0123456789\x1bH\r\tX");
        assert_eq!(find_x(&parser), (0, 9));
    }

    /// CHT (`CSI n I`) and CBT (`CSI n Z`) move by tab stops.
    #[test]
    fn cht_and_cbt_move_by_tab_stops() {
        let mut parser = screen(3, 80);
        parser.process(b"abcdefghijklmnop\x1b[ZX");
        assert_eq!(find_x(&parser), (0, 8));
        let mut parser = screen(3, 80);
        parser.process(b"\x1b[2IX");
        assert_eq!(find_x(&parser), (0, 16));
        let mut parser = screen(3, 80);
        parser.process(b"\x1b[20G\x1b[9ZX");
        assert_eq!(find_x(&parser), (0, 0));
    }

    /// VPA (`CSI d`) counts from the scroll region's top in origin mode.
    #[test]
    fn vpa_in_origin_mode() {
        let mut parser = screen(5, 5);
        parser.process(b"\x1b[2;4r\x1b[?6h\x1b[1dX");
        assert_eq!(find_x(&parser), (1, 0));
        parser.process(b"\x1b[9dY");
        assert_eq!(parser.screen().cell(3, 1).unwrap().contents(), "Y");
    }

    /// EL, ECH, DCH and ICH with a wrap pending act on the last column.
    #[test]
    fn edits_with_a_wrap_pending_act_on_the_last_column() {
        for edit in ["\x1b[K", "\x1b[X", "\x1b[P", "\x1b[@"] {
            let mut parser = screen(2, 10);
            parser.process(alloc::format!("abcdefghij{edit}").as_bytes());
            assert_eq!(parser.screen().contents(), "abcdefghi", "{edit:?}");
        }
    }

    /// An OSC string is kept to `OSC_BYTES`, `std` or not: one never
    /// ended (`ESC ] 0 ;` then output for ever) cannot grow the parser.
    #[test]
    fn an_osc_string_is_kept_to_its_bound() {
        struct Title(usize);
        impl crate::Callbacks for Title {
            fn set_window_title(&mut self, _: &mut crate::Screen, title: &[u8]) {
                self.0 = title.len();
            }
        }
        let mut parser = crate::Parser::new_with_callbacks(
            NonZeroU16::new(2).unwrap(),
            NonZeroU16::new(10).unwrap(),
            0,
            Title(0),
        );
        parser.process(b"\x1b]0;");
        for _ in 0..64 {
            parser.process(&[b'y'; 1024]);
        }
        parser.process(b"\x07");
        let kept = parser.callbacks().0;
        assert!(kept > 1024 && kept <= crate::OSC_BYTES, "{kept}");
    }

    /// RI above the scroll region moves up, and scrolls nothing.
    #[test]
    fn ri_above_the_scroll_region_scrolls_nothing() {
        let mut parser = screen(5, 4);
        parser.process(b"1111\r\n2222\r\n3333\r\n4444\r\n5555");
        let before = parser.screen().contents();
        parser.process(b"\x1b[3;4r\x1b[1;1H\x1bM");
        assert_eq!(parser.screen().contents(), before);
        parser.process(b"\x1b[2;1H\x1bMX");
        assert_eq!(find_x(&parser), (0, 0));
    }

    /// A character widened by U+FE0F in the last column of the bottom
    /// row goes to the next row, the screen scrolled: it is not lost.
    #[test]
    fn a_character_widened_on_the_bottom_row_is_kept() {
        let mut parser = screen(2, 4);
        parser.process("ab\r\nxyz\u{2764}\u{fe0f}Q".as_bytes());
        let screen = parser.screen();
        assert_eq!(screen.cell(1, 0).unwrap().contents(), "\u{2764}\u{fe0f}");
        assert_eq!(screen.cell(1, 2).unwrap().contents(), "Q");
        assert_eq!(screen.cell(0, 3).unwrap().contents(), "");
    }

    /// A tab with a wrap pending leaves the cursor: what follows goes on
    /// the next row, not over the last column (as xterm and tmux).
    #[test]
    fn a_tab_with_a_wrap_pending_leaves_the_last_column() {
        let mut parser = screen(3, 4);
        parser.process(b"abcd\tX");
        assert_eq!(parser.screen().contents(), "abcdX");
        assert_eq!(find_x(&parser), (1, 0));
    }

    /// DECSTBM homes the cursor to the screen's top, to the region's
    /// only in origin mode.
    #[test]
    fn decstbm_homes_to_the_top() {
        let mut parser = screen(5, 5);
        parser.process(b"\x1b[3;5H\x1b[2;4rX");
        assert_eq!(find_x(&parser), (0, 0));
        let mut parser = screen(5, 5);
        parser.process(b"\x1b[?6h\x1b[3;5H\x1b[2;4rX");
        assert_eq!(find_x(&parser), (1, 0));
    }

    /// Rows scrolled off are counted though the scrollback keeps none,
    /// or not all.
    #[test]
    fn scrolled_counts_rows_not_kept() {
        let rows = NonZeroU16::new(3).unwrap();
        let cols = NonZeroU16::new(10).unwrap();
        let mut parser = crate::Parser::new(rows, cols, 0);
        parser.process(b"1\r\n2\r\n3\r\n4\r\n");
        assert_eq!(parser.screen().scrolled(), 2);
        let mut parser = crate::Parser::new(rows, cols, 1);
        parser.process(b"1\r\n2\r\n3\r\n4\r\n5\r\n");
        assert_eq!(parser.screen().scrolled(), 3);
    }

    /// `ESC c` makes the screen anew, the count of rows scrolled going
    /// on from the old one's.
    #[test]
    fn a_reset_keeps_the_count_scrolled() {
        let mut parser = screen(3, 10);
        parser.process(b"1\r\n2\r\n3\r\n4\r\n5\r\n");
        assert_eq!(parser.screen().scrolled(), 3);
        let epoch = parser.screen().epoch();
        parser.process(b"\x1bc");
        assert_eq!(parser.screen().scrolled(), 3);
        assert_ne!(parser.screen().epoch(), epoch);
    }

    /// Tab stops: a set and a clear after a reset, cheap; every eighth
    /// as before, the one set, the one cleared.
    #[test]
    fn tab_stops_set_and_cleared() {
        let mut parser = screen(2, 40);
        parser.process(b"\x1b[3G\x1bH\x1b[17G\x1b[g\r\t1\t2\t3\t4");
        let row: alloc::string::String = (0..40)
            .map(|col| parser.screen().cell(0, col).unwrap().contents())
            .map(|c| if c.is_empty() { " " } else { c })
            .collect();
        assert_eq!(row.trim_end(), "  1     2               3       4");
        parser.process(b"\x1b[3ZX");
        assert_eq!(find_x(&parser), (0, 8));
    }

    /// 1047 is the alternate screen, cleared on leaving; 1048 saves and
    /// restores the cursor (as xterm).
    #[test]
    fn modes_1047_and_1048() {
        let mut parser = screen(3, 10);
        parser.process(b"main\x1b[?1047hALT");
        assert!(parser.screen().alternate_screen());
        assert_eq!(parser.screen().contents(), "ALT");
        parser.process(b"\x1b[?1047l");
        assert!(!parser.screen().alternate_screen());
        assert_eq!(parser.screen().contents(), "main");
        parser.process(b"\x1b[?47h");
        assert_eq!(parser.screen().contents(), "");
        parser.process(b"\x1b[?47l");

        let mut parser = screen(3, 10);
        parser.process(b"\x1b[2;3H\x1b[?1048h\x1b[HX\x1b[?1048lY");
        assert_eq!(parser.screen().cell(1, 2).unwrap().contents(), "Y");
    }

    /// However a read cuts the characters, each is shown.
    #[test]
    fn characters_cut_between_reads_are_all_shown() {
        for text in ["я да", "é1漢", "😀a😀", "a漢 漢b"] {
            for at in 0..=text.len() {
                for then in at..=text.len() {
                    let mut parser = screen(2, 20);
                    let bytes = text.as_bytes();
                    parser.process(&bytes[..at]);
                    parser.process(&bytes[at..then]);
                    parser.process(&bytes[then..]);
                    assert_eq!(parser.screen().contents(), text, "{at} {then}");
                }
            }
        }
        // A cut one that never ends is not waited for past what follows.
        let mut parser = screen(2, 20);
        parser.process(b"\xe6\xbc");
        parser.process(b"ab");
        assert!(parser.screen().contents().ends_with("ab"));
    }

    #[test]
    fn an_erase_to_the_end_is_counted_with_its_row() {
        let mut parser = screen(3, 10);
        parser.process(b"1\r\n2\r\n3\r\n4\x1b[J");
        assert_eq!(parser.screen().erased(), [(1, 4)]);
        parser.process(b"\r\x1b[J");
        assert_eq!(parser.screen().erased(), [(2, 3)]);
        parser.process(b"\x1b[2J\x1b[1J\x1b[?1049h\x1b[2J");
        assert_eq!(parser.screen().erased(), [(3, 1)]);
        // A prompt's below it does not hide it.
        parser.process(b"\x1b[?1049l\x1b[3;1H\x1b[J");
        assert_eq!(parser.screen().erased(), [(3, 1), (4, 3)]);
    }

    #[test]
    fn bytes_that_are_no_character_take_a_column() {
        let mut parser = screen(2, 20);
        parser.process(b"caf\xe9 ole \xef\xbf\xbd|a\xc2\xadb");
        let contents = parser.screen().contents();
        assert_eq!(contents, "caf\u{fffd} ole \u{fffd}|a\u{ad}b");
        assert_eq!(parser.screen().cursor_position(), (0, 14));
    }

    #[test]
    fn the_cursor_stops_at_the_scroll_region_and_at_the_last_column() {
        let mut parser = screen(6, 5);
        parser.process(b"\x1b[3;5r\x1b[H\x1b[6E");
        assert_eq!(parser.screen().cursor_position(), (4, 0));
        parser.process(b"\x1b[6;1H\x1b[6A");
        assert_eq!(parser.screen().cursor_position(), (2, 0));
        parser.process(b"\x1b[H\x1b[?7labcdefg\x08");
        assert_eq!(parser.screen().cursor_position(), (0, 3));
    }

    #[test]
    fn insert_mode_moves_the_rest_of_the_row_on() {
        let mut parser = screen(3, 12);
        parser.process("world\r\x1b[4hhi \u{6f22}\x1b[4l\r\nab\rX".as_bytes());
        assert_eq!(parser.screen().contents(), "hi \u{6f22}world\nXb");
        // Past the last column it is lost; a wrap is one as ever.
        parser.process(b"\x1b[H\x1b[2J0123456789ab\x1b[1;11H\x1b[4hXYZ\x1b[4l");
        assert_eq!(parser.screen().contents(), "0123456789XYZ");
        assert_eq!(parser.screen().cursor_position(), (1, 1));
    }

    #[test]
    fn the_alternate_screen_opens_with_the_cursor_where_it_was() {
        let mut parser = screen(4, 10);
        parser.process(b"one\r\ntwo\r\n\x1b[?1049hHELLO");
        assert_eq!(parser.screen().contents(), "\n\nHELLO");
        parser.process(b"\x1b[?1049l");
        assert_eq!(parser.screen().cursor_position(), (2, 0));
    }

    /// The main screen's rows are read whatever screen is shown.
    #[test]
    fn the_main_rows_whatever_screen_is_shown() {
        let mut parser = screen(3, 10);
        parser.process(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[?1049hEDITOR");
        let screen = parser.screen();
        assert_eq!(screen.main_scrollback_len(), 3);
        assert_eq!(screen.scrolled(), 3);
        let rows: alloc::vec::Vec<_> = screen.main_rows(10).map(|(text, _)| text).collect();
        assert_eq!(rows, ["1", "2", "3", "4", "5", "6"]);
        assert_eq!(screen.main_cursor_position(), (2, 1));
    }
}
