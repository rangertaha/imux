//! AI agents in imux panes: what an agent is, how one is started, and
//! what its screen says of it (working, waiting for an answer, waiting
//! for a person, done).
//!
//! Settings (`~/.config/imux/agents.toml`, every field optional):
//!
//! ```toml
//! max_agents = 4          # at once; a spawn past it is refused
//! time_budget = "30m"     # an agent still running then is stopped
//! token_budget = 2000000  # an agent past that many tokens is stopped
//! total_token_budget = 10000000  # all agents together: every one stopped
//! worktrees = true        # each agent in a git worktree of its own
//!
//! [profile.claude]        # how to start a CLI and see it waiting
//! command = ["claude", "--", "{prompt}"]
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

pub mod cli;
pub mod usage;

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
    /// Text anywhere on its screen while it works (Claude Code's `esc to
    /// interrupt`): never read as waiting while shown, however still its
    /// last lines (a long tool run, its spinner above them).
    #[serde(default)]
    pub working: Vec<String>,
    /// Where it keeps what it used (`"claude"`): its tokens counted, and
    /// held to the token budgets. None: no token budget holds it.
    #[serde(default)]
    pub usage: Option<usage::Usage>,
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
    /// How many tokens an agent may use, of every kind (cache reads
    /// too), as its CLI's own files say; none, any number.
    pub token_budget: Option<u64>,
    /// How many all the session's agents may use together, those ended
    /// and removed too: past it, every one still running is stopped and
    /// no more are started.
    pub total_token_budget: Option<u64>,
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
            token_budget: None,
            total_token_budget: None,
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
        if settings.token_budget == Some(0) || settings.total_token_budget == Some(0) {
            return Err("a token budget: a number of tokens, never 0".to_owned());
        }
        // A blank phrase is in every line: an auto answer typed at every
        // quiet screen, an agent always waiting. Refused, never taken.
        if settings.auto.iter().any(|auto| auto.when.trim().is_empty()) {
            return Err("[[auto]] when: a phrase to answer, never empty".to_owned());
        }
        for (name, profile) in &settings.profiles {
            if profile.waiting.iter().any(|said| said.trim().is_empty()) {
                return Err(format!("profile {name}: waiting: a phrase, never empty"));
            }
        }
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
        working: Vec::new(),
        usage: None,
    };
    Some(match name {
        "claude" => Profile {
            usage: Some(usage::Usage::Claude),
            // On its spinner's line and its footer as long as it works.
            working: vec!["esc to interrupt".to_owned()],
            ..profile(
                // `--` (or `=`): a prompt starting with `-` is the prompt, never
                // a flag the CLI reads (`--dangerously-skip-permissions`).
                &["claude", "--", "{prompt}"],
                &[
                    "Do you want",
                    "❯ 1.",
                    "(y/n)",
                    "Esc to cancel",
                    "Press Enter",
                    // Its dialogs' hint now (trust, MCP servers, choices
                    // without numbers): `enter to confirm · esc to reject`.
                    "enter to confirm",
                    // Idle at its own prompt, its work done (the footer,
                    // shown once it is quiet): waiting for the next one.
                    "? for shortcuts",
                    "shift+tab to cycle",
                ],
            )
        },
        "codex" => profile(
            &["codex", "--", "{prompt}"],
            &["Allow", "(y/n)", "approve", "▌"],
        ),
        "aider" => profile(&["aider", "--message={prompt}"], &["(Y)es/(N)o", "> "]),
        "gemini" => profile(
            &["gemini", "--prompt-interactive={prompt}"],
            &["Allow", "(y/n)", "Apply"],
        ),
        _ => return None,
    })
}

/// `90s`, `30m`, `2h` or seconds, as a duration: read as everywhere in
/// imux.
pub use imux_kernel::duration::parse as duration;

