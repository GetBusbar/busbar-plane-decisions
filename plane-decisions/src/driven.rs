// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! This plane's own vocabulary and document handling: its dialects, routes and billable classes, a
//! hook's rewrite and the caller's relayed fields. The caller's request is read in
//! [`crate::ir::request`], refusals are rendered in their dialect's envelope
//! ([`crate::dialect::refusal_body`]) and the far end's answer is read in [`crate::reading`].

use crate::codec::{CONTENT_TYPE_JSON, FIELD_CONTENT_TYPE};
use crate::doc::{self, Scratch, Unescaped};
use crate::ir::request::{valid, ModelRead, MAX_PARSE_DEPTH, MODEL};
use std::borrow::Cow;

#[cfg(test)]
use crate::reading::{count, Units};
pub use crate::reading::{FarEndReading, Source, UnreadableUsage};

/// The plane's static facts, as data.
pub mod tail {
    use crate::{ir::classify, ops};

    /// The dialects this plane speaks, in index order: `jev` ([`DIALECT_JEV`]), `nanojev`
    /// ([`DIALECT_NANOJEV`]), `gemini-decisions` ([`DIALECT_GEMINI`]) and `openai-decisions`
    /// ([`DIALECT_OPENAI`]). They are the words a member's `Target.dialect` carries.
    pub const DIALECTS: &[&str] = &["jev", "nanojev", "gemini-decisions", "openai-decisions"];

    /// The index of `jev` in [`DIALECTS`].
    pub const DIALECT_JEV: u32 = 0;

    /// The index of `nanojev` in [`DIALECTS`].
    pub const DIALECT_NANOJEV: u32 = 1;

    /// Google's native Decisions endpoint; credentials remain host-owned.
    pub const DIALECT_GEMINI: u32 = 2;

    /// OpenAI's own Decisions endpoint: route 4's wire, relayed as it came, `model` alone spliced.
    pub const DIALECT_OPENAI: u32 = 3;

    /// The billable classes, in index order, each with its unit (`UNIT_*`) and the amount one
    /// request is expected to use when none is stated (`NaN`: none): the decision count, the
    /// request fee (a count of 0 or 1), and the far end's input and output tokens.
    pub const BILLABLE_CLASSES: &[(&str, u32, f64)] = &[
        (CLASS_DECISION, busbar_plugin_abi::plane::UNIT_COUNT, 1.0),
        (CLASS_REQUEST, busbar_plugin_abi::plane::UNIT_COUNT, 1.0),
        (
            CLASS_INPUT_TOKENS,
            busbar_plugin_abi::plane::UNIT_TOKENS,
            f64::NAN,
        ),
        (
            CLASS_OUTPUT_TOKENS,
            busbar_plugin_abi::plane::UNIT_TOKENS,
            f64::NAN,
        ),
    ];

    /// The class a success's decision count is billed in: the hosted provider's `/usage/units`, the
    /// upstream's own `/execution/states` for `nanojev`, or the plane's floor of one. It is the
    /// durable string 1.5.x ledgers carry.
    pub const CLASS_DECISION: &str = "decision";

    /// The request fee class: counted `1` on a unit whose far end answered a success, so a refused
    /// or failed unit owes none.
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

    /// The routes this plane declares, `(route id, path, dialect index, op class)`. The id is
    /// what core hands back in `PlaneReq.route`; the classification route is jev's.
    pub const ROUTES: &[(u32, &str, u32, &str)] = &[
        (1, ops::PATH_SYSTEMONE, DIALECT_JEV, ops::OP_SYSTEMONE),
        (2, ops::PATH_EVALUATE, DIALECT_NANOJEV, ops::OP_EVALUATE),
        (3, classify::PATH, DIALECT_JEV, ops::OP_CLASSIFY),
        (4, ops::PATH_DECISIONS, DIALECT_GEMINI, ops::OP_DECISIONS),
    ];

    /// The claims a member's dialect is sent at, `(verb, target, dialect)`: each dialect's one decision
    /// call.
    pub const CLAIMS: &[(&str, &str, u32)] = &[
        ("POST", ops::PATH_SYSTEMONE, DIALECT_JEV),
        ("POST", ops::PATH_EVALUATE, DIALECT_NANOJEV),
        ("POST", "/v1beta/decisions", DIALECT_GEMINI),
        ("POST", ops::PATH_DECISIONS, DIALECT_OPENAI),
    ];
}

