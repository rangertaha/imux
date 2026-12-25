//! The first databases a program opens, all at once: alone in its own
//! program, so SQLite starts here and nowhere before.

#![allow(clippy::unwrap_used, reason = "a test fails by it")]

use std::sync::Barrier;
use std::time::Duration;

use imux_kernel::keychain::Keychain;
use imux_store::state::State;

#[test]
fn the_first_databases_opened_at_once_all_take_their_keys() {
    let dir = std::env::temp_dir().join(format!("imux-first-open-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let start = Barrier::new(8);
    let opened: Vec<Result<(), String>> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|n| {
                // Its key there already, so all reach the database together.
                let (kept, start) = (dir.join(n.to_string()).join("kept"), &start);
                let chain = Keychain::Folder(dir.join(n.to_string()).join("keychain"));
                let wait = Duration::from_secs(5);
                imux_kernel::dirs::private_dir(&kept).unwrap();
                imux_kernel::dirs::write_whole(&kept.join("key.id"), b"one\n").unwrap();
                chain.set("store/one", &[7; 32], wait).unwrap();
                scope.spawn(move || {
                    start.wait();
                    State::open(&kept, &chain, wait).map(drop)
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(opened, vec![Ok(()); 8]);
}
