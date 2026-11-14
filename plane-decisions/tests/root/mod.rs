// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE DECISIONS PLANE DOOR'S ROOT CELLS, as the composition root's door-cells row reads them: this
//! file is the one this crate states under its `links` name (`build.rs`, `cargo::metadata=cells=`),
//! compiled as a child of the composition root's serve module in its test builds (`super::` is
//! `root::serve`), the same for this pinned dependency as for a path one.

/// Actual plane composition cases that scan source refusals at the caller boundary.
#[cfg(linked_section_decisions)]
mod secret_source;

pub(crate) fn secret_source_driven() -> Vec<String> {
    #[cfg(linked_section_decisions)]
    {
        vec![serve_tests::decisions_name()]
    }
    #[cfg(not(linked_section_decisions))]
    {
        Vec::new()
    }
}

// The four hook integration cases and their private fixture scaffolding moved to
// dist/default/tests/product/decisions_hooks.rs in the actual distribution.

use super::*;
#[cfg(linked_section_decisions)]
pub(crate) mod serve_tests;

/// The owner's minimal valid section for composition-root coverage fixtures.
pub(crate) fn minimal_valid_config() -> (&'static str, serde_json::Value) {
    ("decisions", serde_json::json!({"models": {}, "hooks": []}))
}

// Actual product composition: both plane owners and the separately built complexity cdylib.
#[cfg(all(linked_section_decisions, feature = "plane-llm"))]
mod confidence_routing;
