//! Borrowed canonical decision IR shared between dialect readers and writers.

use std::borrow::Cow;

use super::{classify, request};
use crate::{doc, driven, spans};

pub(crate) const REQUEST_LIMIT: usize = 32 * 1024 * 1024;
pub(crate) const REPLY_LIMIT: usize = 4 * 1024 * 1024;
pub(crate) const MAX_DOCUMENT_DEPTH: usize = 100;
pub(crate) const MAX_QUESTIONS: usize = 128;
pub(crate) const MAX_CHOICES: usize = 255;
pub(crate) const HALF_HUNDREDTH: f64 = 0.005;

/// The drift allowed in a sum of probabilities the provider rounds for display (published examples
/// sum to 0.999 and to 1.01). It caps the total at any option count.
pub(crate) const DISPLAY_ROUNDED_SUM: f64 = 0.01;

pub(crate) type Result<T> = core::result::Result<T, &'static str>;

/// A far end's parsed error: optional string code and message text.
pub(crate) type FarError<'a> = (Option<Cow<'a, str>>, Cow<'a, str>);

pub(crate) struct RequestFacts<'a> {
    pub(crate) document: &'a [u8],
    pub(crate) model:
        core::result::Result<Option<(request::ModelRead, request::At)>, request::Unrouted>,
    pub(crate) document_error: Option<&'static str>,
}

impl<'a> RequestFacts<'a> {
    pub(crate) fn read(document: &'a [u8]) -> Self {
        Self {
            document,
            model: request::read_model(document),
            document_error: None,
        }
    }

    pub(crate) fn read_bounded(document: &'a [u8], limit: usize) -> Self {
        let read = request::read_bounded_model(document, limit, MAX_DOCUMENT_DEPTH);
        Self {
            document,
            model: read.model,
            document_error: read.document_error,
        }
    }

    pub(crate) fn named(&self) -> core::result::Result<Option<&str>, request::Unrouted> {
        request::named_in(&self.model)
    }

    pub(crate) fn chars(&self) -> usize {
        driven::chars_of(self.document)
    }
}

/// Canonical decision input payload, borrowed from the validated request body.
#[derive(Clone, Copy)]
pub(crate) enum Input<'a> {
    /// Structured string or message-array input with optional top-level audio and video arrays.
    Structured {
        raw: &'a [u8],
        audio: Option<&'a [u8]>,
        videos: Option<&'a [u8]>,
    },
    /// Arbitrary JSON state (`string`, `object`, or `array`).
    State(&'a [u8]),
}

/// Optional yes/no criteria attached to a predicate question.
#[derive(Clone, Copy)]
pub(crate) struct PredicateCriteria<'a> {
    pub(crate) when_true: Option<&'a [u8]>,
    pub(crate) when_false: Option<&'a [u8]>,
}

/// Question instructions, either a raw JSON value or OpenAI's array of `input_text` parts.
#[derive(Clone, Copy)]
pub(crate) enum Instructions<'a> {
    Raw(&'a [u8]),
    TextParts(&'a [u8]),
}

pub(crate) struct Question<'a> {
    pub(crate) name: Option<&'a [u8]>,
    pub(crate) instructions: Option<Instructions<'a>>,
    pub(crate) kind: Kind<'a>,
}

pub(crate) enum Kind<'a> {
    Predicate(Option<PredicateCriteria<'a>>),
    Choice(Options<'a>),
    Score(Options<'a>),
}

pub(crate) struct OptionText<'a> {
    pub(crate) value: &'a [u8],
    pub(crate) description: Option<&'a [u8]>,
}

#[derive(Clone, Copy)]
enum QuestionsSource<'a> {
    Array(&'a [u8], for<'b> fn(&'b [u8]) -> Result<Question<'b>>),
    Object(
        &'a [u8],
        for<'b> fn(&'b [u8], &'b [u8]) -> Result<Question<'b>>,
    ),
}

pub(crate) struct Request<'a> {
    pub(crate) input: Input<'a>,
    pub(crate) state_id: Option<&'a [u8]>,
    questions: QuestionsSource<'a>,
    len: usize,
}

