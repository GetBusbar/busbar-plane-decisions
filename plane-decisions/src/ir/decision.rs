//! Borrowed typed-question decision IR shared between dialect readers and writers.

use super::request;
use crate::{doc, driven, spans};

pub(crate) const REQUEST_LIMIT: usize = 32 * 1024 * 1024;
pub(crate) const REPLY_LIMIT: usize = 4 * 1024 * 1024;
pub(crate) const MAX_DOCUMENT_DEPTH: usize = 100;
pub(crate) type Result<T> = core::result::Result<T, &'static str>;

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
    pub(crate) input: &'a [u8],
    pub(crate) audio: Option<&'a [u8]>,
    pub(crate) videos: Option<&'a [u8]>,
    questions: &'a [u8],
    len: usize,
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

    pub(crate) fn questions(&self) -> impl Iterator<Item = Result<Question<'a>>> {
        doc::Elems::new(self.questions)
            .into_iter()
            .flatten()
            .map(self.question)
    }
}

pub(crate) const MISSING: &str = "missing required decision field";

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

#[derive(Clone, Copy)]
pub(crate) struct Options<'a> {
    raw: &'a [u8],
    len: usize,
    option: for<'b> fn(&'b [u8]) -> Result<OptionText<'b>>,
}

impl<'a> Options<'a> {
    pub(crate) const fn new(
        raw: &'a [u8],
        len: usize,
        option: for<'b> fn(&'b [u8]) -> Result<OptionText<'b>>,
    ) -> Self {
        Self { raw, len, option }
    }

    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = Result<OptionText<'a>>> {
        doc::Elems::new(self.raw)
            .into_iter()
            .flatten()
            .map(self.option)
    }
}

/// Max slot table capacity (up to 255 options per question, 128 questions per request).
pub(crate) const MAX_SLOTS: usize = 255;
pub(crate) const MAX_LEVELS: usize = 10;

pub(crate) type Slots<'a> = [Option<&'a [u8]>; MAX_SLOTS];

pub(crate) struct Answer<'a> {
    pub(crate) model: &'a str,
    answers: Slots<'a>,
    verdict: for<'b> fn(&'b [u8], &Question<'b>) -> Result<Verdict<'b>>,
    pub(crate) usage: Option<Usage<'a>>,
}

impl<'a> Answer<'a> {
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
        options: Options<'a>,
        probabilities: Probabilities<'a>,
    },
}

pub(crate) struct Probabilities<'a> {
    raw: &'a [u8],
    place: fn(&[u8]) -> Option<usize>,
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

    pub(crate) fn located(&self) -> Result<Located<'a>> {
        Ok(Located {
            slots: slots(self.raw, self.place)?,
            judge: self.judge,
        })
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

pub(crate) struct Usage<'a> {
    pub(crate) input_tokens: Option<&'a [u8]>,
    pub(crate) output_tokens: Option<&'a [u8]>,
    pub(crate) total_tokens: Option<&'a [u8]>,
}

pub(crate) fn token(raw: &[u8]) -> Option<u64> {
    busbar_plugin_sdk::json::parse::<u64>(raw).ok()
}
