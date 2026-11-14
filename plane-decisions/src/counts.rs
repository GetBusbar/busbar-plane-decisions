// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Test-only occurrence counters. Each is per test thread, so tests running in parallel do not
//! see each other's counts. A test that counts reads a counter before and after the work.

use std::cell::Cell;

thread_local! {
    /// [`crate::driven::route_read`] calls: a unit's request routed over a generation's models.
    pub(crate) static ROUTE_READS: Cell<usize> = const { Cell::new(0) };
    /// [`crate::driven::dialect_at`] calls: a claim's dialect looked up from a target.
    pub(crate) static DIALECT_LOOKUPS: Cell<usize> = const { Cell::new(0) };
    /// Whole-document validity walks of a request body: [`crate::driven::read_model`] (which
    /// [`crate::driven::readable`] is) and [`crate::driven::valid`].
    pub(crate) static VALIDITY_WALKS: Cell<usize> = const { Cell::new(0) };
    /// Searches of a request body for its top-level `model` ([`crate::driven::spliced`]); a splice
    /// at the place `arrive` found it ([`crate::driven::spliced_at`]) searches nothing.
    pub(crate) static MODEL_FINDS: Cell<usize> = const { Cell::new(0) };
    /// Judgements of one caller field against the fields the far end never receives.
    pub(crate) static FIELD_JUDGEMENTS: Cell<usize> = const { Cell::new(0) };
}

/// Count one occurrence on `counter`.
pub(crate) fn bump(counter: &'static std::thread::LocalKey<Cell<usize>>) {
    counter.with(|c| c.set(c.get() + 1));
}

/// The occurrences counted on `counter` so far on this thread.
pub(crate) fn get(counter: &'static std::thread::LocalKey<Cell<usize>>) -> usize {
    counter.with(Cell::get)
}
