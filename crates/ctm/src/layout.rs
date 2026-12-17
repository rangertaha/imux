//! Where everything goes on the screen: the tree laid out in cells.
//!
//! The screen is the bar (one line), the tiling, and the command line
//! (one line). A split shares its area among its children by their
//! weights; a tabbed container gives its first line to its tabs and the
//! rest to the child that has its focus; a stacking one gives a line to
//! each child's title. A floating pane takes its hundredths of the
//! tiling.
//!
//! Every pane gets at least its minimum ([`Mins`]: its component's
//! inside, and its border): a split's parts are raised to theirs, taken
//! from siblings with room to spare. A tiling too small for every
//! minimum shows the focused pane alone ([`Placement::too_small`]).
//!
//! Compacting (`compact on`, the default): a pane too small to use
//! ([`COMPACT_W`] by [`COMPACT_H`]) is drawn compact ([`Frame::Compact`]),
//! its name and description, no lines; the part of a split that holds
//! the focus opens to [`OPEN_W`] by [`OPEN_H`] at least, as far as its
//! siblings' minimums leave room.

use ratatui::layout::Rect;

use crate::config::BarPosition;
use crate::tree::{Axis, Float, Kind, Layout, NodeId, PaneId, Tree};

/// The parts of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Screen {
    /// The bar: the workspaces and the menu.
    pub(crate) bar: Rect,
    /// The tiling, with the floating layer over it.
    pub(crate) tiling: Rect,
    /// The command line: the `:` input, the messages. A row of its own
    /// under the screen's status line when there is one; else the
    /// tiling's last row, drawn over it only while in use (typed in, a
    /// message, keys pending).
    pub(crate) line: Rect,
    /// The screen's status line (`statusbars screen`), right above the
    /// command line; empty when panes have their own, or the screen is
    /// too short.
    pub(crate) status: Rect,
}

impl Screen {
    /// The whole screen: the bar, the tiling, the status line and the
    /// command line.
    pub(crate) fn whole(&self) -> Rect {
        self.bar
            .union(self.tiling)
            .union(self.line)
            .union(self.status)
    }

    /// The fewest rows a screen has for a status line of its own: the
    /// bar, two of the tiling's, the status line and the command line.
    const STATUS_LEAST: u16 = 5;

    /// The parts of `area`: the bar at the top or the foot, as the config
    /// puts it, the tiling in the rest. With a `status` line of the
    /// screen's own, it and the command line under it are the two rows
    /// below the tiling (above a bar at the foot); without, the command
    /// line is over the tiling's last row.
    pub(crate) fn of(area: Rect, bar: BarPosition, status: bool) -> Self {
        let row = |y: u16, height: u16| Rect::new(area.x, y, area.width, height.min(area.height));
        let last = area.y + area.height.saturating_sub(1);
        let middle = area.height.saturating_sub(1);
        let (bar, rest) = match bar {
            BarPosition::Top => (row(area.y, 1), row(area.y + 1, middle)),
            BarPosition::Bottom => (row(last, 1), row(area.y, middle)),
        };
        if status && area.height >= Self::STATUS_LEAST {
            let tiling = Rect {
                height: rest.height - 2,
                ..rest
            };
            let below = tiling.y + tiling.height;
            return Self {
                bar,
                tiling,
                status: row(below, 1),
                line: row(below + 1, 1),
            };
        }
        let line = (rest.y + rest.height).saturating_sub(1).max(area.y);
        Self {
            bar,
            tiling: rest,
            line: row(line, 1),
            status: Rect::new(area.x, line, area.width, 0),
        }
    }
}

/// A pane on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Placed {
    /// The pane.
    pub(crate) pane: PaneId,
    /// Its area, border and all.
    pub(crate) area: Rect,
    /// How it is framed.
    pub(crate) frame: Frame,
    /// Whether it is in the focused container.
    pub(crate) scoped: bool,
    /// Whether it floats.
    pub(crate) floating: bool,
}

/// How a pane on the screen is framed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Frame {
    /// Its lines, with its number and name in the top one.
    Titled,
    /// Its lines, no title: directly under tabs or a stack, where its tab
    /// is its title.
    Untitled,
    /// No lines, no title: the pane shown fullscreen, the whole tiling
    /// its own.
    Bare,
    /// Too small to use (`compact on`): drawn compact, its name and its
    /// description, no lines; its program not drawn, kept at its size.
    Compact,
}

/// Narrower than this, border and all, a pane is drawn compact.
pub(crate) const COMPACT_W: u16 = 16;

/// Shorter than this, border and all, a pane is drawn compact.
pub(crate) const COMPACT_H: u16 = 4;

/// The least a pane that can be compact takes, border and all: a tile's
/// row, its name's first letters and its square.
pub(crate) const TILE_LEAST: (u16, u16) = (4, 1);

/// The part of a split that holds the focus opens to this width at
/// least, compacting on.
pub(crate) const OPEN_W: u16 = 24;

/// The part of a split that holds the focus opens to this height at
/// least, compacting on.
pub(crate) const OPEN_H: u16 = 6;

/// The tabs of a tabbed container, or the titles of a stacking one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tabs {
    /// The container.
    pub(crate) node: NodeId,
    /// One line for tabs; a line a child for a stack.
    pub(crate) area: Rect,
    /// Tabs side by side, or titles one above another.
    pub(crate) axis: Axis,
    /// Tabs in a column at the left (`tabbed v`): one row each, the
    /// column on the tab band's colour.
    pub(crate) column: bool,
    /// Titles of a deck of cards: each drawn as a card's top edge.
    pub(crate) cards: bool,
    /// Each child's panes, to name it by, and whether it is the one
    /// shown.
    pub(crate) children: Vec<(Vec<PaneId>, bool)>,
    /// Each child, in the same order: what a click on its tab shows.
    pub(crate) nodes: Vec<NodeId>,
    /// Whether the container is, or is in, the focused container.
    pub(crate) scoped: bool,
}

