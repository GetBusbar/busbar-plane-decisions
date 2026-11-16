// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Plane vocabulary, billable classes, hook rewrites, and relayed header filtering.

use crate::codec::{CONTENT_TYPE_JSON, FIELD_CONTENT_TYPE};
use crate::doc::{self, ObjectIndex, Scratch, Spelled, Unescaped};
use crate::ir::request::{valid, ModelRead, MAX_PARSE_DEPTH};
use std::borrow::Cow;
use std::ops::Range;

#[cfg(test)]
use crate::reading::{count, Units};
pub use crate::reading::{FarEndReading, Source, UnreadableUsage};

/// Static ledger class vocabulary for the decisions plane.
pub mod tail {
    /// Billable ledger classes in index order.
    pub const BILLABLE_CLASSES: &[&str] = &[
        CLASS_DECISION,
        CLASS_REQUEST,
        CLASS_INPUT_TOKENS,
        CLASS_OUTPUT_TOKENS,
    ];

    /// Durable decision-count ledger class.
    pub const CLASS_DECISION: &str = "decision";

    /// Per-request fee class (incurred once on successful legacy decisions).
    pub const CLASS_REQUEST: &str = "request";

    const CLASS_INPUT_TOKENS: &str = "input_tokens";
    const CLASS_OUTPUT_TOKENS: &str = "output_tokens";

    /// Index of [`CLASS_DECISION`] in [`BILLABLE_CLASSES`].
    pub const CLASS_DECISION_INDEX: u32 = 0;

    /// Index of [`CLASS_REQUEST`] in [`BILLABLE_CLASSES`].
    pub const CLASS_FEE_INDEX: u32 = 1;

    /// Index of `input_tokens` in [`BILLABLE_CLASSES`].
    pub const CLASS_INPUT_TOKENS_INDEX: u32 = 2;

    /// Index of `output_tokens` in [`BILLABLE_CLASSES`].
    pub const CLASS_OUTPUT_TOKENS_INDEX: u32 = 3;

    /// Token ledger classes aggregated into [`TOKENS_SUM`].
    pub const TOKEN_CLASSES: [&str; 2] = [CLASS_INPUT_TOKENS, CLASS_OUTPUT_TOKENS];

    /// Ledger sum combining input and output token classes.
    pub const TOKENS_SUM: &str = "tokens";
}

/// Returns the [`crate::dialect::DIALECTS`] index for `protocol`.
#[must_use]
pub fn dialect_of(protocol: &str) -> Option<u32> {
    crate::dialect::DIALECTS
        .iter()
        .position(|d| *d == protocol)
        .and_then(|i| u32::try_from(i).ok())
}

/// Returns `(dialect_index, op_class)` for a declared route id.
#[must_use]
pub fn route_of(route: u32) -> Option<(u32, &'static str)> {
    crate::dialect::ROUTES
        .iter()
        .find(|(id, ..)| *id == route)
        .map(|(_, _, dialect, op)| (*dialect, *op))
}

/// Returns the dialect index for a route path (ignoring any query string).
#[must_use]
pub fn dialect_at(path: &str) -> Option<u32> {
    #[cfg(test)]
    crate::counts::bump(&crate::counts::DIALECT_LOOKUPS);
    let path = path_of(path);
    crate::dialect::ROUTES
        .iter()
        .find(|(_, p, ..)| *p == path)
        .map(|(_, _, dialect, _)| *dialect)
}

fn path_of(target: &str) -> &str {
    target.split_once('?').map_or(target, |(path, _)| path)
}

/// Counts UTF-8 scalar values in a validated request document.
#[must_use]
pub fn chars_of(request: &[u8]) -> usize {
    request.iter().filter(|b| **b & 0xC0 != 0x80).count()
}

// Extracts the last JSON object from `messages` (unwrapping `content`, or using roleless objects directly).
fn rewrite_document(rewrite: &[u8]) -> Option<Cow<'_, [u8]>> {
    if !valid(rewrite) {
        return None;
    }
    let messages = doc::member_raw(doc::trimmed(rewrite)?, br#""messages""#)?;
    let mut document = None;
    for message in doc::Elems::new(messages)? {
        let candidate = match message.first() {
            Some(b'{') => match doc::member(message, "content") {
                Some(content) => content,
                None if doc::member(message, "role").is_none() => message,
                None => continue,
            },
            _ => message,
        };
        let resolved = match candidate.first() {
            Some(b'{') => Some(Cow::Borrowed(candidate)),
            Some(b'"') => text_object(candidate),
            _ => None,
        };
        if resolved.is_some() {
            document = resolved;
        }
    }
    document
}

