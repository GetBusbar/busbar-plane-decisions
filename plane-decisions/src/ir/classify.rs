// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The classify contract (`/busbar/decisions/v1/classify`), Busbar's own: the versioned, bounded
//! request, the one question it asks, and the normalized answer. It names no dialect: a member is
//! asked through its dialect's writer and answers through its dialect's reader, both reached
//! through the registry ([`crate::dialect::classify_request`], [`crate::dialect::classify_answer`]).
//! Provider evidence never leaves the plane: only the normalized answer is written.
use crate::doc::{self, Put, Unescaped};
use crate::ir::decision;
use crate::spans;
use serde::Deserialize;

pub(crate) type Result<T> = core::result::Result<T, &'static str>;

/// JSON `null`.
pub(crate) const NULL: &[u8] = b"null";

/// A member's answer read into the contract: the chosen tier (an index into
/// [`Request::tiers`]), the confidence, each tier's probabilities as written, and the
/// `schema`/`source` members that close the normalized answer, as the answering dialect names
/// them.
pub(crate) struct Answer<'a> {
    pub(crate) chosen: usize,
    pub(crate) confidence: Option<Confidence<'a>>,
    pub(crate) probabilities: Option<Probs<'a>>,
    /// The bytes after the `probabilities` member: `,"schema":..,"source":..,"version":1}`.
    pub(crate) provenance: &'static [u8],
}

/// A validated confidence and its usual floating-point representation.
pub(crate) struct Confidence<'a> {
    source: &'a [u8],
    exact: doc::Decimal<'a>,
    approximate: f64,
}

impl<'a> Confidence<'a> {
    /// A JSON confidence from 0 to 1.
    pub(crate) fn parse(source: &'a [u8]) -> Option<Self> {
        let (exact, approximate) = checked_probability(source)?;
        Some(Self {
            source,
            exact,
            approximate,
        })
    }
}

/// The reader of a dialect: a member's whole answer document (its trimmed JSON value) read into
/// the contract for `request`.
pub(crate) type Reader = for<'a> fn(&Request, &'a [u8]) -> Result<Answer<'a>>;

