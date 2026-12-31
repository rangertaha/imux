//! `imux cloud`: relays of this session's mesh on Google Cloud. Each
//! change is planned, shown and asked about, and only what was shown is
//! done.

use std::fs::File;
use std::io::{BufRead as _, IsTerminal as _, Write as _};
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use clap::Parser;
use imux_kernel::client::imux_program;
use imux_kernel::dirs;
use imux_mesh::identity::Keypair;
use serde_json::{Map, Value, json};

use crate::getting;
use crate::kept::{Records, Relay, Setup, Source};
use crate::plan::Changes;
use crate::tools::{self, Gcloud, Tofu};

/// What a relay is likely to cost. Google's list prices, which it changes.
const PRICE: &str = "each relay costs about $10 to $14 a month by region (server, address, disk), \
and $0.12 to $0.19 for each GiB it passes on: an estimate of December 2026, before tax and any \
free tier; see https://cloud.google.com/products/compute/pricing/general-purpose";

/// Regions by a short name.
const REGIONS: [(&str, &str); 9] = [
    ("us", "us-central1"),
    ("eu", "europe-west1"),
    ("asia", "asia-southeast1"),
    ("au", "australia-southeast1"),
    ("br", "southamerica-east1"),
    ("in", "asia-south1"),
    ("jp", "asia-northeast1"),
    ("uk", "europe-west2"),
    ("za", "africa-south1"),
];

/// Relays for your mesh on Google Cloud, made with OpenTofu.
///
/// Nothing is made, changed or removed before you have seen it and said yes.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// The session whose mesh it is [default: the one this runs in, else 0]
    #[arg(short = 't', long = "target", global = true)]
    session: Option<String>,
    /// The imux program [default: beside this one, else imux on PATH]
    #[arg(long, env = "IMUX_BIN", global = true)]
    imux: Option<PathBuf>,
    #[command(subcommand)]
    command: Cloud,
}

#[derive(Debug, clap::Subcommand)]
enum Cloud {
    /// Say which project the relays go in, and where their imux comes from
    ///
    /// They serve the nodes the session's CA certified. You log in with
    /// Google's own tool first (`gcloud auth login`): imux keeps no login
    Init {
        /// The Google Cloud project
        #[arg(long)]
        project: String,
        #[command(flatten)]
        from: From,
    },
    /// Download the OpenTofu it works with, for a machine that has none
    ///
    /// One version, checked against its published SHA-256, for imux alone:
    /// nothing is installed. In a terminal the other commands offer it
    GetTofu,
    /// Add relays
    Add {
        #[command(subcommand)]
        what: Add,
    },
    /// The relays there are
    #[command(visible_alias = "ls")]
    List,
    /// Take relays away
    Remove {
        /// Their names
        #[arg(required = true)]
        names: Vec<String>,
        /// Without asking
        #[arg(long)]
        yes: bool,
    },
    /// Take away everything it made
    Destroy {
        /// Without asking
        #[arg(long)]
        yes: bool,
    },
}

/// Where a server's imux comes from.
#[derive(Debug, clap::Args)]
#[group(required = true, multiple = false)]
struct From {
    /// The image made in the project with Packer (infra/gcp-relay/image)
    #[arg(long)]
    image: bool,
    /// A release's archive for Linux on x86-64: its https:// address, `#`
    /// and its SHA-256
    #[arg(long, value_name = "URL#SHA256")]
    archive: Option<String>,
}

#[derive(Debug, clap::Subcommand)]
enum Add {
    /// A relay in each place named: us, eu, asia, au, br, in, jp, uk, za, or
    /// NAME=REGION
    ///
    /// Run again to finish one that was interrupted.
    Relay {
        /// Where
        #[arg(required = true)]
        places: Vec<String>,
        /// Without asking
        #[arg(long)]
        yes: bool,
    },
}

/// Runs `imux cloud` with `args`.
#[must_use]
pub fn main(args: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    let cli = Cli::parse_from(args);
    let done = run(&cli);
    imux_state::kept::close();
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            imux_kernel::complain!("imux cloud: {why}");
            ExitCode::FAILURE
        }
    }
}

