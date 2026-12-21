// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Dialect-neutral `classify_v1` contract (`/busbar/decisions/v1/classify`): request parsing
//! and normalized response validation. Provider evidence is stripped before returning.
use crate::doc::{self, Put, Unescaped};
use crate::ir::decision;
use crate::spans;
use serde::Deserialize;

pub(crate) type Result<T> = core::result::Result<T, &'static str>;

pub(crate) const NULL: &[u8] = b"null";

pub(crate) struct Answer<'a> {
    pub(crate) chosen: usize,
    pub(crate) confidence: Option<Confidence<'a>>,
    pub(crate) probabilities: Option<Probs<'a>>,
    /// Trailing JSON fragment: `,"schema":..,"source":..,"version":1}`.
    pub(crate) provenance: &'static [u8],
}

pub(crate) struct Confidence<'a> {
    source: &'a [u8],
    exact: doc::Decimal<'a>,
    pub(crate) approximate: f64,
}

impl<'a> Confidence<'a> {
    pub(crate) fn parse(source: &'a [u8]) -> Option<Self> {
        let (exact, approximate) = checked_probability(source)?;
        Some(Self {
            source,
            exact,
            approximate,
        })
    }
}

pub(crate) type Reader = for<'a> fn(&Request, &'a [u8]) -> Result<Answer<'a>>;

#[derive(Clone, Copy)]
pub(crate) enum Probs<'a> {
    Named(&'a [u8]),
    /// Array of `{value, probability}` indexed by tier slot byte offset.
    Listed(&'a [u8], [u32; MAX_TIERS]),
    /// Object keyed by positional [`crate::ir::decision::id`] (`c000`, ...).
    Placed(&'a [u8]),
}

impl<'a> Probs<'a> {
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
pub(crate) const MAX_TIERS: usize = 32;
pub(crate) const PATH: &str = "/busbar/decisions/v1/classify";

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
    pub(crate) fn label(&self) -> &str {
        &self.label
    }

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
    /// Sorted by label after parsing for binary search and adjacent duplicate detection.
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

    pub(crate) fn model(&self) -> &str {
        &self.model
    }

    pub(crate) fn messages(&self) -> impl DoubleEndedIterator<Item = (&str, &str)> {
        self.messages
            .iter()
            .map(|message| (message.role.as_str(), message.text.as_str()))
    }

    pub(crate) fn tiers(&self) -> &[Tier] {
        &self.tiers
    }

    pub(crate) fn tier_of(&self, label: Option<&[u8]>) -> Option<usize> {
        label
            .filter(|label| label.first() == Some(&b'"'))
            .and_then(|label| {
                self.tiers
                    .binary_search_by(|t| t.label.bytes().cmp(Unescaped::of(label)))
                    .ok()
            })
    }

    pub(crate) fn listed<'a>(&self, list: &'a [u8]) -> Result<Probs<'a>> {
        const INCOMPLETE: &str = "incomplete probabilities";
        let mut starts = [u32::MAX; MAX_TIERS];
        let mut named = 0;
        for element in doc::Elems::new(list).ok_or(INCOMPLETE)? {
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

    /// Parses a typed-question `choice` answer; assumes [`Self::normalize`] verified unique keys.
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
        // Ignore undocumented `confidence` fields on dialects that do not define one.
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
        out.extend_from_slice(br#"{"confidence":"#);
        match answer.confidence {
            Some(c) => {
                let start = out.len();
                busbar_plugin_sdk::json::to_writer(&mut *out, &c.approximate)
                    .map_err(|_| "classification encoding failed")?;
                // Preserve exact decimal text when f64 serialization loses precision.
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

pub(crate) fn only_element(array: &[u8]) -> Option<&[u8]> {
    let mut elems = doc::Elems::new(array)?;
    let first = elems.next()?;
    elems.next().is_none().then_some(first)
}

pub(crate) const EXACT_SUM: f64 = 1e-6;
/// Float32 softmax tolerance (`abs(fsum - 1) <= 1e-5`).
pub(crate) const FLOAT32_SOFTMAX_SUM: f64 = 1e-5;

/// Validates probability completeness, sum-to-one mass, and winner consistency; returns `(first_max_idx, chosen_prob)`.
pub(crate) fn consistent(
    tiers: &[Tier],
    chosen: usize,
    numbers: Probs<'_>,
    tolerance: f64,
) -> Result<(usize, f64)> {
    let mut sum = 0.0_f64;
    let mut highest = None;
    let mut first = 0;
    let mut selected = None;
    for (at, tier) in tiers.iter().enumerate() {
        let (p, approximate) = numbers
            .of(at, tier)
            .and_then(checked_probability)
            .ok_or("invalid probabilities")?;
        sum += approximate;
        if highest.is_none_or(|highest| p.cmp(highest).is_gt()) {
            highest = Some(p);
            first = at;
        }
        if at == chosen {
            selected = Some((p, approximate));
        }
    }
    // Account for f64 parse and accumulation rounding near 1.0.
    let rounding = tiers.len() as f64 * f64::EPSILON;
    if !(1.0 - tolerance - rounding..=1.0 + tolerance + rounding).contains(&sum) {
        return Err("unnormalized probabilities");
    }
    let (selected, probability) = selected.ok_or("missing selected probability")?;
    if highest.is_some_and(|highest| highest.cmp(selected).is_gt()) {
        return Err("choice contradicts probabilities");
    }
    Ok((first, probability))
}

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
