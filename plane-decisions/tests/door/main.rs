// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE DOOR, DRIVEN OVER ITS ABI as the kernel's plane driver drives it: one test binary, so the
//! harness it shares with the bench (`door_harness`) and the half only the tests drive (`checks`)
//! are each compiled once and used whole.

#[path = "../door_harness/mod.rs"]
mod door_harness;

mod checks;

mod allocations;
mod answers;
mod classification;
mod hooks;
mod nanojev;
mod pii_witness;