impl<'a> Request<'a> {
    pub(crate) fn new(
        input: &'a [u8],
        (audio, videos): (Option<&'a [u8]>, Option<&'a [u8]>),
        (questions, len): (&'a [u8], usize),
        question: for<'b> fn(&'b [u8]) -> Result<Question<'b>>,
    ) -> Self {
        Self {
            input: Input::Structured {
                raw: input,
                audio,
                videos,
            },
            state_id: None,
            questions: QuestionsSource::Array(questions, question),
            len,
        }
    }

    pub(crate) fn from_object(
        state: &'a [u8],
        state_id: Option<&'a [u8]>,
        (questions, len): (&'a [u8], usize),
        question: for<'b> fn(&'b [u8], &'b [u8]) -> Result<Question<'b>>,
    ) -> Self {
        Self {
            input: Input::State(state),
            state_id,
            questions: QuestionsSource::Object(questions, question),
            len,
        }
    }

    pub(crate) fn question_count(&self) -> usize {
        self.len
    }

    pub(crate) fn questions(&self) -> Questions<'a> {
        match self.questions {
            QuestionsSource::Array(raw, parse) => Questions::Array(doc::Elems::new(raw), parse),
            QuestionsSource::Object(raw, parse) => Questions::Object(doc::Members::new(raw), parse),
        }
    }
}

pub(crate) enum Questions<'a> {
    Array(
        Option<doc::Elems<'a>>,
        for<'b> fn(&'b [u8]) -> Result<Question<'b>>,
    ),
    Object(
        Option<doc::Members<'a>>,
        for<'b> fn(&'b [u8], &'b [u8]) -> Result<Question<'b>>,
    ),
}

impl<'a> Iterator for Questions<'a> {
    type Item = Result<Question<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Array(elems, parse) => elems.as_mut()?.next().map(*parse),
            Self::Object(members, parse) => members
                .as_mut()?
                .next()
                .map(|(key, value)| (*parse)(key, value)),
        }
    }
}

pub(crate) const MISSING: &str = "missing required decision field";

pub(crate) const EMPTY: &str = "decision field must not be empty";

pub(crate) const OUTPUT_TOO_LARGE: &str = "decision document exceeds byte limit";

/// Bounded byte sink; overflow clears the buffer on [`Self::finish`].
pub(crate) struct Output<'a> {
    bytes: &'a mut Vec<u8>,
    limit: usize,
    overflow: bool,
}

impl<'a> Output<'a> {
    pub(crate) fn new(bytes: &'a mut Vec<u8>, limit: usize) -> Self {
        bytes.clear();
        Self {
            bytes,
            limit,
            overflow: false,
        }
    }

    pub(crate) fn raw(&mut self, bytes: &[u8]) {
        if self.overflow || bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            self.overflow = true;
        } else {
            self.bytes.extend_from_slice(bytes);
        }
    }

    pub(crate) fn string(&mut self, text: &str) {
        doc::put_string(text, &mut |piece| self.raw(piece));
    }

    pub(crate) fn quoted(&mut self, mut write: impl FnMut(&mut dyn FnMut(&[u8]))) {
        self.raw(b"\"");
        write(&mut |piece| doc::put_escaped(piece, &mut |escaped| self.raw(escaped)));
        self.raw(b"\"");
    }

    pub(crate) fn finish(self) -> Result<()> {
        if self.overflow {
            self.bytes.clear();
            Err(OUTPUT_TOO_LARGE)
        } else {
            Ok(())
        }
    }
}

pub(crate) fn document(bytes: &[u8], limit: usize) -> Result<()> {
    request::validate_bounded_unique(bytes, limit, MAX_DOCUMENT_DEPTH)
}

