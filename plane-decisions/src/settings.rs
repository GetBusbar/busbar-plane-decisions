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
///
/// It also states the member keys the plane owns on every model of its block (`$defs/member`, each entry
/// of `models`, the plane's D_UPSTREAM_PATH `/models/*`): core reads its own member words there and keeps
/// only the keys this schema owns, refusing any other. `upstream_model` is the far-end name (marked
/// `"x-busbar-role": "upstream-name"`) core splices into the call as `Target.member`; `default_max_tokens`,
/// `reasoning` and `prompt_caching` are not read by this plane but were accepted on a model before, so a
/// config carrying them keeps loading. No value is constrained and no shape is refused that was admitted.
pub const SCHEMA: &str = r##"{"type":"object","properties":{"models":{"additionalProperties":{"$ref":"#/$defs/member"}}},"$defs":{"member":{"description":"One model of the block (a member at D_UPSTREAM_PATH `/models/*`). The connection and capacity words are core's; the plane owns the keys stated here. No value is constrained here.","properties":{"upstream_model":{"description":"The model id sent upstream when it differs from the model's name. Absent: the name.","x-busbar-role":"upstream-name"},"default_max_tokens":{"description":"Accepted for a model and not read by this plane."},"reasoning":{"description":"Accepted for a model and not read by this plane."},"prompt_caching":{"description":"Accepted for a model and not read by this plane."}}}}}"##;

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

    /// GENERIC-MEMBERS: the schema owns the member keys core stops typing, on every entry of `models`
    /// (where core reads them: D_UPSTREAM_PATH `/models/*` walked through the schema), `upstream_model`
    /// marked as the far-end name; and the bag that carries them still opens.
    #[test]
    fn the_schema_owns_the_member_keys_core_forwards() {
        use sonic_rs::{JsonValueTrait, Value};
        let schema: Value = sonic_rs::from_str(SCHEMA).expect("the schema is JSON");
        assert_eq!(schema["type"].as_str(), Some("object"));
        assert_eq!(
            schema["properties"]["models"]["additionalProperties"]["$ref"].as_str(),
            Some("#/$defs/member")
        );
        let member = &schema["$defs"]["member"];
        assert!(
            member.get("type").is_none(),
            "a member's value is not constrained"
        );
        let properties = member["properties"].as_object().expect("the member keys");
        let mut owned: Vec<&str> = properties.iter().map(|(key, _)| key).collect();
        owned.sort_unstable();
        assert_eq!(
            owned,
            [
                "default_max_tokens",
                "prompt_caching",
                "reasoning",
                "upstream_model"
            ]
        );
        let roles: Vec<(&str, Option<&str>)> = properties
            .iter()
            .filter_map(|(key, property)| {
                property
                    .get("x-busbar-role")
                    .map(|role| (key, role.as_str()))
            })
            .collect();
        assert_eq!(roles, [("upstream_model", Some("upstream-name"))]);
        assert!(judge(
            br#"{"models":{"m":{"provider":"p","upstream_model":"m-1","default_max_tokens":64,"reasoning":true,"prompt_caching":false}}}"#
        )
        .is_ok());
    }
}
