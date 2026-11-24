// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! This plane's own vocabulary and document handling: its dialects, routes and billable classes, the
//! request body read for its model, the `upstream_model` splice, a hook's rewrite, the caller's relayed
//! fields and the refusal envelopes. The far end's answer is read in [`crate::reading`].

use crate::codec::{self, CONTENT_TYPE_JSON, FIELD_CONTENT_TYPE};
use crate::doc::{self, Scratch, Unescaped};
use std::borrow::Cow;
use std::collections::BTreeSet;

#[cfg(test)]
use crate::reading::{count, Units};
pub use crate::reading::{FarEndReading, Source, UnreadableUsage};

/// The plane's static facts, as data.
pub mod tail {
    use crate::{classification, ops};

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
        (3, classification::PATH, DIALECT_JEV, ops::OP_CLASSIFY),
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

/// Why a request body is refused before it is forwarded. Which model serves it is core's: this plane
/// only refuses a body it cannot read or whose `model` names nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unrouted {
    /// The request's `model` is the empty string: a model that is empty is none.
    NotAName,
    /// The request's `model` is not a string: a body the request schema does not admit.
    NotAString,
    /// The body is no JSON document this plane reads: malformed, or nested past the parse depth
    /// ([`MAX_PARSE_DEPTH`]).
    Unparsable,
}

impl Unrouted {
    /// Jev reports a body its request schema does not admit (no JSON, or a `model` that is no
    /// string) as a request validation failure, 422 `HTTPValidationError`, and an empty name as an
    /// application refusal, 400 (TypeSafe's published OpenAPI 0.2.0). Nanojev's server answers every
    /// malformed request 400.
    #[must_use]
    pub fn status_in(&self, dialect: u32) -> u16 {
        if dialect == tail::DIALECT_JEV && *self != Self::NotAName {
            422
        } else {
            400
        }
    }

    /// The words the caller reads, in the dialect's error shape ([`refusal_body`]).
    #[must_use]
    pub const fn text(&self) -> &'static str {
        match self {
            Self::NotAName => MISSING_MODEL,
            Self::NotAString => MODEL_NOT_A_STRING,
            Self::Unparsable => UNPARSABLE,
        }
    }
}

/// The words a body that cannot be parsed is refused in.
pub(crate) const UNPARSABLE: &str = "We could not parse the JSON body of your request.";

/// The words a request with an empty `model` is refused in, at 400.
pub(crate) const MISSING_MODEL: &str = "Missing required parameter: 'model'.";

/// The words a request whose `model` is no string is refused in.
pub(crate) const MODEL_NOT_A_STRING: &str = "The request's 'model' must be a string.";

/// The parse depth a body is read to: a body nested deeper is refused before any document is
/// built, as one that does not parse.
pub const MAX_PARSE_DEPTH: usize = 128;

/// The request member a request names its model in: its top-level `model`.
const MODEL: &str = "model";

/// What a request's top-level `model` is, where it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelRead {
    /// A string: the name, its escapes decoded.
    Text(String),
    /// Any other value: a name no route can be found for.
    NotText,
}

/// What a read of the body names as its model, as a name core can route by: the named text, none
/// when the body names no model, or the refusal for a `model` that is no name.
pub fn named_in(
    read: &Result<Option<(ModelRead, At)>, Unrouted>,
) -> Result<Option<&str>, Unrouted> {
    match read {
        Err(unrouted) => Err(unrouted.clone()),
        Ok(None) => Ok(None),
        Ok(Some((ModelRead::Text(name), _))) if !name.is_empty() => Ok(Some(name.as_str())),
        Ok(Some((ModelRead::NotText, _))) => Err(Unrouted::NotAString),
        Ok(Some(_)) => Err(Unrouted::NotAName),
    }
}

/// Where a value sits in a request body: its bytes `start..end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct At {
    /// Its first byte.
    pub start: usize,
    /// One past its last byte.
    pub end: usize,
}