/// The command starting `profile` with `prompt`, the caller's `args`
/// (`--max-turns 20`) just before the prompt's place, so still flags of
/// the agent's: before the `--` or the flag (`--task`) the prompt word
/// follows, never between a flag and its value nor before a wrapper's
/// own words (`docker exec … -- claude`). No prompt: neither its word
/// nor a `--` before it (`--message=` gone too); a flag before it stays,
/// as one may stand alone (`--verbose`): a flag's value is written
/// `--task={prompt}`.
#[must_use]
pub fn command(profile: &Profile, prompt: &str, args: &[String]) -> Vec<String> {
    let words = &profile.command;
    let Some(slot) = words.iter().position(|word| word.contains("{prompt}")) else {
        let mut all = words.clone();
        all.extend(args.iter().cloned());
        return all;
    };
    // The word before a lone `{prompt}`: `--`, or a flag it is the value of.
    let lead = (words[slot] == "{prompt}" && slot > 0 && words[slot - 1].starts_with('-'))
        .then(|| slot - 1);
    let at = lead.unwrap_or(slot);
    let mut out: Vec<String> = words[..at].to_vec();
    out.extend(args.iter().cloned());
    if prompt.is_empty() {
        out.extend(words[at..slot].iter().filter(|word| *word != "--").cloned());
    } else {
        out.extend(words[at..slot].iter().cloned());
        out.push(words[slot].replace("{prompt}", prompt));
    }
    out.extend(words[slot + 1..].iter().cloned());
    out
}

/// Whether `profile` has no place for `prompt`, so the agent starts
/// without it: a command of its own may leave `{prompt}` out.
#[must_use]
pub fn drops(profile: &Profile, prompt: &str) -> bool {
    !prompt.is_empty() && !profile.command.iter().any(|word| word.contains("{prompt}"))
}

/// The most bytes one word of a command may have (Linux's
/// `MAX_ARG_STRLEN`, its end included): a longer one is refused by the
/// system when the program starts.
pub const MOST_WORD: usize = 128 * 1024 - 1;

/// Refuses a command a word of which the system would refuse (a prompt
/// over 128 KiB), saying so before its pane opens, never after the pane
/// waits for a program that could not start.
pub fn check_words(run: &[String], prompt: &str) -> Result<(), String> {
    match run.iter().find(|word| word.len() > MOST_WORD) {
        Some(_) if prompt.len() > MOST_WORD => Err(format!(
            "the prompt is {} bytes, past the {MOST_WORD} one argument may have: \
             write it to a file and give a prompt that names the file",
            prompt.len()
        )),
        Some(word) => Err(format!(
            "an argument of {} bytes, past the {MOST_WORD} one may have",
            word.len()
        )),
        None => Ok(()),
    }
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
        .find(|when| said_in(screen, when))
        .map(str::to_owned)
}

/// Whether phrase `when` is said in `screen`: its words in order in one
/// command, of one line or wrapped onto up to two more (`;`, `&&`, `||`
/// and `|` end a command), other
/// words between them (`git -C . push`), spaces, brackets and quotes
/// however many. A flag
/// word (`-rf`) is said by the command's flags after the word before
/// it holding its letters, in any order or apart (`-fr`, `-r -f`, `-R`
/// for `-r`, `--recursive`, `--force`). A phrase with no word is in
/// every screen, and one written as is (`DROP TABLE users;`) is said
/// wherever it is. A word is said by its program's path too (`/bin/rm`,
/// `\rm`) and with a mark after it (`password:`). Loose on purpose: it
/// fails closed, a person asked.
fn said_in(screen: &str, when: &str) -> bool {
    let phrase = words_of(when);
    if phrase.is_empty() || screen.contains(when.trim()) {
        return true;
    }
    // A command the agent's own screen broke onto the lines after (an
    // Ink dialog wraps it with real line ends) is read whole: each line
    // with up to the two after it, joined.
    let lines: Vec<&str> = screen.lines().collect();
    (0..lines.len()).any(|at| {
        let joined = lines[at..lines.len().min(at + WRAPPED)].join(" ");
        joined
            .split(['|', ';', '&'])
            .any(|command| said_in_command(&words_of(command), &phrase))
    })
}

/// The most lines one command is read across: one wrapped onto up to
/// two more.
const WRAPPED: usize = 3;

