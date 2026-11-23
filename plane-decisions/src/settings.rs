// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The plane's settings: none of its own. Which models the plane serves, their providers, hooks, catalogue
//! entries and credential mode are core's (`decisions.models`, `hooks`, `catalog`, `upstream_credentials`),
//! so the bag the plane is opened with carries nothing the plane acts on. Its member names are still
//! judged: a misspelling must never silently turn the configured model map into an empty map.
//! Opening is the whole of the plane's boot: it holds no data, so there is nothing to convert and no marker
//! to keep, and the settled answer is the bag as given.

use busbar_plugin_abi::fail::{refused, Fail};

use crate::doc;

/// The settings schema (D_SCHEMA): one JSON object; [`judge`] refuses a member outside the section vocabulary.
pub const SCHEMA: &str = r#"{"type":"object"}"#;

/// Judge `bytes`, the bag the plane is opened or checked with: empty, or one bounded JSON object.
pub fn judge(bytes: &[u8]) -> Result<(), Fail> {
    if bytes.is_empty() {
        return Ok(());
    }
    let object = crate::ir::request::valid(bytes)
        && doc::trimmed(bytes).and_then(|b| b.first().copied()) == Some(b'{');
    if !object {
        return Err(Fail::refused_because(
            refused::R_CONFIG,
            "the decisions plane's settings must be one JSON object",
        ));
    }
    let mut unknown = None;
    let _ = crate::spans::scan(bytes, 0, |member| {
        // The section vocabulary, including the legacy ingress block carried by an upgrade.
        // Core judges the values of its words; the plane refuses any other word in its bag.
        if unknown.is_none()
            && ![
                "models",
                "hooks",
                "catalog",
                "upstream_credentials",
                "rate_card",
                "fees",
                "ingress",
                "public_url",
            ]
            .iter()
            .any(|key| member.is(key))
        {
            unknown = Some(member.raw_key);
        }
    });
    if let Some(key) = unknown {
        return Err(Fail::refused_because(
            refused::R_CONFIG,
            format!("decisions: unknown member {}", String::from_utf8_lossy(key)),
        ));
    }
    Ok(())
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

    #[test]
    fn a_misspelled_member_is_refused_by_name_and_every_section_word_opens() {
        let refused = judge(br#"{"modles":{"verdicts":{"provider":"mock"}}}"#)
            .expect_err("a misspelled member never opens as an empty model map");
        assert!(format!("{refused:?}").contains("modles"), "{refused:?}");
        let words = br#"{"models":{},"hooks":[],"catalog":{},"upstream_credentials":"own","rate_card":{},"fees":{},"ingress":{},"public_url":"https://d.example"}"#;
        assert!(judge(words).is_ok());
    }
}