#[cfg(test)]
pub(crate) fn bounded(bytes: &[u8], limit: usize) -> Result<()> {
    if bytes.len() > limit || busbar_plugin_sdk::json::exceeds_max_depth(bytes, MAX_DOCUMENT_DEPTH)
    {
        return Err(request::DOCUMENT_LIMIT_ERROR);
    }
    Ok(())
}

pub(crate) fn fields(object: &[u8], allowed: &[&str]) -> Result<()> {
    let mut known = true;
    let scanned = spans::scan(object, 0, |field| {
        known &= allowed.iter().any(|name| field.validated_is(name));
    });
    if scanned.is_none() || !known {
        return Err("unsupported decision field or object shape");
    }
    Ok(())
}

pub(crate) fn member<'a>(object: &'a [u8], name: &str) -> Result<&'a [u8]> {
    doc::member(object, name).ok_or(MISSING)
}

pub(crate) fn string(raw: &[u8], nonempty: bool) -> Result<()> {
    if raw.first() != Some(&b'"') {
        return Err("decision field must be a string");
    }
    if nonempty && doc::Unescaped::of(raw).next().is_none() {
        return Err(EMPTY);
    }
    Ok(())
}

/// Validates that `raw` is a JSON string, object, or array.
pub(crate) fn json_string_or_container(raw: &[u8]) -> Result<()> {
    if matches!(raw.first(), Some(b'"' | b'{' | b'[')) {
        Ok(())
    } else {
        Err("decision field must be a string, object, or array")
    }
}

/// Validates that `raw` is a non-empty JSON string, object, or array.
pub(crate) fn non_empty_state(raw: &[u8]) -> Result<()> {
    match raw.first() {
        Some(b'"') if doc::Unescaped::of(raw).next().is_some() => Ok(()),
        Some(b'{') if doc::Members::new(raw).is_some_and(|mut m| m.next().is_some()) => Ok(()),
        Some(b'[') if doc::Elems::new(raw).is_some_and(|mut e| e.next().is_some()) => Ok(()),
        _ => Err("state must be a non-empty string, object, or array"),
    }
}

