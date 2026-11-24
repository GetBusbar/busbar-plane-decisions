//! The bounded typed-question request of the `/v1/decisions` ingress: an ordered array of
//! questions. JSON syntax, escaping and spans use the plane's existing codec seam.

use crate::{doc, driven, spans};

pub(crate) const REQUEST_LIMIT: usize = 32 * 1024 * 1024;
pub(crate) const REPLY_LIMIT: usize = 4 * 1024 * 1024;
const MAX_DEPTH: usize = 100;
const DOCUMENT_LIMIT: &str = "decision document exceeds byte or depth limit";
const INVALID_DOCUMENT: &str = "invalid decision JSON or duplicate object member";
pub(crate) type Result<T> = core::result::Result<T, &'static str>;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Question<S> {
    pub(crate) name: Option<S>,
    pub(crate) instructions: S,
    pub(crate) kind: Kind<S>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Kind<S> {
    Predicate,
    Choice(Options<S>),
    Score(Options<S>),
}

impl<S> Question<S> {
    fn map<T>(self, mut field: impl FnMut(S) -> T) -> Question<T> {
        Question {
            name: self.name.map(&mut field),
            instructions: field(self.instructions),
            kind: match self.kind {
                Kind::Predicate => Kind::Predicate,
                Kind::Choice(options) => Kind::Choice(options.map(field)),
                Kind::Score(options) => Kind::Score(options.map(field)),
            },
        }
    }
}

pub(crate) struct OptionText<'a> {
    pub(crate) value: &'a [u8],
    pub(crate) description: Option<&'a [u8]>,
}

/// A byte range in the owned request body. The decisions body limit fits in `u32`.
#[derive(Clone, Copy, Debug)]
struct Span {
    start: u32,
    end: u32,
}

impl Span {
    fn within(body: &[u8], field: &[u8]) -> Self {
        // Parsed fields are slices of the same bounded body.
        let start = field.as_ptr().addr() - body.as_ptr().addr();
        Self {
            start: start as u32,
            end: (start + field.len()) as u32,
        }
    }

    fn get(self, body: &[u8]) -> &[u8] {
        &body[self.start as usize..self.end as usize]
    }
}

/// The Gemini adapter's validated fields, kept as offsets so the session can own its body.
#[derive(Debug)]
pub(crate) struct Request {
    input: Span,
    audio: Option<Span>,
    videos: Option<Span>,
    questions: Vec<Question<Span>>,
}

impl Request {
    /// How many questions the request asks.
    pub(crate) const fn question_count(&self) -> usize {
        self.questions.len()
    }

    /// The input and its optional audio and video attachments in the body this request describes.
    pub(crate) fn input<'a>(
        &self,
        body: &'a [u8],
    ) -> (&'a [u8], Option<&'a [u8]>, Option<&'a [u8]>) {
        (
            self.input.get(body),
            self.audio.map(|span| span.get(body)),
            self.videos.map(|span| span.get(body)),
        )
    }

    /// The validated questions in caller order, borrowing from the body this request describes.
    pub(crate) fn questions<'a>(
        &'a self,
        body: &'a [u8],
    ) -> impl Iterator<Item = Question<&'a [u8]>> + 'a {
        self.questions
            .iter()
            .map(move |question| (*question).map(|span| span.get(body)))
    }
}

/// The members a request may have, in the order [`Request::parse`] holds them.
const TOP: [&str; 6] = ["model", "input", "questions", "images", "audio", "videos"];

/// The words a required member that is absent is refused in.
pub(crate) const MISSING: &str = "missing required decision field";
const UNSUPPORTED_FIELDS: &str = "unsupported decision field or object shape";

/// One bounded output buffer. Escaping also goes through the checked append.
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
            Err("decision document exceeds byte limit")
        } else {
            Ok(())
        }
    }
}

/// A decision document: within `limit` bytes and the nesting bound, valid JSON, no object
/// repeating a member name.
pub(crate) fn document(bytes: &[u8], limit: usize) -> Result<()> {
    checked(bytes, limit, || {
        driven::valid_distinct(bytes, MAX_DEPTH).then_some(())
    })
}

/// Check a bounded request document and read its routing model in the same walk.
pub(crate) fn read_model(bytes: &[u8]) -> Result<Option<(driven::ModelRead, driven::At)>> {
    checked(bytes, REQUEST_LIMIT, || {
        driven::read_distinct_model(bytes, MAX_DEPTH).ok()
    })
}

fn checked<T>(bytes: &[u8], limit: usize, parse: impl FnOnce() -> Option<T>) -> Result<T> {
    if bytes.len() > limit {
        return Err(DOCUMENT_LIMIT);
    }
    parse().ok_or_else(|| {
        // A malformed prefix can stop the syntax walk early. The depth refusal still
        // takes precedence if the document's structural depth exceeds the limit.
        if spans::exceeds_max_depth(bytes, MAX_DEPTH) {
            DOCUMENT_LIMIT
        } else {
            INVALID_DOCUMENT
        }
    })
}

/// Read the allowed fields and reject any others in the same object walk.
pub(crate) fn fields<'a, const N: usize>(
    object: &'a [u8],
    allowed: [&str; N],
) -> Result<[Option<&'a [u8]>; N]> {
    match doc::fields(object, allowed) {
        Some((found, true)) => Ok(found),
        _ => Err(UNSUPPORTED_FIELDS),
    }
}

