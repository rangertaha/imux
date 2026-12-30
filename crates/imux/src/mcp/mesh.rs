//! The mesh, for an agent: where this node stands (`mesh_status`),
//! joining a network with its addresses and secrets and leaving it
//! (`mesh_join`, `mesh_leave`: the mesh's `mesh.join` and `mesh.leave`,
//! an admin's; a secret given is written to a file of its own, mode 0600,
//! and no answer repeats it), a method called on another node
//! (`mesh_call`) and a command run there (`mesh_run`, as `imux mesh run`
//! runs it: its output and exit code).

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::proto::Control;

/// Calls the session's mesh method `method` with `params`.
fn mesh(dir: &Path, args: &Value, method: &str, params: Value) -> Result<Value, String> {
    super::control(
        dir,
        args,
        Control::Call {
            method: method.to_owned(),
            params,
        },
    )
    .map_err(|why| {
        // This session's own method missing, not one another node's
        // answer names (`mesh.call` passes theirs on as it is).
        if why.contains(&format!("no service provides {method}"))
            || why.contains(&format!("no method {method}"))
        {
            format!("{why}: the mesh is not running here (start_service mesh)")
        } else {
            why
        }
    })
}

/// `spec` as `NODE:PATH`, when it names a node: as `imux mesh cp` reads
/// it (a name before the first `:`, no `/` or `\` in it, not `.` or `~`
/// first, a path after it; on Windows a lone letter is a drive).
fn node_path(spec: &str) -> Option<(&str, &str)> {
    let (node, path) = spec.split_once(':')?;
    let drive = cfg!(windows) && node.len() == 1 && node.bytes().all(|b| b.is_ascii_alphabetic());
    let named = !node.is_empty()
        && !drive
        && !node.contains(['/', '\\'])
        && !node.starts_with(['.', '~'])
        && !path.is_empty();
    named.then_some((node, path))
}

/// `node`, a peer of this node's (by its name or ID): one mistyped is
/// refused here, never answered as a forward or copy under way.
fn known_node(dir: &Path, args: &Value, node: &str) -> Result<(), String> {
    let peers = mesh(dir, args, "mesh.peers", json!({}))?;
    let known = peers["peers"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|peer| peer["peer"] == node || peer["id"] == node);
    if known {
        Ok(())
    } else {
        Err(format!(
            "{node}: no peer of that name here (mesh_status lists them)"
        ))
    }
}

/// `mesh_status`: this node, its peers and its configuration (the files
/// its secrets are kept in named, never the secrets).
pub(super) fn status(dir: &Path, args: &Value) -> Result<String, String> {
    let peers = mesh(dir, args, "mesh.peers", json!({}))?;
    let config = mesh(dir, args, "mesh.config", json!({})).unwrap_or(Value::Null);
    Ok(json!({ "node": peers, "config": config["config"], "kept_in": config["kept"] }).to_string())
}

/// `mesh_join`: the arguments as `mesh.join` takes them.
pub(super) fn join(dir: &Path, args: &Value) -> Result<String, String> {
    let mut params = args.clone();
    if let Some(params) = params.as_object_mut() {
        params.remove("session");
    }
    Ok(mesh(dir, args, "mesh.join", params)?.to_string())
}

/// `mesh_leave {forget_peers?}`.
pub(super) fn leave(dir: &Path, args: &Value) -> Result<String, String> {
    let forget = imux_kernel::params::flag(args, "forget_peers")?;
    Ok(mesh(dir, args, "mesh.leave", json!({ "forget_peers": forget }))?.to_string())
}

/// `mesh_call {node, method, params?}`.
pub(super) fn call(dir: &Path, args: &Value) -> Result<String, String> {
    let node = imux_kernel::params::text(args, "node")?.ok_or("node: a peer's name")?;
    let method = imux_kernel::params::text(args, "method")?.ok_or("method: its name")?;
    let params = args.get("params").cloned().unwrap_or_else(|| json!({}));
    let answer = mesh(
        dir,
        args,
        "mesh.call",
        json!({ "node": node, "method": method, "params": params }),
    )?;
    Ok(answer.to_string())
}

