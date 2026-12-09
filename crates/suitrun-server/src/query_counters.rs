//! Test-only counters for proving history scans stay O(1) / gated.

use std::sync::atomic::{AtomicUsize, Ordering};

pub static PASS_HISTORY_QUERIES: AtomicUsize = AtomicUsize::new(0);
pub static FLAKE_HISTORY_QUERIES: AtomicUsize = AtomicUsize::new(0);

pub fn reset() {
    PASS_HISTORY_QUERIES.store(0, Ordering::SeqCst);
    FLAKE_HISTORY_QUERIES.store(0, Ordering::SeqCst);
}
