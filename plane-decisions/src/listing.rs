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

use busbar_plugin_sdk::typed::Full;
use busbar_plugin_sdk::typed::plane::Sink;

use crate::doc;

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

/// The operator's catalog, indexed once when the plane opens ([`crate::cold::catalog`]): each
/// member's `,"description":..,"release_date":..` as a listing writes it after the name.
pub(crate) type Catalog = BTreeMap<String, Vec<u8>>;

/// A member's catalog `entry` (absent: empty strings) as the tail a listing writes after its name.
pub(crate) fn entry_tail(entry: Option<&[u8]>, body: &mut Vec<u8>) {
    body.extend_from_slice(br#","description":"#);
    text(body, entry, "description");
    body.extend_from_slice(br#","release_date":"#);
    text(body, entry, "release_date");
}

/// Write one BODY, built in `body` (a reused listing buffer, cleared here) from the `catalog`
/// index, never a scan of the settings. The SDK checks the full record against the host's limit
/// before it is copied to the output.
pub(crate) fn write_body<'n>(
    out: &mut impl Sink,
    catalog: &Catalog,
    names: impl Iterator<Item = &'n str>,
    body: &mut Vec<u8>,
) -> Result<(), Full> {
    body.clear();
    body.extend_from_slice(br#"{"models":["#);
    for (i, name) in names.enumerate() {
        if i != 0 {
            body.push(b',');
        }
        body.extend_from_slice(br#"{"name":"#);
        doc::push_string(body, name.bytes());
        match catalog.get(name) {
            Some(tail) => body.extend_from_slice(tail),
            None => entry_tail(None, body),
        }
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
