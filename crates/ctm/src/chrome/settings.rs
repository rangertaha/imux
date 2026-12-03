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
                        tree.container(node)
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
                let text = input.text.clone();
                self.set_label(manager, &text);
                self.editing = None;
            }
            Key::Esc => self.editing = None,
            _ => {
                input.key(chord);
            }
        }
        Flow::Stay
    }
}

impl<A: App> Overlay<A> for Settings {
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
            if chord.key == Key::Esc && !typing {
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
            (Key::Esc, _, _) => return Flow::Close,
            (Key::Enter | Key::Space, Some(Setting::Layout), Target::Container(node)) => {
                let now = manager
                    .tree()
                    .container(node)
                    .map_or(Layout::SplitH, |con| con.layout);
                let at = Layout::ALL
                    .iter()
                    .position(|layout| *layout == now)
                    .unwrap_or(0);
                manager
                    .tree_mut()
                    .set_container_layout(node, Layout::ALL[(at + 1) % Layout::ALL.len()]);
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
                manager.tree_mut().resize_node(node, step);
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
        let area = layout::centred(screen.tiling);
        if self.tab == Tab::Colours {
            let inner = list::frame("Settings · Node  [Colours] — Tab", area, theme, buf);
            return self.colours.draw(inner, theme, buf);
        }
        let rows = self.rows(manager);
        let title = format!("Settings · [Node]  Colours · {of} — Tab · j/k · Enter · Esc");
        let inner = list::frame(&title, area, theme, buf);
        list::draw(&rows, Some(self.on), inner, theme, buf);
        let input = self.editing.as_ref()?;
        let at = u16::try_from(self.on)
            .unwrap_or(0)
            .min(inner.height.saturating_sub(1));
        let row = Rect::new(inner.x, inner.y + at, inner.width, 1);
        buf.set_style(row, theme.plain());
        list::line(&" ".repeat(usize::from(row.width)), row, theme.plain(), buf);
        Some(list::input(
            " label: ",
            &input.text,
            "a name, or nothing to take it away",
            row,
            theme,
            buf,
        ))
    }
}
