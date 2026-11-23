// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The model listing in the jev dialect (TypeSafe OpenAPI 0.2.0 `ModelMetadataList`), at TypeSafe's
//! `GET /v1/models` and at `GET /busbar/decisions/v1/models`. `/v1/models` is also the LLM plane's
//! listing: core seals a path more than one plane lists on as one line and picks the plane that
//! renders by what the caller may see (a key that sees only decision models reads this one). Core
//! hands `render` the members the caller's grant reaches, and this plane writes them as
//! `{"models":[{"name","description","release_date"}]}`. A member's description and release date
//! are the operator's `catalog:` entry for it in the `decisions:` block this plane was opened with;
//! a member with no entry is listed with empty strings, never left out.

use crate::doc;

/// The listing routes, `(route id, path)`: this plane's own prefix, and TypeSafe's path.
pub(crate) const ROUTES: [(u32, &str); 2] = [(5, "/busbar/decisions/v1/models"), (6, "/v1/models")];

/// The head of the document, before the first model.
pub(crate) const HEAD: &[u8] = br#"{"models":["#;

/// The tail of the document, after the last model.
pub(crate) const TAIL: &[u8] = b"]}";

/// One model of the listing, appended to `out` (after a comma where it is not the `first`): its
/// `name`, and its description and release date from `settings`' `catalog` entry for it.
pub(crate) fn push_model(out: &mut Vec<u8>, settings: &[u8], name: &str, first: bool) {
    if !first {
        out.push(b',');
    }
    let entry = doc::member(settings, "catalog").and_then(|catalog| doc::member(catalog, name));
    out.extend_from_slice(br#"{"name":"#);
    doc::push_string(out, name.bytes());
    out.extend_from_slice(br#","description":"#);
    push_text(out, entry, "description");
    out.extend_from_slice(br#","release_date":"#);
    push_text(out, entry, "release_date");
    out.push(b'}');
}

/// The string `entry` states at `key`, as a JSON string (empty where it states none).
fn push_text(out: &mut Vec<u8>, entry: Option<&[u8]>, key: &str) {
    let stated = entry
        .and_then(|entry| doc::member(entry, key))
        .and_then(doc::trimmed)
        .filter(|value| value.first() == Some(&b'"'));
    match stated {
        Some(value) => doc::push_string(out, doc::Unescaped::of(value)),
        None => out.extend_from_slice(b"\"\""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_its_name_description_and_release_date() {
        let settings =
            br#"{"catalog":{"m":{"description":"A \"model\".","release_date":"2026-09-15"}}}"#;
        let mut out = Vec::new();
        push_model(&mut out, settings, "m", true);
        assert_eq!(
            out,
            br#"{"name":"m","description":"A \"model\".","release_date":"2026-09-15"}"#
        );
    }

    #[test]
    fn a_model_with_no_entry_is_listed_with_empty_strings() {
        let mut out = Vec::new();
        push_model(&mut out, b"{}", "m", true);
        push_model(&mut out, b"", "n", false);
        assert_eq!(
            out,
            br#"{"name":"m","description":"","release_date":""},{"name":"n","description":"","release_date":""}"#
        );
    }
}
