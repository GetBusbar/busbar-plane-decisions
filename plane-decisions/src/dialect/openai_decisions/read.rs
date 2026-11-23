//! `openai-decisions` request, response, error, and classify response reader.

use crate::ir::classify;
use crate::ir::decision::{
    self, array_slots, check_distribution, fields, judged_probability, member, probability, string,
    token, Answer, DistributionCheck, FarError, Instructions, Kind, OptionText, Options,
    Probabilities, Question, Request, Result, Slots, Usage, Verdict, EMPTY, HALF_HUNDREDTH,
    MAX_CHOICES, MAX_LEVELS, MAX_QUESTIONS, MAX_SLOTS, MISSING,
};
use crate::{doc, spans};

pub(crate) fn facts(body: &[u8]) -> crate::ir::decision::RequestFacts<'_> {
    crate::ir::decision::RequestFacts::read(body)
}

pub(crate) fn bounded_facts(body: &[u8], limit: usize) -> crate::ir::decision::RequestFacts<'_> {
    crate::ir::decision::RequestFacts::read_bounded(body, limit)
}

const TOP: [&str; 9] = [
    "model",
    "input",
    "questions",
    "images",
    "audio",
    "videos",
    "prompt_cache_key",
    "prompt_cache_options",
    "safety_identifier",
];

pub(crate) fn request(body: &[u8]) -> Result<Request<'_>> {
    let mut top: [Option<&[u8]>; 9] = [None; 9];
    let mut known = true;
    let scanned = spans::scan(body, 0, |field| {
        match TOP.iter().position(|name| field.validated_is(name)) {
            Some(at) => top[at] = body.get(field.value_start..field.value_end),
            None => known = false,
        }
    });
    if scanned.is_none() || !known {
        return Err("unsupported decision field or object shape");
    }
    let [model, input, raw, images, audio, videos, cache_key, cache_options, safety_id] = top;
    if [cache_key, cache_options, safety_id]
        .into_iter()
        .flatten()
        .any(|v| v != b"null")
    {
        return Err("unsupported decision field or object shape");
    }
    if images.is_some() {
        return Err("array input uses ordered input_image parts");
    }
    string(model.ok_or(MISSING)?, true)?;
    let input = input.ok_or(MISSING)?;
    let raw = raw.ok_or(MISSING)?;
    let mut len = 0;
    for question in doc::Elems::new(raw).ok_or("questions must be an array")? {
        if len == MAX_QUESTIONS {
            return Err("cross-dialect translation accepts at most 128 questions");
        }
        parse_question(question)?;
        len += 1;
    }
    if len == 0 {
        return Err("questions must not be empty");
    }
    Ok(Request::new(
        input,
        (audio, videos),
        (raw, len),
        parse_question,
    ))
}

fn parse_instructions(raw: &[u8]) -> Result<Instructions<'_>> {
    if raw.first() == Some(&b'"') {
        return Ok(Instructions::Raw(raw));
    }
    let elems = doc::Elems::new(raw).ok_or("decision field must be a string")?;
    let mut count = 0usize;
    for part in elems {
        fields(part, &["type", "text"])?;
        if !doc::names(doc::member(part, "type"), "input_text") {
            return Err("unsupported question instructions content type");
        }
        string(member(part, "text")?, false)?;
        count += 1;
    }
    if count == 0 {
        return Err(EMPTY);
    }
    Ok(Instructions::TextParts(raw))
}

fn parse_question(raw: &[u8]) -> Result<Question<'_>> {
    let kind = member(raw, "type")?;
    let instructions = parse_instructions(member(raw, "instructions")?)?;
    let name = doc::member(raw, "name");
    if let Some(name) = name {
        string(name, false)?;
    }
    let kind = if doc::names(Some(kind), "predicate") {
        fields(raw, &["type", "name", "instructions"])?;
        Kind::Predicate(None)
    } else if doc::names(Some(kind), "choice") {
        fields(raw, &["type", "name", "instructions", "choices"])?;
        let options = array_options(member(raw, "choices")?, false)?;
        if options.len() < 2 {
            return Err("choice requires 2 to 255 options");
        }
        Kind::Choice(options)
    } else if doc::names(Some(kind), "score") {
        fields(raw, &["type", "name", "instructions", "levels"])?;
        let options = array_options(member(raw, "levels")?, true)?;
        if !(2..=MAX_LEVELS).contains(&options.len()) {
            return Err("score accepts 2 to 10 levels");
        }
        Kind::Score(options)
    } else {
        return Err("unsupported OpenAI decision question type");
    };
    Ok(Question {
        name,
        instructions: Some(instructions),
        kind,
    })
}

