//! Places: a pane the map's `y` then `p` shows again elsewhere, the same
//! pane (a pointer), never a copy.

use crate::support::{keys_of, ok, plain_manager, press, screen, some};
use ctm::{Manager, PaneId};

/// One pane, shown again after itself: (the pane, its place), the place
/// focused, the map closed.
fn pane_and_place(m: &mut Manager) -> (PaneId, PaneId) {
    press(m, "Return");
    let pane = some(m.tree().focused(), "a pane");
    press(m, "i a $mod+Escape $mod+g y p Return");
    let place = some(m.tree().focused(), "the place");
    assert_ne!(place, pane);
    assert_eq!(m.state().places.get(&place), Some(&pane));
    (pane, place)
}

#[test]
fn the_pane_s_own_place_closed_its_other_place_shows_it_until_that_closes_too() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    // Its own place closed: the pane runs on, the place still shows it.
    assert!(m.focus_pane(pane), "focus the pane");
    press(&mut m, "Shift+q y");
    assert_eq!(m.tree().panes(), [place]);
    assert!(m.all_panes().contains(&pane), "it runs on");
    assert!(
        m.unshown(&[]).is_empty(),
        "a place shows it: {:?}",
        m.unshown(&[])
    );
    // Typed into from the place.
    press(&mut m, "i b $mod+Escape");
    assert_eq!(keys_of(&m, pane), "ab");
    // The last place closed: the pane ends.
    press(&mut m, "Shift+q y");
    assert_eq!(m.tree().panes(), Vec::new());
    assert!(
        !m.all_panes().contains(&pane),
        "it ended with its last place"
    );
}

#[test]
fn closing_a_place_is_undone_the_place_showing_the_same_pane_again() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    press(&mut m, "Shift+q y");
    assert_eq!(m.tree().panes(), [pane]);
    press(&mut m, "u");
    assert_eq!(m.tree().panes().len(), 2, "{:?}", m.tree().panes());
    assert_eq!(m.state().places.get(&place), Some(&pane));
    assert_eq!(m.state().panes.len(), 1, "still one pane");
}

#[test]
fn a_session_restored_keeps_its_places_pointing_at_the_one_pane() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    let read = ok(
        ctm::State::from_json(&some(m.state().to_json(), "json")),
        "the session reads back",
    );
    let mut again = plain_manager();
    assert_eq!(again.restore(read), Ok(Vec::new()));
    assert_eq!(again.state().panes.len(), 1);
    assert_eq!(again.state().places.get(&place), Some(&pane));
    assert_eq!(keys_of(&again, pane), "a");
    // Typed into from the place restored, the pane has it.
    assert!(again.focus_pane(place), "focus the place");
    press(&mut again, "i z $mod+Escape");
    assert_eq!(keys_of(&again, pane), "az");
}

#[test]
fn a_layout_file_carries_a_place_and_a_pane_its_places_alone_show() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    // The pane's own place closed: the place alone shows it.
    assert!(m.focus_pane(pane), "focus the pane");
    press(&mut m, "Shift+q y");
    let layout = m.layout();
    assert_eq!(layout.places.get(&place), Some(&pane));
    assert!(layout.panes.contains_key(&pane), "kept: a place shows it");
    let read = ok(
        ctm::State::from_json(&some(layout.to_json(), "json")),
        "it reads back",
    );
    let mut other = plain_manager();
    let made = ok(other.add_layout(&read), "added");
    assert_eq!(made, [1]);
    let shown = other.tree().panes();
    assert_eq!(shown.len(), 1);
    let state = other.state();
    assert_eq!(state.panes.len(), 1, "one pane made");
    assert_eq!(state.places.len(), 1, "shown by a place");
    assert!(state.unshown.is_empty(), "{:?}", state.unshown);
    // Two places of one pane come back as one pane, two places.
    let mut m = plain_manager();
    let (_, _) = pane_and_place(&mut m);
    press(&mut m, "$mod+g y p Return");
    let read = ok(
        ctm::State::from_json(&some(m.layout().to_json(), "json")),
        "reads back",
    );
    let mut other = plain_manager();
    ok(other.add_layout(&read), "added");
    assert_eq!(other.tree().panes().len(), 3);
    assert_eq!(other.state().panes.len(), 1, "one pane");
    assert_eq!(other.state().places.len(), 2);
}

