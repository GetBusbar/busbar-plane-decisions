// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Model listing in TypeSafe OpenAPI 0.2.0 `ModelMetadataList` format (`GET /v1/models` and
//! `GET /busbar/decisions/v1/models`). Members without a `catalog:` entry emit empty strings.

use std::collections::BTreeMap;

use busbar_plugin_sdk::typed::plane::Sink;
use busbar_plugin_sdk::typed::Full;

use crate::doc;

pub(crate) const ROUTES: [(u32, &str); 2] = [(5, "/busbar/decisions/v1/models"), (6, "/v1/models")];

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

/// Open-time catalog index mapping member name to pre-rendered `,"description":..,"release_date":..`.
pub(crate) type Catalog = BTreeMap<String, Vec<u8>>;

pub(crate) fn entry_tail(entry: Option<&[u8]>, body: &mut Vec<u8>) {
    body.extend_from_slice(br#","description":"#);
    text(body, entry, "description");
    body.extend_from_slice(br#","release_date":"#);
    text(body, entry, "release_date");
}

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
