// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The unknown-model refusal's words, built per refusal because they echo the caller's model name.
//! TODO(cold): these move to the central `cold` module once it is on dev; until then this module
//! is not request-path marked (the words are only built on a refused arrival).

use crate::driven::{CUT_MARK, MAX_ECHOED_MODEL, UNKNOWN_HEAD, UNKNOWN_TAIL};

/// The unknown-model refusal's words for `model` (already [`echoed`]).
pub fn unknown_model(model: &str) -> String {
    format!("{UNKNOWN_HEAD}{model}{UNKNOWN_TAIL}")
}

/// What an unknown-model refusal echoes of `name`: the whole name up to [`MAX_ECHOED_MODEL`] bytes,
/// else its first bytes to a character boundary, followed by `...`, within the same bound.
#[must_use]
pub fn echoed(name: &str) -> String {
    if name.len() <= MAX_ECHOED_MODEL {
        return name.to_string();
    }
    let mut cut = MAX_ECHOED_MODEL - CUT_MARK.len();
    while !name.is_char_boundary(cut) {
        cut -= 1;
    }
    let cut_name = format!("{}{CUT_MARK}", &name[..cut]);
    debug_assert!(cut_name.len() <= MAX_ECHOED_MODEL);
    cut_name
}
