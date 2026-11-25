// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Droppable cdylib plugin wrapper exporting `busbar_plane_decisions::PLUGIN`.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub use busbar_plane_decisions::{Decisions, PLUGIN};

// Export the `busbar_plugin` symbol only for cdylib builds; statically linked builds omit it.
#[cfg(feature = "dropped-in")]
busbar_plugin_sdk::export!(busbar_plane_decisions::PLUGIN);
