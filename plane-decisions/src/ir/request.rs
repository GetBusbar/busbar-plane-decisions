//! Single-pass request syntax validation and top-level `model` extraction for routing and splicing.

use crate::doc::{self, Unescaped};

pub(crate) struct Rules {
    /// Byte limit for bounded dialects (also enforces unique keys and bounded projections/rewrites).
    pub(crate) bound: Option<usize>,
    /// Status code for malformed JSON or non-string `model` (empty `model` always returns 400).
    pub(crate) unadmitted: u16,
}

impl Rules {
    pub(crate) const PLAIN: Self = Self {
        bound: None,
        unadmitted: 400,
    };

    #[must_use]
    pub(crate) const fn status(&self, unrouted: &Unrouted) -> u16 {
        match unrouted {
            Unrouted::NotAName => 400,
            Unrouted::NotAString | Unrouted::Unparsable => self.unadmitted,
        }
    }
}

/// Local refusal reason when a request body cannot be parsed or routed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unrouted {
    /// Top-level `model` is an empty string.
    NotAName,
    /// Top-level `model` is not a JSON string.
    NotAString,
    /// Malformed JSON, duplicate top-level `model`, or nesting past [`MAX_PARSE_DEPTH`].
    Unparsable,
}

impl Unrouted {
    /// Returns the error message rendered in the route dialect's error envelope.
    #[must_use]
    pub const fn text(&self) -> &'static str {
        match self {
            Self::NotAName => MISSING_MODEL,
            Self::NotAString => MODEL_NOT_A_STRING,
            Self::Unparsable => UNPARSABLE,
        }
    }
}

pub(crate) const UNPARSABLE: &str = "We could not parse the JSON body of your request.";

pub(crate) const MISSING_MODEL: &str = "Missing required parameter: 'model'.";

pub(crate) const MODEL_NOT_A_STRING: &str = "The request's 'model' must be a string.";

pub(crate) const DOCUMENT_LIMIT_ERROR: &str = "decision document exceeds byte or depth limit";

pub(crate) const DOCUMENT_INVALID_ERROR: &str = "invalid decision JSON or duplicate object member";

#[derive(Clone, Copy)]
enum ParseErr {
    Syntax,
    TooDeep,
    DuplicateKey,
}

fn is_model_key(raw_key: &[u8]) -> bool {
    if raw_key == br#""model""# {
        return true;
    }
    memchr::memchr(b'\\', raw_key).is_some() && Unescaped::of(raw_key).eq(MODEL.bytes())
}

fn bound_or_invalid(bytes: &[u8], max_depth: usize) -> &'static str {
    if busbar_plugin_sdk::json::exceeds_max_depth(bytes, max_depth) {
        DOCUMENT_LIMIT_ERROR
    } else {
        DOCUMENT_INVALID_ERROR
    }
}

/// Maximum container nesting depth accepted by the request JSON validator.
pub const MAX_PARSE_DEPTH: usize = 128;

pub(crate) const MODEL: &str = "model";

/// Parsed representation of the top-level `model` field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelRead {
    /// Unescaped string model name.
    Text(String),
    /// Non-string JSON value (rejected during routing).
    NotText,
}

/// Extracts the routable model name from a [`read_model`] result.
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

/// Byte span `start..end` of a JSON value within the request body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct At {
    /// Inclusive start byte offset.
    pub start: usize,
    /// Exclusive end byte offset.
    pub end: usize,
}

/// Validates bounded UTF-8 JSON and extracts the unique top-level `model` value and span.
/// Duplicate top-level `model` keys (including escaped spellings) return [`Unrouted::Unparsable`].
pub fn read_model(body: &[u8]) -> Result<Option<(ModelRead, At)>, Unrouted> {
    #[cfg(test)]
    crate::counts::bump(&crate::counts::VALIDITY_WALKS);
    core::str::from_utf8(body).map_err(|_| Unrouted::Unparsable)?;
    let mut skip = Skip::new(body);
    let model = skip.top_level().map_err(|()| Unrouted::Unparsable)?;
    if skip.next_non_space().is_some() {
        return Err(Unrouted::Unparsable);
    }
    Ok(model)
}

