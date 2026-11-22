//! `jev` request, response, classify request, and error envelope writer.

use crate::ir::classify::Request as ClassifyRequest;
use crate::ir::decision::{
    self, id, id_text, put_text_parts, validate_text_only_input, Answer, Input, Instructions, Kind,
    Output, Request, Result, Verdict, MAX_CHOICES, MAX_LEVELS, MISSING,
};
use crate::{codec, doc};

pub(crate) fn encode(request: &Request<'_>, model: &str, bytes: &mut Vec<u8>) -> Result<()> {
    if model.is_empty() {
        return Err("missing upstream model for Jev");
    }
    let mut out = Output::new(bytes, decision::REQUEST_LIMIT);
    out.raw(b"{\"model\":");
    out.string(model);
    out.raw(b",\"state\":");
    match request.input {
        Input::State(raw) => out.raw(raw),
        Input::Structured { raw, audio, videos } => {
            validate_text_only_input(raw, audio, videos)?;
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
        out.raw(b":{");
        if let Some(instructions) = question.instructions {
            out.raw(b"\"instructions\":");
            match instructions {
                Instructions::Raw(raw) => out.raw(raw),
                Instructions::TextParts(raw) => put_text_parts(raw, &mut out, false, None)?,
            }
            out.raw(b",");
        }
        match &question.kind {
            Kind::Predicate(criteria) => {
                out.raw(b"\"type\":\"noul\"");
                if let Some(criteria) =
                    criteria.filter(|c| c.when_true.is_some() || c.when_false.is_some())
                {
                    out.raw(b",\"criteria\":{");
                    let mut first = true;
                    if let Some(when_true) = criteria.when_true {
                        out.raw(b"\"true\":");
                        out.raw(when_true);
                        first = false;
                    }
                    if let Some(when_false) = criteria.when_false {
                        if !first {
                            out.raw(b",");
                        }
                        out.raw(b"\"false\":");
                        out.raw(when_false);
                    }
                    out.raw(b"}");
                }
            }
            Kind::Choice(options) => {
                if !(2..=MAX_CHOICES).contains(&options.len()) {
                    return Err("choice requires 2 to 255 options");
                }
                out.raw(b"\"type\":\"choice\",\"criteria\":{");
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
                out.raw(b"\"type\":\"score\",\"criteria\":[");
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
    out.raw(b"}}");
    out.finish()
}

pub(crate) fn answer(
    request: &Request<'_>,
    answer: &Answer<'_>,
    bytes: &mut Vec<u8>,
) -> Result<()> {
    let mut out = Output::new(bytes, decision::REPLY_LIMIT);
    out.raw(b"{\"model\":");
    out.string(&answer.model);
    out.raw(b",\"answers\":{");
    for (at, question) in request.questions().enumerate() {
        let question = question?;
        if at != 0 {
            out.raw(b",");
        }
        let name = question.name.ok_or(MISSING)?;
        out.raw(name);
        out.raw(b":");
        match answer.verdict(at, &question)? {
            Verdict::Predicate { probability } => {
                out.raw(b"{\"type\":\"noul\",\"noul\":");
                out.raw(probability);
                out.raw(b"}");
            }
            Verdict::Choice {
                value,
                confidence,
                options,
                probabilities,
            } => {
                out.raw(b"{\"type\":\"choice\",\"choice\":");
                out.raw(value);
                out.raw(b",\"confidence\":");
                out.raw(confidence);
                let located = probabilities.located()?;
                out.raw(b",\"probabilities\":{");
                for (index, option) in options.iter().enumerate() {
                    let option = option?;
                    if index != 0 {
                        out.raw(b",");
                    }
                    out.raw(option.value);
                    out.raw(b":");
                    out.raw(located.of(index)?);
                }
                out.raw(b"}}");
            }
            Verdict::Score {
                score,
                confidence,
                options,
                probabilities,
                ..
            } => {
                out.raw(b"{\"type\":\"score\",\"score\":");
                out.raw(score);
                out.raw(b",\"confidence\":");
                out.raw(confidence);
                out.raw(b",\"legend\":{");
                for (index, option) in options.iter().enumerate() {
                    let option = option?;
                    if index != 0 {
                        out.raw(b",");
                    }
                    let key = [b'"', b'0' + index as u8, b'"'];
                    out.raw(&key);
                    out.raw(b":");
                    out.raw(option.value);
                }
                let located = probabilities.located()?;
                out.raw(b"},\"probabilities\":{");
                for index in 0..options.len() {
                    if index != 0 {
                        out.raw(b",");
                    }
                    let key = [b'"', b'0' + index as u8, b'"'];
                    out.raw(&key);
                    out.raw(b":");
                    out.raw(located.of(index)?);
                }
                out.raw(b"}}");
            }
        }
    }
    // The schema requires both counts: 0 stands for one the provider did not report (README).
    let input_tokens = answer
        .usage
        .as_ref()
        .and_then(|u| u.input_tokens)
        .unwrap_or(b"0");
    let output_tokens = answer
        .usage
        .as_ref()
        .and_then(|u| u.output_tokens)
        .unwrap_or(b"0");
    out.raw(b"},\"usage\":{\"input_tokens\":");
    out.raw(input_tokens);
    out.raw(b",\"output_tokens\":");
    out.raw(output_tokens);
    out.raw(b"}}");
    out.finish()
}

pub(crate) fn classification(request: &ClassifyRequest, upstream: Option<&str>, out: &mut Vec<u8>) {
    let mut put = |piece: &[u8]| out.extend_from_slice(piece);
    put(br#"{"model":"#);
    doc::put_string(upstream.unwrap_or_else(|| request.model()), &mut put);
    put(br#","questions":"#);
    request.questions(&mut put);
    put(br#","state":"#);
    request.state(&mut put);
    put(b"}");
}

pub(crate) fn refusal(status: u16, text: &str, put: doc::Put<'_>) {
    if status == 422 {
        codec::put_validation_error_body(text, put);
        return;
    }
    let error_type = match status {
        401 => "authentication_error",
        403 => "permission_denied",
        404 => "not_found",
        429 => "rate_limit_error",
        400..=499 => "api_usage_error",
        _ => "internal_error",
    };
    codec::put_error_body(error_type, text, put);
}
