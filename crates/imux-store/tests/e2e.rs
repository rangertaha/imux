//! End to end: the store in a session, keeping its events and a pane's
//! output (what it showed before the watch too), searched.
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
    PathBuf::from(env!("CARGO_BIN_EXE_imux-store")).with_file_name("imux")
}

struct Session {
    dir: PathBuf,
}

impl Session {
    fn imux(&self, args: &[&str]) -> std::process::Output {
        Command::new(imux_bin())
            .args(args)
            .env("IMUX_DIR", self.dir.join("run"))
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION")
            .output()
            .unwrap()
    }

    fn call(&self, method: &str, params: &str) -> Result<serde_json::Value, String> {
        let out = self.imux(&["call", "-t", "store", method, params]);
        if out.status.success() {
            Ok(serde_json::from_slice(&out.stdout).unwrap())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// Calls `method` until `done` holds of its answer, for up to thirty
    /// seconds.
    fn until(
        &self,
        method: &str,
        params: &str,
        done: impl Fn(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        let mut last = Err(String::new());
        for _ in 0..300 {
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
        let _ = self.imux(&["kill", "-t", "store"]);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn events_and_output_are_kept_and_found() {
    let dir = std::env::temp_dir().join(format!("imux-store-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux/extensions")).unwrap();
    std::fs::write(
        dir.join("config/imux/extensions/store.toml"),
        format!(
            "command = [{}]\nrole = \"admin\"\n",
            serde_json::Value::from(env!("CARGO_BIN_EXE_imux-store"))
        ),
    )
    .unwrap();
    let session = Session { dir };
    assert!(session.imux(&["new", "-s", "store", "-d"]).status.success());
    // The store joins as the session starts.
    session.until("store.events", "{}", serde_json::Value::is_array);

    let opened = session.imux(&[
        "open",
        "-t",
        "store",
        "--",
        "sh",
        "-c",
        "echo before-the-watch; sleep 1; echo after-the-watch; sleep 30",
    ]);
    assert!(opened.status.success());
    let pane = session.until("store.events", r#"{"topic":"pane.opened"}"#, |events| {
        events.as_array().is_some_and(|events| events.len() >= 2)
    })[0]["data"]["pane"]
        .clone();
    session
        .call(
            "store.watch",
            &serde_json::json!({ "pane": pane }).to_string(),
        )
        .unwrap();

    for text in ["before-the-watch", "after-the-watch"] {
        let hits = session.until(
            "store.search",
            &serde_json::json!({ "text": text }).to_string(),
            |hits| hits.as_array().is_some_and(|hits| !hits.is_empty()),
        );
        assert_eq!(hits[0]["pane"], pane, "{hits}");
    }
    let none = session.call("store.search", r#"{"text":"never-printed"}"#);
    assert_eq!(none, Ok(serde_json::json!([])));
    // Every word, in any order.
    let hits = session
        .call("store.search", r#"{"text":"watch AFTER"}"#)
        .unwrap();
    assert!(hits.to_string().contains("after-the-watch"), "{hits}");
    let none = session
        .call("store.search", r#"{"text":"watch never"}"#)
        .unwrap();
    assert_eq!(none, serde_json::json!([]));
    // How the store counts its archive, once.
    let count = session
        .call(
            "store.query",
            r#"{"query":"RETURN count(SELECT id FROM archive)"}"#,
        )
        .unwrap();
    assert!(count[0].as_u64().is_some_and(|n| n >= 1), "{count}");

    // The session's metrics, sampled every ten seconds, are kept.
    let samples = session.until("store.metrics", r#"{"since":"1h"}"#, |samples| {
        samples
            .as_array()
            .is_some_and(|samples| !samples.is_empty())
    });
    assert!(samples[0]["frames"].is_u64(), "{samples}");
    assert!(samples[0]["at"].is_string(), "{samples}");
}