/// Validate the bounded UTF-8 JSON document and read only its top-level `model` (its last
/// spelling) and where its value sits in `body`. Decision content has uniform syntax rules,
/// regardless of field names; numeric values remain opaque. This is the one walk of the whole
/// document a request makes; the session keeps the place for its splice ([`spliced_at`]).
pub fn read_model(body: &[u8]) -> Result<Option<(ModelRead, At)>, Unrouted> {
    read_json_model::<false>(body, MAX_PARSE_DEPTH)
}

/// Read a model while rejecting repeated object member names at any depth.
pub(crate) fn read_distinct_model(
    body: &[u8],
    room: usize,
) -> Result<Option<(ModelRead, At)>, Unrouted> {
    read_json_model::<true>(body, room)
}

fn read_json_model<const DISTINCT: bool>(
    body: &[u8],
    room: usize,
) -> Result<Option<(ModelRead, At)>, Unrouted> {
    #[cfg(test)]
    crate::counts::bump(&crate::counts::VALIDITY_WALKS);
    core::str::from_utf8(body).map_err(|_| Unrouted::Unparsable)?;
    let mut skip = Skip::new(body);
    let model = skip
        .top_level::<DISTINCT>(room, &mut Names::default())
        .map_err(|()| Unrouted::Unparsable)?;
    if skip.next_non_space().is_some() {
        return Err(Unrouted::Unparsable);
    }
    Ok(model)
}

/// Decode only a model. Non-string models need no numeric interpretation:
/// they are `NotText` and refused as `NotAString` by the routing check.
fn decoded(span: &[u8]) -> Result<ModelRead, ()> {
    if span.first() == Some(&b'"') {
        sonic_rs::from_slice::<String>(span)
            .map(ModelRead::Text)
            .map_err(|_| ())
    } else {
        Ok(ModelRead::NotText)
    }
}

/// An iterative JSON syntax walk, nested no deeper than [`MAX_PARSE_DEPTH`]. It validates every
/// string where it lies (nothing is decoded or copied), while keeping numbers as lexemes.
struct Skip<'b> {
    bytes: &'b [u8],
    at: usize,
}

/// Simple JSON escapes, apart from `u`.
const SIMPLE_ESCAPES: &[u8] = b"\"\\/bfnrt";

impl<'b> Skip<'b> {
    const fn new(bytes: &'b [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.at += 1;
        Some(b)
    }