/// A carousel's card behind the open one: a child not shown live, drawn
/// as a card (its name, its last lines), smaller and fainter the farther
/// it is; a click turns the carousel to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Behind {
    /// The child.
    pub(crate) node: NodeId,
    /// Its first pane: what the card shows.
    pub(crate) pane: Option<PaneId>,
    /// The card, most of it under the open one.
    pub(crate) area: Rect,
}

/// A workspace laid out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Placement {
    /// The panes shown, the floating ones last: the order to draw in.
    pub(crate) panes: Vec<Placed>,
    /// The tab rows and title stacks shown.
    pub(crate) tabs: Vec<Tabs>,
    /// A carousel's cards behind its open one, the farthest first.
    pub(crate) behind: Vec<Behind>,
    /// Exploded (`explode`), each container's outline under the
    /// workspace, the outer first: the container and its outline.
    pub(crate) groups: Vec<(NodeId, Rect)>,
    /// Whether the tiling was too small for every pane's minimum, and
    /// the focused pane is shown alone.
    pub(crate) too_small: bool,
}

/// What the layout asks of each pane: its least inside, and whether it
/// takes no more than that.
pub(crate) trait Sizes {
    /// Pane `pane`'s minimum inside, width by height: its component's.
    fn least(&self, pane: PaneId) -> (u16, u16);

    /// Whether pane `pane` takes its own height in a split one above
    /// another, the rest going to its siblings.
    fn fits(&self, _pane: PaneId) -> bool {
        false
    }

    /// The inside height a fitting pane `pane` takes when there is room;
    /// none, its minimum.
    fn wanted(&self, _pane: PaneId) -> Option<u16> {
        None
    }

    /// How many cells pane `pane`'s name takes on a tab.
    fn caption_width(&self, _pane: PaneId) -> u16 {
        8
    }

    /// Whether the tree is drawn exploded (`explode`): each container
    /// under the workspace outlined, its children a cell inside it, each
    /// pane boxed on all four sides.
    fn exploded(&self) -> bool {
        false
    }

    /// Whether pane `pane`, given `area`, is drawn compact.
    fn compacted(&self, _pane: PaneId, _area: Rect) -> bool {
        false
    }

    /// Whether pane `pane` is one a part of a split holding it opens up
    /// for (the focused tiled pane, compacting on).
    fn opens(&self, _pane: PaneId) -> bool {
        false
    }

    /// Whether pane `pane` can be drawn compact, so takes as little as
    /// [`TILE_LEAST`]: compacting on, and not the pane that opens.
    fn can_compact(&self, _pane: PaneId) -> bool {
        false
    }
}

/// An exploded container's outline and the gap inside it, each side.
pub(crate) const EXPLODED: u16 = 2;

/// The widest a column of tabs is.
pub(crate) const TAB_COLUMN_MAX: u16 = 20;

/// The width of container `con`'s column of tabs: its longest name with
/// a cell each side (and the lock's mark), at most [`TAB_COLUMN_MAX`].
fn tab_column(tree: &Tree, con: &crate::tree::Container, mins: Mins<'_>) -> u16 {
    con.children
        .iter()
        .filter_map(|child| tree.panes_under(*child).first().copied())
        .map(|pane| {
            let lock = if tree.pane_locked(pane) { 2 } else { 0 };
            mins.caption_width(pane).saturating_add(2 + lock)
        })
        .max()
        .unwrap_or(0)
        .clamp(4, TAB_COLUMN_MAX)
}

/// A plain minimum, no pane fitting.
impl<F: Fn(PaneId) -> (u16, u16)> Sizes for F {
    fn least(&self, pane: PaneId) -> (u16, u16) {
        self(pane)
    }
}

/// Each pane's minimum inside and fit.
pub(crate) type Mins<'a> = &'a dyn Sizes;

/// Whether node `id` is a pane that fits its height.
fn fitted(tree: &Tree, id: NodeId, mins: Mins<'_>) -> bool {
    matches!(tree.node(id).map(|found| &found.kind), Some(Kind::Pane(pane)) if mins.fits(*pane))
}

/// A split's weights: in one above another, a fitting pane's none (it
/// is raised to its minimum, the rest shared by the others).
fn weights_of(tree: &Tree, children: &[NodeId], axis: Axis, mins: Mins<'_>) -> Vec<f32> {
    let fitting =
        axis == Axis::Vertical && children.iter().any(|child| !fitted(tree, *child, mins));
    children
        .iter()
        .map(|child| {
            if fitting && fitted(tree, *child, mins) {
                0.0
            } else {
                tree.node(*child).map_or(1.0, |found| found.weight)
            }
        })
        .collect()
}

/// Each fitting pane of `children` (one above another, in `length`
/// lines) raised from its minimum toward the height it wants, as far as
/// the others' minimums leave room: it takes what it holds when it can,
/// and scrolls when it cannot.
fn grown(tree: &Tree, children: &[NodeId], least: &mut [u16], length: u16, mins: Mins<'_>) {
    let fitting: Vec<bool> = children
        .iter()
        .map(|child| fitted(tree, *child, mins))
        .collect();
    if fitting.iter().all(|fits| *fits) {
        return;
    }
    let taken: u16 = least
        .iter()
        .fold(0u16, |sum, height| sum.saturating_add(*height));
    let mut room = length.saturating_sub(taken);
    for ((child, fits), height) in children.iter().zip(&fitting).zip(least.iter_mut()) {
        let wanted = match tree.node(*child).map(|found| &found.kind) {
            Some(Kind::Pane(pane)) if *fits => mins.wanted(*pane),
            _ => None,
        };
        let Some(wanted) = wanted.map(|inside| inside.saturating_add(BORDER)) else {
            continue;
        };
        let more = wanted.saturating_sub(*height).min(room);
        *height += more;
        room -= more;
    }
}