fn text_object(quoted: &[u8]) -> Option<Cow<'_, [u8]>> {
    let inner = quoted.get(1..quoted.len().checked_sub(1)?)?;
    let text = if inner.contains(&b'\\') {
        Cow::Owned(
            busbar_plugin_sdk::json::parse::<String>(quoted)
                .ok()?
                .into_bytes(),
        )
    } else {
        Cow::Borrowed(inner)
    };
    (valid(&text) && doc::trimmed(&text)?.first() == Some(&b'{')).then_some(text)
}

/// Rejected hook rewrite that attempted to change the routed `model`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRewritten {
    /// Bounded prefix of the rewritten model value, or a kind marker, for logging.
    pub named: Cow<'static, str>,
}

/// Reason a hook rewrite could not be applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotApplied {
    /// Rewrite changed `model`, which is forbidden so hooks cannot switch providers.
    Model(ModelRewritten),
    /// Rewrite payload or original body was invalid.
    Fault,
}

/// Outcome of applying a hook rewrite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rewrite {
    /// Original request bytes are unchanged.
    Unchanged,
    /// Rewritten request bytes were written to [`Scratch`].
    Replaced,
}

// Truncates the logged model value to 64 chars so decision payloads cannot flood logs.
fn describe(named: &[u8], scratch: &mut Scratch) -> Cow<'static, str> {
    const MAX_CHARS: usize = 64;
    let prefix = &mut scratch.out;
    match named.first() {
        Some(b'{') => return Cow::Borrowed("<an object>"),
        Some(b'[') => return Cow::Borrowed("<an array>"),
        Some(b'n') => return Cow::Borrowed("null"),
        Some(b't') => return Cow::Borrowed("true"),
        Some(b'f') => return Cow::Borrowed("false"),
        Some(b'"') => {
            prefix.clear();
            let mut chars = 0;
            for byte in Unescaped::of(named) {
                // Count UTF-8 leading bytes so that the last character includes its continuation bytes.
                chars += usize::from(byte & 0xC0 != 0x80);
                if chars > MAX_CHARS {
                    break;
                }
                prefix.push(byte);
            }
        }
        _ => {
            prefix.clear();
            // Normalizing an exponent can insert a plus sign.
            prefix.reserve(named.len().saturating_add(1).min(MAX_CHARS));
            doc::put_number(named, &mut |piece| {
                let len = piece.len().min(MAX_CHARS - prefix.len());
                prefix.extend_from_slice(&piece[..len]);
            });
        }
    }
    Cow::Owned(String::from_utf8(core::mem::take(prefix)).unwrap_or_default())
}

const MODEL_KEY: &[u8] = br#""model""#;

fn is_model(key: &[u8]) -> bool {
    Spelled(key) == Spelled(MODEL_KEY)
}

/// Applies a hook rewrite into `scratch`, refusing any rewrite that alters the routed `model`.
pub fn rewritten_read(
    body: &[u8],
    caller_model: Option<&ModelRead>,
    rewrite: &[u8],
    routed: &str,
    scratch: &mut Scratch,
) -> Result<Option<Rewrite>, NotApplied> {
    if !valid(body) {
        return Err(NotApplied::Fault);
    }
    let current = doc::trimmed(body).filter(|root| root.first() == Some(&b'{'));
    let Some(text) = rewrite_document(rewrite) else {
        return Ok(None);
    };
    let Some(document) = doc::trimmed(&text) else {
        return Ok(None);
    };
    let document = ObjectIndex::new(document).ok_or(NotApplied::Fault)?;
    if let Some(named) = document.get(MODEL_KEY) {
        let same = doc::names(Some(named), routed)
            || match caller_model {
                Some(ModelRead::Text(text)) => doc::names(Some(named), text),
                Some(ModelRead::NotText) => named == b"null",
                None => false,
            };
        if !same {
            return Err(NotApplied::Model(ModelRewritten {
                named: describe(named, scratch),
            }));
        }
    }
    let Some(current) = current else {
        return Ok(None);
    };
    let (out, work) = scratch.parts();
    let base = work.entries.len();
    let current = ObjectIndex::with_source(current, &mut work.entries).ok_or(NotApplied::Fault)?;
    let end = work.entries.len();
    let result = apply_document(&current, &document, base..end, out, work);
    work.entries.truncate(base);
    result.map(Some)
}

