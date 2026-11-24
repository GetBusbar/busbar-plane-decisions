//! The plane's decision IR: a typed-question request (its input, its media, its ordered questions,
//! each a predicate, a choice or a score with its options) that a dialect's reader states and a
//! dialect's writer renders. Nothing is copied out of the caller's document: the IR borrows the
//! bytes it was read from, and its questions and options are read as they are reached by the
//! reader that stated them. JSON syntax, escaping and spans use the plane's codec seam.

use super::request;
use crate::{doc, driven, spans};

pub(crate) const REQUEST_LIMIT: usize = 32 * 1024 * 1024;
pub(crate) const REPLY_LIMIT: usize = 4 * 1024 * 1024;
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
    /// The questions: an array judged when the request was read.
    questions: &'a [u8],
    /// How many questions it holds.
    count: usize,
    /// The reader that judged the array, stating each question as it is reached.
    question: for<'b> fn(&'b [u8]) -> Result<Question<'b>>,
}

impl<'a> Request<'a> {
    /// The request a dialect's reader judged: `questions` holds `count` questions, each stated by
    /// `question`.
    pub(crate) const fn new(
        input: &'a [u8],
        (audio, videos): (Option<&'a [u8]>, Option<&'a [u8]>),
        questions: &'a [u8],
        count: usize,
        question: for<'b> fn(&'b [u8]) -> Result<Question<'b>>,
    ) -> Self {
        Self {
            input,
            audio,
            videos,
            questions,
            count,
            question,
        }
    }

    /// How many questions the request asks.
    pub(crate) const fn question_count(&self) -> usize {
        self.count
    }

    /// The questions, in order, each read from the array as it is reached.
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
    if bytes.len() > limit || spans::exceeds_max_depth(bytes, 100) {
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

/// The far end's answer to a decision request, as a dialect's reader states it: the model that
/// answered, its answer to each question (read as it is reached, in the request's order), and the
/// counts it reports. Nothing is copied out of the far end's document.
pub(crate) struct Answer<'a> {
    pub(crate) model: &'a str,
    /// The far end's answers, judged to hold one per question when the answer was read.
    answers: &'a [u8],
    /// The reader that judged them, stating the answer to question `at` as it is reached.
    verdict: for<'b> fn(&'b [u8], usize, &Question<'b>) -> Result<Verdict<'b>>,
    /// The counts, where the far end reported any.
    pub(crate) usage: Option<Usage<'a>>,
}

impl<'a> Answer<'a> {
    /// The answer a dialect's reader judged: `answers` holds one answer per question, each stated
    /// by `verdict`.
    pub(crate) const fn new(
        model: &'a str,
        answers: &'a [u8],
        verdict: for<'b> fn(&'b [u8], usize, &Question<'b>) -> Result<Verdict<'b>>,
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
        (self.verdict)(self.answers, at, question)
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

/// Each option's probability in a question's answer, read as it is reached.
pub(crate) struct Probabilities<'a> {
    raw: &'a [u8],
    /// The reader that states the probability of option `index`, judged as it is read.
    at: for<'b> fn(&'b [u8], usize) -> Result<&'b [u8]>,
}

impl<'a> Probabilities<'a> {
    pub(crate) const fn new(
        raw: &'a [u8],
        at: for<'b> fn(&'b [u8], usize) -> Result<&'b [u8]>,
    ) -> Self {
        Self { raw, at }
    }

    /// The probability of option `index`.
    pub(crate) fn of(&self, index: usize) -> Result<&'a [u8]> {
        (self.at)(self.raw, index)
    }
}

/// The counts an answer reports, each a count the plane's answer can state as it is.
pub(crate) struct Usage<'a> {
    pub(crate) input_tokens: Option<&'a [u8]>,
    pub(crate) output_tokens: Option<&'a [u8]>,
    pub(crate) total_tokens: Option<&'a [u8]>,
}

/// A count a document states: a JSON non-negative integer within `u64`.
pub(crate) fn token(raw: &[u8]) -> Option<u64> {
    sonic_rs::from_slice::<u64>(raw).ok()
}