fn choice(option: &[u8]) -> Result<OptionText<'_>> {
    Ok(OptionText {
        value: member(option, "value")?,
        description: doc::member(option, "description"),
    })
}

fn level(option: &[u8]) -> Result<OptionText<'_>> {
    Ok(OptionText {
        value: member(option, "label")?,
        description: doc::member(option, "description"),
    })
}

fn array_options(raw: &[u8], score: bool) -> Result<Options<'_>> {
    let limit = if score { MAX_LEVELS } else { MAX_CHOICES };
    let mut strings = doc::SmallSet::new();
    let mut booleans = [false; 2];
    let mut len = 0;
    for option in doc::Elems::new(raw).ok_or("options must be an array")? {
        if len == limit {
            return Err("too many decision options");
        }
        let field = if score { "label" } else { "value" };
        fields(option, &[field, "description"])?;
        let value = member(option, field)?;
        if score || !matches!(value, b"true" | b"false") {
            string(value, false)?;
        }
        if !score {
            let fresh = match value {
                b"false" => !core::mem::replace(&mut booleans[0], true),
                b"true" => !core::mem::replace(&mut booleans[1], true),
                _ => strings.insert(doc::Spelled(value)),
            };
            if !fresh {
                return Err("duplicate typed choice value");
            }
        }
        let description = doc::member(option, "description");
        if let Some(description) = description {
            string(description, false)?;
        }
        len += 1;
    }
    Ok(Options::new(raw, len, if score { level } else { choice }))
}

pub(crate) fn answer<'a>(request: &Request<'_>, reply: &'a [u8]) -> Result<Answer<'a>> {
    decision::document(reply, decision::REPLY_LIMIT)?;
    if doc::member(reply, "error").is_some_and(|value| value != b"null") {
        return Err("provider returned an error in a success response");
    }
    let raw_model = member(reply, "model")?;
    string(raw_model, true)?;
    let model = doc::text(raw_model).ok_or("invalid provider model")?;
    let raw_usage = doc::member(reply, "usage").filter(|u| *u != b"null");
    if let Some(usage) = raw_usage {
        if usage.first() != Some(&b'{') {
            return Err("invalid provider usage object");
        }
    }
    let raw_answers = member(reply, "answers")?;
    let mut answers: Slots<'a> = [None; MAX_SLOTS];
    let mut count = 0usize;
    for item in doc::Elems::new(raw_answers).ok_or("provider answers must be an array")? {
        if count == request.question_count() {
            return Err("provider answer count mismatch");
        }
        answers[count] = Some(item);
        count += 1;
    }
    if count != request.question_count() {
        return Err("provider answer count mismatch");
    }
    Ok(Answer::new(model, answers, verdict, raw_usage.map(usage)))
}

fn usage(usage: &[u8]) -> Usage<'_> {
    let count = |name: &str| doc::member(usage, name).filter(|value| token(value).is_some());
    Usage {
        input_tokens: count("input_tokens"),
        output_tokens: count("output_tokens"),
        output_settles: true,
        total_tokens: count("total_tokens"),
        derive_total: false,
    }
}