#[test]
fn the_cursor_is_where_the_focused_place_drew_it_not_where_another_did() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let shown = m.shown(area);
    for focus in [pane, place] {
        assert!(m.focus_pane(focus));
        // Twice: the second restores what it kept.
        for _ in 0..2 {
            let mut buf = ratatui::buffer::Buffer::empty(area);
            let cursor = some(m.render(area, &mut buf), "a cursor");
            let at = some(
                shown.iter().find(|(id, _)| *id == focus).map(|(_, at)| *at),
                "the place drawn",
            );
            assert!(at.contains(cursor), "{cursor:?} outside {at:?}");
        }
    }
}

#[test]
fn a_place_closed_by_a_program_closes_alone() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    press(&mut m, "$mod+g y p Return");
    let other = some(m.tree().focused(), "a second place");
    m.close_pane(place);
    let panes = m.tree().panes();
    assert!(!panes.contains(&place), "{panes:?}");
    assert!(panes.contains(&other) && panes.contains(&pane), "{panes:?}");
}

#[test]
fn an_undone_place_s_pane_still_ends_with_its_last_place() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    assert!(m.focus_pane(pane), "focus the pane");
    press(&mut m, "Shift+q y");
    assert!(m.focus_pane(place), "focus the place");
    press(&mut m, "Shift+q y");
    assert!(!m.all_panes().contains(&pane), "ended with its last place");
    ok(m.command("undo"), "undo");
    assert_eq!(m.tree().panes(), [place]);
    assert!(m.focus_pane(place), "focus the place");
    press(&mut m, "Shift+q y");
    assert!(
        !m.all_panes().contains(&pane),
        "ends again with its last place: {:?}",
        m.all_panes()
    );
}

/// One pane deleted in the map, its place left showing it: (the pane,
/// the place), the place focused.
fn deleted_with_a_place(m: &mut Manager) -> (PaneId, PaneId) {
    let (pane, place) = pane_and_place(m);
    assert!(m.focus_pane(pane), "focus the pane");
    press(m, "$mod+g d Return");
    assert_eq!(m.tree().panes(), [place]);
    assert!(m.focus_pane(place), "focus the place");
    (pane, place)
}

#[test]
fn a_deleted_pane_runs_on_when_its_place_closes_after_a_restore() {
    let mut m = plain_manager();
    let (pane, _) = deleted_with_a_place(&mut m);
    let state = m.state();
    assert!(m.restore(state).is_ok());
    press(&mut m, "Shift+q y");
    assert!(m.all_panes().contains(&pane), "held deleted, it runs on");
    press(&mut m, "$mod+g p Return");
    assert_eq!(m.tree().panes(), [pane], "and is put");
}

/// The session saved as a file holds it, read back and restored.
fn through_a_file(m: &mut Manager) {
    let text = some(m.state().to_json(), "saved");
    let read = ctm::State::from_json(&text);
    let Ok(read) = read else {
        panic!("read back: {read:?}");
    };
    assert!(m.restore(read).is_ok());
}

#[test]
fn a_deleted_pane_runs_on_when_its_place_closes_after_a_restore_from_a_file() {
    let mut m = plain_manager();
    let (pane, _) = deleted_with_a_place(&mut m);
    through_a_file(&mut m);
    press(&mut m, "Shift+q y");
    assert!(m.all_panes().contains(&pane), "held deleted, it runs on");
    press(&mut m, "$mod+g p Return");
    assert_eq!(m.tree().panes(), [pane], "and is put");
}

#[test]
fn a_deleted_place_is_put_after_a_restore_from_a_file() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    press(&mut m, "$mod+g d Return");
    assert_eq!(m.tree().panes(), [pane]);
    through_a_file(&mut m);
    assert_eq!(m.state().places.get(&place), Some(&pane), "kept to put");
    press(&mut m, "$mod+g p Return");
    assert_eq!(m.tree().panes().len(), 2, "{:?}", m.tree().panes());
}