/// Returns true if no JSON object in validated `bytes` repeats a decoded member name.
pub(crate) fn unique_names(bytes: &[u8]) -> bool {
    use crate::spans::{past_ws, string_end, value_end};
    // Single-pass recursion avoids quadratic rescanning of nested containers.
    fn walk(b: &[u8], at: usize, depth: usize) -> Option<usize> {
        if depth > MAX_PARSE_DEPTH {
            return None;
        }
        let start = past_ws(b, at);
        match b.get(start)? {
            b'{' => {
                let mut seen = doc::SmallSet::new();
                let mut i = past_ws(b, start + 1);
                if b.get(i) == Some(&b'}') {
                    return Some(i + 1);
                }
                loop {
                    let key_end = string_end(b, i)?;
                    if !seen.insert(Spelled(b.get(i..key_end)?)) {
                        return None;
                    }
                    i = past_ws(b, key_end);
                    if b.get(i) != Some(&b':') {
                        return None;
                    }
                    i = past_ws(b, walk(b, i + 1, depth + 1)?);
                    match b.get(i)? {
                        b',' => i = past_ws(b, i + 1),
                        b'}' => return Some(i + 1),
                        _ => return None,
                    }
                }
            }
            b'[' => {
                let mut i = past_ws(b, start + 1);
                if b.get(i) == Some(&b']') {
                    return Some(i + 1);
                }
                loop {
                    i = past_ws(b, walk(b, i, depth + 1)?);
                    match b.get(i)? {
                        b',' => i = past_ws(b, i + 1),
                        b']' => return Some(i + 1),
                        _ => return None,
                    }
                }
            }
            _ => value_end(b, start),
        }
    }
    walk(bytes, 0, 0).is_some()
}

// Preserves original bytes when unchanged with unique keys; otherwise preserves caller last-occurrence
// order for retained members and appends new members in decoded key order.
fn apply_document(
    current: &ObjectIndex<'_>,
    document: &ObjectIndex<'_>,
    source: Range<usize>,
    out: &mut Vec<u8>,
    work: &mut doc::Work,
) -> Result<Rewrite, NotApplied> {
    enum Take<'d> {
        Own,
        Wanted(&'d [u8]),
        Drop,
    }

    let non_model_count =
        |object: &ObjectIndex<'_>| object.len() - usize::from(object.get(MODEL_KEY).is_some());
    let mut unchanged = current.unique() && non_model_count(current) == non_model_count(document);
    let mut first = true;
    if !unchanged {
        out.clear();
        out.push(b'{');
    }
    let base = source.start;
    for at in source {
        let entry = work.entries[at];
        let (key, own) = current.member(entry);
        if !current.unique() && current.last(key) != Some(entry) {
            continue;
        }
        let model = is_model(key);
        let take = if model {
            Take::Own
        } else {
            match document.get(key) {
                Some(wanted) if doc::same(own, wanted, work) && unique_names(own) => Take::Own,
                Some(wanted) => Take::Wanted(wanted),
                None => Take::Drop,
            }
        };
        if unchanged {
            // The caller's model stays in a replacement. Forwarding the entire original
            // document still requires unique names throughout, including inside that value.
            if matches!(take, Take::Own) && (!model || unique_names(own)) {
                continue;
            }
            unchanged = false;
            out.clear();
            out.push(b'{');
            // The earlier members already qualified for forwarding. Write their values as-is
            // before processing the first changed member.
            for &prior in &work.entries[base..at] {
                let (key, own) = current.member(prior);
                write_key(out, &mut first, key);
                out.extend_from_slice(own);
            }
        }
        match take {
            Take::Own => {
                write_key(out, &mut first, key);
                out.extend_from_slice(own);
            }
            Take::Wanted(wanted) => {
                write_key(out, &mut first, key);
                if !doc::respell(wanted, out, work) {
                    return Err(NotApplied::Fault);
                }
            }
            Take::Drop => {}
        }
    }
    if unchanged {
        return Ok(Rewrite::Unchanged);
    }
    for (key, value) in document.sorted() {
        if is_model(key) || current.last(key).is_some() {
            continue;
        }
        write_key(out, &mut first, key);
        if !doc::respell(value, out, work) {
            return Err(NotApplied::Fault);
        }
    }
    out.push(b'}');
    Ok(Rewrite::Replaced)
}

