//! The programs that do the work: OpenTofu, and Google's `gcloud`, which
//! has the person's login.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use imux_kernel::dirs;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::backend::Served;
use crate::kept::Records;

/// The servers as OpenTofu makes them, the files of `infra/gcp-relay`.
const FILES: [(&str, &str); 6] = [
    ("main.tf", include_str!("../gcp-relay/main.tf")),
    ("outputs.tf", include_str!("../gcp-relay/outputs.tf")),
    ("variables.tf", include_str!("../gcp-relay/variables.tf")),
    ("versions.tf", include_str!("../gcp-relay/versions.tf")),
    (
        "mesh.toml.tftpl",
        include_str!("../gcp-relay/mesh.toml.tftpl"),
    ),
    (
        "startup.sh.tftpl",
        include_str!("../gcp-relay/startup.sh.tftpl"),
    ),
];
/// The unit a server without the image is given.
const UNIT: (&str, &str) = (
    "image/salt/imux/imux-relay.service",
    include_str!("../gcp-relay/image/salt/imux/imux-relay.service"),
);
/// The state is imux's to keep.
const BACKEND: &str = "terraform {\n  backend \"http\" {}\n}\n";
const PLAN: &str = "plan";
/// Where OpenTofu puts a state it could not hand over.
const LEFT: &str = "errored.tfstate";

/// `program` found on `PATH`.
fn found(program: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(program))
        .find(|path| path.is_file())
}

/// What `command` prints, its errors shown to the person as they come.
fn printed(command: &mut Command, what: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    let out = command
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|err| format!("{what}: {err}"))?;
    if out.status.success() {
        Ok(Zeroizing::new(out.stdout))
    } else {
        Err(format!("{what} failed ({})", out.status))
    }
}

/// `gcloud`, logged in by the person.
#[derive(Debug, Clone)]
pub struct Gcloud(PathBuf);

impl Gcloud {
    /// The one on `PATH`.
    pub fn find() -> Result<Self, String> {
        found("gcloud").map(Self).ok_or_else(|| {
            "gcloud is not on PATH: install Google's CLI \
             (https://cloud.google.com/sdk/docs/install), then `gcloud auth login`"
                .to_owned()
        })
    }

    /// A token of the person's login, for an hour at most.
    pub fn token(&self) -> Result<Zeroizing<String>, String> {
        let out = printed(
            Command::new(&self.0).args(["auth", "print-access-token"]),
            "gcloud's login (`gcloud auth login`)",
        )?;
        let text = std::str::from_utf8(&out).map_err(|err| err.to_string())?;
        Ok(Zeroizing::new(text.trim().to_owned()))
    }

    /// Whether the login may see `project`.
    pub fn sees(&self, project: &str) -> Result<(), String> {
        printed(
            Command::new(&self.0).args([
                "projects",
                "describe",
                project,
                "--format=value(projectId)",
            ]),
            &format!("looking up project {project}"),
        )
        .map(drop)
    }

    /// Whether `secret` of `project` holds anything yet.
    pub fn holds(&self, project: &str, secret: &str) -> Result<bool, String> {
        let out = printed(
            Command::new(&self.0).args([
                "secrets",
                "versions",
                "list",
                secret,
                "--format=value(name)",
                &format!("--project={project}"),
            ]),
            &format!("looking into {secret}"),
        )?;
        Ok(!out.trim_ascii().is_empty())
    }