/// The part of `children` that holds the pane that opens (compacting
/// on) raised to [`OPEN_W`] or [`OPEN_H`] along `axis`, as far as the
/// others' least leave room in `area`.
fn opened(
    tree: &Tree,
    children: &[NodeId],
    least: &mut [u16],
    area: Rect,
    axis: Axis,
    mins: Mins<'_>,
) {
    let Some(at) = children.iter().position(|child| {
        tree.panes_under(*child)
            .into_iter()
            .any(|pane| mins.opens(pane))
    }) else {
        return;
    };
    let (length, open) = match axis {
        Axis::Horizontal => (area.width, OPEN_W),
        Axis::Vertical => (area.height, OPEN_H),
    };
    let others: u16 = least
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != at)
        .fold(0u16, |sum, (_, cells)| sum.saturating_add(*cells));
    let room = length.saturating_sub(others);
    least[at] = least[at].max(open.min(room));
}

/// A pane's border, each way: a top line and a right line alone.
pub(crate) const BORDER: u16 = 1;

/// The smallest node `id` can be, width by height: a pane its inside
/// and its border; a split its children's along its axis, the largest
/// across it; tabs or a stack their largest child and their lines.
pub(crate) fn min_of(tree: &Tree, id: NodeId, mins: Mins<'_>) -> (u16, u16) {
    match tree.node(id).map(|found| &found.kind) {
        Some(Kind::Pane(pane)) => {
            let (w, h) = mins.least(*pane);
            // Boxed when exploded: a line each side, not two.
            let border = if mins.exploded() { 2 * BORDER } else { BORDER };
            let (w, h) = (w.saturating_add(border), h.saturating_add(border));
            // One that can be compact takes as little as a tile.
            if mins.can_compact(*pane) {
                (w.min(TILE_LEAST.0), h.min(TILE_LEAST.1))
            } else {
                (w, h)
            }
        }
        Some(Kind::Container(_)) if mins.exploded() && tree.place(id).is_some() => {
            let (w, h) = min_inside(tree, id, mins);
            (
                w.saturating_add(2 * EXPLODED),
                h.saturating_add(2 * EXPLODED),
            )
        }
        Some(Kind::Container(_)) => min_inside(tree, id, mins),
        None => (0, 0),
    }
}

/// The smallest container `id`'s inside can be: its children's.
fn min_inside(tree: &Tree, id: NodeId, mins: Mins<'_>) -> (u16, u16) {
    match tree.node(id).map(|found| &found.kind) {
        Some(Kind::Container(con)) => {
            let children: Vec<(u16, u16)> = con
                .children
                .iter()
                .map(|child| min_of(tree, *child, mins))
                .collect();
            let widest = children.iter().map(|(w, _)| *w).max().unwrap_or(0);
            let tallest = children.iter().map(|(_, h)| *h).max().unwrap_or(0);
            let sum = |of: fn(&(u16, u16)) -> u16| {
                children.iter().map(of).fold(0u16, u16::saturating_add)
            };
            match con.layout {
                Layout::SplitH => (sum(|(w, _)| *w), tallest),
                Layout::SplitV => (widest, sum(|(_, h)| *h)),
                Layout::TabbedH | Layout::TabbedB => (widest, tallest.saturating_add(1)),
                Layout::TabbedV | Layout::TabbedR => {
                    (widest.saturating_add(tab_column(tree, con, mins)), tallest)
                }
                Layout::Stacking => (
                    widest,
                    tallest.saturating_add(u16::try_from(children.len()).unwrap_or(u16::MAX)),
                ),
                // The open card, three fifths of it at most: its cards
                // behind at the sides. Rounded up, so three fifths of it
                // ([`carousel_front`]) is never a cell short of the card.
                Layout::Carousel => (
                    u16::try_from((u32::from(widest) * 5).div_ceil(3)).unwrap_or(u16::MAX),
                    tallest,
                ),
                // The open card's own top line is its title.
                Layout::Cards => (
                    widest,
                    tallest.saturating_add(
                        u16::try_from(children.len().saturating_sub(1)).unwrap_or(u16::MAX),
                    ),
                ),
            }
        }
        _ => (0, 0),
    }
}

/// How far the weights of workspace `n`'s splits leave its parts short
/// of their minimums in `area`, before any part is raised to one: the
/// cells short, summed; none when every part fits. A resize is refused
/// when it leaves them shorter than they were.
pub(crate) fn weights_short(tree: &Tree, n: u16, area: Rect, mins: Mins<'_>) -> u32 {
    tree.workspace(n)
        .filter(|ws| ws.fullscreen.is_none())
        .map_or(0, |ws| node_short(tree, ws.root, area, mins))
}