/// Returns true if a JSON string decodes to empty or whitespace-only text (including ASCII 0x1c..=0x1f).
pub(crate) fn is_blank_text(raw: &[u8]) -> bool {
    let Some(text) = doc::text(raw) else {
        return true;
    };
    text.chars()
        .all(|c| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}

/// Writes a validated JSON string verbatim, or JSON-escapes an object or array into a string.
pub(crate) fn put_as_string(raw: &[u8], out: &mut Output<'_>) {
    if raw.first() == Some(&b'"') {
        out.raw(raw);
    } else {
        out.quoted(|put| put(raw));
    }
}

/// Concatenates validated OpenAI `input_text` instruction parts into one JSON string.
pub(crate) fn put_text_parts(
    raw: &[u8],
    out: &mut Output<'_>,
    require_nonempty: bool,
    nonblank_err: Option<&'static str>,
) -> Result<()> {
    let mut nonempty = false;
    let mut nonblank = false;
    if let Some(elems) = doc::Elems::new(raw) {
        for part in elems {
            let text = member(part, "text")?;
            if doc::Unescaped::of(text).next().is_some() {
                nonempty = true;
            }
            if !is_blank_text(text) {
                nonblank = true;
            }
        }
    }
    if require_nonempty && !nonempty {
        return Err(EMPTY);
    }
    if let Some(err) = nonblank_err {
        if !nonblank {
            return Err(err);
        }
    }
    out.raw(b"\"");
    if let Some(elems) = doc::Elems::new(raw) {
        for (at, part) in elems.enumerate() {
            if at != 0 {
                out.raw(b"\\n");
            }
            let text = member(part, "text")?;
            if let Some(interior) = text.get(1..text.len().saturating_sub(1)) {
                out.raw(interior);
            }
        }
    }
    out.raw(b"\"");
    Ok(())
}

/// Writes question instructions for target dialects that have no separate predicate criteria field.
pub(crate) fn put_instructions_with_criteria(
    instructions: Option<Instructions<'_>>,
    criteria: Option<&PredicateCriteria<'_>>,
    out: &mut Output<'_>,
) -> Result<()> {
    let criteria = criteria.filter(|c| c.when_true.is_some() || c.when_false.is_some());
    match (instructions, criteria) {
        (Some(Instructions::Raw(raw)), None) => {
            if raw.first() == Some(&b'"') && doc::Unescaped::of(raw).next().is_none() {
                return Err(EMPTY);
            }
            put_as_string(raw, out);
            Ok(())
        }
        (Some(Instructions::TextParts(raw)), None) => put_text_parts(raw, out, true, None),
        (None, None) => Err(MISSING),
        (instructions, Some(criteria)) => {
            out.quoted(|put| {
                put(b"{");
                if let Some(Instructions::Raw(instructions)) = instructions {
                    put(b"\"instructions\":");
                    put(instructions);
                    put(b",");
                }
                put(b"\"criteria\":{");
                let mut first = true;
                if let Some(when_true) = criteria.when_true {
                    put(b"\"true\":");
                    put(when_true);
                    first = false;
                }
                if let Some(when_false) = criteria.when_false {
                    if !first {
                        put(b",");
                    }
                    put(b"\"false\":");
                    put(when_false);
                }
                put(b"}}");
            });
            Ok(())
        }
    }
}

/// Writes a non-negative integer as decimal ASCII digits.
pub(crate) fn put_usize(mut number: usize, out: &mut Output<'_>) {
    let mut digits = [0u8; 20];
    let mut start = digits.len();
    loop {
        start -= 1;
        digits[start] = b'0' + (number % 10) as u8;
        number /= 10;
        if number == 0 {
            out.raw(&digits[start..]);
            return;
        }
    }
}

/// Validates a structured input (string or message array) for text/JSON-only target dialects,
/// failing closed on audio, video, image, or unknown content parts.
pub(crate) fn validate_text_only_input(
    raw: &[u8],
    audio: Option<&[u8]>,
    videos: Option<&[u8]>,
) -> Result<()> {
    if audio.is_some_and(|v| v != b"null") || videos.is_some_and(|v| v != b"null") {
        return Err("audio and video inputs cannot be translated to this dialect");
    }
    if raw.first() == Some(&b'"') {
        return string(raw, true);
    }
    let elems = doc::Elems::new(raw).ok_or("input must be text or messages")?;
    let mut count = 0usize;
    let mut has_content = false;
    for msg in elems {
        count += 1;
        fields(msg, &["type", "role", "content"])?;
        if doc::member(msg, "type").is_some_and(|kind| !doc::names(Some(kind), "message")) {
            return Err("unsupported input message type");
        }
        let role = Some(member(msg, "role")?);
        if !["user", "developer", "system", "assistant"]
            .into_iter()
            .any(|known| doc::names(role, known))
        {
            return Err("unsupported input message role");
        }
        let content = member(msg, "content")?;
        if content.first() == Some(&b'"') {
            string(content, false)?;
            has_content |= doc::Unescaped::of(content).next().is_some();
        } else {
            let parts = doc::Elems::new(content).ok_or("message content must be text or parts")?;
            for part in parts {
                let kind = member(part, "type")?;
                if doc::names(Some(kind), "input_text") {
                    fields(part, &["type", "text", "prompt_cache_breakpoint"])?;
                    if doc::member(part, "prompt_cache_breakpoint").is_some_and(|v| v != b"null") {
                        return Err("prompt caching is unsupported");
                    }
                    let text = member(part, "text")?;
                    string(text, false)?;
                    has_content |= doc::Unescaped::of(text).next().is_some();
                } else if doc::names(Some(kind), "output_text") {
                    fields(part, &["type", "text"])?;
                    let text = member(part, "text")?;
                    string(text, false)?;
                    has_content |= doc::Unescaped::of(text).next().is_some();
                } else if doc::names(Some(kind), "input_json") {
                    fields(part, &["type", "data"])?;
                    let data = member(part, "data")?;
                    if !matches!(data.first(), Some(b'{' | b'[')) {
                        return Err("invalid structured input data");
                    }
                    has_content = true;
                } else if doc::names(Some(kind), "refusal") {
                    fields(part, &["type", "refusal"])?;
                    let text = member(part, "refusal")?;
                    string(text, false)?;
                    has_content |= doc::Unescaped::of(text).next().is_some();
                } else if doc::names(Some(kind), "input_image") {
                    return Err("image input cannot be translated to this dialect");
                } else {
                    return Err("unsupported input content type");
                }
            }
        }
    }
    if count == 0 || !has_content {
        return Err("input must not be empty");
    }
    Ok(())
}

pub(crate) fn id(prefix: u8, at: usize) -> [u8; 4] {
    [
        prefix,
        b'0' + (at / 100) as u8,
        b'0' + ((at / 10) % 10) as u8,
        b'0' + (at % 10) as u8,
    ]
}

pub(crate) fn id_text(id: &[u8; 4]) -> &str {
    core::str::from_utf8(id).unwrap_or("")
}

pub(crate) fn id_index(raw_name: &[u8], prefix: Option<u8>) -> Option<usize> {
    let mut name = doc::Unescaped::of(raw_name);
    if let Some(prefix) = prefix {
        if name.next()? != prefix {
            return None;
        }
    }
    let mut at = 0;
    for _ in 0..if prefix.is_some() { 3 } else { 1 } {
        let digit = name.next().filter(u8::is_ascii_digit)?;
        at = at * 10 + usize::from(digit - b'0');
    }
    name.next().is_none().then_some(at)
}

#[derive(Clone, Copy)]
enum OptionsSource<'a> {
    Array(&'a [u8], for<'b> fn(&'b [u8]) -> Result<OptionText<'b>>),
    Object(
        &'a [u8],
        for<'b> fn(&'b [u8], &'b [u8]) -> Result<OptionText<'b>>,
    ),
}

#[derive(Clone, Copy)]
pub(crate) struct Options<'a> {
    source: OptionsSource<'a>,
    len: usize,
}

