//! `openai-decisions` request, response, and classify request writer.

use crate::doc;
use crate::ir::classify::{Request as ClassifyRequest, INSTRUCTIONS};
use crate::ir::decision::{
    self, put_as_string, put_instructions_with_criteria, string, validate_text_only_input, Answer,
    Input, Kind, Options, Output, Probabilities, Request, Result, Verdict, MAX_CHOICES, MAX_LEVELS,
};

pub(crate) fn encode(request: &Request<'_>, model: &str, bytes: &mut Vec<u8>) -> Result<()> {
    if model.is_empty() {
        return Err("missing upstream model for OpenAI Decisions");
    }
    let mut out = Output::new(bytes, decision::REQUEST_LIMIT);
    out.raw(b"{\"model\":");
    out.string(model);
    out.raw(b",\"input\":");
    match request.input {
        Input::State(raw) => {
            if raw.first() == Some(&b'"') {
                string(raw, true)?;
                out.raw(raw);
            } else if matches!(raw.first(), Some(b'{' | b'[')) {
                put_as_string(raw, &mut out);
            } else {
                return Err("input must not be empty");
            }
        }
        Input::Structured { raw, audio, videos } => {
            validate_text_only_input(raw, audio, videos)?;
            out.raw(raw);
        }
    }
    out.raw(b",\"questions\":[");
    for (at, question) in request.questions().enumerate() {
        let question = question?;
        if at != 0 {
            out.raw(b",");
        }
        out.raw(b"{");
        if let Some(name) = question.name {
            out.raw(b"\"name\":");
            out.raw(name);
            out.raw(b",");
        }
        out.raw(b"\"instructions\":");
        let criteria = match &question.kind {
            Kind::Predicate(criteria) => criteria.as_ref(),
            _ => None,
        };
        put_instructions_with_criteria(question.instructions, criteria, &mut out)?;
        match &question.kind {
            Kind::Predicate(_) => out.raw(b",\"type\":\"predicate\""),
            Kind::Choice(options) => {
                if !(2..=MAX_CHOICES).contains(&options.len()) {
                    return Err("choice requires 2 to 255 options");
                }
                out.raw(b",\"type\":\"choice\",\"choices\":[");
                for (index, option) in options.iter().enumerate() {
                    let option = option?;
                    if index != 0 {
                        out.raw(b",");
                    }
                    out.raw(b"{\"value\":");
                    out.raw(option.value);
                    if let Some(description) = option.description {
                        out.raw(b",\"description\":");
                        put_as_string(description, &mut out);
                    }
                    out.raw(b"}");
                }
                out.raw(b"]");
            }
            Kind::Score(options) => {
                if !(2..=MAX_LEVELS).contains(&options.len()) {
                    return Err("score accepts 2 to 10 levels");
                }
                out.raw(b",\"type\":\"score\",\"levels\":[");
                for (index, option) in options.iter().enumerate() {
                    let option = option?;
                    if index != 0 {
                        out.raw(b",");
                    }
                    out.raw(b"{\"label\":");
                    put_as_string(option.value, &mut out);
                    if let Some(description) = option.description {
                        out.raw(b",\"description\":");
                        put_as_string(description, &mut out);
                    }
                    out.raw(b"}");
                }
                out.raw(b"]");
            }
        }
        out.raw(b"}");
    }
    out.raw(b"]}");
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
    out.raw(b",\"answers\":[");
    for (at, question) in request.questions().enumerate() {
        let question = question?;
        if at != 0 {
            out.raw(b",");
        }
        let verdict = answer.verdict(at, &question)?;
        out.raw(b"{");
        // OpenAI answers always include `name` (`null` when the question was unnamed).
        out.raw(b"\"name\":");
        out.raw(question.name.unwrap_or(b"null".as_slice()));
        out.raw(b",");
        match verdict {
            Verdict::Predicate { probability } => {
                out.raw(b"\"type\":\"predicate\",\"probability\":");
                out.raw(probability);
            }
            Verdict::Choice {
                value,
                confidence,
                options,
                probabilities,
            } => {
                out.raw(b"\"type\":");
                out.string("choice");
                out.raw(b",\"choice\":");
                out.raw(value);
                spread(&mut out, confidence, options, &probabilities, false)?;
            }
            Verdict::Score {
                score,
                confidence,
                options,
                probabilities,
                ..
            } => {
                out.raw(b"\"type\":");
                out.string("score");
                out.raw(b",\"score\":");
                out.raw(score);
                spread(&mut out, confidence, options, &probabilities, true)?;
            }
        }
        out.raw(b"}");
    }
    out.raw(b"]");
    if let Some(usage) = &answer.usage {
        // OpenAI schema types token counts as int32; omit larger counts (ledger meters raw values separately).
        const MAX_INT32: u64 = i32::MAX as u64;
        let representable = |v: &&[u8]| decision::token(v).is_some_and(|n| n <= MAX_INT32);
        let input_out = match usage.input_tokens {
            Some(v) => representable(&v).then_some(v),
            None => Some(b"0".as_slice()),
        };
        let output_out = match usage.output_tokens {
            Some(v) if usage.output_settles => representable(&v).then_some(v),
            Some(_) => None,
            None => Some(b"0".as_slice()),
        };
        let derived_total =
            if usage.total_tokens.is_none() && usage.derive_total && usage.output_settles {
                usage
                    .input_tokens
                    .and_then(decision::token)
                    .zip(usage.output_tokens.and_then(decision::token))
                    .and_then(|(i, o)| i.checked_add(o))
                    .filter(|&sum| sum <= MAX_INT32)
            } else {
                None
            };
        let total_raw = usage.total_tokens.filter(representable);
        out.raw(b",\"usage\":{");
        if let Some(value) = input_out {
            out.raw(b"\"input_tokens\":");
            out.raw(value);
            out.raw(b",");
        }
        out.raw(b"\"input_tokens_details\":{\"cache_write_tokens\":0,\"cached_tokens\":0}");
        if let Some(value) = output_out {
            out.raw(b",\"output_tokens\":");
            out.raw(value);
        }
        out.raw(b",\"output_tokens_details\":{\"reasoning_tokens\":0}");
        if let Some(value) = total_raw {
            out.raw(b",\"total_tokens\":");
            out.raw(value);
        } else if let Some(sum) = derived_total {
            out.raw(b",\"total_tokens\":");
            decision::put_usize(sum as usize, &mut out);
        }
        out.raw(b"}");
    } else {
        out.raw(b",\"usage\":{\"input_tokens\":0,\"input_tokens_details\":{\"cache_write_tokens\":0,\"cached_tokens\":0},\"output_tokens\":0,\"output_tokens_details\":{\"reasoning_tokens\":0},\"total_tokens\":0}");
    }
    out.raw(b"}");
    out.finish()
}