#[test]
fn a_deleted_pane_runs_on_when_its_place_closes_again_after_an_undo() {
    let mut m = plain_manager();
    let (pane, place) = deleted_with_a_place(&mut m);
    press(&mut m, "Shift+q y");
    ok(m.command("undo"), "undo");
    assert!(m.focus_pane(place), "focus the place");
    press(&mut m, "Shift+q y");
    assert!(m.all_panes().contains(&pane), "held deleted, it runs on");
}

#[test]
fn a_workspace_deleted_in_the_map_keeps_its_floating_pane_to_put() {
    let mut m = plain_manager();
    press(&mut m, "Return Return $mod+Shift+space");
    let before = m.all_panes();
    press(&mut m, "$mod+g g g d Return");
    press(&mut m, "$mod+g p Return");
    let shown = m.tree().panes();
    for id in &before {
        assert!(
            shown.contains(id) || !m.all_panes().contains(id),
            "{id:?} runs, neither shown nor put: {shown:?}"
        );
    }
}

#[test]
fn a_yanked_place_closed_since_still_puts_its_pane() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    press(&mut m, "$mod+g y Return");
    assert!(m.focus_pane(place), "focus the place");
    press(&mut m, "Shift+q y");
    assert!(m.all_panes().contains(&pane), "it runs on");
    press(&mut m, "$mod+g p Return");
    assert_eq!(m.tree().panes().len(), 2, "{:?}", m.tree().panes());
}

#[test]
fn a_pane_another_view_shows_runs_on_when_its_places_here_close() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    // Another view brings the pane in, by its own id.
    let mut bob = m.new_view();
    m.swap_view(&mut bob);
    ok(m.bring_into_view(pane), "brought into bob's view");
    m.swap_view(&mut bob);
    m.shown_elsewhere(&[&bob]);
    // Here its own place, then its other place, closed.
    assert!(m.focus_pane(pane), "focus the pane");
    press(&mut m, "Shift+q y");
    assert!(m.focus_pane(place), "focus the place");
    press(&mut m, "Shift+q y");
    assert_eq!(m.tree().panes(), Vec::new());
    assert!(m.all_panes().contains(&pane), "bob still shows it");
    m.swap_view(&mut bob);
    assert_eq!(m.tree().panes(), [pane], "still in bob's view");
    // Closed there, the last that shows it, it ends.
    m.shown_elsewhere(&[&bob]);
    assert!(m.focus_pane(pane), "focus it in bob's view");
    press(&mut m, "Shift+q y");
    assert!(!m.all_panes().contains(&pane), "it ended");
}

#[test]
fn a_pane_without_places_another_view_shows_runs_on_when_killed_here() {
    let mut m = plain_manager();
    press(&mut m, "$mod+Return");
    let Some(pane) = m.tree().focused() else {
        panic!("a pane");
    };
    // Another view arranged as this one: the pane there too.
    let theirs = m.arrangement();
    let mut bob = m.new_view();
    m.swap_view(&mut bob);
    m.take_arrangement(theirs);
    m.swap_view(&mut bob);
    m.shown_elsewhere(&[&bob]);
    press(&mut m, "Shift+q y");
    assert_eq!(m.tree().panes(), Vec::new());
    assert!(m.all_panes().contains(&pane), "bob still shows it");
    m.swap_view(&mut bob);
    assert_eq!(m.tree().panes(), [pane], "still in bob's view");
}

#[test]
fn a_notice_on_a_pane_shown_only_by_a_place_weighs_on_its_workspace() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    // Its own spot closed: the place alone shows it.
    assert!(m.focus_pane(pane), "focus the pane");
    press(&mut m, "Shift+q y");
    let ws = some(m.tree().workspace_of(place), "the place's workspace");
    // Told by the pane's own id, as a program's escape tells it.
    m.notify(ctm::Level::Warn, None, "disk 90%", Some(pane), "test");
    assert!(m.workspace_danger(ws) > 0, "it weighs there");
    assert_eq!(m.panes_weighed(ctm::Signal::Errors), [place]);
    // Looked at through the place, it is seen.
    assert!(m.focus_pane(place), "focus the place");
    let _ = screen(&mut m, 80, 24);
    assert_eq!(m.pane_notices(place), 0, "seen through the place");
    assert_eq!(m.unseen_notices().0, 0);
}