/// `mesh_run {node, command, timeout_ms?, max_lines?}`: `imux mesh run
/// NODE -- sh -c COMMAND` through the session's node; its output, its
/// errors and its exit code.
pub(super) fn run(dir: &Path, args: &Value) -> Result<String, String> {
    use imux_kernel::params;
    let node = params::text(args, "node")?.ok_or("node: a peer's name")?;
    if node.starts_with('-') {
        return Err(format!("{node:?} is no node's name"));
    }
    let command = params::text(args, "command")?.ok_or("command: the shell command line")?;
    let timeout = Duration::from_millis(params::count(args, "timeout_ms")?.unwrap_or(120_000))
        .min(super::LONGEST);
    let most = params::count(args, "max_lines")?.map_or(200, super::saturate);
    let session = super::socket(dir, args)?
        .file_stem()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .ok_or("no session")?;
    let imux = imux_kernel::process::program_path()?;
    let mut child = Command::new(imux)
        .args([
            "mesh",
            &format!("--target={session}"),
            "run",
            &node,
            "--",
            "sh",
            "-c",
            &command,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("imux mesh run: {err}"))?;
    // Read as it comes, so a long output never fills its pipe and stops
    // the command; its last [`TAIL`] bytes kept, never all of it (`yes`
    // for minutes), what came before counted and said.
    let reader = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        pipe.map(|mut pipe| {
            std::thread::spawn(move || {
                let (bytes, dropped) = tail_of(&mut pipe, TAIL);
                // Bytes: one not UTF-8 loses only itself, not the rest.
                let text = super::shape::plain(&String::from_utf8_lossy(&bytes));
                if dropped == 0 {
                    return text;
                }
                // Its first line, cut in the middle, left out.
                let rest = text.split_once('\n').map_or("", |(_, rest)| rest);
                format!("[{dropped} earlier bytes cut]\n{rest}")
            })
        })
    };
    let out = reader(
        child
            .stdout
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>),
    );
    let err = reader(
        child
            .stderr
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>),
    );
    let since = Instant::now();
    let status = wait(&mut child, timeout)?;
    let drain = |reading: Option<std::thread::JoinHandle<String>>| {
        let text = reading
            .and_then(|reading| reading.join().ok())
            .unwrap_or_default();
        super::shape::lines(&text, most)
    };
    let output = drain(out);
    let errors = drain(err);
    let mut answer = json!({
        "node": node,
        "command": command,
        "done": status.is_some(),
        "exit_code": status.and_then(|status| status.code()),
        "duration_ms": u64::try_from(since.elapsed().as_millis()).unwrap_or(0),
        "output": output,
    });
    if !errors.is_empty() {
        answer["errors"] = json!(errors);
    }
    if status.is_none() {
        answer["note"] = json!(format!("stopped after {}ms", timeout.as_millis()));
    }
    Ok(answer.to_string())
}

/// `mesh_transfers`: the transfers peers have going on this node.
pub(super) fn transfers(dir: &Path, args: &Value) -> Result<String, String> {
    Ok(mesh(dir, args, "mesh.transfers", json!({}))?.to_string())
}

/// `mesh_forward {to, port?, bind?, reverse?}`: `imux forward` in a
/// pane of its own, through the mesh's `:forward`: the pane, which
/// `close_pane` stops.
pub(super) fn forward(dir: &Path, args: &Value) -> Result<String, String> {
    use imux_kernel::params;
    let to = params::text(args, "to")?.ok_or("to: NODE:PORT or NODE:HOST:PORT")?;
    let reverse = params::flag(args, "reverse")?;
    let port = params::count(args, "port")?;
    let bind = params::text(args, "bind")?;
    // What `imux forward` refuses, refused here: the pane it runs in
    // would otherwise be answered as a forward listening.
    if reverse && bind.is_some() {
        return Err(
            "bind is where to listen here; with reverse the node listens, where `to` says"
                .to_owned(),
        );
    }
    if port.is_some_and(|port| port == 0 || port > u64::from(u16::MAX)) {
        return Err("port: 1 to 65535".to_owned());
    }
    let (node, service) = to
        .split_once(':')
        .filter(|(node, service)| !node.is_empty() && !service.is_empty())
        .ok_or("to: NODE:PORT or NODE:HOST:PORT")?;
    if port.is_none() && service.starts_with("unix:") {
        return Err("a socket there: say the port here (port)".to_owned());
    }
    known_node(dir, args, node)?;
    let mut words = Vec::new();
    if reverse {
        words.push("-R".to_owned());
    }
    words.push(to);
    if let Some(port) = port {
        words.push(port.to_string());
    }
    if let Some(bind) = bind {
        words.extend(["--bind".to_owned(), bind]);
    }
    Ok(mesh(dir, args, "command.forward", json!({ "args": words }))?.to_string())
}

