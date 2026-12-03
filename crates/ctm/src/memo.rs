//! Memoization: a value kept with the key it was made from, made again
//! only when the key changes. What a component works out for a frame (a
//! table's view, its signals, a detail's field lines) is a [`Memo`] keyed
//! by everything it is made of; a frame whose inputs did not move makes
//! nothing again.
//!
//! The key names every input. A cheap value (an `Rc`, a small `Vec`) is
//! handed out as a clone; a large one is kept behind an `Rc`.

use std::cell::RefCell;

/// A value kept with its key: interior, so a component can keep what it
/// works out while it draws (`&self`).
#[derive(Debug)]
pub struct Memo<K, V> {
    kept: RefCell<Option<(K, V)>>,
}

impl<K, V> Default for Memo<K, V> {
    fn default() -> Self {
        Self {
            kept: RefCell::new(None),
        }
    }
}

impl<K, V: Clone> Memo<K, V> {
    /// An empty memo.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The value kept for `key`, when it was made from that key.
    #[must_use]
    pub fn get<Q>(&self, key: &Q) -> Option<V>
    where
        K: PartialEq<Q>,
        Q: ?Sized,
    {
        match &*self.kept.borrow() {
            Some((at, value)) if *at == *key => Some(value.clone()),
            _ => None,
        }
    }

    /// Keeps `value`, made from `key`, in place of what was kept.
    pub fn keep(&self, key: K, value: V) {
        *self.kept.borrow_mut() = Some((key, value));
    }

    /// The value for `key`: the one kept when made from it, else made by
    /// `make` and kept.
    pub fn get_or(&self, key: K, make: impl FnOnce() -> V) -> V
    where
        K: PartialEq,
    {
        if let Some(value) = self.get(&key) {
            return value;
        }
        let value = make();
        self.keep(key, value.clone());
        value
    }

    /// Forgets what it kept: the next ask makes it again.
    pub fn clear(&self) {
        *self.kept.borrow_mut() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_made_once_per_key() {
        let memo: Memo<u32, String> = Memo::new();
        let mut made = 0;
        let mut ask = |key| {
            memo.get_or(key, || {
                made += 1;
                format!("v{key}")
            })
        };
        assert_eq!(ask(1), "v1");
        assert_eq!(ask(1), "v1");
        assert_eq!(ask(2), "v2");
        assert_eq!(made, 2, "the second ask for 1 made nothing");
        assert_eq!(memo.get(&2).as_deref(), Some("v2"));
        assert_eq!(memo.get(&1), None, "one key kept at a time");
        memo.clear();
        assert_eq!(memo.get(&2), None);
    }

    #[test]
    fn a_key_is_asked_for_by_borrow() {
        let memo: Memo<Vec<u8>, usize> = Memo::new();
        memo.keep(vec![1, 2], 3);
        assert_eq!(memo.get(&[1u8, 2][..]), Some(3));
    }
}
