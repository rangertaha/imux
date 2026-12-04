//! The CA's commands, as a person runs them: a CA made, a node's
//! certificate signed and shown, its chain checking out for that node.
#![expect(clippy::unwrap_used, reason = "tests")]

use std::process::Command;

fn mesh(args: &[&str], state: &std::path::Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_imux-mesh"))
        .args(args)
        .env("XDG_STATE_HOME", state)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_ca_signs_a_node_whose_chain_checks_out() {
    let dir = std::env::temp_dir().join(format!("imux-mesh-pki-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = dir.join("ca");
    let ca = ca.to_str().unwrap();
    let said = mesh(&["ca", "init", "--dir", ca], &dir);
    let root = said
        .lines()
        .find_map(|line| line.strip_prefix("root = \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap();
    let peer = mesh(&["id"], &dir);
    let chain = mesh(
        &[
            "ca",
            "sign",
            "--dir",
            ca,
            "node",
            "web1",
            "--key",
            peer.trim(),
            "--tags",
            "web,prod",
        ],
        &dir,
    );
    let file = dir.join("web1.chain");
    std::fs::write(&file, &chain).unwrap();
    let shown: serde_json::Value =
        serde_json::from_str(&mesh(&["cert", "show", file.to_str().unwrap()], &dir)).unwrap();
    assert_eq!(shown[0]["kind"], "node");
    assert_eq!(shown[0]["peer"], peer.trim());
    assert_eq!(shown[0]["tags"], serde_json::json!(["web", "prod"]));
    assert_eq!(shown[1]["kind"], "ca");

    let chain = imux_mesh::cert::chain_from_text(&chain).unwrap();
    let root = imux_mesh::cert::key_from_text(root).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let grant = imux_mesh::cert::check(
        &chain,
        &root,
        &peer.trim().parse().unwrap(),
        now,
        &|_, _| false,
    )
    .unwrap();
    assert_eq!(grant.name, "web1");
    // A second CA in the same place is refused.
    let again = Command::new(env!("CARGO_BIN_EXE_imux-mesh"))
        .args(["ca", "init", "--dir", ca])
        .env("XDG_STATE_HOME", &dir)
        .output()
        .unwrap();
    assert!(!again.status.success());
    let _ = std::fs::remove_dir_all(&dir);
}
