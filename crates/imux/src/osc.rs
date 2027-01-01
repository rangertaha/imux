//! The operating system commands a pane's program may write, beyond a
//! title: what its shell says of each command (OSC 133), the folder it
//! is in (OSC 7), a notice for the person (OSC 9 as iTerm2 takes it,
//! OSC 777 as urxvt and foot do) and how far it has got (OSC 9;4, as
//! Windows Terminal and `ConEmu` do).

use std::path::PathBuf;

/// What one escape said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Osc {
    /// A prompt is shown (133;A).
    Prompt,
    /// A command started (133;C), the shell's own words for it when it
    /// says them (`cmdline_url=`, as kitty reads it).
    Started(Option<String>),
    /// A command ended with this status (133;D; none: not said, or not a
    /// status), and its words when the shell says them only now (bash,
    /// from its history).
    Ended(Option<u32>, Option<String>),
    /// The folder the program is in (7).
    Cwd(PathBuf),
    /// A notice: its title, if any, and text (9, 777;notify).
    Notify {
        /// Its title.
        title: Option<String>,
        /// What it says.
        text: String,
    },
    /// How far it has got; none: no progress shown any more (9;4).
    Progress(Option<i3tui_tiles::Progress>),
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_owned()
}

/// `path` (or a command line) percent-decoded, `%20` and the like as a
/// `file://` URL has them. A command line (`cut`: one a shell sent may
/// reach the terminal's cap, [`MOST_BYTES`]) loses an escape or a character
/// cut short at its end; a path keeps a `%` it holds as it is (OSC 7
/// hooks that never encode: `/tmp/50%`).
fn unescape(bytes: &[u8], cut: bool) -> String {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = bytes.get(i + 1..i + 3)
            // Two digits: `+5` reads as a number too.
            && hex.iter().all(u8::is_ascii_hexdigit)
            && let Ok(hex) = std::str::from_utf8(hex)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        // An escape cut short at the end (the terminal keeps so much of
        // one): left out, not shown as `%2`.
        if cut && bytes[i] == b'%' && bytes.len() - i < 3 {
            break;
        }
        out.push(bytes[i]);
        i += 1;
    }
    // A character cut short at the end, likewise.
    if cut
        && let Err(err) = std::str::from_utf8(&out)
        && err.error_len().is_none()
    {
        out.truncate(err.valid_up_to());
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The most parts the terminal's parser hands over of one escape (vte's
/// `MAX_OSC_PARAMS`): what came after the sixteenth `;` is dropped.
const MOST_PARTS: usize = 16;

/// The most bytes it keeps of one, the `;`s left out: the rest is dropped.
const MOST_BYTES: usize = vt100::OSC_BYTES;

/// The most bytes of a title, or of a notice's text or title, kept: shown
/// in a line, and sent to every client.
pub(crate) const MOST_SHOWN: usize = 1024;

/// Whether the escape whose parameters are `params` may have been cut
/// short by the parser, at [`MOST_PARTS`] parts or [`MOST_BYTES`] bytes:
/// what it says may end early, its last parts gone.
fn may_be_cut(params: &[&[u8]]) -> bool {
    params.len() >= MOST_PARTS || params.iter().map(|part| part.len()).sum::<usize>() >= MOST_BYTES
}

/// The part imux's shell hooks sign their marks with (133, 7).
const TOKEN: &str = "imux_token=";

/// What the escape whose parameters are `params` (split at `;`) says,
/// when it is one of these, and the token it was signed with, if any
/// (the part `imux_token=…`, imux's hooks put it right after the kind,
/// where a long command line cut short never reaches it): taken out
/// before it is read. The first such part is the token; any other is
/// left to be read as what it says.
pub(crate) fn parse_signed(params: &[&[u8]]) -> Option<(Osc, Option<String>)> {
    let at = params
        .iter()
        .position(|part| part.starts_with(TOKEN.as_bytes()));
    let Some(at) = at else {
        return parse(params).map(|osc| (osc, None));
    };
    let token = String::from_utf8_lossy(&params[at][TOKEN.len()..]).into_owned();
    let rest: Vec<&[u8]> = params
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != at)
        .map(|(_, part)| *part)
        .collect();
    parse(&rest).map(|osc| (osc, Some(token)))
}