fn verdict<'b>(answer: &'b [u8], question: &Question<'b>) -> Result<Verdict<'b>> {
    if let Some(expected_name) = question.name {
        if let Some(got_name) = doc::member(answer, "name").filter(|v| *v != b"null") {
            if !doc::same_scalars(got_name, expected_name) {
                return Err("provider answer name mismatch");
            }
        }
    }
    let kind = member(answer, "type")?;
    if doc::names(Some(kind), "refusal") {
        return Err("provider refused decision question");
    }
    match &question.kind {
        Kind::Predicate(_) => {
            if !doc::names(Some(kind), "predicate") {
                return Err("provider answer type mismatch");
            }
            let prob = member(answer, "probability")?;
            probability(prob)?;
            Ok(Verdict::Predicate { probability: prob })
        }
        Kind::Choice(options) => {
            if !doc::names(Some(kind), "choice") {
                return Err("provider answer type mismatch");
            }
            let chosen = member(answer, "choice")?;
            let mut picked = None;
            for (index, option) in options.iter().enumerate() {
                let value = option?.value;
                if doc::same_scalars(chosen, value) {
                    picked = Some((index, value));
                    break;
                }
            }
            let (index, value) = picked.ok_or("unknown provider choice")?;
            let confidence = member(answer, "confidence")?;
            probability(confidence)?;
            let probabilities = member(answer, "probabilities")?;
            let slots = array_slots(probabilities, *options, false)?;
            check_distribution(
                &slots,
                options.len(),
                DistributionCheck {
                    tolerance: classify::EXACT_SUM,
                    pick: Some(index),
                    score: None,
                },
            )?;
            Ok(Verdict::Choice {
                value,
                confidence,
                options: *options,
                probabilities: Probabilities::from_array(
                    probabilities,
                    *options,
                    false,
                    judged_probability,
                ),
            })
        }
        Kind::Score(options) => {
            if !doc::names(Some(kind), "score") {
                return Err("provider answer type mismatch");
            }
            let score = member(answer, "score")?;
            let number = doc::Decimal::from_json(score).ok_or("invalid score")?;
            let max_level = [b'0' + (options.len() - 1) as u8];
            if !number.is_between(b"0", &max_level) {
                return Err("score outside rubric");
            }
            let confidence = member(answer, "confidence")?;
            probability(confidence)?;
            let probabilities = member(answer, "probabilities")?;
            let slots = array_slots(probabilities, *options, true)?;
            let level = core::str::from_utf8(score)
                .ok()
                .and_then(|text| text.parse::<f64>().ok())
                .ok_or("invalid score")?;
            let winner = check_distribution(
                &slots,
                options.len(),
                DistributionCheck {
                    tolerance: classify::EXACT_SUM,
                    pick: None,
                    score: Some((level, HALF_HUNDREDTH)),
                },
            )?;
            Ok(Verdict::Score {
                score,
                confidence,
                level: winner.index,
                options: *options,
                probabilities: Probabilities::from_array(
                    probabilities,
                    *options,
                    true,
                    judged_probability,
                ),
            })
        }
    }
}

/// Parses an OpenAI Decisions error body (`{"error": {"message": <string>, "code"?: ...}}`).
pub(crate) fn error(reply: &[u8]) -> Result<FarError<'_>> {
    decision::document(reply, decision::REPLY_LIMIT)?;
    let error = member(reply, "error")?;
    if error.first() != Some(&b'{') {
        return Err("invalid provider error envelope");
    }
    let message = member(error, "message")?;
    string(message, false)?;
    let words = doc::text(message).ok_or("invalid provider error envelope")?;
    Ok((doc::member(error, "code").and_then(doc::text), words))
}

const CLASSIFICATION_PROVENANCE: &[u8] =
    br#","schema":"openai-choice-v1","source":"openai-decisions","version":1}"#;

pub(crate) fn classification<'a>(
    request: &classify::Request,
    value: &'a [u8],
) -> classify::Result<classify::Answer<'a>> {
    use classify::NULL;
    let answer = doc::member(value, "answers")
        .and_then(classify::only_element)
        .ok_or("invalid classifier answers")?;
    if !doc::names(doc::member(answer, "type"), "choice") {
        return Err("unsupported classifier answer schema");
    }
    let chosen = request
        .tier_of(doc::member(answer, "choice"))
        .ok_or("unknown classifier label")?;
    let confidence = match doc::member(answer, "confidence") {
        None | Some(NULL) => None,
        Some(v) => Some(classify::Confidence::parse(v).ok_or("invalid confidence")?),
    };
    let probabilities = match doc::member(answer, "probabilities") {
        None | Some(NULL) => None,
        Some(list) => {
            let numbers = request.listed(list)?;
            classify::consistent(request.tiers().len(), chosen, &numbers, classify::EXACT_SUM)?;
            Some(numbers)
        }
    };
    Ok(classify::Answer {
        chosen,
        confidence,
        probabilities,
        provenance: CLASSIFICATION_PROVENANCE,
    })
}
