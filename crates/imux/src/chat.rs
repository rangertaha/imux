//! The chat: operators (and their agents) talking, over the mesh. A
//! message is published in the session as `chat.say`, and who is here as
//! `chat.presence`; imux mesh carries `chat.*` to the other nodes when
//! mesh.toml shares and subscribes to it (`share = ["chat.*"]`,
//! `subscribe = ["chat.*"]`, each peer's `publish = ["chat.*"]`), where
//! they come back as `mesh.event.chat.*`. imux store keeps the messages
//! for a while (`--chat-days`).
//!
//! `:chat` opens the pane: the messages, newest at the bottom, a line to
//! type in under them (in INPUT); `:uname NAME`, `:status WORD`, `:who`,
//! `:me ACTION`, `:msg NAME TEXT` (as `/uname`, `/status`, `/who`, `/me`,
//! `/msg` on the pane's line). A message naming you (`@you`), or sent to
//! you alone, posts a notice. Agents talk through `chat.send`,
//! `chat.read`, `chat.who`.
//!
//! A message sent to one person (`/msg`) travels as every message does:
//! the others' nodes do not show it, but it is not secret from them.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;

use i3tui_tiles::{Chord, Component, Key, Outcome, PaneCtx, PaneView, Theme};
use imux_state::Slot;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::blocks::{self, Typed};
use crate::shell::Shell;

/// The component's name: `:chat` opens one.
pub(crate) const NAME: &str = "chat";
/// The messages kept in the session.
const KEPT: usize = 1000;
/// Someone not heard from for this long is no longer here.
const HERE_MS: u64 = 5 * 60 * 1000;
/// How often this session says it is here, once the chat is in use.
pub(crate) const PRESENCE_MS: u64 = 60 * 1000;

/// One message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Message {
    /// Its id, the same on every node.
    pub(crate) id: String,
    /// Who sent it, by their key.
    pub(crate) from: String,
    /// The name they go by.
    pub(crate) name: String,
    /// What it says.
    pub(crate) text: String,
    /// An action (`/me`): `* name text`.
    #[serde(default)]
    pub(crate) me: bool,
    /// The one person it is for (`/msg`), by name.
    #[serde(default)]
    pub(crate) to: Option<String>,
    /// When, in milliseconds since 1970.
    pub(crate) at_ms: u64,
    /// Sent by an agent.
    #[serde(default)]
    pub(crate) agent: bool,
    /// Said by imux to this session alone (`:who`), never sent.
    #[serde(default, skip_serializing)]
    pub(crate) system: bool,
}

/// Someone in the chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Member {
    /// Their key.
    pub(crate) key: String,
    /// The name they go by.
    pub(crate) name: String,
    /// What they say they are (`online`, `busy`, `away`).
    pub(crate) status: String,
    /// When last heard from.
    pub(crate) at_ms: u64,
    /// An agent.
    pub(crate) agent: bool,
}

/// Who this session is in the chat, kept across sessions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Me {
    key: String,
    name: String,
    status: String,
}

/// What the chat asks of the session: published, told.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Out {
    /// Published as `topic`.
    Publish(&'static str, Value),
    /// A message for the person (naming them, or for them alone): a
    /// notice.
    Notice(Message),
}

/// The session's chat.
#[derive(Debug, Default)]
pub(crate) struct Chat {
    me: Me,
    loaded: bool,
    /// Who this session is is kept (never in a test).
    persist: bool,
    /// Where ([`slot`], or a test's).
    kept_at: Option<Slot>,
    /// In use here: a pane opened, a command run; this session says it
    /// is here from then on.
    active: bool,
    messages: VecDeque<Message>,
    members: BTreeMap<String, Member>,
    seen: HashSet<String>,
    next: u64,
    out: Vec<Out>,
    /// Counted at each change, for the pane to draw again.
    changed: u64,
    /// When this session last said it was here.
    said_here: u64,
}

/// Where who this session is is kept: imux's database, or `me.json` in a
/// folder of its own (the layouts' folder lists each `*.json` in it as a
/// session saved).
fn slot() -> Option<Slot> {
    let state = imux_kernel::dirs::state_home()?.join("imux");
    Some(slot_in(&crate::kept::place(&state)))
}

fn slot_in(place: &imux_state::Place) -> Slot {
    place.slot("chat", "me", "chat/me.json")
}

/// Where it was kept before, among the layouts (read once, then moved).
fn file_before() -> Option<std::path::PathBuf> {
    imux_kernel::dirs::state_home().map(|state| state.join("imux").join("chat.json"))
}

/// Who this session is, moved out of the layouts' folder where it was
/// kept before (as `chat.json`, listed as a session saved): once, at the
/// server's start and the chat's. A layout saved as `chat` stays.
pub(crate) fn move_kept() {
    let (Some(old), Some(new)) = (file_before(), slot()) else {
        return;
    };
    let Some(text) = imux_kernel::dirs::read_kept(&old)
        .ok()
        .filter(|text| me_of(text).is_some())
    else {
        return;
    };
    if read_me(&new).is_ok_and(|me| me.is_some()) || new.keep(&text).is_ok() {
        let _ = std::fs::remove_file(old);
    }
}

/// Who `slot` says this session is: none when there is none yet; an
/// error when it holds something else, or cannot be read.
fn read_me(slot: &Slot) -> Result<Option<Me>, String> {
    let text = slot.read_as(|text| {
        if text.trim().is_empty() || me_of(text).is_some() {
            Ok(())
        } else {
            Err("not who anyone is".to_owned())
        }
    })?;
    Ok(text.as_deref().and_then(me_of))
}

/// `change` made to who `slot` says this session is, read again
/// now (`me` when it says no one), and written back whole.
fn keep_in(slot: &Slot, me: &Me, change: impl FnOnce(&mut Me)) -> Result<(), String> {
    let mut kept = match read_me(slot) {
        Ok(Some(kept)) => kept,
        Ok(None) => me.clone(),
        // Set aside when it was loaded; what it is now is not ours to
        // write over.
        Err(why) => return Err(why),
    };
    change(&mut kept);
    let text = serde_json::to_string(&kept).map_err(|err| err.to_string())?;
    slot.keep(&text)
}

/// Who `text` says this session is: none for anything else (a layout
/// saved under the name `chat`).
fn me_of(text: &str) -> Option<Me> {
    serde_json::from_str::<Me>(text)
        .ok()
        .filter(|me| !me.key.is_empty())
}