pub(crate) fn member<'a>(object: &'a [u8], name: &str) -> Result<&'a [u8]> {
    doc::member(object, name).ok_or(MISSING)
}

pub(crate) fn string(raw: &[u8], nonempty: bool) -> Result<()> {
    if raw.first() != Some(&b'"') || (nonempty && doc::Unescaped::of(raw).next().is_none()) {
        return Err("decision field must be a string");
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

impl Request {
    /// The request `body` states. The body is a [`document`] already: the session's body is
    /// checked when it arrives and again when a hook's rewrite replaces it. An attempt or its
    /// normalization can read the adapter's fields using that prior syntax check.
    ///
    /// The body's own members are found in one walk of it. A body carrying media is megabytes
    /// long, and each lookup by name is a walk of all of it.
    pub(crate) fn parse(body: &[u8]) -> Result<Self> {
        if body.len() > REQUEST_LIMIT {
            return Err(DOCUMENT_LIMIT);
        }
        let [model, input, raw, images, audio, videos] = fields(body, TOP)?;
        if images.is_some() {
            return Err("array input uses ordered input_image parts");
        }
        string(model.ok_or(MISSING)?, true)?;
        let input = input.ok_or(MISSING)?;
        let raw = raw.ok_or(MISSING)?;
        let span = |raw| Span::within(body, raw);
        let mut questions = Vec::new();
        for question in doc::Elems::new(raw).ok_or("questions must be an array")? {
            if questions.len() == MAX_QUESTIONS {
                return Err("Gemini compatibility accepts at most 128 questions");
            }
            questions.push(parse_question(question)?.map(span));
        }
        if questions.is_empty() {
            return Err("questions must not be empty");
        }
        Ok(Self {
            input: span(input),
            audio: audio.map(span),
            videos: videos.map(span),
            questions,
        })
    }
}

fn parse_question(raw: &[u8]) -> Result<Question<&[u8]>> {
    let ([kind, instructions, name, choices, levels], known) =
        doc::fields(raw, ["type", "instructions", "name", "choices", "levels"]).ok_or(MISSING)?;
    let kind = kind.ok_or(MISSING)?;
    let instructions = instructions.ok_or(MISSING)?;
    string(instructions, true)?;
    if let Some(name) = name {
        string(name, false)?;
    }
    let kind = if doc::names(Some(kind), "predicate") {
        if !known || choices.is_some() || levels.is_some() {
            return Err(UNSUPPORTED_FIELDS);
        }
        Kind::Predicate
    } else if doc::names(Some(kind), "choice") {
        if !known || levels.is_some() {
            return Err(UNSUPPORTED_FIELDS);
        }
        let options = array_options(choices.ok_or(MISSING)?, false)?;
        if options.len() < 2 {
            return Err("choice requires 2 to 255 options");
        }
        Kind::Choice(options)
    } else if doc::names(Some(kind), "score") {
        if !known || choices.is_some() {
            return Err(UNSUPPORTED_FIELDS);
        }
        let options = array_options(levels.ok_or(MISSING)?, true)?;
        if !(2..=MAX_LEVELS).contains(&options.len()) {
            return Err("score accepts 2 to 10 levels");
        }
        Kind::Score(options)
    } else {
        return Err("unsupported Gemini question type");
    };
    Ok(Question {
        name,
        instructions,
        kind,
    })
}

/// The most options a choice question has.
pub(crate) const MAX_CHOICES: usize = 255;

/// The most levels a score question has.
pub(crate) const MAX_LEVELS: usize = 10;

/// The most questions a request has.
pub(crate) const MAX_QUESTIONS: usize = 128;

/// The options of a choice or score question, read from the array that states them. The array was
/// judged when the request was read, so it is walked again here and never held apart.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Options<S> {
    raw: S,
    score: bool,
    len: usize,
}

impl<S> Options<S> {
    /// How many options there are.
    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    fn map<T>(self, field: impl FnOnce(S) -> T) -> Options<T> {
        Options {
            raw: field(self.raw),
            score: self.score,
            len: self.len,
        }
    }
}

impl<'a> Options<&'a [u8]> {
    /// The options, in order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = Result<OptionText<'a>>> {
        let field = if self.score { "label" } else { "value" };
        doc::Elems::new(self.raw)
            .into_iter()
            .flatten()
            .map(move |option| {
                let [value, description] = doc::members(option, [field, "description"]);
                Ok(OptionText {
                    value: value.ok_or(MISSING)?,
                    description,
                })
            })
    }
}

fn array_options(raw: &[u8], score: bool) -> Result<Options<&[u8]>> {
    let limit = if score { MAX_LEVELS } else { MAX_CHOICES };
    let field = if score { "label" } else { "value" };
    let mut seen: [&[u8]; MAX_CHOICES] = [<&[u8]>::default(); MAX_CHOICES];
    let mut len = 0;
    for option in doc::Elems::new(raw).ok_or("options must be an array")? {
        if len == limit {
            return Err("too many decision options");
        }
        let [value, description] = fields(option, [field, "description"])?;
        let value = value.ok_or(MISSING)?;
        if score || !matches!(value, b"true" | b"false") {
            string(value, score)?;
        }
        if !score && seen[..len].iter().any(|prior| doc::same(prior, value)) {
            return Err("duplicate typed choice value");
        }
        if let Some(description) = description {
            string(description, false)?;
        }
        seen[len] = value;
        len += 1;
    }
    Ok(Options { raw, score, len })
}
