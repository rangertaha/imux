//! A session let go reads its relay to the end: the relay writes the
//! session all it still holds before it ends.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::os::unix::fs::PermissionsExt;

#[test]
fn a_relay_let_go_is_read_to_its_end() {
    let dir = std::env::temp_dir().join(format!("imux-let-go-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let welcome = serde_json::to_string(&imux_kernel::FromKernel::Welcome {
        service: 1,
        session: "s".to_owned(),
        protocol: imux_kernel::PROTOCOL,
        role: imux_kernel::Role::default(),
    })
    .unwrap();
    let ended = dir.join("ended");
    // A relay that, once its way in closes, writes far more than a pipe
    // holds, then says it ended: cut off early, it never would.
    let relay = dir.join("imux");
    std::fs::write(
        &relay,
        format!(
            "#!/bin/sh\nW='{welcome}'\nprintf '%s\\n' \"$W\"\ncat >/dev/null\ni=0\nwhile [ $i -lt 5000 ]; do printf '%s\\n' \"$W\"; i=$((i+1)); done\ntouch '{}'\n",
            ended.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&relay, std::fs::Permissions::from_mode(0o755)).unwrap();
    let session = imux_kernel::client::Session::join(&relay, None, "t", &[]).unwrap();
    drop(session);
    assert!(ended.exists(), "the relay was read to its end");
    let _ = std::fs::remove_dir_all(&dir);
}