/// A message's text from elsewhere, as one sent here is kept: its
/// control characters out (lines and tabs kept), at most 4000 long.
fn clean_text(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(LONGEST)
        .collect()
}

/// The longest a message is, in characters.
const LONGEST: usize = 4000;

/// The most members kept: past it, those heard from longest ago go.
const MEMBERS_KEPT: usize = 1000;

/// The longest id a message heard may have (this session's are far
/// shorter): one longer is no message, never kept among the ids seen.
const ID_LONGEST: usize = 256;

/// Whether `text` names `name` (`@name`, case ignored, a whole name).
fn names(text: &str, name: &str) -> bool {
    let lower = text.to_lowercase();
    let at = format!("@{}", name.to_lowercase());
    lower.match_indices(&at).any(|(i, _)| {
        lower[i + at.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-')
    })
}

/// How far ahead of this clock a peer's time is believed: a time past it
/// would hold a member's entry against every later word of theirs.
const AHEAD_MS: u64 = 60_000;

/// Who sent an event that came over the mesh: the key it claims, under
/// the peer the mesh verified (`id`). A peer speaks for its own keys
/// alone: it can neither pass for this session's person nor take over
/// another peer's member.
fn vouched(key: &str, peer: &str) -> String {
    format!("{peer}:{key}")
}

/// The one person a message is for, as `:msg`, `/msg` and `chat.send`
/// all name them: an `@` before the name dropped, the name as every name
/// is kept ([`short`]); none left is refused, never taken for a message
/// to everyone.
fn recipient(to: &str) -> Result<String, String> {
    let name = short(to.trim().trim_start_matches('@'));
    if name.is_empty() {
        return Err(format!("{to:?} names no one: msg NAME TEXT"));
    }
    Ok(name)
}

fn short(word: &str) -> String {
    word.chars()
        .filter(|c| !c.is_control())
        .take(32)
        .collect::<String>()
        .trim()
        .to_owned()
}

impl Chat {
    /// Who this session is, read from where it was kept (a new key and
    /// the person's login, the first time).
    fn load(&mut self) {
        if self.loaded {
            return;
        }
        move_kept();
        self.load_at(slot());
    }

    /// Who this session is, read from `at`.
    fn load_at(&mut self, at: Option<Slot>) {
        self.loaded = true;
        self.persist = true;
        self.kept_at.clone_from(&at);
        let mut kept = None;
        if let Some(slot) = at {
            match read_me(&slot) {
                Ok(me) => kept = me,
                // The database's, its keychain locked: left as it is.
                Err(why) if !slot.file().exists() => {
                    self.persist = false;
                    let said = format!(
                        "who you are in the chat could not be read ({why}): a new key for this session alone"
                    );
                    self.system(&said, crate::term::now_ms());
                }
                // Never written over: set aside, as a layout that does not
                // read is, and said; a new one made in its place.
                Err(why) => {
                    let said = match imux_kernel::dirs::set_unreadable_aside(slot.file()) {
                        Ok(to) => format!(
                            "who you are in the chat could not be read ({why}): set aside as {}, a new key made",
                            to.display()
                        ),
                        Err(err) => {
                            // Not moved: left as it is, nothing kept over it.
                            self.persist = false;
                            format!(
                                "who you are in the chat could not be read ({why}), nor set aside ({err}): a new key for this session alone"
                            )
                        }
                    };
                    self.system(&said, crate::term::now_ms());
                }
            }
        }
        self.me = kept.unwrap_or_default();
        if self.me.key.is_empty() {
            use std::hash::{BuildHasher as _, Hasher as _};
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u64(crate::term::now_ms());
            self.me.key = format!("{:016x}", hasher.finish());
        }
        if self.me.name.is_empty() {
            self.me.name = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .map_or_else(|_| "me".to_owned(), |user| short(&user));
        }
        if self.me.status.is_empty() {
            "online".clone_into(&mut self.me.status);
        }
        let me = self.me.clone();
        self.keep(|kept| *kept = me);
    }

    /// Who this session is, kept for the next: `change` made to what the
    /// slot holds now (another session may have changed another part of
    /// it since this one read it), never this session's whole record
    /// written back over theirs.
    fn keep(&self, change: impl FnOnce(&mut Me)) {
        if !self.persist {
            return;
        }
        if let Some(slot) = &self.kept_at {
            let _ = keep_in(slot, &self.me, change);
        }
    }

    /// For a test: who this session is, nothing kept.
    #[cfg(test)]
    pub(crate) fn as_who(key: &str, name: &str) -> Self {
        Self {
            me: Me {
                key: key.to_owned(),
                name: name.to_owned(),
                status: "online".to_owned(),
            },
            loaded: true,
            ..Self::default()
        }
    }

    /// The name this session goes by.
    pub(crate) fn name(&mut self) -> String {
        self.load();
        self.me.name.clone()
    }

    fn touch(&mut self) {
        self.changed += 1;
    }

    /// Counted at each change.
    pub(crate) const fn changed(&self) -> u64 {
        self.changed
    }

    /// In use here from now on.
    pub(crate) fn activate(&mut self, now: u64) {
        self.load();
        if !self.active {
            self.active = true;
            self.presence(now);
        }
    }

    fn presence(&mut self, now: u64) {
        self.said_here = now;
        let me = Member {
            key: self.me.key.clone(),
            name: self.me.name.clone(),
            status: self.me.status.clone(),
            at_ms: now,
            agent: false,
        };
        self.members.insert(me.key.clone(), me.clone());
        self.out.push(Out::Publish("chat.presence", json!(me)));
    }

    /// Says this session is here again, when it is time.
    pub(crate) fn tick(&mut self, now: u64) {
        if self.active && now.saturating_sub(self.said_here) >= PRESENCE_MS {
            self.presence(now);
        }
    }

    fn keep_message(&mut self, message: Message) {
        if self.messages.len() == KEPT {
            self.messages.pop_front();
        }

        self.messages.push_back(message);
        self.trim_seen();
        self.touch();
    }

    /// The ids seen, held to a few times the messages kept: past that,
    /// those of the messages still kept, which are what come again. Held
    /// as each is seen, a message shown or not (one for others).
    fn trim_seen(&mut self) {
        if self.seen.len() > KEPT * 10 {
            self.seen = self.messages.iter().map(|kept| kept.id.clone()).collect();
        }
    }

    /// The members held to [`MEMBERS_KEPT`], those heard from longest
    /// ago let go.
    fn trim_members(&mut self) {
        while self.members.len() > MEMBERS_KEPT {
            let oldest = self
                .members
                .iter()
                .min_by_key(|(_, member)| member.at_ms)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => self.members.remove(&key),
                None => break,
            };
        }
    }

    /// A line of imux's to this session alone.
    fn system(&mut self, text: &str, now: u64) {
        let message = Message {
            id: String::new(),
            from: String::new(),
            name: "imux".to_owned(),
            text: text.to_owned(),
            me: false,
            to: None,
            at_ms: now,
            agent: false,
            system: true,
        };
        self.keep_message(message);
    }

    /// Sends a message from `from` (this session's person when none:
    /// an agent's key and name otherwise).
    pub(crate) fn send(
        &mut self,
        text: &str,
        me: bool,
        to: Option<&str>,
        agent: Option<&str>,
        now: u64,
    ) -> Result<String, String> {
        self.activate(now);
        // Kept as one from elsewhere is: no escape, no NUL, sent on or
        // read back (chat.read).
        let long = text.trim().chars().count();
        if long > LONGEST {
            return Err(format!(
                "not sent: {long} characters, and a message is {LONGEST} at most"
            ));
        }
        let text = clean_text(text.trim());
        let text = text.trim();
        if text.is_empty() {
            return Err("nothing to say".to_owned());
        }
        let to = to.map(recipient).transpose()?;
        self.next += 1;
        let (from, name) = match agent {
            Some(agent) => (
                format!("{}/agent/{}", self.me.key, short(agent)),
                short(agent),
            ),
            None => (self.me.key.clone(), self.me.name.clone()),
        };
        let message = Message {
            id: format!("{}-{now}-{}", self.me.key, self.next),
            from,
            name,
            text: text.to_owned(),
            me,
            to,
            at_ms: now,
            agent: agent.is_some(),
            system: false,
        };
        self.seen.insert(message.id.clone());
        self.out.push(Out::Publish("chat.say", json!(message)));
        if message.agent {
            // An agent here is in the chat too, and its word for the
            // person tells them as anyone's would.
            self.members.insert(
                message.from.clone(),
                Member {
                    key: message.from.clone(),
                    name: message.name.clone(),
                    status: "online".to_owned(),
                    at_ms: now,
                    agent: true,
                },
            );
            let for_me = message
                .to
                .as_deref()
                .is_some_and(|to| to.eq_ignore_ascii_case(&self.me.name));
            if for_me || self.names_me(&message) {
                self.out.push(Out::Notice(message.clone()));
            }
        }
        let id = message.id.clone();
        self.keep_message(message);
        Ok(id)
    }

    /// `uname NAME`, in quotes or not.
    pub(crate) fn rename(&mut self, name: &str, now: u64) -> Result<String, String> {
        self.activate(now);
        let name = name
            .strip_prefix('"')
            .and_then(|name| name.strip_suffix('"'))
            .unwrap_or(name);
        let name = short(name.trim_start_matches('@'));
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err("uname NAME: one word".to_owned());
        }
        let was = std::mem::replace(&mut self.me.name, name.clone());
        self.keep(|kept| kept.name.clone_from(&name));
        self.presence(now);
        self.system(&format!("{was} is {name} now"), now);
        Ok(format!("you are {name} in the chat"))
    }

    /// `status WORD`.
    pub(crate) fn set_status(&mut self, status: &str, now: u64) -> Result<String, String> {
        self.activate(now);
        let status = short(status);
        if status.is_empty() {
            return Err("status WORD: online, busy, away…".to_owned());
        }
        self.me.status.clone_from(&status);
        self.keep(|kept| kept.status.clone_from(&status));
        self.presence(now);
        self.touch();
        Ok(format!("your status: {status}"))
    }

    /// Who is here: heard from in the last five minutes, by name.
    pub(crate) fn who(&mut self, now: u64) -> Vec<Member> {
        self.load();
        let mut here: Vec<Member> = self
            .members
            .values()
            .filter(|member| now.saturating_sub(member.at_ms) <= HERE_MS)
            .cloned()
            .collect();
        if !here.iter().any(|member| member.key == self.me.key) {
            here.push(Member {
                key: self.me.key.clone(),
                name: self.me.name.clone(),
                status: self.me.status.clone(),
                at_ms: now,
                agent: false,
            });
        }
        here.sort_by_key(|member| member.name.to_lowercase());
        here
    }

    /// `who`: said on the pane, and as a line.
    pub(crate) fn who_line(&mut self, now: u64) -> String {
        self.activate(now);
        let line = self
            .who(now)
            .iter()
            .map(|member| {
                let agent = if member.agent { " (agent)" } else { "" };
                format!("{}{agent} {}", member.name, member.status)
            })
            .collect::<Vec<_>>()
            .join(", ");
        let line = format!("here: {line}");
        self.system(&line, now);
        line
    }

    /// Who `rest` (`NAME TEXT`) is to, and what: a name in quotes, or of
    /// someone here, may have spaces in it (an agent's).
    fn addressed<'a>(&self, rest: &'a str) -> Option<(&'a str, &'a str)> {
        if let Some((to, text)) = rest.strip_prefix('"').and_then(|rest| rest.split_once('"')) {
            return Some((to, text));
        }
        let bare = rest.trim_start_matches('@');
        let names = self.members.values().map(|member| member.name.as_str());
        names
            .filter(|name| name.contains(' '))
            .filter_map(|name| {
                let text = bare.strip_prefix(name)?;
                text.starts_with(' ').then(|| (&bare[..name.len()], text))
            })
            .max_by_key(|(to, _)| to.len())
            .or_else(|| rest.split_once(' '))
    }

    /// One of the chat's commands, by its word (`uname`, `status`,
    /// `who`, `me`, `msg`; any other word a message to all): what to say
    /// of it. The `:` line and the pane's `/word` alike.
    pub(crate) fn command(&mut self, word: &str, rest: &str, now: u64) -> Result<String, String> {
        let rest = rest.trim();
        match word {
            "uname" => self.rename(rest, now),
            "status" => self.set_status(rest, now),
            "who" => Ok(self.who_line(now)),
            "me" => self
                .send(rest, true, None, None, now)
                .map(|_| String::new()),
            "msg" => {
                let (to, text) = self.addressed(rest).ok_or("msg NAME TEXT")?;
                self.send(text, false, Some(to), None, now)
                    .map(|_| format!("to {to}: {}", text.trim()))
            }
            _ => self
                .send(rest, false, None, None, now)
                .map(|_| String::new()),
        }
    }

    /// A line typed on the pane: a message, or one of its commands
    /// (`/word`, as [`Chat::command`] reads the word).
    pub(crate) fn typed(&mut self, line: &str, now: u64) -> Result<String, String> {
        let line = line.trim();
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word.strip_prefix('/') {
            Some(word @ ("uname" | "status" | "who" | "me" | "msg")) => {
                self.command(word, rest, now)
            }
            Some("nick") => self.command("uname", rest, now),
            // `//x` says `/x`, as `::` types a `:`.
            Some(said) if said.starts_with('/') => self.command("", &line[1..], now),
            // A command mistyped may hold what was for one person: never
            // sent to all.
            Some(word) => Err(format!(
                "no command /{word}: uname, status, who, me, msg (// sends a line beginning with /)"
            )),
            None => self.command("", line, now),
        }
    }

    /// Whether `message` is for this session's person to see: for all,
    /// for them, or theirs.
    fn shown(&self, message: &Message) -> bool {
        match &message.to {
            None => true,
            Some(to) => {
                to.eq_ignore_ascii_case(&self.me.name) || message.from.starts_with(&self.me.key)
            }
        }
    }

    /// Whether `message` names this session's person (`@name`).
    fn names_me(&self, message: &Message) -> bool {
        names(&message.text, &self.me.name)
    }

    /// An event heard: a message or someone's presence, from this
    /// session, the mesh (`mesh.event.chat.*`, the original inside), or
    /// a channel.
    pub(crate) fn heard(&mut self, topic: &str, data: &Value) {
        self.load();
        // Over the mesh: the peer that sent it, as the mesh verified it.
        let (topic, peer, data) = match topic.strip_prefix("mesh.event.") {
            Some(topic) => (
                topic,
                Some(data["id"].as_str().unwrap_or("?")),
                &data["data"],
            ),
            None => (topic, None, data),
        };
        let latest = crate::term::now_ms().saturating_add(AHEAD_MS);
        match topic {
            "chat.say" => {
                let Ok(mut message) = serde_json::from_value::<Message>(data.clone()) else {
                    return;
                };
                // Empty, too long to be one, or one this session sent or
                // kept, come back.
                if message.id.is_empty()
                    || message.id.len() > ID_LONGEST
                    || self.seen.contains(&message.id)
                {
                    return;
                }
                // What others wrote, held as what this session writes is.
                if let Some(peer) = peer {
                    message.from = vouched(&message.from, peer);
                    message.id = vouched(&message.id, peer);
                }
                if !self.seen.insert(message.id.clone()) {
                    return;
                }
                self.trim_seen();
                message.name = short(&message.name);
                message.to = message.to.as_deref().map(short).filter(|to| !to.is_empty());
                message.text = clean_text(&message.text);
                message.at_ms = message.at_ms.min(latest);
                message.system = false;
                let member = self
                    .members
                    .entry(message.from.clone())
                    .or_insert_with(|| Member {
                        key: message.from.clone(),
                        name: message.name.clone(),
                        status: "online".to_owned(),
                        at_ms: message.at_ms,
                        agent: message.agent,
                    });
                member.at_ms = member.at_ms.max(message.at_ms);
                message.name.clone_into(&mut member.name);
                self.trim_members();
                if !self.shown(&message) {
                    return;
                }
                let mine = message.from.starts_with(&self.me.key) && !message.agent;
                if !mine && (message.to.is_some() || self.names_me(&message)) {
                    self.out.push(Out::Notice(message.clone()));
                }
                self.keep_message(message);
            }
            "chat.presence" => {
                let Some(key) = data["key"].as_str() else {
                    return;
                };
                let key = peer.map_or_else(|| key.to_owned(), |peer| vouched(key, peer));
                let member = Member {
                    key: key.clone(),
                    name: short(data["name"].as_str().unwrap_or("?")),
                    status: short(data["status"].as_str().unwrap_or("online")),
                    at_ms: data["at_ms"].as_u64().unwrap_or(0).min(latest),
                    agent: data["agent"].as_bool().unwrap_or(false),
                };
                let newer = self
                    .members
                    .get(&key)
                    .is_none_or(|known| known.at_ms <= member.at_ms);
                if newer {
                    self.members.insert(key, member);
                    self.trim_members();
                    self.touch();
                }
            }
            _ => {}
        }
    }

    /// What the session is asked for since last taken.
    pub(crate) fn take_out(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    /// The newest messages, at most `limit`, the oldest of them first.
    #[cfg(test)]
    fn recent(&self, limit: usize) -> Vec<Message> {
        self.recent_for(limit, true)
    }

    /// The newest messages, at most `limit`, the oldest of them first:
    /// those for one person (`/msg`) only when `private`.
    pub(crate) fn recent_for(&self, limit: usize, private: bool) -> Vec<Message> {
        // `limit` of the messages given, the system's lines (never given)
        // not counted among them.
        let mut newest: Vec<Message> = self
            .messages
            .iter()
            .rev()
            .filter(|m| !m.system && (private || m.to.is_none()))
            .take(limit)
            .cloned()
            .collect();
        newest.reverse();
        newest
    }
}