/// The probabilities of an answer, kept as the text the provider wrote and read per tier.
#[derive(Clone, Copy)]
pub(crate) enum Probs<'a> {
    /// An object with one member per tier label.
    Named(&'a [u8]),
    /// An array of `{value, probability}`, one element per tier, indexed in one walk
    /// ([`Request::listed`]): each tier's probability as its offset in the array, by place.
    Listed(&'a [u8], [u32; MAX_TIERS]),
    /// An object with one member per tier, named by the tier's place in label order as the
    /// request named it ([`crate::ir::decision::id`] `c`).
    Placed(&'a [u8]),
}

impl<'a> Probs<'a> {
    /// The probability text written for `tier`, the `at`th tier in label order.
    pub(crate) fn of(self, at: usize, tier: &Tier) -> Option<&'a [u8]> {
        match self {
            Self::Named(map) => doc::member(map, &tier.label),
            Self::Placed(map) => doc::member(map, decision::id_text(&decision::id(b'c', at))),
            Self::Listed(list, starts) => {
                let start = usize::try_from(*starts.get(at)?).ok()?;
                list.get(start..spans::value_end(list, start)?)
            }
        }
    }
}

pub(crate) const MAX_BYTES: usize = 65_536;
/// The most tiers a request may name.
pub(crate) const MAX_TIERS: usize = 32;
pub(crate) const PATH: &str = "/busbar/decisions/v1/classify";

/// What the provider is asked to judge the latest request by.
pub(crate) const INSTRUCTIONS: &str = "Select the tier that best describes the complexity of the latest user request, using preceding messages only as context.";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tier {
    label: String,
    description: String,
    #[serde(default)]
    examples: Vec<String>,
}

impl Tier {
    /// The tier's label.
    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    /// The criterion the provider reads for this tier: its description and examples, as JSON.
    pub(crate) fn criterion(&self, put: Put<'_>) {
        put(br#"{"description":"#);
        doc::put_string(&self.description, &mut *put);
        put(br#","examples":["#);
        for (at, example) in self.examples.iter().enumerate() {
            if at != 0 {
                put(b",");
            }
            doc::put_string(example, &mut *put);
        }
        put(b"]}");
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    version: u32,
    model: String,
    messages: Vec<Message>,
    /// Sorted by label once parsed: a label is found by search, and a repeat sits beside its twin.
    tiers: Vec<Tier>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    role: String,
    text: String,
}

impl Request {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_BYTES {
            return Err("classification input exceeds byte limit");
        }
        let mut request: Self =
            busbar_plugin_sdk::json::parse(bytes).map_err(|_| "invalid classification request")?;
        // Ordered at insert (stable: equal labels stay adjacent for the duplicate check). A tier
        // list over the cap is refused below, so it is not worth ordering.
        if request.tiers.len() <= MAX_TIERS {
            let given = std::mem::take(&mut request.tiers);
            for tier in given {
                let at = request.tiers.partition_point(|t| t.label <= tier.label);
                request.tiers.insert(at, tier);
            }
        }
        if request.version != 1
            || request.model.is_empty()
            || !(2..=32).contains(&request.tiers.len())
            || request
                .tiers
                .windows(2)
                .any(|pair| pair[0].label == pair[1].label)
            || request
                .tiers
                .iter()
                .any(|t| t.label.is_empty() || t.label.len() > 128 || t.description.is_empty())
            || request.messages.is_empty()
            || request.messages.len() > 33
            || request
                .messages
                .last()
                .is_none_or(|m| m.role != "user" || m.text.is_empty())
            || request
                .messages
                .iter()
                .any(|m| !matches!(m.role.as_str(), "user" | "assistant"))
        {
            return Err("invalid classification version, tiers, or text window");
        }
        Ok(request)
    }

    /// The caller's model.
    pub(crate) fn model(&self) -> &str {
        &self.model
    }

    /// The window, in order: each message's role and text.
    pub(crate) fn messages(&self) -> impl DoubleEndedIterator<Item = (&str, &str)> {
        self.messages
            .iter()
            .map(|message| (message.role.as_str(), message.text.as_str()))
    }

    /// The tiers, in label order.
    pub(crate) fn tiers(&self) -> &[Tier] {
        &self.tiers
    }

    /// The tier a label string `label` names, where it is one.
    pub(crate) fn tier_of(&self, label: Option<&[u8]>) -> Option<usize> {
        label
            .filter(|label| label.first() == Some(&b'"'))
            .and_then(|label| {
                self.tiers
                    .binary_search_by(|t| t.label.bytes().cmp(Unescaped::of(label)))
                    .ok()
            })
    }

    /// The `[{value, probability}]` array `list` indexed in one walk: every element names a tier
    /// by its `value` and carries a `probability`, and every tier is named exactly once.
    pub(crate) fn listed<'a>(&self, list: &'a [u8]) -> Result<Probs<'a>> {
        const INCOMPLETE: &str = "incomplete probabilities";
        let mut starts = [u32::MAX; MAX_TIERS];
        let mut named = 0;
        for element in doc::Elems::new(list).ok_or(INCOMPLETE)? {
            // An element past the tier count is refused before its members are read.
            if named == self.tiers.len() {
                return Err(INCOMPLETE);
            }
            let slot = self
                .tier_of(doc::member(element, "value"))
                .and_then(|at| starts.get_mut(at))
                .filter(|slot| **slot == u32::MAX)
                .ok_or(INCOMPLETE)?;
            let probability = doc::member(element, "probability").ok_or("invalid probabilities")?;
            let start = probability
                .as_ptr()
                .addr()
                .wrapping_sub(list.as_ptr().addr());
            *slot = u32::try_from(start).map_err(|_| INCOMPLETE)?;
            named += 1;
        }
        if named != self.tiers.len() {
            return Err(INCOMPLETE);
        }
        Ok(Probs::Listed(list, starts))
    }

    /// The conversation as a typed-question state, a JSON array of `{role, text}`.
    pub(crate) fn state(&self, put: Put<'_>) {
        put(b"[");
        for (at, message) in self.messages.iter().enumerate() {
            if at != 0 {
                put(b",");
            }
            put(br#"{"role":"#);
            doc::put_string(&message.role, &mut *put);
            put(br#","text":"#);
            doc::put_string(&message.text, &mut *put);
            put(b"}");
        }
        put(b"]");
    }

    /// The one question asked, as a typed-question map: the tiers' criteria, each a JSON text kept
    /// as a string.
    pub(crate) fn questions(&self, put: Put<'_>) {
        put(br#"{"complexity":{"criteria":{"#);
        for (at, tier) in self.tiers.iter().enumerate() {
            if at != 0 {
                put(b",");
            }
            doc::put_string(&tier.label, &mut *put);
            put(b":\"");
            tier.criterion(&mut |piece: &[u8]| doc::put_escaped(piece, &mut *put));
            put(b"\"");
        }
        put(br#"},"instructions":"#);
        doc::put_string(INSTRUCTIONS, &mut *put);
        put(br#","type":"choice"}}"#);
    }

    /// The answer `answer` to the one question of a typed-question map ([`Request::questions`]):
    /// a `choice` naming one tier label; its `confidence`, read only where the dialect documents
    /// one (`confident`), absent or a number from 0 to 1; its `probabilities`, when present, an
    /// object naming every tier once and nothing else. [`Self::normalize`] has already checked for
    /// unique member names. `tolerance` bounds the probabilities' drift from a sum of one;
    /// `provenance` closes the normalized answer.
    pub(crate) fn choice<'a>(
        &self,
        answer: &'a [u8],
        confident: bool,
        tolerance: f64,
        provenance: &'static [u8],
    ) -> Result<Answer<'a>> {
        if !doc::names(doc::member(answer, "type"), "choice") {
            return Err("unsupported classifier answer schema");
        }
        let chosen = self
            .tier_of(doc::member(answer, "choice"))
            .ok_or("unknown classifier label")?;
        // A dialect without a documented confidence gives none: an unknown extension does not get
        // the semantics of a documented confidence field.
        let confidence = if confident {
            match doc::member(answer, "confidence") {
                None | Some(NULL) => None,
                Some(v) => Some(Confidence::parse(v).ok_or("invalid confidence")?),
            }
        } else {
            None
        };
        let probabilities = match doc::member(answer, "probabilities") {
            None | Some(NULL) => None,
            Some(map) => {
                if doc::member_count(map) != Some(self.tiers.len()) {
                    return Err("incomplete probabilities");
                }
                let numbers = Probs::Named(map);
                consistent(&self.tiers, chosen, numbers, tolerance)?;
                Some(numbers)
            }
        };
        Ok(Answer {
            chosen,
            confidence,
            probabilities,
            provenance,
        })
    }

    /// The member's answer `bytes`, read by its dialect's `read`er, as the contract's normalized
    /// answer, appended to `out`.
    pub(crate) fn normalize(&self, bytes: &[u8], read: Reader, out: &mut Vec<u8>) -> Result<()> {
        if bytes.len() > MAX_BYTES {
            return Err("classification response exceeds byte limit");
        }
        if !super::request::valid_classifier(bytes) {
            return Err("invalid classifier JSON");
        }
        if !crate::driven::unique_names(bytes) {
            return Err("invalid classifier JSON or duplicate object member");
        }
        let value = doc::trimmed(bytes).ok_or("invalid classifier JSON")?;
        let answer = read(self, value)?;
        let label = &self.tiers[answer.chosen].label;
        // No score-to-confidence formula is inferred. A calibration is not asserted.
        out.extend_from_slice(br#"{"confidence":"#);
        match answer.confidence {
            Some(c) => {
                let start = out.len();
                busbar_plugin_sdk::json::to_writer(&mut *out, &c.approximate)
                    .map_err(|_| "classification encoding failed")?;
                // Keep the usual encoding if it represents the same decimal value.
                let written = doc::Decimal::from_json(&out[start..]);
                if !written.is_some_and(|p| p.cmp(c.exact).is_eq()) {
                    out.truncate(start);
                    out.extend_from_slice(c.source);
                }
            }
            None => out.extend_from_slice(NULL),
        }
        out.extend_from_slice(br#","label":"#);
        doc::push_string(out, label.bytes());
        out.extend_from_slice(br#","probabilities":"#);
        match answer.probabilities {
            // The names are exactly the tiers' labels, each over a probability: in name order.
            Some(numbers) => {
                out.push(b'{');
                for (at, tier) in self.tiers.iter().enumerate() {
                    if at != 0 {
                        out.push(b',');
                    }
                    doc::push_string(out, tier.label.bytes());
                    out.push(b':');
                    doc::push_number(out, numbers.of(at, tier).unwrap_or(NULL));
                }
                out.push(b'}');
            }
            None => out.extend_from_slice(NULL),
        }
        out.extend_from_slice(answer.provenance);
        Ok(())
    }
}

/// The one element of the array `array`, where it holds just one.
pub(crate) fn only_element(array: &[u8]) -> Option<&[u8]> {
    let mut elems = doc::Elems::new(array)?;
    let first = elems.next()?;
    elems.next().is_none().then_some(first)
}

/// The sum tolerance of a dialect whose contract states its probabilities exactly.
pub(crate) const EXACT_SUM: f64 = 1e-6;
/// NanoJev's own server accepts `abs(fsum - 1) <= 1e-5` for its float32 softmax.
pub(crate) const NANOJEV_SUM: f64 = 1e-5;

/// Google's answers are display-rounded (its guide's examples sum to 0.999 and 1.01): at most half
/// a hundredth of drift per option.
pub(crate) fn rounded_sum(options: usize) -> f64 {
    options as f64 * 0.005
}

/// Whether `numbers` holds a probability for each tier, their sum is within `tolerance` of one,
/// and none exceeds the exact probability of the `chosen` tier.
pub(crate) fn consistent(
    tiers: &[Tier],
    chosen: usize,
    numbers: Probs<'_>,
    tolerance: f64,
) -> Result<()> {
    let mut sum = 0.0_f64;
    let mut highest = None;
    let mut selected = None;
    for (at, tier) in tiers.iter().enumerate() {
        let (p, approximate) = numbers
            .of(at, tier)
            .and_then(checked_probability)
            .ok_or("invalid probabilities")?;
        sum += approximate;
        if highest.is_none_or(|highest| p.cmp(highest).is_gt()) {
            highest = Some(p);
        }
        if at == chosen {
            selected = Some(p);
        }
    }
    // Allow for rounding both when parsing each term and when adding it near a total of one.
    let rounding = tiers.len() as f64 * f64::EPSILON;
    if !(1.0 - tolerance - rounding..=1.0 + tolerance + rounding).contains(&sum) {
        return Err("unnormalized probabilities");
    }
    let selected = selected.ok_or("missing selected probability")?;
    if highest.is_some_and(|highest| highest.cmp(selected).is_gt()) {
        return Err("choice contradicts probabilities");
    }
    Ok(())
}

/// A JSON probability from 0 to 1: exact, and as the nearest `f64`.
pub(crate) fn checked_probability(value: &[u8]) -> Option<(doc::Decimal<'_>, f64)> {
    let exact = doc::Decimal::from_json(value).filter(|p| p.is_between(b"0", b"1"))?;
    let approximate = core::str::from_utf8(value).ok()?.parse::<f64>().ok()?;
    (0.0..=1.0)
        .contains(&approximate)
        .then_some((exact, approximate))
}

#[cfg(test)]
#[path = "../tests/classify_ir.rs"]
mod tests;
