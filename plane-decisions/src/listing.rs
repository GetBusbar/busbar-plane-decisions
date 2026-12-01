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

use std::collections::BTreeMap;

use busbar_plugin_sdk::typed::plane::Sink;
use busbar_plugin_sdk::typed::Full;

use crate::{doc, spans};

/// The listing routes, `(route id, path)`: this plane's own prefix, and TypeSafe's path.
pub(crate) const ROUTES: [(u32, &str); 2] = [(5, "/busbar/decisions/v1/models"), (6, "/v1/models")];

/// Write one of a granted model's JSON strings the operator states for it: a plain JSON string in
/// place, escaped metadata re-spelled.
fn text(body: &mut Vec<u8>, entry: Option<&[u8]>, key: &str) {
    let stated = entry
        .and_then(|entry| doc::member(entry, key))
        .and_then(doc::trimmed)
        .filter(|value| value.first() == Some(&b'"'));
    let value = stated.unwrap_or(br#""""#);
    if value.contains(&b'\\') {
        doc::push_string(body, doc::Unescaped::of(value));
    } else {
        body.extend_from_slice(value);
    }
}

/// Write one BODY, built in `body` (the instance's reused listing buffer, cleared here). The SDK
/// checks the full record against the host's limit before it is copied to the output.
pub(crate) fn write_body<'n>(
    out: &mut impl Sink,
    settings: &[u8],
    names: impl Iterator<Item = &'n str> + Clone,
    body: &mut Vec<u8>,
) -> Result<(), Full> {
    let mut granted: BTreeMap<&str, Option<&[u8]>> = BTreeMap::new();
    for name in names.clone() {
        granted.insert(name, None);
    }
    if !granted.is_empty() {
        if let Some(catalog) = doc::member(settings, "catalog") {
            let _ = spans::scan(catalog, 0, |field| {
                if let Some(name) = doc::text(field.raw_key) {
                    if let Some(entry) = granted.get_mut(name.as_ref()) {
                        *entry = catalog.get(field.value_start..field.value_end);
                    }
                }
            });
        }
    }
    body.clear();
    body.extend_from_slice(br#"{"models":["#);
    for (i, name) in names.enumerate() {
        if i != 0 {
            body.push(b',');
        }
        let entry = granted.get(name).copied().flatten();
        body.extend_from_slice(br#"{"name":"#);
        doc::push_string(body, name.bytes());
        body.extend_from_slice(br#","description":"#);
        text(body, entry, "description");
        body.extend_from_slice(br#","release_date":"#);
        text(body, entry, "release_date");
        body.push(b'}');
    }
    body.extend_from_slice(b"]}");
    let written = out.body(body);
    body.clear();
    written
}

#[cfg(test)]
#[path = "tests/listing.rs"]
mod tests;
