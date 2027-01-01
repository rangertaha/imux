//! A fleet: the machines imux reaches, named and tagged: servers over
//! SSH, Kubernetes pods (`kubectl exec`), Docker containers (`docker
//! exec`).
//!
//! The inventory (`~/.config/imux/fleet.toml`):
//!
//! ```toml
//! [node.web1]
//! ssh = "deploy@web1.example.com"   # what `ssh` takes: user@host, an alias
//! tags = ["web", "prod"]
//!
//! [node.api]
//! kube = { pod = "api-0", context = "prod", namespace = "web", container = "app" }
//! tags = ["k8s"]
//!
//! [node.dev]
//! docker = "dev-db"                 # a container's name
//!
//! # Nodes found, not written: each Host of ~/.ssh/config (no patterns);
//! # the running pods a selector finds, as prod/POD; running containers,
//! # as docker/NAME. A node written above wins over one found.
//! [source.ssh]
//! tags = ["ssh"]
//! [source.kube.prod]
//! context = "prod"
//! namespace = "web"
//! selector = "app=api"
//! container = "app"
//! [source.docker]
//! filter = "label=env=dev"
//! ```
//!
//! A selector names nodes: `web1`, `web1,db1`, `tag:web`, `tag:web+prod`
//! (every tag), `all`.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

pub mod cli;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};

use serde::Deserialize;

/// A word passed to `ssh`, `kubectl`, `docker` or `imux mesh` as an
/// argument of its own (a host, a pod, a context, a container, a peer):
/// made only by [`Word::new`], which refuses one that is empty, has
/// spaces around it or a control character, or starts with `-` (taken
/// for an option: `-oProxyCommand=...`). Every such field is a `Word`, so
/// none reaches a program unchecked, whatever its source.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Word(String);

impl Word {
    /// `word`, checked.
    pub fn new(word: impl Into<String>) -> Result<Self, String> {
        let word = word.into();
        if word.trim().is_empty() {
            Err("an empty name".to_owned())
        } else if word.trim().len() != word.len() {
            Err(format!("{word:?}: spaces around a name"))
        } else if word.chars().any(char::is_control) {
            Err(format!("{word:?}: a control character in a name"))
        } else if word.starts_with('-') {
            Err(format!("{word}: not a name (it starts with -)"))
        } else {
            Ok(Self(word))
        }
    }
}

impl TryFrom<String> for Word {
    type Error = String;

    fn try_from(word: String) -> Result<Self, String> {
        Self::new(word)
    }
}

impl std::ops::Deref for Word {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for Word {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Word {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A Kubernetes pod.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kube {
    /// The pod.
    pub pod: Word,
    /// The kubeconfig context [default: the current one].
    #[serde(default)]
    pub context: Option<Word>,
    /// Its namespace [default: the context's].
    #[serde(default)]
    pub namespace: Option<Word>,
    /// The container [default: the pod's first].
    #[serde(default)]
    pub container: Option<Word>,
}

/// How a node is reached: one way, never none or two, by type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Way {
    /// What `ssh` takes to reach it.
    Ssh(Word),
    /// The pod it is.
    Kube(Kube),
    /// The container it is, by name.
    Docker(Word),
    /// The mesh peer it is, by its name in mesh.toml (`imux mesh run`).
    Mesh(Word),
}

impl Way {
    /// The one way of the four written (`ssh`, `kube`, `docker`, `mesh`):
    /// an error when none is, or more than one.
    fn one_of(
        ssh: Option<Word>,
        kube: Option<Kube>,
        docker: Option<Word>,
        mesh: Option<Word>,
    ) -> Result<Self, String> {
        let mut ways = [
            ssh.map(Self::Ssh),
            kube.map(Self::Kube),
            docker.map(Self::Docker),
            mesh.map(Self::Mesh),
        ]
        .into_iter()
        .flatten();
        match (ways.next(), ways.next()) {
            (None, _) => Err("no ssh, kube, docker or mesh".to_owned()),
            (Some(way), None) => Ok(way),
            (Some(_), Some(_)) => Err("one of ssh, kube, docker, mesh".to_owned()),
        }
    }
}

/// A machine, reached one [`Way`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "Written")]
pub struct Node {
    /// How it is reached.
    pub way: Way,
    /// Its tags.
    pub tags: Vec<String>,
    /// More options for the program reaching it (`-p 2222`, `-J
    /// bastion` for ssh; `-u root` for docker): the inventory's only,
    /// as the person wrote them, never a source's.
    pub options: Vec<String>,
}

impl Node {
    /// A node reached `way`, with `tags` and no options.
    #[must_use]
    pub const fn new(way: Way, tags: Vec<String>) -> Self {
        Self {
            way,
            tags,
            options: Vec::new(),
        }
    }
}

/// A node as the inventory writes it: one of `ssh`, `kube`, `docker`,
/// `mesh`, made a [`Way`] as it is read.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    #[serde(default)]
    ssh: Option<Word>,
    #[serde(default)]
    kube: Option<Kube>,
    #[serde(default)]
    docker: Option<Word>,
    #[serde(default)]
    mesh: Option<Word>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    options: Vec<String>,
}

impl TryFrom<Written> for Node {
    type Error = String;

    fn try_from(written: Written) -> Result<Self, String> {
        Ok(Self {
            way: Way::one_of(written.ssh, written.kube, written.docker, written.mesh)?,
            tags: written.tags,
            options: written.options,
        })
    }
}

impl Node {
    /// The one door every node comes in by, from the inventory and from
    /// each source alike: a name a selector can give (its way is one by
    /// type, its words `Word`s, checked as they were read).
    fn check(name: &str) -> Result<(), String> {
        if name.trim().is_empty() {
            return Err("a node with no name".to_owned());
        }
        // A name a selector can give: `select` splits on commas, trims
        // and takes the quotes off, and takes `all` and `tag:` for itself.
        if name.contains([',', '"'])
            || name.trim() != name
            || name == "all"
            || name.starts_with("tag:")
        {
            return Err(format!(
                "node {name:?}: not a name a selector can give (a comma, a double quote, spaces around it, all or tag:)"
            ));
        }
        // A name is shown (a pane's name, the bar, a list): a control
        // character there would be a terminal's escape sequence.
        if name.chars().any(char::is_control) {
            return Err(format!("node {name:?}: a control character in a name"));
        }
        Ok(())
    }

    /// Its tags, checked as a name is for what a terminal would take as
    /// an escape sequence: each is shown (`fleet.nodes`, `:fleet nodes`).
    fn check_tags(&self) -> Result<(), String> {
        match self
            .tags
            .iter()
            .find(|tag| tag.chars().any(char::is_control))
        {
            Some(tag) => Err(format!("tag {tag:?}: a control character in a tag")),
            None => Ok(()),
        }
    }

    /// How it is reached: `ssh`, `kube`, `docker` or `mesh`, and where.
    #[must_use]
    pub fn via(&self) -> (&'static str, String) {
        match &self.way {
            Way::Kube(kube) => {
                let mut at = kube.pod.to_string();
                if let Some(namespace) = &kube.namespace {
                    at = format!("{namespace}/{at}");
                }
                if let Some(context) = &kube.context {
                    at = format!("{context}:{at}");
                }
                ("kube", at)
            }
            Way::Docker(container) => ("docker", container.to_string()),
            Way::Mesh(peer) => ("mesh", peer.to_string()),
            Way::Ssh(host) => ("ssh", host.to_string()),
        }
    }
}

/// `~/.ssh/config`'s hosts as nodes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshSource {
    /// The config read [default: `~/.ssh/config`].
    #[serde(default)]
    pub config: Option<String>,
    /// Tags each node gets [default: `ssh`].
    #[serde(default)]
    pub tags: Option<Vec<String>>,
}

/// A namespace's running pods as nodes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KubeSource {
    /// The kubeconfig context [default: the current one].
    #[serde(default)]
    pub context: Option<Word>,
    /// The namespace [default: the context's].
    #[serde(default)]
    pub namespace: Option<Word>,
    /// A label selector (`app=api`).
    #[serde(default)]
    pub selector: Option<Word>,
    /// The container each pod's node reaches [default: the pod's first].
    #[serde(default)]
    pub container: Option<Word>,
    /// Tags each pod gets, with `kube` and the source's name.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Running Docker containers as nodes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DockerSource {
    /// What `docker ps --filter` takes (`label=env=dev`).
    #[serde(default)]
    pub filter: Option<Word>,
    /// Tags each container gets, with `docker`.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// A program printing nodes, a JSON object a line: `{"node": "web1",
