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

#[test]
fn a_command_runs_across_tagged_nodes_and_their_exit_codes_are_summed_up() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = std::env::temp_dir().join(format!("imux-fleet-e2e-{}", std::process::id()));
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
    std::fs::write(
        dir.join("config/imux/fleet.toml"),
        "[node.web1]\nssh = \"web1\"\ntags = [\"web\"]\n[node.web2]\nssh = \"broken-web2\"\ntags = [\"web\"]\n[node.db1]\nssh = \"db1\"\ntags = [\"db\"]\n",
    )
    .unwrap();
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
    let run = |args: &[&str]| {
        Command::new(&imux)
            .args(args)
            .env("PATH", &path)
            .env("IMUX_DIR", dir.join("run"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION")
            .output()
            .unwrap()
    };
    assert!(run(&["new", "-s", "fleet", "-d"]).status.success());
    let call = |method: &str, params: &str| -> Option<serde_json::Value> {
        let out = run(&["call", "-t", "fleet", method, params]);
        out.status
            .success()
            .then(|| serde_json::from_slice(&out.stdout).unwrap())
    };
    let mut started = None;
    for _ in 0..100 {
        started = call("fleet.run", r#"{"nodes":"tag:web","command":"echo hello"}"#);
        if started.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let started = started.unwrap();
    assert_eq!(
        started["panes"].as_object().unwrap().len(),
        2,
        "web1 and web2 only"
    );
    let mut result = serde_json::Value::Null;
    for _ in 0..100 {
        result = call("fleet.result", r#"{"run":"run1"}"#).unwrap();
        if result["nodes"]["web2"]["state"] != "running"
            && result["nodes"]["web1"]["state"] != "running"
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(result["nodes"]["web1"]["exit_code"], 0, "{result}");
    assert_eq!(result["nodes"]["web2"]["exit_code"], 3, "{result}");
    let _ = run(&["kill", "-t", "fleet"]);
    let _ = std::fs::remove_dir_all(&dir);
}
