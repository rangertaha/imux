//! Starts services' programs and starts them again when they end: the
//! wait before each start doubles with each end in a row, and a program
//! that ran steadily starts its count afresh. Each runs in a process
//! group of its own, stopped whole: what it started ends with it.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const FIRST_WAIT: Duration = Duration::from_millis(500);
const MOST_WAIT: Duration = Duration::from_secs(60);
const STEADY: Duration = Duration::from_secs(30);

/// A running program's process, as [`Supervisor::stats`] tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Its process id.
    pub pid: u32,
    /// How long since it started.
    pub up: Duration,
    /// How many times it ended in a row before this start.
    pub ends: u32,
}

/// One program kept running.
struct Kept {
    name: String,
    command: Vec<String>,
    /// Added to its environment.
    env: Vec<(String, String)>,
    /// Where its output goes: a file of its own, else nowhere.
    log: Option<std::path::PathBuf>,
    child: Option<Child>,
    started: Instant,
    /// Ends in a row.
    ends: u32,
    /// When it may start next.
    next: Instant,
}

/// The programs a session keeps running. The environment every program
/// is given is the session's, as it is when the program starts (passed
/// to each [`Supervisor::poll`]), never a copy kept here to go stale (a
/// session renamed).
#[derive(Default)]
pub struct Supervisor {
    kept: Vec<Kept>,
}

impl Supervisor {
    /// Keeps program `command` running as service `name`, from the next
    /// [`Supervisor::poll`]: with `env` added to its environment, its
    /// output (stdout and stderr) appended to `log`.
    pub fn add(
        &mut self,
        name: &str,
        command: Vec<String>,
        env: Vec<(String, String)>,
        log: Option<std::path::PathBuf>,
    ) {
        self.remove(name);
        self.kept.push(Kept {
            name: name.to_owned(),
            command,
            env,
            log,
            child: None,
            started: Instant::now(),
            ends: 0,
            next: Instant::now(),
        });
    }