/// A protocol's index in [`tail::DIALECTS`], where this plane speaks it.
#[must_use]
pub fn dialect_of(protocol: &str) -> Option<u32> {
    tail::DIALECTS
        .iter()
        .position(|d| *d == protocol)
        .and_then(|i| u32::try_from(i).ok())
}

/// Which route core matched: its dialect and op class, where it is one of [`tail::ROUTES`].
#[must_use]
pub fn route_of(route: u32) -> Option<(u32, &'static str)> {
    tail::ROUTES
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
    tail::ROUTES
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
/// or a string holding one, or a message with no `role` that is itself an object.
fn rewrite_document(rewrite: &[u8]) -> Option<Cow<'_, [u8]>> {
    if !valid(rewrite) {
        return None;
    }
    let messages = doc::member(doc::trimmed(rewrite)?, "messages")?;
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
        Cow::Owned(sonic_rs::from_slice::<String>(quoted).ok()?.into_bytes())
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
    /// The model the document names.
    pub named: Cow<'static, str>,
}

/// A rewrite that cannot be applied, and how the plane answers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotApplied {
    /// The document names another model: REFUSED, and the kernel refuses the unit.
    Model(ModelRewritten),
    /// The rewrite has a document and the body's whole document does not parse (a member the
    /// head only skipped, carrying a bad escape or a lone surrogate): FAULT, which the kernel always
    /// answers 500 `request rewrite could not be applied`, whatever the hook's `on_error`, the body
    /// never forwarded.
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

/// How a rewrite's `model` is named in the refusal: a string by its characters, a number as it is
/// kept, anything else by its kind (its value may carry decision content).
fn describe(named: &[u8], scratch: &mut Scratch) -> Cow<'static, str> {
    match named.first() {
        Some(b'"') => Cow::Owned(sonic_rs::from_slice::<String>(named).unwrap_or_default()),
        Some(b'{') => Cow::Borrowed("<an object>"),
        Some(b'[') => Cow::Borrowed("<an array>"),
        Some(b'n') => Cow::Borrowed("null"),
        Some(b't') => Cow::Borrowed("true"),
        Some(b'f') => Cow::Borrowed("false"),
        _ => {
            scratch.out.clear();
            doc::push_number(&mut scratch.out, named);
            Cow::Owned(String::from_utf8(core::mem::take(&mut scratch.out)).unwrap_or_default())
        }
    }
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
    if let Some(named) = doc::member(document, MODEL) {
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
    // The caller's own bytes go on only where no member name repeats, at any depth: the document
    // holds the last value of each name, so an earlier duplicate it never saw would otherwise
    // reach the far end.
    if unchanged(current, document) && unique_names(body) {
        return Ok(Some(Rewrite::Unchanged));
    }
    scratch.out.clear();
    if replaced(current, document, scratch) {
        Ok(Some(Rewrite::Replaced))
    } else {
        Err(NotApplied::Fault)
    }
}

/// Whether the rewrite's `document` leaves the request object `current` as it is: the same names
/// (the `model` the document drops aside) over the same values.
fn unchanged(current: &[u8], document: &[u8]) -> bool {
    let (Some(held), Some(named)) = (doc::distinct_keys(current), doc::distinct_keys(document))
    else {
        return false;
    };
    let model = |object: &[u8]| usize::from(doc::member(object, MODEL).is_some());
    if held != named - model(document) + model(current) {
        return false;
    }
    let mut all = true;
    let walked = crate::spans::scan(document, 0, |m| {
        if !all || doc::names(Some(m.raw_key), MODEL) {
            return;
        }
        all = match (
            doc::member_raw(current, m.raw_key),
            doc::member_raw(document, m.raw_key),
        ) {
            (Some(have), Some(wanted)) => doc::same(have, wanted),
            _ => false,
        };
    });
    walked.is_some() && all
}

/// A member name where it is written, ordered by the name it spells (its escapes decoded): the
/// set of an object's names holds these, so no name is copied to be compared.
struct Spelled<'a>(&'a [u8]);

impl Ord for Spelled<'_> {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        Unescaped::of(self.0).cmp(Unescaped::of(other.0))
    }
}

impl PartialOrd for Spelled<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Spelled<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Spelled<'_> {}

