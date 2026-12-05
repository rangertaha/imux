//! AI agents in imux panes: what an agent is, how one is started, and
//! what its screen says of it (working, waiting for an answer, waiting
//! for a person, done).
//!
//! Settings (`~/.config/imux/agents.toml`, every field optional):
//!
//! ```toml
//! max_agents = 4          # at once; a spawn past it is refused
//! time_budget = "30m"     # an agent still running then is stopped
//! worktrees = true        # each agent in a git worktree of its own
//!
//! [profile.claude]        # how to start a CLI and see it waiting
//! command = ["claude", "{prompt}"]
//! waiting = ["Do you want", "❯ 1."]
//!
//! [[auto]]                # answered without asking anyone
//! when = "Do you want to make this edit"
//! answer = "1"
//!
//! [[escalate]]            # never answered for a person: they decide
//! when = "git push"
//! ```
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;

/// How to start an agent CLI, and how its screen shows it waiting.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// The command, `{prompt}` replaced by the prompt.
    pub command: Vec<String>,
    /// Text on its screen's last lines when it waits for an answer.
    #[serde(default)]
    pub waiting: Vec<String>,
}

/// An answer given without asking anyone.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Auto {
    /// Text on the screen's last lines.
    pub when: String,
    /// What is typed (Return after it).
    pub answer: String,
}

/// What only a person may answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Escalate {
    /// Text on the screen's last lines.
    pub when: String,
}

/// The agents' settings.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// How many agents may run at once.
    pub max_agents: usize,
    /// How long an agent may run (`90s`, `30m`, `2h`); none, for ever.
    pub time_budget: Option<String>,
    /// Whether each agent works in a git worktree of its own.
    pub worktrees: bool,
    /// The CLIs, by name, over the built-in ones.
    #[serde(rename = "profile")]
    pub profiles: BTreeMap<String, Profile>,
    /// Answers given without asking.
    pub auto: Vec<Auto>,
    /// What only a person answers, besides [`ESCALATE_ALWAYS`]: the
    /// settings add to that floor, never take from it.
    pub escalate: Vec<Escalate>,
}

/// What only a person answers whatever the settings say: a safety floor
/// the settings' own `escalate` list adds to (a list of one's own once
/// replaced it, and with it these).
pub const ESCALATE_ALWAYS: &[&str] = &["git push", "rm -rf"];

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_agents: 4,
            time_budget: None,
            worktrees: true,
            profiles: BTreeMap::new(),
            auto: Vec::new(),
            escalate: Vec::new(),
        }
    }
}

impl Settings {
    /// Reads settings written in TOML.
    pub fn read(text: &str) -> Result<Self, String> {
        let settings: Self = toml::from_str(text).map_err(|err| err.to_string())?;
        settings.budget()?;
        Ok(settings)
    }

    /// The time budget, read.
    pub fn budget(&self) -> Result<Option<Duration>, String> {
        self.time_budget.as_deref().map(duration).transpose()
    }

    /// Profile `name`: the settings', else a built-in one.
    #[must_use]
    pub fn profile(&self, name: &str) -> Option<Profile> {
        self.profiles.get(name).cloned().or_else(|| built_in(name))
    }
}

/// The CLIs imux knows how to start and watch.
#[must_use]
pub fn built_in(name: &str) -> Option<Profile> {
    let profile = |command: &[&str], waiting: &[&str]| Profile {
        command: command.iter().map(|&word| word.to_owned()).collect(),
        waiting: waiting.iter().map(|&word| word.to_owned()).collect(),
    };
    Some(match name {
        "claude" => profile(
            &["claude", "{prompt}"],
            &[
                "Do you want",
                "❯ 1.",
                "(y/n)",
                "Esc to cancel",
                "Press Enter",
            ],
        ),
        "codex" => profile(&["codex", "{prompt}"], &["Allow", "(y/n)", "approve", "▌"]),
        "aider" => profile(&["aider", "--message", "{prompt}"], &["(Y)es/(N)o", "> "]),
        "gemini" => profile(&["gemini", "-i", "{prompt}"], &["Allow", "(y/n)", "Apply"]),
        _ => return None,
    })
}

/// `90s`, `30m`, `2h` or seconds, as a duration: read as everywhere in
/// imux.
pub use imux_kernel::duration::parse as duration;

/// The command starting `profile` with `prompt`.
#[must_use]
pub fn command(profile: &Profile, prompt: &str) -> Vec<String> {
    profile
        .command
        .iter()
        .map(|word| word.replace("{prompt}", prompt))
        .filter(|word| !word.is_empty())
        .collect()
}

/// Where an agent is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    /// Writing, or thinking.
    Working,
    /// Waiting for an answer: the orchestrator may give one.
    Waiting,
    /// Waiting on something only a person may answer.
    NeedsPerson,
    /// Its program ended well.
    Done,
    /// Its program ended badly, or was stopped.
    Failed,
}

