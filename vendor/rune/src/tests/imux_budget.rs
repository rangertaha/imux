//! imux's patch: native loops take from the instruction budget.

prelude!();

use core::time::Duration;
use std::time::Instant;

use crate::runtime::budget;

/// Runs `main` of `source` within a budget of a million instructions:
/// the error it ends with, and how long it took.
fn spent(source: &str) -> (String, Duration) {
    let context = Context::with_default_modules().expect("modules");
    let mut sources = crate::tests::sources(source);
    let mut diagnostics = Diagnostics::new();
    let mut vm = crate::tests::vm(&context, &mut sources, &mut diagnostics, false).expect("vm");
    let at = Instant::now();
    let out = budget::with(1_000_000, || vm.call(["main"], ())).call();
    let took = at.elapsed();
    let error = out.expect_err("ran within the budget").to_string();
    (error, took)
}

#[track_caller]
fn stopped(source: &str) {
    let (error, took) = spent(source);
    assert!(error.contains("`limited`"), "{source}: {error}");
    // Unbudgeted, each runs for hours (2^60 nodes, 2^63 numbers); a
    // million steps take well under a second optimized.
    assert!(took < Duration::from_secs(60), "{source}: {took:?}");
}

/// A list holding the same list twice, 60 levels deep: 2^60 nodes.
const DAG: &str = "let v = [1]; for i in 0..60 { let n = []; n.push(v); n.push(v); v = n; }";

#[test]
fn iterator_drivers_take_from_the_budget() {
    stopped("pub fn main() { (0..9223372036854775807).iter().count() }");
    stopped("pub fn main() { (0..).iter().count() }");
    stopped("pub fn main() { (0..).iter().nth(9223372036854775807) }");
    stopped("pub fn main() { (0..).iter().fold(0, |a, b| a) }");
    stopped("pub fn main() { (0..).iter().skip(9223372036854775807).next() }");
    stopped("pub fn main() { (0..).iter().chain(0..1).map(|x| x).count() }");
}

#[test]
fn comparing_or_hashing_a_shared_structure_takes_from_the_budget() {
    stopped(&format!("pub fn main() {{ {DAG} v == v }}"));
    stopped(&format!("pub fn main() {{ {DAG} v < v }}"));
    stopped(&format!("pub fn main() {{ {DAG} v.cmp(v) }}"));
    stopped(&format!(
        "pub fn main() {{ {DAG} let s = std::collections::HashSet::new(); s.insert(v); }}"
    ));
}

#[test]
fn without_a_budget_nothing_is_taken() {
    let context = Context::with_default_modules().expect("modules");
    let mut sources = crate::tests::sources("pub fn main() { (0..1000).iter().count() }");
    let mut diagnostics = Diagnostics::new();
    let mut vm = crate::tests::vm(&context, &mut sources, &mut diagnostics, false).expect("vm");
    let n: usize = from_value(vm.call(["main"], ()).expect("runs")).expect("a count");
    assert_eq!(n, 1000);
}