/// `mesh_proxy {port?, via?}`: `imux mesh proxy` in a pane of its own.
pub(super) fn proxy(dir: &Path, args: &Value) -> Result<String, String> {
    use imux_kernel::params;
    let mut words = Vec::new();
    if let Some(port) = params::count(args, "port")? {
        if port == 0 || port > u64::from(u16::MAX) {
            return Err("port: 1 to 65535".to_owned());
        }
        words.push(port.to_string());
    }
    if let Some(via) = params::text(args, "via")? {
        known_node(dir, args, &via)?;
        words.extend(["--via".to_owned(), via]);
    }
    Ok(mesh(dir, args, "command.proxy", json!({ "args": words }))?.to_string())
}

/// `mesh_copy {from, to, force?, also?, timeout_ms?}`: `imux mesh cp`
/// through the session's node, a path here from `/`: what it copied, or
/// why not.
pub(super) fn copy(dir: &Path, args: &Value) -> Result<String, String> {
    use imux_kernel::params;
    let from = params::text(args, "from")?.ok_or("from: a path here, or NODE:PATH")?;
    let to = params::text(args, "to")?.ok_or("to: a path here, or NODE:PATH")?;
    // Read as `imux mesh cp` reads them: what names no node is a path
    // here, which must start at /, never the MCP server's own folder.
    for spec in [&from, &to] {
        if node_path(spec).is_none() && !Path::new(spec).is_absolute() {
            return Err(format!("{spec}: a path here from /, or NODE:PATH"));
        }
    }
    if node_path(&from).is_some() == node_path(&to).is_some() {
        return Err("one side here, one NODE:PATH".to_owned());
    }
    if let Some((node, _)) = node_path(&from).or_else(|| node_path(&to)) {
        known_node(dir, args, node)?;
    }
    let timeout = Duration::from_millis(params::count(args, "timeout_ms")?.unwrap_or(600_000))
        .min(LONGEST_COPY);
    let session = super::socket(dir, args)?
        .file_stem()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .ok_or("no session")?;
    let mut words = vec![
        "mesh".to_owned(),
        format!("--target={session}"),
        "cp".to_owned(),
    ];
    if params::flag(args, "force")? {
        words.push("--force".to_owned());
    }
    for node in params::words(args, "also")? {
        known_node(dir, args, &node)?;
        words.extend(["--from".to_owned(), node]);
    }
    words.extend([from, to]);
    let imux = imux_kernel::process::program_path()?;
    let mut child = Command::new(imux)
        .args(&words)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("imux mesh cp: {err}"))?;
    let errors = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let (bytes, _) = tail_of(&mut pipe, TAIL);
            super::shape::plain(&String::from_utf8_lossy(&bytes))
        })
    });
    let status = wait(&mut child, timeout)?;
    let said = errors
        .and_then(|reading| reading.join().ok())
        .unwrap_or_default();
    let said: Vec<&str> = said
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let mut answer = json!({
        "done": status.is_some_and(|status| status.success()),
        "said": said,
    });
    if status.is_none() {
        answer["note"] = json!(format!("stopped after {}ms", timeout.as_millis()));
    }
    Ok(answer.to_string())
}

/// Waits for `child` (an `imux mesh run`) to end: its status, none if it
/// took longer than `timeout`. Cancelled or too long, it is ended as
/// `imux mesh run` ends on a signal, its pane there closed, not left
/// running.
fn wait(
    child: &mut std::process::Child,
    timeout: Duration,
) -> Result<Option<std::process::ExitStatus>, String> {
    let since = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|err| err.to_string())? {
            return Ok(Some(status));
        }
        if super::cancelled() {
            stop(child, "INT");
            return Err(super::CANCELLED.to_owned());
        }
        if since.elapsed() >= timeout {
            stop(child, "TERM");
            return Ok(None);
        }
        std::thread::sleep(super::POLL);
    }
}

/// The longest a copy may be asked to take: a big folder over a slow link
/// is more than a wait on a pane.
const LONGEST_COPY: Duration = Duration::from_secs(3600);

/// How long `imux mesh run`, sent a signal, is given to close its pane
/// on the node before it is killed.
const STOP_WAIT: Duration = Duration::from_secs(3);

