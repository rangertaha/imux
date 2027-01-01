//! `imux cloud` from its command line, with an OpenTofu, a gcloud and a
//! session that are scripts: nothing of the person's, and no cloud.
#![cfg(target_os = "linux")]
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

/// Plans what its variables ask for against the state it is served, and
/// makes a plan nothing but a copy of them.
const TOFU: &str = r#"#!/usr/bin/env python3
import base64, json, os, sys, urllib.request, urllib.error
work = sys.argv[1].removeprefix("-chdir="); args = sys.argv[2:]; os.chdir(work)
here = os.environ["FAKE"]
def ask(method, body=None, password=os.environ["TF_HTTP_PASSWORD"]):
    login = base64.b64encode(f"{os.environ['TF_HTTP_USERNAME']}:{password}".encode()).decode()
    asked = urllib.request.Request(os.environ["TF_HTTP_ADDRESS"], body, {"Authorization": "Basic " + login}, method=method)
    try: return urllib.request.urlopen(asked).read().decode()
    except urllib.error.HTTPError as err: return err.code
def had():
    said = ask("GET"); return {} if said == 404 else json.loads(said)["relays"]
print(args[0], file=open(here + "/tofu.log", "a"))
assert os.environ["GOOGLE_OAUTH_ACCESS_TOKEN"] == "token-of-theirs"
if args[0] == "init":
    assert "backend \"http\"" in open("backend.tf").read()
    assert ask("GET", password="guess") == 401
elif args[0] == "plan":
    assert "TF_VAR_name" not in os.environ
    wanted = json.load(open("imux.auto.tfvars.json"))["relays"]
    if not wanted: sys.exit("At least one relay")
    if "-destroy" in args: wanted = {}
    json.dump(wanted, open("plan", "w"))
elif args[0] == "show":
    wanted, there = json.load(open("plan")), had()
    server = lambda name, relay: {"name": "imux-relay-" + name, "zone": relay["region"] + "-b", "machine_type": "e2-micro"}
    change = lambda act, before, after: {"type": "google_compute_instance", "address": "x", "change": {"actions": [act], "before": before, "after": after}}
    print(json.dumps({"format_version": "1.2", "resource_changes":
        [change("create", None, server(n, r)) for n, r in wanted.items() if n not in there]
        + [change("delete", server(n, r), None) for n, r in there.items() if n not in wanted]}))
elif args[0] == "apply":
    state = json.dumps({"relays": json.load(open("plan"))})
    if os.path.exists(here + "/full"): os.remove(here + "/full"); sys.exit("quota")
    if os.path.exists(here + "/cut"): open("errored.tfstate", "w").write(state); os.remove(here + "/cut"); sys.exit(1)
    assert ask("POST", state.encode()) == ""
elif args[0] == "output":
    print(json.dumps({"relays": {"value": {n: [f"/ip4/203.0.113.7/udp/4001/quic-v1/p2p/{r['id']}"] for n, r in had().items()}}}))
"#;

const GCLOUD: &str = r#"#!/bin/sh
echo "$*" >> "$FAKE/gcloud.log"
case "$1 $2 $3" in
  "auth print-access-token "*) echo token-of-theirs ;;
  "projects describe mine") echo mine ;;
  "secrets versions list") cat "$FAKE/secret.$4" 2>/dev/null | head -c 1 | wc -c | grep -v '^0' ; true ;;
  "secrets versions add")
    if [ -e "$FAKE/no-secrets" ]; then rm "$FAKE/no-secrets"; exit 1; fi
    cat > "$FAKE/secret.$4" ;;
  *) echo "no such thing: $*" >&2; exit 1 ;;
esac
"#;

/// The session: its mesh's configuration in a file.
const IMUX: &str = r#"#!/usr/bin/env python3
import json, os, sys
if os.path.exists(os.environ["FAKE"] + "/no-session"): sys.exit("no session")
at = os.environ["FAKE"] + "/config.json"; method, params = sys.argv[2], json.loads(sys.argv[3])
if method == "mesh.configure": json.dump(params["config"], open(at, "w"))
print(json.dumps({"config": json.load(open(at))}))
"#;