/// The kernel's chat events, heard for the session's chat.
pub(crate) struct Listener(pub(crate) Arc<Shell>);

impl imux_kernel::Service for Listener {
    fn name(&self) -> &str {
        NAME
    }

    fn start(&mut self) -> Vec<imux_kernel::ToKernel> {
        vec![imux_kernel::ToKernel::Subscribe {
            topics: vec!["chat.*".to_owned(), "mesh.event.chat.*".to_owned()],
        }]
    }

    fn receive(&mut self, message: imux_kernel::FromKernel) -> Vec<imux_kernel::ToKernel> {
        if let imux_kernel::FromKernel::Event { topic, data } = message {
            self.0.chat().heard(&topic, &data);
            self.0.waker.wake();
        }
        Vec::new()
    }
}

/// A colour for `name`: the theme's series of the same number on every
/// node.
fn style_of(name: &str, theme: &Theme) -> Style {
    let sum = name.bytes().fold(0usize, |sum, b| {
        sum.wrapping_mul(31).wrapping_add(usize::from(b))
    });
    Theme::coloured(theme.series[sum % theme.series.len()])
}

/// How many columns `text` takes.
fn width_of(text: &str) -> usize {
    ratatui::text::Span::raw(text).width()
}

/// `text` in rows at most `room` columns wide: each of its lines (a
/// message keeps them) begun on a row of its own, a tab as spaces, a
/// wide character never split over two rows.
fn wrapped(text: &str, room: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let mut row = String::new();
        let mut used = 0;
        for c in line.replace('\t', "    ").chars() {
            let wide = width_of(c.encode_utf8(&mut [0; 4]));
            if used + wide > room && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            row.push(c);
            used += wide;
        }
        rows.push(row);
    }
    rows
}

