//! KEYS, the menu's list of every key there is, made from the config and
//! the focused pane's keymaps as they are, so it is never short of one:
//! each binding mode's keys (COMMAND's, TERM's `$mod` keys, MOVE,
//! RESIZE, TREE, a config's own), the leader's, and the focused pane's
//! own modes (a terminal's TERM, SCROLL inside it). A mode with many keys has them by
//! task (Focus, Move, Workspaces, Layout, Panes, Modes, Tools, Session);
//! a command several keys run is one item, its keys together.

use super::{Does, Item};
use crate::app::App;
use crate::command::Command;
use crate::config::{COMMAND_MODE, DEFAULT_MODE, Leader};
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

/// KEYS: COMMAND's keys, its sub-modes (the modes it enters: MOVE,
/// RESIZE, TREE) and the leader (its Space) inside it; TERM's `$mod`
/// keys; any other mode; the pane's own modes.
pub(super) fn items<A: App>(manager: &Manager<A>) -> Vec<Item> {
    let config = manager.config();
    let mut out = Vec::new();
    for name in modes_in_order(config) {
        if parent_of(config, name).is_some() {
            continue;
        }
        let mut bound = mode_items(manager, name);
        // Its sub-modes, each with the key into it, and the leader under
        // COMMAND, whose Space it is.
        for sub in modes_in_order(config) {
            if parent_of(config, sub).as_deref() == Some(name.as_str()) {
                let inside = mode_items(manager, sub);
                let key = keys_into(manager, name, sub);
                let label = format!("{} mode", sub.to_uppercase());
                let mut entered = vec![Item::new(
                    &format!("Enter {}", sub.to_uppercase()),
                    key,
                    Does::Run(Command::Mode(sub.clone())),
                )];
                entered.extend(inside);
                bound.push(Item::new(&label, String::new(), Does::Open(entered)));
            }
        }
        if name == COMMAND_MODE {
            let leader = leader_items(&config.leader, "Space");
            if !leader.is_empty() {
                bound.push(Item::new(
                    "Leader (Space)",
                    String::new(),
                    Does::Open(leader),
                ));
            }
        }
        if bound.is_empty() {
            continue;
        }
        let title = if name == DEFAULT_MODE {
            "TERM ($mod)".replace("$mod", &manager.show_keys("$mod"))
        } else {
            name.to_uppercase()
        };
        out.push(Item::new(&title, String::new(), Does::Open(bound)));
    }
    // The pane's own modes: its default one (a terminal's TERM) with
    // its keys, its other modes inside it as sub-modes (SCROLL), each
    // with the key into it.
    if let Some((title, current, keymaps)) = manager.focused_keymaps() {
        let default = keymaps.default_mode().unwrap_or_default().to_owned();
        let mut inside = Vec::new();
        let mut own = Vec::new();
        for mode in &keymaps.modes {
            let mut keys = pane_mode_items(mode, mode.name == current);
            if mode.name == default {
                own = keys;
                continue;
            }
            if keys.is_empty() {
                continue;
            }
            let command = Command::Pane(mode.name.clone());
            if let Some(key) = manager.key_of(&command) {
                keys.insert(
                    0,
                    Item::new(&format!("Enter {}", mode.word), key, Does::Run(command)),
                );
            }
            inside.push(Item::new(
                &format!("{} mode", mode.word),
                String::new(),
                Does::Open(keys),
            ));
        }
        own.extend(inside);
        if !own.is_empty() {
            let word = keymaps
                .mode(&default)
                .map_or_else(|| default.clone(), |mode| mode.word.clone());
            out.push(Item::new(
                &format!("{word} ({title})"),
                String::new(),
                Does::Open(own),
            ));
        }
    }
    out
}

/// The binding modes, COMMAND, TERM's, MOVE, RESIZE and TREE first,
/// then the rest by name; a container's own keys (`layout:tabbed`) are
/// no mode.
pub(super) fn modes_in_order(config: &crate::config::Config) -> Vec<&String> {
    let first = [COMMAND_MODE, DEFAULT_MODE, "move", "resize", "tree"];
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

/// The mode mode `name` is a sub-mode of: the first, TERM's aside,
/// with a key that enters it (RESIZE is COMMAND's `r`). None: a mode of
/// its own (COMMAND, which TERM enters).
pub(super) fn parent_of(config: &crate::config::Config, name: &str) -> Option<String> {
    if name == DEFAULT_MODE {
        return None;
    }
    modes_in_order(config)
        .into_iter()
        .filter(|parent| *parent != DEFAULT_MODE && parent.as_str() != name)
        .find(|parent| {
            config
                .modes
                .get(parent.as_str())
                .into_iter()
                .flatten()
                .any(|(_, command)| enters(command, name))
        })
        .cloned()
}

/// Whether `command` enters mode `name`, alone or in a chain.
fn enters(command: &Command, name: &str) -> bool {
    match command {
        Command::Mode(mode) => mode == name,
        Command::Chain(commands) => commands.iter().any(|command| enters(command, name)),
        _ => false,
    }
}

/// The keys of mode `parent` into mode `sub`, together.
fn keys_into<A: App>(manager: &Manager<A>, parent: &str, sub: &str) -> String {
    manager
        .config()
        .modes
        .get(parent)
        .into_iter()
        .flatten()
        .filter(|(_, command)| enters(command, sub))
        .map(|(chord, _)| manager.show_chord(*chord))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Mode `name`'s keys, one item a command (its keys together), by task
/// when there are many.
fn mode_items<A: App>(manager: &Manager<A>, name: &str) -> Vec<Item> {
    // Each command's keys: those that run it where the focus is, and the
    // default mode's plain keys that give way to the focused pane there
    // (a terminal takes `:`, Space and `?` as typing): shown only when
    // no other key runs it, and dimmed.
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
    let items: Vec<(Command, Item)> = keyed
        .into_iter()
        .map(|(command, live, given)| {
            let item = if live.is_empty() {
                Item::new(&label(&command), given.join(", "), Does::Dimmed)
            } else {
                Item::new(
                    &label(&command),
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
fn leader_items(keys: &std::collections::BTreeMap<Key, Leader>, path: &str) -> Vec<Item> {
    keys.iter()
        .map(|(key, does)| {
            let keys = format!("{path} {key}");
            match does {
                Leader::Run(command) => {
                    Item::new(&label(command), keys, Does::Run(command.clone()))
                }
                Leader::Group(name, inner) => {
                    let name = name.as_deref().map_or_else(|| keys.clone(), capitalised);
                    Item::new(&name, String::new(), Does::Open(leader_items(inner, &keys)))
                }
            }
        })
        .collect()
}

/// What an item running `command` says: the command as the command line
/// writes it, capitalised; a mode by its word.
fn label(command: &Command) -> String {
    match command {
        Command::Mode(name) if name == DEFAULT_MODE => "Back to TERM".to_owned(),
        Command::Mode(name) => format!("{} mode", name.to_uppercase()),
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
        Command::Focus(_) | Command::Tab(_) => "Focus",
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
        | Command::Resize(..)
        | Command::ResizeEven => "Layout",
        Command::Open(_)
        | Command::Kill
        | Command::Undo
        | Command::Restore
        | Command::Label(_)
        | Command::Lock
        | Command::StatusBar
        | Command::Pane(_)
        | Command::PaneCommandLine(_) => "Panes",
        Command::Mode(_) => "Modes",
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
