//! The gallery's parts drawn, each alone, as snapshots: a widget that
//! draws otherwise than it did shows in its diff. The spinner, whose
//! frame is the time's, is left out.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![allow(dead_code, unreachable_pub)]

#[path = "../examples/gallery/parts.rs"]
mod parts;

use ctm::{Component, Components, Config, Manager};

/// The gallery's parts, by name.
struct Gallery;

impl Components for Gallery {
    fn names(&self) -> Vec<String> {
        parts::TABS
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect()
    }

    fn default_name(&self) -> String {
        "list".to_owned()
    }

    fn title(&self, name: &str) -> Option<String> {
        parts::TABS
            .iter()
            .find(|(tab, _)| *tab == name)
            .map(|(tab, _)| (*tab).to_owned())
    }

    fn create(
        &mut self,
        name: &str,
        _saved: Option<&serde_json::Value>,
    ) -> Option<Box<dyn Component>> {
        parts::part(name)
    }
}

/// Part `name` alone, drawn at 72 by 16.
fn drawn(name: &str) -> String {
    // The parts alone: no mode letter over a part's first cell.
    let config = Config {
        mode_chip: false,
        ..Config::default()
    };
    let mut manager = Manager::new(config, Box::new(Gallery));
    assert!(
        manager.command(&format!("open {name}")).is_ok(),
        "{name} opens"
    );
    let Ok(mut terminal) = ratatui::Terminal::new(ratatui::backend::TestBackend::new(72, 16));
    assert!(terminal.draw(|frame| manager.view(frame)).is_ok());
    let buffer = terminal.backend().buffer();
    (0..16)
        .map(|y| {
            (0..72)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn every_part_draws_as_it_did() {
    for (name, _) in parts::TABS {
        if name == "spinner" {
            continue;
        }
        insta::assert_snapshot!(name, drawn(name));
    }
}

#[test]
fn the_spinner_draws_its_three_with_their_labels() {
    let shown = drawn("spinner");
    for label in ["reading the feed", "indexing", "exporting"] {
        assert!(shown.contains(label), "{shown}");
    }
}

#[test]
fn every_part_that_moves_through_rows_answers_to_the_whole_navigation() {
    // The shared navigation was written down and no widget took it: each
    // bound its own few keys under its own names.
    let mut checked = Vec::new();
    for (name, _) in parts::TABS {
        let Some(part) = parts::part(name) else {
            continue;
        };
        let keymaps = part.keymaps();
        let Some(mode) = keymaps.default_mode().and_then(|mode| keymaps.mode(mode)) else {
            continue;
        };
        let has = |action: &str| mode.binds.iter().any(|bind| bind.action == action);
        if !has("row-down") {
            continue;
        }
        for action in ctm::keymap::NAVIGATION {
            assert!(has(action), "{name} has no {action}");
        }
        checked.push(name);
    }
    assert!(checked.len() >= 4, "parts checked: {checked:?}");
}
