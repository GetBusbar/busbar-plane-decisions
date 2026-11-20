// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Versioned, bounded classification adapter. Provider evidence never leaves this adapter.
use crate::doc::{self, Put, Unescaped};
use crate::driven::tail::{DIALECT_NANOJEV, DIALECT_OPENAI};
use serde::Deserialize;

/// A normalized answer's parts: the chosen tier (an index), the confidence, and each tier's
/// probabilities as written.
type Answer<'a> = (usize, Option<f64>, Option<Probs<'a>>);

/// The probabilities of an answer, kept as the text the provider wrote and read per tier.
#[derive(Clone, Copy)]
enum Probs<'a> {
    /// An object with one member per tier label.
    Named(&'a [u8]),
    /// An array of `{value, probability}`, one element per tier.
    Listed(&'a [u8]),
}

impl<'a> Probs<'a> {
    /// The probability text written for `tier`.
    fn of(self, tier: &Tier) -> Option<&'a [u8]> {
        match self {
            Self::Named(map) => doc::member(map, &tier.label),
            Self::Listed(list) => doc::Elems::new(list)?.find_map(|element| {
                let value =
                    doc::member(element, "value").filter(|value| value.first() == Some(&b'"'))?;
                if tier.label.bytes().eq(Unescaped::of(value)) {
                    doc::member(element, "probability")
                } else {
                    None
                }
            }),
        }
    }
}

pub(crate) const MAX_BYTES: usize = 65_536;
pub(crate) const PATH: &str = "/busbar/decisions/v1/classify";

/// What the provider is asked to judge the latest request by.
const INSTRUCTIONS: &str = "Select the tier that best describes the complexity of the latest user request, using preceding messages only as context.";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tier {
    label: String,
    description: String,
    #[serde(default)]
    examples: Vec<String>,
}