/// "ssh": "10.0.0.5", "tags": ["aws"]}` (or `kube`, `docker` as in the
/// inventory): a cloud's inventory, a script of your own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSource {
    /// The program and its arguments.
    pub command: Vec<String>,
    /// Tags each node gets, with the source's name.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// A line a command source printed: how a node is reached and its tags,
/// never `options`. What a source prints is data, not trusted as the
/// inventory is: an option there (`-oProxyCommand=...`) would run a
/// program here, so a source cannot give one, and a key it does not
/// know is refused, not dropped.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Printed {
    node: String,
    #[serde(default)]
    ssh: Option<Word>,
    #[serde(default)]
    kube: Option<Kube>,
    #[serde(default)]
    docker: Option<Word>,
    #[serde(default)]
    mesh: Option<Word>,
    #[serde(default)]
    tags: Vec<String>,
}

impl Printed {
    /// Its name, and the node it names (no options, ever).
    fn into_node(self) -> (String, Found) {
        let way = Way::one_of(self.ssh, self.kube, self.docker, self.mesh);
        (self.node, way.map(|way| Node::new(way, self.tags)))
    }
}

/// Where nodes are found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sources {
    /// `~/.ssh/config`'s hosts.
    #[serde(default)]
    pub ssh: Option<SshSource>,
    /// Pods, by the source's name (its nodes' prefix).
    #[serde(default)]
    pub kube: BTreeMap<String, KubeSource>,
    /// Running containers.
    #[serde(default)]
    pub docker: Option<DockerSource>,
    /// Programs printing nodes, by the source's name.
    #[serde(default)]
    pub command: BTreeMap<String, CommandSource>,
}

impl Sources {
    /// Whether source `name` (`kube.prod`, `docker`) is written here as in
    /// `other`.
    fn same(&self, other: &Self, name: &str) -> bool {
        match name.split_once('.') {
            Some(("kube", name)) => self.kube.get(name) == other.kube.get(name),
            Some(("command", name)) => self.command.get(name) == other.command.get(name),
            _ if name == "docker" => self.docker == other.docker,
            _ => name == "ssh" && self.ssh == other.ssh,
        }
    }
}

/// The fleet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fleet {
    /// The nodes, by name.
    #[serde(default, rename = "node")]
    pub nodes: BTreeMap<String, Node>,
    /// Where more are found.
    #[serde(default, rename = "source")]
    pub sources: Sources,
    /// The imux a `mesh` node is reached by: the one running, as
    /// [`load`] finds it (`imux_program`), so a session run from a build
    /// never reaches its nodes with another imux on the path. None:
    /// `imux`.
    #[serde(skip)]
    pub imux: Option<String>,
    /// The source that found each node not in the inventory.
    #[serde(skip)]
    pub from: BTreeMap<String, String>,
    /// The sources that did not answer: their nodes may be missing.
    #[serde(skip)]
    pub failed: Vec<String>,
}

/// A line typed after a verb (`:fleet run web1, db1 echo hi`) split into
/// the selector it begins with and what follows: the selector goes on
/// past a space after a `,` or a `+` (`web1, db1`, `tag:web+ prod`) and
/// through double quotes (`"my host",db1`, a name with a space in it),
/// and ends at the first other space. The one place a selector is told
/// from the command after it.
#[must_use]
pub fn split_selector(line: &str) -> (&str, &str) {
    let line = line.trim_start();
    let mut quoted = false;
    // After a `,` or a `+`: a space there goes on with the selector.
    let mut joined = false;
    for (at, c) in line.char_indices() {
        match c {
            '"' => {
                quoted = !quoted;
                joined = false;
            }
            _ if quoted => {}
            ',' | '+' => joined = true,
            c if c.is_whitespace() => {
                if !joined {
                    return (&line[..at], line[at..].trim_start());
                }
            }
            _ => joined = false,
        }
    }
    (line, "")
}

/// Tag `tag` to give a node, one `tag:` can name: a selector splits tags
/// on `+`, trims each and takes its quotes off.
pub fn a_tag(tag: &str) -> Result<String, String> {
    if tag.is_empty() || unquoted(tag) != tag || tag.contains('+') {
        return Err(
            "not a tag a selector can give (empty, a +, quotes or spaces around it)".into(),
        );
    }
    Ok(tag.to_owned())
}

/// A name or a tag as a selector gives it: trimmed, and out of the
/// double quotes it may be written in (`"my host"`).
#[must_use]
pub fn unquoted(name: &str) -> &str {
    let name = name.trim();
    name.strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(name)
}

/// Runs a program (its words) and gives what it printed.
/// What a source's thread found: its error when the thread panicked.
/// One asked on this thread, no other to be had, has its answer already.
fn joined<T>(
    asked: Result<std::thread::ScopedJoinHandle<'_, Result<T, String>>, Result<T, String>>,
) -> Result<T, String> {
    asked.map_or_else(
        |answer| answer,
        |handle| {
            handle
                .join()
                .unwrap_or_else(|_| Err("its thread panicked".to_owned()))
        },
    )
}

/// Runs a source's program: shared by the sources' threads, each asked
/// at once (one that hangs costs the others nothing).
pub type Runner<'a> = &'a (dyn Fn(&[String]) -> Result<String, String> + Sync);

impl Fleet {
    /// Reads an inventory written in TOML.
    pub fn read(text: &str) -> Result<Self, String> {
        let fleet: Self = toml::from_str(text).map_err(|err| err.to_string())?;
        for (name, node) in &fleet.nodes {
            Node::check(name)?;
            node.check_tags()
                .map_err(|err| format!("node {name}: {err}"))?;
        }
        Ok(fleet)
    }

    /// What every source (kube, docker, command) said: each asked at
    /// once, on a thread of its own, so the slowest decides how long
    /// finding takes, not their sum.
    #[expect(clippy::type_complexity, reason = "each kind of source's answers")]
    fn ask_sources(
        &self,
        run: Runner<'_>,
    ) -> (
        Vec<Result<Vec<(String, Found)>, String>>,
        Option<Result<String, String>>,
        Vec<Result<String, String>>,
    ) {
        // Every source asked at once, each on a thread of its own: the
        // slowest decides how long finding takes, not their sum.
        let docker_words = self.sources.docker.as_ref().map(|source| {
            let mut words: Vec<String> = ["docker", "ps", "--format", "{{.Names}}"]
                .map(str::to_owned)
                .to_vec();
            push_flag(&mut words, "--filter", source.filter.as_ref());
            words
        });
        std::thread::scope(|scope| {
            let kube: Vec<_> = self
                .sources
                .kube
                .iter()
                .map(|(name, source)| {
                    imux_kernel::process::scoped(scope, move || kube_pods(name, source, run))
                })
                .collect();
            let docker = docker_words
                .as_ref()
                .map(|words| imux_kernel::process::scoped(scope, move || run(words)));
            let commands: Vec<_> = self
                .sources
                .command
                .values()
                .map(|source| imux_kernel::process::scoped(scope, move || run(&source.command)))
                .collect();
            (
                kube.into_iter().map(joined).collect::<Vec<_>>(),
                docker.map(joined),
                commands.into_iter().map(joined).collect::<Vec<_>>(),
            )
        })
    }