fn node_short(tree: &Tree, id: NodeId, area: Rect, mins: Mins<'_>) -> u32 {
    let Some(Kind::Container(con)) = tree.node(id).map(|found| &found.kind) else {
        return 0;
    };
    if !con.layout.is_split() {
        let rows = match con.layout {
            Layout::Stacking => u16::try_from(con.children.len()).unwrap_or(u16::MAX),
            Layout::Cards => {
                u16::try_from(con.children.len().saturating_sub(1)).unwrap_or(u16::MAX)
            }
            Layout::TabbedV | Layout::TabbedR | Layout::Carousel => 0,
            _ => 1,
        };
        let column = match con.layout {
            Layout::TabbedV | Layout::TabbedR => tab_column(tree, con, mins),
            Layout::Carousel => area.width - carousel_front(area.width),
            _ => 0,
        };
        let body = Rect::new(
            area.x,
            area.y,
            area.width.saturating_sub(column),
            area.height.saturating_sub(rows),
        );
        return con
            .children
            .iter()
            .map(|child| node_short(tree, *child, body, mins))
            .sum();
    }
    let axis = con.layout.axis();
    let weights = weights_of(tree, &con.children, axis, mins);
    let length = if axis == Axis::Horizontal {
        area.width
    } else {
        area.height
    };
    con.children
        .iter()
        .zip(sizes(length, &weights))
        .map(|(child, size)| {
            let (w, h) = min_of(tree, *child, mins);
            let least = if axis == Axis::Horizontal { w } else { h };
            let part = if axis == Axis::Horizontal {
                Rect::new(area.x, area.y, size, area.height)
            } else {
                Rect::new(area.x, area.y, area.width, size)
            };
            // A fitting pane is raised to its minimum: it is never short.
            let short = if fitted(tree, *child, mins) {
                0
            } else {
                u32::from(least.saturating_sub(size))
            };
            short + node_short(tree, *child, part, mins)
        })
        .sum()
}

/// Lays workspace `n` of `tree` out in `area`, each pane at least its
/// minimum (`mins`).
pub(crate) fn place(tree: &Tree, n: u16, area: Rect, mins: Mins<'_>) -> Placement {
    let _span = crate::trace::span("ctm.place");
    let mut out = Placement::default();
    let Some(ws) = tree.workspace(n) else {
        return out;
    };
    let (need_w, need_h) = min_of(tree, ws.root, mins);
    let alone = ws.fullscreen.or_else(|| {
        // Too small for every minimum: the tiling's focused pane alone
        // (a floating pane may have the focus: the tiling still has one).
        (need_w > area.width || need_h > area.height)
            .then(|| tree.focused_tiled(n))
            .flatten()
    });
    out.too_small = ws.fullscreen.is_none() && alone.is_some();
    if let Some(pane) = alone {
        out.panes.push(Placed {
            pane,
            area,
            frame: if ws.fullscreen == Some(pane) {
                Frame::Bare
            } else {
                Frame::Titled
            },
            scoped: false,
            floating: false,
        });
        // Over a pane shown alone (fullscreen, or the tiling too small),
        // the floating pane with the focus: the focus is always on what
        // can be seen.
        if let Some(float) = ws
            .float_focus
            .and_then(|pane| ws.floating.iter().find(|float| float.pane == pane))
            .filter(|float| Some(float.pane) != ws.fullscreen)
        {
            out.panes.push(Placed {
                pane: float.pane,
                area: float_area(float, area),
                frame: Frame::Titled,
                scoped: false,
                floating: true,
            });
        }
        return out;
    }
    let scope = if n == tree.current() {
        tree.scoped_container()
    } else {
        None
    };
    node(tree, ws.root, area, true, false, scope, mins, &mut out);
    for float in &ws.floating {
        out.panes.push(Placed {
            pane: float.pane,
            area: float_area(float, area),
            frame: Frame::Titled,
            scoped: false,
            floating: true,
        });
    }
    out
}

/// `mins`, but exploded: what a preview of a node lays its subtree out
/// with, whether the screen is exploded or not.
struct Exploded<'a>(Mins<'a>);

impl Sizes for Exploded<'_> {
    fn least(&self, pane: PaneId) -> (u16, u16) {
        self.0.least(pane)
    }

    fn caption_width(&self, pane: PaneId) -> u16 {
        self.0.caption_width(pane)
    }

    fn exploded(&self) -> bool {
        true
    }
}

/// Node `id` and what is under it laid out in `area`, exploded: each
/// container outlined with a gap inside (`id` too, unless a workspace's
/// root), each pane boxed. The map's preview of the node on.
pub(crate) fn place_subtree(tree: &Tree, id: NodeId, area: Rect, mins: Mins<'_>) -> Placement {
    let mut out = Placement::default();
    node(tree, id, area, true, false, None, &Exploded(mins), &mut out);
    out
}

/// The area of floating pane `float` over `tiling`.
fn float_area(float: &Float, tiling: Rect) -> Rect {
    let part = |whole: u16, hundredths: u16| -> u16 {
        u16::try_from(u32::from(whole) * u32::from(hundredths) / 100).unwrap_or(whole)
    };
    Rect::new(
        tiling.x.saturating_add(part(tiling.width, float.x)),
        tiling.y.saturating_add(part(tiling.height, float.y)),
        part(tiling.width, float.w).max(1),
        part(tiling.height, float.h).max(1),
    )
    .intersection(tiling)
}

/// Exploded (`explode`), a container under the workspace is outlined
/// (put in `out`) and its children go a gap inside the outline: the area
/// left them, none when none is. Else `area` as it is.
fn exploded_inside(
    tree: &Tree,
    id: NodeId,
    area: Rect,
    mins: Mins<'_>,
    out: &mut Placement,
) -> Option<Rect> {
    let container = matches!(
        tree.node(id).map(|found| &found.kind),
        Some(Kind::Container(_))
    );
    if !(mins.exploded() && container && tree.place(id).is_some()) {
        return Some(area);
    }
    out.groups.push((id, area));
    let inside = Rect::new(
        area.x.saturating_add(EXPLODED),
        area.y.saturating_add(EXPLODED),
        area.width.saturating_sub(2 * EXPLODED),
        area.height.saturating_sub(2 * EXPLODED),
    );
    (!inside.is_empty()).then_some(inside)
}