impl<'a> Options<'a> {
    pub(crate) const fn new(
        raw: &'a [u8],
        len: usize,
        option: for<'b> fn(&'b [u8]) -> Result<OptionText<'b>>,
    ) -> Self {
        Self {
            source: OptionsSource::Array(raw, option),
            len,
        }
    }

    pub(crate) const fn from_object(
        raw: &'a [u8],
        len: usize,
        option: for<'b> fn(&'b [u8], &'b [u8]) -> Result<OptionText<'b>>,
    ) -> Self {
        Self {
            source: OptionsSource::Object(raw, option),
            len,
        }
    }

    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn iter(&self) -> OptionIter<'a> {
        match self.source {
            OptionsSource::Array(raw, parse) => OptionIter::Array(doc::Elems::new(raw), parse),
            OptionsSource::Object(raw, parse) => OptionIter::Object(doc::Members::new(raw), parse),
        }
    }
}

pub(crate) enum OptionIter<'a> {
    Array(
        Option<doc::Elems<'a>>,
        for<'b> fn(&'b [u8]) -> Result<OptionText<'b>>,
    ),
    Object(
        Option<doc::Members<'a>>,
        for<'b> fn(&'b [u8], &'b [u8]) -> Result<OptionText<'b>>,
    ),
}

impl<'a> Iterator for OptionIter<'a> {
    type Item = Result<OptionText<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Array(elems, parse) => elems.as_mut()?.next().map(*parse),
            Self::Object(members, parse) => members
                .as_mut()?
                .next()
                .map(|(key, value)| (*parse)(key, value)),
        }
    }
}

/// Max slot table capacity (up to 255 options per question, 128 questions per request).
pub(crate) const MAX_SLOTS: usize = 255;
pub(crate) const MAX_LEVELS: usize = 10;