/// Validates a bounded UTF-8 JSON document (byte limit, nesting depth, syntax, and unique keys)
/// in a single pass.
pub(crate) fn validate_bounded_unique(
    body: &[u8],
    limit: usize,
    max_depth: usize,
) -> Result<(), &'static str> {
    if body.len() > limit {
        return Err(DOCUMENT_LIMIT_ERROR);
    }
    #[cfg(test)]
    crate::counts::bump(&crate::counts::VALIDITY_WALKS);
    if core::str::from_utf8(body).is_err() {
        return Err(bound_or_invalid(body, max_depth));
    }
    let mut walk = Skip::new(body);
    match walk.skip_unique(0, max_depth, false) {
        Ok(()) => {
            if walk.next_non_space().is_none() {
                Ok(())
            } else {
                Err(bound_or_invalid(body, max_depth))
            }
        }
        Err(ParseErr::TooDeep) => Err(DOCUMENT_LIMIT_ERROR),
        Err(ParseErr::Syntax | ParseErr::DuplicateKey) => Err(bound_or_invalid(body, max_depth)),
    }
}

/// Result of a single-pass bounded JSON validation and top-level `model` extraction.
pub(crate) struct BoundedRead {
    pub(crate) model: Result<Option<(ModelRead, At)>, Unrouted>,
    pub(crate) document_error: Option<&'static str>,
}

/// Validates a bounded UTF-8 JSON request (byte limit, nesting depth, syntax, and unique keys)
/// and extracts the top-level `model` value and span in a single pass.
pub(crate) fn read_bounded_model(body: &[u8], limit: usize, max_depth: usize) -> BoundedRead {
    let fail = |error: &'static str| BoundedRead {
        model: Err(Unrouted::Unparsable),
        document_error: Some(error),
    };
    if body.len() > limit {
        return fail(DOCUMENT_LIMIT_ERROR);
    }
    #[cfg(test)]
    crate::counts::bump(&crate::counts::VALIDITY_WALKS);
    if core::str::from_utf8(body).is_err() {
        return fail(bound_or_invalid(body, max_depth));
    }
    let mut walk = Skip::new(body);
    match walk.top_level_unique(max_depth) {
        Ok(model) => {
            if walk.next_non_space().is_none() {
                BoundedRead {
                    model: Ok(model),
                    document_error: None,
                }
            } else {
                fail(bound_or_invalid(body, max_depth))
            }
        }
        Err(ParseErr::TooDeep) => fail(DOCUMENT_LIMIT_ERROR),
        Err(ParseErr::Syntax | ParseErr::DuplicateKey) => fail(bound_or_invalid(body, max_depth)),
    }
}

/// Validates classifier JSON (UTF-8, syntax, depth allowing empty leaf containers at
/// [`MAX_PARSE_DEPTH`], and unique decoded object keys) and returns the trimmed root slice in one pass.
pub(super) fn validate_classifier_unique(body: &[u8]) -> Result<&[u8], &'static str> {
    #[cfg(test)]
    crate::counts::bump(&crate::counts::VALIDITY_WALKS);
    if core::str::from_utf8(body).is_err() {
        return Err("invalid classifier JSON");
    }
    let mut walk = Skip::new(body);
    walk.eat_spaces();
    let start = walk.at;
    match walk.skip_unique(0, MAX_PARSE_DEPTH, true) {
        Ok(()) => {
            let end = walk.at;
            if walk.next_non_space().is_some() {
                return Err("invalid classifier JSON");
            }
            Ok(&body[start..end])
        }
        Err(ParseErr::Syntax | ParseErr::TooDeep) => Err("invalid classifier JSON"),
        Err(ParseErr::DuplicateKey) => {
            if valid_classifier(body) {
                Err("invalid classifier JSON or duplicate object member")
            } else {
                Err("invalid classifier JSON")
            }
        }
    }
}

fn decoded(span: &[u8]) -> Result<ModelRead, ()> {
    if span.first() == Some(&b'"') {
        busbar_plugin_sdk::json::parse::<String>(span)
            .map(ModelRead::Text)
            .map_err(|_| ())
    } else {
        Ok(ModelRead::NotText)
    }
}