    /// Adds the nodes the sources find: `ssh_config` is the SSH config's
    /// text (when there is one), `run` runs `kubectl` and `docker`. A
    /// node of the same name already there is kept. What a source could
    /// not do is told, not failed on.
    pub fn find(&mut self, ssh_config: Option<&str>, run: Runner<'_>) -> Vec<String> {
        // What each source found, by the source: every one let in by the
        // one door below, as the inventory's nodes are.
        let mut found: Vec<(String, String, Found)> = Vec::new();
        let mut said = Vec::new();
        if let (Some(source), Some(config)) = (&self.sources.ssh, ssh_config) {
            let tags = source
                .tags
                .clone()
                .unwrap_or_else(|| vec!["ssh".to_owned()]);
            for host in ssh_hosts(config) {
                let node =
                    Word::new(host.clone()).map(|host| Node::new(Way::Ssh(host), tags.clone()));
                found.push(("ssh".to_owned(), host, node));
            }
        }
        let (kube, docker, commands) = self.ask_sources(run);
        for ((name, _), pods) in self.sources.kube.iter().zip(kube) {
            match pods {
                Ok(pods) => found.extend(
                    pods.into_iter()
                        .map(|(pod, node)| (format!("kube.{name}"), pod, node)),
                ),
                Err(err) => {
                    said.push(format!("source kube.{name}: {err}"));
                    self.failed.push(format!("kube.{name}"));
                }
            }
        }
        if let (Some(source), Some(names)) = (&self.sources.docker, docker) {
            match names {
                Ok(names) => {
                    for container in names.lines().map(str::trim).filter(|n| !n.is_empty()) {
                        let mut tags = vec!["docker".to_owned()];
                        tags.extend(source.tags.iter().cloned());
                        let node = Word::new(container)
                            .map(|container| Node::new(Way::Docker(container), tags));
                        found.push(("docker".to_owned(), format!("docker/{container}"), node));
                    }
                }
                Err(err) => {
                    said.push(format!("source docker: {err}"));
                    self.failed.push("docker".to_owned());
                }
            }
        }
        for ((name, source), printed) in self.sources.command.iter().zip(commands) {
            match printed {
                Ok(printed) => {
                    for line in printed.lines().filter(|line| !line.trim().is_empty()) {
                        match serde_json::from_str::<Printed>(line) {
                            Ok(printed) => {
                                let (id, node) = printed.into_node();
                                let node = node.map(|mut node| {
                                    node.tags.push(name.clone());
                                    node.tags.extend(source.tags.iter().cloned());
                                    node
                                });
                                found.push((format!("command.{name}"), id, node));
                            }
                            Err(err) => said.push(format!("source command.{name}: {err}: {line}")),
                        }
                    }
                }
                Err(err) => {
                    said.push(format!("source command.{name}: {err}"));
                    self.failed.push(format!("command.{name}"));
                }
            }
        }
        // A name the inventory has: the inventory's node, as the person
        // wrote it. A name two sources found: the first's, and told.
        let mut by: BTreeMap<String, String> = BTreeMap::new();
        for (source, name, node) in found {
            let node = node
                .map_err(|err| format!("node {name}: {err}"))
                .and_then(|node| Node::check(&name).map(|()| node))
                .and_then(|node| {
                    node.check_tags()
                        .map(|()| node)
                        .map_err(|err| format!("node {name:?}: {err}"))
                });
            let node = match node {
                Ok(node) => node,
                Err(err) => {
                    said.push(format!("source {source}: {err}"));
                    continue;
                }
            };
            if let Some(first) = by.get(&name) {
                said.push(format!(
                    "source {source}: node {name}: found by source {first} too, kept as it found it"
                ));
            } else if let std::collections::btree_map::Entry::Vacant(slot) =
                self.nodes.entry(name.clone())
            {
                slot.insert(node);
                by.insert(name, source);
            }
        }
        self.from = by;
        said
    }

    /// The nodes the sources that did not answer this time had found in
    /// `before`, kept: a source down a moment has not lost its nodes. One
    /// written anew since is another: never the nodes of the last under
    /// its name.
    pub fn keep_from(&mut self, before: Self) {
        for (name, node) in before.nodes {
            if let Some(source) = before.from.get(&name)
                && self.failed.contains(source)
                && self.sources.same(&before.sources, source)
                && !self.nodes.contains_key(&name)
            {
                self.from.insert(name.clone(), source.clone());
                self.nodes.insert(name, node);
            }
        }
    }

    /// There is no node `name`, or none known while a source is silent.
    fn no_node(&self, name: &str) -> String {
        if self.failed.is_empty() {
            format!("no node {name}")
        } else {
            self.none(&format!("no node {name} known"))
        }
    }

    /// `why` there is none, and the sources that may have one.
    fn none(&self, why: &str) -> String {
        if self.failed.is_empty() {
            why.to_owned()
        } else {
            format!("{why}: {} did not answer", self.failed.join(", "))
        }
    }

    /// The nodes `selector` names, in order, each once (a run is a pane
    /// a node: a node named twice would open two panes under one name):
    /// names (`a,b`), tags (`tag:web`, `tag:web+prod` for every tag), or
    /// `all`.
    pub fn select(&self, selector: &str) -> Result<Vec<String>, String> {
        let selector = selector.trim();
        if selector == "all" {
            if self.nodes.is_empty() {
                return Err(self.none("no node: the inventory and its sources have none"));
            }
            return Ok(self.nodes.keys().cloned().collect());
        }
        if let Some(tags) = selector.strip_prefix("tag:") {
            let tags: Vec<&str> = tags.split('+').map(unquoted).collect();
            let found: Vec<String> = self
                .nodes
                .iter()
                .filter(|(_, node)| {
                    tags.iter()
                        .all(|tag| node.tags.iter().any(|has| has == tag))
                })
                .map(|(name, _)| name.clone())
                .collect();
            if found.is_empty() {
                return Err(self.none(&format!("no node is tagged {}", tags.join(" and "))));
            }
            return Ok(found);
        }
        let mut seen = std::collections::BTreeSet::new();
        let named: Vec<String> = selector
            .split(',')
            .map(unquoted)
            .filter(|name| !name.is_empty() && seen.insert(*name))
            .map(|name| {
                if self.nodes.contains_key(name) {
                    Ok(name.to_owned())
                } else {
                    Err(self.no_node(name))
                }
            })
            .collect::<Result<_, _>>()?;
        if named.is_empty() {
            return Err("no node named: give names, tag:TAG or all".to_owned());
        }
        Ok(named)
    }

    /// The command reaching node `name`: with a terminal (`tty`) for a
    /// shell or a program that draws, `command` (a shell line) run there;
    /// a login shell when none.
    pub fn reach(
        &self,
        name: &str,
        command: Option<&str>,
        tty: bool,
    ) -> Result<Vec<String>, String> {
        let node = self.nodes.get(name).ok_or_else(|| self.no_node(name))?;
        // In a pod or a container: the line by its shell; a login shell
        // (bash when there is one) when none.
        let shell_line = || {
            vec![
                "sh".to_owned(),
                "-c".to_owned(),
                command.map_or_else(
                    || "command -v bash >/dev/null && exec bash -l || exec sh -l".to_owned(),
                    str::to_owned,
                ),
            ]
        };
        let interactive = if tty { "-it" } else { "-i" }.to_owned();
        let words = match &node.way {
            Way::Kube(kube) => {
                let mut words = vec!["kubectl".to_owned()];
                push_flag(&mut words, "--context", kube.context.as_ref());
                push_flag(&mut words, "-n", kube.namespace.as_ref());
                words.extend(["exec".to_owned(), interactive, kube.pod.to_string()]);
                push_flag(&mut words, "-c", kube.container.as_ref());
                words.extend(node.options.iter().cloned());
                words.push("--".to_owned());
                words.extend(shell_line());
                words
            }
            Way::Docker(container) => {
                let mut words = vec!["docker".to_owned(), "exec".to_owned(), interactive];
                words.extend(node.options.iter().cloned());
                words.push(container.to_string());
                words.extend(shell_line());
                words
            }
            Way::Mesh(peer) => {
                // A pane of its own on that node's session, over the mesh.
                let imux = self.imux.clone().unwrap_or_else(|| "imux".to_owned());
                let mut words = vec![imux, "mesh".to_owned(), "run".to_owned()];
                if tty {
                    words.push("--tty".to_owned());
                }
                words.extend(node.options.iter().cloned());
                words.extend([peer.to_string(), "--".to_owned()]);
                words.extend(shell_line());
                words
            }
            Way::Ssh(host) => {
                let mut words = vec!["ssh".to_owned()];
                if tty {
                    words.push("-t".to_owned());
                }
                words.extend(node.options.iter().cloned());
                // The destination after `--`: never taken for an option.
                words.extend(["--".to_owned(), host.to_string()]);
                if let Some(command) = command {
                    words.push(command.to_owned());
                }
                words
            }
        };
        Ok(words)
    }

    /// `words` run on node `name` in folder `cwd` (when given), with a
    /// terminal: the command a pane runs.
    pub fn remote(
        &self,
        name: &str,
        words: &[String],
        cwd: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let mut line = words
            .iter()
            .map(|word| quote(word))
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(cwd) = cwd {
            line = format!("cd {} && {line}", quote_dir(cwd));
        }
        self.reach(name, Some(&line), true)
    }
}