#[expect(clippy::too_many_arguments, reason = "one recursive walk's state")]
fn node(
    tree: &Tree,
    id: NodeId,
    area: Rect,
    titled: bool,
    scoped: bool,
    scope: Option<NodeId>,
    mins: Mins<'_>,
    out: &mut Placement,
) {
    if area.is_empty() {
        return;
    }
    let scoped = scoped || scope == Some(id);
    let Some(area) = exploded_inside(tree, id, area, mins, out) else {
        return;
    };
    let con = match tree.node(id).map(|found| &found.kind) {
        Some(Kind::Pane(pane)) => {
            out.panes.push(Placed {
                pane: *pane,
                area,
                frame: if mins.compacted(*pane, area) {
                    Frame::Compact
                } else if titled {
                    Frame::Titled
                } else {
                    Frame::Untitled
                },
                scoped,
                floating: false,
            });
            return;
        }
        Some(Kind::Container(con)) => con,
        None => return,
    };
    if con.layout.is_split() {
        let axis = con.layout.axis();
        let weights = weights_of(tree, &con.children, axis, mins);
        let mut least: Vec<u16> = con
            .children
            .iter()
            .map(|child| {
                let (w, h) = min_of(tree, *child, mins);
                if axis == Axis::Horizontal { w } else { h }
            })
            .collect();
        if axis == Axis::Vertical {
            grown(tree, &con.children, &mut least, area.height, mins);
        }
        opened(tree, &con.children, &mut least, area, axis, mins);
        for (child, part) in con.children.iter().zip(share(area, axis, &weights, &least)) {
            node(tree, *child, part, true, scoped, scope, mins, out);
        }
        return;
    }
    let active = con.focus.min(con.children.len().saturating_sub(1));
    let children: Vec<(Vec<PaneId>, bool)> = con
        .children
        .iter()
        .enumerate()
        .map(|(index, child)| (tree.panes_under(*child), index == active))
        .collect();
    // Tabs in a column: the column at the left (or right), the shown
    // child beside.
    if matches!(con.layout, Layout::TabbedV | Layout::TabbedR) {
        tabs_beside(tree, id, con, area, children, scoped, scope, mins, out);
        return;
    }
    if con.layout == Layout::Cards {
        cards(tree, id, con, area, &children, scoped, scope, mins, out);
        return;
    }
    if con.layout == Layout::Carousel {
        carousel(tree, id, con, area, &children, scoped, scope, mins, out);
        return;
    }
    let rows = match con.layout {
        Layout::Stacking => u16::try_from(con.children.len()).unwrap_or(u16::MAX),
        _ => 1,
    }
    .min(area.height.saturating_sub(1));
    // Tabs at the bottom: their line under the shown child.
    let bottom = con.layout == Layout::TabbedB;
    let tabs_y = if bottom {
        area.y + area.height - rows
    } else {
        area.y
    };
    out.tabs.push(Tabs {
        node: id,
        area: Rect::new(area.x, tabs_y, area.width, rows),
        axis: con.layout.axis(),
        column: false,
        cards: false,
        children,
        nodes: con.children.clone(),
        scoped,
    });
    let body_y = if bottom { area.y } else { area.y + rows };
    let body = Rect::new(area.x, body_y, area.width, area.height - rows);
    if let Some(child) = con.children.get(active) {
        node(tree, *child, body, false, scoped, scope, mins, out);
    }
}

/// Lays out tabs in a column, at the left (`tabbed left`) or the right
/// (`tabbed right`), the shown child (`active`) beside it.
#[expect(clippy::too_many_arguments, reason = "one recursive walk's state")]
fn tabs_beside(
    tree: &Tree,
    id: NodeId,
    con: &ctm_core::tree::Container,
    area: Rect,
    children: Vec<(Vec<PaneId>, bool)>,
    scoped: bool,
    scope: Option<NodeId>,
    mins: Mins<'_>,
    out: &mut Placement,
) {
    let active = children.iter().position(|(_, shown)| *shown).unwrap_or(0);
    let column = tab_column(tree, con, mins).min(area.width / 2);
    let right = con.layout == Layout::TabbedR;
    let column_x = if right {
        area.x + area.width - column
    } else {
        area.x
    };
    out.tabs.push(Tabs {
        node: id,
        area: Rect::new(column_x, area.y, column, area.height),
        axis: Axis::Vertical,
        column: true,
        cards: false,
        children,
        nodes: con.children.clone(),
        scoped,
    });
    let body_x = if right { area.x } else { area.x + column };
    let body = Rect::new(body_x, area.y, area.width - column, area.height);
    if let Some(child) = con.children.get(active) {
        node(tree, *child, body, false, scoped, scope, mins, out);
    }
}

/// Lays out a deck of cards: the open child's (`active`) area between
/// the titles of the children before it, above, and after it, below,
/// each a line, in order. Where the titles leave the open card too
/// little room, those farthest from it go first.
#[expect(clippy::too_many_arguments, reason = "one recursive walk's state")]
fn cards(
    tree: &Tree,
    id: NodeId,
    con: &ctm_core::tree::Container,
    area: Rect,
    children: &[(Vec<PaneId>, bool)],
    scoped: bool,
    scope: Option<NodeId>,
    mins: Mins<'_>,
    out: &mut Placement,
) {
    let active = children.iter().position(|(_, shown)| *shown).unwrap_or(0);
    let count = children.len();
    // Room for the titles: what the open card leaves of its two lines.
    let room = usize::from(area.height.saturating_sub(2));
    let wanted_above = active;
    let wanted_below = count.saturating_sub(active + 1);
    // Each side keeps its nearest titles; neither is starved for the other.
    let below_least = wanted_below.min(room / 2);
    let above = wanted_above.min(room - below_least);
    let below = wanted_below.min(room - above);
    let above_rows = u16::try_from(above).unwrap_or(0);
    let below_rows = u16::try_from(below).unwrap_or(0);
    let deck = |range: std::ops::Range<usize>, y: u16, rows: u16| Tabs {
        node: id,
        area: Rect::new(area.x, y, area.width, rows),
        axis: Axis::Vertical,
        column: false,
        cards: true,
        children: children[range.clone()].to_vec(),
        nodes: con.children[range].to_vec(),
        scoped,
    };
    if above > 0 {
        out.tabs
            .push(deck(active - above..active, area.y, above_rows));
    }
    if below > 0 {
        let y = area.y + area.height - below_rows;
        out.tabs
            .push(deck(active + 1..active + 1 + below, y, below_rows));
    }
    let body = Rect::new(
        area.x,
        area.y + above_rows,
        area.width,
        area.height - above_rows - below_rows,
    );
    if let Some(child) = con.children.get(active) {
        // Titled: the open card's top line names it, as a card's would.
        node(tree, *child, body, true, scoped, scope, mins, out);
    }
}