struct Fake(PathBuf);

impl Fake {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("imux-cloud-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for folder in ["bin", "home", "keys"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        for (name, text) in [("tofu", TOFU), ("gcloud", GCLOUD), ("imux", IMUX)] {
            let path = dir.join("bin").join(name);
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let config =
            r#"{"ca": {"root": "ecdsa:AAAA"}, "relays": ["/ip4/10.0.0.1/tcp/443/p2p/other"]}"#;
        std::fs::write(dir.join("config.json"), config).unwrap();
        Self(dir)
    }

    fn cloud(&self, args: &[&str]) -> Result<String, String> {
        let path = std::env::var("PATH").unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_imux-cloud"))
            .args(args)
            .env("PATH", format!("{}:{path}", self.0.join("bin").display()))
            .env("FAKE", &self.0)
            .env("TF_VAR_name", "of-other-work")
            .env("HOME", self.0.join("home"))
            .env("XDG_STATE_HOME", self.0.join("home/state"))
            .env("IMUX_KEYCHAIN_DIR", self.0.join("keys"))
            .env("IMUX_BIN", self.0.join("bin/imux"))
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        let why = String::from_utf8_lossy(&out.stderr).into_owned();
        if out.status.success() {
            Ok(said)
        } else {
            Err(format!("{said}{why}"))
        }
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap_or_default()
    }

    fn relays(&self) -> Vec<String> {
        let config: Value = serde_json::from_str(&self.read("config.json")).unwrap();
        serde_json::from_value(config["relays"].clone()).unwrap()
    }

