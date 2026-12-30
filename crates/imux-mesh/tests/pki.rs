//! The CA's commands, as a person runs them: a CA made, a node's
//! certificate signed and shown, its chain checking out for that node.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::process::Command;

fn mesh(args: &[&str], state: &std::path::Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_imux-mesh"))
        .args(args)
        .env("XDG_STATE_HOME", state)
        .env("IMUX_KEYCHAIN_DIR", state.join("keychain"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_ca_past_its_days_signs_and_revokes_nothing() {
    let dir = std::env::temp_dir().join(format!("imux-mesh-pki-past-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = dir.join("ca");
    let ca = ca.to_str().unwrap();
    mesh(&["ca", "init", "--dir", ca], &dir);
    // Its certificate as it is once its days are over.
    let file = dir.join("ca/ca.cert");
    let cert = imux_mesh::cert::Cert::from_text(&std::fs::read_to_string(&file).unwrap());
    let mut body = cert.unwrap().body().unwrap();
    (body.not_before, body.not_after) = (1, 2);
    let key = imux_mesh::config::existing_key(&dir.join("ca/ca.key")).unwrap();
    let past = imux_mesh::cert::Cert::sign(&body, &key).unwrap();
    std::fs::write(&file, past.to_text()).unwrap();
    let peer = mesh(&["id"], &dir);
    for args in [
        vec!["ca", "revoke", "--dir", ca, peer.trim()],
        vec![
            "ca",
            "sign",
            "--dir",
            ca,
            "node",
            "web1",
            "--key",
            peer.trim(),
        ],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_imux-mesh"))
            .args(&args)
            .env("XDG_STATE_HOME", &dir)
            .env("IMUX_KEYCHAIN_DIR", dir.join("keychain"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        assert!(said.contains("not valid now"), "{said}");
    }
    let _ = std::fs::remove_dir_all(&dir);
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
    // Revoked: the CA's list names it, signed, up to the root.
    let serial = shown[0]["serial"].as_str().unwrap().to_owned();
    mesh(&["ca", "revoke", "--dir", ca, &serial], &dir);
    let text = std::fs::read_to_string(dir.join("ca/revocations")).unwrap();
    let revocations = imux_mesh::cert::check_revocations(&text, &root).unwrap();
    let bytes: Vec<u8> = (0..32)
        .step_by(2)
        .map(|at| u8::from_str_radix(&serial[at..at + 2], 16).unwrap())
        .collect();
    assert!(revocations.revokes(&bytes, &peer.trim().parse().unwrap()));
    let grant = imux_mesh::cert::check(
        &chain,
        &root,
        &peer.trim().parse().unwrap(),
        now,
        &|serial, key| revocations.revokes(serial, key),
    );
    assert!(grant.unwrap_err().contains("revoked"));
    // The record unreadable: refused, never taken for an empty list and
    // written over (every earlier revocation lost).
    let record = dir.join("ca/revoked");
    std::fs::write(&record, b"\xff not a serial\n").unwrap();
    let other = mesh(&["id"], &dir.join("other"));
    let out = Command::new(env!("CARGO_BIN_EXE_imux-mesh"))
        .args(["ca", "revoke", "--dir", ca, other.trim()])
        .env("XDG_STATE_HOME", &dir)
        .env("IMUX_KEYCHAIN_DIR", dir.join("keychain"))
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    // The record lost: what the signed list held is carried over.
    std::fs::remove_file(&record).unwrap();
    let first = revocations.issued;
    mesh(&["ca", "revoke", "--dir", ca, other.trim()], &dir);
    let text = std::fs::read_to_string(dir.join("ca/revocations")).unwrap();
    let revocations = imux_mesh::cert::check_revocations(&text, &root).unwrap();
    // Later than the list it replaces, in the same second too: a node
    // holding the first takes the second.
    assert!(revocations.issued > first, "issued goes up");
    assert!(
        revocations.revokes(&bytes, &peer.trim().parse().unwrap()),
        "kept"
    );
    assert!(
        revocations.keys.contains(&other.trim().parse().unwrap()),
        "added"
    );
    // A second CA in the same place is refused.
    let again = Command::new(env!("CARGO_BIN_EXE_imux-mesh"))
        .args(["ca", "init", "--dir", ca])
        .env("XDG_STATE_HOME", &dir)
        .env("IMUX_KEYCHAIN_DIR", dir.join("keychain"))
        .output()
        .unwrap();
    assert!(!again.status.success());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[expect(clippy::too_many_lines, reason = "one person's logins, in turn")]
fn a_person_logs_in_with_their_key_and_chain() {
    let dir = std::env::temp_dir().join(format!("imux-mesh-login-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = |name: &str| dir.join(name).to_str().unwrap().to_owned();
    let said = mesh(&["ca", "init", "--dir", &path("ca")], &dir);
    let root = said
        .lines()
        .find_map(|line| line.strip_prefix("root = \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap()
        .to_owned();
    let alice = mesh(&["key", "new", &path("alice.key")], &dir);
    assert_eq!(mesh(&["key", "show", &path("alice.key")], &dir), alice);
    let user = mesh(
        &[
            "ca",
            "sign",
            "--dir",
            &path("ca"),
            "user",
            "alice",
            "--key",
            alice.trim(),
            "--role",
            "operator",
        ],
        &dir,
    );
    std::fs::write(dir.join("alice.chain"), &user).unwrap();
    mesh(
        &[
            "login",
            "--user-key",
            &path("alice.key"),
            "--user-chain",
            &path("alice.chain"),
            "--hours",
            "2",
            "--out",
            &path("session.chain"),
        ],
        &dir,
    );
    let chain = imux_mesh::cert::chain_from_text(
        &std::fs::read_to_string(dir.join("session.chain")).unwrap(),
    )
    .unwrap();
    assert_eq!(chain.len(), 3, "session, user, CA");
    let peer: imux_mesh::identity::PeerId = mesh(&["id"], &dir).trim().parse().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let root = imux_mesh::cert::key_from_text(&root).unwrap();
    let grant = imux_mesh::cert::check(&chain, &root, &peer, now, &|_, _| false).unwrap();
    assert_eq!(
        (grant.name.as_str(), grant.role),
        ("alice", Some(imux_kernel::Role::Operator))
    );
    assert!(grant.until <= now + 2 * 3600 + 1);
    // Kept by imux unless a file is named: no file of it, shown by name.
    let said = mesh(
        &[
            "login",
            "--user-key",
            &path("alice.key"),
            "--user-chain",
            &path("alice.chain"),
        ],
        &dir,
    );
    assert!(said.contains("kept:session"), "{said}");
    assert!(!dir.join("imux/mesh/session.chain").exists());
    let shown = mesh(&["cert", "show", "kept:session"], &dir);
    assert!(shown.contains("alice@"), "{shown}");
    // A chain that ends sooner than the hours asked: no longer than it.
    let short = mesh(
        &[
            "ca",
            "sign",
            "--dir",
            &path("ca"),
            "user",
            "alice",
            "--key",
            alice.trim(),
            "--days",
            "1",
        ],
        &dir,
    );
    std::fs::write(dir.join("short.chain"), &short).unwrap();
    let said = mesh(
        &[
            "login",
            "--user-key",
            &path("alice.key"),
            "--user-chain",
            &path("short.chain"),
            "--hours",
            "100",
        ],
        &dir,
    );
    assert!(said.contains("its chain ends then"), "{said}");
    assert!(!said.contains("100 hours"), "{said}");
    // Someone else's key with alice's chain: refused.
    mesh(&["key", "new", &path("mallory.key")], &dir);
    let out = Command::new(env!("CARGO_BIN_EXE_imux-mesh"))
        .args([
            "login",
            "--user-key",
            &path("mallory.key"),
            "--user-chain",
            &path("alice.chain"),
        ])
        .env("XDG_STATE_HOME", &dir)
        .env("IMUX_KEYCHAIN_DIR", dir.join("keychain"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_ca_in_imux_s_own_folder_keeps_its_keys_in_the_keychain() {
    let dir = std::env::temp_dir().join(format!("imux-mesh-pki-kept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = dir.join("imux/mesh/ca");
    let said = mesh(&["ca", "init"], &dir);
    assert!(said.contains("in the system keychain"), "{said}");
    assert!(!ca.join("ca.key").exists() && !ca.join("root.key").exists());
    let node = mesh(&["id"], &dir);
    let sign = || mesh(&["ca", "sign", "node", "web1", "--key", node.trim()], &dir);
    assert_eq!(sign().lines().count(), 2, "a chain");
    // As an older imux left it: the key open in the folder.
    let id = std::fs::read_to_string(ca.join("ca.id")).unwrap();
    let held = dir.join("keychain").join(format!("mesh.ca.{}", id.trim()));
    std::fs::rename(&held, ca.join("ca.key")).unwrap();
    std::fs::remove_file(ca.join("ca.id")).unwrap();
    assert_eq!(sign().lines().count(), 2, "signed as it moves");
    assert!(held.exists() && !ca.join("ca.key").exists());
    assert!(ca.join("ca.key.moved").exists());
    assert_eq!(sign().lines().count(), 2, "signed from the keychain");
    let _ = std::fs::remove_dir_all(&dir);
}