/// Whether no object in the JSON value `bytes` repeats a member name (compared decoded, so an
/// escaped spelling is the same name). The value is one already known to be valid ([`valid`]);
/// an object that does not scan counts as repeating.
pub(crate) fn unique_names(bytes: &[u8]) -> bool {
    /// The most nested containers walked: the same bound every body is read to.
    fn walk(value: &[u8], depth: usize) -> bool {
        if depth > MAX_PARSE_DEPTH {
            return false;
        }
        // Only a container is walked: what kind of value this is shows in its first byte, so a
        // string or a number, however long, is not read to its end to learn it holds no names.
        match value.get(crate::spans::past_ws(value, 0)).copied() {
            Some(b'{') => {
                let mut seen = std::collections::BTreeSet::new();
                let mut sound = true;
                let walked = crate::spans::scan(value, 0, |m| {
                    if !sound {
                        return;
                    }
                    if !seen.insert(Spelled(m.raw_key)) {
                        sound = false;
                        return;
                    }
                    sound = value
                        .get(m.value_start..m.value_end)
                        .is_some_and(|inner| walk(inner, depth + 1));
                });
                walked.is_some() && sound
            }
            Some(b'[') => doc::Elems::new(value)
                .is_some_and(|mut elems| elems.all(|element| walk(element, depth + 1))),
            Some(_) => true,
            None => false,
        }
    }
    walk(bytes, 0)
}
/// [`rewritten_read`]'s request, built in `scratch`: the caller's members `document` keeps (the
/// `model` always), in the caller's order, each the caller's own bytes where its value is unchanged,
/// then the members the caller did not send, in name order. Whether it could be built.
fn replaced(current: &[u8], document: &[u8], scratch: &mut Scratch) -> bool {
    /// What a member of the caller's request becomes.
    enum Take<'d> {
        /// The caller's own bytes.
        Own,
        /// The document's value, as the document holds it.
        Wanted(&'d [u8]),
        /// Nothing: the document drops the member.
        Drop,
    }
    let (out, entries) = scratch.parts();
    out.push(b'{');
    let mut first = true;
    let mut sound = true;
    let walked = crate::spans::scan(current, 0, |m| {
        if !sound {
            return;
        }
        // Where a name repeats, the last member is the one the document holds.
        let Some((at, end)) = doc::last_value(current, m.raw_key) else {
            sound = false;
            return;
        };
        if at != m.value_start {
            return;
        }
        let own = &current[at..end];
        // The caller's bytes for an unchanged value only where no name inside it repeats (the
        // hook read the last of each); otherwise the value as the hook saw it.
        let take = if doc::names(Some(m.raw_key), MODEL) {
            Take::Own
        } else {
            match doc::member_raw(document, m.raw_key) {
                Some(wanted) if doc::same(own, wanted) && unique_names(own) => Take::Own,
                Some(wanted) => Take::Wanted(wanted),
                None => Take::Drop,
            }
        };
        if matches!(take, Take::Drop) {
            return;
        }
        if !first {
            out.push(b',');
        }
        first = false;
        doc::push_string(out, Unescaped::of(m.raw_key));
        out.push(b':');
        match take {
            Take::Own => out.extend_from_slice(own),
            Take::Wanted(wanted) => sound = doc::respell(wanted, out, entries),
            Take::Drop => {}
        }
    });
    if walked.is_none() || !sound {
        return false;
    }
    let done = doc::each_sorted(document, entries, |key, value, entries| {
        if doc::names(Some(key), MODEL) || doc::last_value(current, key).is_some() {
            return true;
        }
        if !first {
            out.push(b',');
        }
        first = false;
        doc::push_string(out, Unescaped::of(key));
        out.push(b':');
        doc::respell(value, out, entries)
    });
    out.push(b'}');
    done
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
    let (verb, target, _) = tail::CLAIMS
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
/// type) and the ones naming the hop (`host`). The credential carriers and hop-by-hop fields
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
    let fields = caller.into_iter();
    // Sized for every field the host lent: the few the plane drops are not judged twice to save
    // their bytes.
    let (mut size, mut count) = (0, 0);
    for (name, value) in fields.clone() {
        size += name.len() + value.len();
        count += 1;
    }
    let mut kept = RelayedFields {
        bytes: Vec::with_capacity(size),
        ends: Vec::with_capacity(count),
    };
    for (name, value) in fields.filter(|(name, _)| relayed(name)) {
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
