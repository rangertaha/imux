//! What a script pane's `render` gives as widgets, as i3tui's
//! [`Node`]s, and the pane that draws them. A script builds the nodes
//! itself (`ui::rows([ui::text("hi")])`, i3tui-script's `ui` module), or
//! writes them as an object, read here ([`node`]):
//!
//! - `"text"`, or `#{ text, tone }`: lines of text;
//! - `#{ rows: [..] }`, `#{ cols: [..] }`: parts one under another, or
//!   side by side;
//! - `#{ box: part, title }`: a part in a box;
//! - `#{ gauge: 42, label, min, max, unit, warn, danger, falling }`;
//! - `#{ progress: 40, label }`, `()` sweeping;
//! - `#{ sparkline: [..], label }`;
//! - `#{ list: [..], selected, id }`;
//! - `#{ table: [[..], ..], headings }`;
//! - `#{ buttons: [..], chosen, id, align }`.
//!
//! Any part may say its `size` in cells. One that does not read is drawn
//! as why, in the danger colour.

use std::cell::RefCell;
use std::rc::Rc;

use i3tui_kernel::{Cx, Element, Sender, component};
use i3tui_script::{Hit, Node, element};
use i3tui_tiles::ComponentPane;
use serde_json::Value;

/// How deep parts may sit in parts: deeper is drawn as why not.
const DEEPEST: usize = 32;

/// `part` as a node.
pub(super) fn node(part: &Value) -> Node {
    node_at(part, 0)
}

/// What does not read, said where it would have been.
fn why(said: &str) -> Node {
    Node::text(said).tone("danger")
}

fn node_at(part: &Value, depth: usize) -> Node {
    if depth > DEEPEST {
        return why("parts too deep");
    }
    let object = match part {
        Value::Object(object) => object,
        Value::Null => return Node::text(""),
        other => return Node::text(&word(other)),
    };
    let text = |key: &str| object.get(key).and_then(Value::as_str);
    let number = |key: &str| object.get(key).and_then(Value::as_f64);
    let place = |key: &str| {
        let at = object.get(key).and_then(Value::as_u64)?;
        usize::try_from(at).ok()
    };
    let list = |key: &str| object.get(key).and_then(Value::as_array);
    let label = text("label").unwrap_or("");
    let parts = |parts: &[Value]| parts.iter().map(|part| node_at(part, depth + 1)).collect();
    let mut node = if let Some(said) = text("text") {
        Node::text(said).tone(text("tone").unwrap_or(""))
    } else if let Some(rows) = list("rows") {
        Node::rows(parts(rows))
    } else if let Some(cols) = list("cols") {
        Node::cols(parts(cols))
    } else if let Some(inside) = object.get("box") {
        Node::card(node_at(inside, depth + 1)).title(text("title").unwrap_or(""))
    } else if object.contains_key("gauge") && number("gauge").is_none() {
        why("gauge is a number")
    } else if object.contains_key("gauge") {
        let mut gauge = Node::gauge(number("gauge").unwrap_or(0.0))
            .label(label)
            .unit(text("unit").unwrap_or(""))
            .range(number("min").unwrap_or(0.0), number("max").unwrap_or(100.0));
        if let Some(at) = number("warn") {
            gauge = gauge.warn(at);
        }
        if let Some(at) = number("danger") {
            gauge = gauge.danger(at);
        }
        if object.get("falling") == Some(&Value::Bool(true)) {
            gauge = gauge.falling();
        }
        gauge
    } else if object
        .get("progress")
        .is_some_and(|at| !at.is_null() && !at.is_number())
    {
        why("progress is a number, or () while it is not known")
    } else if object.contains_key("progress") {
        number("progress")
            .map_or_else(Node::busy, |done| Node::progress(done.clamp(0.0, 100.0)))
            .label(label)
    } else if list("sparkline").is_some_and(|values| !values.iter().all(Value::is_number)) {
        why("sparkline is a list of numbers")
    } else if let Some(values) = list("sparkline") {
        Node::sparkline(values.iter().filter_map(Value::as_f64).collect()).label(label)
    } else if let Some(items) = list("list") {
        let list = Node::list(words(items));
        match place("selected") {
            Some(at) => list.selected(at),
            None => list,
        }
    } else if let Some(rows) = list("table") {
        let cells = |row: &Value| row.as_array().map(|row| words(row)).unwrap_or_default();
        Node::table(rows.iter().map(cells).collect())
            .headings(object.get("headings").map(cells).unwrap_or_default())
    } else if let Some(labels) = list("buttons") {
        let buttons = Node::buttons(words(labels));
        let buttons = match place("chosen") {
            Some(at) => buttons.selected(at),
            None => buttons,
        };
        if text("align") == Some("right") {
            buttons.right()
        } else {
            buttons
        }
    } else {
        why("a part is text, rows, cols, box, gauge, progress, sparkline, list, table or buttons")
    };
    if let Some(id) = text("id") {
        node = node.id(id);
    }
    if let Some(cells) = object.get("size").and_then(Value::as_u64) {
        node = node.size(u16::try_from(cells).unwrap_or(u16::MAX));
    }
    node
}

