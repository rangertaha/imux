//! End to end: the search extension in a session, finding what panes
//! show (hashed words: no model, offline), and forgetting what is gone.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

fn imux_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_imux-search")).with_file_name("imux")
}

struct Session {
    dir: PathBuf,
}

impl Session {
    fn imux(&self, args: &[&str]) -> std::process::Output {
        Command::new(imux_bin())
            .args(args)
            .env("IMUX_DIR", self.dir.join("run"))
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("IMUX_KEYCHAIN_DIR", self.dir.join("state").join("keychain"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION")
            .output()
            .unwrap()
    }

    fn call(&self, method: &str, params: &str) -> Result<serde_json::Value, String> {
        let out = self.imux(&["call", "-t", "search", method, params]);
        if out.status.success() {
            Ok(serde_json::from_slice(&out.stdout).unwrap())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// Calls `method` until `done` holds of its answer, for up to twenty
    /// seconds.
    fn until(
        &self,
        method: &str,
        params: &str,
        done: impl Fn(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        let mut last = Err(String::new());
        for _ in 0..200 {
            last = self.call(method, params);
            if let Ok(answer) = &last
                && done(answer)
            {
                return answer.clone();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("{method} {params}: {last:?}");
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.imux(&["kill", "-t", "search"]);
        kill_left(&self.dir);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Every process started with folder `dir`'s `IMUX_DIR` (a session's
/// server whose `imux kill` failed, the programs in its panes), killed:
/// never a server left running over a folder deleted.
fn kill_left(dir: &std::path::Path) {
    let mark = format!("IMUX_DIR={}", dir.join("run").display());
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|pid| pid.parse::<u32>().ok())
        else {
            continue;
        };
        let started_here = std::fs::read(entry.path().join("environ"))
            .is_ok_and(|environ| environ.split(|b| *b == 0).any(|var| var == mark.as_bytes()));
        if started_here && pid != std::process::id() {
            let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
        }
    }
}

#[test]
fn panes_are_found_by_what_they_show() {
    let dir = std::env::temp_dir().join(format!("imux-search-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux/extensions")).unwrap();
    std::fs::write(
        dir.join("config/imux/extensions/search.toml"),
        format!(
            "command = [{}, \"--model\", \"hash\"]\nrole = \"operator\"\n",
            serde_json::Value::from(env!("CARGO_BIN_EXE_imux-search"))
        ),
    )
    .unwrap();
    let session = Session { dir };
    assert!(
        session
            .imux(&["new", "-s", "search", "-d", "--", "sh"])
            .status
            .success()
    );
    let open = |script: &str| {
        let out = session.imux(&["open", "-t", "search", "--", "sh", "-c", script]);
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u64>()
            .unwrap()
    };
    let db = open("echo 'FATAL: connection to postgres refused on port 5432'; sleep 60");
    // Its scrollback written, then the alternate screen taken (as vim
    // takes it) once a line is typed.
    let editor = open(
        "echo 'zebra crossing checksum mismatch'; read go; printf '\\033[?1049h'; echo 'inside the editor'; sleep 60",
    );
    let web = open("echo 'GET /index.html 200 OK'; echo 'GET /api/users 200 OK'; sleep 60");
    session.until("search.status", "{}", |status| status["model"] == "hash");

    let hits = session.until(
        "search.semantic",
        r#"{"text":"postgres refused connection","limit":1}"#,
        |hits| hits.as_array().is_some_and(|hits| !hits.is_empty()),
    );
    assert_eq!(hits[0]["pane"], db, "{hits}");
    assert!(
        hits[0]["lines"][0].as_str().unwrap().contains("FATAL"),
        "{hits}"
    );
    let hits = session
        .call("search.semantic", r#"{"text":"GET users api","limit":1}"#)
        .unwrap();
    assert_eq!(hits[0]["pane"], web, "{hits}");

    // On the alternate screen, the scrollback is still found.
    session.until(
        "search.semantic",
        r#"{"text":"zebra crossing checksum","limit":1}"#,
        |hits| hits[0]["pane"] == editor,
    );
    session
        .call(
            "pane.type",
            &format!("{{\"pane\":{editor},\"text\":\"go\\n\"}}"),
        )
        .unwrap();
    session.until(
        "search.semantic",
        r#"{"text":"inside the editor","limit":1}"#,
        |hits| hits[0]["pane"] == editor,
    );
    let hits = session
        .call(
            "search.semantic",
            r#"{"text":"zebra crossing checksum","limit":1}"#,
        )
        .unwrap();
    assert_eq!(hits[0]["pane"], editor, "the scrollback dropped: {hits}");

    a_cleared_scrollback_is_never_found(&session, &open);

    // Closed, its pane's chunks are gone: never found again.
    session
        .call("pane.close", &format!("{{\"pane\":{db}}}"))
        .unwrap();
    session.until(
        "search.semantic",
        r#"{"text":"postgres refused connection"}"#,
        |hits| {
            hits.as_array()
                .is_some_and(|hits| hits.iter().all(|hit| hit["pane"] != db))
        },
    );
}

/// A pane's scrollback cleared (`clear` writes nothing): what was in it
/// is never found again.
fn a_cleared_scrollback_is_never_found(session: &Session, open: &impl Fn(&str) -> u64) {
    let cleared = open(
        "echo 'walrus ledger overflow'; i=0; while [ $i -lt 200 ]; do echo; i=$((i+1)); done; echo 'heron quarry'; sleep 60",
    );
    // All of it written first, so nothing it writes after reads it again.
    session.until(
        "search.semantic",
        r#"{"text":"heron quarry","limit":1}"#,
        |hits| hits[0]["pane"] == cleared,
    );
    let hits = session
        .call(
            "search.semantic",
            r#"{"text":"walrus ledger overflow","limit":1}"#,
        )
        .unwrap();
    assert_eq!(hits[0]["pane"], cleared, "{hits}");
    let out = session.imux(&["pane", "-t", "search", "-p", &cleared.to_string(), "clear"]);
    assert!(out.status.success(), "{out:?}");
    session.until(
        "search.semantic",
        r#"{"text":"walrus ledger overflow"}"#,
        |hits| {
            hits.as_array()
                .is_some_and(|hits| hits.iter().all(|hit| hit["pane"] != cleared))
        },
    );
}