/// `text`'s words: apart at spaces, brackets and quotes, as an agent
/// shows a command (`Bash(rm -rf x)`, `` `git push` ``).
fn words_of(text: &str) -> Vec<&str> {
    text.split(|c: char| c.is_whitespace() || "()[]{}<>`'\"".contains(c))
        .filter(|word| !word.is_empty())
        .collect()
}

/// Whether `phrase`'s words are in command `words`, as [`said_in`] reads.
fn said_in_command(words: &[&str], phrase: &[&str]) -> bool {
    let mut at = 0;
    for (n, want) in phrase.iter().enumerate() {
        let letters: String = flag_letters(want).into_iter().collect();
        if letters.is_empty() {
            match words[at..].iter().position(|word| same_word(word, want)) {
                Some(found) => at += found + 1,
                None => return false,
            }
        } else {
            // The flags from here to the next phrase word (or the end).
            let until = phrase
                .get(n + 1)
                .and_then(|next| words[at..].iter().position(|word| same_word(word, next)))
                .map_or(words.len(), |found| at + found);
            let had: String = words[at..until]
                .iter()
                .flat_map(|word| flag_letters(word))
                .collect();
            if !letters
                .chars()
                .all(|letter| had.contains(letter.to_ascii_lowercase()))
            {
                return false;
            }
            at = until;
        }
    }
    true
}

/// Whether screen word `word` says phrase word `want`: as written, by a
/// path to it (`/usr/bin/git`, `\rm`), or with marks after (`password:`).
fn same_word(word: &str, want: &str) -> bool {
    if word == want {
        return true;
    }
    let bare = word.trim_start_matches('\\');
    let bare = bare.rsplit('/').next().unwrap_or(bare);
    bare.trim_end_matches([':', ',', '.', '!', '?']) == want
}

/// The short flags word `word` gives, lower case: `-fR` gives `fr`,
/// `--recursive` `r`, `--force` `f`; a word no flag gives none.
fn flag_letters(word: &str) -> Vec<char> {
    match word {
        "--recursive" => vec!['r'],
        "--force" => vec!['f'],
        _ => word
            .strip_prefix('-')
            .filter(|rest| !rest.starts_with('-'))
            .map(|rest| rest.chars().map(|c| c.to_ascii_lowercase()).collect())
            .unwrap_or_default(),
    }
}

/// A screen's last lines that are not blank, the last first: what
/// [`look`] reads, and so what has to be still for it to be quiet (a CLI
/// may blink a line higher up as it waits: Claude Code's `●`).
pub fn last_lines(screen: &str) -> impl Iterator<Item = &str> {
    screen
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(8)
}

/// Whether `line` holds `word` as words of its own, never inside one
/// (`allow` is in `Allow command?`, never in `allowed` or `shallow`). An
/// end that is a mark (`(y/n)`, `❯ 1.`) may touch anything.
fn said_word(line: &str, word: &str) -> bool {
    let alphanumeric = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let starts_word = alphanumeric(word.chars().next());
    let ends_word = alphanumeric(word.chars().next_back());
    line.match_indices(word).any(|(at, _)| {
        (!starts_word || !alphanumeric(line[..at].chars().next_back()))
            && (!ends_word || !alphanumeric(line[at + word.len()..].chars().next()))
    })
}

/// The column of an option's number (`  2. Yes`: 2), if `line` is one.
fn option_column(line: &str) -> Option<usize> {
    let bare = line.trim_start_matches(|c: char| c.is_whitespace() || "❯›>│┃|".contains(c));
    let mut chars = bare.chars();
    (chars.next().is_some_and(|c| c.is_ascii_digit())
        && chars.next().is_some_and(|c| c == '.' || c == ')'))
    .then(|| line.chars().count() - bare.chars().count())
}