/// How many cards a carousel shows behind the open one, at each side.
const CAROUSEL_BEHIND: u16 = 2;

/// The width of a carousel's open card in `width`: three fifths, at
/// least 30 cells (or all there is).
fn carousel_front(width: u16) -> u16 {
    let three_fifths = u16::try_from(u32::from(width) * 3 / 5).unwrap_or(u16::MAX);
    three_fifths.max(width.min(30)).min(width)
}

/// Lays out a carousel: the open child (`active`) live in the middle,
/// three fifths of the width and the whole height; the two before it
/// and the two after as cards behind it at its left and right, each a
/// step farther out and a row shorter at each end the farther it is.
#[expect(clippy::too_many_arguments, reason = "one recursive walk's state")]
fn carousel(
    tree: &Tree,
    _id: NodeId,
    con: &ctm_core::tree::Container,
    area: Rect,
    children: &[(Vec<PaneId>, bool)],
    scoped: bool,
    scope: Option<NodeId>,
    mins: Mins<'_>,
    out: &mut Placement,
) {
    let active = children.iter().position(|(_, shown)| *shown).unwrap_or(0);
    let count = children.len();
    let Some(open) = con.children.get(active) else {
        return;
    };
    if count < 2 {
        node(tree, *open, area, true, scoped, scope, mins, out);
        return;
    }
    let width = carousel_front(area.width);
    let x = area.x + (area.width - width) / 2;
    let step = ((area.width - width) / 2 / (CAROUSEL_BEHIND + 1)).max(1);
    for depth in (1..=CAROUSEL_BEHIND).rev() {
        let height = area
            .height
            .saturating_sub(2 * depth)
            .max(area.height.min(3));
        let top = area.y + (area.height - height) / 2;
        let at = |index: usize, card_x: u16| Behind {
            node: con.children[index],
            pane: children[index].0.first().copied(),
            area: Rect::new(card_x, top, width, height).intersection(area),
        };
        let depth_at = usize::from(depth);
        if active >= depth_at {
            out.behind.push(at(
                active - depth_at,
                x.saturating_sub(step * depth).max(area.x),
            ));
        }
        if active + depth_at < count {
            let card_x = (x + step * depth).min(area.x + area.width - width);
            out.behind.push(at(active + depth_at, card_x));
        }
    }
    let front = Rect::new(x, area.y, width, area.height);
    node(tree, *open, front, true, scoped, scope, mins, out);
}

/// The lengths `length` shared by `weights`: each part ends where its
/// running share of the weights ends, rounded, so rounding never piles up
/// on one part (equal weights differ by at most a cell, and no part is
/// squeezed out while another has more than its share); the last part
/// ends at the end.
fn sizes(length: u16, weights: &[f32]) -> Vec<u16> {
    let total: f32 = weights.iter().sum();
    let mut sizes = Vec::with_capacity(weights.len());
    let mut used = 0u16;
    let mut running = 0.0_f32;
    for (index, weight) in weights.iter().enumerate() {
        running += weight;
        let end = if index + 1 == weights.len() {
            length
        } else {
            cells_of(f32::from(length) * running / total.max(f32::EPSILON)).clamp(used, length)
        };
        sizes.push(end - used);
        used = end;
    }
    sizes
}

/// `sizes` with each raised to its `least`, the cells taken one at a time
/// from the part with the most to spare; when there is not room for
/// every least, as they were.
fn raised(mut sizes: Vec<u16>, least: &[u16]) -> Vec<u16> {
    let need: u32 = least.iter().map(|least| u32::from(*least)).sum();
    let have: u32 = sizes.iter().map(|size| u32::from(*size)).sum();
    if need > have {
        return sizes;
    }
    for at in 0..sizes.len() {
        while sizes[at] < least[at] {
            let spare = (0..sizes.len())
                .filter(|other| sizes[*other] > least[*other])
                .max_by_key(|other| (sizes[*other] - least[*other], std::cmp::Reverse(*other)));
            let Some(spare) = spare else {
                return sizes;
            };
            sizes[spare] -= 1;
            sizes[at] += 1;
        }
    }
    sizes
}

/// `area` shared along `axis` by `weights`, each part at least its
/// `least` cells along it.
fn share(area: Rect, axis: Axis, weights: &[f32], least: &[u16]) -> Vec<Rect> {
    let length = match axis {
        Axis::Horizontal => area.width,
        Axis::Vertical => area.height,
    };
    let mut parts = Vec::with_capacity(weights.len());
    let mut used = 0u16;
    for size in raised(sizes(length, weights), least) {
        parts.push(match axis {
            Axis::Horizontal => Rect::new(area.x + used, area.y, size, area.height),
            Axis::Vertical => Rect::new(area.x, area.y + used, area.width, size),
        });
        used += size;
    }
    parts
}

/// A share of cells, rounded to whole ones.
fn cells_of(share: f32) -> u16 {
    // A share is between nothing and the screen's length: it fits.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let whole = share.round().clamp(0.0, f32::from(u16::MAX)) as u16;
    whole
}

