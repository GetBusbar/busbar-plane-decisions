//! `nanojev` request, response, classify request, and error envelope writer.

use crate::doc;
use crate::ir::classify::{Request as ClassifyRequest, Result as ClassifyResult};
use crate::ir::decision::{
    self, complement_probability, id, id_text, is_blank_text, non_empty_state, probability,
    put_as_string, put_text_parts, put_usize, validate_text_only_input, Answer, Input,
    Instructions, Kind, Output, Request, Result, Verdict, MAX_CHOICES, MAX_LEVELS, MISSING,
};

/// Borrows `states` verbatim while stripping the routing-only `model` field.
pub(crate) fn routed(body: &[u8]) -> ClassifyResult<[&[u8]; 3]> {
    let states = doc::member(body, "states")
        .filter(|_| doc::member_count(body) == Some(2))
        .filter(|raw| doc::Elems::new(raw).is_some_and(|mut items| items.next().is_some()))
        .ok_or("a routed NanoJev request requires only model and a nonempty states array")?;
    Ok([br#"{"states":"#, states, b"}"])
}

fn require_nonblank(raw: &[u8], out: &mut Output<'_>) -> Result<()> {
    if raw.first() == Some(&b'"') && is_blank_text(raw) {
        return Err("NanoJev requires non-whitespace text");
    }
    put_as_string(raw, out);
    Ok(())
}

pub(crate) fn encode(request: &Request<'_>, bytes: &mut Vec<u8>) -> Result<()> {
    let mut out = Output::new(bytes, decision::REQUEST_LIMIT);
    out.raw(b"{\"states\":[{\"id\":\"s000\",\"state\":");
    match request.input {
        Input::State(raw) => {
            non_empty_state(raw)?;
            out.raw(raw);
        }
        Input::Structured { raw, audio, videos } => {
            validate_text_only_input(raw, audio, videos)?;
            non_empty_state(raw)?;
            out.raw(raw);
        }
    }
    out.raw(b",\"questions\":{");
    for (at, question) in request.questions().enumerate() {
        let question = question?;
        if at != 0 {
            out.raw(b",");
        }
        out.string(id_text(&id(b'q', at)));
        out.raw(b":{\"instructions\":");
        match question
            .instructions
            .ok_or("NanoJev requires non-whitespace instructions")?
        {
            Instructions::Raw(raw) => require_nonblank(raw, &mut out)?,
            Instructions::TextParts(raw) => put_text_parts(
                raw,
                &mut out,
                false,
                Some("NanoJev requires non-whitespace text"),
            )?,
        }
        match &question.kind {
            Kind::Predicate(criteria) => {
                out.raw(b",\"type\":\"boolean\"");
                if let Some(criteria) =
                    criteria.filter(|c| c.when_true.is_some() || c.when_false.is_some())
                {
                    out.raw(b",\"criteria\":{");
                    let mut first = true;
                    if let Some(when_false) = criteria.when_false {
                        out.raw(b"\"false\":");
                        require_nonblank(when_false, &mut out)?;
                        first = false;
                    }
                    if let Some(when_true) = criteria.when_true {
                        if !first {
                            out.raw(b",");
                        }
                        out.raw(b"\"true\":");
                        require_nonblank(when_true, &mut out)?;
                    }
                    out.raw(b"}");
                }
            }
            Kind::Choice(options) => {
                if !(2..=MAX_CHOICES).contains(&options.len()) {
                    return Err("choice requires 2 to 255 options");
                }
                out.raw(b",\"type\":\"choice\",\"criteria\":{");
                for (index, option) in options.iter().enumerate() {
                    let option = option?;
                    if index != 0 {
                        out.raw(b",");
                    }
                    out.string(id_text(&id(b'c', index)));
                    out.raw(b":");
                    out.quoted(|put| {
                        put(b"{\"value\":");
                        put(option.value);
                        if let Some(description) = option.description {
                            put(b",\"description\":");
                            put(description);
                        }
                        put(b"}");
                    });
                }
                out.raw(b"}");
            }
            Kind::Score(options) => {
                if !(2..=MAX_LEVELS).contains(&options.len()) {
                    return Err("score accepts 2 to 10 levels");
                }
                out.raw(b",\"type\":\"score\",\"criteria\":[");
                for (index, option) in options.iter().enumerate() {
                    let option = option?;
                    if index != 0 {
                        out.raw(b",");
                    }
                    out.quoted(|put| {
                        put(b"{\"label\":");
                        put(option.value);
                        if let Some(description) = option.description {
                            put(b",\"description\":");
                            put(description);
                        }
                        put(b"}");
                    });
                }
                out.raw(b"]");
            }
        }
        out.raw(b"}");
    }
    out.raw(b"}}]}");
    out.finish()
}

pub(crate) fn answer(
    request: &Request<'_>,
    answer: &Answer<'_>,
    bytes: &mut Vec<u8>,
) -> Result<()> {
    let state_id = request.state_id.ok_or(MISSING)?;
    let mut out = Output::new(bytes, decision::REPLY_LIMIT);
    out.raw(b"{\"execution\":{\"states\":1,\"questions\":");
    put_usize(request.question_count(), &mut out);
    out.raw(b"},\"states\":[{\"id\":");
    out.raw(state_id);
    out.raw(b",\"answers\":{");
    let half = doc::Decimal::from_json(b"0.5").ok_or("invalid probability")?;
    for (at, question) in request.questions().enumerate() {
        let question = question?;
        if at != 0 {
            out.raw(b",");
        }
        let name = question.name.ok_or(MISSING)?;
        out.raw(name);
        out.raw(b":");
        match answer.verdict(at, &question)? {
            Verdict::Predicate { probability: prob } => {
                let p = probability(prob)?;
                out.raw(b"{\"type\":\"boolean\",\"probabilities\":{\"false\":");
                complement_probability(prob, &mut out)?;
                out.raw(b",\"true\":");
                out.raw(prob);
                out.raw(b"},\"p_true\":");
                out.raw(prob);
                out.raw(b",\"value\":");
                out.raw(if p.cmp(half).is_gt() {
                    b"true"
                } else {
                    b"false"
                });
                out.raw(b"}");
            }
            Verdict::Choice {
                value,
                options,
                probabilities,
                ..
            } => {
                let located = probabilities.located()?;
                out.raw(b"{\"type\":\"choice\",\"probabilities\":{");
                for (index, option) in options.iter().enumerate() {
                    let option = option?;
                    if index != 0 {
                        out.raw(b",");
                    }
                    out.raw(option.value);
                    out.raw(b":");
                    out.raw(located.of(index)?);
                }
                out.raw(b"},\"choice\":");
                out.raw(value);
                out.raw(b",\"value\":");
                out.raw(value);
                out.raw(b"}");
            }
            Verdict::Score {
                score,
                level,
                options,
                probabilities,
                ..
            } => {
                let located = probabilities.located()?;
                out.raw(b"{\"type\":\"score\",\"probabilities\":{");
                for index in 0..options.len() {
                    if index != 0 {
                        out.raw(b",");
                    }
                    let key = [b'"', b'0' + index as u8, b'"'];
                    out.raw(&key);
                    out.raw(b":");
                    out.raw(located.of(index)?);
                }
                out.raw(b"},\"score\":");
                out.raw(score);
                out.raw(b",\"level\":");
                put_usize(level, &mut out);
                out.raw(b",\"value\":");
                out.raw(score);
                out.raw(b"}");
            }
        }
    }
    out.raw(b"}}]}");
    out.finish()
}

pub(crate) fn classification(request: &ClassifyRequest, out: &mut Vec<u8>) -> ClassifyResult<()> {
    // NanoJev's Python `str.strip()` rejects blank criteria keys, including ASCII 0x1c..=0x1f.
    if request.tiers().iter().any(|tier| {
        tier.label()
            .chars()
            .all(|c| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
    }) {
        return Err("NanoJev requires each tier label to hold non-whitespace text");
    }
    let mut put = |piece: &[u8]| out.extend_from_slice(piece);
    put(br#"{"states":[{"id":"complexity","questions":"#);
    request.questions(&mut put);
    put(br#","state":""#);
    request.state(&mut |piece: &[u8]| doc::put_escaped(piece, &mut put));
    put(br#""}]}"#);
    Ok(())
}

// NanoJev `serve_decisions.py` renders all error statuses as `{"error": <message>}`.
pub(crate) fn refusal(text: &str, put: doc::Put<'_>) {
    put(br#"{"error":"#);
    doc::put_string(text, &mut *put);
    put(b"}");
}

#[cfg(test)]
mod tests {
    use super::routed;

    #[test]
    fn routed_states_are_borrowed_regardless_of_key_order_and_escapes() {
        let body = br#" {"st\u0061tes" : [ {"state":{"model":"keep"}} ], "mo\u0064el":"alias"} "#;
        let parts = routed(body).unwrap();
        assert_eq!(
            parts.concat(),
            br#"{"states":[ {"state":{"model":"keep"}} ]}"#
        );
        for invalid in [
            br#"{"model":"m"}"#.as_slice(),
            br#"{"model":"m","states":{}}"#,
            br#"{"model":"m","states":[]}"#,
            br#"{"model":"m","states":[{}],"states":[{}]}"#,
            br#"{"model":"m","states":[{}],"extra":1}"#,
        ] {
            assert!(routed(invalid).is_err());
        }
    }
}
