//! The field view: a record's fields laid out in one of four ways
//! ([`Layout`], one function each: the strategy pattern): Flow, `name:
//! value` side by side, each as wide as it needs, wrapping; Grid, equal
//! cells so values line up; List, one a line, names in a column; Compact,
//! values alone side by side (the cursor's name said apart). A value too
//! long for its room is cut to it.
//!
//! [`FieldView::lay`] says only where things go: an application draws
//! them (or [`FieldsView`] does), takes clicks by them and moves its
//! cursor by [`FieldView::beside`], the field nearest on the line above
//! or below, whatever the layout.

/// How a record's fields are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    /// Side by side, each as wide as it needs, wrapping.
    #[default]
    Flow,
    /// Equal cells, as many a line as fit: values line up.
    Grid,
    /// One a line, names in a column.
    List,
    /// Values alone, side by side.
    Compact,
}

impl Layout {
    /// The layouts, in the order `zv` steps through them.
    pub const ALL: [Self; 4] = [Self::Flow, Self::Grid, Self::List, Self::Compact];

    /// Its name, as the settings keep it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Flow => "flow",
            Self::Grid => "grid",
            Self::List => "list",
            Self::Compact => "compact",
        }
    }

    /// The layout named `name`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|layout| layout.name() == name)
    }

    /// The one after it, round.
    #[must_use]
    pub fn next(self) -> Self {
        let at = Self::ALL
            .iter()
            .position(|layout| *layout == self)
            .unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }
}

/// The gap between two fields on a line.
const GAP: usize = 3;

/// Where the first field of a line starts.
const LEFT: usize = 1;

/// What one field shows, to lay it out.
#[derive(Debug, Clone, Copy)]
pub struct Item<'a> {
    /// Its name.
    pub name: &'a str,
    /// Its value as shown.
    pub value: &'a str,
}

/// Where a field went (its `name` width none when its name is not shown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    /// Its line.
    pub line: usize,
    /// Its first column.
    pub x: usize,
    /// How wide its `name: ` is.
    pub name: usize,
    /// How wide its value is.
    pub value: usize,
}

impl Spot {
    /// How wide the whole field is: its name, its value, and its mark
    /// after a space.
    #[must_use]
    pub const fn wide(&self) -> usize {
        self.name + self.value + 2
    }

    /// Its middle column: what the line above or below is matched by.
    const fn middle(&self) -> usize {
        self.x + self.wide() / 2
    }
}

/// The fields laid out in a width.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldView {
    /// Each field's place, in the order given.
    pub spots: Vec<Spot>,
}

