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
    Progress(Option<ctm::Progress>),
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_owned()
}

/// `%20` and the like decoded, as a `file://` URL has them.
/// `path` (or a command line) percent-decoded. A command line (`cut`: one a shell sent may
/// reach the terminal's 1024-byte cap) loses an escape or a character
/// cut short at its end; a path keeps a `%` it holds as it is (OSC 7
/// hooks that never encode: `/tmp/50%`).
fn unescape(path: &str, cut: bool) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = path.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        // An escape cut short at the end (the terminal keeps 1024 bytes of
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
                let part = String::from_utf8_lossy(part);
                if let Some(url) = part.strip_prefix("cmdline_url=") {
                    Some(unescape(url, true))
                } else {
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
        // A `;` in the path splits it as any other: put back.
        [b"7", parts @ ..] if !parts.is_empty() => {
            let url = parts
                .iter()
                .map(|part| String::from_utf8_lossy(part))
                .collect::<Vec<_>>()
                .join(";");
            let url = url.trim();
            let rest = url.strip_prefix("file://")?;
            // The host, then the path.
            let path = &rest[rest.find('/')?..];
            Some(Osc::Cwd(PathBuf::from(unescape(path, false))))
        }
        [b"777", b"notify", title, body @ ..] => {
            let text = body
                .iter()
                .map(|part| text(part))
                .collect::<Vec<_>>()
                .join(";");
            // Nothing told, nothing posted (as OSC 9's empty text).
            (!text.trim().is_empty()).then(|| Osc::Notify {
                title: Some(self::text(title)).filter(|title| !title.is_empty()),
                text,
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
                Some(b'1') => Some(ctm::Progress::Percent(percent)),
                Some(b'2') => Some(ctm::Progress::Error(percent)),
                Some(b'3') => Some(ctm::Progress::Busy),
                Some(b'4') => Some(ctm::Progress::Paused(percent)),
                _ => None,
            }))
        }
        // ConEmu's other OSC 9s are numbered (9;1 … 9;12); iTerm2's is
        // the text itself.
        [b"9", first, ..] if text(first).parse::<u8>().is_ok_and(|n| n <= 12) => None,
        [b"9", body @ ..] if !body.is_empty() => {
            let text = body
                .iter()
                .map(|part| text(part))
                .collect::<Vec<_>>()
                .join(";");
            (!text.trim().is_empty()).then_some(Osc::Notify { title: None, text })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_escape_cut_short_at_the_end_is_left_out() {
        assert_eq!(unescape("make%20all%2", true), "make all");
        assert_eq!(unescape("a%", true), "a");
        // é is %C3%A9: its first byte alone is no character.
        assert_eq!(unescape("caf%C3", true), "caf");
        assert_eq!(unescape("caf%C3%A9 %41", true), "café A");
        // A path keeps its `%`, as an OSC 7 hook that never encodes sends it.
        assert_eq!(unescape("/tmp/50%", false), "/tmp/50%");
        assert_eq!(unescape("/tmp/x%4", false), "/tmp/x%4");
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
            Some(Osc::Progress(Some(ctm::Progress::Percent(42))))
        );
        assert_eq!(
            osc("9;4;2;80"),
            Some(Osc::Progress(Some(ctm::Progress::Error(80))))
        );
        // Past 100, past a byte too: all done.
        for past in ["9;4;1;150", "9;4;1;300"] {
            assert_eq!(
                osc(past),
                Some(Osc::Progress(Some(ctm::Progress::Percent(100)))),
                "{past}"
            );
        }
        assert_eq!(osc("9;4;3"), Some(Osc::Progress(Some(ctm::Progress::Busy))));
        assert_eq!(osc("9;4;0"), Some(Osc::Progress(None)));
        assert_eq!(osc("9;9;C:\\x"), None, "ConEmu's own");
    }
}