/// `flag` and its value, when there is one: only a [`Word`], so no value
/// is taken for an option of its own.
fn push_flag(words: &mut Vec<String>, flag: &str, value: Option<&Word>) {
    if let Some(value) = value {
        words.push(flag.to_owned());
        words.push(value.as_ref().to_owned());
    }
}

/// The hosts an SSH config names: each `Host` alias that is not a
/// pattern (`*`, `?`, `!`), read by [`ssh_line`] as ssh reads them.
#[must_use]
pub fn ssh_hosts(config: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (keyword, words) in config.lines().filter_map(ssh_line) {
        if !keyword.eq_ignore_ascii_case("host") {
            continue;
        }
        for host in words {
            // In the order written, each once.
            if !host.contains(['*', '?', '!']) && seen.insert(host.clone()) {
                hosts.push(host);
            }
        }
    }
    hosts
}

/// A line of an SSH config as OpenSSH reads it: its keyword, then its
/// words, after spaces, an `=` or both (`Host web1`, `Host = web1`); a
/// word in double quotes keeps its spaces; a `#` that begins a word
/// begins a comment, to the line's end. None for a blank line or a
/// comment.
fn ssh_line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim_start();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let keyword = line[..end].to_owned();
    let rest = line[end..].trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    let mut words = Vec::new();
    let mut chars = rest.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        match chars.peek() {
            None | Some('#') => break,
            Some('"') => {
                chars.next();
                words.push(chars.by_ref().take_while(|&c| c != '"').collect());
            }
            Some(_) => {
                let mut word = String::new();
                while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
                    word.push(c);
                }
                words.push(word);
            }
        }
    }
    Some((keyword, words))
}

/// A node a source found, or why what it found is not one (a word
/// [`Word::new`] refused): told at the door.
type Found = Result<Node, String>;

/// The running pods kube source `name` finds, as nodes.
fn kube_pods(
    name: &str,
    source: &KubeSource,
    run: Runner<'_>,
) -> Result<Vec<(String, Found)>, String> {
    let mut words = vec!["kubectl".to_owned()];
    push_flag(&mut words, "--context", source.context.as_ref());
    push_flag(&mut words, "-n", source.namespace.as_ref());
    words.extend(["get".into(), "pods".into()]);
    push_flag(&mut words, "-l", source.selector.as_ref());
    words.extend([
        "--field-selector=status.phase=Running".into(),
        "-o".into(),
        "jsonpath={range .items[*]}{.metadata.name}{\"\\n\"}{end}".into(),
    ]);
    let pods = run(&words)?;
    Ok(pods
        .lines()
        .map(str::trim)
        .filter(|pod| !pod.is_empty())
        .map(|pod| {
            let mut tags = vec!["kube".to_owned(), name.to_owned()];
            tags.extend(source.tags.iter().cloned());
            let node = Word::new(pod).map(|pod| {
                let kube = Kube {
                    pod,
                    context: source.context.clone(),
                    namespace: source.namespace.clone(),
                    container: source.container.clone(),
                };
                Node::new(Way::Kube(kube), tags)
            });
            (format!("{name}/{pod}"), node)
        })
        .collect())
}

/// Set when this process is to end: the programs of its sources are stopped
/// first, or, each in a group of its own, they would outlive it.
pub static ENDING: LazyLock<Arc<AtomicBool>> = LazyLock::new(Arc::default);

/// How many programs of sources run now.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// One of [`RUNNING`].
struct Counted;

impl Counted {
    fn new() -> Self {
        RUNNING.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Stops the programs of sources, whatever thread asked them, and has none
/// started any more: for a process about to end.
pub fn stop_sources() {
    ENDING.store(true, Ordering::SeqCst);
    let since = std::time::Instant::now();
    while RUNNING.load(Ordering::SeqCst) > 0 && since.elapsed() < std::time::Duration::from_secs(1)
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Has a `SIGTERM` stop the programs of sources before it ends this
/// process, as it does.
///
/// # Errors
///
/// When the signal, or a thread, cannot be had.
pub fn end_with_sources() -> Result<(), String> {
    #[cfg(unix)]
    {
        use signal_hook::consts::SIGTERM;
        let mut signals = signal_hook::iterator::Signals::new([SIGTERM])
            .map_err(|err| format!("SIGTERM: {err}"))?;
        imux_kernel::process::thread(move || {
            if signals.forever().next().is_some() {
                stop_sources();
                let _ = signal_hook::low_level::emulate_default_handler(SIGTERM);
            }
        })?;
    }
    Ok(())
}

/// Runs `words` and gives what they printed: an error with what they
/// said on stderr when they failed. The program runs in a process group
/// of its own (on Unix), stopped whole: when it has not answered in
/// [`SOURCE_WAIT`], and once it has ended, what it left running (an
/// `aws` call, a `sleep 999 &`), so that nothing outlives the source or
/// holds its pipes open.
pub fn run_program(words: &[String]) -> Result<String, String> {
    run_until(words, &AtomicBool::new(false))
}

/// [`run_program`], stopped when `cancelled` is set.
fn run_until(words: &[String], cancelled: &AtomicBool) -> Result<String, String> {
    use imux_kernel::read::Drained;
    let _counted = Counted::new();
    let over = || cancelled.load(Ordering::SeqCst) || ENDING.load(Ordering::SeqCst);
    let (program, args) = words.split_first().ok_or("nothing to run")?;
    // `~/bin/inventory`: in the home folder.
    let path = imux_kernel::dirs::expand_home(program)
        .ok_or_else(|| format!("{program}: no home folder"))?;
    let mut command = std::process::Command::new(path);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    imux_kernel::process::own_group(&mut command);
    if over() {
        return Err(format!("{program}: not asked any more"));
    }
    let mut child = command.spawn().map_err(|err| format!("{program}: {err}"))?;
    let stdout = Drained::new(
        child.stdout.take().map(|pipe| Box::new(pipe) as _),
        SOURCE_MOST,
    );
    let stderr = Drained::new(
        child.stderr.take().map(|pipe| Box::new(pipe) as _),
        SOURCE_MOST,
    );
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if over() => break Err(format!("{program}: not asked any more")),
            Ok(None) if started.elapsed() < SOURCE_WAIT => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Ok(None) => {
                break Err(format!(
                    "{program}: no answer in {}s",
                    SOURCE_WAIT.as_secs()
                ));
            }
            Err(err) => break Err(format!("{program}: {err}")),
        }
    };
    let stopped = imux_kernel::process::stop_group(&mut child);
    let status = status?;
    stopped.map_err(|err| format!("{program}: what it left running: {err}"))?;
    // Each pipe its own while: one held open costs the other nothing.
    let stdout = stdout
        .text(PIPES_WAIT)
        .map_err(|err| format!("{program}: {err}"));
    let stderr = stderr.text(PIPES_WAIT).unwrap_or_else(|err| err);
    if status.success() {
        stdout
    } else {
        Err(format!("{program}: {}", stderr.trim()))
    }
}

/// The most a source's program may print: one that says more (`yes`) is
/// an error, not memory spent.
const SOURCE_MOST: usize = 16 * 1024 * 1024;

/// How long each of a program's pipes is waited on once it has ended.
const PIPES_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// How long a source's program (`kubectl`, `docker`, an inventory) has.
const SOURCE_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

// The sources are asked at once, so a load (`fleet.reload`) takes at most
// one source's wait and its pipes'; a call waits `CALL_WAIT`. Twice that
// load inside it: a reload, and a call queued behind one, are answered
// before their callers give up on work that succeeds.
const _: () = assert!(
    2 * (SOURCE_WAIT.as_secs() + 2 * PIPES_WAIT.as_secs()) < imux_kernel::CALL_WAIT.as_secs()
);

/// The SSH config's text, where the source says or `~/.ssh/config`:
/// none with no ssh source, or no `~/.ssh/config`; an error when a
/// config there is cannot be read.
fn ssh_config(fleet: &Fleet) -> Result<Option<String>, String> {
    let Some(source) = fleet.sources.ssh.as_ref() else {
        return Ok(None);
    };
    let (path, given) = match &source.config {
        Some(path) => (
            imux_kernel::dirs::expand_home(path).ok_or("source ssh: no home folder")?,
            true,
        ),
        None => (
            imux_kernel::dirs::home()
                .ok_or("source ssh: no home folder")?
                .join(".ssh/config"),
            false,
        ),
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if !given && err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("source ssh: {}: {err}", path.display())),
    }
}