/// `text` as where a server's imux comes from.
fn source(from: &From) -> Result<Source, String> {
    let Some(archive) = &from.archive else {
        return Ok(Source::Image);
    };
    let (url, sha256) = archive
        .rsplit_once('#')
        .ok_or("--archive: the address, then # and its SHA-256")?;
    if !url.starts_with("https://") || !url.ends_with(".tar.gz") {
        return Err("--archive: an https:// address of a .tar.gz".to_owned());
    }
    let sha256 = sha256.to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("--archive: a SHA-256 is 64 hexadecimal digits".to_owned());
    }
    Ok(Source::Archive {
        url: url.to_owned(),
        sha256,
    })
}

/// A relay's name and region, as `place` says them.
fn placed(place: &str) -> Result<(String, String), String> {
    let (name, region) = match place.split_once('=') {
        Some((name, region)) => (name, region),
        None => REGIONS
            .into_iter()
            .find(|(short, _)| *short == place)
            .ok_or_else(|| format!("{place}: no place known by that name; say NAME=REGION"))?,
    };
    let word = |text: &str, most: usize| {
        !text.is_empty()
            && text.len() <= most
            && !text.starts_with('-')
            && !text.ends_with('-')
            && text
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    if !word(name, 12) || !word(region, 40) {
        return Err(format!(
            "{place}: a name (12 at most) and a region, of lowercase letters, digits and dashes"
        ));
    }
    Ok((name.to_owned(), region.to_owned()))
}

/// The session's node, asked by `imux call`.
struct Mesh<'a>(&'a Cli);

impl Mesh<'_> {
    fn call(&self, method: &str, params: &Value) -> Result<Value, String> {
        let mut command = Command::new(imux_program(self.0.imux.clone()));
        command.arg("call");
        if let Some(session) = &self.0.session {
            command.arg(format!("--target={session}"));
        }
        let out = command
            .args([method, &params.to_string()])
            .output()
            .map_err(|err| format!("imux: {err}"))?;
        if out.status.success() {
            serde_json::from_slice(&out.stdout).map_err(|err| format!("{method}: {err}"))
        } else {
            let said = String::from_utf8_lossy(&out.stderr);
            Err(said.trim().trim_start_matches("imux: ").to_owned())
        }
    }

    fn config(&self) -> Result<Value, String> {
        let mut said = self.call("mesh.config", &json!({})).map_err(|why| {
            format!("the mesh of a session is needed (imux new, imux mesh enable): {why}")
        })?;
        Ok(said["config"].take())
    }

    /// The addresses in `relays` named in the session's mesh.toml, those
    /// of the nodes `were` in place of what it had for them: whether its
    /// node takes them only at its next start.
    fn learns(&self, relays: &[String], were: &[String]) -> Result<bool, String> {
        let mut config = self.config()?;
        let kept = config["relays"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|at| !were.iter().any(|id| at.ends_with(&format!("/p2p/{id}"))))
            .map(str::to_owned);
        let now: Vec<String> = kept.chain(relays.iter().cloned()).collect();
        if config["relays"].as_array().into_iter().flatten().eq(&now) {
            return Ok(false);
        }
        config
            .as_object_mut()
            .ok_or("the session's mesh is not set up")?
            .insert("relays".to_owned(), json!(now));
        self.call("mesh.configure", &json!({ "config": config }))
            .map(|said| !said["restart"].is_null())
    }
}

/// What to do for the session's node to take its relays.
const RESTART: &str =
    "This session's node takes that at its next start: imux mesh stop; imux mesh start";

/// One `imux cloud` at work: no other meanwhile.
struct Work {
    records: Records,
    dir: PathBuf,
    _alone: File,
}

