//! The settings overlay, in two tabs: Node (the focused node's: a
//! pane's label; a container's layout, label and size) and Colours
//! (every role's colour, [`super::colours`]). Tab changes tab.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use super::colours::{self, Colours};
use super::list::{self, Row};
use super::{Flow, Input, Overlay};
use crate::app::App;
use crate::keys::{Chord, Key};
use crate::layout::{self, Screen};
use crate::manager::Manager;
use crate::theme::Theme;
use crate::tree::{Layout, NodeId, PaneId};

/// The node the settings are of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// A container.
    Container(NodeId),
    /// A pane.
    Pane(PaneId),
}

/// A setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Setting {
    Layout,
    Label,
    Size,
    Component,
}

/// The overlay's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Node,
    Colours,
}

/// The settings overlay.
pub(crate) struct Settings {
    target: Target,
    on: usize,
    /// The label being typed.
    editing: Option<Input>,
    tab: Tab,
    colours: Colours,
    /// The navigation's pending `g`.
    nav: super::NavKeys,
    /// Where it was drawn, its rows' box (none on the colours' tab) and
    /// the first row shown: what a click is on.
    drawn: Option<(Rect, Option<Rect>, usize)>,
    /// Opened to name the node alone (`label`): Enter or Esc on the
    /// label closes it, as the command line does.
    only_label: bool,
}

impl Settings {
    /// How much one key changes a container's weight.
    const SIZE_STEP: f32 = 0.25;

    /// The settings of the focused node; none when nothing has the focus.
    pub(crate) fn of_focused<A: App>(manager: &Manager<A>) -> Option<Self> {
        let tree = manager.tree();
        let target = match tree.scoped_container() {
            Some(node) => Target::Container(node),
            None => Target::Pane(tree.focused()?),
        };
        Some(Self {
            target,
            on: 0,
            editing: None,
            tab: Tab::Node,
            colours: Colours::of(manager),
            nav: super::NavKeys::default(),
            drawn: None,
            only_label: false,
        })
    }

    /// These settings with the label being typed: what `label` opens.
    pub(crate) fn editing_label<A: App>(mut self, manager: &Manager<A>) -> Self {
        self.on = self
            .settings()
            .iter()
            .position(|setting| *setting == Setting::Label)
            .unwrap_or(0);
        self.editing = Some(Input::of(&self.label(manager)));
        // Opened to name it (`label`, `n`): done when it is named.
        self.only_label = true;
        self
    }

    fn settings(&self) -> &'static [Setting] {
        match self.target {
            Target::Container(_) => &[Setting::Layout, Setting::Label, Setting::Size],
            Target::Pane(_) => &[Setting::Label, Setting::Component],
        }
    }

    fn label<A: App>(&self, manager: &Manager<A>) -> String {
        match self.target {
            Target::Container(node) => manager
                .tree()
                .container(node)
                .and_then(|con| con.label.clone()),
            Target::Pane(pane) => manager.pane_label(pane),
        }
        .unwrap_or_default()
    }

    fn set_label<A: App>(&self, manager: &mut Manager<A>, text: &str) {
        let label = Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        match self.target {
            Target::Container(node) => manager.tree_mut().label_container(node, label),
            Target::Pane(pane) => manager.set_pane_label(pane, label),
        }
    }

    fn rows<A: App>(&self, manager: &Manager<A>) -> Vec<Row> {
        let tree = manager.tree();
        let or_none = |label: String| {
            if label.is_empty() {
                "(none)".to_owned()
            } else {
                label
            }
        };
        self.settings()
            .iter()
            .map(|setting| match (setting, self.target) {
                (Setting::Layout, Target::Container(node)) => Row::new(
                    "layout",
                    format!(
                        "{} · Enter cycles",
                        tree.container(tree.laid_out_by(node))
                            .map_or("", |con| con.layout.long_name())
                    ),
                ),
                (Setting::Size, Target::Container(node)) => Row::new(
                    "size",
                    format!(
                        "{:.2} · + / - its share",
                        tree.node(node).map_or(1.0, |found| found.weight)
                    ),
                ),
                (Setting::Component, Target::Pane(pane)) => {
                    Row::new("component", manager.pane_title(pane).unwrap_or_default())
                }
                _ => Row::new(
                    "label",
                    format!("{} · Enter edits", or_none(self.label(manager))),
                ),
            })
            .collect()
    }

    /// A key while the label is typed.
    fn edit<A: App>(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        let Some(input) = &mut self.editing else {
            return Flow::Stay;
        };
        match chord.key {
            Key::Enter => {
                let text = input.text().to_owned();
                self.set_label(manager, &text);
                self.editing = None;
                if self.only_label {
                    return Flow::Close;
                }
            }
            Key::Esc => {
                self.editing = None;
                if self.only_label {
                    return Flow::Close;
                }
            }
            _ => {
                input.key(chord);
            }
        }
        Flow::Stay
    }
}

