//! The plane's decision IR: a typed-question request (its input, its media, its ordered questions,
//! each a predicate, a choice or a score with its options) that a dialect's reader states and a
//! dialect's writer renders. Nothing is copied out of the caller's document: the IR borrows the
//! bytes it was read from. Questions and options are read again, as they are reached, from their
//! original arrays. JSON syntax, escaping and spans use the plane's codec seam.

use super::request;
use crate::{doc, driven, spans};

pub(crate) const REQUEST_LIMIT: usize = 32 * 1024 * 1024;
pub(crate) const REPLY_LIMIT: usize = 4 * 1024 * 1024;
/// The deepest nesting a decision document may have (README: a maximum nesting depth of 100).
pub(crate) const MAX_DOCUMENT_DEPTH: usize = 100;
pub(crate) type Result<T> = core::result::Result<T, &'static str>;

/// The facts every request exposes to governance, including a native byte relay. The document
/// stays borrowed so controls outside the translated question vocabulary are retained verbatim.
/// Its model and splice location come from the same syntax walk; no owned document is built.
pub(crate) struct RequestFacts<'a> {
    pub(crate) document: &'a [u8],
    pub(crate) model:
        core::result::Result<Option<(request::ModelRead, request::At)>, request::Unrouted>,
}

impl<'a> RequestFacts<'a> {
    pub(crate) fn read(document: &'a [u8]) -> Self {
        Self {
            document,
            model: request::read_model(document),
        }
    }

    pub(crate) fn named(&self) -> core::result::Result<Option<&str>, request::Unrouted> {
        request::named_in(&self.model)
    }

    /// The hook's character fact counts the original document, including native controls.
    pub(crate) fn chars(&self) -> usize {
        driven::chars_of(self.document)
    }
}

pub(crate) struct Question<'a> {
    pub(crate) name: Option<&'a [u8]>,
    pub(crate) instructions: &'a [u8],
    pub(crate) kind: Kind<'a>,
}

pub(crate) enum Kind<'a> {
    Predicate,
    Choice(Options<'a>),
    Score(Options<'a>),
}

pub(crate) struct OptionText<'a> {
    pub(crate) value: &'a [u8],
    pub(crate) description: Option<&'a [u8]>,
}

pub(crate) struct Request<'a> {
    /// The caller's input: text, or the messages and parts that carry it.
    pub(crate) input: &'a [u8],
    /// The caller's audio and videos, where the request has them.
    pub(crate) audio: Option<&'a [u8]>,
    pub(crate) videos: Option<&'a [u8]>,
    /// The validated questions array, read again as it is reached.
    questions: &'a [u8],
    /// How many questions it holds.
    len: usize,
    /// The reader that judged the array, stating each question as it is reached.
    question: for<'b> fn(&'b [u8]) -> Result<Question<'b>>,
}

impl<'a> Request<'a> {
    pub(crate) fn new(
        input: &'a [u8],
        (audio, videos): (Option<&'a [u8]>, Option<&'a [u8]>),
        (questions, len): (&'a [u8], usize),
        question: for<'b> fn(&'b [u8]) -> Result<Question<'b>>,
    ) -> Self {
        Self {
            input,
            audio,
            videos,
            questions,
            len,
            question,
        }
    }

    pub(crate) fn question_count(&self) -> usize {
        self.len
    }

    /// The questions, in order.
    pub(crate) fn questions(&self) -> impl Iterator<Item = Result<Question<'a>>> {
        doc::Elems::new(self.questions)
            .into_iter()
            .flatten()
            .map(self.question)
    }
}

/// The words a required member that is absent is refused in.
pub(crate) const MISSING: &str = "missing required decision field";

pub(crate) const OUTPUT_TOO_LARGE: &str = "decision document exceeds byte limit";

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
            Err(OUTPUT_TOO_LARGE)
        } else {
            Ok(())
        }
    }
}

/// A decision document: within `limit` bytes and the nesting bound, valid JSON, no object
/// repeating a member name.
pub(crate) fn document(bytes: &[u8], limit: usize) -> Result<()> {
    bounded(bytes, limit)?;
    distinct(super::request::valid(bytes), bytes)
}

/// [`document`]'s bounds, which are judged before the document is walked.
pub(crate) fn bounded(bytes: &[u8], limit: usize) -> Result<()> {
    if bytes.len() > limit || busbar_plugin_sdk::json::exceeds_max_depth(bytes, MAX_DOCUMENT_DEPTH)
    {
        return Err("decision document exceeds byte or depth limit");
    }
    Ok(())
}

/// [`document`]'s soundness, for a caller whose own walk already says whether `bytes` are
/// `valid` JSON.
pub(crate) fn distinct(valid: bool, bytes: &[u8]) -> Result<()> {
    if !valid || !driven::unique_names(bytes) {
        return Err("invalid decision JSON or duplicate object member");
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

/// The options of a choice or score question, read from the array that states them. The array was
/// judged when the request was read, so it is walked again here and never held apart.
#[derive(Clone, Copy)]
pub(crate) struct Options<'a> {
    raw: &'a [u8],
    len: usize,
    /// The reader that judged the array, stating each option as it is reached.
    option: for<'b> fn(&'b [u8]) -> Result<OptionText<'b>>,
}