impl FieldView {
    /// `items` laid out in `width` columns as `layout` lays them out.
    #[must_use]
    pub fn lay(items: &[Item<'_>], width: usize, layout: Layout) -> Self {
        match layout {
            Layout::Flow => Self::flow(items, width, true),
            Layout::Compact => Self::flow(items, width, false),
            Layout::Grid => Self::grid(items, width),
            Layout::List => Self::list(items, width),
        }
    }

    /// Each after the last on its line when it fits there, else at the
    /// start of the next; with `names` or values alone.
    fn flow(items: &[Item<'_>], width: usize, names: bool) -> Self {
        let mut spots = Vec::with_capacity(items.len());
        let (mut line, mut x) = (0, LEFT);
        for item in items {
            let name = if names {
                crate::text::width(item.name) + 2
            } else {
                0
            };
            // An empty value still has a cell to put the cursor on.
            let mut value = crate::text::width(item.value).max(1);
            let room = width.saturating_sub(LEFT + name + 2).max(1);
            value = value.min(room);
            let wide = name + value + 2;
            if x > LEFT && x + wide > width {
                line += 1;
                x = LEFT;
            }
            spots.push(Spot {
                line,
                x,
                name,
                value,
            });
            x += wide + GAP;
        }
        Self { spots }
    }

    /// Equal cells, as many a line as fit, each as wide as the widest
    /// field (within the width): names and values line up.
    fn grid(items: &[Item<'_>], width: usize) -> Self {
        let room = width.saturating_sub(LEFT);
        let cell = items
            .iter()
            .map(|item| {
                crate::text::width(item.name) + 2 + crate::text::width(item.value).max(1) + 2
            })
            .max()
            .unwrap_or(1)
            .min(room.max(1));
        let a_line = ((room + GAP) / (cell + GAP)).max(1);
        let name = items
            .iter()
            .map(|item| crate::text::width(item.name) + 2)
            .max()
            .unwrap_or(2)
            .min(cell / 2);
        let spots = (0..items.len())
            .map(|at| Spot {
                line: at / a_line,
                x: LEFT + (at % a_line) * (cell + GAP),
                name,
                value: cell.saturating_sub(name + 2).max(1),
            })
            .collect();
        Self { spots }
    }

    /// One a line, the names in a column as wide as the widest (a third
    /// of the width at most), the values the rest.
    fn list(items: &[Item<'_>], width: usize) -> Self {
        let room = width.saturating_sub(LEFT);
        let name = items
            .iter()
            .map(|item| crate::text::width(item.name) + 2)
            .max()
            .unwrap_or(2)
            .min(room / 3);
        let spots = (0..items.len())
            .map(|at| Spot {
                line: at,
                x: LEFT,
                name,
                value: room.saturating_sub(name + 2).max(1),
            })
            .collect();
        Self { spots }
    }

    /// How many lines it takes.
    #[must_use]
    pub fn height(&self) -> usize {
        self.spots.last().map_or(0, |spot| spot.line + 1)
    }

    /// The field on the line below (`down`) or above field `on` nearest
    /// its middle; none past the first or the last line.
    #[must_use]
    pub fn beside(&self, on: usize, down: bool) -> Option<usize> {
        let from = self.spots.get(on)?;
        let line = if down {
            from.line + 1
        } else {
            from.line.checked_sub(1)?
        };
        self.spots
            .iter()
            .enumerate()
            .filter(|(_, spot)| spot.line == line)
            .min_by_key(|(_, spot)| spot.middle().abs_diff(from.middle()))
            .map(|(at, _)| at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(pairs: &[(&'static str, &'static str)]) -> Vec<Item<'static>> {
        pairs
            .iter()
            .map(|(name, value)| Item { name, value })
            .collect()
    }

    #[test]
    fn a_long_name_is_cut_to_its_column_and_never_drawn_under_its_value() {
        let fields = items(&[("a_very_long_field_name", "x")]);
        let view = FieldView::lay(&fields, 30, Layout::List);
        let spot = view.spots[0];
        let theme = i3tui_tiles::Theme::default();
        let mut buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 30, 1));
        ratatui::widgets::Widget::render(
            FieldsView::new(&fields, &view, &theme),
            buf.area,
            &mut buf,
        );
        let row: String = (0..30).map(|x| buf[(x, 0)].symbol()).collect();
        // The name ends at its column; the value after it.
        let name_end = spot.x + spot.name;
        let name: String = row.chars().take(name_end).collect();
        assert!(name.trim_end().ends_with(':'), "{row:?}");
        assert_eq!(row.chars().nth(name_end), Some('x'), "{row:?}");
    }

    #[test]
    fn fields_flow_side_by_side_and_wrap_when_the_line_is_full() {
        let fields = items(&[
            ("name", "Ada Okafor"),
            ("title", "Minister of Energy"),
            ("nationality", "Nigeria"),
            ("born", "1952-03-01"),
        ]);
        // name: Ada Okafor _   title: Minister of Energy _ ... 70 wide
        let view = FieldView::lay(&fields, 70, Layout::Flow);
        let at: Vec<(usize, usize)> = view.spots.iter().map(|s| (s.line, s.x)).collect();
        assert_eq!(at, [(0, 1), (0, 22), (1, 1), (1, 26)]);
        assert_eq!(view.height(), 2);
        // title below name's line: born is nearest nationality's middle.
        assert_eq!(view.beside(0, true), Some(2));
        assert_eq!(view.beside(1, true), Some(3));
        assert_eq!(view.beside(3, false), Some(1));
        assert_eq!(view.beside(3, true), None);
        assert_eq!(view.beside(0, false), None);
    }

    #[test]
    fn a_value_too_long_for_a_line_is_cut_to_it_and_an_empty_one_has_a_cell() {
        let long = "x".repeat(200);
        let fields = vec![
            Item {
                name: "a",
                value: "",
            },
            Item {
                name: "notes",
                value: &long,
            },
        ];
        let view = FieldView::lay(&fields, 40, Layout::Flow);
        assert_eq!(view.spots[0].value, 1);
        assert_eq!(view.spots[1].line, 1);
        assert_eq!(view.spots[1].x + view.spots[1].wide(), 40);
    }

    #[test]
    fn grid_lines_values_up_list_is_one_a_line_and_compact_has_no_names() {
        let fields = vec![
            Item {
                name: "name",
                value: "Ada Okafor",
            },
            Item {
                name: "title",
                value: "Minister",
            },
            Item {
                name: "born",
                value: "1952-03-01",
            },
        ];
        let grid = FieldView::lay(&fields, 60, Layout::Grid);
        let xs: Vec<usize> = grid.spots.iter().map(|spot| spot.x).collect();
        assert_eq!(xs[0], 1);
        assert!(
            grid.spots
                .iter()
                .all(|spot| spot.name == grid.spots[0].name),
            "names line up"
        );
        let list = FieldView::lay(&fields, 60, Layout::List);
        assert_eq!(list.height(), 3);
        assert_eq!(list.beside(0, true), Some(1));
        let compact = FieldView::lay(&fields, 60, Layout::Compact);
        assert!(compact.spots.iter().all(|spot| spot.name == 0));
        assert_eq!(compact.height(), 1);
        assert_eq!(Layout::Compact.next(), Layout::Flow);
        assert_eq!(Layout::named("grid"), Some(Layout::Grid));
    }
}

/// A [`FieldView`] drawn in ctm's theme: each field's name muted, its
/// value in the text's colour, the cursor's field reversed; the view
/// from line `top` down.
#[derive(Debug, Clone, Copy)]
pub struct FieldsView<'a> {
    items: &'a [Item<'a>],
    view: &'a FieldView,
    theme: &'a i3tui_tiles::Theme,
    cursor: Option<usize>,
    top: usize,
}

impl<'a> FieldsView<'a> {
    /// `items` where `view` laid them out, drawn in `theme`.
    #[must_use]
    pub const fn new(
        items: &'a [Item<'a>],
        view: &'a FieldView,
        theme: &'a i3tui_tiles::Theme,
    ) -> Self {
        Self {
            items,
            view,
            theme,
            cursor: None,
            top: 0,
        }
    }

