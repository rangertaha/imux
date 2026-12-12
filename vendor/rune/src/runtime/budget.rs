//! Budgeting module for Runestick.
//!
//! This module contains methods which allows for limiting the execution of the
//! virtual machine to abide by the specified budget.
//!
//! By default the budget is disabled, but can be enabled by wrapping your
//! function call in [with].

#[cfg_attr(feature = "std", path = "budget/std.rs")]
mod no_std;

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};

use crate::alloc::callable::Callable;

use pin_project::pin_project;

/// Wrapper for something being [budgeted].
///
/// See [with].
///
/// [budgeted]: self
#[pin_project]
pub struct Budget<T> {
    /// Instruction budget.
    budget: usize,
    /// The thing being budgeted.
    #[pin]
    value: T,
}

/// Wrap the given value with a budget.
///
/// Budgeting is only performed on a per-instruction basis in the virtual
/// machine. What exactly constitutes an instruction might be a bit vague. But
/// important to note is that without explicit co-operation from native
/// functions the budget cannot be enforced. So care must be taken with the
/// native functions that you provide to Rune to ensure that the limits you
/// impose cannot be circumvented.
///
/// The following things can be wrapped:
/// * A [`FnOnce`] closure, like `with(|| println!("Hello World")).call()`.
/// * A [`Future`], like `with(async { /* async work */ }).await`;
///
/// It's also possible to wrap other wrappers which implement [`Callable`].
///
/// # Examples
///
/// ```no_run
/// use rune::runtime::budget;
/// use rune::Vm;
///
/// let mut vm: Vm = todo!();
/// // The virtual machine and any tasks associated with it is only allowed to execute 100 budget.
/// budget::with(100, || vm.call(&["main"], ())).call()?;
/// # Ok::<(), rune::support::Error>(())
/// ```
///
/// This budget can be conveniently combined with the memory [`limit`] module
/// due to both wrappers implementing [`Callable`].
///
/// [`limit`]: crate::alloc::limit
///
/// ```
/// use rune::runtime::budget;
/// use rune::alloc::{limit, Vec};
///
/// #[derive(Debug, PartialEq)]
/// struct Marker;
///
/// // Limit the given closure to run one instruction and allocate 1024 bytes.
/// let f = budget::with(1, limit::with(1024, || {
///     let mut budget = budget::acquire();
///     assert!(budget.take());
///     assert!(!budget.take());
///     assert!(Vec::<u8>::try_with_capacity(1).is_ok());
///     assert!(Vec::<u8>::try_with_capacity(1024).is_ok());
///     assert!(Vec::<u8>::try_with_capacity(1025).is_err());
///     Marker
/// }));
///
/// assert_eq!(f.call(), Marker);
/// ```
pub fn with<T>(budget: usize, value: T) -> Budget<T> {
    tracing::trace!(?budget);
    Budget { budget, value }
}

/// Acquire the current budget.
///
/// Use [`BudgetGuard::take`] to take permites from the returned budget.
#[inline(never)]
pub fn acquire() -> BudgetGuard {
    // imux's patch: the budget stays the thread's, taken from where it is
    // kept, not moved into the guard. A virtual machine run inside another
    // (a closure called back by a native function: `sort_by`, `map`)
    // takes from the same budget; 0.14.2 left it `usize::MAX` meanwhile,
    // so a nested run was never stopped.
    BudgetGuard(None)
}

/// imux's patch: what one step of native code costs, in instructions. A
/// step (an item taken from an iterator through its protocol, a node
/// compared or hashed) takes 20 to 35 times as long as an instruction
/// (90 and 170 ns against 5, optimized); counted as 4, ten million
/// instructions stop one within half a second, and a list of 100,000
/// sorted (1.7 million comparisons) still fits in them.
const STEP_COST: usize = 4;