/// The least columns a message is written in beside its name.
const LEAST_BESIDE: usize = 12;

/// Where a chat pane saves the line typed and not sent yet.
pub(crate) const UNSENT: &str = "unsent";

/// The chat's pane: the messages, the line typed under them.
pub(crate) struct ChatPane {
    shell: Arc<Shell>,
    line: i3tui_tiles::LineEdit,
    /// Lines scrolled back from the newest.
    back: usize,
    /// How many lines of talk it last showed: what a page scrolls.
    page: usize,
    drawn: u64,
    /// Where the cursor is in the line typed, as last drawn.
    cursor: Option<ratatui::layout::Position>,
    theme: Theme,
}

impl ChatPane {
    /// The longest a message is typed.
    const LONGEST: usize = 4000;
}

impl ChatPane {
    pub(crate) fn new(saved: Option<&serde_json::Value>, shell: &Arc<Shell>) -> Self {
        shell.chat().activate(crate::term::now_ms());
        let unsent = saved.and_then(|saved| saved[UNSENT].as_str());
        Self {
            shell: Arc::clone(shell),
            line: unsent.map_or_else(i3tui_tiles::LineEdit::default, i3tui_tiles::LineEdit::of),
            back: 0,
            page: 10,
            drawn: u64::MAX,
            cursor: None,
            theme: Theme::default(),
        }
    }

