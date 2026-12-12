//! Notices: posted from anywhere, counted on the bar for every client
//! (`⚑n`, in the colour of the most urgent), a warning or an error
//! weighing its pane until seen; `notices` lists them, Enter goes to one.

use ctm::Level;

use crate::support::{plain_manager, press, screen, some, type_in};

/// A manager with two panes: the first, and the second focused.
fn two() -> (ctm::Manager, ctm::PaneId, ctm::PaneId) {
    let mut m = plain_manager();
    press(&mut m, "Return Return");
    let panes = m.all_panes();
    let (first, second) = (panes[0], panes[1]);
    assert_eq!(m.tree().focused(), Some(second));
    (m, first, second)
}

#[test]
fn a_notice_about_a_pane_out_of_sight_weighs_it_until_it_is_focused() {
    let (mut m, first, second) = two();
    m.notify(Level::Warn, None, "disk 90%", Some(first), "test");
    m.notify(
        Level::Error,
        Some("ci".to_owned()),
        "tests failed",
        Some(first),
        "test",
    );
    assert_eq!(m.unseen_notices(), (2, Some(Level::Error)));
    assert_eq!(m.pane_notices(first), 1 + 4);
    assert_eq!(m.pane_notices(second), 0);
    let bar = screen(&mut m, 80, 6);
    assert!(
        bar.lines().next().is_some_and(|l| l.contains("⚑2")),
        "{bar}"
    );
    assert!(m.focus_pane(first));
    let _ = screen(&mut m, 80, 6);
    assert_eq!(m.unseen_notices(), (0, None));
    assert_eq!(m.pane_notices(first), 0);
}

#[test]
fn one_about_the_focused_pane_is_seen_as_it_comes_and_each_is_handed_on() {
    let (mut m, _, second) = two();
    let id = m.notify(Level::Info, None, "build done", Some(second), "osc");
    assert_eq!(m.unseen_notices().0, 0);
    let posted = m.take_posted();
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0].id, id);
    assert_eq!(posted[0].from, "osc");
    assert!(m.take_posted().is_empty(), "taken once");
}

#[test]
fn notices_lists_them_go_focuses_one_s_pane_and_clear_sees_all() {
    let (mut m, first, _) = two();
    let id = m.notify(Level::Warn, None, "look here", Some(first), "test");
    m.notify(Level::Info, None, "elsewhere", None, "test");
    press(&mut m, "colon");
    type_in(&mut m, &format!("notices go {id}"));
    press(&mut m, "Return");
    assert_eq!(m.tree().focused(), Some(first));
    assert_eq!(m.message(), Some("look here"));
    assert_eq!(m.unseen_notices().0, 1);
    press(&mut m, "colon");
    type_in(&mut m, "notices clear");
    press(&mut m, "Return");
    assert_eq!(m.unseen_notices(), (0, None));
    assert_eq!(some(m.notices().back(), "kept").text, "elsewhere");
}

#[test]
fn notify_on_the_command_line_posts_one_at_its_level() {
    let (mut m, _, _) = two();
    press(&mut m, "colon");
    type_in(&mut m, "notify error the build broke");
    press(&mut m, "Return");
    let notice = some(m.notices().back(), "posted");
    assert_eq!(notice.level, Level::Error);
    assert_eq!(notice.text, "the build broke");
    assert_eq!(notice.from, "command");
}

#[test]
fn one_about_the_focused_pane_while_away_waits_for_the_person_back() {
    let (mut m, _, second) = two();
    m.set_away(true);
    m.notify(Level::Warn, None, "build broke", Some(second), "osc");
    assert_eq!(m.unseen_notices().0, 1, "no one looking: not seen");
    let _ = screen(&mut m, 80, 6);
    assert_eq!(m.unseen_notices().0, 1, "drawn while away: still not seen");
    m.set_away(false);
    let _ = screen(&mut m, 80, 6);
    assert_eq!(m.unseen_notices().0, 0, "back and drawn: seen");
}

