// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! This plane's own vocabulary and document handling: its dialects, routes and billable classes, a
//! hook's rewrite and the caller's relayed fields. The caller's request is read in
//! [`crate::ir::request`], refusals are rendered in their dialect's envelope
//! ([`crate::dialect::refusal_body`]) and the far end's answer is read in [`crate::reading`].

use crate::codec::{CONTENT_TYPE_JSON, FIELD_CONTENT_TYPE};
use crate::doc::{self, ObjectIndex, Scratch, Spelled, Unescaped};
use crate::ir::request::{valid, ModelRead, MAX_PARSE_DEPTH};
use std::borrow::Cow;
use std::ops::Range;

#[cfg(test)]
use crate::reading::{count, Units};
pub use crate::reading::{FarEndReading, Source, UnreadableUsage};

/// The plane's static facts, as data.
pub mod tail {
    /// The billable classes (the generic ledger's things), in index order: the decision count, the
    /// request fee (a count of 0 or 1), and the far end's input and output tokens.
    pub const BILLABLE_CLASSES: &[&str] = &[
        CLASS_DECISION,
        CLASS_REQUEST,
        CLASS_INPUT_TOKENS,
        CLASS_OUTPUT_TOKENS,
    ];

    /// The class a success's decision count is billed in: the hosted provider's `/usage/units`, the
    /// upstream's own `/execution/states` for `nanojev`, or none (an absent count is stated unread). It is the
    /// durable string the ledger carries.
    pub const CLASS_DECISION: &str = "decision";

    /// The request fee class: one on a successful legacy decision. Native-token responses and
    /// failed units do not incur this fee.
    pub const CLASS_REQUEST: &str = "request";

    /// The far end's input tokens, where its answer reports them (`/usage/input_tokens`).
    const CLASS_INPUT_TOKENS: &str = "input_tokens";

    /// The far end's output tokens, where its answer reports them (`/usage/output_tokens`).
    const CLASS_OUTPUT_TOKENS: &str = "output_tokens";

    /// The index of [`CLASS_DECISION`] in [`BILLABLE_CLASSES`].
    pub const CLASS_DECISION_INDEX: u32 = 0;

    /// The index of [`CLASS_REQUEST`] in [`BILLABLE_CLASSES`].
    pub const CLASS_FEE_INDEX: u32 = 1;

    /// The index of `CLASS_INPUT_TOKENS` in [`BILLABLE_CLASSES`].
    pub const CLASS_INPUT_TOKENS_INDEX: u32 = 2;

    /// The index of `CLASS_OUTPUT_TOKENS` in [`BILLABLE_CLASSES`].
    pub const CLASS_OUTPUT_TOKENS_INDEX: u32 = 3;

    /// The token classes (the classes of [`BILLABLE_CLASSES`] past `decision` and `request`), in index order: the members
    /// of the one unit sum this plane declares.
    pub const TOKEN_CLASSES: [&str; 2] = [CLASS_INPUT_TOKENS, CLASS_OUTPUT_TOKENS];

    /// The one unit sum this plane declares (D_LEDGER_SUM): the count of its two token classes
    /// together, a unit in the same list as the classes, priced, limited and budgeted under this
    /// name. `decision` and `request` are units already, as classes.
    pub const TOKENS_SUM: &str = "tokens";
}

/// A protocol's index in [`crate::dialect::DIALECTS`], where this plane speaks it.
#[must_use]
pub fn dialect_of(protocol: &str) -> Option<u32> {
    crate::dialect::DIALECTS
        .iter()
        .position(|d| *d == protocol)
        .and_then(|i| u32::try_from(i).ok())
}

/// Which route core matched: its dialect and op class, where it is one of
/// [`crate::dialect::ROUTES`].
#[must_use]
pub fn route_of(route: u32) -> Option<(u32, &'static str)> {
    crate::dialect::ROUTES
        .iter()
        .find(|(id, ..)| *id == route)
        .map(|(_, _, dialect, op)| (*dialect, *op))
}

/// The dialect whose route `path` names (a query is not the path), where one does.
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