    /// The names of the programs kept.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.kept.iter().map(|kept| kept.name.clone()).collect()
    }

    /// Program `name`'s output goes to `log` from its next start (its
    /// session renamed, the file moved under it).
    pub fn set_log(&mut self, name: &str, log: &std::path::Path) {
        for kept in self.kept.iter_mut().filter(|kept| kept.name == name) {
            kept.log = Some(log.to_path_buf());
        }
    }

    /// Every program ended and started again at the next poll, at once
    /// (no wait counted against it), with the session's environment as it
    /// is then: for a session renamed, whose programs took its old name
    /// (`IMUX`, `IMUX_SESSION`) at their start and would go on calling a
    /// session no longer there, or another of that name.
    pub fn restart_all(&mut self) {
        let now = Instant::now();
        for kept in &mut self.kept {
            if let Some(child) = &mut kept.child {
                let _ = crate::process::stop_group(child);
            }
            kept.child = None;
            kept.ends = 0;
            kept.next = now;
        }
    }

    /// Whether program `name` is running now.
    #[must_use]
    pub fn running(&self, name: &str) -> bool {
        self.kept
            .iter()
            .any(|kept| kept.name == name && kept.child.is_some())
    }

    /// Program `name`'s process as it is now: its id, how long since it
    /// started, and how many times it ended in a row. None while it
    /// waits to start again, or is not kept.
    #[must_use]
    pub fn stats(&self, name: &str) -> Option<Stats> {
        let kept = self.kept.iter().find(|kept| kept.name == name)?;
        Some(Stats {
            pid: kept.child.as_ref()?.id(),
            up: kept.started.elapsed(),
            ends: kept.ends,
        })
    }

    /// Stops keeping program `name`, ending it.
    pub fn remove(&mut self, name: &str) {
        self.kept.retain_mut(|kept| {
            if kept.name != name {
                return true;
            }
            if let Some(child) = &mut kept.child {
                let _ = crate::process::stop_group(child);
            }
            false
        });
    }

    /// Starts what is due, with `env` (the session's, as it is now) added
    /// to each one's environment, and notes what ended: what happened,
    /// said.
    pub fn poll(&mut self, now: Instant, env: &[(String, String)]) -> Vec<String> {
        let mut said = Vec::new();
        for kept in &mut self.kept {
            if let Some(child) = &mut kept.child
                && let Ok(Some(status)) = child.try_wait()
            {
                // What it left running in its group ended with it: a
                // program started again never leaves another behind.
                let _ = crate::process::stop_group(child);
                kept.child = None;
                if kept.started.elapsed() >= STEADY {
                    kept.ends = 0;
                }
                let wait = FIRST_WAIT
                    .saturating_mul(1 << kept.ends.min(16))
                    .min(MOST_WAIT);
                kept.ends += 1;
                kept.next = now + wait;
                said.push(format!(
                    "service {} ended ({status}); started again in {:.1}s",
                    kept.name,
                    wait.as_secs_f32()
                ));
            }
            if kept.child.is_none() && kept.next <= now {
                let Some((program, args)) = kept.command.split_first() else {
                    continue;
                };
                // What an extension says may be anything: its owner's alone.
                // A log it cannot have is said, never output lost unsaid.
                let logged = kept.log.as_ref().map(|log| {
                    crate::dirs::private_file(log, crate::dirs::Private::Append)
                        .and_then(|file| Ok((Stdio::from(file.try_clone()?), Stdio::from(file))))
                        .map_err(|err| format!("{}: {err}", log.display()))
                });
                let (out, err) = match logged {
                    Some(Ok(files)) => files,
                    Some(Err(why)) => {
                        said.push(format!(
                            "service {}: its log is refused ({why}); its output goes nowhere",
                            kept.name
                        ));
                        (Stdio::null(), Stdio::null())
                    }
                    None => (Stdio::null(), Stdio::null()),
                };
                // In a group of its own: stopping it stops all it started.
                let mut command = Command::new(program);
                crate::process::own_group(&mut command);
                let started = command
                    .args(args)
                    .envs(env.iter().map(|(key, value)| (key, value)))
                    .envs(kept.env.iter().map(|(key, value)| (key, value)))
                    .stdin(Stdio::null())
                    .stdout(out)
                    .stderr(err)
                    .spawn();
                match started {
                    Ok(child) => {
                        kept.child = Some(child);
                        kept.started = now;
                    }
                    Err(err) => {
                        kept.ends += 1;
                        kept.next = now + MOST_WAIT;
                        said.push(format!("service {}: {program}: {err}", kept.name));
                    }
                }
            }
        }
        said
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        for kept in &mut self.kept {
            if let Some(child) = &mut kept.child {
                let _ = crate::process::stop_group(child);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_ends_is_started_again_later() {
        let mut supervisor = Supervisor::default();
        supervisor.add("quick", vec!["true".to_owned()], Vec::new(), None);
        let now = Instant::now();
        assert!(supervisor.poll(now, &[]).is_empty(), "started");
        // Its end, however long a busy machine takes to run `true`.
        let mut said = Vec::new();
        for _ in 0..500 {
            std::thread::sleep(Duration::from_millis(10));
            said = supervisor.poll(Instant::now(), &[]);
            if !said.is_empty() {
                break;
            }
        }
        assert!(
            said.first()
                .is_some_and(|line| line.contains("service quick ended")),
            "{said:?}"
        );
        assert!(supervisor.poll(Instant::now(), &[]).is_empty(), "waiting");
        assert_eq!(supervisor.names(), ["quick"]);
    }

    #[test]
    fn restarting_all_starts_each_again_at_once_with_the_environment_then() {
        let mut supervisor = Supervisor::default();
        let command = vec!["sleep".to_owned(), "30".to_owned()];
        supervisor.add("long", command, Vec::new(), None);
        let _ = supervisor.poll(Instant::now(), &[]);
        let pid = |supervisor: &Supervisor| supervisor.kept[0].child.as_ref().map(Child::id);
        let first = pid(&supervisor);
        assert!(first.is_some(), "started");
        supervisor.restart_all();
        assert!(!supervisor.running("long"), "ended");
        let _ = supervisor.poll(
            Instant::now(),
            &[("IMUX_SESSION".to_owned(), "b".to_owned())],
        );
        let again = pid(&supervisor);
        assert!(again.is_some() && again != first, "started again at once");
        supervisor.remove("long");
    }
}