#[test]
fn a_place_another_view_shows_stays_when_closed_here() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    // Another view arranged as this one: the place there too.
    let theirs = m.arrangement();
    let mut bob = m.new_view();
    m.swap_view(&mut bob);
    m.take_arrangement(theirs);
    m.swap_view(&mut bob);
    m.shown_elsewhere(&[&bob]);
    assert!(m.focus_pane(place), "focus the place");
    press(&mut m, "Shift+q y");
    assert_eq!(m.tree().panes(), [pane]);
    assert_eq!(m.state().places.get(&place), Some(&pane), "kept for bob");
    m.swap_view(&mut bob);
    assert!(m.tree().panes().contains(&place), "bob still shows it");
}

#[test]
fn a_pane_whose_last_place_is_hidden_is_closed_when_killed() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    assert!(m.focus_pane(pane), "focus the pane");
    press(&mut m, "Shift+q y");
    assert!(m.hide_pane(place));
    assert_eq!(m.unshown(&[]), [pane]);
    assert!(m.kill_pane(pane));
    assert!(!m.all_panes().contains(&pane), "it ended");
    assert_eq!(m.unshown(&[]), Vec::<PaneId>::new());
    assert!(m.state().places.is_empty(), "no place left over");
}

#[test]
fn a_pane_shown_again_by_its_own_id_runs_on_when_its_last_place_closes() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    // Its own spot closed: the place alone shows it.
    assert!(m.focus_pane(pane), "focus the pane");
    press(&mut m, "Shift+q y");
    // Brought back by its own id (as `bring` does).
    assert!(m.show_pane(pane, false), "shown again");
    assert!(m.focus_pane(place), "focus the place");
    press(&mut m, "Shift+q y");
    assert_eq!(m.tree().panes(), [pane]);
    assert!(m.all_panes().contains(&pane), "it runs on where it shows");
}

#[test]
fn a_deleted_place_another_view_shows_is_never_forgotten_here() {
    let mut m = plain_manager();
    let (_pane, place) = pane_and_place(&mut m);
    let theirs = m.arrangement();
    let mut bob = m.new_view();
    m.swap_view(&mut bob);
    m.take_arrangement(theirs);
    m.swap_view(&mut bob);
    m.shown_elsewhere(&[&bob]);
    // Deleted here, then the register held over.
    assert!(m.focus_pane(place), "focus the place");
    press(&mut m, "$mod+g d Return");
    press(&mut m, "$mod+g y Return");
    assert!(m.state().places.contains_key(&place), "bob still shows it");
    m.swap_view(&mut bob);
    assert!(m.tree().panes().contains(&place), "in bob's view");
}

#[test]
fn a_notice_told_on_a_place_stays_its_pane_s_when_the_place_closes() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    m.notify(ctm::Level::Error, None, "boom", Some(place), "test");
    // Kept as its pane's, never the place's.
    let posted = m.take_posted();
    assert_eq!(
        posted.iter().map(|notice| notice.pane).collect::<Vec<_>>(),
        [Some(pane)]
    );
    assert!(m.focus_pane(place), "focus the place");
    press(&mut m, "Shift+q y");
    assert_eq!(m.tree().panes(), [pane]);
}

/// A pane always showing a new badge.
struct Badged;

impl ctm::Component for Badged {
    fn title(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed("Badged")
    }
    fn render(
        &mut self,
        _: ratatui::layout::Rect,
        _: &mut ratatui::buffer::Buffer,
        _: &ctm::PaneView<'_>,
    ) {
    }
    fn badge(&self) -> Option<(String, bool)> {
        Some(("●1".to_owned(), true))
    }
}

struct BadgedParts;

impl ctm::Components for BadgedParts {
    fn names(&self) -> Vec<String> {
        vec!["badged".to_owned()]
    }
    fn default_name(&self) -> String {
        "badged".to_owned()
    }
    fn title(&self, _: &str) -> Option<String> {
        Some("Badged".to_owned())
    }
    fn create(
        &mut self,
        _: &str,
        _: Option<&serde_json::Value>,
    ) -> Option<Box<dyn ctm::Component>> {
        Some(Box::new(Badged))
    }
}

