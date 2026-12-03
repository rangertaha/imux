//! [`Waker`]: how background work wakes the application's loop.
//!
//! A feed that took new rows, a task that finished, wakes the loop, which
//! draws what changed at once rather than at its next look. The loop
//! gives the waker what waking does ([`Waker::set`]) when it starts; work
//! made before then holds a clone that wakes from then on.
//!
//! ```
//! use std::sync::Arc;
//! use std::sync::atomic::{AtomicUsize, Ordering};
//! use ctm_data::waker::Waker;
//!
//! let waker = Waker::default();
//! let feed = waker.clone();
//! feed.wake(); // nothing yet: no loop
//! let woken = Arc::new(AtomicUsize::new(0));
//! let count = Arc::clone(&woken);
//! waker.set(move || {
//!     count.fetch_add(1, Ordering::SeqCst);
//! });
//! feed.wake();
//! assert_eq!(woken.load(Ordering::SeqCst), 1);
//! ```

use std::sync::{Arc, OnceLock};

/// What wakes the loop: shared by every clone.
type Wake = Box<dyn Fn() + Send + Sync>;

/// A handle that wakes the application's loop; a clone wakes the same.
#[derive(Clone, Default)]
pub struct Waker(Arc<OnceLock<Wake>>);

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Waker")
            .field(&self.0.get().is_some())
            .finish()
    }
}

impl Waker {
    /// Sets what waking does, once: whether it was not set before.
    pub fn set(&self, wake: impl Fn() + Send + Sync + 'static) -> bool {
        self.0.set(Box::new(wake)).is_ok()
    }

    /// Wakes the loop, once it has said how.
    pub fn wake(&self) {
        if let Some(wake) = self.0.get() {
            wake();
        }
    }
}