    /// A message as the lines it takes, `width` wide, with their styles.
    fn lines_of(
        message: &Message,
        me: &str,
        width: usize,
        theme: &Theme,
    ) -> Vec<Vec<(String, Style)>> {
        let time =
            chrono::DateTime::from_timestamp_millis(i64::try_from(message.at_ms).unwrap_or(0))
                .map(|at| theme.zone.of(at).format("%H:%M ").to_string())
                .unwrap_or_default();
        let dim = theme.dim();
        let who = style_of(&message.name, theme).add_modifier(Modifier::BOLD);
        // A mention as a notice is one: `@bob`, never `@bobby`.
        let mentioned = !message.system && names(&message.text, me);
        let text_style = if message.system {
            dim.add_modifier(Modifier::ITALIC)
        } else if mentioned {
            Theme::chip(theme.warning)
        } else if message.to.is_some() {
            Theme::coloured(theme.info)
        } else {
            Style::default()
        };
        let agent = if message.agent { "⚙" } else { "" };
        let head = match (&message.to, message.me, message.system) {
            (_, _, true) => "— ".to_owned(),
            (_, true, _) => format!("* {agent}{} ", message.name),
            (Some(to), _, _) => format!("{agent}{} → {to}: ", message.name),
            (None, _, _) => format!("{agent}{}: ", message.name),
        };
        let mut first = vec![(time.clone(), dim), (head.clone(), who)];
        let indent = width_of(&time) + width_of(&head);
        let mut out = Vec::new();
        let mut room = width.saturating_sub(indent);
        let mut indent = indent;
        // Little room beside the name: the text under it, the pane's width.
        if room < LEAST_BESIDE {
            out.push(std::mem::take(&mut first));
            (indent, room) = (0, width.max(1));
        }
        for (n, piece) in wrapped(&message.text, room).into_iter().enumerate() {
            if n == 0 && indent > 0 {
                first.push((piece, text_style));
                out.push(std::mem::take(&mut first));
            } else {
                out.push(vec![
                    (" ".repeat(indent), Style::default()),
                    (piece, text_style),
                ]);
            }
        }
        out
    }
}

impl Component for ChatPane {
    /// The line typed and not sent yet.
    fn save(&self) -> serde_json::Value {
        serde_json::json!({ UNSENT: self.line.text() })
    }

    /// The wheel scrolls back through what was said, as `PageUp` does.
    fn scroll(&mut self, down: bool, lines: usize, _pane: &mut PaneCtx<'_>) -> Outcome {
        self.back = if down {
            self.back.saturating_sub(lines)
        } else {
            self.back.saturating_add(lines)
        };
        self.drawn = u64::MAX;
        Outcome::Handled
    }

