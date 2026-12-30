//! End to end (use cases U3, U5): a command across tagged nodes, through
//! a stand-in for ssh that runs it here.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::path::PathBuf;
use std::process::Command;

/// A session of its own, its fleet's ssh a stand-in that runs the
/// command here (a host named `*broken*` ends 3).
struct Fixture {
    dir: PathBuf,
    imux: PathBuf,
    path: String,
}

impl Fixture {
    fn new(name: &str, inventory: &str) -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("imux-fleet-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::create_dir_all(dir.join("config/imux/extensions")).unwrap();
        let ssh = dir.join("bin/ssh");
        std::fs::write(
            &ssh,
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do case \"$1\" in -t) shift;; -p) shift 2;; --) shift; break;; *) break;; esac; done\nhost=\"$1\"; shift\ncase \"$host\" in *broken*) sh -c \"$*\"; exit 3;; *) exec sh -c \"$*\";; esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("config/imux/fleet.toml"), inventory).unwrap();
        std::fs::write(
            dir.join("config/imux/extensions/fleet.toml"),
            format!(
                "command = [{}]\n",
                serde_json::Value::from(env!("CARGO_BIN_EXE_imux-fleet"))
            ),
        )
        .unwrap();
        let imux = PathBuf::from(env!("CARGO_BIN_EXE_imux-fleet")).with_file_name("imux");
        let path = format!(
            "{}:{}",
            dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let fixture = Self { dir, imux, path };
        assert!(fixture.run(&["new", "-s", "fleet", "-d"]).status.success());
        fixture
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        Command::new(&self.imux)
            .args(args)
            .env("PATH", &self.path)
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

    fn call(&self, method: &str, params: &serde_json::Value) -> Option<serde_json::Value> {
        let out = self.run(&["call", "-t", "fleet", method, &params.to_string()]);
        out.status
            .success()
            .then(|| serde_json::from_slice(&out.stdout).unwrap())
    }

    /// A client attached at 100 by 30, as a terminal would: the tiling
    /// sized, so a pane may find no room. What it is sent is read and
    /// let go of, for as long as the test runs.
    fn attach(&self) {
        self.attach_sized(100, 30);
    }

    /// [`Self::attach`], `cols` by `rows`.
    fn attach_sized(&self, cols: u16, rows: u16) {
        use std::io::{Read as _, Write as _};
        let mut client =
            std::os::unix::net::UnixStream::connect(self.dir.join("run/fleet.sock")).unwrap();
        let attach = format!(r#"{{"Attach":{{"cols":{cols},"rows":{rows}}}}}"#);
        let attach = attach.as_bytes();
        let mut frame = vec![1];
        frame.extend_from_slice(&u32::try_from(attach.len()).unwrap().to_be_bytes());
        frame.extend_from_slice(attach);
        client.write_all(&frame).unwrap();
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while matches!(client.read(&mut buffer), Ok(read) if read > 0) {}
        });
        for _ in 0..100 {
            let views = self.run(&["views", "-t", "fleet"]);
            if String::from_utf8_lossy(&views.stdout).contains("1 attached") {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the client never attached");
    }

    /// `fleet.run`, tried until the extension serves it: any other
    /// refusal fails the test.
    fn fleet_run(&self, nodes: &str, command: &str) -> serde_json::Value {
        let params = serde_json::json!({ "nodes": nodes, "command": command }).to_string();
        for _ in 0..100 {
            let out = self.run(&["call", "-t", "fleet", "fleet.run", &params]);
            if out.status.success() {
                return serde_json::from_slice(&out.stdout).unwrap();
            }
            let said = String::from_utf8_lossy(&out.stderr);
            assert!(
                said.contains("no method") || said.contains("no fleet"),
                "refused: {said}"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("fleet.run never answered");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.run(&["kill", "-t", "fleet"]);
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
fn a_command_runs_across_tagged_nodes_and_their_exit_codes_are_summed_up() {
    let fixture = Fixture::new(
        "e2e",
        "[node.web1]\nssh = \"web1\"\ntags = [\"web\"]\n[node.web2]\nssh = \"broken-web2\"\ntags = [\"web\"]\n[node.db1]\nssh = \"db1\"\ntags = [\"db\"]\n",
    );
    let started = fixture.fleet_run("tag:web", "echo hello");
    assert_eq!(
        started["panes"].as_object().unwrap().len(),
        2,
        "web1 and web2 only"
    );
    let name = started["run"].as_str().unwrap().to_owned();
    assert!(name.starts_with("run-"), "named by when it began: {name}");
    let mut result = serde_json::Value::Null;
    for _ in 0..100 {
        result = fixture
            .call("fleet.result", &serde_json::json!({ "run": name }))
            .unwrap();
        if result["nodes"]["web2"]["state"] != "running"
            && result["nodes"]["web1"]["state"] != "running"
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(result["nodes"]["web1"]["exit_code"], 0, "{result}");
    assert_eq!(result["nodes"]["web2"]["exit_code"], 3, "{result}");
    // Its end is told, once, naming the node that failed.
    let told = || -> Vec<serde_json::Value> {
        let listed = fixture.call("notice.list", &serde_json::json!({})).unwrap();
        let notices = listed["notices"].as_array().unwrap().iter();
        notices
            .filter(|notice| notice["text"].as_str().unwrap().starts_with("fleet run"))
            .cloned()
            .collect()
    };
    for _ in 0..100 {
        if !told().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let told = told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["level"], "warn", "{told:?}");
    assert_eq!(
        told[0]["text"],
        "fleet run echo hello: 1/2 ok, failed: web2 (exit 3)"
    );
}

#[test]
fn more_nodes_than_cards_fit_all_open_and_all_run_once() {
    use std::fmt::Write as _;
    let mut inventory = String::new();
    for n in 0..60 {
        let _ = write!(
            inventory,
            "[node.big{n}]\nssh = \"big{n}\"\ntags = [\"big\"]\n"
        );
    }
    let fixture = Fixture::new("big", &inventory);
    fixture.attach();
    let marks = fixture.dir.join("marks");
    std::fs::create_dir_all(&marks).unwrap();
    // Every node opens (as tabs, past what cards hold) and runs, its
    // result kept: never some run and the run forgotten.
    let started = fixture.fleet_run("tag:big", &format!("touch {}/$$", marks.display()));
    assert_eq!(started["panes"].as_object().unwrap().len(), 60, "{started}");
    let name = started["run"].as_str().unwrap().to_owned();
    let mut ok = 0;
    for _ in 0..200 {
        let result = fixture
            .call("fleet.result", &serde_json::json!({ "run": name }))
            .unwrap();
        let nodes = result["nodes"].as_object().unwrap();
        assert_eq!(nodes.len(), 60);
        ok = nodes.values().filter(|node| node["state"] == "ok").count();
        if ok == 60 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(ok, 60);
    assert_eq!(
        std::fs::read_dir(&marks).unwrap().count(),
        60,
        "each ran once"
    );
}

/// A pane closed as a run opens the rest costs its own node alone.
#[test]
fn a_pane_closed_as_a_run_opens_takes_only_its_node_out() {
    let nodes = ["a", "b", "c", "d"].map(|n| format!("[node.{n}]\nssh = \"{n}\"\n"));
    let fixture = Fixture::new("closed", &nodes.concat());
    // Closed the moment it opens, before the next is asked for.
    std::fs::write(
        fixture.dir.join("config/imux/init.rn"),
        r#"pub fn main() {
    imux::listen("pane.opened", |e| {
        if e.data.title == "b: true" {
            imux::call("pane.close", #{ pane: e.data.pane }, |answer, error| {});
        }
    });
}
"#,
    )
    .unwrap();
    assert!(fixture.run(&["reload", "-t", "fleet"]).status.success());
    let started = fixture.fleet_run("all", "true");
    let name = started["run"].as_str().unwrap();
    let mut result = serde_json::Value::Null;
    for _ in 0..100 {
        result = fixture
            .call("fleet.result", &serde_json::json!({ "run": name }))
            .unwrap();
        let nodes = result["nodes"].as_object().unwrap();
        if nodes.values().all(|node| node["state"] != "running") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    for (node, state) in [("a", "ok"), ("b", "failed"), ("c", "ok"), ("d", "ok")] {
        assert_eq!(result["nodes"][node]["state"], state, "{node}: {result}");
    }
}

#[test]
fn a_node_whose_program_is_killed_is_said_killed_not_exit_137() {
    let fixture = Fixture::new("killed", "[node.web1]\nssh = \"web1\"\n");
    // Its pane gated (as every fleet node's is): run through imux's
    // wrapper, which dies of the signal its program died of.
    let started = fixture.fleet_run("web1", "kill -9 $$");
    let name = started["run"].as_str().unwrap().to_owned();
    let mut result = serde_json::Value::Null;
    for _ in 0..100 {
        result = fixture
            .call("fleet.result", &serde_json::json!({ "run": name }))
            .unwrap();
        if result["nodes"]["web1"]["state"] != "running" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(result["nodes"]["web1"]["state"], "killed", "{result}");
    assert_eq!(
        result["nodes"]["web1"]["exit_code"],
        serde_json::Value::Null,
        "{result}"
    );
}

#[test]
fn a_selector_typed_with_a_space_after_its_comma_runs_on_every_node_it_names() {
    let fixture = Fixture::new("comma", "[node.a]\nssh = \"a\"\n[node.b]\nssh = \"b\"\n");
    // Served first: the command line goes through the same extension.
    fixture.fleet_run("a", "true");
    let out = fixture.run(&[
        "call",
        "-t",
        "fleet",
        "command.fleet",
        r#"{"args":"run a, b echo hi"}"#,
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut titles = String::new();
    for _ in 0..100 {
        titles = String::from_utf8_lossy(
            &fixture
                .run(&["call", "-t", "fleet", "pane.list", "{}"])
                .stdout,
        )
        .into_owned();
        if titles.contains("a: echo hi") && titles.contains("b: echo hi") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(titles.contains("a: echo hi"), "{titles}");
    assert!(titles.contains("b: echo hi"), "{titles}");
    assert!(!titles.contains("b echo hi"), "{titles}");
}

#[test]
fn a_run_on_a_screen_with_no_room_opens_as_tabs() {
    let fixture = Fixture::new("full", "[node.a]\nssh = \"a\"\n[node.b]\nssh = \"b\"\n");
    // Two terminals fill it at their least width (40 cells across).
    fixture.attach_sized(100, 12);
    // The screen filled: opened till one more finds no room.
    let mut refused = String::new();
    for _ in 0..40 {
        let out = fixture.run(&["open", "-t", "fleet", "--", "sleep", "60"]);
        if !out.status.success() {
            refused = String::from_utf8_lossy(&out.stderr).into_owned();
            break;
        }
    }
    assert!(refused.contains("no room"), "never full: {refused}");
    let started = fixture.fleet_run("a,b", "echo tabbed");
    assert_eq!(started["panes"].as_object().unwrap().len(), 2, "{started}");
    let name = started["run"].as_str().unwrap().to_owned();
    let mut result = serde_json::Value::Null;
    for _ in 0..100 {
        result = fixture
            .call("fleet.result", &serde_json::json!({ "run": name }))
            .unwrap();
        if result["nodes"]["a"]["state"] == "ok" && result["nodes"]["b"]["state"] == "ok" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(result["nodes"]["a"]["state"], "ok", "{result}");
    assert_eq!(result["nodes"]["b"]["state"], "ok", "{result}");
}

#[test]
fn a_run_leaves_a_pane_shown_fullscreen_so_and_focused() {
    let fixture = Fixture::new(
        "fullscreen",
        "[node.a]\nssh = \"a\"\n[node.b]\nssh = \"b\"\n",
    );
    // Room for a second terminal beside the first (40 cells each, least).
    fixture.attach_sized(100, 24);
    let opened = fixture.run(&["open", "-t", "fleet", "--", "sleep", "60"]);
    assert!(opened.status.success(), "{opened:?}");
    fixture
        .call(
            "command.run",
            &serde_json::json!({ "line": "fullscreen toggle" }),
        )
        .unwrap();
    let focused = |fixture: &Fixture| {
        let panes = fixture.call("pane.list", &serde_json::json!({})).unwrap();
        panes
            .as_array()
            .unwrap()
            .iter()
            .find(|pane| pane["focused"] == true)
            .and_then(|pane| pane["pane"].as_u64())
            .unwrap()
    };
    let full = focused(&fixture);
    let started = fixture.fleet_run("a,b", "sleep 5");
    assert_eq!(started["panes"].as_object().unwrap().len(), 2, "{started}");
    assert_eq!(focused(&fixture), full, "the focus stays");
    // Fullscreen, as the saved layout says.
    let file = fixture.dir.join("now.layout");
    let out = fixture.run(&[
        "run",
        "-t",
        "fleet",
        &format!("export-layout {}", file.display()),
    ]);
    assert!(out.status.success(), "{out:?}");
    let layout: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(layout["tree"]["workspaces"]["1"]["fullscreen"], full);
    // The run's deck holds the run's panes alone: never the person's.
    let nodes = layout["tree"]["nodes"].as_array().unwrap();
    let parent_of = |pane: u64| {
        nodes
            .iter()
            .find(|node| node["value"]["kind"]["pane"] == pane)
            .map(|node| node["value"]["parent"].clone())
            .unwrap()
    };
    let run_panes: Vec<u64> = started["panes"]
        .as_object()
        .unwrap()
        .values()
        .map(|pane| pane.as_u64().unwrap())
        .collect();
    assert_eq!(parent_of(run_panes[0]), parent_of(run_panes[1]));
    assert_ne!(parent_of(full), parent_of(run_panes[0]), "{layout}");
}

/// Renamed, the session's fleet goes on: the run begun before still has
/// its result, and one after opens its gates by the new name.
#[test]
fn a_run_is_kept_when_the_session_is_renamed() {
    let session = Fixture::new("renamed", "[node.here]\nssh = \"here\"\n");
    let first = session.fleet_run("all", "sleep 2");
    let renamed = session.run(&["rename", "-t", "fleet", "fleet2"]);
    assert!(renamed.status.success(), "{renamed:?}");
    let call = |method: &str, params: serde_json::Value| -> Option<serde_json::Value> {
        let out = session.run(&["call", "-t", "fleet2", method, &params.to_string()]);
        serde_json::from_slice(&out.stdout).ok()
    };
    let result = |run: &serde_json::Value| {
        for _ in 0..200 {
            let found = call("fleet.result", serde_json::json!({ "run": run["run"] }));
            if let Some(found) = found.filter(|found| found["nodes"]["here"]["state"] == "ok") {
                return found;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("no result of {run}");
    };
    let second = call(
        "fleet.run",
        serde_json::json!({ "nodes": "all", "command": "true" }),
    )
    .unwrap();
    result(&second);
    result(&first);
    session.run(&["kill", "-t", "fleet2"]);
}