/// The inventory at `path`, its sources' nodes found, and what they could
/// not do; an empty fleet when there is no inventory, or only the default
/// one is missing (one named that is not there is an error).
pub fn load(path: Option<&std::path::Path>) -> Result<(Fleet, Vec<String>), String> {
    load_with(path, &run_program)
}

/// [`load`], its sources' programs run by `run`.
fn load_with(
    path: Option<&std::path::Path>,
    run: Runner<'_>,
) -> Result<(Fleet, Vec<String>), String> {
    let Some(path) = path else {
        return from_text("", "no inventory", run);
    };
    if !path.exists() && default_path().as_deref() == Some(path) {
        return from_text("", "no inventory", run);
    }
    let text = std::fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
    from_text(&text, &path.display().to_string(), run)
}

/// The inventory written `text` (from `from`, as its errors say), its
/// sources' nodes found, and what they could not do.
fn from_text(text: &str, from: &str, run: Runner<'_>) -> Result<(Fleet, Vec<String>), String> {
    let mut fleet = Fleet::read(text).map_err(|err| format!("{from}: {err}"))?;
    fleet.imux = Some(
        imux_kernel::client::imux_program(None)
            .display()
            .to_string(),
    );
    let (config, mut said) = match ssh_config(&fleet) {
        Ok(config) => (config, Vec::new()),
        Err(err) => {
            fleet.failed.push("ssh".to_owned());
            (None, vec![err])
        }
    };
    said.extend(fleet.find(config.as_deref(), run));
    Ok((fleet, said))
}

/// The inventory as session `session` has it: the store's, once a node
/// was added, tagged or removed from imux (`imux fleet add`), else the
/// file at its usual place, as [`load`] reads it. No store answering
/// (another session's holds the database, or none runs): the store's
/// copy ([`store_copy`]), never older than the store, else the file. A
/// store that fails otherwise (no answer in time, its database) is said,
/// never taken for none.
pub fn load_in(session: &mut imux_kernel::client::Session) -> Result<(Fleet, Vec<String>), String> {
    written_in(session)?.load()
}

/// An inventory as it is written, its sources not asked yet.
#[derive(Debug)]
pub enum Unasked {
    /// Its text, and what it is from.
    Text(String, &'static str),
    /// The file it is in, if there is one.
    File(Option<std::path::PathBuf>),
}

impl Unasked {
    /// It read, and its sources asked: as long as they take to answer.
    pub fn load(self) -> Result<(Fleet, Vec<String>), String> {
        self.load_until(&AtomicBool::new(false))
    }

    /// [`Unasked::load`], its sources' programs stopped when `cancelled` is
    /// set.
    pub fn load_until(self, cancelled: &AtomicBool) -> Result<(Fleet, Vec<String>), String> {
        let run = |words: &[String]| run_until(words, cancelled);
        match self {
            Self::Text(text, from) => from_text(&text, from, &run),
            Self::File(path) => load_with(path.as_deref(), &run),
        }
    }