#[test]
fn a_workspace_shown_by_a_place_alone_has_its_pane_s_badge() {
    let mut m = Manager::new(crate::support::i3_config(), Box::new(BadgedParts));
    let (pane, place) = pane_and_place(&mut m);
    let _ = m.command("move container to workspace 2");
    assert_eq!(m.tree().workspace_of(place), Some(2));
    assert!(m.focus_pane(pane), "focus the pane");
    press(&mut m, "Shift+q y");
    let _ = m.command("workspace 3");
    assert!(m.workspace_has_new(2), "a dot on 2");
    assert_eq!(m.workspace_badges(2).len(), 1);
}

#[test]
fn each_place_of_a_pane_keeps_the_size_chosen_for_it() {
    // Every pane at least 30 across; RESIZE takes the pane's own place
    // under it, growing its other place. The two shared one size, the
    // place's (none) written over the pane's: the pane's place was under
    // its minimum again, and the next change was refused for no room.
    let mut m = crate::support::manager_with("min_width 30\n");
    let (pane, place) = pane_and_place(&mut m);
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let _ = screen(&mut m, 80, 24);
    assert_eq!(m.tree().focused(), Some(place));
    press(&mut m, "$mod+r");
    for _ in 0..6 {
        press(&mut m, "l");
    }
    assert_ne!(m.message(), Some("refused: no room"));
    press(&mut m, "Escape");
    let width = |m: &Manager, id: PaneId| {
        m.shown(area)
            .iter()
            .find(|(shown, _)| *shown == id)
            .map_or(0, |(_, area)| area.width)
    };
    let kept = width(&m, pane);
    assert!(kept < 30, "the pane's place is under its minimum: {kept}");
    // A pane opened under the wide place fits: the narrow one keeps the
    // size chosen as its minimum.
    let _ = screen(&mut m, 80, 24);
    press(&mut m, "$mod+v $mod+Return");
    assert_ne!(m.message(), Some("refused: no room"));
    assert_eq!(m.tree().panes().len(), 3, "{:?}", m.tree().panes());
    assert_eq!(width(&m, pane), kept);
}

#[test]
fn an_undo_refused_for_room_never_ends_a_pane_another_view_shows() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    // Another view brings the pane in, by its own id.
    let mut bob = m.new_view();
    m.swap_view(&mut bob);
    ok(m.bring_into_view(pane), "brought into bob's view");
    m.swap_view(&mut bob);
    m.shown_elsewhere(&[&bob]);
    // Here its own place closed, a pane opened, then its other place
    // closed: the pane runs on for bob.
    assert!(m.focus_pane(pane), "focus the pane");
    press(&mut m, "Shift+q y Return");
    assert!(m.focus_pane(place), "focus the place");
    press(&mut m, "Shift+q y");
    assert_eq!(m.tree().panes().len(), 1, "{:?}", m.tree().panes());
    assert!(m.all_panes().contains(&pane), "bob still shows it");
    // Room for one pane alone: the place cannot come back. Refused, the
    // undo let the pane go with the place it had made again.
    let _ = screen(&mut m, 3, 24);
    ok(m.command("undo"), "undo");
    assert_eq!(m.message(), Some("refused: no room"));
    assert!(m.all_panes().contains(&pane), "bob still shows it");
    m.swap_view(&mut bob);
    assert_eq!(m.tree().panes(), [pane], "still in bob's view");
}

/// A place is open as its pane is (what a host keeps by a place's id,
/// such as the view it was worked in last, stays), until it closes.
#[test]
fn a_place_is_open_until_it_closes() {
    let mut m = plain_manager();
    let (pane, place) = pane_and_place(&mut m);
    assert!(!m.all_panes().contains(&place), "the pool holds panes only");
    assert!(m.is_open(place) && m.is_open(pane));
    press(&mut m, "Shift+q y");
    assert!(!m.is_open(place), "closed");
    assert!(m.is_open(pane));
}