/// imux's patch: a step taken from the thread's budget by native code
/// that loops on a script's behalf (an iterator driven by `count`, `nth`,
/// `fold` or `collect`; a value compared, ordered or hashed node by node),
/// or why not: the budget is spent. Those loops took nothing from it, so
/// `(0..).iter().count()`, or a list holding the same list twice 60 levels
/// deep compared with itself, ran on unstopped where `loop {}` stopped.
/// The error is the virtual machine's own for a spent budget.
#[inline]
pub(crate) fn step() -> crate::runtime::VmResult<()> {
    let left = self::no_std::rune_budget_get();
    if left == usize::MAX {
        return crate::runtime::VmResult::Ok(());
    }
    if left < STEP_COST || past_deadline(left, STEP_COST) {
        let _ = self::no_std::rune_budget_replace(0);
        return crate::runtime::VmResult::err(crate::runtime::VmErrorKind::Halted {
            halt: crate::runtime::VmHaltInfo::Limited,
        });
    }
    let _ = self::no_std::rune_budget_replace(left - STEP_COST);
    crate::runtime::VmResult::Ok(())
}

/// imux's patch: how often a run looks at the clock, in instructions or
/// native steps taken: rarely enough to cost nothing, often enough that
/// a native call doing much (a string's `contains` over 64 MiB, 13 ms)
/// overruns its deadline by under a second.
const DEADLINE_EVERY: usize = 64;

#[cfg(feature = "std")]
std::thread_local!(static DEADLINE: core::cell::Cell<Option<std::time::Instant>> =
    const { core::cell::Cell::new(None) });

/// imux's patch: `f` run with a deadline besides its budget: past `at`,
/// the budget is spent, as when its instructions are. An instruction
/// counts the same however long it takes, so a native call doing much
/// (a big string searched) 200,000 times in ten million instructions
/// held the thread for minutes. A deadline already set and sooner
/// stands.
#[cfg(feature = "std")]
pub fn with_deadline<T>(at: std::time::Instant, f: impl FnOnce() -> T) -> T {
    struct Put(Option<std::time::Instant>);
    impl Drop for Put {
        fn drop(&mut self) {
            DEADLINE.with(|deadline| deadline.set(self.0));
        }
    }
    let before = DEADLINE.with(|deadline| deadline.get());
    let at = before.map_or(at, |before| before.min(at));
    let _put = Put(DEADLINE.with(|deadline| deadline.replace(Some(at))));
    f()
}

/// imux's patch: whether the run is past its deadline, looked at once
/// in [`DEADLINE_EVERY`] of what it takes (`left` its budget left,
/// `cost` what this takes).
#[inline]
fn past_deadline(left: usize, cost: usize) -> bool {
    #[cfg(feature = "std")]
    if left % DEADLINE_EVERY < cost {
        return DEADLINE
            .with(|deadline| deadline.get())
            .is_some_and(|at| std::time::Instant::now() >= at);
    }
    let _ = (left, cost);
    false
}

/// A locally acquired budget.
///
/// This guard is acquired by calling [`take`] and can be used to take permits.
///
/// [`take`]: BudgetGuard::take
#[repr(transparent)]
pub struct BudgetGuard(Option<usize>);

impl BudgetGuard {
    /// Take a ticker from the budget.
    pub fn take(&mut self) -> bool {
        // imux's patch: from the thread's budget, shared by every run.
        let left = self::no_std::rune_budget_get();

        if left == usize::MAX {
            return true;
        }

        if left == 0 {
            return false;
        }

        // imux's patch: past its deadline, spent.
        if past_deadline(left, 1) {
            let _ = self::no_std::rune_budget_replace(0);
            return false;
        }

        let _ = self::no_std::rune_budget_replace(left - 1);
        true
    }
}

impl Drop for BudgetGuard {
    fn drop(&mut self) {
        // imux's patch: only a budget given by `with` is put back.
        if let Some(before) = self.0 {
            let _ = self::no_std::rune_budget_replace(before);
        }
    }
}

impl<T> Budget<T>
where
    T: Callable,
{
    /// Call the budgeted function.
    pub fn call(self) -> T::Output {
        Callable::call(self)
    }
}

impl<T> Callable for Budget<T>
where
    T: Callable,
{
    type Output = T::Output;

    #[inline]
    fn call(self) -> Self::Output {
        let _guard = BudgetGuard(Some(self::no_std::rune_budget_replace(self.budget)));
        self.value.call()
    }
}

impl<T> Future for Budget<T>
where
    T: Future,
{
    type Output = T::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();

        let _guard = BudgetGuard(Some(self::no_std::rune_budget_replace(*this.budget)));
        let poll = this.value.poll(cx);
        *this.budget = self::no_std::rune_budget_get();
        poll
    }
}
