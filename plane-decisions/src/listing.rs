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

use std::borrow::Cow;
use std::collections::BTreeMap;

use busbar_plugin_sdk::typed::plane::Sink;
use busbar_plugin_sdk::typed::Full;

use crate::{doc, spans};

/// The listing routes, `(route id, path)`: this plane's own prefix, and TypeSafe's path.
pub(crate) const ROUTES: [(u32, &str); 2] = [(5, "/busbar/decisions/v1/models"), (6, "/v1/models")];

/// A granted model's escaped name and the two JSON strings the operator states for it.
struct Model<'a> {
    head: Vec<u8>,
    description: Cow<'a, [u8]>,
    release_date: Cow<'a, [u8]>,
}

impl<'a> Model<'a> {
    fn new(name: &str, entry: Option<&'a [u8]>) -> Self {
        let mut head = Vec::new();
        head.extend_from_slice(br#"{"name":"#);
        doc::push_string(&mut head, name.bytes());
        head.extend_from_slice(br#","description":"#);
        Self {
            head,
            description: text(entry, "description"),
            release_date: text(entry, "release_date"),
        }
    }
}

/// Borrow plain JSON strings in place. Re-spell escaped metadata once per distinct granted name.
fn text<'a>(entry: Option<&'a [u8]>, key: &str) -> Cow<'a, [u8]> {
    let stated = entry
        .and_then(|entry| doc::member(entry, key))
        .and_then(doc::trimmed)
        .filter(|value| value.first() == Some(&b'"'));
    let value = stated.unwrap_or(br#""""#);
    if !value.contains(&b'\\') {
        return Cow::Borrowed(value);
    }
    let mut escaped = Vec::new();
    doc::push_string(&mut escaped, doc::Unescaped::of(value));
    Cow::Owned(escaped)
}

/// Write one BODY. Repeated grants contribute slice descriptors, so the SDK can check the full
/// record against the host's limit before any metadata is copied to the output.
pub(crate) fn write_body(out: &mut impl Sink, settings: &[u8], names: &[&str]) -> Result<(), Full> {
    let mut granted: BTreeMap<&str, Option<&[u8]>> = BTreeMap::new();
    for &name in names {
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
    let mut models = BTreeMap::new();
    for (name, entry) in granted {
        models.insert(name, Model::new(name, entry));
    }
    let mut parts: Vec<&[u8]> = vec![br#"{"models":["#];
    for (i, name) in names.iter().enumerate() {
        if i != 0 {
            parts.push(b",");
        }
        let model = &models[name];
        parts.push(&model.head);
        parts.push(&model.description);
        parts.push(br#","release_date":"#);
        parts.push(&model.release_date);
        parts.push(b"}");
    }
    parts.push(b"]}");
    out.body_parts(&parts)
}

#[cfg(test)]
#[path = "tests/listing.rs"]
mod tests;
