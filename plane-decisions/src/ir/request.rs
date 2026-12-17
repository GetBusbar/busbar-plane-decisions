//! The request syntax walk locates the caller's top-level `model`. Native attempts reuse the
//! cached name and byte span to substitute an upstream model.
//! Each ingress dialect supplies its additional [`Rules`] through [`crate::dialect::request`].

use crate::doc::{self, Unescaped};

/// What an ingress dialect's request reader asks of a caller's request beyond its one read
/// ([`read_model`]): each dialect states its own, the core applies it.
pub(crate) struct Rules {
    /// The bound the request document is judged to: sound and within it before the read, its keys
    /// distinct and a model named after it, the hook's projection of it and any rewrite of it
    /// within it too. `None`: the read alone judges the request.
    pub(crate) bound: Option<usize>,
    /// The status a body the request schema does not admit (no JSON, or a `model` that is no
    /// string) is refused at; an empty name is an application refusal, 400, in every dialect.
    pub(crate) unadmitted: u16,
}

impl Rules {
    /// The request read alone: every body it refuses is a 400.
    pub(crate) const PLAIN: Self = Self {
        bound: None,
        unadmitted: 400,
    };

    /// The status `unrouted` is refused at.
    #[must_use]
    pub(crate) const fn status(&self, unrouted: &Unrouted) -> u16 {
        match unrouted {
            Unrouted::NotAName => 400,
            Unrouted::NotAString | Unrouted::Unparsable => self.unadmitted,
        }
    }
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
    /// The words the caller reads, in the dialect's error shape ([`crate::dialect::refusal_body`]).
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
pub(crate) const MODEL: &str = "model";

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

/// Validate the bounded UTF-8 JSON document and read only its unique top-level `model`
/// and where its value sits in `body`. Duplicate top-level `model` members (including escaped
/// spellings) are refused as [`Unrouted::Unparsable`]. Decision content has uniform syntax rules,
/// regardless of field names. Numeric values remain opaque. The session keeps the model and
/// its location so native attempts can call [`splice_parts`] without searching for it again.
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

/// Decode only a model. Non-string models need no numeric interpretation:
/// they are `NotText` and refused as `NotAString` by the routing check.
fn decoded(span: &[u8]) -> Result<ModelRead, ()> {
    if span.first() == Some(&b'"') {
        busbar_plugin_sdk::json::parse::<String>(span)
            .map(ModelRead::Text)
            .map_err(|_| ())
    } else {
        Ok(ModelRead::NotText)
    }
}

/// An iterative JSON syntax walk with up to [`MAX_PARSE_DEPTH`] open containers. It validates every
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
    fn top_level(&mut self) -> Result<Option<(ModelRead, At)>, ()> {
        self.eat_spaces();
        if self.peek() == Some(b'{') {
            self.at += 1;
            return self.head_object();
        }
        self.skip_one(MAX_PARSE_DEPTH, false)?;
        Ok(None)
    }

    /// The root object's members, its `{` consumed: the unique `model` member's value, and where
    /// it sits. A duplicate top-level `model` member is refused.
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
            let is_model = Unescaped::of(&self.bytes[key_start..self.at]).eq(MODEL.bytes());
            if self.next_non_space() != Some(b':') {
                return Err(());
            }
            self.eat_spaces();
            let start = self.at;
            // The root object is one of the containers the depth allows.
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

    /// One value validated without recursion, holding up to `room` open containers. If allowed, an
    /// empty leaf at that limit is consumed without pushing it onto the stack.
    fn skip_one(&mut self, room: usize, allow_empty_leaf_at_limit: bool) -> Result<(), ()> {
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

    /// A skipped object's key and its colon, the key's opening quote consumed.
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

/// Borrow the bytes around the cached model value and encode only its replacement.
/// An absent target, unchanged model, or invalid span leaves the body and scratch untouched.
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

/// Whether the whole body is bounded UTF-8 JSON. Numeric syntax is validated without
/// conversion; strings must have valid escapes and paired surrogates.
#[must_use]
pub fn valid(body: &[u8]) -> bool {
    valid_document(body, false)
}

/// Validate a classifier document. Its name walk counts the root at depth zero, so an empty
/// object or array is allowed with [`MAX_PARSE_DEPTH`] ancestors.
pub(super) fn valid_classifier(body: &[u8]) -> bool {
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