impl State {
    /// Its name, as messages say it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::NeedsPerson => "needs-person",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}

/// How an agent's program ended: its exit code, when known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit(pub Option<u32>);

/// What a look at an agent's screen finds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    /// Its state.
    pub state: State,
    /// An answer to give it now, by the settings.
    pub answer: Option<String>,
    /// What on its screen decided it.
    pub because: Option<String>,
}

/// How long an agent quiet with a waiting prompt on its screen must have
/// been quiet before it is taken to be waiting.
pub const QUIET: Duration = Duration::from_millis(1500);

/// The one test of what only a person decides: the phrase to escalate
/// that `screen` holds anywhere, if one. Every prompt is weighed by it,
/// and an answer is weighed by it again on the screen it goes to: it
/// fails closed (a window of lines above a prompt let a long command
/// push the phrase out of sight, and the same question get two answers
/// by where it stood; a person asked once too often costs a glance).
#[must_use]
pub fn needs_person(settings: &Settings, screen: &str) -> Option<String> {
    ESCALATE_ALWAYS
        .iter()
        .copied()
        .chain(
            settings
                .escalate
                .iter()
                .map(|escalate| escalate.when.as_str()),
        )
        .find(|when| screen.contains(when))
        .map(str::to_owned)
}

/// What `screen` (an agent's screen as text), quiet for `quiet`, its
/// program's end `exit` (when it ended), says of it.
#[must_use]
pub fn look(
    settings: &Settings,
    profile: &Profile,
    screen: &str,
    quiet: Duration,
    exit: Option<Exit>,
) -> Look {
    if let Some(Exit(code)) = exit {
        let state = if code == Some(0) {
            State::Done
        } else {
            State::Failed
        };
        return Look {
            state,
            answer: None,
            because: None,
        };
    }
    // The last lines say what it waits for; `tail[0]` is the last.
    let tail: Vec<&str> = screen
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(8)
        .collect();
    let working = Look {
        state: State::Working,
        answer: None,
        because: None,
    };
    if quiet < QUIET {
        return working;
    }
    // A line of the prompt itself, below its question: an option, a
    // border, a hint the profile knows (`Esc to cancel`).
    let of_prompt = |line: &str| {
        let bare = line.trim_start_matches(|c: char| c.is_whitespace() || "❯›>│┃|".contains(c));
        let mut chars = bare.chars();
        let numbered = chars.next().is_some_and(|c| c.is_ascii_digit())
            && chars.next().is_some_and(|c| c == '.' || c == ')');
        numbered
            || bare
                .chars()
                .all(|c| c.is_whitespace() || ('\u{2500}'..='\u{257f}').contains(&c))
            || profile
                .waiting
                .iter()
                .any(|waiting| line.contains(waiting.as_str()))
    };
    // A prompt is the screen's still when at most one line below it (a
    // footer) is not its own: one the agent went on past is not asked.
    let current = |at: usize| tail[..at].iter().filter(|line| !of_prompt(line)).count() <= 1;
    let found = |text: &str| {
        (0..tail.len())
            .rev()
            .find(|&at| tail[at].contains(text) && current(at))
    };
    let prompt = settings
        .auto
        .iter()
        .find_map(|auto| {
            found(&auto.when).map(|at| (at, 4, Some(auto.answer.clone()), auto.when.clone()))
        })
        .or_else(|| {
            profile
                .waiting
                .iter()
                .find_map(|waiting| found(waiting).map(|at| (at, 4, None, waiting.clone())))
        })
        .or_else(|| {
            // No profile word: a question or a prompt on the last line.
            let last = tail.first().map_or("", |line| line.trim_end());
            (last.ends_with('?')
                || last.ends_with("(y/n)")
                || last.ends_with("> ")
                || last.ends_with('>'))
            .then(|| (0, 1, None, last.to_owned()))
        });
    let Some((_, _, answer, because)) = prompt else {
        return working;
    };
    // What only a person decides wins over any answer.
    if let Some(when) = needs_person(settings, screen) {
        return Look {
            state: State::NeedsPerson,
            answer: None,
            because: Some(when),
        };
    }
    Look {
        state: State::Waiting,
        answer,
        because: Some(because),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude() -> Profile {
        built_in("claude").unwrap_or(Profile {
            command: Vec::new(),
            waiting: Vec::new(),
        })
    }

    #[test]
    fn settings_read_with_defaults_and_profiles() {
        let settings = Settings::read(
            "max_agents = 2\ntime_budget = \"30m\"\n[profile.mine]\ncommand = [\"my-agent\", \"--task\", \"{prompt}\"]\nwaiting = [\"ready>\"]\n[[auto]]\nwhen = \"Trust this folder\"\nanswer = \"1\"\n",
        );
        let Ok(settings) = settings else {
            panic!("the settings read");
        };
        assert_eq!(settings.max_agents, 2);
        assert_eq!(settings.budget(), Ok(Some(Duration::from_mins(30))));
        assert!(settings.worktrees, "the default");
        assert_eq!(settings.escalate.len(), 0, "none of its own");
        // The floor holds with a list of one's own: added to, not replaced.
        let Ok(own) = Settings::read("[[escalate]]\nwhen = \"DROP TABLE\"\n") else {
            panic!("the settings read");
        };
        assert_eq!(
            needs_person(&own, "Run: git push origin main\nDo you want to proceed?").as_deref(),
            Some("git push")
        );
        assert_eq!(
            needs_person(&own, "DROP TABLE users").as_deref(),
            Some("DROP TABLE")
        );
        assert_eq!(needs_person(&own, "cargo test"), None);
        let mine = settings.profile("mine").unwrap_or_else(claude);
        assert_eq!(
            command(&mine, "fix the bug"),
            ["my-agent", "--task", "fix the bug"]
        );
        assert!(settings.profile("claude").is_some(), "built in");
        assert!(settings.profile("nope").is_none());
        assert!(Settings::read("time_budget = \"soon\"").is_err());
        assert!(Settings::read("max = 2").is_err(), "unknown fields");
    }

    #[test]
    fn a_screen_says_whether_an_agent_works_waits_or_needs_a_person() {
        let settings = Settings {
            auto: vec![Auto {
                when: "Trust this folder".to_owned(),
                answer: "1".to_owned(),
            }],
            ..Settings::default()
        };
        let quiet = Duration::from_secs(3);
        let look = |screen: &str, quiet| look(&settings, &claude(), screen, quiet, None).state;
        assert_eq!(look("Reading files…\nthinking", quiet), State::Working);
        assert_eq!(
            look(
                "Edit main.rs\nDo you want to make this edit?\n❯ 1. Yes",
                quiet
            ),
            State::Waiting
        );
        assert_eq!(
            look("Do you want to make this edit?", Duration::from_millis(100)),
            State::Working,
            "not quiet long enough"
        );
        assert_eq!(
            look("Run: git push origin main\nDo you want to proceed?", quiet),
            State::NeedsPerson
        );
        let auto = super::look(
            &settings,
            &claude(),
            "Trust this folder?\n❯ 1. Yes",
            quiet,
            None,
        );
        assert_eq!(auto.answer.as_deref(), Some("1"));
        assert_eq!(look("Shall I go on?", quiet), State::Waiting, "a question");
        let ended = |code| super::look(&settings, &claude(), "", quiet, Some(Exit(code))).state;
        assert_eq!(
            (ended(Some(0)), ended(Some(1)), ended(None)),
            (State::Done, State::Failed, State::Failed)
        );
    }

    #[test]
    fn a_prompt_the_agent_went_on_past_is_not_asked_again() {
        let settings = Settings {
            auto: vec![Auto {
                when: "Do you want".to_owned(),
                answer: "1".to_owned(),
            }],
            ..Settings::default()
        };
        let quiet = Duration::from_secs(3);
        let past = "Do you want to make this edit?\n❯ 1. Yes\n  2. No\nEdited main.rs\n● Running tests\n  all 12 passed";
        let seen = look(&settings, &claude(), past, quiet, None);
        assert_eq!((seen.state, seen.answer), (State::Working, None));
        let asking = "Do you want to make this edit?\n❯ 1. Yes\n  2. No\n\nEsc to cancel";
        let seen = look(&settings, &claude(), asking, quiet, None);
        assert_eq!(
            seen.answer.as_deref(),
            Some("1"),
            "the prompt at the bottom"
        );
    }

    #[test]
    fn a_dialog_with_a_risky_command_far_above_its_question_asks_a_person() {
        let settings = Settings::default();
        let screen = "Bash command\n  git push origin main\n  line a\n  line b\n  line c\n  line d\nDo you want to proceed?\n❯ 1. Yes\n  2. No\n";
        let seen = look(&settings, &claude(), screen, Duration::from_secs(3), None);
        assert_eq!((seen.state, seen.answer), (State::NeedsPerson, None));
    }

    #[test]
    fn a_risky_word_anywhere_on_a_prompts_screen_asks_a_person() {
        let settings = Settings::default();
        let quiet = Duration::from_secs(3);
        let state = |screen: &str| look(&settings, &claude(), screen, quiet, None).state;
        // One rule for every prompt, failing closed: a bare question
        // after a risky command is asked of a person, as a dialog is.
        assert_eq!(
            state("I ran: git push origin main\nPushed.\nWhat next?"),
            State::NeedsPerson
        );
        assert_eq!(
            state("git push origin main\ncompiling\nok\nContinue?"),
            State::NeedsPerson
        );
        assert_eq!(state("Tests pass.\nWhat next?"), State::Waiting);
        // Claude's own dialog: the command shown above its question.
        assert_eq!(
            state(
                "Bash command\n  git push origin main\n  Push to remote\nDo you want to proceed?\n❯ 1. Yes\n  2. No\nEsc to cancel"
            ),
            State::NeedsPerson
        );
    }
}