/// Ends `child` (an `imux mesh run`) with signal `signal` (`INT`,
/// `TERM`): it closes the pane its command runs in on the node and
/// ends; killed if it has not within [`STOP_WAIT`] (its command there
/// then left as it is).
fn stop(child: &mut std::process::Child, signal: &str) {
    let signalled = Command::new("kill")
        .args(["-s", signal, &child.id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    let since = Instant::now();
    while signalled && since.elapsed() < STOP_WAIT {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The most of a command's output (and of its errors) a run keeps while
/// it reads: far more than an answer gives, its last lines.
const TAIL: usize = 4 << 20;

/// What `pipe` gives to its end, its last `most` bytes, and how many came
/// before them.
fn tail_of(pipe: &mut impl std::io::Read, most: usize) -> (Vec<u8>, u64) {
    let mut kept = Vec::new();
    let mut dropped = 0u64;
    let mut cut = |kept: &mut Vec<u8>, over: usize| {
        let cut = kept.len() - over;
        kept.drain(..cut);
        dropped += cut as u64;
    };
    let _ = imux_kernel::read::each_chunk(pipe, 64 * 1024, |chunk| {
        kept.extend_from_slice(chunk);
        // The front let go of in one move once twice the most is held.
        if kept.len() > 2 * most {
            cut(&mut kept, most);
        }
        true
    });
    if kept.len() > most {
        cut(&mut kept, most);
    }
    (kept, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_and_a_forward_are_refused_as_imux_refuses_them_before_anything_runs() {
        let dir = Path::new("/nonexistent");
        // Node to node, or a path here not from /: never a file named
        // `web2:` in the server's folder.
        for (from, to) in [
            ("web1:/srv/app.log", "web2:"),
            ("web1:/srv/app.log", "out/logs:today"),
            ("./a:b", "web1:/tmp/b"),
            ("web1:/a", "web2:/b"),
        ] {
            let refused = copy(dir, &json!({ "from": from, "to": to }));
            assert!(refused.is_err(), "{from} -> {to}: {refused:?}");
        }
        for args in [
            json!({ "to": "db1:5432", "reverse": true, "bind": "0.0.0.0" }),
            json!({ "to": "db1:unix:/run/x.sock" }),
            json!({ "to": "db1:5432", "port": 70_000 }),
            json!({ "to": "db1" }),
        ] {
            assert!(forward(dir, &args).is_err(), "{args}");
        }
        assert_eq!(node_path("web1:/srv/x"), Some(("web1", "/srv/x")));
        assert_eq!(node_path("~/x:y"), None);
    }

    #[test]
    fn a_long_output_keeps_its_end_and_counts_the_rest() {
        let mut long = std::io::Cursor::new(b"0123456789".repeat(10_000));
        let (kept, dropped) = tail_of(&mut long, 25);
        assert_eq!(
            (kept.as_slice(), dropped),
            (&b"56789012345678901234567890123456789"[10..], 99_975)
        );
        let mut short = std::io::Cursor::new(b"ok\n".to_vec());
        assert_eq!(tail_of(&mut short, 25), (b"ok\n".to_vec(), 0));
    }

    /// A program that ends on SIGINT as `imux mesh run` does, its trap
    /// set: one signalled before it is would die of the signal.
    #[cfg(unix)]
    fn trapping() -> std::process::Child {
        let Ok(mut child) = Command::new("sh")
            .args([
                "-c",
                "trap 'exit 130' INT; echo set; while :; do sleep 0.05; done",
            ])
            .stdout(std::process::Stdio::piped())
            .spawn()
        else {
            panic!("sh starts");
        };
        let mut said = [0; 4];
        let read = child
            .stdout
            .take()
            .map(|mut out| std::io::Read::read_exact(&mut out, &mut said));
        assert!(matches!(read, Some(Ok(()))) && said == *b"set\n");
        child
    }

    // A signal (INT) and the exit it asks for: Unix's.
    #[cfg(unix)]
    #[test]
    fn a_run_stopped_is_signalled_first_and_ends_as_it_asks() {
        // It ends of the signal, in time, not killed.
        let mut child = trapping();
        let since = Instant::now();
        stop(&mut child, "INT");
        let status = child.wait().ok().and_then(|status| status.code());
        assert_eq!(status, Some(130));
        assert!(since.elapsed() < STOP_WAIT);
    }

    // A signal (INT) and the exit it asks for: Unix's.
    #[cfg(unix)]
    #[test]
    fn a_cancelled_run_ends_at_once_signalled_and_is_not_answered() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let mut child = trapping();
        let flag = Arc::new(AtomicBool::new(false));
        super::super::CANCEL.with(|cancel| *cancel.borrow_mut() = Some(Arc::clone(&flag)));
        let cancel = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            flag.store(true, Ordering::Release);
        });
        let since = Instant::now();
        let waited = wait(&mut child, Duration::from_secs(30));
        let _ = cancel.join();
        super::super::CANCEL.with(|cancel| *cancel.borrow_mut() = None);
        assert_eq!(waited, Err(super::super::CANCELLED.to_owned()));
        assert!(since.elapsed() < Duration::from_secs(5));
        assert_eq!(
            child.wait().ok().and_then(|status| status.code()),
            Some(130)
        );
    }
}