impl Tier {
    /// The criterion the provider reads for this tier: its description and examples, as JSON.
    fn criterion(&self, put: Put<'_>) {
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
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() > MAX_BYTES {
            return Err("classification input exceeds byte limit");
        }
        let mut request: Self =
            sonic_rs::from_slice(bytes).map_err(|_| "invalid classification request")?;
        // Ordered at insert (stable: equal labels stay adjacent for the duplicate check). A tier
        // list over the cap is refused below, so it is not worth ordering.
        if request.tiers.len() <= 32 {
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

    /// The conversation as the provider reads it, a JSON array of `{role, text}`.
    fn state(&self, put: Put<'_>) {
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

    /// The one question asked: the tiers' criteria, each a JSON text kept as a string.
    fn questions(&self, put: Put<'_>) {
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

    /// The OpenAI request: the window as `input` messages and the one `choice` question, whose
    /// choices are the tiers (a value, and the criterion JSON text as its description).
    fn openai_body(&self, upstream: Option<&str>, put: Put<'_>) {
        put(br#"{"input":["#);
        for (at, message) in self.messages.iter().enumerate() {
            if at != 0 {
                put(b",");
            }
            put(br#"{"content":"#);
            doc::put_string(&message.text, &mut *put);
            put(br#","role":"#);
            doc::put_string(&message.role, &mut *put);
            put(br#","type":"message"}"#);
        }
        put(br#"],"model":"#);
        doc::put_string(upstream.unwrap_or(&self.model), &mut *put);
        put(br#","questions":[{"choices":["#);
        for (at, tier) in self.tiers.iter().enumerate() {
            if at != 0 {
                put(b",");
            }
            put(br#"{"description":""#);
            tier.criterion(&mut |piece: &[u8]| doc::put_escaped(piece, &mut *put));
            put(br#"","value":"#);
            doc::put_string(&tier.label, &mut *put);
            put(b"}");
        }
        put(br#"],"instructions":"#);
        doc::put_string(INSTRUCTIONS, &mut *put);
        put(br#","name":"complexity","type":"choice"}]}"#);
    }

    /// The request the provider is sent in `dialect`, appended to `out`.
    pub(crate) fn provider_body(&self, dialect: u32, upstream: Option<&str>, out: &mut Vec<u8>) {
        let mut put = |piece: &[u8]| out.extend_from_slice(piece);
        if dialect == DIALECT_OPENAI {
            self.openai_body(upstream, &mut put);
        } else if dialect == DIALECT_NANOJEV {
            put(br#"{"states":[{"id":"complexity","questions":"#);
            self.questions(&mut put);
            put(br#","state":""#);
            self.state(&mut |piece: &[u8]| doc::put_escaped(piece, &mut put));
            put(br#""}]}"#);
        } else {
            put(br#"{"model":"#);
            doc::put_string(upstream.unwrap_or(&self.model), &mut put);
            put(br#","questions":"#);
            self.questions(&mut put);
            put(br#","state":"#);
            self.state(&mut put);
            put(b"}");
        }
    }

    /// The provider's answer `bytes` of `dialect` as this adapter's, appended to `out`.
    pub(crate) fn normalize(
        &self,
        bytes: &[u8],
        dialect: u32,
        out: &mut Vec<u8>,
    ) -> Result<(), &'static str> {
        const NULL: &[u8] = b"null";
        if bytes.len() > MAX_BYTES {
            return Err("classification response exceeds byte limit");
        }
        sonic_rs::from_slice::<serde::de::IgnoredAny>(bytes)
            .map_err(|_| "invalid classifier JSON")?;
        let value = doc::trimmed(bytes).ok_or("invalid classifier JSON")?;
        let (chosen, confidence, probabilities) = if dialect == DIALECT_OPENAI {
            self.openai_answer(value)?
        } else {
            let answers = if dialect == DIALECT_NANOJEV {
                let state = doc::member(value, "states")
                    .and_then(only_element)
                    .ok_or("invalid classifier states")?;
                if !doc::names(doc::member(state, "id"), "complexity") {
                    return Err("classifier state mismatch");
                }
                doc::member(state, "answers")
            } else {
                doc::member(value, "answers")
            };
            let answer = answers
                .and_then(|answers| doc::member(answers, "complexity"))
                .unwrap_or(NULL);
            if !doc::names(doc::member(answer, "type"), "choice") {
                return Err("unsupported classifier answer schema");
            }
            let chosen = doc::member(answer, "choice")
                .filter(|choice| choice.first() == Some(&b'"'))
                .and_then(|choice| {
                    self.tiers
                        .binary_search_by(|t| t.label.bytes().cmp(Unescaped::of(choice)))
                        .ok()
                })
                .ok_or("unknown classifier label")?;
            // Native NanoJev Choice has probabilities but no confidence field. Do not give an
            // unknown extension the semantics of Jev's documented confidence field.
            let confidence = if dialect == DIALECT_NANOJEV {
                None
            } else {
                match doc::member(answer, "confidence") {
                    None | Some(NULL) => None,
                    Some(v) => Some(probability(v).ok_or("invalid confidence")?),
                }
            };
            let probabilities = match doc::member(answer, "probabilities") {
                None | Some(NULL) => None,
                Some(map) => {
                    if map.first() != Some(&b'{')
                        || doc::distinct_keys(map) != Some(self.tiers.len())
                    {
                        return Err("incomplete probabilities");
                    }
                    consistent(&self.tiers, chosen, |tier| {
                        doc::member(map, &tier.label).and_then(probability)
                    })?;
                    Some(Probs::Named(map))
                }
            };
            (chosen, confidence, probabilities)
        };
        let label = &self.tiers[chosen].label;
        // No score-to-confidence formula is inferred. NanoJev calibration is not asserted.
        out.extend_from_slice(br#"{"confidence":"#);
        match confidence {
            Some(c) => {
                sonic_rs::to_writer(&mut *out, &c).map_err(|_| "classification encoding failed")?
            }
            None => out.extend_from_slice(NULL),
        }
        out.extend_from_slice(br#","label":"#);
        doc::push_string(out, label.bytes());
        out.extend_from_slice(br#","probabilities":"#);
        match probabilities {
            // The names are exactly the tiers' labels, each over a probability: in name order.
            Some(numbers) => {
                out.push(b'{');
                for (at, tier) in self.tiers.iter().enumerate() {
                    if at != 0 {
                        out.push(b',');
                    }
                    doc::push_string(out, tier.label.bytes());
                    out.push(b':');
                    doc::push_number(out, numbers.of(tier).unwrap_or(NULL));
                }
                out.push(b'}');
            }
            None => out.extend_from_slice(NULL),
        }
        let tail: &[u8] = match dialect {
            DIALECT_NANOJEV => br#","schema":"nanojev-choice-v1","source":"nanojev","version":1}"#,
            DIALECT_OPENAI => {
                br#","schema":"openai-choice-v1","source":"openai-decisions","version":1}"#
            }
            _ => br#","schema":"jev-choice-v1","source":"jev","version":1}"#,
        };
        out.extend_from_slice(tail);
        Ok(())
    }

    /// An OpenAI Decisions answer read as this adapter's: `answers` holds exactly one `choice`
    /// whose `choice` is one tier label (a string), `confidence` is absent or a number from 0 to 1,
    /// and `probabilities` (`[{value, probability}]`), when present, names every tier once and
    /// nothing else. Returns the chosen tier, the confidence and each tier's probability text.
    fn openai_answer<'a>(&self, value: &'a [u8]) -> Result<Answer<'a>, &'static str> {
        const NULL: &[u8] = b"null";
        let answer = doc::member(value, "answers")
            .and_then(only_element)
            .ok_or("invalid classifier answers")?;
        if !doc::names(doc::member(answer, "type"), "choice") {
            return Err("unsupported classifier answer schema");
        }
        let tier_of = |label: Option<&[u8]>| {
            label
                .filter(|label| label.first() == Some(&b'"'))
                .and_then(|label| {
                    self.tiers
                        .binary_search_by(|t| t.label.bytes().cmp(Unescaped::of(label)))
                        .ok()
                })
        };
        let chosen = tier_of(doc::member(answer, "choice")).ok_or("unknown classifier label")?;
        let confidence = match doc::member(answer, "confidence") {
            None | Some(NULL) => None,
            Some(v) => Some(probability(v).ok_or("invalid confidence")?),
        };
        let probabilities = match doc::member(answer, "probabilities") {
            None | Some(NULL) => None,
            Some(list) => {
                // Every element names a tier and carries a probability; as many elements as
                // tiers, each tier then found, means each is named exactly once.
                let mut elements = 0;
                for element in doc::Elems::new(list).ok_or("incomplete probabilities")? {
                    tier_of(doc::member(element, "value")).ok_or("incomplete probabilities")?;
                    doc::member(element, "probability").ok_or("invalid probabilities")?;
                    elements += 1;
                }
                let numbers = Probs::Listed(list);
                if elements != self.tiers.len() {
                    return Err("incomplete probabilities");
                }
                for tier in &self.tiers {
                    numbers.of(tier).ok_or("incomplete probabilities")?;
                }
                consistent(&self.tiers, chosen, |tier| {
                    numbers.of(tier).and_then(probability)
                })?;
                Some(numbers)
            }
        };
        Ok((chosen, confidence, probabilities))
    }
}

/// The one element of the array `array`, where it holds just one.
fn only_element(array: &[u8]) -> Option<&[u8]> {
    let mut elems = doc::Elems::new(array)?;
    let first = elems.next()?;
    elems.next().is_none().then_some(first)
}

/// Whether the probabilities `of` reads for each of the request's `tiers`, in tier order, are
/// all present, sum to one, and none is above the `chosen` tier's. The walk is over this
/// request's own tiers, never over state.
fn consistent<'t>(
    tiers: &'t [Tier],
    chosen: usize,
    mut of: impl FnMut(&'t Tier) -> Option<f64>,
) -> Result<(), &'static str> {
    let mut sum = 0.0_f64;
    let mut highest = 0.0_f64;
    let mut selected = None;
    for (at, tier) in tiers.iter().enumerate() {
        let p = of(tier).ok_or("invalid probabilities")?;
        sum += p;
        highest = highest.max(p);
        if at == chosen {
            selected = Some(p);
        }
    }
    if (sum - 1.0_f64).abs() > 1e-6 {
        return Err("unnormalized probabilities");
    }
    let selected = selected.ok_or("missing selected probability")?;
    if highest > selected {
        return Err("choice contradicts probabilities");
    }
    Ok(())
}

/// `value`, a number, as a probability: finite, from 0 to 1.
fn probability(value: &[u8]) -> Option<f64> {
    if !value
        .first()
        .is_some_and(|b| *b == b'-' || b.is_ascii_digit())
    {
        return None;
    }
    core::str::from_utf8(value)
        .ok()?
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sonic_rs::{json, JsonContainerTrait, JsonValueTrait, Value};
    fn request() -> Request {
        Request::parse(br#"{"version":1,"model":"classifier","messages":[{"role":"user","text":"hello"}],"tiers":[{"label":"easy","description":"simple"},{"label":"hard","description":"complex"}]}"#).unwrap()
    }
    fn normalized(r: &Request, bytes: &[u8], dialect: u32) -> Result<Vec<u8>, &'static str> {
        let mut out = Vec::new();
        r.normalize(bytes, dialect, &mut out).map(|()| out)
    }
    fn provider_body(r: &Request, dialect: u32, upstream: Option<&str>) -> Vec<u8> {
        let mut out = Vec::new();
        r.provider_body(dialect, upstream, &mut out);
        out
    }
    /// `value` as the document writer spells it (`doc`: members in name order, the way
    /// `serde_json::Value` spelled them). A sonic-rs object keeps no member order of its own, so
    /// its `to_vec` cannot be the oracle.
    fn spelled(value: &Value) -> Vec<u8> {
        fn spell(value: &Value, out: &mut Vec<u8>) {
            if let Some(object) = value.as_object() {
                let mut members: Vec<(&str, &Value)> = object.iter().collect();
                members.sort_by(|a, b| a.0.cmp(b.0));
                out.push(b'{');
                for (at, (name, member)) in members.into_iter().enumerate() {
                    if at != 0 {
                        out.push(b',');
                    }
                    sonic_rs::to_writer(&mut *out, name).unwrap();
                    out.push(b':');
                    spell(member, out);
                }
                out.push(b'}');
            } else if let Some(array) = value.as_array() {
                out.push(b'[');
                for (at, element) in array.iter().enumerate() {
                    if at != 0 {
                        out.push(b',');
                    }
                    spell(element, out);
                }
                out.push(b']');
            } else {
                sonic_rs::to_writer(&mut *out, value).unwrap();
            }
        }
        let mut out = Vec::new();
        spell(value, &mut out);
        out
    }
    /// [`spelled`], as the text a JSON string carries.
    fn spelled_text(value: &Value) -> String {
        String::from_utf8(spelled(value)).unwrap()
    }
    #[test]
    fn classification_preserves_absent_confidence_and_validates_probabilities() {
        let r = request();
        let out=normalized(&r,br#"{"answers":{"complexity":{"type":"choice","choice":"easy","probabilities":{"easy":0.9,"hard":0.1}}}}"#,0).unwrap();
        assert!(sonic_rs::from_slice::<Value>(&out).unwrap()["confidence"].is_null());
        for body in [
            json!({"choice":"arbitrary","confidence":1.0}),
            json!({"choice":"easy","confidence":1.1}),
            json!({"choice":"easy","probabilities":{"easy":0.8}}),
            json!({"choice":"easy","probabilities":{"easy":0.8,"hard":0.8}}),
            json!({"choice":"easy","probabilities":{"easy":0.2,"hard":0.8}}),
        ] {
            let mut body = body;
            body["type"] = json!("choice");
            assert!(normalized(
                &r,
                &sonic_rs::to_vec(&json!({"answers":{"complexity":body}})).unwrap(),
                0
            )
            .is_err());
        }
    }
    #[test]
    fn classification_dialect_requests_and_nano_answer() {
        let r = request();
        let j: Value = sonic_rs::from_slice(&provider_body(&r, 0, Some("pinned"))).unwrap();
        assert_eq!(j["model"], "pinned");
        assert_eq!(j["questions"]["complexity"]["type"], "choice");
        let n: Value = sonic_rs::from_slice(&provider_body(&r, 1, None)).unwrap();
        assert_eq!(n["states"][0]["id"], "complexity");
        assert_eq!(
            n.as_object().unwrap().len(),
            1,
            "NanoJev only accepts the states envelope"
        );
        let result=normalized(&r,br#"{"states":[{"id":"complexity","answers":{"complexity":{"type":"choice","choice":"hard","confidence":0.99}}}]}"#,1).unwrap();
        assert!(
            sonic_rs::from_slice::<Value>(&result).unwrap()["confidence"].is_null(),
            "unrecognized NanoJev confidence is not assigned Jev semantics"
        );
    }
    /// The bytes the provider and the caller read are the ones the document tree wrote.
    #[test]
    fn classification_bytes_are_the_documents_serialization() {
        let r = request();
        let criteria = json!({
            "easy": spelled_text(&json!({"description":"simple","examples":[]})),
            "hard": spelled_text(&json!({"description":"complex","examples":[]})),
        });
        let questions =
            json!({"complexity":{"type":"choice","instructions":INSTRUCTIONS,"criteria":criteria}});
        let state = json!([{"role":"user","text":"hello"}]);
        assert_eq!(
            provider_body(&r, 0, Some("pinned")),
            spelled(&json!({"model":"pinned","state":state,"questions":questions}))
        );
        assert_eq!(
            provider_body(&r, 1, None),
            spelled(
                &json!({"states":[{"id":"complexity","state":spelled_text(&state),"questions":questions}]})
            )
        );
        let answer = br#"{"answers":{"complexity":{"type":"choice","choice":"easy","confidence":1E0,"probabilities":{"hard":0.1e0,"easy":9E-1}}}}"#;
        assert_eq!(
            String::from_utf8(normalized(&r, answer, 0).unwrap()).unwrap(),
            r#"{"confidence":1.0,"label":"easy","probabilities":{"easy":9e-1,"hard":0.1e+0},"schema":"jev-choice-v1","source":"jev","version":1}"#
        );
    }
}