    /// With the field `on` reversed.
    #[must_use]
    pub const fn cursor(mut self, on: Option<usize>) -> Self {
        self.cursor = on;
        self
    }

    /// From line `top` down.
    #[must_use]
    pub const fn top(mut self, top: usize) -> Self {
        self.top = top;
        self
    }
}

impl ratatui::widgets::Widget for FieldsView<'_> {
    fn render(self, area: ratatui::layout::Rect, buf: &mut ratatui::buffer::Buffer) {
        use ratatui::style::{Modifier, Style};
        let height = usize::from(area.height);
        for (at, (item, spot)) in self.items.iter().zip(&self.view.spots).enumerate() {
            if spot.line < self.top || spot.line >= self.top + height {
                continue;
            }
            let Some(x) = u16::try_from(spot.x)
                .ok()
                .map(|x| area.x + x)
                .filter(|x| *x < area.right())
            else {
                continue;
            };
            let y = area.y + u16::try_from(spot.line - self.top).unwrap_or(0);
            let reversed = |style: Style| {
                if self.cursor == Some(at) {
                    style.add_modifier(Modifier::REVERSED)
                } else {
                    style
                }
            };
            let room = usize::from(area.right() - x);
            let mut taken = 0;
            if spot.name > 0 {
                // Within its column: the layout may have narrowed it, and
                // the value is drawn after the column, never over it.
                taken = spot.name.min(room);
                let name = format!("{}: ", crate::text::fit(item.name, taken.saturating_sub(2)));
                buf.set_stringn(x, y, &name, taken, reversed(self.theme.dim()));
            }
            let value_x = x + u16::try_from(taken).unwrap_or(0);
            buf.set_stringn(
                value_x,
                y,
                item.value,
                spot.value.min(room.saturating_sub(taken)),
                reversed(Style::default().fg(self.theme.text.colour())),
            );
        }
    }
}

/// A record's fields as a part of a pane (a ctm widget): a cursor on one
/// (`h` `j` `k` `l`, and `$mod+h j k l` as items), `zv` the next layout, the
/// view scrolled to keep the cursor in sight.
pub struct FieldList<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    fields: Vec<(String, String)>,
    layout: Layout,
    on: usize,
    top: usize,
    theme: i3tui_tiles::Theme,
    /// The layout as last drawn, its width: what the cursor moves by.
    laid: (usize, FieldView),
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
}

