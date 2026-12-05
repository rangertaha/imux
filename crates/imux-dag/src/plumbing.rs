//! A plan's pipes, connected: each source stream read by an `imux stream`
//! program, copied (filtered to the lines holding `match`, if set) to its
//! target: a task's input or channel (written by `imux stream --send`),
//! this program's stdout, or a file. Several pipes into one target share
//! its writer; when the last of them ends, a target's input given `eof`
//! is sent Ctrl+D, and the writer closed.

use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use imux_dag::{End, Pipe};

/// Where a pipe writes, shared by the pipes into it.
struct Target {
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    /// The pipes into it still running.
    feeding: AtomicUsize,
    /// It is a task's input: Ctrl+D ends it when a pipe into it says
    /// `eof`.
    input: bool,
    eof: std::sync::atomic::AtomicBool,
}

impl Target {
    fn write(&self, bytes: &[u8]) -> bool {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        match writer.as_mut() {
            Some(writer) => writer
                .write_all(bytes)
                .and_then(|()| writer.flush())
                .is_ok(),
            None => false,
        }
    }

    /// One pipe into it ended: the last closes it.
    fn ended(&self) {
        if self.feeding.fetch_sub(1, Ordering::AcqRel) == 1 {
            if self.input && self.eof.load(Ordering::Acquire) {
                self.write(b"\x04");
            }
            self.writer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
        }
    }
}

/// The programs and threads carrying a group's pipes.
#[derive(Default)]
pub(crate) struct Plumbing {
    children: Vec<Child>,
    /// The threads copying, one a pipe.
    copies: Vec<std::thread::JoinHandle<()>>,
}

impl Drop for Plumbing {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Plumbing {
    /// Waits for what the pipes carry to arrive (their sources end with
    /// their tasks), at most `wait`; then lets the writers finish.
    pub(crate) fn finish(&mut self, wait: std::time::Duration) {
        let since = std::time::Instant::now();
        for copy in std::mem::take(&mut self.copies) {
            while !copy.is_finished() && since.elapsed() < wait {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if copy.is_finished() {
                let _ = copy.join();
            }
        }
        for child in &mut self.children {
            while since.elapsed() < wait {
                if let Ok(Some(_)) = child.try_wait() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }

    /// `imux stream` on `target`'s pane `pane`, stream `name`.
    fn stream(imux: &Path, target: Option<&str>, pane: u32, name: &str, send: bool) -> Command {
        let mut command = Command::new(imux);
        command.arg("stream");
        if send {
            command.arg("--send");
        }
        if let Some(target) = target {
            command.args(["-t", target]);
        }
        command.args(["-p", &pane.to_string(), name]);
        command
    }

    /// Opens target `to` (the task's pane and stream in `end`, for a
    /// task's): its writer.
    fn open(
        &mut self,
        imux: &Path,
        target: Option<&str>,
        to: &End,
        end: Option<&(u32, String)>,
    ) -> Result<Target, String> {
        let (writer, input): (Box<dyn Write + Send>, bool) = match (to, end) {
            (End::Print, _) => (Box::new(std::io::stdout()), false),
            (End::File(path), _) => (
                Box::new(
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "a file the plan names, the person's, its mode theirs: not private"
                    )]
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(PathBuf::from(path))
                        .map_err(|err| format!("{path}: {err}"))?,
                ),
                false,
            ),
            (End::Task { .. }, Some((pane, stream))) => {
                let mut child = Self::stream(imux, target, *pane, stream, true)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .spawn()
                    .map_err(|err| format!("{}: {err}", imux.display()))?;
                let stdin = child.stdin.take().ok_or("no way into the pipe")?;
                self.children.push(child);
                (Box::new(stdin), stream == "input")
            }
            (End::Task { task, .. }, None) => return Err(format!("task {task} has no pane")),
        };
        Ok(Target {
            writer: Mutex::new(Some(writer)),
            feeding: AtomicUsize::new(0),
            input,
            eof: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Connects `pipes`, their tasks in `panes`: readers on every source,
    /// writers on every target. A pipe whose task has no pane is left out.
    pub(crate) fn connect(
        &mut self,
        imux: &Path,
        target: Option<&str>,
        pipes: &[Pipe],
        panes: &HashMap<String, u32>,
    ) -> Result<(), String> {
        let mut targets: HashMap<End, Arc<Target>> = HashMap::new();
        let mut plumbed = Vec::new();
        for pipe in pipes {
            let End::Task { task, stream } = &pipe.from else {
                continue;
            };
            let Some(&source) = panes.get(task) else {
                continue;
            };
            let target_end = match &pipe.to {
                End::Task { task, stream } => match panes.get(task) {
                    Some(&pane) => Some((pane, stream.clone())),
                    None => continue,
                },
                _ => None,
            };
            let sink = if let Some(sink) = targets.get(&pipe.to) {
                Arc::clone(sink)
            } else {
                let sink = Arc::new(self.open(imux, target, &pipe.to, target_end.as_ref())?);
                targets.insert(pipe.to.clone(), Arc::clone(&sink));
                sink
            };
            sink.feeding.fetch_add(1, Ordering::AcqRel);
            if pipe.eof {
                sink.eof.store(true, Ordering::Release);
            }
            plumbed.push((source, stream.clone(), pipe.clone(), sink));
        }
        for (source, stream, pipe, sink) in plumbed {
            let mut reader = Self::stream(imux, target, source, &stream, false)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|err| format!("{}: {err}", imux.display()))?;
            let out = reader.stdout.take().ok_or("no way out of the pipe")?;
            self.children.push(reader);
            let filter = pipe.filter.clone();
            self.copies.push(std::thread::spawn(move || {
                copy(out, &sink, filter.as_deref());
            }));
        }
        Ok(())
    }
}

/// Copies `from` to `to`, only lines holding `filter` when set; then
/// tells `to` this pipe ended (the last may end the target's input).
fn copy(from: impl Read, to: &Target, filter: Option<&str>) {
    if let Some(filter) = filter {
        let mut lines = BufReader::new(from);
        let mut line = Vec::new();
        loop {
            // A line past its most is matched in pieces: never all of
            // a line with no end held.
            match imux_kernel::read::line(&mut lines, &mut line, imux_kernel::read::MOST_LINE) {
                Ok(None) | Err(_) => break,
                Ok(Some(_)) => {
                    let text = String::from_utf8_lossy(&line);
                    if text.contains(filter) && !to.write(&line) {
                        break;
                    }
                }
            }
        }
    } else {
        let mut from = from;
        if let Err(err) =
            imux_kernel::read::each_chunk(&mut from, 16 * 1024, |chunk| to.write(chunk))
        {
            eprintln!("imux-dag: a pipe's reading: {err}");
        }
    }
    to.ended();
}