    /// Whether any file under imux's state holds `text`.
    fn on_disk(&self, text: &str) -> bool {
        let out = Command::new("grep")
            .args(["-rlaF", text])
            .arg(self.0.join("home"))
            .output();
        !out.unwrap().stdout.is_empty()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn relays_are_made_once_agreed_to_and_taken_away_again() {
    let fake = Fake::new("whole");
    let early = fake.cloud(&["add", "relay", "eu"]).unwrap_err();
    assert!(early.contains("not set up yet"), "{early}");
    fake.cloud(&["init", "--project", "mine", "--image"])
        .unwrap();

    // Seen, not agreed to: nothing made, nothing noted.
    let asked = fake.cloud(&["add", "relay", "eu", "us"]).unwrap_err();
    assert!(
        asked.contains("make server imux-relay-eu (e2-micro, europe-west1-b)")
            && asked.contains("estimate")
            && asked.contains("nothing done"),
        "{asked}"
    );
    assert!(!fake.read("tofu.log").contains("apply"));
    assert!(fake.cloud(&["list"]).unwrap().contains("no relays"));

    let made = fake.cloud(&["add", "relay", "eu", "us", "--yes"]).unwrap();
    assert!(made.contains("relays = ["), "{made}");
    let relays = fake.relays();
    assert_eq!(relays.len(), 3, "its own and two more: {relays:?}");
    // Each one's own key, in the cloud's store and nowhere here.
    let (eu, us) = (
        std::fs::read(fake.0.join("secret.imux-relay-eu-node-key")).unwrap(),
        std::fs::read(fake.0.join("secret.imux-relay-us-node-key")).unwrap(),
    );
    assert_ne!(eu, us);
    let id = imux_mesh::identity::Keypair::from_protobuf_encoding(&eu)
        .unwrap()
        .public()
        .to_peer_id();
    assert!(relays.iter().any(|at| at.ends_with(&id.to_string())));
    assert!(!fake.on_disk("token-of-theirs"));
    assert!(!fake.on_disk(r#"{"relays": {"#), "the state is encrypted");

    // Again: nothing to do, the keys as they are.
    fake.cloud(&["add", "relay", "eu"]).unwrap();
    assert_eq!(
        std::fs::read(fake.0.join("secret.imux-relay-eu-node-key")).unwrap(),
        eu
    );
    let moved = fake.cloud(&["add", "relay", "eu=us-east1", "--yes"]);
    assert!(moved.unwrap_err().contains("europe-west1"));

    let gone = fake.cloud(&["remove", "eu"]).unwrap_err();
    assert!(gone.contains("remove server imux-relay-eu"), "{gone}");
    assert_eq!(fake.relays().len(), 3, "not agreed to");
    fake.cloud(&["remove", "eu", "--yes"]).unwrap();
    assert_eq!(fake.relays().len(), 2);
    assert!(!fake.cloud(&["list"]).unwrap().contains("europe"));
    fake.cloud(&["destroy", "--yes"]).unwrap();
    assert_eq!(fake.relays(), ["/ip4/10.0.0.1/tcp/443/p2p/other"]);
}

#[test]
fn one_interrupted_is_finished_by_the_next() {
    let fake = Fake::new("cut");
    fake.cloud(&["init", "--project", "mine", "--image"])
        .unwrap();
    // Made, but its key not taken.
    std::fs::write(fake.0.join("no-secrets"), "").unwrap();
    fake.cloud(&["add", "relay", "jp", "--yes"]).unwrap_err();
    assert!(fake.cloud(&["list"]).unwrap().contains("not finished"));
    fake.cloud(&["add", "relay", "jp"]).unwrap();
    assert!(!fake.cloud(&["list"]).unwrap().contains("not finished"));
    let id = fake.relays()[1].rsplit('/').next().unwrap().to_owned();
    let key = std::fs::read(fake.0.join("secret.imux-relay-jp-node-key")).unwrap();
    let key = imux_mesh::identity::Keypair::from_protobuf_encoding(&key).unwrap();
    assert_eq!(key.public().to_peer_id().to_string(), id);

    // OpenTofu ending before it could hand its state over: taken in, so
    // the next run knows of the server, and does not make another.
    std::fs::write(fake.0.join("cut"), "").unwrap();
    fake.cloud(&["add", "relay", "uk", "--yes"]).unwrap_err();
    assert!(!fake.on_disk(r#"{"relays": {"#), "not left open");
    let again = fake.cloud(&["add", "relay", "uk"]).unwrap();
    assert!(!again.contains("make server"), "{again}");
    assert_eq!(fake.relays().len(), 3);

    // Taken away with no session to tell: told by the next run.
    std::fs::write(fake.0.join("no-session"), "").unwrap();
    let untold = fake.cloud(&["remove", "uk", "--yes"]).unwrap_err();
    assert!(
        untold.contains("gone from Google Cloud") && untold.contains("run this again"),
        "{untold}"
    );
    std::fs::remove_file(fake.0.join("no-session")).unwrap();
    assert_eq!(fake.relays().len(), 3);
    // Gone all the same: no other command makes it again.
    // By its name: a relay's random id may hold any two letters.
    let listed = fake.cloud(&["list"]).unwrap();
    assert!(!listed.lines().any(|line| line.starts_with("uk ")));
    fake.cloud(&["remove", "uk"]).unwrap();
    assert_eq!(fake.relays().len(), 2);
    assert!(fake.cloud(&["remove", "uk"]).is_err(), "told already");

    // Added again before the session was told: with a key of its own, and
    // the one before named no more.
    let secret = fake.0.join("secret.imux-relay-jp-node-key");
    let before = std::fs::read(&secret).unwrap();
    std::fs::write(fake.0.join("no-session"), "").unwrap();
    fake.cloud(&["remove", "jp", "--yes"]).unwrap_err();
    std::fs::remove_file(fake.0.join("no-session")).unwrap();
    std::fs::remove_file(&secret).unwrap(); // with its server
    fake.cloud(&["add", "relay", "jp", "--yes"]).unwrap();
    assert_ne!(std::fs::read(&secret).unwrap(), before);
    assert_eq!(fake.relays().len(), 2);
    assert!(!fake.relays().iter().any(|at| at.ends_with(&id)));

    // Everything, with no session to tell: the same, run again.
    std::fs::write(fake.0.join("no-session"), "").unwrap();
    fake.cloud(&["destroy", "--yes"]).unwrap_err();
    std::fs::remove_file(fake.0.join("no-session")).unwrap();
    fake.cloud(&["destroy"]).unwrap();
    assert_eq!(fake.relays(), ["/ip4/10.0.0.1/tcp/443/p2p/other"]);
}

/// One not finished is told of once it is, and made by no other command.
#[test]
fn one_not_finished_is_left_alone_until_it_is_added_again() {
    let fake = Fake::new("unfinished");
    fake.cloud(&["init", "--project", "mine", "--image"])
        .unwrap();
    assert!(
        fake.cloud(&["destroy", "--yes"])
            .unwrap()
            .contains("nothing to take away")
    );
    let twice = fake.cloud(&["add", "relay", "eu", "eu", "--yes"]);
    assert!(twice.unwrap_err().contains("named twice"));
    fake.cloud(&["add", "relay", "us", "--yes"]).unwrap();
    // Its server never made.
    std::fs::write(fake.0.join("full"), "").unwrap();
    fake.cloud(&["add", "relay", "eu", "--yes"]).unwrap_err();
    let refused = fake.cloud(&["remove", "us", "--yes"]).unwrap_err();
    assert!(refused.contains("eu is not finished"), "{refused}");
    // Made with another's, its key not there: not told of yet.
    fake.cloud(&["add", "relay", "jp", "--yes"]).unwrap();
    assert_eq!(fake.relays().len(), 3, "{:?}", fake.relays());
    fake.cloud(&["add", "relay", "eu", "--yes"]).unwrap();
    assert_eq!(fake.relays().len(), 4, "{:?}", fake.relays());
    fake.cloud(&["remove", "us", "--yes"]).unwrap();
    assert_eq!(fake.relays().len(), 3);
}

/// With no OpenTofu: said how to get one, never got unasked, and what a
/// download gives is not run unless it is the one released.
#[test]
fn an_opentofu_is_got_only_when_said_and_only_the_one_released() {
    let fake = Fake::new("get");
    std::fs::remove_file(fake.0.join("bin/tofu")).unwrap();
    let curl = "#!/bin/sh\necho \"$*\" >> \"$FAKE/curl.log\"\necho not a tofu\n";
    std::fs::write(fake.0.join("bin/curl"), curl).unwrap();
    let runs = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(fake.0.join("bin/curl"), runs).unwrap();
    fake.cloud(&["init", "--project", "mine", "--image"])
        .unwrap();
    let none = fake.cloud(&["add", "relay", "eu", "--yes"]);
    // (A machine with a tofu of its own in PATH would go on.)
    let none = none.unwrap_err();
    assert!(none.contains("imux cloud get-tofu"), "{none}");
    assert_eq!(fake.read("curl.log"), "", "--yes is not for this");
    let wrong = fake.cloud(&["get-tofu"]).unwrap_err();
    assert!(wrong.contains("thrown away"), "{wrong}");
    assert!(
        fake.read("curl.log")
            .contains("https://github.com/opentofu/")
    );
    assert!(!fake.on_disk("not a tofu"));
}

#[test]
fn what_cannot_be_is_refused_before_anything_is_asked_of_the_cloud() {
    let fake = Fake::new("refused");
    for args in [
        &["init", "--project", "mine"][..],
        &[
            "init",
            "--project",
            "mine",
            "--archive",
            "https://x/y.tar.gz",
        ],
        &[
            "init",
            "--project",
            "mine",
            "--archive",
            "http://x/y.tar.gz#00",
        ],
        &["init", "--project", "not-mine", "--image"],
    ] {
        fake.cloud(args).unwrap_err();
    }
    fake.cloud(&["init", "--project", "mine", "--image"])
        .unwrap();
    for place in ["mars", "=us-east1", "a=B", "far-too-long-a-name=us-east1"] {
        fake.cloud(&["add", "relay", place, "--yes"]).unwrap_err();
    }
    fake.cloud(&["remove", "eu", "--yes"]).unwrap_err();
    assert_eq!(fake.read("tofu.log"), "");
}