fn write_key(out: &mut Vec<u8>, first: &mut bool, key: &[u8]) {
    if !*first {
        out.push(b',');
    }
    *first = false;
    doc::push_string(out, Unescaped::of(key));
    out.push(b':');
}

/// Static upstream request template for a dialect attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FarEndRequest {
    /// HTTP method.
    pub verb: &'static str,
    /// Upstream target path.
    pub target: &'static str,
    /// Plane-owned headers (credentials are injected by core from the provider `auth` binding).
    pub fields: [(&'static str, &'static [u8]); 1],
}

/// Returns the static upstream request template for `dialect`.
#[must_use]
pub fn attempt_request(dialect: u32) -> Option<FarEndRequest> {
    let (verb, target, _) = crate::dialect::CLAIMS
        .iter()
        .copied()
        .find(|(_, _, d)| *d == dialect)?;
    Some(FarEndRequest {
        verb,
        target,
        fields: [(FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)],
    })
}

// Plane-stripped headers (`accept-encoding` is dropped so relayed responses remain scannable).
pub(crate) const NOT_RELAYED: &[&str] = &[FIELD_CONTENT_TYPE, "host", "accept-encoding"];

/// Filtered caller headers stored contiguously in a single buffer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelayedFields {
    bytes: Vec<u8>,
    ends: Vec<(usize, usize)>,
}

impl RelayedFields {
    /// Iterates over `(lowercased_name, value)` pairs in arrival order.
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], &[u8])> + '_ {
        let mut from = 0;
        self.ends.iter().map(move |&(name, value)| {
            let field = (&self.bytes[from..name], &self.bytes[name..value]);
            from = value;
            field
        })
    }
}

fn relayed(name: &[u8]) -> bool {
    #[cfg(test)]
    crate::counts::bump(&crate::counts::FIELD_JUDGEMENTS);
    !NOT_RELAYED
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n.as_bytes()))
}

fn push_relayed(kept: &mut RelayedFields, name: &[u8], value: &[u8]) {
    kept.bytes.extend(name.iter().map(u8::to_ascii_lowercase));
    let name_end = kept.bytes.len();
    kept.bytes.extend_from_slice(value);
    kept.ends.push((name_end, kept.bytes.len()));
}

/// Filters caller headers for direct relay, preserving order and duplicates, judging each header once.
#[must_use]
pub fn relayed_fields<'f, I>(caller: I) -> RelayedFields
where
    I: IntoIterator<Item = (&'f [u8], &'f [u8])>,
{
    let mut fields = caller.into_iter();
    let Some((first_name, first_value)) = fields.find(|(name, _)| relayed(name)) else {
        return RelayedFields::default();
    };
    let Some((second_name, second_value)) = fields.find(|(name, _)| relayed(name)) else {
        let mut kept = RelayedFields {
            bytes: Vec::with_capacity(first_name.len() + first_value.len()),
            ends: Vec::with_capacity(1),
        };
        push_relayed(&mut kept, first_name, first_value);
        return kept;
    };
    let remaining = fields.size_hint().0;
    let mut kept = RelayedFields {
        bytes: Vec::with_capacity(
            first_name.len()
                + first_value.len()
                + second_name.len()
                + second_value.len()
                + remaining.saturating_mul(32),
        ),
        ends: Vec::with_capacity(2 + remaining),
    };
    push_relayed(&mut kept, first_name, first_value);
    push_relayed(&mut kept, second_name, second_value);
    for (name, value) in fields {
        if relayed(name) {
            push_relayed(&mut kept, name, value);
        }
    }
    kept
}

#[cfg(test)]
#[path = "tests/driven.rs"]
mod tests;
