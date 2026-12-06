//! Views: several arrangements of one manager's panes.

use crate::shape::now;
use ctm::INPUT_MODE;

use crate::support::{manager, ok, plain_manager, press, screen};

#[test]
fn each_view_arranges_the_shared_panes_its_own_way() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    assert_eq!(now(m.tree()), "h[1 2*]");
    // A second view: empty, then a pane of its own, numbered past both.
    let mut other = m.new_view();
    m.swap_view(&mut other);
    assert_eq!(m.tree().panes(), Vec::new());
    press(&mut m, "$mod+Return");
    assert_eq!(now(m.tree()), "h[3*]");
    // Back to the first: pane 3 is open but not shown here.
    m.swap_view(&mut other);
    assert_eq!(now(m.tree()), "h[1 2*]");
    assert_eq!(m.unshown(&[&other]), Vec::new(), "3 is in the other view");
    let three = other.tree().panes()[0];
    assert!(m.show_pane(three, false), "brought into this view too");
    assert_eq!(now(m.tree()), "h[1 2 3*]");
    // Hidden here, it stays open and in the other view.
    assert!(m.hide_pane(three));
    assert_eq!(now(m.tree()), "h[1 2*]");
    assert!(other.shows(three));
    // Killed here, the other view loses it when it comes in.
    let one = m.tree().panes()[0];
    assert!(m.kill_pane(one));
    assert!(m.show_pane(three, false));
    assert!(m.kill_pane(three));
    m.swap_view(&mut other);
    assert_eq!(m.tree().panes(), Vec::new(), "3 went with its kill");
    press(&mut m, "$mod+Return");
    assert_eq!(now(m.tree()), "h[4*]", "numbers are never given twice");
}

#[test]
fn a_pane_no_view_shows_stays_open() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    let two = m.tree().panes()[1];
    assert!(m.hide_pane(two));
    let other = m.new_view();
    assert_eq!(m.unshown(&[&other]), vec![two]);
    assert!(m.pane_title(two).is_some(), "still open");
}

#[test]
fn a_view_takes_another_views_arrangement() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+v $mod+Return");
    let theirs = m.arrangement();
    let expected = now(&theirs);
    let mut mine = m.new_view();
    m.swap_view(&mut mine);
    m.take_arrangement(theirs);
    assert_eq!(now(m.tree()), expected);
    assert_eq!(m.tree().panes().len(), 2, "both panes, arranged the same");
    press(&mut m, "$mod+Return");
    assert_eq!(m.tree().panes().len(), 3);
    assert!(
        m.tree().panes().iter().all(|pane| pane.get() <= 3),
        "numbered past"
    );
}

#[test]
fn another_view_s_keys_leave_this_one_s_input_mode_alone() {
    // The pane INPUT was entered on stayed the manager's, not the view's:
    // after another client's key, this one's next key ended its INPUT
    // and ran as a COMMAND binding.
    let mut m = plain_manager();
    press(&mut m, "Return Return");
    let mut other = m.new_view();
    m.swap_view(&mut other);
    press(&mut m, "Return i");
    assert_eq!(m.mode(), INPUT_MODE);
    m.swap_view(&mut other);
    press(&mut m, "h");
    m.swap_view(&mut other);
    press(&mut m, "q");
    assert_eq!(m.mode(), INPUT_MODE, "still typing into its pane");
}

#[test]
fn a_one_a_session_pane_opened_again_is_gone_to_in_input_from_any_view() {
    let mut m = manager();
    m.set_person(true);
    ok(m.command("open desk"), "the desk opens");
    assert_eq!(m.mode(), INPUT_MODE, "typed into as it opens");
    let desk = m.tree().focused();
    ok(m.command("mode default"), "out of INPUT");
    press(&mut m, "$mod+Return");
    // Opened again: the one open, focused and typed into; no second.
    ok(m.command("open desk"), "the desk again");
    assert_eq!(m.tree().focused(), desk);
    assert_eq!(m.mode(), INPUT_MODE);
    assert_eq!(m.all_panes().len(), 2);
    // From another view, which does not show it: brought there.
    let mut other = m.new_view();
    m.swap_view(&mut other);
    ok(m.command("open desk"), "the desk in the other view");
    assert_eq!(m.tree().focused(), desk);
    assert_eq!(m.mode(), INPUT_MODE);
    assert_eq!(m.all_panes().len(), 2);
}

#[test]
fn a_script_opening_a_one_a_session_pane_leaves_the_person_where_they_are() {
    let mut m = manager();
    m.set_person(true);
    ok(m.command("open desk"), "the desk opens");
    ok(m.command("mode default"), "out of INPUT");
    press(&mut m, "$mod+Return");
    m.set_person(false);
    let here = m.tree().focused();
    // A script's `open desk`: the desk is open; the person stays.
    ok(m.command("open desk"), "a script's");
    assert_eq!(m.tree().focused(), here);
    assert_ne!(m.mode(), INPUT_MODE);
}

#[test]
fn a_pane_refused_for_room_in_one_view_stays_open_in_the_others() {
    // Brought into a full view and refused, the pane was dropped from the
    // pool: the view that showed it lost it.
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let shared = m.tree().focused().unwrap_or_else(|| panic!("a pane"));
    let mut other = m.new_view();
    m.swap_view(&mut other);
    for _ in 0..40 {
        let _ = m.command("open");
        let _ = screen(&mut m, 24, 6);
    }
    let _ = screen(&mut m, 24, 6);
    assert!(m.bring_into_view(shared).is_err(), "no room");
    assert!(m.all_panes().contains(&shared), "still open");
}

#[test]
fn a_view_no_one_shows_leaves_out_the_panes_closed_meanwhile() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let mut other = m.new_view();
    m.swap_view(&mut other);
    press(&mut m, "$mod+Return");
    let shared = m.tree().panes()[0];
    m.swap_view(&mut other);
    assert!(m.show_pane(shared, false));
    // Closed here while the other view is swapped out: what is saved and
    // listed of that view is what it would show, never a closed pane.
    assert!(m.kill_pane(shared));
    assert!(other.shows(shared), "still in its tree until left out");
    assert!(m.leave_out_gone(&mut other));
    assert!(!other.shows(shared));
    assert!(!m.leave_out_gone(&mut other), "nothing more to leave out");
}