/// A request target's path: the target up to its query, if it has one.
fn path_of(target: &str) -> &str {
    target.split_once('?').map_or(target, |(path, _)| path)
}

/// The characters of a request document, as the hook view counts them: every byte that begins
/// one. The request is UTF-8 by the time it is counted ([`crate::ir::request::read_model`]).
#[must_use]
pub fn chars_of(request: &[u8]) -> usize {
    request.iter().filter(|b| **b & 0xC0 != 0x80).count()
}

/// The document a request-stage hook's rewrite names (the rewrite JSON, `{"messages": [...],
/// "tools": [...]}`, as the kernel hands it): the last message whose `content` is a JSON object,
/// or a string holding one. An object without either `content` or `role` supplies the document
/// directly. A `content` field always identifies a wrapper, including on a roleless entry.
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

/// The text the string `quoted` spells, where it is a JSON document whose root is an object.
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

/// A rewrite the plane will not apply: its document names a top-level `model` other than the model
/// the request is routed over. The model is no rewritable member (a rewrite never switches the
/// provider a request goes to); the plane REFUSES it, and the kernel refuses the unit, never
/// forwarding the body un-rewritten (IF section 8.6, `rewrite`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRewritten {
    /// The prefix of the model name to log, or a marker for its kind.
    pub named: Cow<'static, str>,
}

/// A rewrite that cannot be applied, and how the plane answers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotApplied {
    /// The document names another model: REFUSED, and the kernel refuses the unit.
    Model(ModelRewritten),
    /// The document cannot be rewritten. The plane returns an invalid-input refusal
    /// before the candidate body is sent.
    Fault,
}

/// What an applied rewrite leaves of the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rewrite {
    /// The caller's own bytes are the request.
    Unchanged,
    /// The request is what the [`Scratch`] holds.
    Replaced,
}

/// How a rewrite's validated model is logged: the first 64 decoded characters of a string or
/// normalized number, or a marker for its kind (its value may carry decision content).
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

/// A rewrite applied in the dialect: the rewrite's document ([`rewrite_document`]) replaces the
/// request wholesale. Where it changes the request, the new request is built in `scratch`.
/// `caller_model` is the model the caller's request names, as its one read found it: a rewrite
/// may name it, or the `routed` entry, and no other. A body that does not parse is a FAULT.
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
    let (out, entries) = scratch.parts();
    let base = entries.len();
    let current = ObjectIndex::with_source(current, entries).ok_or(NotApplied::Fault)?;
    let end = entries.len();
    let result = apply_document(&current, &document, base..end, out, entries);
    entries.truncate(base);
    result.map(Some)
}

