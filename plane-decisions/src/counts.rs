// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Per-thread test occurrence counters for verifying single-pass scanning invariants.

use std::cell::Cell;

thread_local! {
    pub(crate) static DIALECT_LOOKUPS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static VALIDITY_WALKS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static FIELD_JUDGEMENTS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static WALKED_BYTES: Cell<usize> = const { Cell::new(0) };
    pub(crate) static UNESCAPED_STEPS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static KEY_BYTES: Cell<usize> = const { Cell::new(0) };
}

/// Bytes read so far to tell member names apart, up to each pair's first difference or escape.
pub(crate) fn key_bytes() -> usize {
    get(&KEY_BYTES)
}

pub(crate) fn bump(counter: &'static std::thread::LocalKey<Cell<usize>>) {
    add(counter, 1);
}

pub(crate) fn add(counter: &'static std::thread::LocalKey<Cell<usize>>, n: usize) {
    counter.with(|c| c.set(c.get().saturating_add(n)));
}

pub(crate) fn get(counter: &'static std::thread::LocalKey<Cell<usize>>) -> usize {
    counter.with(Cell::get)
}