struct Skip<'b> {
    bytes: &'b [u8],
    at: usize,
}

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

    fn next_non_space(&mut self) -> Option<u8> {
        self.eat_spaces();
        self.bump()
    }

    fn top_level(&mut self) -> Result<Option<(ModelRead, At)>, ()> {
        self.eat_spaces();
        if self.peek() == Some(b'{') {
            self.at += 1;
            return self.head_object();
        }
        self.skip_one(MAX_PARSE_DEPTH, false)?;
        Ok(None)
    }

    fn head_object(&mut self) -> Result<Option<(ModelRead, At)>, ()> {
        let mut model = None;
        match self.next_non_space() {
            Some(b'}') => return Ok(None),
            Some(b'"') => {}
            _ => return Err(()),
        }
        loop {
            let key_start = self.at - 1;
            self.skip_string()?;
            let is_model = is_model_key(&self.bytes[key_start..self.at]);
            if self.next_non_space() != Some(b':') {
                return Err(());
            }
            self.eat_spaces();
            let start = self.at;
            // Root object consumes one level of MAX_PARSE_DEPTH.
            self.skip_one(MAX_PARSE_DEPTH - 1, false)?;
            if is_model {
                if model.is_some() {
                    return Err(());
                }
                let at = At {
                    start,
                    end: self.at,
                };
                model = Some((decoded(&self.bytes[start..self.at])?, at));
            }
            match self.next_non_space() {
                Some(b'}') => return Ok(model),
                Some(b',') if self.next_non_space() == Some(b'"') => {}
                _ => return Err(()),
            }
        }
    }

    fn top_level_unique(&mut self, room: usize) -> Result<Option<(ModelRead, At)>, ParseErr> {
        self.eat_spaces();
        if self.peek() == Some(b'{') {
            self.at += 1;
            return self.head_object_unique(room);
        }
        self.skip_unique(0, room, false)?;
        Ok(None)
    }

    fn head_object_unique(&mut self, room: usize) -> Result<Option<(ModelRead, At)>, ParseErr> {
        self.eat_spaces();
        match self.peek().ok_or(ParseErr::Syntax)? {
            b'}' if room > 0 => {
                self.at += 1;
                return Ok(None);
            }
            _ if room == 0 => return Err(ParseErr::TooDeep),
            b'"' => self.at += 1,
            _ => return Err(ParseErr::Syntax),
        }
        let mut model = None;
        let mut seen = doc::SmallSet::new();
        loop {
            let key_start = self.at - 1;
            self.skip_string().map_err(|()| ParseErr::Syntax)?;
            let raw_key = &self.bytes[key_start..self.at];
            if !seen.insert(doc::Spelled(raw_key)) {
                return Err(ParseErr::DuplicateKey);
            }
            let is_model = is_model_key(raw_key);
            if self.next_non_space() != Some(b':') {
                return Err(ParseErr::Syntax);
            }
            self.eat_spaces();
            let start = self.at;
            self.skip_unique(1, room, false)?;
            if is_model {
                let at = At {
                    start,
                    end: self.at,
                };
                model = Some((
                    decoded(&self.bytes[start..self.at]).map_err(|()| ParseErr::Syntax)?,
                    at,
                ));
            }
            match self.next_non_space() {
                Some(b'}') => return Ok(model),
                Some(b',') if self.next_non_space() == Some(b'"') => {}
                _ => return Err(ParseErr::Syntax),
            }
        }
    }

    fn skip_unique(
        &mut self,
        depth: usize,
        room: usize,
        allow_empty_leaf_at_limit: bool,
    ) -> Result<(), ParseErr> {
        match self.next_non_space().ok_or(ParseErr::Syntax)? {
            first @ (b'-' | b'0'..=b'9') => {
                self.skip_number_token(first).map_err(|()| ParseErr::Syntax)
            }
            b'"' => self.skip_string().map_err(|()| ParseErr::Syntax),
            b't' => self.skip_literal(b"rue").map_err(|()| ParseErr::Syntax),
            b'f' => self.skip_literal(b"alse").map_err(|()| ParseErr::Syntax),
            b'n' => self.skip_literal(b"ull").map_err(|()| ParseErr::Syntax),
            b'{' => self.skip_unique_object(depth, room, allow_empty_leaf_at_limit),
            b'[' => self.skip_unique_array(depth, room, allow_empty_leaf_at_limit),
            _ => Err(ParseErr::Syntax),
        }
    }

    fn skip_unique_object(
        &mut self,
        depth: usize,
        room: usize,
        allow_empty_leaf_at_limit: bool,
    ) -> Result<(), ParseErr> {
        self.eat_spaces();
        match self.peek().ok_or(ParseErr::Syntax)? {
            b'}' if depth < room || allow_empty_leaf_at_limit => {
                self.at += 1;
                return Ok(());
            }
            _ if depth == room => return Err(ParseErr::TooDeep),
            b'"' => self.at += 1,
            _ => return Err(ParseErr::Syntax),
        }
        let mut seen = doc::SmallSet::new();
        loop {
            let key_start = self.at - 1;
            self.skip_string().map_err(|()| ParseErr::Syntax)?;
            if !seen.insert(doc::Spelled(&self.bytes[key_start..self.at])) {
                return Err(ParseErr::DuplicateKey);
            }
            if self.next_non_space() != Some(b':') {
                return Err(ParseErr::Syntax);
            }
            self.skip_unique(depth + 1, room, allow_empty_leaf_at_limit)?;
            match self.next_non_space() {
                Some(b'}') => return Ok(()),
                Some(b',') if self.next_non_space() == Some(b'"') => {}
                _ => return Err(ParseErr::Syntax),
            }
        }
    }

    fn skip_unique_array(
        &mut self,
        depth: usize,
        room: usize,
        allow_empty_leaf_at_limit: bool,
    ) -> Result<(), ParseErr> {
        self.eat_spaces();
        match self.peek().ok_or(ParseErr::Syntax)? {
            b']' if depth < room || allow_empty_leaf_at_limit => {
                self.at += 1;
                return Ok(());
            }
            _ if depth == room => return Err(ParseErr::TooDeep),
            _ => {}
        }
        loop {
            self.skip_unique(depth + 1, room, allow_empty_leaf_at_limit)?;
            match self.next_non_space() {
                Some(b']') => return Ok(()),
                Some(b',') => {}
                _ => return Err(ParseErr::Syntax),
            }
        }
    }

    fn skip_one(&mut self, room: usize, allow_empty_leaf_at_limit: bool) -> Result<(), ()> {
        // Bitmask of open containers (1 = object, 0 = array, LSB = innermost); fits in u128 because room <= 128.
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
                    let object = opener == b'{';
                    self.eat_spaces();
                    match (self.peek().ok_or(())?, object) {
                        (b'}', true) | (b']', false)
                            if depth < room || allow_empty_leaf_at_limit =>
                        {
                            self.at += 1;
                        }
                        _ if depth == room => return Err(()),
                        (b'"', true) => {
                            self.at += 1;
                            open = (open << 1) | 1;
                            depth += 1;
                            self.skip_key()?;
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
                        self.skip_key()?;
                        break;
                    }
                    (Some(b']'), false) | (Some(b'}'), true) => {
                        open >>= 1;
                        depth -= 1;
                    }
                    _ => return Err(()),
                }
            }
        }
    }

    fn skip_key(&mut self) -> Result<(), ()> {
        self.skip_string()?;
        if self.next_non_space() == Some(b':') {
            Ok(())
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

    fn hex4(&mut self) -> Result<u32, ()> {
        let mut unit = 0;
        for _ in 0..4 {
            let digit = self.bump().and_then(|b| char::from(b).to_digit(16));
            unit = unit * 16 + digit.ok_or(())?;
        }
        Ok(unit)
    }

    // Validates escapes strictly, requiring high surrogates to be paired with low surrogates.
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

/// Returns `[prefix, encoded_upstream, suffix]` around the cached `model` span when replacement is needed.
pub(crate) fn splice_parts<'a>(
    body: &'a [u8],
    kept: Option<(&ModelRead, At)>,
    upstream: Option<&str>,
    scratch: &'a mut Vec<u8>,
) -> Option<[&'a [u8]; 3]> {
    let upstream = upstream?;
    let Some((ModelRead::Text(named), at)) = kept else {
        return None;
    };
    if named == upstream || at.start >= at.end {
        return None;
    }
    let prefix = body.get(..at.start)?;
    let suffix = body.get(at.end..)?;
    scratch.clear();
    doc::push_string(scratch, upstream.bytes());
    Some([prefix, scratch.as_slice(), suffix])
}

/// Returns true if `body` is valid UTF-8 JSON within [`MAX_PARSE_DEPTH`].
#[must_use]
pub fn valid(body: &[u8]) -> bool {
    valid_document(body, false)
}

/// Validates classifier JSON; allows an empty leaf container at [`MAX_PARSE_DEPTH`] to match the name walk.
fn valid_classifier(body: &[u8]) -> bool {
    valid_document(body, true)
}

fn valid_document(body: &[u8], allow_empty_leaf_at_limit: bool) -> bool {
    #[cfg(test)]
    crate::counts::bump(&crate::counts::VALIDITY_WALKS);
    if core::str::from_utf8(body).is_err() {
        return false;
    }
    let mut walk = Skip::new(body);
    walk.skip_one(MAX_PARSE_DEPTH, allow_empty_leaf_at_limit)
        .is_ok()
        && walk.next_non_space().is_none()
}