fn spread(
    out: &mut Output<'_>,
    confidence: &[u8],
    options: Options<'_>,
    probabilities: &Probabilities<'_>,
    score: bool,
) -> Result<()> {
    out.raw(b",\"confidence\":");
    out.raw(confidence);
    let probabilities = probabilities.located()?;
    out.raw(b",\"probabilities\":[");
    for (index, option) in options.iter().enumerate() {
        let option = option?;
        if index != 0 {
            out.raw(b",");
        }
        let value = probabilities.of(index)?;
        out.raw(b"{\"value\":");
        if score {
            out.raw(&[b'0' + index as u8]);
            out.raw(b",\"label\":");
        }
        out.raw(option.value);
        out.raw(b",\"probability\":");
        out.raw(value);
        out.raw(b"}");
    }
    out.raw(b"]");
    Ok(())
}

pub(crate) fn classification(request: &ClassifyRequest, upstream: Option<&str>, out: &mut Vec<u8>) {
    let mut put = |piece: &[u8]| out.extend_from_slice(piece);
    put(br#"{"input":["#);
    for (at, (role, text)) in request.messages().enumerate() {
        if at != 0 {
            put(b",");
        }
        put(br#"{"content":"#);
        doc::put_string(text, &mut put);
        put(br#","role":"#);
        doc::put_string(role, &mut put);
        put(br#","type":"message"}"#);
    }
    put(br#"],"model":"#);
    doc::put_string(upstream.unwrap_or_else(|| request.model()), &mut put);
    put(br#","questions":[{"choices":["#);
    for (at, tier) in request.tiers().iter().enumerate() {
        if at != 0 {
            put(b",");
        }
        put(br#"{"description":""#);
        tier.criterion(&mut |piece: &[u8]| doc::put_escaped(piece, &mut put));
        put(br#"","value":"#);
        doc::put_string(tier.label(), &mut put);
        put(b"}");
    }
    put(br#"],"instructions":"#);
    doc::put_string(INSTRUCTIONS, &mut put);
    put(br#","name":"complexity","type":"choice"}]}"#);
}