pub(crate) type Slots<'a> = [Option<&'a [u8]>; MAX_SLOTS];

pub(crate) struct Answer<'a> {
    pub(crate) model: Cow<'a, str>,
    answers: Slots<'a>,
    verdict: for<'b> fn(&'b [u8], &Question<'b>) -> Result<Verdict<'b>>,
    pub(crate) usage: Option<Usage<'a>>,
}

impl<'a> Answer<'a> {
    pub(crate) const fn new(
        model: Cow<'a, str>,
        answers: Slots<'a>,
        verdict: for<'b> fn(&'b [u8], &Question<'b>) -> Result<Verdict<'b>>,
        usage: Option<Usage<'a>>,
    ) -> Self {
        Self {
            model,
            answers,
            verdict,
            usage,
        }
    }

    pub(crate) fn verdict<'q>(&'q self, at: usize, question: &Question<'q>) -> Result<Verdict<'q>> {
        let answer = self.answers.get(at).copied().flatten().ok_or(MISSING)?;
        (self.verdict)(answer, question)
    }
}

pub(crate) enum Verdict<'a> {
    /// Predicate probability.
    Predicate { probability: &'a [u8] },
    Choice {
        value: &'a [u8],
        confidence: &'a [u8],
        options: Options<'a>,
        probabilities: Probabilities<'a>,
    },
    Score {
        score: &'a [u8],
        confidence: &'a [u8],
        level: usize,
        options: Options<'a>,
        probabilities: Probabilities<'a>,
    },
}

pub(crate) enum Probabilities<'a> {
    Object {
        raw: &'a [u8],
        place: fn(&[u8]) -> Option<usize>,
        judge: fn(&[u8]) -> Result<()>,
    },
    Array {
        raw: &'a [u8],
        options: Options<'a>,
        score: bool,
        judge: fn(&[u8]) -> Result<()>,
    },
}

impl<'a> Probabilities<'a> {
    pub(crate) const fn new(
        raw: &'a [u8],
        place: fn(&[u8]) -> Option<usize>,
        judge: fn(&[u8]) -> Result<()>,
    ) -> Self {
        Self::Object { raw, place, judge }
    }

    pub(crate) const fn from_array(
        raw: &'a [u8],
        options: Options<'a>,
        score: bool,
        judge: fn(&[u8]) -> Result<()>,
    ) -> Self {
        Self::Array {
            raw,
            options,
            score,
            judge,
        }
    }

    pub(crate) fn located(&self) -> Result<Located<'a>> {
        match *self {
            Self::Object { raw, place, judge } => Ok(Located {
                slots: slots(raw, place)?,
                judge,
            }),
            Self::Array {
                raw,
                options,
                score,
                judge,
            } => Ok(Located {
                slots: array_slots(raw, options, score)?,
                judge,
            }),
        }
    }
}

pub(crate) struct Located<'a> {
    slots: Slots<'a>,
    judge: fn(&[u8]) -> Result<()>,
}

impl<'a> Located<'a> {
    pub(crate) fn of(&self, index: usize) -> Result<&'a [u8]> {
        let value = self.slots.get(index).copied().flatten().ok_or(MISSING)?;
        (self.judge)(value)?;
        Ok(value)
    }
}

pub(crate) fn slots(object: &[u8], place: impl Fn(&[u8]) -> Option<usize>) -> Result<Slots<'_>> {
    let mut slots: Slots<'_> = [None; MAX_SLOTS];
    spans::scan(object, 0, |member| {
        if let Some(slot) = place(member.raw_key).and_then(|at| slots.get_mut(at)) {
            *slot = object.get(member.value_start..member.value_end);
        }
    })
    .ok_or(MISSING)?;
    Ok(slots)
}

