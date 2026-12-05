//! KEYS, the menu's list of every key there is, made from the config and
//! the focused pane's keymaps as they are, so it is never short of one:
//! each binding mode's keys (COMMAND's, TERM's `$mod` keys, MOVE,
//! RESIZE, TREE, a config's own), the leader's, and the focused pane's
//! own modes (a terminal's SCROLL). A mode with many keys has them by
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

/// KEYS: a submenu a mode, the leader, and the pane's own modes.
pub(super) fn items<A: App>(manager: &Manager<A>) -> Vec<Item> {
    let config = manager.config();
    let mut out = Vec::new();
    let mut names: Vec<&String> = config
        .modes
        .keys()
        // A container's own keys (`layout:tabbed`) are no mode.
        .filter(|name| !name.contains(':'))
        .collect();
    let first = [COMMAND_MODE, DEFAULT_MODE, "move", "resize", "tree"];
    names.sort_by_key(|name| {
        (
            first
                .iter()
                .position(|it| it == name)
                .unwrap_or(first.len()),
            (*name).clone(),
        )
    });
    for name in names {
        let bound = mode_items(manager, name);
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
    let leader = leader_items(&config.leader, "Space");
    if !leader.is_empty() {
        out.push(Item::new(
            "LEADER (Space)",
            String::new(),
            Does::Open(leader),
        ));
    }
    if let Some((title, current, keymaps)) = manager.focused_keymaps() {
        for mode in &keymaps.modes {
            if mode.binds.is_empty() {
                continue;
            }
            // The mode it is in runs its keys' actions; another's are
            // shown, dimmed: they work once it is in that mode.
            let here = mode.name == current;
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
            let label = format!("{} ({title})", mode.word);
            out.push(Item::new(&label, String::new(), Does::Open(seen)));
        }
    }
    out
}

/// Mode `name`'s keys, one item a command (its keys together), by task
/// when there are many.
fn mode_items<A: App>(manager: &Manager<A>, name: &str) -> Vec<Item> {
    let mut items: Vec<(Command, Item)> = Vec::new();
    for (chord, command) in manager.config().modes.get(name).into_iter().flatten() {
        if *command == Command::Nop {
            continue;
        }
        let key = manager.show_chord(*chord);
        if let Some((_, item)) = items.iter_mut().find(|(was, _)| was == command) {
            item.key = format!("{}, {key}", item.key);
            continue;
        }
        let item = Item::new(&label(command), key, Does::Run(command.clone()));
        items.push((command.clone(), item));
    }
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
