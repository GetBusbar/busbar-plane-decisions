//! The `openai-decisions` writer: renders decision IR answers for the caller and classify
//! contract requests for a member.

use crate::doc;
use crate::ir::classify::{INSTRUCTIONS, Request as ClassifyRequest};
use crate::ir::decision::{self, Answer, Options, Output, Probabilities, Request, Result, Verdict};

/// `answer`, the far end's answer to `request`, rendered for the caller in `bytes`.
pub(crate) fn answer(
    request: &Request<'_>,
    answer: &Answer<'_>,
    bytes: &mut Vec<u8>,
) -> Result<()> {
    let mut out = Output::new(bytes, decision::REPLY_LIMIT);
    out.raw(b"{\"model\":");
    out.string(answer.model);
    out.raw(b",\"answers\":[");
    for (at, question) in request.questions().enumerate() {
        let question = question?;
        if at != 0 {
            out.raw(b",");
        }
        let verdict = answer.verdict(at, &question)?;
        out.raw(b"{");
        // OpenAI's answer states its question's `name` always: the name, or `null` for an
        // unnamed question.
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
        out.raw(b",\"usage\":{");
        let mut first = true;
        for (name, value) in [
            ("input_tokens", usage.input_tokens),
            ("output_tokens", usage.output_tokens),
            ("total_tokens", usage.total_tokens),
        ] {
            // OpenAI publishes its token counts as int32: a larger count is omitted, never stated
            // out of range (the ledger reads the far end's own counts apart from this rendering).
            let representable =
                |v: &&[u8]| decision::token(v).is_some_and(|n| n <= i32::MAX as u64);
            if let Some(value) = value.filter(representable) {
                if !first {
                    out.raw(b",");
                }
                first = false;
                out.string(name);
                out.raw(b":");
                out.raw(value);
            }
        }
        out.raw(b"}");
    }
    out.raw(b"}");
    out.finish()
}

/// A choice or score answer's confidence and each option's probability, in the options' order
/// (a score's options are its rubric points, each stated with its value and its label).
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

/// The OpenAI Decisions request `request` asks of a member, for `upstream` (else the caller's own
/// model), appended to `out`: the window as `input` messages and the one `choice` question, whose
/// choices are the tiers (a value, and the criterion JSON text as its description).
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