impl<'a> Options<'a> {
    /// The options a dialect's reader judged: `raw` holds `len` options, each stated by `option`.
    pub(crate) const fn new(
        raw: &'a [u8],
        len: usize,
        option: for<'b> fn(&'b [u8]) -> Result<OptionText<'b>>,
    ) -> Self {
        Self { raw, len, option }
    }

    /// How many options there are.
    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    /// The options, in order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = Result<OptionText<'a>>> {
        doc::Elems::new(self.raw)
            .into_iter()
            .flatten()
            .map(self.option)
    }
}

/// The most members a slot table holds: a question's options (255), a request's questions (128).
pub(crate) const MAX_SLOTS: usize = 255;
/// Score levels are numbered with a single decimal digit.
pub(crate) const MAX_LEVELS: usize = 10;

/// Members of one object by the place their names state (`None` where none states it), located in
/// one walk of the object ([`slots`]): a fixed table, never a buffer grown per call.
pub(crate) type Slots<'a> = [Option<&'a [u8]>; MAX_SLOTS];

/// The far end's answer to a decision request, as a dialect's reader states it: the model that
/// answered, its answer to each question (read as it is reached, in the request's order), and the
/// counts it reports. Nothing is copied out of the far end's document.
pub(crate) struct Answer<'a> {
    pub(crate) model: &'a str,
    /// The far end's answer to each question, by the question's place, located in one walk of its
    /// answers when the answer was read.
    answers: Slots<'a>,
    /// The reader that judged them, stating the answer to a question as it is reached.
    verdict: for<'b> fn(&'b [u8], &Question<'b>) -> Result<Verdict<'b>>,
    /// The counts, where the far end reported any.
    pub(crate) usage: Option<Usage<'a>>,
}

impl<'a> Answer<'a> {
    /// The answer a dialect's reader judged: `answers` holds each question's answer by its place,
    /// each stated by `verdict`.
    pub(crate) const fn new(
        model: &'a str,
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

    /// The answer to `question`, the request's question at `at`.
    pub(crate) fn verdict<'q>(&'q self, at: usize, question: &Question<'q>) -> Result<Verdict<'q>> {
        let answer = self.answers.get(at).copied().flatten().ok_or(MISSING)?;
        (self.verdict)(answer, question)
    }
}

/// The far end's answer to one question.
pub(crate) enum Verdict<'a> {
    /// A predicate's probability.
    Predicate { probability: &'a [u8] },
    /// The option chosen (its value, as the request states it), with the confidence and each
    /// option's probability, in the order of the question's options.
    Choice {
        value: &'a [u8],
        confidence: &'a [u8],
        options: Options<'a>,
        probabilities: Probabilities<'a>,
    },
    /// The score on the rubric, with the confidence and each option's probability.
    Score {
        score: &'a [u8],
        confidence: &'a [u8],
        options: Options<'a>,
        probabilities: Probabilities<'a>,
    },
}

/// Each option's probability in a question's answer: the object that states them, the place each
/// member's name states, and the judgement each is read under.
pub(crate) struct Probabilities<'a> {
    raw: &'a [u8],
    /// The option a member's name (as written) states.
    place: fn(&[u8]) -> Option<usize>,
    /// The judgement of one probability, made as it is read.
    judge: fn(&[u8]) -> Result<()>,
}

impl<'a> Probabilities<'a> {
    pub(crate) const fn new(
        raw: &'a [u8],
        place: fn(&[u8]) -> Option<usize>,
        judge: fn(&[u8]) -> Result<()>,
    ) -> Self {
        Self { raw, place, judge }
    }

    /// Every option's probability, located in one walk of the object.
    pub(crate) fn located(&self) -> Result<Located<'a>> {
        Ok(Located {
            slots: slots(self.raw, self.place)?,
            judge: self.judge,
        })
    }
}

/// [`Probabilities`] located: each option's probability by its place.
pub(crate) struct Located<'a> {
    slots: Slots<'a>,
    judge: fn(&[u8]) -> Result<()>,
}

impl<'a> Located<'a> {
    /// The probability of option `index`, judged.
    pub(crate) fn of(&self, index: usize) -> Result<&'a [u8]> {
        let value = self.slots.get(index).copied().flatten().ok_or(MISSING)?;
        (self.judge)(value)?;
        Ok(value)
    }
}

/// The members of `object` at the places their names state (`place`), found in one walk of the
/// object: the last member of a name where it repeats; a place past the table is left out.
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

/// The counts an answer reports, each a count the plane's answer can state as it is.
pub(crate) struct Usage<'a> {
    pub(crate) input_tokens: Option<&'a [u8]>,
    pub(crate) output_tokens: Option<&'a [u8]>,
    pub(crate) total_tokens: Option<&'a [u8]>,
}

/// A count a document states: a JSON non-negative integer within `u64`.
pub(crate) fn token(raw: &[u8]) -> Option<u64> {
    busbar_plugin_sdk::json::parse::<u64>(raw).ok()
}