/// Whether `tail[i]` (the screen's last lines, the last first) is a line
/// of an option run onto the next in a narrow pane: indented past the
/// number of the option above it, below the prompt at `at`, every line
/// between so too.
fn wrapped(tail: &[String], i: usize, at: usize) -> bool {
    let indent = |line: &str| line.chars().take_while(|c| c.is_whitespace()).count();
    (i + 1..at)
        .find_map(|j| option_column(&tail[j]).map(|column| (j, column)))
        .is_some_and(|(j, column)| (i..j).all(|k| indent(&tail[k]) > column))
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
    // The last lines say what it waits for; `tail[0]` is the last. Read
    // without case, as the words looked for are: a CLI that changes a
    // hint's capitals (`Esc to cancel`, now `esc to cancel`) is still
    // seen asking.
    let tail: Vec<String> = last_lines(screen).map(str::to_lowercase).collect();
    let waiting: Vec<String> = profile
        .waiting
        .iter()
        .map(|said| said.to_lowercase())
        .collect();
    let working = Look {
        state: State::Working,
        answer: None,
        because: None,
    };
    if quiet < QUIET {
        return working;
    }
    // Says it works, wherever on its screen: working, however still.
    let screen_lowered = screen.to_lowercase();
    if profile
        .working
        .iter()
        .any(|said| said_word(&screen_lowered, &said.to_lowercase()))
    {
        return working;
    }
    // A line of the prompt itself, below its question: an option, a
    // border, a hint the profile knows (`Esc to cancel`).
    let of_prompt = |line: &str| {
        let bare = line.trim_start_matches(|c: char| c.is_whitespace() || "❯›>│┃|".contains(c));
        option_column(line).is_some()
            || bare
                .chars()
                .all(|c| c.is_whitespace() || ('\u{2500}'..='\u{257f}').contains(&c))
            || waiting.iter().any(|said| said_word(line, said))
    };
    // A prompt is the screen's still when at most one line below it (a
    // footer) is not its own: one the agent went on past is not asked.
    let current = |at: usize| {
        (0..at)
            .filter(|&i| !of_prompt(&tail[i]) && !wrapped(&tail, i, at))
            .count()
            <= 1
    };
    let found = |text: &str| {
        let text = text.to_lowercase();
        (0..tail.len())
            .rev()
            .find(|&at| said_word(&tail[at], &text) && current(at))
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
            // As the screen has it: `because` is its own words.
            let last = screen
                .lines()
                .rev()
                .find(|line| !line.trim().is_empty())
                .map_or("", str::trim_end);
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

    #[test]
    fn a_word_past_what_the_system_takes_is_refused() {
        let prompt = "x".repeat(MOST_WORD + 1);
        let run = vec!["claude".to_owned(), "-p".to_owned(), prompt.clone()];
        let refused = check_words(&run, &prompt).err().unwrap_or_default();
        assert!(refused.contains("the prompt is 131072 bytes"), "{refused}");
        let fits = "x".repeat(MOST_WORD);
        assert_eq!(
            check_words(&["claude".to_owned(), fits.clone()], &fits),
            Ok(())
        );
        let flag = format!("--task={fits}");
        assert!(check_words(&[flag], &fits).is_err_and(|err| err.contains("an argument")));
    }

    fn claude() -> Profile {
        built_in("claude").unwrap_or(Profile {
            command: Vec::new(),
            waiting: Vec::new(),
            working: Vec::new(),
            usage: None,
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
            command(&mine, "fix the bug", &[]),
            ["my-agent", "--task", "fix the bug"]
        );
        assert!(settings.profile("claude").is_some(), "built in");
        assert!(settings.profile("nope").is_none());
        assert!(Settings::read("time_budget = \"soon\"").is_err());
        assert!(Settings::read("token_budget = 0").is_err());
        let Ok(tokens) = Settings::read("token_budget = 500\ntotal_token_budget = 2000\n") else {
            panic!("the token budgets read");
        };
        assert_eq!(
            (tokens.token_budget, tokens.total_token_budget),
            (Some(500), Some(2000))
        );
        assert_eq!(
            settings.profile("claude").and_then(|claude| claude.usage),
            Some(usage::Usage::Claude),
            "claude's tokens are read"
        );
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

    /// Claude Code's hints change their capitals between versions
    /// (`Esc to cancel`, now `esc to cancel`): a prompt is seen whatever
    /// the case, and what it says is said as the screen has it.
    #[test]
    fn a_prompt_is_seen_whatever_the_capitals_of_its_hint() {
        let quiet = Duration::from_secs(3);
        let trust = "Quick safety check: Is this a project you created or one you trust?\n\
                     \n❯ No, exit\n  Yes, I trust this folder and its repository\n\
                     \nenter to confirm · esc to cancel";
        let seen = look(&Settings::default(), &claude(), trust, quiet, None);
        assert_eq!(seen.state, State::Waiting, "{seen:?}");
        let auto = Settings {
            auto: vec![Auto {
                when: "TRUST THIS FOLDER".to_owned(),
                answer: "2".to_owned(),
            }],
            ..Settings::default()
        };
        assert_eq!(
            look(&auto, &claude(), trust, quiet, None).answer.as_deref(),
            Some("2")
        );
        let asked = look(
            &Settings::default(),
            &claude(),
            "Proceed with the Plan?",
            quiet,
            None,
        );
        assert_eq!(asked.because.as_deref(), Some("Proceed with the Plan?"));
        let mcp = "New MCP server found in this project: imux\n\
                   \n  Use this MCP server\n❯ Continue without using this MCP server\n\
                   \nenter to confirm · esc to reject";
        assert_eq!(
            look(&Settings::default(), &claude(), mcp, quiet, None).state,
            State::Waiting,
            "a choice without numbers"
        );
        let idle = "● I added one comment line.\n\n✻ Baked for 7s\n\
                    ─────\n❯ \n─────\n  ? for shortcuts";
        assert_eq!(
            look(&Settings::default(), &claude(), idle, quiet, None).state,
            State::Waiting,
            "idle at its prompt, done for now"
        );
        let busy =
            "● Reading files\n✻ Baking… (esc to interrupt)\n─────\n❯ \n─────\n  ? for shortcuts";
        assert_eq!(
            look(
                &Settings::default(),
                &claude(),
                busy,
                Duration::from_millis(200),
                None
            )
            .state,
            State::Working,
            "its spinner moves: never quiet"
        );
    }

    /// In a narrow pane an option runs onto lines of its own, indented
    /// under its text: still the prompt's, never the agent gone on.
    #[test]
    fn a_prompt_whose_options_wrap_in_a_narrow_pane_is_still_asked() {
        let quiet = Duration::from_secs(3);
        let edit = "● Update(examples/dag/demo.toml)\n\
                    ╌╌╌╌╌╌╌╌╌╌\n\
                    \n Do you want to make this edit to demo.toml?\n\
                    \x20❯ 1. Yes\n\
                    \x20  2. Yes, and switch to accept edits (auto-approve\n\
                    \x20     file edits and common file commands) for this\n\
                    \x20     session (shift+tab)\n\
                    \x20  3. No\n\
                    \n tab to amend · esc to cancel";
        // Its words without the footer's: the wrapped lines alone decide.
        let words = Profile {
            command: Vec::new(),
            waiting: vec!["Do you want".to_owned()],
            working: Vec::new(),
            usage: None,
        };
        let seen = look(&Settings::default(), &words, edit, quiet, None);
        assert_eq!(seen.state, State::Waiting, "{seen:?}");
        let gone_on = "Do you want to make this edit?\n❯ 1. Yes\n  2. No\n\
                       Edited demo.toml\n● Running the tests\n  all 12 passed";
        assert_eq!(
            look(&Settings::default(), &words, gone_on, quiet, None).state,
            State::Working,
            "lines after it not indented under an option: it went on"
        );
        let proceed = " Do you want to proceed?\n\
                       \x20❯ 1. Yes\n\
                       \x20  2. Yes, and switch to auto mode · auto mode\n\
                       \x20     handles these prompts for you\n\
                       \x20  3. No\n\
                       \n tab to amend · esc to cancel";
        let seen = look(&Settings::default(), &words, proceed, quiet, None);
        assert_eq!(seen.state, State::Waiting, "{seen:?}");
    }

    /// Claude Code at work, its todo list under its spinner: the last
    /// lines still through a long tool run, its footer's words below
    /// them, yet it works (`esc to interrupt`), never read as waiting.
    #[test]
    fn an_agent_saying_it_works_is_working_however_still_its_last_lines() {
        let quiet = Duration::from_secs(30);
        let busy = "● Running the tests\n\
                    ✻ Baking… (esc to interrupt · ctrl+t to hide todos)\n\
                    \x20 ⎿ ☒ Read the plan\n\
                    \x20    ☐ Run the tests\n\
                    \x20    ☐ Fix what fails\n\
                    \x20    ☐ Commit\n\
                    ─────\n❯ \n─────\n\
                    \x20 ⏸ manual mode on · ? for shortcuts";
        let seen = look(&Settings::default(), &claude(), busy, quiet, None);
        assert_eq!(seen.state, State::Working, "{seen:?}");
        // Done, the spinner gone: idle at its prompt.
        let idle = busy.replace(
            "✻ Baking… (esc to interrupt · ctrl+t to hide todos)",
            "✻ Baked for 9s",
        );
        assert_eq!(
            look(&Settings::default(), &claude(), &idle, quiet, None).state,
            State::Waiting
        );
    }

    /// A word is matched whole, whatever its capitals: never as part of
    /// another (`allowed`, `shallow`, `know`).
    #[test]
    fn a_word_is_matched_whole_never_inside_another() {
        assert!(said_word("allow command?", "allow"));
        assert!(said_word("(allow) it", "allow"));
        assert!(!said_word("updated the allowed origins", "allow"));
        assert!(!said_word("a shallow clone", "allow"));
        assert!(!said_word("i know nothing", "no"));
        assert!(said_word("❯ 1. yes", "❯ 1."));
        assert!(said_word("proceed (y/n)", "(y/n)"));
        let quiet = Duration::from_secs(3);
        let codex = built_in("codex").unwrap_or_else(claude);
        assert_eq!(
            look(
                &Settings::default(),
                &codex,
                "Updated the allowed origins",
                quiet,
                None
            )
            .state,
            State::Working
        );
        assert_eq!(
            look(
                &Settings::default(),
                &codex,
                "Allow command?\n  1. yes",
                quiet,
                None
            )
            .state,
            State::Waiting
        );
    }

    /// What is looked at is what must be still: a blink above it is not
    /// a change (Claude Code's `●` by a step it asks about).
    #[test]
    fn the_lines_a_look_reads_leave_out_a_blink_above_them() {
        let question = "\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n\n esc to cancel\n";
        let lit = format!("● Creating NOTES.md\n1\n2\n3\n4\n5{question}");
        let dark = format!("  Creating NOTES.md\n1\n2\n3\n4\n5{question}");
        assert!(last_lines(&lit).eq(last_lines(&dark)));
        assert_eq!(
            last_lines(&lit).next(),
            Some(" esc to cancel"),
            "the last first"
        );
        let spinning = "✻ Baking…\n─────\n❯ \n─────\n  ? for shortcuts";
        let turned = "✽ Baking…\n─────\n❯ \n─────\n  ? for shortcuts";
        assert!(
            !last_lines(spinning).eq(last_lines(turned)),
            "a spinner by the prompt moves"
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

    #[test]
    fn the_floor_is_said_however_the_command_is_written() {
        let settings = Settings::default();
        for screen in [
            "Bash(rm -rf ~/src)",
            "rm -fr ~/src",
            "rm -r -f build",
            "rm -R --force build",
            "git -C . push --force",
            "git  push origin main",
            "cd x && git push",
            "/bin/rm -rf ~/src",
            "\\rm -rf x",
            "/usr/bin/git push",
        ] {
            assert!(needs_person(&settings, screen).is_some(), "{screen}");
        }
        // A phrase of the person's: as written, wherever it is; its long
        // flag said short too.
        let said = |screen: &str, when: &str| said_in(screen, when);
        assert!(said("psql -c 'DROP TABLE users;'", "DROP TABLE users;"));
        assert!(said("Enter password:", "password"));
        assert!(said("git push -f origin", "git push --force"));
        assert!(!said("git push origin", "git push --force"));
        for screen in ["rm -r build", "git pull", "echo push git", "rm build -i"] {
            assert_eq!(needs_person(&settings, screen), None, "{screen}");
        }
        // Wrapped by the agent's own dialog onto the next line: still said.
        for screen in [
            "│ cargo fmt && cargo build && git\n│ push origin main\nDo you want to proceed?\n❯ 1. Yes",
            "│ cd build && rm\n│ -rf ./out\nDo you want to proceed?",
        ] {
            assert!(needs_person(&settings, screen).is_some(), "{screen}");
        }
    }

    #[test]
    fn a_blank_phrase_to_answer_or_wait_at_is_refused() {
        assert!(Settings::read("[[auto]]\nwhen = \"\"\nanswer = \"y\"\n").is_err());
        assert!(Settings::read("[[auto]]\nwhen = \"  \"\nanswer = \"y\"\n").is_err());
        let profile = "[profile.mine]\ncommand = [\"x\"]\nwaiting = [\"\"]\n";
        assert!(Settings::read(profile).is_err(), "{profile}");
        // The same with a phrase: read.
        let good = profile.replace("[\"\"]", "[\"ready\"]");
        assert!(Settings::read(&good).is_ok(), "{good}");
        assert!(Settings::read("[[auto]]\nwhen = \"Do you want\"\nanswer = \"1\"\n").is_ok());
    }

    #[test]
    fn a_prompt_is_never_read_as_a_flag() {
        let prompt = "--dangerously-skip-permissions";
        for name in ["claude", "codex", "aider", "gemini"] {
            let Some(profile) = built_in(name) else {
                panic!("no profile {name}");
            };
            let words = command(&profile, prompt, &[]);
            // The prompt is a word after `--`, or a flag's `=` value.
            let after_end = words
                .iter()
                .position(|word| word == "--")
                .is_some_and(|end| words[end + 1..].contains(&prompt.to_owned()));
            let a_value = words
                .iter()
                .any(|word| word.ends_with(&format!("={prompt}")));
            assert!(after_end || a_value, "{name}: {words:?}");
            // The caller's args stay flags: before the prompt and its `--`.
            let args = ["--max-turns".to_owned(), "20".to_owned()];
            let words = command(&profile, prompt, &args);
            let flag = words.iter().position(|word| word == "--max-turns");
            let prompt_at = words.iter().position(|word| word.contains(prompt));
            assert!(flag < prompt_at, "{name}: {words:?}");
            assert!(
                words.iter().all(|word| word != "--")
                    || flag < words.iter().position(|word| word == "--")
            );
            // No prompt: no empty value, no `--` ending nothing.
            let words = command(&profile, "", &[]);
            assert_eq!(words, [name], "{name}");
        }
        let own = |command: &[&str]| Profile {
            command: command.iter().map(|&word| word.to_owned()).collect(),
            waiting: Vec::new(),
            working: Vec::new(),
            usage: None,
        };
        let args = ["--max-turns".to_owned(), "20".to_owned()];
        // Never between a flag and its value, nor among a wrapper's words.
        assert_eq!(
            command(&own(&["my-agent", "--task", "{prompt}"]), "fix", &args),
            ["my-agent", "--max-turns", "20", "--task", "fix"]
        );
        assert_eq!(
            command(
                &own(&["docker", "exec", "box", "--", "claude", "--", "{prompt}"]),
                "fix",
                &args
            ),
            [
                "docker",
                "exec",
                "box",
                "--",
                "claude",
                "--max-turns",
                "20",
                "--",
                "fix"
            ]
        );
        // No prompt: a flag before its place stays, as it may be one
        // that stands alone; a value written with `=` goes with it.
        assert_eq!(
            command(&own(&["my-agent", "--verbose", "{prompt}"]), "", &[]),
            ["my-agent", "--verbose"]
        );
        assert_eq!(
            command(&own(&["my-agent", "--task={prompt}"]), "", &[]),
            ["my-agent"]
        );
        assert!(drops(&own(&["my-agent"]), "fix"));
        assert!(!drops(&own(&["my-agent"]), ""));
        assert!(!drops(&own(&["my-agent", "--task={prompt}"]), "fix"));
        assert_eq!(
            command(&own(&["my-agent"]), "fix", &args),
            ["my-agent", "--max-turns", "20"]
        );
    }
}
