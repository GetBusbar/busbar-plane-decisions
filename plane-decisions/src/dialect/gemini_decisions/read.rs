//! The `gemini-decisions` answer reader: Gemini's native Decisions answer, judged against the
//! decision IR it answers and stated as the IR's answer, borrowing the far end's bytes.

use crate::doc;
use crate::ir::decision::{
    self, fields, id, id_text, member, string, token, Answer, Kind, Probabilities, Question,
    Request, Result, Usage, Verdict,
};

/// The far end's `reply` to `request`, judged as a whole (its bounds, its error member, its
/// modality counts, one answer per question) and stated as the IR's answer; each question's
/// answer is judged as it is reached ([`verdict`]).
pub(crate) fn answer<'a>(request: &Request<'_>, reply: &'a [u8]) -> Result<Answer<'a>> {
    decision::document(reply, decision::REPLY_LIMIT)?;
    if doc::member(reply, "error").is_some_and(|value| value != b"null") {
        return Err("provider returned an error in a success response");
    }
    if let Some(modalities) =
        doc::member(reply, "usage").and_then(|usage| doc::member(usage, "input_tokens_by_modality"))
    {
        for (at, modality) in doc::Elems::new(modalities)
            .ok_or("invalid provider modality usage")?
            .enumerate()
        {
            if at == 16 {
                return Err("provider modality usage exceeds metadata bound");
            }
            fields(modality, &["modality", "tokens"])?;
            let name = member(modality, "modality")?;
            string(name, true)?;
            if name.len() > 128 || token(member(modality, "tokens")?).is_none() {
                return Err("invalid provider modality usage");
            }
        }
    }
    let answers = member(reply, "answers")?;
    if doc::distinct_keys(answers) != Some(request.question_count()) {
        return Err("provider answer count mismatch");
    }
    Ok(Answer::new(
        super::MODEL,
        answers,
        verdict,
        doc::member(reply, "usage").map(usage),
    ))
}

/// The counts the plane's answer states as they are: the input count; the output count only
/// where it is zero (a decision writes no tokens); the total only where it is the input count.
fn usage(usage: &[u8]) -> Usage<'_> {
    let count = |name: &str| doc::member(usage, name).filter(|value| token(value).is_some());
    let input = count("total_input_tokens");
    let output = count("total_output_tokens");
    Usage {
        input_tokens: input,
        output_tokens: output.filter(|value| token(value) == Some(0)),
        total_tokens: count("total_tokens").filter(|value| {
            output.and_then(token) == Some(0) && token(value) == input.and_then(token)
        }),
    }
}

/// The answer to `question`, the request's question at `at`, judged against it.
fn verdict<'b>(answers: &'b [u8], at: usize, question: &Question<'b>) -> Result<Verdict<'b>> {
    let answer = member(answers, id_text(&id(b'q', at)))?;
    match &question.kind {
        Kind::Predicate => {
            if !doc::names(doc::member(answer, "type"), "noul") {
                return Err("provider answer type mismatch");
            }
            let value = member(answer, "noul")?;
            if !(0.01..=0.99).contains(&probability(value)?) {
                return Err("invalid noul probability");
            }
            probability(member(answer, "confidence")?)?;
            Ok(Verdict::Predicate { probability: value })
        }
        Kind::Choice(options) | Kind::Score(options) => {
            let score = matches!(&question.kind, Kind::Score(_));
            let expected = if score { "score" } else { "choice" };
            if !doc::names(doc::member(answer, "type"), expected) {
                return Err("provider answer type mismatch");
            }
            let confidence = member(answer, "confidence")?;
            probability(confidence)?;
            let probabilities = member(answer, "probabilities")?;
            if doc::distinct_keys(probabilities) != Some(options.len()) {
                return Err("provider option count mismatch");
            }
            if score {
                let value = member(answer, "score")?;
                let number = sonic_rs::from_slice::<f64>(value).map_err(|_| "invalid score")?;
                if !number.is_finite() || !(0.0..=(options.len() - 1) as f64).contains(&number) {
                    return Err("score outside rubric");
                }
                let legend = member(answer, "legend")?;
                if doc::distinct_keys(legend) != Some(options.len()) {
                    return Err("provider legend mismatch");
                }
                for index in 0..options.len() {
                    let digits = [b'0' + index as u8];
                    string(
                        member(legend, core::str::from_utf8(&digits).unwrap_or(""))?,
                        true,
                    )?;
                }
                Ok(Verdict::Score {
                    score: value,
                    confidence,
                    options: *options,
                    probabilities: Probabilities::new(probabilities, rubric_probability),
                })
            } else {
                let chosen = member(answer, "choice")?;
                let mut picked = None;
                for (index, option) in options.iter().enumerate() {
                    if doc::names(Some(chosen), id_text(&id(b'c', index))) {
                        picked = Some(option?.value);
                        break;
                    }
                }
                Ok(Verdict::Choice {
                    value: picked.ok_or("unknown provider choice")?,
                    confidence,
                    options: *options,
                    probabilities: Probabilities::new(probabilities, choice_probability),
                })
            }
        }
    }
}

/// A score question's probability of rubric point `index` (keyed by its digit).
fn rubric_probability(probabilities: &[u8], index: usize) -> Result<&[u8]> {
    let digits = [b'0' + index as u8];
    let value = member(probabilities, core::str::from_utf8(&digits).unwrap_or(""))?;
    probability(value)?;
    Ok(value)
}

/// A choice question's probability of option `index` (keyed by its choice id).
fn choice_probability(probabilities: &[u8], index: usize) -> Result<&[u8]> {
    let value = member(probabilities, id_text(&id(b'c', index)))?;
    probability(value)?;
    Ok(value)
}

fn probability(raw: &[u8]) -> Result<f64> {
    sonic_rs::from_slice::<f64>(raw)
        .ok()
        .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
        .ok_or("invalid provider probability")
}
