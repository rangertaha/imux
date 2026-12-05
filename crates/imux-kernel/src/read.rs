//! Reading a pipe, a socket or a terminal one way everywhere: a signal's
//! interruption (`EINTR`, which `Read::read` gives back) is read again,
//! never taken for the end, and the error that did end it is given, not
//! dropped. Clippy refuses `Read::read` outside this module.

use std::io::{self, Read};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Reads `reader` to its end a chunk of at most `size` bytes at a time,
/// each given to `each` (which says whether to go on): `Ok` at the end
/// or when `each` stops it, the error that ended it otherwise.
pub fn each_chunk<R: Read + ?Sized>(
    reader: &mut R,
    size: usize,
    mut each: impl FnMut(&[u8]) -> bool,
) -> io::Result<()> {
    let mut buf = vec![0; size.max(1)];
    loop {
        #[expect(clippy::disallowed_methods, reason = "the one read: EINTR read again")]
        match reader.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                if !each(&buf[..n]) {
                    return Ok(());
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
}

/// A pipe read on a thread of its own as it is written (a full pipe
/// would stop its writer), at most `most` bytes kept: what was read can
/// be had even while the pipe is held open, and one that says too much
/// is an error, not memory spent.
pub struct Drained {
    read: Arc<Mutex<Result<Vec<u8>, String>>>,
    ended: mpsc::Receiver<()>,
}

impl Drained {
    /// `pipe` drained, `most` bytes at most kept.
    #[must_use]
    pub fn new(pipe: Option<Box<dyn Read + Send>>, most: usize) -> Self {
        let read = Arc::new(Mutex::new(Ok(Vec::new())));
        let (done, ended) = mpsc::channel();
        let into = Arc::clone(&read);
        std::thread::spawn(move || {
            if let Some(mut pipe) = pipe {
                let said = each_chunk(&mut pipe, 8192, |chunk| {
                    let Ok(mut read) = into.lock() else {
                        return false;
                    };
                    match &mut *read {
                        Ok(bytes) if bytes.len() + chunk.len() > most => {
                            *read = Err(format!("said more than {most} bytes"));
                            false
                        }
                        Ok(bytes) => {
                            bytes.extend_from_slice(chunk);
                            true
                        }
                        Err(_) => false,
                    }
                });
                if let (Err(err), Ok(mut read)) = (said, into.lock())
                    && read.is_ok()
                {
                    *read = Err(err.to_string());
                }
            }
            let _ = done.send(());
        });
        Self { read, ended }
    }

    /// What was read, once the pipe ends or `wait` has passed; the error
    /// that ended it, or that it said too much.
    pub fn text(self, wait: Duration) -> Result<String, String> {
        let _ = self.ended.recv_timeout(wait);
        let read = self
            .read
            .lock()
            .map_err(|_| "the pipe's reader failed".to_owned())?;
        read.as_ref()
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
            .map_err(Clone::clone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader that is interrupted before each chunk it gives.
    struct Interrupted<'a> {
        chunks: Vec<&'a [u8]>,
        interrupt: bool,
    }

    impl Read for Interrupted<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.interrupt = !self.interrupt;
            if self.interrupt {
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            let Some(chunk) = self.chunks.first().copied() else {
                return Ok(0);
            };
            self.chunks.remove(0);
            buf[..chunk.len()].copy_from_slice(chunk);
            Ok(chunk.len())
        }
    }

    #[test]
    fn an_interrupted_read_is_read_again_not_taken_for_the_end() {
        let mut reader = Interrupted {
            chunks: vec![b"one ", b"two"],
            interrupt: false,
        };
        let mut read = Vec::new();
        let ended = each_chunk(&mut reader, 64, |chunk| {
            read.extend_from_slice(chunk);
            true
        });
        assert!(ended.is_ok());
        assert_eq!(read, b"one two");
    }

    #[test]
    fn a_pipe_that_says_too_much_is_an_error() {
        let drained = Drained::new(Some(Box::new(io::repeat(b'y'))), 1000);
        let said = drained.text(Duration::from_secs(5));
        assert_eq!(said, Err("said more than 1000 bytes".to_owned()));
        let drained = Drained::new(Some(Box::new(&b"enough"[..])), 1000);
        assert_eq!(
            drained.text(Duration::from_secs(5)),
            Ok("enough".to_owned())
        );
    }
}