impl Work {
    fn start() -> Result<Self, String> {
        let folder = dirs::state_home()
            .ok_or("no HOME, no place for its records")?
            .join("imux");
        let dir = folder.join("cloud");
        dirs::private_dir(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        let path = dir.join("lock");
        let alone = dirs::private_file(&path, dirs::Private::Append)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        alone
            .try_lock()
            .map_err(|_| "another imux cloud is at work: wait for it".to_owned())?;
        Ok(Self {
            records: Records::open(&folder)?,
            dir,
            _alone: alone,
        })
    }

    fn setup(&self) -> Result<Setup, String> {
        self.records
            .setup()?
            .ok_or_else(|| "not set up yet: imux cloud init --project PROJECT …".to_owned())
    }

    /// The `tofu` on `PATH`, else the one downloaded, now if the person
    /// wants it.
    fn program(&self) -> Result<PathBuf, String> {
        if let Some(program) = tools::found("tofu").or_else(|| getting::here(&self.dir)) {
            return Ok(program);
        }
        let (address, _) = getting::archive()?;
        println!(
            "OpenTofu, which does the work, is not on this machine. imux can download version {} \
             and keep it for itself:\n  {address}",
            getting::VERSION
        );
        if !said_yes("Download it?")? {
            return Err(format!(
                "nothing done: imux cloud get-tofu downloads it, or install it: {}",
                getting::INSTALL
            ));
        }
        getting::get(&self.dir)
    }

    fn tofu(&self, gcloud: &Gcloud) -> Result<Tofu, String> {
        let program = self.program()?;
        let token = gcloud.token()?;
        imux_kernel::complain!(
            "getting OpenTofu ready (the first time it fetches its Google part) …"
        );
        Tofu::start(program, &self.dir, &self.records, token)
    }
}

/// What OpenTofu is told of `setup` and `relays`.
fn variables(setup: &Setup, relays: &[(String, Relay)]) -> Value {
    let relays: Map<String, Value> = relays
        .iter()
        .map(|(name, relay)| {
            let is = json!({ "region": relay.region, "id": relay.id });
            (name.clone(), is)
        })
        .collect();
    let mut all = json!({
        "project_id": setup.project,
        "relays": relays,
        "ca_root": setup.root,
    });
    if let Source::Archive { url, sha256 } = &setup.source {
        all["imux"] = json!({ "url": url, "sha256": sha256 });
    }
    all
}

/// Whether the person answers `question` with "yes"; not without a
/// terminal to ask at.
fn said_yes(question: &str) -> Result<bool, String> {
    let input = std::io::stdin();
    if !input.is_terminal() {
        return Ok(false);
    }
    print!("\n{question} Only \"yes\" does it: ");
    std::io::stdout().flush().map_err(|err| err.to_string())?;
    let said = input.lock().lines().next();
    Ok(matches!(said, Some(Ok(said)) if said.trim() == "yes"))
}

/// Whether the person says yes to `changes`, once they have seen them.
fn agreed(changes: &Changes, project: &str, price: bool, yes: bool) -> Result<(), String> {
    println!("In Google Cloud project {project}:");
    print!("{}", changes.said());
    if price {
        println!("\n{PRICE}");
    }
    if yes {
        return Ok(());
    }
    if said_yes("Do this?")? {
        Ok(())
    } else {
        Err("nothing done: it takes a \"yes\" in a terminal, or --yes".to_owned())
    }
}

/// The place of relay `name`'s key in the cloud's secret store.
fn secret(name: &str) -> String {
    format!("imux-relay-{name}-node-key")
}

fn get_tofu() -> Result<(), String> {
    let work = Work::start()?;
    let at = match getting::here(&work.dir) {
        Some(at) => at,
        None => getting::get(&work.dir)?,
    };
    println!("OpenTofu {}: {}", getting::VERSION, at.display());
    Ok(())
}

fn init(cli: &Cli, project: &str, from: &From) -> Result<(), String> {
    let source = source(from)?;
    let config = Mesh(cli).config()?;
    let root = config["ca"]["root"].as_str().ok_or(
        "the session's mesh has no CA, by which the relays know whom to serve: \
         see infra/local/README.md, or https://github.com/Rangertaha/imux/blob/main/docs/pki.md",
    )?;
    let gcloud = Gcloud::find()?;
    gcloud.sees(project)?;
    let work = Work::start()?;
    if let Some(was) = work.records.setup()?
        && was.project != project
        && !work.records.relays()?.is_empty()
    {
        return Err(format!(
            "there are relays in {}: imux cloud destroy takes them away first",
            was.project
        ));
    }
    work.records.keep_setup(&Setup {
        project: project.to_owned(),
        source,
        root: root.to_owned(),
    })?;
    println!("set up for {project}; next: imux cloud add relay eu us");
    Ok(())
}

/// The addresses `tofu output` gives for `relays`.
fn addresses(output: &Value, relays: &[(String, Relay)]) -> Vec<String> {
    relays
        .iter()
        .flat_map(|(name, _)| {
            output["relays"]["value"][name]
                .as_array()
                .into_iter()
                .flatten()
        })
        .filter_map(|at| at.as_str().map(str::to_owned))
        .collect()
}

fn add(cli: &Cli, places: &[String], yes: bool) -> Result<(), String> {
    let mut wanted: Vec<(String, String)> = Vec::new();
    for place in places {
        let (name, region) = placed(place)?;
        // A second key for one relay: never the one it was given.
        if wanted.iter().any(|(there, _)| *there == name) {
            return Err(format!("{name} is named twice"));
        }
        wanted.push((name, region));
    }
    let work = Work::start()?;
    let setup = work.setup()?;
    // Asked before anything is paid for.
    let _ = Mesh(cli).config()?;
    let mut relays = work.records.relays()?;
    let mut keys = Vec::new();
    for (name, region) in wanted {
        let there = relays.iter().position(|(is, _)| *is == name);
        if let Some((_, relay)) = there.map(|at| &relays[at]) {
            if relay.region != region {
                return Err(format!(
                    "{name} is in {}: remove it first, or give the new one another name",
                    relay.region
                ));
            }
            if relay.keyed {
                continue;
            }
        }
        let key = Keypair::generate_ed25519();
        let relay = Relay {
            region,
            id: key.public().to_peer_id().to_string(),
            keyed: false,
        };
        match there {
            Some(at) => relays[at].1 = relay,
            None => relays.push((name.clone(), relay)),
        }
        keys.push((name, key));
    }
    let gcloud = Gcloud::find()?;
    let tofu = work.tofu(&gcloud)?;
    let changes = Changes::of(&tofu.plan(&variables(&setup, &relays), false)?)?;
    if !changes.none() {
        agreed(&changes, &setup.project, true, yes)?;
    }
    // Before they are made: one interrupted is known, and finished or
    // taken away by the next command.
    for (name, relay) in &relays {
        if !relay.keyed {
            work.records.keep_relay(name, relay)?;
        }
    }
    // With nothing to change too: the relays' IDs, which it hands back.
    tofu.apply()?;
    for (name, key) in keys {
        let secret = secret(&name);
        if gcloud.holds(&setup.project, &secret)? {
            // One of an interrupted run's, whose ID is no longer known.
            return Err(format!(
                "{name}: its key was put there before, and imux did not live to note it: \
                 imux cloud remove {name}, then add it again"
            ));
        }
        let text = key.to_protobuf_encoding().map_err(|err| err.to_string())?;
        gcloud.keep(&setup.project, &secret, &text)?;
        if let Some((_, relay)) = relays.iter_mut().find(|(is, _)| *is == name) {
            relay.keyed = true;
            work.records.keep_relay(&name, relay)?;
        }
    }
    let untold = work.records.untold()?;
    let ids: Vec<String> = relays
        .iter()
        .map(|(_, relay)| relay.id.clone())
        .chain(untold.iter().map(|(id, _)| id.clone()))
        .collect();
    // One not finished has an ID it will not keep: told of once it is.
    let finished: Vec<(String, Relay)> = relays
        .into_iter()
        .filter(|(_, relay)| relay.keyed)
        .collect();
    let at = addresses(&tofu.output()?, &finished);
    let restart = Mesh(cli).learns(&at, &ids).map_err(|why| {
        format!("the relays are made, but this session did not learn them (run it again): {why}")
    })?;
    work.records.told(&untold)?;
    println!("\nThis session's mesh.toml names them. On each other node:\n\nrelays = [");
    for at in &at {
        println!("  \"{at}\",");
    }
    println!("]\n\nA relay takes a few minutes to start the first time.");
    if restart {
        println!("{RESTART}");
    }
    Ok(())
}

fn list(work: &Work) -> Result<(), String> {
    let setup = work.setup()?;
    let relays = work.records.relays()?;
    println!("Google Cloud project {}", setup.project);
    if relays.is_empty() {
        println!("no relays: imux cloud add relay eu us");
    }
    for (name, relay) in relays {
        let state = if relay.keyed {
            ""
        } else {
            "  not finished: add it again"
        };
        println!("{name:<12} {:<24} {}{state}", relay.region, relay.id);
    }
    Ok(())
}

/// Takes relays `names` away, or with none everything.
fn remove(cli: &Cli, names: Option<&[String]>, yes: bool) -> Result<(), String> {
    let work = Work::start()?;
    let relays = work.records.relays()?;
    let untold = work.records.untold()?;
    if names.is_none() && relays.is_empty() && untold.is_empty() {
        println!("no relays: nothing to take away");
        return Ok(());
    }
    let there = |name: &String| relays.iter().any(|(is, _)| is == name);
    if let Some(name) = names
        .into_iter()
        .flatten()
        .find(|name| !there(name) && !untold.iter().any(|(_, is)| is == *name))
    {
        return Err(format!("no relay {name}: imux cloud list"));
    }
    // With all of them gone already, only the session is left to tell.
    let to_go = match names {
        Some(names) => names.iter().any(there),
        None => !relays.is_empty(),
    };
    if to_go {
        take_away(&work, relays, names, yes)?;
        println!("gone from Google Cloud");
    }
    let untold = work.records.untold()?;
    let ids: Vec<String> = untold.iter().map(|(id, _)| id.clone()).collect();
    let restart = Mesh(cli).learns(&[], &ids).map_err(|why| {
        format!("this session's mesh.toml still names them, run this again to finish: {why}")
    })?;
    work.records.told(&untold)?;
    if restart {
        println!("{RESTART}");
    }
    Ok(())
}

/// The servers of those of `relays` that `names` names (none: of all)
/// taken away, and noted as gone.
fn take_away(
    work: &Work,
    relays: Vec<(String, Relay)>,
    names: Option<&[String]>,
    yes: bool,
) -> Result<(), String> {
    let setup = work.setup()?;
    let (gone, left): (Vec<_>, Vec<_>) = relays
        .into_iter()
        .partition(|(is, _)| names.is_none_or(|names| names.contains(is)));
    let gcloud = Gcloud::find()?;
    let tofu = work.tofu(&gcloud)?;
    // With no relay left the rest has nothing to be for.
    let away = left.is_empty();
    let said = if away { &gone } else { &left };
    let changes = Changes::of(&tofu.plan(&variables(&setup, said), away)?)?;
    if changes.makes_a_server()
        && let Some((name, _)) = left.iter().find(|(_, relay)| !relay.keyed)
    {
        return Err(format!(
            "{name} is not finished, and this would make its server: \
             remove it too, or add it again first"
        ));
    }
    if !changes.none() {
        agreed(&changes, &setup.project, false, yes)?;
    }
    tofu.apply()?;
    gone.iter()
        .try_for_each(|(name, relay)| work.records.relay_gone(name, relay))
}

fn run(cli: &Cli) -> Result<(), String> {
    match &cli.command {
        Cloud::Init { project, from } => init(cli, project, from),
        Cloud::GetTofu => get_tofu(),
        Cloud::Add {
            what: Add::Relay { places, yes },
        } => add(cli, places, *yes),
        Cloud::List => list(&Work::start()?),
        Cloud::Remove { names, yes } => remove(cli, Some(names), *yes),
        Cloud::Destroy { yes } => remove(cli, None, *yes),
    }
}