impl<A: App> Overlay<A> for Settings {
    fn kind(&self) -> &'static str {
        "settings"
    }

    fn closed(&mut self, manager: &mut Manager<A>) {
        self.colours.closed(manager);
    }

    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        if self.editing.is_some() {
            return self.edit(chord, manager);
        }
        let typing = self.tab == Tab::Colours && self.colours.editing();
        if chord.key == Key::Tab && !typing {
            self.tab = match self.tab {
                Tab::Node => Tab::Colours,
                Tab::Colours => Tab::Node,
            };
            return Flow::Stay;
        }
        if self.tab == Tab::Colours {
            // Esc or q close, as on the Node tab: nothing typed here.
            if matches!(chord.key, Key::Esc | Key::Char('q')) && !typing {
                return Flow::Close;
            }
            return match self.colours.key(chord, manager) {
                colours::Step::Stay => Flow::Stay,
                colours::Step::Kept => Flow::Close,
            };
        }
        let settings = self.settings();
        let setting = settings.get(self.on).copied();
        match (chord.key, setting, self.target) {
            // q closes as in the explorer and copy mode: nothing typed here.
            (Key::Esc | Key::Char('q'), _, _) => return Flow::Close,
            (Key::Enter | Key::Space, Some(Setting::Layout), Target::Container(node)) => {
                let tree = manager.tree();
                let now = tree
                    .container(tree.laid_out_by(node))
                    .map_or(Layout::SplitH, |con| con.layout);
                let at = Layout::ALL
                    .iter()
                    .position(|layout| *layout == now)
                    .unwrap_or(0);
                if let Err(why) =
                    manager.set_container_layout(node, Layout::ALL[(at + 1) % Layout::ALL.len()])
                {
                    manager.fail(why);
                }
            }
            (Key::Enter | Key::Char('i'), Some(Setting::Label), _) => {
                self.editing = Some(Input::of(&self.label(manager)));
            }
            (Key::Char(sign @ ('+' | '=' | '-')), Some(Setting::Size), Target::Container(node)) => {
                let step = if sign == '-' {
                    -Self::SIZE_STEP
                } else {
                    Self::SIZE_STEP
                };
                if let Err(why) = manager.resize_node(node, step) {
                    manager.fail(why);
                }
            }
            _ => {
                if let Some(on) = self
                    .nav
                    .read(chord, false)
                    .and_then(|nav| nav.moved(self.on, settings.len(), settings.len()))
                {
                    self.on = on;
                }
            }
        }
        Flow::Stay
    }

    fn draw(
        &mut self,
        manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        let of = match self.target {
            Target::Container(node) => format!("container {}", manager.container_name(node)),
            Target::Pane(pane) => manager.pane_name(pane),
        };
        // Where every finder goes: never half a small screen.
        let area = layout::floating(screen.whole());
        self.drawn = Some((area, None, 0));
        if self.tab == Tab::Colours {
            let inner = list::frame(
                "Settings · Node  [Colours] — Tab · j/k · Enter edits · t theme · r reset · Ctrl+s keeps · Esc",
                area,
                theme,
                buf,
            );
            return self.colours.draw(inner, theme, buf);
        }
        let rows = self.rows(manager);
        let title = format!("Settings · [Node]  Colours · {of} — Tab · j/k · Enter · Esc");
        let inner = list::frame(&title, area, theme, buf);
        list::draw(&rows, Some(self.on), inner, theme, buf);
        let top = (self.on + 1).saturating_sub(usize::from(inner.height));
        self.drawn = Some((area, Some(inner), top));
        let input = self.editing.as_ref()?;
        let at = u16::try_from(self.on)
            .unwrap_or(0)
            .min(inner.height.saturating_sub(1));
        let row = Rect::new(inner.x, inner.y + at, inner.width, 1);
        buf.set_style(row, theme.plain());
        list::line(&" ".repeat(usize::from(row.width)), row, theme.plain(), buf);
        Some(list::input(
            " label: ",
            input,
            "a name, or nothing to take it away",
            row,
            theme,
            buf,
        ))
    }

    /// A click on a row puts the selection on it; one elsewhere in it is
    /// nothing; one outside is Esc, as in every finder.
    fn click(&mut self, at: Position, manager: &mut Manager<A>) -> Flow {
        let Some((area, rows, top)) = self.drawn else {
            return Flow::Close;
        };
        if !area.contains(at) {
            return self.key(Chord::plain(Key::Esc), manager);
        }
        if let Some(rows) = rows.filter(|rows| rows.contains(at) && self.editing.is_none()) {
            let row = top + usize::from(at.y - rows.y);
            if row < self.settings().len() {
                self.on = row;
            }
        }
        Flow::Stay
    }
}