/// Whether no object in the JSON value `bytes` repeats a member name (compared decoded, so an
/// escaped spelling is the same name). The value is one already known to be valid ([`valid`]);
/// an object that does not scan counts as repeating.
pub(crate) fn unique_names(bytes: &[u8]) -> bool {
    use crate::spans::{past_ws, string_end, value_end};
    /// One past the value at `at` when no object in it repeats a name. Each container is walked
    /// once, its members' ends found by walking them: a nested value is never skipped over first
    /// and walked again, so the work is the document's length, however deep it nests. The most
    /// nested containers walked is the same bound every body is read to.
    fn walk(b: &[u8], at: usize, depth: usize) -> Option<usize> {
        if depth > MAX_PARSE_DEPTH {
            return None;
        }
        let start = past_ws(b, at);
        match b.get(start)? {
            b'{' => {
                let mut seen = std::collections::BTreeSet::new();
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
            // A string or a number holds no names: it is passed by its own end alone.
            _ => value_end(b, start),
        }
    }
    walk(bytes, 0, 0).is_some()
}

/// Keep the caller's document as written where it is unchanged and has no repeated names. A
/// replacement writes the retained members (including `model`) in the caller's last-occurrence
/// order, then adds the members the caller did not send, in decoded name order.
fn apply_document(
    current: &ObjectIndex<'_>,
    document: &ObjectIndex<'_>,
    source: Range<usize>,
    out: &mut Vec<u8>,
    entries: &mut Vec<doc::Entry>,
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
        let entry = entries[at];
        let (key, own) = current.member(entry);
        if !current.unique() && current.last(key) != Some(entry) {
            continue;
        }
        let model = is_model(key);
        let take = if model {
            Take::Own
        } else {
            match document.get(key) {
                Some(wanted) if doc::same(own, wanted) && unique_names(own) => Take::Own,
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
            for &prior in &entries[base..at] {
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
                if !doc::respell(wanted, out, entries) {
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
        if !doc::respell(value, out, entries) {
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

/// The request bound for the far end, answered to an ATTEMPT piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FarEndRequest {
    /// The verb, explicit.
    pub verb: &'static str,
    /// The target, explicit.
    pub target: &'static str,
    /// The dialect fields. The credential is never the plane's: core adds it from the provider's
    /// own `auth` binding.
    pub fields: [(&'static str, &'static [u8]); 1],
}

/// Answer an ATTEMPT piece of a unit of `dialect`: the same request on every attempt, whichever
/// member the kernel picked, at the verb and path of the dialect's claim; `None` for a dialect no
/// claim names.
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

/// THE CALLER FIELDS THE FAR END NEVER RECEIVES: the ones the plane writes itself (the document
/// type), the one naming the hop (`host`), and `accept-encoding` so the body stays readable. The credential carriers and hop-by-hop fields
/// (core's never-kept set) never reach the plane: busbar keeps
/// them off every arrival.
pub(crate) const NOT_RELAYED: &[&str] = &[FIELD_CONTENT_TYPE, "host", "accept-encoding"];

/// The caller's fields the far end receives, held in one buffer per unit: each field's name
/// (lowercased) and value, back to back, and where each ends.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelayedFields {
    bytes: Vec<u8>,
    /// Per field, `(end of its name, end of its value)` in `bytes`.
    ends: Vec<(usize, usize)>,
}

impl RelayedFields {
    /// Every field, `(name, value)`, in the caller's order.
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], &[u8])> + '_ {
        let mut from = 0;
        self.ends.iter().map(move |&(name, value)| {
            let field = (&self.bytes[from..name], &self.bytes[name..value]);
            from = value;
            field
        })
    }
}

/// Whether the caller's field `name` reaches the far end.
fn relayed(name: &[u8]) -> bool {
    #[cfg(test)]
    crate::counts::bump(&crate::counts::FIELD_JUDGEMENTS);
    !NOT_RELAYED
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n.as_bytes()))
}

/// The caller's fields the far end receives, in the order the caller sent them, a repeated name
/// keeping every value: every field the host lent but [`NOT_RELAYED`]'s (a same-dialect relay
/// passes every header but the governed set; busbar keeps the credential carriers off the arrival).
/// Each field is judged once.
#[must_use]
pub fn relayed_fields<'f, I>(caller: I) -> RelayedFields
where
    I: IntoIterator<Item = (&'f [u8], &'f [u8])>,
    I::IntoIter: Clone,
{
    let mut fields = caller.into_iter();
    let Some((first_name, first_value)) = fields.find(|(name, _)| relayed(name)) else {
        return RelayedFields::default();
    };
    // Sized for the first surviving field and the remaining fields: requests carrying only
    // filtered headers allocate nothing, and each field is still judged once.
    let (mut size, mut count) = (first_name.len() + first_value.len(), 1);
    for (name, value) in fields.clone() {
        size += name.len() + value.len();
        count += 1;
    }
    let mut kept = RelayedFields {
        bytes: Vec::with_capacity(size),
        ends: Vec::with_capacity(count),
    };
    for (name, value) in
        std::iter::once((first_name, first_value)).chain(fields.filter(|(name, _)| relayed(name)))
    {
        kept.bytes.extend(name.iter().map(u8::to_ascii_lowercase));
        let name_end = kept.bytes.len();
        kept.bytes.extend_from_slice(value);
        kept.ends.push((name_end, kept.bytes.len()));
    }
    kept
}

#[cfg(test)]
#[path = "tests/driven.rs"]
mod tests;
