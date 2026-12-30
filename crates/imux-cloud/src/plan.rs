//! What OpenTofu's plan would change, said for a person to agree to.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::Value;

/// The resource that is a server.
const SERVER: &str = "google_compute_instance";

/// What a plan does to one resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Act {
    /// Made.
    Make,
    /// Changed where it is.
    Change,
    /// Taken away and made again.
    Replace,
    /// Taken away.
    Remove,
}

/// A plan's changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// The servers, each by its name in the cloud and where it is.
    pub servers: Vec<(Act, String)>,
    /// How many of the rest (networks, addresses, rules).
    pub rest: BTreeMap<Act, usize>,
}

impl Changes {
    /// Those in `shown`, what `tofu show -json PLAN` prints.
    pub fn of(shown: &Value) -> Result<Self, String> {
        let mut changes = Self::default();
        // A plan with nothing to do may leave the list out; one that is
        // no plan at all has no version either.
        if shown["format_version"].is_null() {
            return Err("OpenTofu's plan is not in the form this imux reads".to_owned());
        }
        for resource in shown["resource_changes"].as_array().into_iter().flatten() {
            let change = &resource["change"];
            let words: Vec<&str> = change["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let act = match words.as_slice() {
                ["no-op" | "read"] => continue,
                ["create"] => Act::Make,
                ["update"] => Act::Change,
                ["delete"] => Act::Remove,
                ["create", "delete"] | ["delete", "create"] => Act::Replace,
                // One not known here is never passed over.
                other => {
                    return Err(format!(
                        "OpenTofu would do something this imux does not know ({}) to {}",
                        other.join(", "),
                        resource["address"].as_str().unwrap_or("a resource"),
                    ));
                }
            };
            if resource["type"] == SERVER {
                let is = if change["after"].is_object() {
                    &change["after"]
                } else {
                    &change["before"]
                };
                let word = |key: &str| is[key].as_str().unwrap_or("?").to_owned();
                changes.servers.push((
                    act,
                    format!(
                        "{} ({}, {})",
                        word("name"),
                        word("machine_type"),
                        word("zone")
                    ),
                ));
            } else {
                *changes.rest.entry(act).or_default() += 1;
            }
        }
        changes.servers.sort();
        Ok(changes)
    }

    /// Whether there is nothing to do.
    #[must_use]
    pub fn none(&self) -> bool {
        self.servers.is_empty() && self.rest.is_empty()
    }

    /// Whether a server is made.
    #[must_use]
    pub fn makes_a_server(&self) -> bool {
        self.servers.iter().any(|(act, _)| *act == Act::Make)
    }

    /// Said, a line each.
    #[must_use]
    pub fn said(&self) -> String {
        let word = |act: Act| match act {
            Act::Make => "make",
            Act::Change => "change",
            Act::Replace => "replace",
            Act::Remove => "remove",
        };
        let mut said = String::new();
        for (act, server) in &self.servers {
            let _ = writeln!(said, "  {} server {server}", word(*act));
        }
        for (act, count) in &self.rest {
            let _ = writeln!(
                said,
                "  {} {count} of what goes with them (networks, addresses, firewall rules, keys' places)",
                word(*act)
            );
        }
        said
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;
    use serde_json::json;

    fn change(kind: &str, actions: &[&str], after: &Value, before: &Value) -> Value {
        json!({ "address": format!("{kind}.x"), "type": kind,
                "change": { "actions": actions, "after": after, "before": before } })
    }

    #[test]
    fn a_plan_is_said_servers_first_and_nothing_passed_over() {
        let eu = json!({ "name": "imux-relay-eu", "zone": "europe-west1-b", "machine_type": "e2-micro" });
        let plan = json!({ "format_version": "1.2", "resource_changes": [
            change("google_compute_network", &["create"], &json!({}), &Value::Null),
            change("google_compute_address", &["create"], &json!({}), &Value::Null),
            change(SERVER, &["create"], &eu, &Value::Null),
            change(SERVER, &["delete"], &Value::Null, &eu),
            change("google_compute_image", &["read"], &json!({}), &Value::Null),
            change("google_compute_firewall", &["no-op"], &json!({}), &json!({})),
        ]});
        let changes = Changes::of(&plan).unwrap();
        assert_eq!(changes.rest, BTreeMap::from([(Act::Make, 2)]));
        let said = changes.said();
        assert!(
            said.starts_with(
                "  make server imux-relay-eu (e2-micro, europe-west1-b)\n  remove server"
            ),
            "{said}"
        );
        let nothing = Changes::of(&json!({ "format_version": "1.2" })).unwrap();
        assert!(nothing.none());
        assert!(Changes::of(&json!({})).is_err());
        let odd = json!({ "format_version": "1.2", "resource_changes": [
            change(SERVER, &["forget"], &eu, &eu),
        ]});
        assert!(Changes::of(&odd).unwrap_err().contains("forget"));
    }
}