/// A cell, an item or a label as text.
fn word(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn words(values: &[Value]) -> Vec<String> {
    values.iter().map(word).collect()
}

/// The node shown, and what its clicks picked: shared with the tree that
/// draws it.
struct Shared {
    node: RefCell<Node>,
    hits: RefCell<Vec<Hit>>,
    /// The root, told when the node changed.
    root: RefCell<Option<Sender>>,
}

/// Posted to the root when the node changed.
struct Changed;

#[derive(Clone)]
struct Props(Rc<Shared>);

impl PartialEq for Props {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// A node drawn in a kernel of its own, one tree for as long as the pane
/// shows widgets: a list keeps its place and a busy bar its sweep as the
/// script gives them again.
pub(super) struct Widgets {
    pub(super) pane: ComponentPane,
    shared: Rc<Shared>,
}

impl Widgets {
    pub(super) fn new(node: Node) -> Self {
        let shared = Rc::new(Shared {
            node: RefCell::new(node),
            hits: RefCell::default(),
            root: RefCell::default(),
        });
        let root = component(drawn, Props(Rc::clone(&shared)));
        Self {
            pane: ComponentPane::new("widgets", root),
            shared,
        }
    }

    /// Shows `node` from the next frame on.
    pub(super) fn set(&self, node: Node) {
        if *self.shared.node.borrow() == node {
            return;
        }
        *self.shared.node.borrow_mut() = node;
        if let Some(root) = self.shared.root.borrow().as_ref() {
            root.post(Box::new(Changed));
        }
    }

    /// What was clicked since last asked.
    pub(super) fn take_hits(&self) -> Vec<Hit> {
        std::mem::take(&mut *self.shared.hits.borrow_mut())
    }
}

fn drawn(cx: &mut Cx, props: &Props) -> Element {
    let _ = cx.use_posted::<Changed>();
    if props.0.root.borrow().is_none() {
        *props.0.root.borrow_mut() = Some(cx.sender());
    }
    let heard = Rc::clone(&props.0);
    element(&props.0.node.borrow(), move |hit| {
        heard.hits.borrow_mut().push(hit);
    })
}

#[cfg(test)]
mod tests {
    use i3tui_script::Node;
    use serde_json::json;

    use super::{DEEPEST, node};

    #[test]
    fn an_object_reads_as_the_node_a_script_would_build() {
        let written = json!({"rows": [
            {"text": "Deploy", "tone": "bold"},
            {"gauge": 72, "label": "disk", "unit": "%", "warn": 80, "falling": true},
            {"progress": null, "label": "busy"},
            {"box": {"list": ["a", 2], "selected": 1, "id": "pick"}, "title": "T", "size": 12},
            {"table": [["x", 1]], "headings": ["k", "v"]},
            {"buttons": ["Run"], "chosen": 0, "align": "right"},
        ]});
        let built = Node::rows(vec![
            Node::text("Deploy").tone("bold"),
            Node::gauge(72.0)
                .label("disk")
                .unit("%")
                .warn(80.0)
                .falling(),
            Node::busy().label("busy"),
            Node::card(
                Node::list(vec!["a".to_owned(), "2".to_owned()])
                    .selected(1)
                    .id("pick"),
            )
            .title("T")
            .size(12),
            Node::table(vec![vec!["x".to_owned(), "1".to_owned()]])
                .headings(vec!["k".to_owned(), "v".to_owned()]),
            Node::buttons(vec!["Run".to_owned()]).selected(0).right(),
        ]);
        assert_eq!(node(&written), built);
    }

    #[test]
    fn a_part_that_does_not_read_says_why() {
        let said = format!("{:?}", node(&json!({"what": 1})));
        assert!(
            said.contains("a part is text") && said.contains("Danger"),
            "{said}"
        );
        for wrong in [
            json!({"gauge": "x"}),
            json!({"progress": "x"}),
            json!({"sparkline": [1, "a"]}),
        ] {
            let said = format!("{:?}", node(&wrong));
            assert!(said.contains("Danger") && said.contains("number"), "{said}");
        }
        let mut deep = json!("end");
        for _ in 0..=DEEPEST {
            deep = json!({ "rows": [deep] });
        }
        assert!(format!("{:?}", node(&deep)).contains("parts too deep"));
    }
}
