//! OpenTofu's state served to it on this machine's loopback, from imux's
//! encrypted database: its `http` backend. The state is on the disk only
//! encrypted, and only who has the run's password is answered.
//!
//! It locks nothing: one `imux cloud` runs at a time ([`crate::cli`]).

use std::io::{BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use rand::RngExt as _;
use zeroize::Zeroizing;

use crate::kept::Records;

/// The user name asked for beside the password.
const USER: &str = "imux";
/// The most a request's head line may be, and how many lines it has.
const MOST_LINE: usize = 8 << 10;
const MOST_LINES: usize = 64;
/// The most a state may be: thousands of relays.
const MOST_STATE: u64 = 64 << 20;
/// How long one asking may take to say what.
const PATIENCE: Duration = Duration::from_secs(20);

/// The state, served until this is dropped.
#[derive(Debug)]
pub struct Served {
    address: String,
    password: Zeroizing<String>,
    done: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Served {
    /// `records`' state, served.
    pub fn start(records: Records) -> Result<Self, String> {
        let said = |err: std::io::Error| format!("the state's address: {err}");
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(said)?;
        let address = listener.local_addr().map_err(said)?.to_string();
        let secret: [u8; 32] = rand::rng().random();
        let password =
            Zeroizing::new(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret));
        let done = Arc::new(AtomicBool::new(false));
        let wanted = Zeroizing::new(format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD
                .encode(format!("{USER}:{}", password.as_str()))
        ));
        let ended = Arc::clone(&done);
        let thread = std::thread::Builder::new()
            .name("imux-cloud-state".to_owned())
            .spawn(move || {
                for stream in listener.incoming() {
                    if ended.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Ok(stream) = stream {
                        // One at a time, as OpenTofu asks. One that goes
                        // wrong is OpenTofu's to report.
                        let _ = answer(&stream, &wanted, &records);
                    }
                }
            })
            .map_err(said)?;
        Ok(Self {
            address,
            password,
            done,
            thread: Some(thread),
        })
    }

    /// What OpenTofu finds it by, in its environment.
    #[must_use]
    pub fn environment(&self) -> [(&'static str, String); 3] {
        [
            ("TF_HTTP_ADDRESS", format!("http://{}/state", self.address)),
            ("TF_HTTP_USERNAME", USER.to_owned()),
            ("TF_HTTP_PASSWORD", self.password.to_string()),
        ]
    }
}

impl Drop for Served {
    /// Its thread waited for: it has the database, and one closed as the
    /// program ends uses what `SQLCipher` frees then, and crashes.
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        // Woken, it sees that it is done. Not woken, it is not waited for.
        if TcpStream::connect(&self.address).is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

/// What a request's head says: its method, whether it may ask, and how
/// long its body is, when it says.
fn head(input: &mut impl std::io::BufRead, wanted: &str) -> Option<(String, bool, Option<u64>)> {
    let mut line = Vec::new();
    let mut method = None;
    let (mut allowed, mut length) = (false, None);
    for _ in 0..MOST_LINES {
        if imux_kernel::read::line(input, &mut line, MOST_LINE).ok()? != Some(true) {
            return None;
        }
        let text = std::str::from_utf8(&line).ok()?.trim_end();
        if method.is_none() {
            method = Some(text.split(' ').next()?.to_owned());
        } else if text.is_empty() {
            return Some((method?, allowed, length));
        } else if let Some((name, value)) = text.split_once(':') {
            let value = value.trim();
            if name.eq_ignore_ascii_case("authorization") {
                allowed = value == wanted;
            } else if name.eq_ignore_ascii_case("content-length") {
                length = Some(value.parse().ok()?);
            }
        }
    }
    None
}

fn answer(stream: &TcpStream, wanted: &str, records: &Records) -> std::io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let mut input = BufReader::new(stream);
    let (status, body) = match head(&mut input, wanted) {
        None => ("400 Bad Request", String::new()),
        Some((_, false, _)) => ("401 Unauthorized", String::new()),
        Some((method, true, length)) => match method.as_str() {
            "GET" => match records.state() {
                Ok(Some(state)) => ("200 OK", state),
                Ok(None) => ("404 Not Found", String::new()),
                Err(why) => ("500 Internal Server Error", why),
            },
            "POST" if length.is_some_and(|length| length > MOST_STATE) => {
                ("413 Content Too Large", String::new())
            }
            // Without its length, nothing says it came whole.
            "POST" if length.is_none() => ("411 Length Required", String::new()),
            "POST" => {
                let length = length.unwrap_or_default();
                let mut state = String::new();
                input.take(length).read_to_string(&mut state)?;
                // Cut short, it is not kept over a whole one.
                if state.len() as u64 == length {
                    kept(records.keep_state(Some(&state)))
                } else {
                    ("400 Bad Request", String::new())
                }
            }
            "DELETE" => kept(records.keep_state(None)),
            _ => ("405 Method Not Allowed", String::new()),
        },
    };
    let mut out = stream;
    write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    out.flush()
}

fn kept(done: Result<(), String>) -> (&'static str, String) {
    match done {
        Ok(()) => ("200 OK", String::new()),
        Err(why) => ("500 Internal Server Error", why),
    }
}