    fn eat_spaces(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    /// Past any whitespace, the next byte, consumed.
    fn next_non_space(&mut self) -> Option<u8> {
        self.eat_spaces();
        self.bump()
    }

    /// Validate any root value; only an object's model is interpreted for routing, and where its
    /// value sits is kept.
    fn top_level<const DISTINCT: bool>(
        &mut self,
        room: usize,
        names: &mut Names<'b>,
    ) -> Result<Option<(ModelRead, At)>, ()> {
        self.eat_spaces();
        if self.peek() == Some(b'{') {
            self.at += 1;
            return self.head_object::<DISTINCT>(room.checked_sub(1).ok_or(())?, names);
        }
        self.skip_one::<DISTINCT>(room, names)?;
        Ok(None)
    }

    /// The root object's members, its `{` consumed: the last `model` member's value, and where it
    /// sits.
    fn head_object<const DISTINCT: bool>(
        &mut self,
        room: usize,
        names: &mut Names<'b>,
    ) -> Result<Option<(ModelRead, At)>, ()> {
        let mut model = None;
        match self.next_non_space() {
            Some(b'}') => return Ok(None),
            Some(b'"') => {}
            _ => return Err(()),
        }
        if DISTINCT {
            names.open();
        }
        loop {
            let key = self.skip_key::<DISTINCT>(names)?;
            let is_model = Unescaped::of(key).eq(MODEL.bytes());
            self.eat_spaces();
            let start = self.at;
            // The root object is one of the containers the depth allows.
            self.skip_one::<DISTINCT>(room, names)?;
            if is_model {
                let at = At {
                    start,
                    end: self.at,
                };
                model = Some((decoded(&self.bytes[start..self.at])?, at));
            }
            match self.next_non_space() {
                Some(b'}') => {
                    if DISTINCT {
                        names.close();
                    }
                    return Ok(model);
                }
                Some(b',') if self.next_non_space() == Some(b'"') => {}
                _ => return Err(()),
            }
        }
    }

    /// One value validated without recursion, holding no more than `room` containers one inside
    /// another (an empty one counted): the containers still open are kept innermost last (`true`
    /// an object).
    fn skip_one<const DISTINCT: bool>(
        &mut self,
        room: usize,
        names: &mut Names<'b>,
    ) -> Result<(), ()> {
        // The containers still open, innermost in the lowest bit: `room` is at most
        // [`MAX_PARSE_DEPTH`], which a `u128` holds.
        let mut open = 0_u128;
        let mut depth = 0_usize;
        loop {
            match self.next_non_space().ok_or(())? {
                first @ (b'-' | b'0'..=b'9') => self.skip_number_token(first)?,
                b'"' => self.skip_string()?,
                b't' => self.skip_literal(b"rue")?,
                b'f' => self.skip_literal(b"alse")?,
                b'n' => self.skip_literal(b"ull")?,
                opener @ (b'{' | b'[') => {
                    if depth == room {
                        return Err(());
                    }
                    let object = opener == b'{';
                    self.eat_spaces();
                    match (self.peek().ok_or(())?, object) {
                        (b'}', true) | (b']', false) => self.at += 1,
                        (b'"', true) => {
                            self.at += 1;
                            open = (open << 1) | 1;
                            depth += 1;
                            if DISTINCT {
                                names.open();
                            }
                            self.skip_key::<DISTINCT>(names)?;
                            continue;
                        }
                        (_, true) => return Err(()),
                        (_, false) => {
                            open <<= 1;
                            depth += 1;
                            continue;
                        }
                    }
                }
                _ => return Err(()),
            }

            loop {
                if depth == 0 {
                    return Ok(());
                }
                let object = (open & 1) == 1;
                match (self.next_non_space(), object) {
                    (Some(b','), false) => break,
                    (Some(b','), true) if self.next_non_space() == Some(b'"') => {
                        self.skip_key::<DISTINCT>(names)?;
                        break;
                    }
                    (Some(b']'), false) | (Some(b'}'), true) => {
                        if DISTINCT && object {
                            names.close();
                        }
                        open >>= 1;
                        depth -= 1;
                    }
                    _ => return Err(()),
                }
            }
        }
    }

    /// An object's raw key and its colon, the key's opening quote consumed.
    fn skip_key<const DISTINCT: bool>(&mut self, names: &mut Names<'b>) -> Result<&'b [u8], ()> {
        let start = self.at - 1;
        self.skip_string()?;
        let bytes = self.bytes;
        let key = &bytes[start..self.at];
        if DISTINCT {
            names.insert(key)?;
        }
        if self.next_non_space() == Some(b':') {
            Ok(key)
        } else {
            Err(())
        }
    }

    fn skip_literal(&mut self, rest: &[u8]) -> Result<(), ()> {
        let end = self.at.checked_add(rest.len()).ok_or(())?;
        if self.bytes.get(self.at..end) != Some(rest) {
            return Err(());
        }
        self.at = end;
        Ok(())
    }

    fn skip_digit(&mut self) -> Result<u8, ()> {
        self.bump().filter(u8::is_ascii_digit).ok_or(())
    }

    fn skip_digits(&mut self) {
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.at += 1;
        }
    }

    fn skip_exponent(&mut self) -> Result<(), ()> {
        if matches!(self.peek(), Some(b'-' | b'+')) {
            self.at += 1;
        }
        self.skip_digit()?;
        self.skip_digits();
        Ok(())
    }

    /// One number's grammar, its first byte consumed.
    fn skip_number_token(&mut self, mut first: u8) -> Result<(), ()> {
        if first == b'-' {
            first = self.skip_digit()?;
        }
        let second = self.peek();
        if first == b'0' && second.is_some_and(|b| b.is_ascii_digit()) {
            return Err(());
        }
        let mut fraction = false;
        match second {
            Some(b'0'..=b'9') => self.at += 1,
            Some(b'.') => {
                fraction = true;
                self.at += 1;
                self.skip_digit()?;
            }
            Some(b'e' | b'E') => {
                self.at += 1;
                return self.skip_exponent();
            }
            _ => return Ok(()),
        }
        self.skip_digits();
        match self.peek() {
            Some(b'.') if !fraction => {
                self.at += 1;
                self.skip_digit()?;
                self.skip_digits();
                if matches!(self.peek(), Some(b'e' | b'E')) {
                    self.at += 1;
                    return self.skip_exponent();
                }
                Ok(())
            }
            Some(b'e' | b'E') => {
                self.at += 1;
                self.skip_exponent()
            }
            _ => Ok(()),
        }
    }

    /// One string, its opening quote consumed: a control character refuses, a backslash is
    /// followed by [`Self::skip_escape`]. The body is UTF-8 before the walk begins, so a string
    /// that passes here is one that decodes.
    fn skip_string(&mut self) -> Result<(), ()> {
        loop {
            match self.bump().ok_or(())? {
                b'\\' => self.skip_escape()?,
                b'"' => return Ok(()),
                0..=0x1f => return Err(()),
                _ => {}
            }
        }
    }

    /// The four hex digits of a `\u` escape, as the code unit they name.
    fn hex4(&mut self) -> Result<u32, ()> {
        let mut unit = 0;
        for _ in 0..4 {
            let digit = self.bump().and_then(|b| char::from(b).to_digit(16));
            unit = unit * 16 + digit.ok_or(())?;
        }
        Ok(unit)
    }

    /// Consume a complete escape without letting invalid hex swallow structural bytes. A `\u`
    /// surrogate stands only as a high half followed at once by its low half.
    fn skip_escape(&mut self) -> Result<(), ()> {
        match self.bump().ok_or(())? {
            b'u' => match self.hex4()? {
                0xD800..=0xDBFF => {
                    if self.bump() != Some(b'\\') || self.bump() != Some(b'u') {
                        return Err(());
                    }
                    matches!(self.hex4()?, 0xDC00..=0xDFFF)
                        .then_some(())
                        .ok_or(())
                }
                0xDC00..=0xDFFF => Err(()),
                _ => Ok(()),
            },
            c => SIMPLE_ESCAPES.contains(&c).then_some(()).ok_or(()),
        }
    }
}

/// The `upstream_model` splice from what the one read of the body kept (`kept`: the model it
/// named and where): `body` with that value replaced by `upstream` when the body names a model
/// and it differs from `upstream`, appended to `out`; whether it was. Nothing of `body` is
/// walked or searched: an attempt costs no second read of the request.
#[must_use]
pub fn spliced_kept(
    body: &[u8],
    kept: Option<(&ModelRead, At)>,
    upstream: &str,
    out: &mut Vec<u8>,
) -> bool {
    let Some((ModelRead::Text(named), at)) = kept else {
        return false;
    };
    if named == upstream {
        return false;
    }
    spliced_at(body, at, upstream, out)
}

/// The `upstream_model` splice: `body` with the value at `at` (its top-level `model`'s, as
/// [`read_model`] found it) replaced by `upstream`, appended to `out`; whether it was (`false`
/// when `at` is not in `body`, and `out` is then as it was). Nothing of `body` is searched.
#[must_use]
pub fn spliced_at(body: &[u8], at: At, upstream: &str, out: &mut Vec<u8>) -> bool {
    let (Some(head), Some(tail)) = (body.get(..at.start), body.get(at.end..)) else {
        return false;
    };
    out.reserve(head.len() + upstream.len() + 2 + tail.len());
    out.extend_from_slice(head);
    doc::push_string(out, upstream.bytes());
    out.extend_from_slice(tail);
    true
}

/// Whether the whole body is bounded UTF-8 JSON. Numeric syntax is validated without
/// conversion; strings must have valid escapes and paired surrogates.
#[must_use]
pub fn valid(body: &[u8]) -> bool {
    valid_json::<false>(body, MAX_PARSE_DEPTH)
}

/// Validate the document and reject repeated object member names in the same syntax walk.
pub(crate) fn valid_distinct(body: &[u8], room: usize) -> bool {
    valid_json::<true>(body, room)
}

fn valid_json<const DISTINCT: bool>(body: &[u8], room: usize) -> bool {
    #[cfg(test)]
    crate::counts::bump(&crate::counts::VALIDITY_WALKS);
    if core::str::from_utf8(body).is_err() {
        return false;
    }
    let mut walk = Skip::new(body);
    walk.skip_one::<DISTINCT>(room, &mut Names::default())
        .is_ok()
        && walk.next_non_space().is_none()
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
/// one. The request is UTF-8 by the time it is counted ([`read_model`]).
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
    let messages = doc::member(rewrite, "messages")?;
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
    (text.get(crate::spans::past_ws(&text, 0)) == Some(&b'{') && valid(&text)).then_some(text)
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
#[derive(Clone, Copy)]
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

/// Duplicate checking for objects still open in the syntax walk.
#[derive(Default)]
struct Names<'b> {
    objects: Vec<ObjectNames<'b>>,
}

/// Small objects keep their names inline before allocating a tree.
const INLINE_NAMES: usize = 4;

enum ObjectNames<'b> {
    Inline([Option<Spelled<'b>>; INLINE_NAMES]),
    Many(BTreeSet<Spelled<'b>>),
}

impl<'b> ObjectNames<'b> {
    const fn new() -> Self {
        Self::Inline([None; INLINE_NAMES])
    }

    fn insert(&mut self, key: Spelled<'b>) -> bool {
        match self {
            Self::Inline(keys) => {
                for slot in keys.iter_mut() {
                    match slot {
                        Some(previous) if *previous == key => return false,
                        Some(_) => {}
                        None => {
                            *slot = Some(key);
                            return true;
                        }
                    }
                }
                let mut tree = BTreeSet::new();
                for previous in keys.iter().flatten() {
                    tree.insert(*previous);
                }
                tree.insert(key);
                *self = Self::Many(tree);
                true
            }
            Self::Many(keys) => keys.insert(key),
        }
    }
}

impl<'b> Names<'b> {
    fn open(&mut self) {
        self.objects.push(ObjectNames::new());
    }

    fn close(&mut self) {
        let _ = self.objects.pop();
    }

    fn insert(&mut self, key: &'b [u8]) -> Result<(), ()> {
        self.objects
            .last_mut()
            .is_some_and(|object| object.insert(Spelled(key)))
            .then_some(())
            .ok_or(())
    }
}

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
                let mut seen = ObjectNames::new();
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

/// Render a refusal the kernel decided, its status and message unchanged, in the selected
/// dialect's error envelope, handed to `put` a piece at a time.
pub fn refusal_body(dialect: u32, status: u16, text: &str, put: &mut dyn FnMut(&[u8])) {
    if dialect == tail::DIALECT_GEMINI {
        let kind = match status {
            401 => "authentication_error",
            403 => "permission_error",
            429 => "rate_limit_error",
            400..=499 => "invalid_request_error",
            _ => "server_error",
        };
        put(br#"{"error":{"type":"#);
        doc::put_string(kind, &mut *put);
        put(br#", "code":"decision_request_refused","message":"#);
        doc::put_string(text, &mut *put);
        put(br#", "param":null}}"#);
        return;
    }
    if dialect != tail::DIALECT_NANOJEV {
        if status == 422 {
            codec::put_validation_error_body(text, put);
            return;
        }
        let error_type = match status {
            401 => "authentication_error",
            403 => "permission_denied",
            404 => "not_found",
            429 => "rate_limit_error",
            400..=499 => "api_usage_error",
            _ => "internal_error",
        };
        codec::put_error_body(error_type, text, put);
        return;
    }
    codec::put_nanojev_error_body(text, put);
}

#[cfg(test)]
#[path = "tests/driven.rs"]
mod tests;