    /// It read, none of its sources' programs run: those are among what
    /// did not answer ([`Fleet::failed`]), and whether there are any.
    pub fn at_once(self) -> Result<(Fleet, Vec<String>, bool), String> {
        let asked = AtomicBool::new(false);
        let not_yet = |_: &[String]| {
            asked.store(true, Ordering::Relaxed);
            Err("not asked yet".to_owned())
        };
        let (fleet, said) = match self {
            Self::Text(text, from) => from_text(&text, from, &not_yet),
            Self::File(path) => load_with(path.as_deref(), &not_yet),
        }?;
        Ok((fleet, said, asked.into_inner()))
    }
}

/// The inventory [`load_in`] reads, its sources not asked.
pub fn written_in(session: &mut imux_kernel::client::Session) -> Result<Unasked, String> {
    match session.call("store.fleet", serde_json::json!({})) {
        Ok(kept) if kept["text"].is_string() => Ok(Unasked::Text(
            kept["text"].as_str().unwrap_or_default().to_owned(),
            "the store's inventory",
        )),
        Ok(_) => Ok(Unasked::File(default_path())),
        Err(err) if imux_kernel::client::store_absent(&err) => Ok(match read_store_copy()? {
            Some(text) => Unasked::Text(text, "the store's inventory (its copy: no store answers)"),
            None => Unasked::File(default_path()),
        }),
        Err(err) => Err(format!("the store's inventory: {err}")),
    }
}

/// Where the store keeps a copy of its inventory, as TOML: in imux's own
/// database (`fleet.toml` in the state folder with no keychain). The store
/// writes it as it opens and with every change, and removes it with `imux
/// fleet reset`: a session whose store does not answer (another session's
/// holds its database) reads the store's last word there, never a
/// `fleet.toml` the store took over from.
fn store_copy() -> Option<imux_state::Slot> {
    #[cfg(not(test))]
    let place = imux_state::Place::here();
    // A unit test asks no person's keychain.
    #[cfg(test)]
    let place = Some(imux_state::Place::files(std::path::Path::new(
        "/nonexistent/imux",
    )));
    place.map(|place| place.slot("fleet", "copy", "fleet.toml"))
}

/// The store's inventory `text` kept as its copy ([`store_copy`]); none
/// kept (`None`): the copy removed. Written only when it changed.
pub fn keep_store_copy(text: Option<&str>) -> Result<(), String> {
    let Some(slot) = store_copy() else {
        return Ok(());
    };
    match text {
        Some(text) if slot.read()?.as_deref() == Some(text) => Ok(()),
        Some(text) => slot.keep(text),
        None => slot.forget(),
    }
}

/// The store's copy of its inventory ([`store_copy`]), if there is one. A
/// fleet in a session whose store does not answer reads its inventory
/// again when this changes: no `store.fleet.changed` reaches it from the store
/// that changed it.
pub fn read_store_copy() -> Result<Option<String>, String> {
    store_copy().map_or(Ok(None), |slot| slot.read())
}

/// The inventory written `text` with `edit` made to it, written again:
/// `{"op": "add", "node", "ssh"|"kube"|"docker"|"mesh", "tags",
/// "options"}`, `{"op": "tag"|"untag", "node", "tags"}`, `{"op":
/// "remove", "node"}`. Only nodes written are changed (one a source
/// finds is added first); the result is read back as an inventory, so
/// an edit never keeps one that would not read.
pub fn edit(text: &str, edit: &serde_json::Value) -> Result<String, String> {
    use imux_kernel::params;
    let mut table: toml::Table = toml::from_str(text).map_err(|err| err.to_string())?;
    let name = params::text(edit, "node")?.ok_or("which node? (\"node\")")?;
    Node::check(&name)?;
    let words = |key: &str| params::words(edit, key);
    let nodes = table
        .entry("node")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .ok_or("node: not a table")?;
    let op = params::text(edit, "op")?.unwrap_or_default();
    match op.as_str() {
        "add" => {
            if nodes.contains_key(&name) {
                return Err(format!("there is a node {name} already: remove it first"));
            }
            let mut node = toml::Table::new();
            for way in ["ssh", "docker", "mesh"] {
                if let Some(at) = params::text(edit, way)? {
                    node.insert(way.to_owned(), toml::Value::String(at));
                }
            }
            if let Some(kube) = edit.get("kube").filter(|kube| !kube.is_null()) {
                let kube: toml::Table = serde_json::from_value(kube.clone())
                    .map_err(|err| format!("\"kube\": {err}"))?;
                node.insert("kube".to_owned(), toml::Value::Table(kube));
            }
            for list in ["tags", "options"] {
                let given = words(list)?;
                if !given.is_empty() {
                    node.insert(
                        list.to_owned(),
                        toml::Value::Array(given.into_iter().map(toml::Value::String).collect()),
                    );
                }
            }
            nodes.insert(name, toml::Value::Table(node));
        }
        "tag" | "untag" => {
            let node = nodes
                .get_mut(&name)
                .and_then(toml::Value::as_table_mut)
                .ok_or_else(|| format!("no node {name} written (one found by a source: add it)"))?;
            let tags = node
                .entry("tags")
                .or_insert_with(|| toml::Value::Array(Vec::new()))
                .as_array_mut()
                .ok_or("tags: not a list")?;
            for tag in words("tags")? {
                let has = tags.iter().position(|kept| kept.as_str() == Some(&tag));
                match (op.as_str(), has) {
                    ("tag", None) => tags.push(toml::Value::String(tag)),
                    ("untag", Some(at)) => {
                        tags.remove(at);
                    }
                    _ => {}
                }
            }
        }
        "remove" => {
            if nodes.remove(&name).is_none() {
                return Err(format!("no node {name} written"));
            }
        }
        _ => return Err("\"op\": add, tag, untag or remove".to_owned()),
    }
    let written = toml::to_string(&table).map_err(|err| err.to_string())?;
    Fleet::read(&written)?;
    Ok(written)
}

/// The inventory's usual place: `$XDG_CONFIG_HOME/imux/fleet.toml`.
#[must_use]
pub fn default_path() -> Option<std::path::PathBuf> {
    imux_kernel::dirs::config_home().map(|config| config.join("imux/fleet.toml"))
}

/// The fleet's inventory at its usual place, its sources' nodes found: an
/// empty fleet when there is none.
pub fn load_default() -> Result<Fleet, String> {
    load(default_path().as_deref()).map(|(fleet, _)| fleet)
}

/// `dir` quoted for a remote shell's `cd`, its leading `~` (the remote
/// user's home) left for that shell to expand.
fn quote_dir(dir: &str) -> String {
    match dir.strip_prefix('~') {
        Some("") => "~".to_owned(),
        Some(rest) if rest.starts_with('/') => format!("~/{}", quote(&rest[1..])),
        _ => quote(dir),
    }
}

/// Quotes `word` for a POSIX shell: as it is when it needs nothing. A
/// word with `=` is quoted: first on a line it would be an assignment
/// (`FOO=1`), not a program.
#[must_use]
pub fn quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:,@%+".contains(c))
    {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_folder_under_home_is_left_for_its_shell_to_expand() {
        assert_eq!(quote_dir("~/src/app"), "~/src/app");
        assert_eq!(quote_dir("~/my app"), "~/'my app'");
        assert_eq!(quote_dir("~"), "~");
        assert_eq!(quote_dir("~other/x"), "'~other/x'");
        assert_eq!(quote_dir("/srv/x y"), "'/srv/x y'");
    }

    const FLEET: &str = r#"
        [node.web1]
        ssh = "deploy@web1"
        tags = ["web", "prod"]
        [node.web2]
        ssh = "web2"
        tags = ["web", "staging"]
        options = ["-p", "2222"]
        [node.db1]
        ssh = "db1"
        tags = ["db", "prod"]
        [node.api]
        kube = { pod = "api-0", context = "prod", namespace = "web", container = "app" }
        [node.dev]
        docker = "dev-db"
        options = ["-u", "postgres"]
    "#;

    #[test]
    fn a_source_that_does_not_answer_keeps_the_nodes_it_had() {
        let text = "[source.command.cloud]\ncommand = [\"list\"]\n";
        let read = || Fleet::read(text).unwrap_or_else(|err| panic!("{err}"));
        let mut before = read();
        let said = before.find(None, &|_| {
            Ok("{\"node\": \"a1\", \"ssh\": \"a1\"}\n".to_owned())
        });
        assert_eq!(said, Vec::<String>::new());
        assert!(before.nodes.contains_key("a1") && before.failed.is_empty());
        let mut after = read();
        after.find(None, &|_| Err("no route".to_owned()));
        assert_eq!(after.failed, ["command.cloud"]);
        after.keep_from(before.clone());
        assert!(after.nodes.contains_key("a1"), "kept while it is down");
        // Written anew, and not answering: not the last one's nodes.
        let text = text.replace("list", "list2");
        let mut other = Fleet::read(&text).unwrap_or_else(|err| panic!("{err}"));
        other.find(None, &|_| Err("no route".to_owned()));
        other.keep_from(before.clone());
        assert!(other.nodes.is_empty(), "another source");
        // Answering with none, it has none.
        let mut empty = read();
        empty.find(None, &|_| Ok(String::new()));
        empty.keep_from(after);
        assert!(empty.nodes.is_empty());
    }

    fn fleet() -> Fleet {
        Fleet::read(FLEET).unwrap_or_default()
    }

    fn words(text: &[&str]) -> Vec<String> {
        text.iter().map(|&word| word.to_owned()).collect()
    }

    #[test]
    fn selectors_name_nodes_by_name_tag_or_all() {
        let fleet = fleet();
        assert_eq!(
            fleet.select("tag:web"),
            Ok(vec!["web1".to_owned(), "web2".to_owned()])
        );
        assert_eq!(fleet.select("tag:web+prod"), Ok(vec!["web1".to_owned()]));
        assert_eq!(
            fleet.select("db1, web2"),
            Ok(vec!["db1".to_owned(), "web2".to_owned()])
        );
        assert_eq!(fleet.select("all").map(|all| all.len()), Ok(5));
        assert!(fleet.select("tag:nope").is_err());
        assert!(fleet.select("web9").is_err());
        // A node named twice is selected once: a run is a pane a node.
        assert_eq!(
            fleet.select("web1,web1, db1"),
            Ok(vec!["web1".to_owned(), "db1".to_owned()])
        );
    }

    #[test]
    fn a_selector_typed_with_spaces_after_its_commas_is_one_selector() {
        assert_eq!(
            split_selector("web1, db1 echo hi"),
            ("web1, db1", "echo hi")
        );
        assert_eq!(split_selector("  web1,db1   df -h"), ("web1,db1", "df -h"));
        assert_eq!(
            split_selector("tag:web+ prod env | grep X"),
            ("tag:web+ prod", "env | grep X")
        );
        assert_eq!(
            split_selector("\"my host\", web1 uptime"),
            ("\"my host\", web1", "uptime")
        );
        assert_eq!(split_selector("all"), ("all", ""));
        assert_eq!(split_selector("web1 echo a, b"), ("web1", "echo a, b"));
        let fleet = Fleet::read(&format!("{FLEET}[node.\"my host\"]\nssh = \"my-host\"\n"))
            .unwrap_or_default();
        assert_eq!(
            fleet.select("\"my host\", web1"),
            Ok(vec!["my host".to_owned(), "web1".to_owned()])
        );
        assert_eq!(
            fleet.select(split_selector("tag:web+ prod uptime").0),
            Ok(vec!["web1".to_owned()])
        );
    }

    #[test]
    fn nodes_are_reached_over_ssh_kubectl_or_docker() {
        let fleet = fleet();
        assert_eq!(
            fleet.reach("web2", Some("uptime"), false),
            Ok(words(&["ssh", "-p", "2222", "--", "web2", "uptime"]))
        );
        assert_eq!(
            fleet.reach("web1", None, true),
            Ok(words(&["ssh", "-t", "--", "deploy@web1"]))
        );
        assert_eq!(
            fleet.reach("api", Some("uptime"), true),
            Ok(words(&[
                "kubectl",
                "--context",
                "prod",
                "-n",
                "web",
                "exec",
                "-it",
                "api-0",
                "-c",
                "app",
                "--",
                "sh",
                "-c",
                "uptime"
            ]))
        );
        assert_eq!(
            fleet.reach("dev", Some("psql"), false),
            Ok(words(&[
                "docker", "exec", "-i", "-u", "postgres", "dev-db", "sh", "-c", "psql"
            ]))
        );
        assert_eq!(
            fleet.nodes["api"].via(),
            ("kube", "prod:web/api-0".to_owned())
        );
        assert!(Fleet::read("[node.x]\nssh = \"\"").is_err());
        assert!(
            Fleet::read("[node.x]\nssh = \"a\"\ndocker = \"b\"").is_err(),
            "one way"
        );
        let mesh = Fleet::read("[node.far]\nmesh = \"laptop\"");
        let Ok(mesh) = mesh else {
            panic!("{mesh:?}");
        };
        assert_eq!(mesh.nodes["far"].via(), ("mesh", "laptop".to_owned()));
        assert_eq!(
            mesh.reach("far", Some("uptime"), false),
            Ok(words(&[
                "imux", "mesh", "run", "laptop", "--", "sh", "-c", "uptime"
            ]))
        );
        assert_eq!(
            mesh.reach("far", None, true)
                .map(|words| words[..5].to_vec()),
            Ok(words(&["imux", "mesh", "run", "--tty", "laptop"]))
        );
        assert!(
            Fleet::read("[node.x]\nhost = \"a\"").is_err(),
            "unknown fields"
        );
    }

    #[test]
    fn sources_find_hosts_pods_and_containers() {
        let mut fleet = Fleet::read(
            r#"
            [node.bastion]
            ssh = "admin@bastion"
            tags = ["mine"]
            [source.ssh]
            [source.kube.prod]
            namespace = "web"
            selector = "app=api"
            [source.docker]
            [source.command.aws]
            command = ["inventory"]
            tags = ["cloud"]
            "#,
        )
        .unwrap_or_default();
        let config = "Host bastion\n  User x\nHost build1 build2\nHost *.internal\nHost !no\nhost lower\nHost = spaced\nHostname = notahost\n";
        let run = |words: &[String]| -> Result<String, String> {
            match words[0].as_str() {
                "kubectl" => {
                    assert!(words.contains(&"app=api".to_owned()), "{words:?}");
                    Ok("api-0\napi-1\n".to_owned())
                }
                "inventory" => Ok(concat!(
                    r#"{"node": "ec2-a", "ssh": "ec2-user@10.0.0.5", "tags": ["eu"]}"#,
                    "\nnot json\n",
                    r#"{"node": "both", "ssh": "x", "docker": "y"}"#,
                    "\n",
                    r#"{"node": " ", "ssh": "x"}"#,
                    "\n",
                )
                .to_owned()),
                _ => Err("docker: not running".to_owned()),
            }
        };
        let said = fleet.find(Some(config), &run);
        assert_eq!(said.len(), 4, "{said:?}");
        assert_eq!(said[3], "source command.aws: a node with no name");
        assert_eq!(said[0], "source docker: docker: not running");
        assert!(said[1].starts_with("source command.aws: "), "{said:?}");
        assert_eq!(
            said[2],
            "source command.aws: node both: one of ssh, kube, docker, mesh"
        );
        assert_eq!(
            fleet.nodes.keys().collect::<Vec<_>>(),
            [
                "bastion",
                "build1",
                "build2",
                "ec2-a",
                "lower",
                "prod/api-0",
                "prod/api-1",
                "spaced"
            ]
        );
        assert_eq!(fleet.nodes["ec2-a"].tags, ["eu", "aws", "cloud"]);
        assert_eq!(
            fleet.reach("ec2-a", Some("uptime"), false),
            Ok(words(&["ssh", "--", "ec2-user@10.0.0.5", "uptime"]))
        );
        assert_eq!(fleet.nodes["bastion"].tags, ["mine"], "written wins");
        assert_eq!(fleet.nodes["build1"].tags, ["ssh"]);
        assert_eq!(fleet.nodes["prod/api-1"].tags, ["kube", "prod"]);
        assert_eq!(fleet.select("tag:kube").map(|nodes| nodes.len()), Ok(2));
    }

    #[test]
    fn words_are_quoted_for_a_shell() {
        assert_eq!(quote("work"), "work");
        assert_eq!(quote("it's here"), "'it'\\''s here'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn an_empty_selector_names_no_node_and_is_an_error() {
        let fleet = Fleet::read(FLEET).unwrap_or_default();
        assert!(fleet.select("").is_err());
        assert!(fleet.select(" , ").is_err());
        assert!(Fleet::default().select("all").is_err());
        assert_eq!(fleet.select("web1"), Ok(vec!["web1".to_owned()]));
    }

    #[test]
    fn a_word_with_an_equals_sign_is_quoted_so_it_runs_as_a_program() {
        assert_eq!(quote("FOO=1"), "'FOO=1'");
        assert_eq!(quote("--x"), "--x");
    }

    #[test]
    fn a_node_named_like_an_option_or_reached_by_nothing_is_refused() {
        let read = |text: &str| Fleet::read(text).err().unwrap_or_default();
        assert!(read("[node.x]\nssh = \"-oProxyCommand=touch /tmp/x\"").contains("starts with -"));
        assert!(read("[node.x]\ndocker = \"-v\"").contains("starts with -"));
        assert!(read("[node.x]\ndocker = \"\"").contains("an empty name"));
        assert!(read("[node.x]\nkube = { pod = \" \" }").contains("an empty name"));
        assert!(read("[node.x]\nssh = \" web1\"").contains("spaces"));
        // An SSH config's host like an option: read, then refused at
        // the door, and told.
        let mut fleet = Fleet::read("[source.ssh]\n").unwrap_or_default();
        let said = fleet.find(Some("Host -oProxyCommand=x ok\n"), &|_| Err(String::new()));
        assert_eq!(fleet.nodes.keys().collect::<Vec<_>>(), ["ok"]);
        assert!(
            said.iter().any(|said| said.contains("starts with -")),
            "{said:?}"
        );
        let fleet = Fleet::read(FLEET).unwrap_or_default();
        let words = fleet.reach("web1", None, false).unwrap_or_default();
        assert_eq!(words[words.len() - 2..], ["--", "deploy@web1"]);
    }

    #[test]
    fn a_tag_no_selector_can_give_is_refused() {
        for tag in ["", " web", "web ", "a+b", "\"web\""] {
            assert!(a_tag(tag).is_err(), "{tag:?}");
        }
        assert_eq!(a_tag("eu west"), Ok("eu west".to_owned()));
    }

    #[test]
    fn a_name_or_tag_with_a_control_character_is_refused() {
        assert!(Node::check("ok\u{1b}]52;c;x\u{7}").is_err());
        assert!(Node::check("ok\u{1b}[2J").is_err());
        assert!(Node::check("ok").is_ok());
        // From a source: told, and left out.
        let mut fleet =
            Fleet::read("[source.command.inv]\ncommand = [\"inv\"]\n").unwrap_or_default();
        let printed = concat!(
            r#"{"node":"ok\u001b]52;c;cHduZWQ=\u0007\u001b[2J","ssh":"h1"}"#,
            "\n",
            r#"{"node":"t","ssh":"h2","tags":["a\u001b[2Jb"]}"#,
            "\n",
            r#"{"node":"fine","ssh":"h3"}"#,
            "\n"
        );
        let said = fleet.find(None, &|_| Ok(printed.to_owned()));
        assert_eq!(fleet.nodes.keys().collect::<Vec<_>>(), ["fine"], "{said:?}");
        assert_eq!(said.len(), 2, "{said:?}");
        // From the inventory: refused.
        assert!(Fleet::read("[node.x]\nssh = \"h\"\ntags = [\"a\\u001bb\"]\n").is_err());
    }

    #[test]
    fn a_source_gives_no_options_and_no_key_it_does_not_know() {
        let mut fleet =
            Fleet::read("[source.command.inv]\ncommand = [\"inv\"]\n").unwrap_or_default();
        let run = |_: &[String]| -> Result<String, String> {
            Ok(concat!(
                r#"{"node": "a", "ssh": "a", "options": ["-oProxyCommand=touch /tmp/x"]}"#,
                "\n",
                r#"{"node": "b", "ssh": "b", "tgas": ["x"]}"#,
                "\n",
                r#"{"node": "c", "ssh": "c"}"#,
                "\n",
                r#"{"node": "c", "docker": "c"}"#,
                "\n",
            )
            .to_owned())
        };
        let said = fleet.find(None, &run);
        assert_eq!(fleet.nodes.keys().collect::<Vec<_>>(), ["c"]);
        assert_eq!(fleet.nodes["c"].via(), ("ssh", "c".to_owned()));
        assert_eq!(said.len(), 3, "{said:?}");
        assert!(said[0].contains("unknown field `options`"), "{said:?}");
        assert!(said[1].contains("unknown field `tgas`"), "{said:?}");
        assert!(
            said[2].contains("found by source command.inv too"),
            "{said:?}"
        );
    }

    #[test]
    fn an_ssh_config_is_read_as_ssh_reads_it() {
        assert_eq!(
            ssh_line("Host web1 # the prod box"),
            Some(("Host".to_owned(), vec!["web1".to_owned()]))
        );
        assert_eq!(
            ssh_line("  Host=web1"),
            Some(("Host".to_owned(), vec!["web1".to_owned()]))
        );
        assert_eq!(
            ssh_line("Host = a b"),
            Some(("Host".to_owned(), vec!["a".to_owned(), "b".to_owned()]))
        );
        assert_eq!(
            ssh_line("Host \"my box\" x#y"),
            Some((
                "Host".to_owned(),
                vec!["my box".to_owned(), "x#y".to_owned()]
            ))
        );
        assert_eq!(ssh_line("# all comment"), None);
        assert_eq!(ssh_line("   "), None);
        assert_eq!(
            ssh_hosts(
                "Host web1 # prod\nHost *.internal db1\n  HostName 10.0.0.1\nhost web1 lower\n"
            ),
            ["web1", "db1", "lower"]
        );
    }

    #[test]
    fn every_word_given_to_a_program_is_checked_whatever_its_field() {
        // A context, a namespace, a container: Words too.
        let read = |text: &str| Fleet::read(text).err().unwrap_or_default();
        assert!(read("[node.x]\nkube = { pod = \"p\", context = \"\" }").contains("an empty name"));
        assert!(
            read("[node.x]\nkube = { pod = \"p\", namespace = \"-n\" }").contains("starts with -")
        );
        assert!(read("[source.kube.k]\ncontainer = \" c\"\n").contains("spaces around"));
        assert!(Fleet::read("[node.x]\nkube = { pod = \"p\", context = \"prod\" }").is_ok());
    }

    #[test]
    fn every_source_comes_in_by_the_one_door() {
        let mut fleet = Fleet::read("[source.docker]\n").unwrap_or_default();
        let run = |_: &[String]| -> Result<String, String> { Ok("web\n-v\n".to_owned()) };
        let said = fleet.find(None, &run);
        assert_eq!(fleet.nodes.keys().collect::<Vec<_>>(), ["docker/web"]);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].starts_with("source docker: node docker/-v: "),
            "{said:?}"
        );
    }