/// What the escape whose parameters are `params` (split at `;`) says,
/// when it is one of these.
pub(crate) fn parse(params: &[&[u8]]) -> Option<Osc> {
    match params {
        [b"133", kind, rest @ ..] => {
            // `cmdline_url=` with the command percent-encoded, or
            // `cmdline=` with it as it is (a `;` in it splits it too).
            let cmdline = rest.iter().enumerate().find_map(|(at, part)| {
                if let Some(url) = part.strip_prefix(b"cmdline_url=") {
                    Some(unescape(url, true))
                } else {
                    let part = String::from_utf8_lossy(part);
                    part.strip_prefix("cmdline=").map(|first| {
                        std::iter::once(first.to_owned())
                            .chain(
                                rest[at + 1..]
                                    .iter()
                                    .map(|p| String::from_utf8_lossy(p).into_owned()),
                            )
                            .collect::<Vec<_>>()
                            .join(";")
                    })
                }
            });
            let cmdline = cmdline.filter(|line| !line.trim().is_empty());
            match kind.first()? {
                b'A' => Some(Osc::Prompt),
                b'C' => Some(Osc::Started(cmdline)),
                b'D' => Some(Osc::Ended(
                    rest.first().and_then(|status| text(status).parse().ok()),
                    cmdline,
                )),
                _ => None,
            }
        }
        // A `;` in the path splits it as any other: put back. A path cut
        // short is another folder, never the one the program is in: not
        // taken.
        [b"7", parts @ ..] if !parts.is_empty() && !may_be_cut(params) => {
            let url = parts
                .iter()
                .map(|part| String::from_utf8_lossy(part))
                .collect::<Vec<_>>()
                .join(";");
            let url = url.trim();
            let rest = url.strip_prefix("file://")?;
            // The host, then the path.
            let path = &rest[rest.find('/')?..];
            Some(Osc::Cwd(PathBuf::from(unescape(path.as_bytes(), false))))
        }
        [b"777", b"notify", title, body @ ..] => {
            let text = told(params, body);
            // Nothing told, nothing posted (as OSC 9's empty text).
            (!text.trim().is_empty()).then(|| {
                let mut title = self::text(title);
                title.truncate(title.floor_char_boundary(MOST_SHOWN));
                let title = Some(title).filter(|title| !title.is_empty());
                Osc::Notify { title, text }
            })
        }
        [b"9", b"4", state, rest @ ..] => {
            // Read whole, then held to 100: 300 is all done, never 0.
            let percent = rest
                .first()
                .and_then(|p| text(p).parse::<u64>().ok())
                .unwrap_or(0)
                .min(100);
            let percent = u8::try_from(percent).unwrap_or(100);
            Some(Osc::Progress(match state.first() {
                Some(b'1') => Some(i3tui_tiles::Progress::Percent(percent)),
                Some(b'2') => Some(i3tui_tiles::Progress::Error(percent)),
                Some(b'3') => Some(i3tui_tiles::Progress::Busy),
                Some(b'4') => Some(i3tui_tiles::Progress::Paused(percent)),
                _ => None,
            }))
        }
        // ConEmu's other OSC 9s are numbered (9;1 … 9;12); iTerm2's is
        // the text itself.
        [b"9", first, ..] if text(first).parse::<u8>().is_ok_and(|n| n <= 12) => None,
        [b"9", body @ ..] if !body.is_empty() => {
            let text = told(params, body);
            (!text.trim().is_empty()).then_some(Osc::Notify { title: None, text })
        }
        _ => None,
    }
}

