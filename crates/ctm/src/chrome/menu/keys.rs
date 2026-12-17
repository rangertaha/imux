//! KEYS, the menu's list of every key there is, made from the config and
//! the focused pane's keymaps as they are, so it is never short of one:
//! each mode's keys (COMMAND's with the leader's inside, INPUT's,
//! VISUAL's with the pane's reading modes inside, RESIZE's, a config's
//! own), then the focused pane's own keys. A mode with many keys has them
//! by task (Focus, Move, Workspaces, Layout, Panes, Modes, Tools,
//! Session); a command several keys run is one item, its keys together.

use super::{Does, Item};
use crate::app::App;
use crate::command::Command;
use crate::config::{DEFAULT_MODE, INPUT_MODE, Leader, VISUAL_MODE, mode_word};
use crate::keys::Key;
use crate::manager::Manager;

/// Past this many items a mode's keys are grouped by task.
const FLAT: usize = 12;

/// The tasks a mode's keys are grouped by, in order.
const TASKS: [&str; 8] = [
    "Focus",
    "Move",
    "Workspaces",
    "Layout",
    "Panes",
    "Modes",
    "Tools",
    "Session",
];

/// KEYS: every mode's keys, in order, each with the key into it from
/// COMMAND; the leader (its Space) inside COMMAND, the focused pane's
/// reading modes (a terminal's SCROLL) inside VISUAL; then the pane's
/// own keys.
pub(super) fn items<A: App>(manager: &Manager<A>) -> Vec<Item> {
    let config = manager.config();
    let pane = manager.focused_keymaps();
    let mut out = Vec::new();
    for name in modes_in_order(config) {
        let mut bound = Vec::new();
        if name != DEFAULT_MODE {
            let key = keys_into(manager, DEFAULT_MODE, name);
            if !key.is_empty() {
                bound.push(Item::new(
                    &format!("Enter {}", mode_word(name)),
                    key,
                    Does::Run(Command::Mode(name.clone())),
                ));
            }
        }
        bound.extend(mode_items(manager, name));
        if name == DEFAULT_MODE {
            let key = manager.leader_key();
            let leader = leader_items(config, &config.leader, &key);
            if !leader.is_empty() {
                bound.push(Item::new(
                    &format!("Leader ({key})"),
                    String::new(),
                    Does::Open(leader),
                ));
            }
        }
        if name == VISUAL_MODE
            && let Some((title, current, keymaps)) = &pane
        {
            bound.extend(reading_modes(manager, title, current, keymaps));
        }
        if bound.is_empty() {
            continue;
        }
        out.push(Item::new(
            &mode_word(name),
            String::new(),
            Does::Open(bound),
        ));
    }
    // The pane's own keys, in its first mode: COMMAND's plain keys give
    // way to them (a terminal's `gt`).
    if let Some((title, current, keymaps)) = &pane
        && let Some(first) = keymaps.default_mode().and_then(|name| keymaps.mode(name))
    {
        let keys = pane_mode_items(first, first.name == *current);
        if !keys.is_empty() {
            out.push(Item::new(
                &format!("{} ({title})", first.word),
                String::new(),
                Does::Open(keys),
            ));
        }
    }
    // The keys and commands bound for the pane (`bind`, `define`, its
    // kind's `pane` block), before COMMAND's.
    let (keys, commands) = manager.pane_owns();
    let mut owned: Vec<Item> = keys
        .into_iter()
        .map(|(chord, command)| {
            Item::new(
                &command.to_string(),
                manager.show_chord(chord),
                Does::Run(command),
            )
        })
        .collect();
    owned.extend(commands.into_iter().map(|(name, command)| {
        Item::new(
            &format!(":{name} · {command}"),
            String::new(),
            Does::Run(command),
        )
    }));
    if !owned.is_empty() {
        out.push(Item::new(
            "This pane's own",
            String::new(),
            Does::Open(owned),
        ));
    }
    out
}

