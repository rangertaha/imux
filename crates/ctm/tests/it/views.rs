//! Views: several arrangements of one manager's panes.

use crate::shape::now;
use crate::support::{manager, press};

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