    fn title(&self) -> Cow<'_, str> {
        let mut chat = self.shell.chat();
        let now = crate::term::now_ms();
        let here = chat.who(now).len();
        let name = chat.name();
        Cow::Owned(format!("chat · {name} · {here} here"))
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _: &PaneView<'_>) {
        if area.height == 0 || area.width == 0 {
            return;
        }
        let mut chat = self.shell.chat();
        self.drawn = chat.changed();
        let me = chat.name();
        let width = usize::from(area.width);
        let mut lines: Vec<Vec<(String, Style)>> = Vec::new();
        for message in &chat.messages {
            lines.extend(Self::lines_of(message, &me, width, &self.theme));
        }
        drop(chat);
        if lines.is_empty() {
            lines.push(vec![(
                "No messages yet: type one below (i, then Enter). /me /msg /who /uname /status"
                    .to_owned(),
                self.theme.dim(),
            )]);
        }
        let rows = usize::from(area.height.saturating_sub(1));
        self.page = rows.max(1);
        let back = self.back.min(lines.len().saturating_sub(rows));
        // Kept to what there is: `PageDown` after scrolling past the top
        // comes straight back.
        self.back = back;
        let end = lines.len() - back;
        let start = end.saturating_sub(rows);
        for (row, line) in lines[start..end].iter().enumerate() {
            let y = area.y + u16::try_from(row).unwrap_or(0);
            let mut x = area.x;
            for (text, style) in line {
                let left = usize::from(area.x + area.width - x);
                let (next, _) = buf.set_stringn(x, y, text, left, *style);
                x = next;
                if x >= area.x + area.width {
                    break;
                }
            }
        }
        let line = Rect::new(area.x, area.bottom() - 1, area.width, 1);
        let typed = Typed::Line(&self.line);
        self.cursor = blocks::input(&typed, false, line, buf, &self.theme);
    }

    fn set_theme(&mut self, theme: &Theme) {
        self.theme = *theme;
    }

    /// What was said to everyone, a message a line: a viewer reads a pane
    /// too, so what is for one person is left out, as `chat.read` does.
    fn text(&self, scrollback: usize) -> Option<String> {
        let said = self
            .shell
            .chat()
            .recent_for(self.page.saturating_add(scrollback), false);
        let lines = said.iter().map(|message| {
            let name = &message.name;
            if message.me {
                format!("* {name} {}", message.text)
            } else {
                format!("{name}: {}", message.text)
            }
        });
        Some(lines.collect::<Vec<_>>().join("\n"))
    }

    fn stale(&self) -> bool {
        self.shell.chat().changed() != self.drawn
    }

    fn cursor(&self) -> Option<ratatui::layout::Position> {
        self.cursor
    }

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        if chord.modifier {
            return Outcome::Ignored;
        }
        match chord.key {
            Key::Enter => {
                let line = self.line.text().to_owned();
                if line.trim().is_empty() {
                    self.line.clear();
                } else {
                    self.back = 0;
                    let said = self.shell.chat().typed(&line, crate::term::now_ms());
                    // Refused, the line stays, to be put right.
                    match said {
                        Ok(said) => {
                            self.line.clear();
                            if !said.is_empty() {
                                pane.say(said);
                            }
                        }
                        Err(why) => pane.say(why),
                    }
                    self.shell.waker.wake();
                }
            }
            // A screen at a time, as every reader's pages.
            Key::PageUp => self.back = self.back.saturating_add(self.page),
            Key::PageDown => self.back = self.back.saturating_sub(self.page),
            _ if chord.typed().is_some() && self.line.text().chars().count() >= Self::LONGEST => {}
            _ => {
                if !self.line.key(chord) && chord.typed().is_none() && !chord.erases() {
                    return Outcome::Ignored;
                }
            }
        }
        self.drawn = u64::MAX;
        Outcome::Handled
    }

    fn takes_paste(&self) -> bool {
        true
    }

    fn paste(&mut self, text: &str, _pane: &mut i3tui_tiles::PaneCtx<'_>) {
        self.line.insert(&text.replace(['\n', '\r'], " "));
        self.drawn = u64::MAX;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_for_others_and_ids_too_long_keep_the_ids_seen_held() {
        let mut ann = Chat::as_who("a", "ann");
        for n in 0..KEPT * 12 {
            let data = json!({
                "id": format!("m{n}"), "from": "b", "name": "bob",
                "to": "carol", "text": "psst", "at_ms": 1000,
            });
            ann.heard(
                "mesh.event.chat.say",
                &json!({ "from": "peer", "data": data }),
            );
        }
        assert!(ann.seen.len() <= KEPT * 10 + 1, "{}", ann.seen.len());
        let long = json!({ "id": "x".repeat(ID_LONGEST + 1), "from": "b", "name": "bob", "text": "hi", "at_ms": 1000 });
        ann.heard("chat.say", &long);
        assert_eq!(ann.recent(10).len(), 0, "no message");
    }

    #[test]
    fn a_mention_is_a_whole_name() {
        assert!(names("hi @Bob!", "bob"));
        assert!(!names("@bobby is not bob", "bob"));
    }

    #[test]
    fn a_narrow_pane_shows_all_of_a_message() {
        let message = Message {
            id: "m".to_owned(),
            from: "b".to_owned(),
            name: "robert".to_owned(),
            text: "abcdefghijklmnopqrstuvwxyz".to_owned(),
            me: false,
            to: None,
            at_ms: 1000,
            agent: false,
            system: false,
        };
        for width in 1..60 {
            let lines = ChatPane::lines_of(&message, "ann", width, &Theme::default());
            let text = |line: &Vec<(String, Style)>| {
                line.iter()
                    .map(|(text, _)| text.as_str())
                    .collect::<String>()
            };
            let rows: Vec<String> = lines.iter().map(text).collect();
            let all: String = rows.iter().map(|row| row.trim()).collect();
            assert!(all.ends_with(&message.text), "{width}: {rows:?}");
            // The time and the name alone may be cut, never the text.
            let texts = usize::from(rows.len() > 1 && !rows[0].contains('a'));
            let cut = rows.iter().skip(texts).any(|row| width_of(row) > width);
            assert!(!cut, "{width}: {rows:?}");
        }
    }

    #[test]
    fn a_message_wraps_by_the_columns_it_takes_and_keeps_its_lines() {
        assert_eq!(wrapped("日本語のテキスト", 8), ["日本語の", "テキスト"]);
        assert_eq!(wrapped("first line\nsecond", 20), ["first line", "second"]);
        assert_eq!(wrapped("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrapped("a\tb", 20), ["a    b"]);
        assert_eq!(wrapped("", 8), [""]);
    }

    #[test]
    fn who_this_is_is_kept_out_of_the_layouts_folder_and_told_from_one() {
        let (Some(slot), Some(before)) = (slot(), file_before()) else {
            return;
        };
        assert_ne!(
            slot.file().parent(),
            before.parent(),
            "never among the layouts"
        );
        assert!(me_of(r#"{"key":"9c53","name":"Taha","status":"away"}"#).is_some());
        // A layout saved as `chat` says no one.
        assert!(me_of(r#"{"tree":{"workspaces":[]},"panes":[]}"#).is_none());
        assert!(me_of("not json").is_none());
    }

    fn said(out: &[Out]) -> Vec<&'static str> {
        out.iter()
            .filter_map(|out| match out {
                Out::Publish(topic, _) => Some(*topic),
                Out::Notice(_) => None,
            })
            .collect()
    }

    #[test]
    fn recent_counts_the_messages_it_gives_not_the_system_s_lines() {
        let mut ann = Chat::as_who("a", "ann");
        for (n, text) in ["one", "two", "three"].into_iter().enumerate() {
            let _ = ann.send(text, false, None, None, 1000 + n as u64);
        }
        ann.system("renamed", 2000);
        ann.system("renamed again", 2001);
        let texts: Vec<String> = ann.recent(3).into_iter().map(|m| m.text).collect();
        assert_eq!(texts, ["one", "two", "three"]);
    }

    #[test]
    fn a_message_is_published_once_and_not_kept_twice_when_it_comes_back() {
        let mut ann = Chat::as_who("a", "ann");
        let id = ann
            .send("hello", false, None, None, 1000)
            .unwrap_or_default();
        let out = ann.take_out();
        assert_eq!(said(&out), ["chat.presence", "chat.say"]);
        let Out::Publish(_, data) = &out[1] else {
            panic!("published");
        };
        // Back from the session itself, and from the mesh: kept once.
        ann.heard("chat.say", data);
        ann.heard(
            "mesh.event.chat.say",
            &json!({ "from": "peer", "data": data }),
        );
        assert_eq!(ann.recent(10).len(), 1);
        assert_eq!(ann.recent(10)[0].id, id);
    }

    #[test]
    fn a_message_sent_here_is_cleaned_as_one_from_elsewhere() {
        let mut ann = Chat::as_who("a", "ann");
        ann.send("red\u{1b}[31m\u{0}x\tok\nnext", false, None, None, 1000)
            .ok();
        let last = ann.recent(1).pop().unwrap_or_else(|| panic!("kept"));
        assert_eq!(last.text, "red[31mx\tok\nnext");
        let out = ann.take_out();
        let sent = out.iter().find_map(|out| match out {
            Out::Publish("chat.say", data) => data["text"].as_str().map(str::to_owned),
            _ => None,
        });
        assert_eq!(sent.as_deref(), Some("red[31mx\tok\nnext"));
        assert!(
            ann.send("\u{1b}\u{0}", false, None, None, 1001).is_err(),
            "nothing left to say"
        );
    }

    fn kept_folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("imux-chat-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn two_sessions_each_keep_only_what_they_changed() {
        let dir = kept_folder("two");
        let slot = slot_in(&imux_state::Place::files(&dir));
        let mut n1 = Chat::default();
        n1.load_at(Some(slot.clone()));
        let mut n2 = Chat::default();
        n2.load_at(Some(slot.clone()));
        n1.rename("alice", 1000).ok();
        n2.set_status("busy", 1001).ok();
        let kept = read_me(&slot).ok().flatten().unwrap_or_default();
        assert_eq!(
            (kept.name.as_str(), kept.status.as_str()),
            ("alice", "busy"),
            "n1's name kept through n2's status"
        );
        assert_eq!(kept.key, n1.me.key, "one key, the first");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(feature = "store")]
    #[test]
    fn who_this_is_moves_to_the_database_and_a_locked_one_is_left() {
        let dir = kept_folder("sealed");
        let chain = dir.join("keychain");
        assert!(imux_kernel::dirs::private_dir(&chain).is_ok());
        let before = dir.join("chat/me.json");
        assert!(imux_kernel::dirs::private_dir(&dir.join("chat")).is_ok());
        let me = r#"{"key":"9c53","name":"ann","status":"busy"}"#;
        assert!(imux_kernel::dirs::write_whole(&before, me.as_bytes()).is_ok());
        let slot = slot_in(&crate::kept::place(&dir));
        let mut chat = Chat::default();
        chat.load_at(Some(slot.clone()));
        assert_eq!(
            (chat.me.key.as_str(), chat.me.name.as_str()),
            ("9c53", "ann")
        );
        assert!(!before.exists());
        chat.rename("bob", 1000).ok();
        let kept = read_me(&slot).ok().flatten().unwrap_or_default();
        assert_eq!((kept.key.as_str(), kept.name.as_str()), ("9c53", "bob"));
        assert!(!before.exists(), "in the database alone");
        crate::kept::close();
        assert!(std::fs::write(chain.join("LOCKED"), "").is_ok());
        let mut locked = Chat::default();
        locked.load_at(Some(slot));
        assert_ne!(locked.me.key, "9c53");
        assert!(!locked.persist && !before.exists());
        crate::kept::close();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn who_this_is_unreadable_is_set_aside_and_said_never_written_over() {
        let dir = kept_folder("aside");
        let slot = slot_in(&imux_state::Place::files(&dir));
        assert!(slot.keep("{\"key\": \"9c53\", \"name\": ").is_ok());
        let mut chat = Chat::default();
        chat.load_at(Some(slot.clone()));
        let aside = dir.join("chat/me.json.unreadable");
        assert_eq!(
            std::fs::read_to_string(&aside).ok().as_deref(),
            Some("{\"key\": \"9c53\", \"name\": "),
            "what it held, kept"
        );
        let said = chat.messages.back().map(|message| message.text.clone());
        assert!(
            said.as_deref()
                .is_some_and(|said| said.contains("set aside")),
            "{said:?}"
        );
        let kept = read_me(&slot).ok().flatten().unwrap_or_default();
        assert!(
            !kept.key.is_empty() && kept.key == chat.me.key,
            "a new one made"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_peer_speaks_for_its_own_keys_alone_and_its_words_are_cleaned() {
        let mut ann = Chat::as_who("a", "ann");
        ann.send("hi", false, None, None, 1000).ok();
        ann.take_out();
        // A peer passing for ann, in a private word to carl: not ann's,
        // so not shown to her as hers.
        let forged = json!({
            "id": "x-1", "from": "a", "name": "ann\u{1b}[31m", "text": "pay\u{7}",
            "to": "carl", "at_ms": 1001,
        });
        ann.heard(
            "mesh.event.chat.say",
            &json!({ "from": "mallory", "id": "M", "data": forged }),
        );
        assert!(
            ann.recent(10).iter().all(|message| message.id != "M:x-1"),
            "not shown"
        );
        // Its name for itself is cleaned, and held under its peer.
        let said = json!({
            "id": "x-2", "from": "m", "name": "mal\u{1b}lory", "text": "a\u{7}b\nc", "at_ms": 1002,
        });
        ann.heard(
            "mesh.event.chat.say",
            &json!({ "from": "mallory", "id": "M", "data": said }),
        );
        let last = ann.recent(1).pop().unwrap_or_else(|| panic!("kept"));
        assert_eq!(
            (last.from.as_str(), last.name.as_str(), last.text.as_str()),
            ("M:m", "mallory", "ab\nc")
        );
        // Presence for another's key, far in the future: a member of its
        // own, which neither renames ann nor holds past now.
        ann.heard(
            "mesh.event.chat.presence",
            &json!({ "from": "mallory", "id": "M",
                     "data": { "key": "a", "name": "mallory", "at_ms": u64::MAX } }),
        );
        let now = crate::term::now_ms();
        let who = ann.who(now);
        assert!(
            who.iter()
                .any(|member| member.key == "a" && member.name == "ann")
        );
        assert!(who.iter().all(|member| member.at_ms <= now + AHEAD_MS));
    }

    #[test]
    fn a_mention_or_a_message_for_you_alone_is_a_notice_and_one_for_another_is_not_shown() {
        let mut bob = Chat::as_who("b", "bob");
        let mut ann = Chat::as_who("a", "ann");
        ann.send("@bob can you look?", false, None, None, 1000).ok();
        ann.send("just for carl", false, Some("carl"), None, 1001)
            .ok();
        ann.send("psst", false, Some("bob"), None, 1002).ok();
        ann.send("@bobby is not bob", false, None, None, 1003).ok();
        for out in ann.take_out() {
            if let Out::Publish(topic, data) = out {
                bob.heard(&format!("mesh.event.{topic}"), &json!({ "data": data }));
            }
        }
        let texts: Vec<String> = bob.recent(10).into_iter().map(|m| m.text).collect();
        assert_eq!(texts, ["@bob can you look?", "psst", "@bobby is not bob"]);
        let notices: Vec<String> = bob
            .take_out()
            .into_iter()
            .filter_map(|out| match out {
                Out::Notice(message) => Some(message.text),
                Out::Publish(..) => None,
            })
            .collect();
        assert_eq!(notices, ["@bob can you look?", "psst"]);
        assert_eq!(bob.who(2000).iter().filter(|m| m.name == "ann").count(), 1);
    }

    #[test]
    fn a_message_for_one_names_someone_and_never_goes_to_everyone() {
        let mut ann = Chat::as_who("a", "ann");
        for nobody in ["", "   ", "@", " @ "] {
            assert!(
                ann.send("secret plan", false, Some(nobody), None, 1000)
                    .is_err(),
                "{nobody:?}"
            );
        }
        // Its presence may be said; no message is.
        assert!(
            !ann.take_out()
                .iter()
                .any(|out| matches!(out, Out::Publish("chat.say", _)))
        );
        assert!(ann.send("psst", false, Some("@bob"), None, 1001).is_ok());
        let sent: Vec<Value> = ann
            .take_out()
            .into_iter()
            .filter_map(|out| match out {
                Out::Publish("chat.say", data) => Some(data),
                _ => None,
            })
            .collect();
        assert_eq!(sent[0]["to"], "bob");
    }

    #[test]
    fn an_agent_here_naming_the_person_tells_them_and_is_in_the_chat() {
        let mut ann = Chat::as_who("a", "ann");
        ann.send("@ann the build is green", false, None, Some("claude"), 1000)
            .ok();
        ann.send("nothing for ann", false, None, Some("claude"), 1001)
            .ok();
        let notices: Vec<String> = ann
            .take_out()
            .into_iter()
            .filter_map(|out| match out {
                Out::Notice(message) => Some(message.text),
                Out::Publish(..) => None,
            })
            .collect();
        assert_eq!(notices, ["@ann the build is green"]);
        let who = ann.who(2000);
        assert!(who.iter().any(|m| m.name == "claude" && m.agent), "{who:?}");
    }

    #[test]
    fn the_pane_s_commands_and_who_is_here() {
        let mut ann = Chat::as_who("a", "ann");
        assert!(ann.typed("/uname annie", 1000).is_ok());
        assert_eq!(ann.name(), "annie");
        assert!(ann.typed("/uname two words", 1000).is_err());
        assert!(ann.typed("/uname \"\"", 1000).is_err());
        assert_eq!(
            ann.typed("/uname \"annie\"", 1000),
            Ok("you are annie in the chat".to_owned())
        );
        assert!(ann.typed("/status busy", 1000).is_ok());
        ann.heard(
            "chat.presence",
            &json!({ "key": "c", "name": "carl", "status": "away", "at_ms": 1500, "agent": false }),
        );
        let line = ann.typed("/who", 2000).unwrap_or_default();
        assert_eq!(line, "here: annie busy, carl away");
        ann.typed("/me waves", 2100).ok();
        ann.send("done", false, None, Some("builder"), 2200).ok();
        let recent = ann.recent(10);
        assert!(recent.iter().any(|m| m.me && m.text == "waves"));
        assert!(recent.iter().any(|m| m.agent && m.name == "builder"));
        // Carl not heard from for five minutes: gone.
        assert!(ann.who(1500 + HERE_MS + 1).iter().all(|m| m.name != "carl"));
    }

    #[test]
    fn the_panes_commands_say_what_the_colon_lines_say() {
        let mut ann = Chat::as_who("a", "ann");
        assert_eq!(
            ann.typed("/me waves", 1000),
            Ok(String::new()),
            "nothing, as :me"
        );
        assert_eq!(ann.typed("/msg bob hi", 1100).as_deref(), Ok("to bob: hi"));
        assert_eq!(
            ann.command("msg", "bob hi", 1150).as_deref(),
            Ok("to bob: hi")
        );
        assert_eq!(
            ann.typed("status busy", 1200),
            Ok(String::new()),
            "a message, no id said"
        );
        let sent = ann.recent(10).len();
        let refused = ann.typed("/mgs bob the word is x", 1250);
        assert!(refused.is_err_and(|why| why.contains("no command /mgs")));
        assert_eq!(ann.recent(10).len(), sent, "sent to nobody");
        assert!(ann.typed("//etc/hosts is wrong", 1260).is_ok());
        assert_eq!(ann.recent(1)[0].text, "/etc/hosts is wrong");
        // One for a person is no viewer's to read.
        let private = |messages: Vec<Message>| messages.iter().any(|m| m.to.is_some());
        assert!(private(ann.recent(50)));
        assert!(!private(ann.recent_for(50, false)));
        assert_eq!(ann.typed("/msg bob", 1300), ann.command("msg", "bob", 1300));
    }
}