impl<A: i3tui_tiles::App> FieldList<A> {
    /// `fields` (name, value), laid out as `layout`, drawn in `theme`.
    #[must_use]
    pub fn new(fields: Vec<(String, String)>, layout: Layout, theme: i3tui_tiles::Theme) -> Self {
        Self {
            fields,
            layout,
            on: 0,
            top: 0,
            theme,
            laid: (0, FieldView::default()),
            actions: std::rc::Rc::new(Self::actions()),
        }
    }

    /// The field the cursor is on.
    #[must_use]
    pub const fn on(&self) -> usize {
        self.on
    }

    /// Its layout.
    #[must_use]
    pub const fn layout(&self) -> Layout {
        self.layout
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("fields")
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL"))
            .bind(Bind::motion("h", "left", "the field before"), Self::step)
            .bind(Bind::motion("l", "right", "the field after"), Self::step)
            .bind(Bind::motion("j", "down", "the field below"), Self::step)
            .bind(Bind::motion("k", "up", "the field above"), Self::step)
            .bind(
                Bind::act("zv", "layout", "the next layout"),
                Self::next_layout,
            )
    }

    /// `h` `l`: the field before, after; `j` `k`: the one below, above.
    fn step(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let direction = match act.action.as_str() {
            "left" => i3tui_tiles::Direction::Left,
            "right" => i3tui_tiles::Direction::Right,
            "down" => i3tui_tiles::Direction::Down,
            _ => i3tui_tiles::Direction::Up,
        };
        self.go(direction);
        i3tui_tiles::Outcome::Handled
    }

    /// `zv`: the next layout.
    fn next_layout(
        &mut self,
        _act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        self.layout = self.layout.next();
        pane.say(format!("fields: {}", self.layout.name()));
        i3tui_tiles::Outcome::Handled
    }

    /// The cursor to the field that way: whether there was one.
    fn go(&mut self, direction: i3tui_tiles::Direction) -> bool {
        let last = self.fields.len().saturating_sub(1);
        let next = match direction {
            i3tui_tiles::Direction::Left => self.on.checked_sub(1),
            i3tui_tiles::Direction::Right => Some(self.on + 1).filter(|next| *next <= last),
            i3tui_tiles::Direction::Up | i3tui_tiles::Direction::Down => self
                .laid
                .1
                .beside(self.on, direction == i3tui_tiles::Direction::Down),
        };
        next.is_some_and(|next| {
            self.on = next;
            true
        })
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for FieldList<A> {
    fn render(
        &mut self,
        area: ratatui::layout::Rect,
        buf: &mut ratatui::buffer::Buffer,
        view: &i3tui_tiles::PaneView<'_>,
    ) {
        let items: Vec<Item<'_>> = self
            .fields
            .iter()
            .map(|(name, value)| Item { name, value })
            .collect();
        let width = usize::from(area.width);
        let laid = FieldView::lay(&items, width, self.layout);
        // The cursor's line in sight.
        let height = usize::from(area.height).max(1);
        let line = laid.spots.get(self.on).map_or(0, |spot| spot.line);
        if line < self.top {
            self.top = line;
        } else if line >= self.top + height {
            self.top = line + 1 - height;
        }
        ratatui::widgets::Widget::render(
            FieldsView::new(&items, &laid, &self.theme)
                .cursor(view.focused.then_some(self.on))
                .top(self.top),
            area,
            buf,
        );
        self.laid = (width, laid);
    }

    fn keymaps(&self) -> i3tui_tiles::Keymaps {
        self.actions.keymaps()
    }

    fn act(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let actions = std::rc::Rc::clone(&self.actions);
        actions.run(self, act, pane)
    }

    fn has_items(&self) -> bool {
        !self.fields.is_empty()
    }

    fn focus_item(&mut self, direction: i3tui_tiles::Direction) -> bool {
        self.go(direction)
    }

    fn enter_items(&mut self, from: i3tui_tiles::Direction) {
        self.on = match from {
            i3tui_tiles::Direction::Left | i3tui_tiles::Direction::Up => 0,
            i3tui_tiles::Direction::Right | i3tui_tiles::Direction::Down => {
                self.fields.len().saturating_sub(1)
            }
        };
    }

    fn item_name(&self) -> Option<String> {
        self.fields.get(self.on).map(|(name, _)| name.clone())
    }

    fn status(&self) -> Option<String> {
        Some(format!(
            "{} fields · {}",
            self.fields.len(),
            self.layout.name()
        ))
    }
}
