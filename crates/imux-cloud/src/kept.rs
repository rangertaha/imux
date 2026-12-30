//! What `imux cloud` keeps, in imux's encrypted database: the setup, each
//! relay, and OpenTofu's state.

use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use imux_kernel::keychain::Keychain;
use imux_state::state::State;
use serde::{Deserialize, Serialize};

const SETUP: &str = "cloud.setup";
const RELAY: &str = "cloud.relay";
/// A relay gone, by its ID, that the session was not told of yet.
const GONE: &str = "cloud.gone";
const STATE: &str = "cloud.state";
/// The one cloud there is so far, as setup and state are named.
const GOOGLE: &str = "google";

/// Where a server's imux comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The newest image Packer made in the project.
    Image,
    /// A release's archive, and its SHA-256.
    Archive {
        /// Where it is.
        url: String,
        /// What it has to hash to.
        sha256: String,
    },
}

/// What `imux cloud init` was told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setup {
    /// The Google Cloud project.
    pub project: String,
    /// Where its servers' imux comes from.
    pub source: Source,
    /// The CA whose nodes the relays serve: its root key.
    pub root: String,
}

/// A relay asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relay {
    /// The region it is in.
    pub region: String,
    /// Its peer ID.
    pub id: String,
    /// Whether its key is in the cloud's secret store.
    pub keyed: bool,
}

/// The records, open.
#[derive(Clone)]
pub struct Records(Arc<State>);

impl std::fmt::Debug for Records {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Records")
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |at| u64::try_from(at.as_millis()).unwrap_or(u64::MAX))
}

impl Records {
    /// Those in imux's state folder `folder`. With no keychain there is
    /// no encrypted database, and nothing is kept in files instead.
    pub fn open(folder: &Path) -> Result<Self, String> {
        #[expect(clippy::unnecessary_wraps, reason = "what `state` takes")]
        fn keychain(_: &Path) -> Option<Keychain> {
            Some(Keychain::here())
        }
        imux_state::kept::state(folder, keychain)?
            .map(Self)
            .ok_or_else(|| {
                "imux cloud keeps its records in imux's encrypted database, \
                 which needs a system keychain: none answers here"
                    .to_owned()
            })
    }

    fn read<T: serde::de::DeserializeOwned>(
        &self,
        kind: &str,
        name: &str,
    ) -> Result<Option<T>, String> {
        self.0
            .get(kind, name)?
            .map(|kept| serde_json::from_str(&kept.text))
            .transpose()
            .map_err(|err| format!("{kind} {name}: {err}"))
    }

    fn write<T: Serialize>(&self, kind: &str, name: &str, what: &T) -> Result<(), String> {
        let text = serde_json::to_string(what).map_err(|err| err.to_string())?;
        self.0.put(kind, name, &text, now())
    }

    /// The setup, once there is one.
    pub fn setup(&self) -> Result<Option<Setup>, String> {
        self.read(SETUP, GOOGLE)
    }

    /// `setup` kept in place of the one there.
    pub fn keep_setup(&self, setup: &Setup) -> Result<(), String> {
        self.write(SETUP, GOOGLE, setup)
    }

    /// The relays, by name.
    pub fn relays(&self) -> Result<Vec<(String, Relay)>, String> {
        self.0
            .names(RELAY)?
            .into_iter()
            .filter_map(|(name, _)| match self.read(RELAY, &name) {
                Ok(relay) => relay.map(|relay| Ok((name, relay))),
                Err(why) => Some(Err(why)),
            })
            .collect()
    }

    /// Relay `name` kept.
    pub fn keep_relay(&self, name: &str, relay: &Relay) -> Result<(), String> {
        self.write(RELAY, name, relay)
    }

    /// Relay `name` kept no longer.
    pub fn forget_relay(&self, name: &str) -> Result<(), String> {
        self.0.delete(RELAY, name).map(drop)
    }

    /// Relay `name`, its server gone, kept no longer but for its ID: the
    /// session's mesh is to be told ([`Self::untold`]).
    pub fn relay_gone(&self, name: &str, relay: &Relay) -> Result<(), String> {
        self.write(GONE, &relay.id, &name)?;
        self.forget_relay(name)
    }

    /// The relays gone that the session's mesh was not told of: the ID
    /// and the name of each.
    pub fn untold(&self) -> Result<Vec<(String, String)>, String> {
        self.0
            .names(GONE)?
            .into_iter()
            .filter_map(|(id, _)| match self.read(GONE, &id) {
                Ok(name) => name.map(|name| Ok((id, name))),
                Err(why) => Some(Err(why)),
            })
            .collect()
    }

    /// The session's mesh told of those `gone`.
    pub fn told(&self, gone: &[(String, String)]) -> Result<(), String> {
        gone.iter()
            .try_for_each(|(id, _)| self.0.delete(GONE, id).map(drop))
    }

    /// OpenTofu's state, as it wrote it.
    pub fn state(&self) -> Result<Option<String>, String> {
        Ok(self.0.get(STATE, GOOGLE)?.map(|kept| kept.text))
    }

    /// `text` kept as OpenTofu's state; none, none kept.
    pub fn keep_state(&self, text: Option<&str>) -> Result<(), String> {
        match text {
            Some(text) => self.0.put(STATE, GOOGLE, text, now()),
            None => self.0.delete(STATE, GOOGLE).map(drop),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test fails by it")]

    use super::*;

    /// The state no longer served, nothing has the database still: closed
    /// then as the program ends, by no thread it does not wait for.
    #[test]
    fn the_database_is_let_go_of_with_the_state_served() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/imux-cloud-scratch")
            .join(format!("served-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let chain = Keychain::Folder(dir.join("keychain"));
        // A busy disk has the keychain's file written late.
        let wait = std::time::Duration::from_secs(60);
        let records = Records(Arc::new(
            State::open(&dir.join("kept"), &chain, wait).unwrap(),
        ));
        for _ in 0..200 {
            drop(crate::backend::Served::start(records.clone()).unwrap());
            assert_eq!(Arc::strong_count(&records.0), 1);
        }
        drop(records);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
