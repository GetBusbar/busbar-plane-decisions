// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The plane's settings: none of its own. Which models the plane serves, their providers, hooks, catalogue
//! entries and credential mode are core's (`decisions.models`, `hooks`, `catalog`, `upstream_credentials`),
//! so the bag the plane is opened with is read for its shape alone and carries nothing the plane acts on.
//! Opening is the whole of the plane's boot: it holds no data, so there is nothing to convert and no marker
//! to keep, and the settled answer is the bag as given.

use busbar_plugin_abi::fail::{refused, Fail};

use crate::doc;

/// The settings schema (D_SCHEMA): one JSON object, any members (core reads the section's own).
pub const SCHEMA: &str = r#"{"type":"object"}"#;

/// Judge `bytes`, the bag the plane is opened or checked with: empty, or one bounded JSON object.
pub fn judge(bytes: &[u8]) -> Result<(), Fail> {
    if bytes.is_empty() {
        return Ok(());
    }
    let object = crate::ir::request::valid(bytes)
        && doc::trimmed(bytes).and_then(|b| b.first().copied()) == Some(b'{');
    if object {
        Ok(())
    } else {
        Err(Fail::refused_because(
            refused::R_CONFIG,
            "the decisions plane's settings must be one JSON object",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_bag_and_an_object_open() {
        assert!(judge(b"").is_ok());
        assert!(judge(b"{}").is_ok());
        assert!(judge(br#" {"models":{"fraud-screen":{"provider":"p"}},"hooks":[]} "#).is_ok());
    }

    #[test]
    fn anything_but_one_object_is_refused() {
        for bag in [&b"[]"[..], b"null", b"3", b"{", b"{\"a\":}"] {
            assert!(judge(bag).is_err(), "{bag:?}");
        }
    }
}
