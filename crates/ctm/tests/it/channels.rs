//! Context channels (FDC3's user channels) as ctm keeps them: the one a
//! pane is on, kept with the session; a pane opened from another takes
//! its channel and settings; an idle pane's lines in its channel's
//! colour.

use ctm::config::Rgb;
use ctm::{ChannelLook, Manager};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::support::{manager, press, some, type_in};

fn red() -> ChannelLook {
    ChannelLook {
        id: "red".to_owned(),
        name: "Red".to_owned(),
        colour: Rgb(0xe5, 0x48, 0x4d),
    }
}

fn line(m: &mut Manager, text: &str) {
    press(m, "colon");
    type_in(m, text);
    press(m, "Return");
}

#[test]
fn a_pane_s_channel_is_kept_with_the_session_and_said_to_the_host() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let pane = some(m.tree().focused(), "a pane");
    assert!(m.set_pane_channel(pane, Some("red".to_owned())));
    assert_eq!(m.pane_channel(pane), Some("red"));
    assert_eq!(
        m.take_channel_changes(),
        vec![(pane, Some("red".to_owned()))]
    );
    // The same again: nothing changed, nothing said.
    m.set_pane_channel(pane, Some("red".to_owned()));
    assert_eq!(m.take_channel_changes(), Vec::new());
    let state = m.state();
    let mut back = manager();
    let _ = back.restore(state);
    assert_eq!(back.pane_channel(pane), Some("red"));
    // Restored: on it already, nothing to tell.
    assert_eq!(back.take_channel_changes(), Vec::new());
}

#[test]
fn a_pane_opened_from_another_takes_its_channel_and_settings() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let parent = some(m.tree().focused(), "a pane");
    line(&mut m, "label Prices");
    line(&mut m, "describe the AAPL feed");
    m.set_pane_channel(parent, Some("red".to_owned()));
    let _ = m.take_channel_changes();
    press(&mut m, "$mod+Return");
    let child = some(m.tree().focused(), "another pane");
    assert_ne!(parent, child);
    assert_eq!(m.pane_channel(child), Some("red"));
    assert_eq!(m.pane_label(child).as_deref(), Some("Prices"));
    assert_eq!(m.pane_description(child).as_deref(), Some("the AAPL feed"));
    // The host is told, so it sends the new member the channel's context.
    assert_eq!(
        m.take_channel_changes(),
        vec![(child, Some("red".to_owned()))]
    );
}

/// The cells drawn in `colour` that are lines.
fn lines_in(m: &mut Manager, colour: ratatui::style::Color) -> usize {
    let area = Rect::new(0, 0, 80, 12);
    let mut buf = Buffer::empty(area);
    let _ = m.render(area, &mut buf);
    area.rows()
        .flat_map(Rect::columns)
        .filter(|at| {
            buf.cell(*at)
                .is_some_and(|cell| cell.fg == colour && "─│┐┘┌└┬┴├┤┼▁▔▏▕".contains(cell.symbol()))
        })
        .count()
}

#[test]
fn an_idle_pane_on_a_channel_has_its_lines_in_the_channel_s_colour() {
    let mut m = manager();
    // Three side by side, the first focused: the middle one's right line
    // its own (the focused pane's outline takes the line they share).
    press(&mut m, "$mod+Return $mod+Return $mod+Return $mod+h $mod+h");
    let mut panes = m.all_panes();
    panes.sort();
    let idle = panes[1];
    let colour = ratatui::style::Color::Rgb(0xe5, 0x48, 0x4d);
    m.set_pane_channel(idle, Some("red".to_owned()));
    // No look of the channel yet: drawn as on none.
    assert_eq!(lines_in(&mut m, colour), 0);
    m.set_channels(vec![red()]);
    let idle_lines = lines_in(&mut m, colour);
    assert!(idle_lines >= 8, "its outline in red: {idle_lines} cells");
    // Focused, the focus's colour wins.
    press(&mut m, "$mod+l");
    assert_eq!(m.tree().focused(), Some(idle));
    assert_eq!(lines_in(&mut m, colour), 0);
    press(&mut m, "$mod+h");
    m.set_pane_channel(idle, None);
    assert_eq!(lines_in(&mut m, colour), 0, "off the channel");
}

#[test]
fn mod_c_opens_the_pane_s_settings_from_any_mode_and_picks_its_channel() {
    let mut m = manager();
    press(&mut m, "$mod+Return i");
    assert_eq!(m.mode(), "input");
    let pane = some(m.tree().focused(), "a pane");
    m.set_channels(vec![
        red(),
        ChannelLook {
            id: "blue".to_owned(),
            name: "Blue".to_owned(),
            colour: Rgb(0x3e, 0x63, 0xdd),
        },
    ]);
    press(&mut m, "$mod+c");
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(
        shown.contains("channel") && shown.contains("(none)"),
        "{shown}"
    );
    // Down to the channel row, Enter lists them; down twice is Blue.
    press(&mut m, "j Return");
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(
        shown.contains("● Red") && shown.contains("● Blue"),
        "{shown}"
    );
    press(&mut m, "j j Return");
    assert_eq!(m.pane_channel(pane), Some("blue"));
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(shown.contains("Blue · Enter picks"), "{shown}");
    // Back to none.
    press(&mut m, "Return k k Return");
    assert_eq!(m.pane_channel(pane), None);
    press(&mut m, "Escape");
}