/// The focused pane's reading modes, below VISUAL: each mode not its
/// first nor taking text, with its keys and the key into it.
fn reading_modes<A: App>(
    manager: &Manager<A>,
    title: &str,
    current: &str,
    keymaps: &crate::keymap::Keymaps,
) -> Vec<Item> {
    let first = keymaps.default_mode().unwrap_or_default();
    keymaps
        .modes
        .iter()
        .filter(|mode| mode.name != first && !mode.text)
        .filter_map(|mode| {
            let mut keys = pane_mode_items(mode, mode.name == current);
            if keys.is_empty() {
                return None;
            }
            let command = Command::Pane(mode.name.clone());
            if let Some(key) = manager.key_of(&command) {
                keys.insert(
                    0,
                    Item::new(&format!("Enter {}", mode.word), key, Does::Run(command)),
                );
            }
            Some(Item::new(
                &format!("{} ({title})", mode.word),
                String::new(),
                Does::Open(keys),
            ))
        })
        .collect()
}

/// The modes, COMMAND, INPUT, VISUAL and RESIZE first, then the rest by
/// name; a container's own keys (`layout:tabbed`) are no mode.
pub(super) fn modes_in_order(config: &crate::config::Config) -> Vec<&String> {
    let first = [DEFAULT_MODE, INPUT_MODE, VISUAL_MODE, "resize"];
    let mut names: Vec<&String> = config
        .modes
        .keys()
        .filter(|name| !name.contains(':'))
        .collect();
    names.sort_by_key(|name| {
        (
            first
                .iter()
                .position(|it| it == name)
                .unwrap_or(first.len()),
            (*name).clone(),
        )
    });
    names
}

/// Whether `command` enters mode `name`, alone or in a chain.
fn enters(config: &crate::config::Config, command: &Command, name: &str) -> bool {
    match command {
        Command::Mode(mode) => config.entered(mode) == name,
        Command::Chain(commands) => commands.iter().any(|command| enters(config, command, name)),
        _ => false,
    }
}

