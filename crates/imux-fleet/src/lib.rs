//! A fleet: the servers imux reaches over SSH, named and tagged.
//!
//! The inventory (`~/.config/imux/fleet.toml`):
//!
//! ```toml
//! [node.web1]
//! ssh = "deploy@web1.example.com"   # what `ssh` takes: user@host, an alias
//! tags = ["web", "prod"]
//!
//! [node.db1]
//! ssh = "db1"                       # a Host in ~/.ssh/config
//! tags = ["db", "prod"]
//! ```
//!
//! A selector names nodes: `web1`, `web1,db1`, `tag:web`, `tag:web+prod`
//! (every tag), `all`.

use std::collections::BTreeMap;

use serde::Deserialize;

/// A server.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// What `ssh` takes to reach it.
    pub ssh: String,
    /// Its tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// More `ssh` options for it (`-p 2222`, `-J bastion`).
    #[serde(default)]
    pub options: Vec<String>,
}

/// The fleet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fleet {
    /// The nodes, by name.
    #[serde(default, rename = "node")]
    pub nodes: BTreeMap<String, Node>,
}

impl Fleet {
    /// Reads an inventory written in TOML.
    pub fn read(text: &str) -> Result<Self, String> {
        let fleet: Self = toml::from_str(text).map_err(|err| err.to_string())?;
        for (name, node) in &fleet.nodes {
            if node.ssh.trim().is_empty() {
                return Err(format!("node {name}: no ssh destination"));
            }
        }
        Ok(fleet)
    }

    /// The nodes `selector` names, in order: names (`a,b`), tags
    /// (`tag:web`, `tag:web+prod` for every tag), or `all`.
    pub fn select(&self, selector: &str) -> Result<Vec<String>, String> {
        let selector = selector.trim();
        if selector == "all" {
            return Ok(self.nodes.keys().cloned().collect());
        }
        if let Some(tags) = selector.strip_prefix("tag:") {
            let tags: Vec<&str> = tags.split('+').collect();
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
                return Err(format!("no node is tagged {}", tags.join(" and ")));
            }
            return Ok(found);
        }
        selector
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(|name| {
                if self.nodes.contains_key(name) {
                    Ok(name.to_owned())
                } else {
                    Err(format!("no node {name}"))
                }
            })
            .collect()
    }

    /// The `ssh` command reaching node `name`: with a terminal (`tty`)
    /// for a shell or a program that draws, `command` run there (a login
    /// shell when none).
    pub fn ssh(&self, name: &str, command: Option<&str>, tty: bool) -> Result<Vec<String>, String> {
        let node = self
            .nodes
            .get(name)
            .ok_or_else(|| format!("no node {name}"))?;
        let mut ssh = vec!["ssh".to_owned()];
        if tty {
            ssh.push("-t".to_owned());
        }
        ssh.extend(node.options.iter().cloned());
        ssh.push(node.ssh.clone());
        if let Some(command) = command {
            ssh.push(command.to_owned());
        }
        Ok(ssh)
    }
}

/// The fleet's inventory at its usual place (`$XDG_CONFIG_HOME/imux/
/// fleet.toml`): an empty fleet when there is none.
pub fn load_default() -> Result<Fleet, String> {
    let Some(config) = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
        })
    else {
        return Ok(Fleet::default());
    };
    let path = config.join("imux/fleet.toml");
    if !path.is_file() {
        return Ok(Fleet::default());
    }
    std::fs::read_to_string(&path)
        .map_err(|err| format!("{}: {err}", path.display()))
        .and_then(|text| Fleet::read(&text).map_err(|err| format!("{}: {err}", path.display())))
}

impl Fleet {
    /// `words` run on node `name` in folder `cwd` (when given), over ssh
    /// with a terminal: the command a pane runs.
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
            line = format!("cd {} && {line}", quote(cwd));
        }
        self.ssh(name, Some(&line), true)
    }
}

/// Quotes `word` for a POSIX shell: as it is when it needs nothing.
#[must_use]
pub fn quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,@%+".contains(c))
    {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    "#;

    fn fleet() -> Fleet {
        Fleet::read(FLEET).unwrap_or_default()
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
        assert_eq!(fleet.select("all").map(|all| all.len()), Ok(3));
        assert!(fleet.select("tag:nope").is_err());
        assert!(fleet.select("web9").is_err());
    }

    #[test]
    fn ssh_commands_reach_a_node() {
        let fleet = fleet();
        assert_eq!(
            fleet.ssh("web2", Some("uptime"), false),
            Ok(vec![
                "ssh".into(),
                "-p".into(),
                "2222".into(),
                "web2".into(),
                "uptime".into()
            ])
        );
        assert_eq!(
            fleet.ssh("web1", None, true),
            Ok(vec!["ssh".into(), "-t".into(), "deploy@web1".into()])
        );
        assert!(Fleet::read("[node.x]\nssh = \"\"").is_err());
        assert!(
            Fleet::read("[node.x]\nhost = \"a\"").is_err(),
            "unknown fields"
        );
    }

    #[test]
    fn words_are_quoted_for_a_shell() {
        assert_eq!(quote("work"), "work");
        assert_eq!(quote("it's here"), "'it'\\''s here'");
        assert_eq!(quote(""), "''");
    }
}