/// Maps an array of `{value, probability}` objects onto option indices `0..options.len()`.
pub(crate) fn array_slots<'a>(
    array: &'a [u8],
    options: Options<'a>,
    score: bool,
) -> Result<Slots<'a>> {
    let mut result: Slots<'a> = [None; MAX_SLOTS];
    let mut count = 0usize;
    if score {
        for elem in doc::Elems::new(array).ok_or("invalid provider probabilities")? {
            let value = member(elem, "value")?;
            let index = token(value)
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n < options.len())
                .ok_or("unknown provider score level")?;
            let prob = member(elem, "probability")?;
            if result[index].replace(prob).is_some() {
                return Err("duplicate provider probability");
            }
            count += 1;
        }
    } else {
        let mut strings: doc::SmallMap<doc::Spelled<'a>, usize> = doc::SmallMap::new();
        let mut booleans: [Option<usize>; 2] = [None; 2];
        for (at, opt) in options.iter().enumerate() {
            let value = opt?.value;
            match value {
                b"false" => booleans[0] = Some(at),
                b"true" => booleans[1] = Some(at),
                _ => {
                    strings.insert(doc::Spelled(value), at);
                }
            }
        }
        for elem in doc::Elems::new(array).ok_or("invalid provider probabilities")? {
            let value = member(elem, "value")?;
            let index = match value {
                b"false" => booleans[0],
                b"true" => booleans[1],
                _ if value.first() == Some(&b'"') => strings.get(&doc::Spelled(value)).copied(),
                _ => None,
            }
            .ok_or("unknown provider choice")?;
            let prob = member(elem, "probability")?;
            if result[index].replace(prob).is_some() {
                return Err("duplicate provider probability");
            }
            count += 1;
        }
    }
    if count != options.len() {
        return Err("provider option count mismatch");
    }
    Ok(result)
}

pub(crate) fn probability(raw: &[u8]) -> Result<doc::Decimal<'_>> {
    doc::Decimal::from_json(raw)
        .filter(|value| value.is_between(b"0", b"1"))
        .ok_or("invalid provider probability")
}

pub(crate) fn judged_probability(raw: &[u8]) -> Result<()> {
    probability(raw).map(|_| ())
}

#[derive(Clone, Copy)]
pub(crate) struct DistributionCheck {
    pub(crate) tolerance: f64,
    pub(crate) pick: Option<usize>,
    pub(crate) score: Option<(f64, f64)>,
}

pub(crate) struct Winner<'a> {
    pub(crate) index: usize,
    pub(crate) raw: &'a [u8],
    pub(crate) approximate: f64,
}

/// Validates probability normalization, winner consistency, and score expectation bounds.
pub(crate) fn check_distribution<'a>(
    slots: &Slots<'a>,
    count: usize,
    check: DistributionCheck,
) -> Result<Winner<'a>> {
    let mut sum = 0.0_f64;
    let mut base = 0.0;
    let mut remaining = 1.0_f64;
    let mut room = [0.0; MAX_LEVELS];
    let mut highest: Option<doc::Decimal<'a>> = None;
    let mut winner_index = 0usize;
    let mut winner_raw: &'a [u8] = b"0";
    let mut winner_approx = 0.0_f64;
    let mut picked_exact: Option<doc::Decimal<'a>> = None;
    let half_round = check.score.map_or(0.0, |(_, h)| h);
    for (at, raw) in slots.iter().take(count).enumerate() {
        let raw = raw.ok_or(MISSING)?;
        let (exact, approximate) =
            classify::checked_probability(raw).ok_or("invalid provider probability")?;
        sum += approximate;
        if check.score.is_some() {
            let low = (approximate - half_round).max(0.0);
            base += at as f64 * low;
            remaining -= low;
            room[at] = (approximate + half_round).min(1.0) - low;
        }
        if highest.is_none_or(|h| exact.cmp(h).is_gt()) {
            highest = Some(exact);
            winner_index = at;
            winner_raw = raw;
            winner_approx = approximate;
        }
        if check.pick == Some(at) {
            picked_exact = Some(exact);
        }
    }
    let n = count as f64;
    if (sum - 1.0).abs() > check.tolerance + n * f64::EPSILON {
        return Err("unnormalized provider probabilities");
    }
    if check.pick.is_some()
        && highest.is_some_and(|h| picked_exact.is_none_or(|p| h.cmp(p).is_gt()))
    {
        return Err("provider choice contradicts probabilities");
    }
    if let Some((score, half_round)) = check.score {
        let rooms = room[..count].iter().copied().enumerate();
        let remaining = remaining.max(0.0);
        let min = base + extra_score(remaining, rooms.clone());
        let max = base + extra_score(remaining, rooms.rev());
        let slack = half_round + n * n * f64::EPSILON;
        if score < min - slack || score > max + slack {
            return Err("score contradicts probabilities");
        }
    }
    Ok(Winner {
        index: winner_index,
        raw: winner_raw,
        approximate: winner_approx,
    })
}