/// The keys of mode `parent` into mode `sub`, together.
pub(super) fn keys_into<A: App>(manager: &Manager<A>, parent: &str, sub: &str) -> String {
    manager
        .config()
        .modes
        .get(parent)
        .into_iter()
        .flatten()
        .filter(|(_, command)| enters(manager.config(), command, sub))
        .map(|(chord, _)| manager.show_chord(*chord))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Mode `name`'s keys, one item a command (its keys together), by task
/// when there are many.
fn mode_items<A: App>(manager: &Manager<A>, name: &str) -> Vec<Item> {
    // Each command's keys: those that run it where the focus is, and
    // COMMAND's plain keys that give way to the focused pane there (a
    // list's own `j`): shown only when no other key runs it, and dimmed.
    let mut keyed: Vec<(Command, Vec<String>, Vec<String>)> = Vec::new();
    for (chord, command) in manager.config().modes.get(name).into_iter().flatten() {
        if *command == Command::Nop {
            continue;
        }
        let key = manager.show_chord(*chord);
        let gives_way = name == DEFAULT_MODE && manager.gives_way(*chord);
        let at = if let Some(at) = keyed.iter().position(|(was, ..)| was == command) {
            at
        } else {
            keyed.push((command.clone(), Vec::new(), Vec::new()));
            keyed.len() - 1
        };
        if gives_way {
            keyed[at].2.push(key);
        } else {
            keyed[at].1.push(key);
        }
    }
    // Its sequences (`]e`), each key as the screen shows it.
    for (keys, command) in manager.config().sequences.get(name).into_iter().flatten() {
        let key: String = keys
            .iter()
            .map(|chord| manager.show_chord(*chord))
            .collect();
        match keyed.iter_mut().find(|(was, ..)| was == command) {
            Some((_, live, _)) => live.push(key),
            None => keyed.push((command.clone(), vec![key], Vec::new())),
        }
    }
    let items: Vec<(Command, Item)> = keyed
        .into_iter()
        .map(|(command, live, given)| {
            let item = if live.is_empty() {
                Item::new(
                    &label(manager.config(), &command),
                    given.join(", "),
                    Does::Dimmed,
                )
            } else {
                Item::new(
                    &label(manager.config(), &command),
                    live.join(", "),
                    Does::Run(command.clone()),
                )
            };
            (command, item)
        })
        .collect();
    if items.len() <= FLAT {
        return items.into_iter().map(|(_, item)| item).collect();
    }
    TASKS
        .iter()
        .filter_map(|task| {
            let inside: Vec<Item> = items
                .iter()
                .filter(|(command, _)| self::task(command) == *task)
                .map(|(_, item)| item.clone())
                .collect();
            (!inside.is_empty()).then(|| Item::new(task, String::new(), Does::Open(inside)))
        })
        .collect()
}

/// The leader's keys under `path`, a group a submenu.
fn leader_items(
    config: &crate::config::Config,
    keys: &std::collections::BTreeMap<Key, Leader>,
    path: &str,
) -> Vec<Item> {
    keys.iter()
        .map(|(key, does)| {
            let keys = format!("{path} {key}");
            match does {
                Leader::Run(command) => {
                    Item::new(&label(config, command), keys, Does::Run(command.clone()))
                }
                Leader::Group(name, inner) => {
                    let name = name.as_deref().map_or_else(|| keys.clone(), capitalised);
                    Item::new(
                        &name,
                        String::new(),
                        Does::Open(leader_items(config, inner, &keys)),
                    )
                }
            }
        })
        .collect()
}

/// What an item running `command` says: the command as the command line
/// writes it, capitalised; a mode by its word.
fn label(config: &crate::config::Config, command: &Command) -> String {
    match command {
        Command::Mode(name) => capitalised(&config.mode_label(name)),
        Command::ModeOnce(name) => format!("{} mode, one key", mode_word(name)),
        command => capitalised(&command.to_string()),
    }
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The task `command` is for: where KEYS lists it.
fn task(command: &Command) -> &'static str {
    match command {
        Command::Chain(commands) => commands.first().map_or("Tools", task),
        // Every way the focus goes, as `Command::action` has them.
        Command::Focus(_)
        | Command::Tab(_)
        | Command::Matches(_)
        | Command::Rank { .. }
        | Command::Errors(crate::command::ErrorsArg::Next | crate::command::ErrorsArg::Previous) => {
            "Focus"
        }
        Command::Move(_) | Command::MoveToWorkspace(_) => "Move",
        Command::Workspace(_)
        | Command::RenameWorkspace(_)
        | Command::CloseWorkspace
        | Command::WorkspaceMenu => "Workspaces",
        Command::Split(_)
        | Command::Layout(_)
        | Command::Collapse
        | Command::Expand
        | Command::FullscreenToggle
        | Command::FloatingToggle
        | Command::FloatingBack
        | Command::Resize(..)
        | Command::ResizeEven => "Layout",
        Command::Open(_)
        | Command::Kill
        | Command::Undo
        | Command::Restore
        | Command::Label(_)
        | Command::Describe(_)
        | Command::Startup(_)
        | Command::Lock
        | Command::StatusBar
        | Command::Errors(_)
        | Command::Pane(_)
        | Command::PaneCommandLine(_)
        | Command::Yank
        | Command::Delete
        | Command::Put(_)
        | Command::Scroll(..) => "Panes",
        Command::Mode(_) | Command::ModeOnce(_) | Command::Pass => "Modes",
        Command::Host(_) | Command::Exit => "Session",
        _ => "Tools",
    }
}

/// A pane mode's keys, one item an action (its keys together): run when
/// `here` (the mode it is in), else shown dimmed, working once in it.
fn pane_mode_items(mode: &crate::keymap::ModeMap, here: bool) -> Vec<Item> {
    let mut seen: Vec<Item> = Vec::new();
    for bind in &mode.binds {
        if let Some(item) = seen.iter_mut().find(|item| match &item.does {
            Does::Act(action) => *action == bind.action,
            _ => item.label == bind.title(),
        }) {
            item.key = format!("{}, {}", item.key, bind.keys_text());
            continue;
        }
        let does = if here {
            Does::Act(bind.action.clone())
        } else {
            Does::Dimmed
        };
        seen.push(Item::new(&bind.title(), bind.keys_text(), does));
    }
    seen
}