/// A floating pane's place in `area` (the whole screen): four fifths of
/// it, centred, at most 120 columns wide and never less than what fits.
pub(crate) fn floating(area: Rect) -> Rect {
    let four_fifths = |whole: u16| u16::try_from(u32::from(whole) * 4 / 5).unwrap_or(whole);
    let width = four_fifths(area.width)
        .max(area.width.min(60))
        .min(120)
        .min(area.width);
    let height = four_fifths(area.height)
        .max(area.height.min(12))
        .min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

/// A box of at most `width` by `height` cells in `area`, centred across
/// and a little below its top: where an overlay goes.
pub(crate) fn overlay(area: Rect, width: u16, height: u16) -> Rect {
    let width = width
        .min(area.width.saturating_sub(2))
        .max(1)
        .min(area.width);
    let height = height
        .min(area.height.saturating_sub(2))
        .max(1)
        .min(area.height);
    let top = area.y + (area.height - height).min(2);
    Rect::new(area.x + (area.width - width) / 2, top, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every pane's inside at least a cell by a line.
    fn one(_: PaneId) -> (u16, u16) {
        (1, 1)
    }
    use crate::tree::{Direction, Layout};

    fn opened(count: usize) -> Tree {
        let mut tree = Tree::new();
        for _ in 0..count {
            let pane = tree.new_pane();
            tree.insert_pane(pane);
        }
        tree
    }

    #[test]
    fn a_carousel_as_wide_as_its_least_gives_its_open_card_all_it_needs() {
        let mut tree = opened(2);
        tree.set_layout(crate::ops::LayoutArg::Set(Layout::Carousel));
        let Some(root) = tree.workspace(tree.current()).map(|ws| ws.root) else {
            panic!("a workspace")
        };
        for widest in 1..=2000u16 {
            // Its inside a cell narrower: with its border, `widest`.
            let least = move |_: PaneId| (widest - BORDER, 1);
            let (need, _) = min_of(&tree, root, &least);
            assert!(carousel_front(need) >= widest, "{widest}: {need}");
        }
    }

    fn areas(placement: &Placement) -> Vec<(u32, Rect)> {
        placement
            .panes
            .iter()
            .map(|placed| (placed.pane.get(), placed.area))
            .collect()
    }

    #[test]
    fn the_screen_is_the_bar_the_tiling_and_the_command_line() {
        let area = Rect::new(0, 0, 80, 24);
        let top = Screen::of(area, BarPosition::Top, false);
        assert_eq!(
            (top.bar.y, top.tiling.y, top.tiling.height, top.line.y),
            (0, 1, 23, 23)
        );
        let bottom = Screen::of(area, BarPosition::Bottom, false);
        assert_eq!(
            (
                bottom.tiling.y,
                bottom.tiling.height,
                bottom.bar.y,
                bottom.line.y
            ),
            (0, 23, 23, 22)
        );
    }

    #[test]
    fn a_status_line_of_the_screen_s_own_is_right_above_the_command_line() {
        let area = Rect::new(0, 0, 80, 24);
        let top = Screen::of(area, BarPosition::Top, true);
        assert_eq!(
            (
                top.bar.y,
                top.tiling.y,
                top.tiling.height,
                top.status.y,
                top.line.y
            ),
            (0, 1, 21, 22, 23)
        );
        let bottom = Screen::of(area, BarPosition::Bottom, true);
        assert_eq!(
            (
                bottom.tiling.y,
                bottom.tiling.height,
                bottom.status.y,
                bottom.line.y,
                bottom.bar.y
            ),
            (0, 21, 21, 22, 23)
        );
        assert_eq!(top.whole(), area);
        // Too short for it: none, the command line over the tiling.
        let short = Screen::of(Rect::new(0, 0, 80, 4), BarPosition::Top, true);
        assert!(short.status.is_empty());
        assert_eq!((short.tiling.height, short.line.y), (3, 3));
    }

    #[test]
    fn a_split_shares_its_area_by_weight_and_leaves_no_cell_over() {
        let mut tree = opened(3);
        let area = Rect::new(0, 1, 80, 22);
        let even = place(&tree, 1, area, &one);
        assert_eq!(
            areas(&even),
            [
                (1, Rect::new(0, 1, 27, 22)),
                (2, Rect::new(27, 1, 26, 22)),
                (3, Rect::new(53, 1, 27, 22))
            ]
        );
        tree.split(Layout::SplitV);
        let pane = tree.new_pane();
        tree.insert_pane(pane);
        let nested = place(&tree, 1, area, &one);
        assert_eq!(
            areas(&nested)[2..],
            [
                (3, Rect::new(53, 1, 27, 11)),
                (4, Rect::new(53, 12, 27, 11))
            ]
        );
        let cells: u32 = nested
            .panes
            .iter()
            .map(|placed| u32::from(placed.area.width) * u32::from(placed.area.height))
            .sum();
        assert_eq!(cells, 80 * 22);
    }

    /// Pane 1 fits at three lines inside; the others take a line.
    struct Fitting;

    impl Sizes for Fitting {
        fn least(&self, pane: PaneId) -> (u16, u16) {
            if pane.get() == 1 { (1, 3) } else { (1, 1) }
        }

        fn fits(&self, pane: PaneId) -> bool {
            pane.get() == 1
        }
    }

    /// Pane 1 fits, wanting ten lines inside, at the least three.
    struct Wanting;

    impl Sizes for Wanting {
        fn least(&self, pane: PaneId) -> (u16, u16) {
            if pane.get() == 1 { (1, 3) } else { (1, 4) }
        }

        fn fits(&self, pane: PaneId) -> bool {
            pane.get() == 1
        }

        fn wanted(&self, pane: PaneId) -> Option<u16> {
            (pane.get() == 1).then_some(10)
        }
    }

    #[test]
    fn a_fitting_pane_takes_what_it_wants_with_room_and_shrinks_without() {
        let mut tree = opened(1);
        tree.split(Layout::SplitV);
        let pane = tree.new_pane();
        tree.insert_pane(pane);
        // Room: its ten lines and its border.
        assert_eq!(
            areas(&place(&tree, 1, Rect::new(0, 1, 80, 22), &Wanting)),
            [(1, Rect::new(0, 1, 80, 11)), (2, Rect::new(0, 12, 80, 11))]
        );
        // Short: what the other's minimum (four and its border) leaves.
        assert_eq!(
            areas(&place(&tree, 1, Rect::new(0, 1, 80, 12), &Wanting)),
            [(1, Rect::new(0, 1, 80, 7)), (2, Rect::new(0, 8, 80, 5))]
        );
    }

    #[test]
    fn a_fitting_pane_takes_its_minimum_height_and_the_rest_go_below() {
        let mut tree = opened(1);
        tree.split(Layout::SplitV);
        let pane = tree.new_pane();
        tree.insert_pane(pane);
        let area = Rect::new(0, 1, 80, 22);
        assert_eq!(
            areas(&place(&tree, 1, area, &Fitting)),
            [(1, Rect::new(0, 1, 80, 4)), (2, Rect::new(0, 5, 80, 18))]
        );
        assert_eq!(weights_short(&tree, 1, area, &Fitting), 0);
        // Side by side, it shares as any pane does.
        let mut tree = opened(2);
        tree.split(Layout::SplitH);
        assert_eq!(
            areas(&place(&tree, 1, area, &Fitting)),
            [(1, Rect::new(0, 1, 40, 22)), (2, Rect::new(40, 1, 40, 22))]
        );
    }

    #[test]
    fn a_fullscreen_pane_is_drawn_bare_and_a_pane_alone_for_room_is_not() {
        let mut tree = opened(2);
        tree.fullscreen_toggle();
        let area = Rect::new(0, 1, 80, 22);
        let placement = place(&tree, 1, area, &one);
        assert_eq!(areas(&placement), [(2, area)]);
        assert_eq!(
            placement.panes[0].frame,
            Frame::Bare,
            "no border, no number"
        );
        tree.fullscreen_toggle();
        // Too small for both: the focused one alone, framed as ever.
        let placement = place(&tree, 1, Rect::new(0, 1, 3, 2), &Fitting);
        assert!(placement.too_small);
        assert_eq!(placement.panes[0].frame, Frame::Titled);
    }

    #[test]
    fn a_focused_float_is_drawn_over_a_pane_alone_for_room() {
        let mut tree = opened(3);
        let _ = tree.toggle_floating();
        let float = tree.focused();
        let placement = place(&tree, 1, Rect::new(0, 1, 3, 2), &Fitting);
        assert!(placement.too_small);
        assert!(
            placement
                .panes
                .iter()
                .any(|placed| placed.floating && Some(placed.pane) == float),
            "the focus is on what can be seen"
        );
    }

    #[test]
    fn tabs_take_a_line_and_show_the_focused_child_without_its_title() {
        let mut tree = opened(3);
        tree.set_layout(crate::ops::LayoutArg::Set(Layout::TabbedH));
        tree.focus_direction(Direction::Left);
        let placement = place(&tree, 1, Rect::new(0, 1, 80, 22), &one);
        assert_eq!(areas(&placement), [(2, Rect::new(0, 2, 80, 21))]);
        assert_eq!(placement.panes[0].frame, Frame::Untitled);
        let tabs = &placement.tabs[0];
        assert_eq!(
            (tabs.area, tabs.axis),
            (Rect::new(0, 1, 80, 1), Axis::Horizontal)
        );
        assert_eq!(
            tabs.children
                .iter()
                .map(|(_, shown)| *shown)
                .collect::<Vec<_>>(),
            [false, true, false]
        );
        tree.set_layout(crate::ops::LayoutArg::Set(Layout::Stacking));
        let stacked = place(&tree, 1, Rect::new(0, 1, 80, 22), &one);
        assert_eq!(
            stacked.tabs[0].area,
            Rect::new(0, 1, 80, 3),
            "a line a child"
        );
        assert_eq!(areas(&stacked), [(2, Rect::new(0, 4, 80, 19))]);
    }

    #[test]
    fn a_floating_pane_is_drawn_last_over_its_hundredths_of_the_tiling() {
        let mut tree = opened(2);
        tree.toggle_floating();
        let placement = place(&tree, 1, Rect::new(0, 1, 100, 50), &one);
        let Some(float) = placement.panes.last() else {
            panic!("the floating pane is placed");
        };
        assert!(float.floating);
        assert_eq!(float.area, Rect::new(22, 8, 56, 31));
    }

    #[test]
    fn fullscreen_shows_one_pane_over_the_whole_tiling() {
        let mut tree = opened(3);
        tree.fullscreen_toggle();
        let area = Rect::new(0, 1, 80, 22);
        assert_eq!(areas(&place(&tree, 1, area, &one)), [(3, area)]);
    }

    #[test]
    fn the_panes_of_the_focused_container_are_marked() {
        let mut tree = opened(2);
        tree.split(Layout::SplitV);
        let pane = tree.new_pane();
        tree.insert_pane(pane);
        tree.focus_parent();
        let placement = place(&tree, 1, Rect::new(0, 1, 80, 22), &one);
        assert_eq!(
            placement
                .panes
                .iter()
                .map(|placed| placed.scoped)
                .collect::<Vec<_>>(),
            [false, true, true]
        );
    }

    #[test]
    fn an_overlay_is_centred_and_fits_a_small_screen() {
        assert_eq!(
            overlay(Rect::new(0, 0, 80, 24), 60, 12),
            Rect::new(10, 2, 60, 12)
        );
        assert_eq!(
            overlay(Rect::new(0, 0, 20, 6), 60, 12),
            Rect::new(1, 2, 18, 4)
        );
    }
}
