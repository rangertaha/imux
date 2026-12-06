//! An ordered list a person rearranges: one entry with the focus, each
//! entry movable among the others and lockable in its place. A widget's
//! parts or tabs are kept in one, so `$mod+j k l ;` goes along them,
//! `$mod+Shift+j k l Right` moves one and `lock` locks one (the scope's items).
//!
//! Its arrangement, each entry by the place it was added at and whether
//! it is locked, is what a pane saves to bring the order back.

use serde_json::{Value, json};

/// One entry: where it was added, whether it is locked, and the entry.
struct Slot<T> {
    added: usize,
    locked: bool,
    item: T,
}

/// Entries in the order a person put them in, one focused.
pub(crate) struct Arranged<T> {
    slots: Vec<Slot<T>>,
    /// The focused entry's place.
    pub(crate) focus: usize,
}

impl<T> Arranged<T> {
    /// No entries.
    pub(crate) const fn new() -> Self {
        Self {
            slots: Vec::new(),
            focus: 0,
        }
    }

    /// `item` added after the others.
    pub(crate) fn push(&mut self, item: T) {
        let added = self.slots.len();
        self.slots.push(Slot {
            added,
            locked: false,
            item,
        });
    }

    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }

    /// The entries, in order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &T> {
        self.slots.iter().map(|slot| &slot.item)
    }

    /// The entries, in order, to change.
    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.slots.iter_mut().map(|slot| &mut slot.item)
    }

    /// The focused entry.
    pub(crate) fn focused(&self) -> Option<&T> {
        self.slots.get(self.focus).map(|slot| &slot.item)
    }

    /// The focused entry, to change.
    pub(crate) fn focused_mut(&mut self) -> Option<&mut T> {
        self.slots.get_mut(self.focus).map(|slot| &mut slot.item)
    }

    /// Whether the entry at `at` is locked.
    pub(crate) fn locked(&self, at: usize) -> bool {
        self.slots.get(at).is_some_and(|slot| slot.locked)
    }

    /// Where the focused entry was added: its name when it has none.
    pub(crate) fn focused_added(&self) -> Option<usize> {
        self.slots.get(self.focus).map(|slot| slot.added)
    }

    /// The focus one entry later (or earlier): whether there was one.
    pub(crate) fn step(&mut self, later: bool) -> bool {
        let next = if later {
            Some(self.focus + 1).filter(|next| *next < self.slots.len())
        } else {
            self.focus.checked_sub(1)
        };
        next.is_some_and(|next| {
            self.focus = next;
            true
        })
    }

    /// The focus on the first entry (`at_start`) or the last.
    pub(crate) fn enter(&mut self, at_start: bool) {
        self.focus = if at_start {
            0
        } else {
            self.slots.len().saturating_sub(1)
        };
    }

    /// The focused entry one place later (or earlier), a locked one
    /// jumped over: whether it moved (a locked one, or one at its end,
    /// does not).
    pub(crate) fn shift(&mut self, later: bool) -> bool {
        if self.slots.is_empty() || self.locked(self.focus) {
            return false;
        }
        let mut to = self.focus;
        loop {
            let next = if later {
                Some(to + 1).filter(|next| *next < self.slots.len())
            } else {
                to.checked_sub(1)
            };
            let Some(next) = next else {
                return false;
            };
            to = next;
            if !self.locked(to) {
                break;
            }
        }
        self.slots.swap(self.focus, to);
        self.focus = to;
        true
    }

    /// The focused entry locked, or unlocked: whether it is locked now.
    pub(crate) fn toggle_lock(&mut self) -> Option<bool> {
        let slot = self.slots.get_mut(self.focus)?;
        slot.locked = !slot.locked;
        Some(slot.locked)
    }

    /// The order and the locks, to save: `[[added, locked], ...]`.
    pub(crate) fn arrangement(&self) -> Value {
        Value::Array(
            self.slots
                .iter()
                .map(|slot| json!([slot.added, slot.locked]))
                .collect(),
        )
    }

    /// The order and the locks `saved` gives back: the entries it names
    /// first, in its order, the rest after as they were added. What it
    /// names that is not here is passed over.
    pub(crate) fn arrange(&mut self, saved: &Value) {
        let Some(saved) = saved.as_array() else {
            return;
        };
        let wanted: Vec<(usize, bool)> = saved
            .iter()
            .filter_map(|pair| {
                let added = usize::try_from(pair.get(0)?.as_u64()?).ok()?;
                Some((added, pair.get(1)?.as_bool()?))
            })
            .collect();
        for slot in &mut self.slots {
            slot.locked = wanted
                .iter()
                .any(|(added, locked)| *added == slot.added && *locked);
        }
        self.slots.sort_by_key(|slot| {
            wanted
                .iter()
                .position(|(added, _)| *added == slot.added)
                .map_or((1, slot.added), |at| (0, at))
        });
        self.focus = self.focus.min(self.slots.len().saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letters() -> Arranged<char> {
        let mut list = Arranged::new();
        for letter in ['a', 'b', 'c', 'd'] {
            list.push(letter);
        }
        list
    }

    fn order(list: &Arranged<char>) -> String {
        list.iter().collect()
    }

    #[test]
    fn an_entry_moves_past_a_locked_one_which_keeps_its_place() {
        let mut list = letters();
        list.step(true);
        assert_eq!(list.toggle_lock(), Some(true));
        assert!(!list.shift(true), "a locked entry stays");
        list.step(false);
        assert!(list.shift(true));
        assert_eq!(order(&list), "cbad", "a jumped b, b kept its place");
        assert_eq!(list.focused(), Some(&'a'));
        list.enter(false);
        assert!(!list.shift(true), "at the end it stays");
    }

    #[test]
    fn the_arrangement_brings_the_order_and_the_locks_back() {
        let mut list = letters();
        list.shift(true);
        list.toggle_lock();
        let saved = list.arrangement();
        let mut again = letters();
        again.arrange(&saved);
        assert_eq!(order(&again), "bacd");
        assert!(again.locked(1));
        // An entry the saving did not have goes after.
        let mut more = letters();
        more.push('e');
        more.arrange(&json!([[3, false], [0, true]]));
        assert_eq!(order(&more), "dabce");
        assert!(more.locked(1));
    }
}