#[test]
fn a_pane_a_notice_weighs_on_is_gone_to_by_errors_next_as_its_lines_show() {
    let (mut m, first, _) = two();
    m.notify(Level::Warn, None, "disk 90%", Some(first), "test");
    assert_eq!(m.panes_with_errors(), vec![first]);
    press(&mut m, "colon");
    type_in(&mut m, "errors next");
    press(&mut m, "Return");
    assert_eq!(m.tree().focused(), Some(first));
    assert!(some(m.message(), "a message").contains("disk 90%"));
}

#[test]
fn a_notice_told_over_lines_is_one_line() {
    let (mut m, _, _) = two();
    m.notify(
        Level::Warn,
        Some("ci\nrun".to_owned()),
        "disk\n90%\tfull",
        None,
        "test",
    );
    let notice = &m.notices()[0];
    assert_eq!(notice.text, "disk 90% full");
    assert_eq!(notice.title.as_deref(), Some("ci run"));
}

#[test]
fn the_bar_shows_the_notices_beside_the_time_never_under_it() {
    let (mut m, first, _) = two();
    m.set_clock("12:34");
    m.notify(Level::Warn, None, "disk 90%", Some(first), "test");
    let bar = screen(&mut m, 80, 6);
    let top = bar.lines().next().unwrap_or_default().to_owned();
    assert!(top.contains("⚑1") && top.contains("12:34"), "{top}");
    assert!(top.find("⚑1") < top.find("12:34"), "{top}");
}

/// `notices go N` for a notice of a pane this view does not show goes
/// there (brought into the view), as every way to a pane does.
#[test]
fn notices_go_to_a_hidden_pane_brings_it_into_view() {
    let mut m = crate::support::manager();
    crate::support::press(&mut m, "$mod+Return $mod+Return");
    let panes = m.tree().panes();
    let (one, two) = (panes[0], panes[1]);
    assert!(m.hide_pane(two));
    assert_eq!(m.tree().focused(), Some(one));
    let id = m.notify(ctm::Level::Warn, None, "disk 90%", Some(two), "test");
    assert!(m.command(&format!("notices go {id}")).is_ok());
    assert_eq!(m.tree().focused(), Some(two), "{:?}", m.message());
}

#[test]
fn a_huge_notice_is_cut_and_a_flood_of_them_kept_bounded() {
    let (mut m, _, _) = two();
    let huge = "é".repeat(4 << 20);
    for _ in 0..1000 {
        m.notify(Level::Info, Some(huge.clone()), &huge, None, "test");
    }
    assert_eq!(m.notices().len(), 200, "the oldest go");
    let notice = some(m.notices().back(), "kept");
    assert!(
        notice.text.len() <= 4096 + '…'.len_utf8(),
        "{}",
        notice.text.len()
    );
    assert!(notice.text.ends_with('…'));
    let title = some(notice.title.as_deref(), "a title");
    assert_eq!(title.chars().count(), 257);
    assert!(title.ends_with('…'));
    // Posted and never taken (the host's turn not come): bounded too.
    let posted = m.take_posted();
    assert_eq!(posted.len(), 200);
    assert_eq!(posted.last().map(|notice| notice.id), Some(1000));
}

#[test]
fn a_session_restored_keeps_none_of_the_replaced_session_s_notices() {
    // Pane ids are given again: the old notice would weigh a new pane.
    let (saved, _, _) = two();
    let state = saved.state();
    let (mut m, first, _) = two();
    m.notify(Level::Warn, None, "disk 90%", Some(first), "test");
    assert_eq!(m.pane_notices(first), 1);
    assert!(m.restore(state).is_ok());
    for pane in m.all_panes() {
        assert_eq!(m.pane_notices(pane), 0, "{pane}");
    }
    assert_eq!(m.unseen_notices().0, 0);
}