fn extra_score(mut mass: f64, rooms: impl Iterator<Item = (usize, f64)>) -> f64 {
    let mut extra = 0.0;
    for (level, room) in rooms {
        let added = mass.min(room);
        extra += level as f64 * added;
        mass -= added;
    }
    extra
}

/// Writes `1 - p` for a validated JSON probability in `[0, 1]`, using exact base-10 arithmetic
/// for standard decimal spellings to avoid binary floating-point noise.
pub(crate) fn complement_probability(raw: &[u8], out: &mut Output<'_>) -> Result<()> {
    let decimal = probability(raw)?;
    let zero = doc::Decimal::from_json(b"0").ok_or("invalid provider probability")?;
    let one = doc::Decimal::from_json(b"1").ok_or("invalid provider probability")?;
    if decimal.cmp(zero).is_eq() {
        out.raw(b"1");
        return Ok(());
    }
    if decimal.cmp(one).is_eq() {
        out.raw(b"0");
        return Ok(());
    }
    if let Some(frac) = raw
        .strip_prefix(b"0.")
        .filter(|f| !f.is_empty() && f.len() <= 60 && f.iter().all(u8::is_ascii_digit))
    {
        let mut trimmed = frac;
        while let Some(rest) = trimmed.strip_suffix(b"0") {
            trimmed = rest;
        }
        if !trimmed.is_empty() {
            let mut buf = [0u8; 64];
            buf[0] = b'0';
            buf[1] = b'.';
            let last = trimmed.len() - 1;
            for (i, &d) in trimmed.iter().enumerate() {
                let digit = d - b'0';
                buf[2 + i] = if i == last {
                    b'0' + (10 - digit)
                } else {
                    b'0' + (9 - digit)
                };
            }
            out.raw(&buf[..2 + trimmed.len()]);
            return Ok(());
        }
    }
    let approx = core::str::from_utf8(raw)
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .ok_or("invalid provider probability")?;
    let comp = (1.0 - approx).clamp(0.0, 1.0);
    let mut buf = [0u8; 64];
    let mut cursor: &mut [u8] = &mut buf;
    busbar_plugin_sdk::json::to_writer(&mut cursor, &comp)
        .map_err(|_| "probability encoding failed")?;
    let rem = cursor.len();
    let written = buf.len() - rem;
    out.raw(&buf[..written]);
    Ok(())
}

pub(crate) struct Usage<'a> {
    pub(crate) input_tokens: Option<&'a [u8]>,
    /// The output count as the provider reported it.
    pub(crate) output_tokens: Option<&'a [u8]>,
    /// Whether that count agrees with the provider's own billing rule. A writer whose schema lets
    /// the member be absent leaves out one that does not.
    pub(crate) output_settles: bool,
    pub(crate) total_tokens: Option<&'a [u8]>,
    /// Whether `total_tokens` may be derived as `input_tokens + output_tokens` when absent.
    pub(crate) derive_total: bool,
}

pub(crate) fn token(raw: &[u8]) -> Option<u64> {
    busbar_plugin_sdk::json::parse::<u64>(raw).ok()
}
