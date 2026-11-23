//! The `openai-decisions` answer writer: the decision IR's answer rendered as the plane's typed
//! decision answer to the caller, one answer per question in the request's order.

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
        if let Some(name) = question.name {
            out.raw(b"\"name\":");
            out.raw(name);
            out.raw(b",");
        }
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
            if let Some(value) = value {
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