    /// `text` put in `secret` of `project`: from memory, by a pipe.
    pub fn keep(&self, project: &str, secret: &str, text: &[u8]) -> Result<(), String> {
        use std::io::Write as _;
        let said = |err: std::io::Error| format!("gcloud: {err}");
        let mut child = Command::new(&self.0)
            .args(["secrets", "versions", "add", secret, "--data-file=-"])
            .arg(format!("--project={project}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map_err(said)?;
        let written = child.stdin.take().map(|mut pipe| pipe.write_all(text));
        let status = child.wait().map_err(said)?;
        match written {
            Some(Ok(())) if status.success() => Ok(()),
            _ => Err(format!("{secret}: gcloud did not take the key ({status})")),
        }
    }
}

/// OpenTofu, in a folder of imux's own, its state in the database.
#[derive(Debug)]
pub struct Tofu {
    program: PathBuf,
    dir: PathBuf,
    records: Records,
    served: Served,
    token: Zeroizing<String>,
}

impl Tofu {
    /// The `tofu` on `PATH`, ready to work in `dir`.
    pub fn start(dir: &Path, records: &Records, token: Zeroizing<String>) -> Result<Self, String> {
        let program = found("tofu").ok_or(
            "tofu is not on PATH: install OpenTofu 1.6 or later (https://opentofu.org/docs/intro/install)",
        )?;
        let tofu = Self {
            program,
            dir: dir.to_owned(),
            records: records.clone(),
            served: Served::start(records.clone())?,
            token,
        };
        tofu.take_left()?;
        for (name, text) in FILES.into_iter().chain([UNIT, ("backend.tf", BACKEND)]) {
            tofu.write(name, text.as_bytes())?;
        }
        tofu.run(&["init", "-input=false", "-no-color"], true)?;
        Ok(tofu)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let path = self.dir.join(name);
        path.parent()
            .map_or(Ok(()), dirs::private_dir)
            .and_then(|()| dirs::write_whole(&path, bytes))
            .map_err(|err| format!("{}: {err}", path.display()))
    }

    /// A state OpenTofu could not hand over the last time, taken in: it
    /// is newer than the one kept.
    fn take_left(&self) -> Result<(), String> {
        let left = self.dir.join(LEFT);
        let text = match std::fs::read_to_string(&left) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(format!("{}: {err}", left.display())),
        };
        serde_json::from_str::<Value>(&text).map_err(|err| format!("{}: {err}", left.display()))?;
        self.records.keep_state(Some(&text))?;
        std::fs::remove_file(&left).map_err(|err| format!("{}: {err}", left.display()))
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        command
            .arg(format!("-chdir={}", self.dir.display()))
            .args(args)
            .env("TF_IN_AUTOMATION", "1")
            .env("GOOGLE_OAUTH_ACCESS_TOKEN", self.token.as_str())
            .envs(self.served.environment());
        // Options of the person's own OpenTofu work are not for this.
        for name in ["TF_CLI_ARGS", "TF_WORKSPACE", "TF_DATA_DIR"] {
            command.env_remove(name);
        }
        command
    }

    /// Runs OpenTofu, what it prints shown unless `quiet`.
    fn run(&self, args: &[&str], quiet: bool) -> Result<(), String> {
        let mut command = self.command(args);
        command.stdin(Stdio::null());
        if quiet {
            command.stdout(Stdio::null());
        }
        let status = command.status().map_err(|err| format!("tofu: {err}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("tofu {} failed ({status})", args[0]))
        }
    }

    /// What it would take to have what `variables` say, or with `away`
    /// nothing at all.
    pub fn plan(&self, variables: &Value, away: bool) -> Result<Value, String> {
        self.write("imux.auto.tfvars.json", variables.to_string().as_bytes())?;
        let out = format!("-out={PLAN}");
        let mut args = vec!["plan", "-input=false", "-no-color", out.as_str()];
        if away {
            args.push("-destroy");
        }
        self.run(&args, true)?;
        let shown = printed(
            &mut self.command(&["show", "-json", "-no-color", PLAN]),
            "tofu show",
        )?;
        serde_json::from_slice(&shown).map_err(|err| format!("tofu's plan: {err}"))
    }

    /// Does the plan made last, and nothing else.
    pub fn apply(&self) -> Result<(), String> {
        let done = self.run(&["apply", "-input=false", "-no-color", PLAN], false);
        // It says what was left to do then, not now.
        let _ = std::fs::remove_file(self.dir.join(PLAN));
        self.take_left()?;
        done
    }

    /// What the servers have to say of themselves.
    pub fn output(&self) -> Result<Value, String> {
        let out = printed(
            &mut self.command(&["output", "-json", "-no-color"]),
            "tofu output",
        )?;
        serde_json::from_slice(&out).map_err(|err| format!("tofu's output: {err}"))
    }
}