/// A notice's text, its parts `body` put back together: `…` at its end
/// when the escape `params` may have been cut short, so what is read is
/// never taken for all that was said.
fn told(params: &[&[u8]], body: &[&[u8]]) -> String {
    let mut told = body
        .iter()
        .map(|part| text(part))
        .collect::<Vec<_>>()
        .join(";");
    let whole = told.len();
    told.truncate(told.floor_char_boundary(MOST_SHOWN));
    if told.len() < whole || may_be_cut(params) {
        told.push('…');
    }
    told
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_escape_cut_short_at_the_end_is_left_out() {
        assert_eq!(unescape(b"make%20all%2", true), "make all");
        assert_eq!(unescape(b"a%", true), "a");
        // é is %C3%A9: its first byte alone is no character.
        assert_eq!(unescape(b"caf%C3", true), "caf");
        assert_eq!(unescape(b"caf%C3%A9 %41", true), "café A");
        // A path keeps its `%`, as an OSC 7 hook that never encodes sends it.
        assert_eq!(unescape(b"/tmp/50%", false), "/tmp/50%");
        assert_eq!(unescape(b"/tmp/x%4", false), "/tmp/x%4");
        assert_eq!(unescape(b"/tmp/50%+5x", false), "/tmp/50%+5x");
    }

    fn osc(raw: &str) -> Option<Osc> {
        let parts: Vec<&[u8]> = raw.split(';').map(str::as_bytes).collect();
        parse(&parts)
    }

    #[test]
    fn a_shell_s_marks() {
        assert_eq!(osc("133;A"), Some(Osc::Prompt));
        assert_eq!(osc("133;C"), Some(Osc::Started(None)));
        assert_eq!(osc("133;D;3"), Some(Osc::Ended(Some(3), None)));
        assert_eq!(osc("133;D"), Some(Osc::Ended(None, None)));
        // Not a status: not said, never taken for success.
        for odd in ["133;D;-1", "133;D;abc", "133;D;4294967296"] {
            assert_eq!(osc(odd), Some(Osc::Ended(None, None)), "{odd}");
        }
        assert_eq!(
            osc("133;C;cmdline_url=echo%20a%3Bb%0Als"),
            Some(Osc::Started(Some("echo a;b\nls".to_owned())))
        );
        assert_eq!(
            osc("133;D;1;cmdline_url=make%20test"),
            Some(Osc::Ended(Some(1), Some("make test".to_owned())))
        );
        assert_eq!(osc("133;D;0;cmdline_url="), Some(Osc::Ended(Some(0), None)));
        assert_eq!(
            osc("133;C;cmdline=a; b"),
            Some(Osc::Started(Some("a; b".to_owned())))
        );
    }

    #[test]
    fn a_mark_s_token_is_taken_out_before_it_is_read() {
        let signed = |raw: &str| {
            let parts: Vec<&[u8]> = raw.split(';').map(str::as_bytes).collect();
            parse_signed(&parts)
        };
        assert_eq!(
            signed("133;D;2;cmdline=a; b;imux_token=f00"),
            Some((
                Osc::Ended(Some(2), Some("a; b".to_owned())),
                Some("f00".to_owned())
            ))
        );
        assert_eq!(
            signed("7;file://box/tmp;imux_token=f00"),
            Some((Osc::Cwd(PathBuf::from("/tmp")), Some("f00".to_owned())))
        );
        assert_eq!(signed("133;A"), Some((Osc::Prompt, None)));
        // First, as imux's hooks write it: a command cut short by the
        // escape's limit leaves it whole.
        assert_eq!(
            signed("133;D;imux_token=f00;3;cmdline_url=make%20te"),
            Some((
                Osc::Ended(Some(3), Some("make te".to_owned())),
                Some("f00".to_owned())
            ))
        );
        assert_eq!(
            signed("7;imux_token=f00;file://box/tmp/a%3Bb"),
            Some((Osc::Cwd(PathBuf::from("/tmp/a;b")), Some("f00".to_owned())))
        );
    }

    #[test]
    fn a_folder_as_a_file_url() {
        assert_eq!(
            osc("7;file://box/home/me/My%20Code"),
            Some(Osc::Cwd(PathBuf::from("/home/me/My Code")))
        );
        assert_eq!(osc("7;file:///tmp"), Some(Osc::Cwd(PathBuf::from("/tmp"))));
        assert_eq!(
            osc("7;file://box/tmp/a;b"),
            Some(Osc::Cwd(PathBuf::from("/tmp/a;b"))),
            "a ; in the path kept"
        );
        assert_eq!(
            osc("7;file://box/tmp/a%3Bb%2541"),
            Some(Osc::Cwd(PathBuf::from("/tmp/a;b%41"))),
            "as the hooks encode it"
        );
        assert_eq!(osc("7;http://x/y"), None);
    }

    /// What the terminal's own parser hands over of `raw`, written as a
    /// program writes it: no more than its caps keep.
    fn as_the_terminal_reads(raw: &str) -> Vec<Vec<u8>> {
        #[derive(Default)]
        struct Heard(Vec<Vec<u8>>);
        impl vt100::Callbacks for Heard {
            fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
                self.0 = params.iter().map(|part| part.to_vec()).collect();
            }
        }
        let size = std::num::NonZeroU16::MIN;
        let mut parser = vt100::Parser::new_with_callbacks(size, size, 0, Heard::default());
        parser.process(format!("\x1b]{raw}\x07").as_bytes());
        std::mem::take(&mut parser.callbacks_mut().0)
    }

    /// The terminal's parser keeps sixteen parts of an escape (and
    /// [`MOST_BYTES`]): a folder with more `;`s than that is cut short, and never
    /// taken for the folder; a notice cut short says so.
    #[test]
    fn an_escape_cut_short_by_the_terminal_is_never_taken_whole() {
        let parse_read = |raw: &str| {
            let parts = as_the_terminal_reads(raw);
            let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
            parse(&parts)
        };
        let semis = ";x".repeat(20);
        let parts = as_the_terminal_reads(&format!("7;file://box/tmp/a{semis}"));
        assert_eq!(parts.len(), MOST_PARTS, "the parser's cap");
        assert_eq!(parse_read(&format!("7;file://box/tmp/a{semis}")), None);
        let long = "a".repeat(MOST_BYTES);
        assert_eq!(parse_read(&format!("7;file://box/tmp/{long}")), None);
        // A command line cut inside a character as it is: the part left out.
        let cut = parse(&[b"133", b"C", b"cmdline_url=echo \xe6\x97\xa5\xe6\x97"]);
        assert_eq!(cut, Some(Osc::Started(Some("echo 日".to_owned()))));
        // Under the caps: taken as before.
        assert_eq!(
            parse_read("7;file://box/tmp/a;b"),
            Some(Osc::Cwd(PathBuf::from("/tmp/a;b")))
        );
        assert_eq!(
            parse_read(&format!("9;done{semis}")),
            Some(Osc::Notify {
                title: None,
                text: format!("done{}…", ";x".repeat(14))
            })
        );
        assert_eq!(
            parse_read("9;build done; 3 warnings"),
            Some(Osc::Notify {
                title: None,
                text: "build done;3 warnings".to_owned()
            })
        );
    }

    #[test]
    fn notices_and_progress() {
        assert_eq!(
            osc("9;build done; 3 warnings"),
            Some(Osc::Notify {
                title: None,
                text: "build done;3 warnings".to_owned()
            })
        );
        assert_eq!(
            osc("777;notify;CI;tests passed"),
            Some(Osc::Notify {
                title: Some("CI".to_owned()),
                text: "tests passed".to_owned()
            })
        );
        assert_eq!(osc("777;notify;CI;"), None, "nothing told");
        assert_eq!(osc("777;notify;CI; "), None, "nothing told");
        assert_eq!(osc("9; "), None, "nothing told");
        assert_eq!(
            osc("9;4;1;42"),
            Some(Osc::Progress(Some(i3tui_tiles::Progress::Percent(42))))
        );
        assert_eq!(
            osc("9;4;2;80"),
            Some(Osc::Progress(Some(i3tui_tiles::Progress::Error(80))))
        );
        // Past 100, past a byte too: all done.
        for past in ["9;4;1;150", "9;4;1;300"] {
            assert_eq!(
                osc(past),
                Some(Osc::Progress(Some(i3tui_tiles::Progress::Percent(100)))),
                "{past}"
            );
        }
        assert_eq!(
            osc("9;4;3"),
            Some(Osc::Progress(Some(i3tui_tiles::Progress::Busy)))
        );
        assert_eq!(osc("9;4;0"), Some(Osc::Progress(None)));
        assert_eq!(osc("9;9;C:\\x"), None, "ConEmu's own");
    }
}