    #[test]
    fn a_node_is_reached_one_way_and_a_flag_takes_only_a_word() {
        let read = |text: &str| Fleet::read(text).err().unwrap_or_default();
        assert!(read("[node.a]\ntags = [\"x\"]\n").contains("no ssh, kube, docker or mesh"));
        assert!(read("[node.a]\nssh = \"h\"\ndocker = \"c\"\n").contains("one of ssh"));
        assert!(read("[source.kube.k]\nselector = \"-oX\"\n").contains("starts with -"));
        assert!(read("[source.docker]\nfilter = \"--all\"\n").contains("starts with -"));
    }

    #[test]
    fn a_name_no_selector_can_give_is_refused() {
        let named = |name: &str| Node::check(name);
        assert!(named("web1").is_ok());
        assert!(named("prod/api-0").is_ok());
        assert!(named("my host").is_ok());
        for bad in ["a,b", " web", "all", "tag:web", "a\"b"] {
            assert!(named(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_inventory_named_that_is_not_there_is_an_error() {
        let missing = std::path::Path::new("/nonexistent/imux/fleet.toml");
        let err = load(Some(missing)).err().unwrap_or_default();
        assert!(err.starts_with("/nonexistent/imux/fleet.toml"), "{err}");
        // No inventory: no nodes, the imux running named to reach mesh
        // nodes by.
        assert!(load(None).is_ok_and(|(fleet, _)| {
            fleet.nodes.is_empty() && fleet.sources == Sources::default() && fleet.imux.is_some()
        }));
    }

    #[test]
    fn an_ssh_config_that_cannot_be_read_is_told() {
        let dir = std::env::temp_dir().join(format!("imux-fleet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let inventory = dir.join("fleet.toml");
        std::fs::write(
            &inventory,
            "[source.ssh]\nconfig = \"/nonexistent/ssh_config\"\n",
        )
        .unwrap_or_default();
        let (_, said) = load(Some(&inventory)).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].starts_with("source ssh: /nonexistent/ssh_config: "),
            "{said:?}"
        );
    }

    #[test]
    fn a_program_left_running_holds_up_no_source() {
        let words = ["sh", "-c", "echo hi; sleep 30 &"].map(str::to_owned);
        let started = std::time::Instant::now();
        assert_eq!(run_program(&words), Ok("hi\n".to_owned()));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn what_a_source_left_running_is_stopped_with_it() {
        let marker = std::env::temp_dir().join(format!("imux-fleet-left-{}", std::process::id()));
        let line = format!("echo hi; (sleep 2; touch {}) &", marker.display());
        let words = ["sh".to_owned(), "-c".to_owned(), line];
        assert_eq!(run_program(&words), Ok("hi\n".to_owned()));
        std::thread::sleep(std::time::Duration::from_secs(3));
        let left = marker.exists();
        let _ = std::fs::remove_file(&marker);
        assert!(!left, "what it left running ran on");
    }

    #[test]
    fn a_source_that_does_not_answer_is_stopped() {
        let words = ["sh", "-c", "echo hi"].map(str::to_owned);
        assert_eq!(run_program(&words), Ok("hi\n".to_owned()));
        let words = ["sh", "-c", "echo no >&2; exit 3"].map(str::to_owned);
        assert_eq!(run_program(&words), Err("sh: no".to_owned()));
    }

    #[test]
    fn an_edit_changes_only_the_nodes_written_and_keeps_what_reads() {
        let text = "[node.web1]\nssh = \"deploy@web1\"\ntags = [\"web\"]\n[source.ssh]\ntags = [\"ssh\"]\n";
        let edited = edit(
            text,
            &serde_json::json!({
                "op": "add", "node": "db1", "ssh": "admin@db1",
                "tags": ["db"], "options": ["-p", "2222"],
            }),
        )
        .unwrap_or_default();
        let fleet = Fleet::read(&edited).unwrap_or_default();
        assert_eq!(fleet.nodes.len(), 2, "{edited}");
        assert_eq!(fleet.nodes["db1"].options, ["-p", "2222"]);
        assert!(fleet.sources.ssh.is_some(), "the sources kept: {edited}");
        let tagged = edit(
            &edited,
            &serde_json::json!({ "op": "tag", "node": "web1", "tags": ["prod", "web"] }),
        )
        .unwrap_or_default();
        assert_eq!(
            Fleet::read(&tagged).unwrap_or_default().nodes["web1"].tags,
            ["web", "prod"]
        );
        let untagged = edit(
            &tagged,
            &serde_json::json!({ "op": "untag", "node": "web1", "tags": ["web"] }),
        )
        .unwrap_or_default();
        assert_eq!(
            Fleet::read(&untagged).unwrap_or_default().nodes["web1"].tags,
            ["prod"]
        );
        let removed = edit(
            &untagged,
            &serde_json::json!({ "op": "remove", "node": "db1" }),
        )
        .unwrap_or_default();
        assert_eq!(Fleet::read(&removed).unwrap_or_default().nodes.len(), 1);
        // Refused: a name taken, a node not written, two ways, a way
        // that would be read as an option, no way at all.
        for (bad, why) in [
            (
                serde_json::json!({ "op": "add", "node": "web1", "ssh": "x" }),
                "already",
            ),
            (
                serde_json::json!({ "op": "tag", "node": "nope", "tags": ["a"] }),
                "no node nope",
            ),
            (
                serde_json::json!({ "op": "remove", "node": "nope" }),
                "no node nope",
            ),
            (
                serde_json::json!({ "op": "add", "node": "two", "ssh": "a", "docker": "b" }),
                "one of",
            ),
            (
                serde_json::json!({ "op": "add", "node": "opt", "ssh": "-oProxyCommand=x" }),
                "",
            ),
            (serde_json::json!({ "op": "add", "node": "none" }), "no ssh"),
            (
                serde_json::json!({ "op": "rename", "node": "web1" }),
                "\"op\"",
            ),
        ] {
            let err = edit(text, &bad).err().unwrap_or_default();
            assert!(!err.is_empty() && err.contains(why), "{bad}: {err}");
        }
        // From nothing: a first node.
        let first = edit(
            "",
            &serde_json::json!({ "op": "add", "node": "c1", "docker": "dev-db" }),
        )
        .unwrap_or_default();
        assert_eq!(
            Fleet::read(&first).unwrap_or_default().nodes.len(),
            1,
            "{first}"
        );
    }
}
