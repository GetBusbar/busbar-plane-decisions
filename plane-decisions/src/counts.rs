// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Test-only occurrence counters. Each is per test thread, so tests running in parallel do not
//! see each other's counts. A test that counts reads a counter before and after the work.

use std::cell::Cell;

thread_local! {
    /// [`crate::driven::dialect_at`] calls: a claim's dialect looked up from a target.
    pub(crate) static DIALECT_LOOKUPS: Cell<usize> = const { Cell::new(0) };
    /// Whole-document validity walks of a request body: [`crate::ir::request::read_model`] (which
    /// [`crate::driven::readable`] is) and [`crate::ir::request::valid`].
    pub(crate) static VALIDITY_WALKS: Cell<usize> = const { Cell::new(0) };
    /// Judgements of one caller field against the fields the far end never receives.
    pub(crate) static FIELD_JUDGEMENTS: Cell<usize> = const { Cell::new(0) };
    /// Bytes [`crate::spans::value_end`] walked past: every value a span scan skips, so a document
    /// read more than once over shows as more bytes than it holds.
    pub(crate) static WALKED_BYTES: Cell<usize> = const { Cell::new(0) };
    /// Steps of [`crate::doc::Unescaped`]: string bytes compared or decoded.
    pub(crate) static UNESCAPED_STEPS: Cell<usize> = const { Cell::new(0) };
}

/// Count one occurrence on `counter`.
pub(crate) fn bump(counter: &'static std::thread::LocalKey<Cell<usize>>) {
    add(counter, 1);
}

/// Count `n` occurrences on `counter`.
pub(crate) fn add(counter: &'static std::thread::LocalKey<Cell<usize>>, n: usize) {
    counter.with(|c| c.set(c.get().saturating_add(n)));
}

/// The occurrences counted on `counter` so far on this thread.
pub(crate) fn get(counter: &'static std::thread::LocalKey<Cell<usize>>) -> usize {
    counter.with(Cell::get)
}
