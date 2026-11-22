//! `jev` request, response, error, and classify response reader.

use std::borrow::Cow;

use crate::ir::classify::{Answer as ClassifyAnswer, Request as ClassifyRequest, NULL};
use crate::ir::decision::{
    self, check_distribution, fields, id, id_index, id_text, json_string_or_container,
    judged_probability, member, probability, string, token, Answer, DistributionCheck, FarError,
    Instructions, Kind, OptionText, Options, PredicateCriteria, Probabilities, Question, Request,
    Result, Usage, Verdict, DISPLAY_ROUNDED_SUM, HALF_HUNDREDTH, MAX_CHOICES, MAX_LEVELS,
    MAX_QUESTIONS, MISSING,
};
use crate::ir::request::Rules;
use crate::{doc, spans};

const PROVENANCE: &[u8] = br#","schema":"jev-choice-v1","source":"jev","version":1}"#;

pub(crate) fn classification<'a>(
    request: &ClassifyRequest,
    value: &'a [u8],
) -> crate::ir::classify::Result<ClassifyAnswer<'a>> {
    let answer = doc::member(value, "answers")
        .and_then(|answers| doc::member(answers, "complexity"))
        .unwrap_or(NULL);
    request.choice(answer, true, DISPLAY_ROUNDED_SUM, PROVENANCE)
}

// TypeSafe OpenAPI 0.2.0 returns 422 `HTTPValidationError` for malformed bodies / non-string `model`.
pub(crate) const REQUEST: Rules = Rules {
    unadmitted: 422,
    ..Rules::PLAIN
};

pub(crate) fn facts(body: &[u8]) -> crate::ir::decision::RequestFacts<'_> {
    crate::ir::decision::RequestFacts::read(body)
}

const TOP: [&str; 4] = ["model", "state", "questions", "assets"];

pub(crate) fn request(body: &[u8]) -> Result<Request<'_>> {
    let mut top: [Option<&[u8]>; 4] = [None; 4];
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
    let [model, state, questions, assets] = top;
    if assets.is_some_and(|raw| raw != b"null") {
        return Err("Jev image assets cannot be translated to another dialect");
    }
    if let Some(model) = model {
        string(model, true)?;
    }
    let state = state.ok_or(MISSING)?;
    json_string_or_container(state)?;
    let questions = questions.ok_or(MISSING)?;
    let mut len = 0usize;
    for (key, question) in doc::Members::new(questions).ok_or("questions must be an object")? {
        if len == MAX_QUESTIONS {
            return Err("cross-dialect translation accepts at most 128 questions");
        }
        parse_question(key, question)?;
        len += 1;
    }
    if len == 0 {
        return Err("questions must not be empty");
    }
    Ok(Request::from_object(
        state,
        None,
        (questions, len),
        parse_question,
    ))
}

fn parse_question<'a>(key: &'a [u8], raw: &'a [u8]) -> Result<Question<'a>> {
    let kind = member(raw, "type")?;
    if doc::names(Some(kind), "box") {
        return Err("Jev box questions cannot be translated to another dialect");
    }
    let instructions = doc::member(raw, "instructions").filter(|v| *v != b"null");
    if let Some(instructions) = instructions {
        json_string_or_container(instructions)?;
    }
    let kind = if doc::names(Some(kind), "noul") {
        fields(raw, &["type", "instructions", "criteria"])?;
        let criteria = match doc::member(raw, "criteria").filter(|v| *v != b"null") {
            Some(obj) => {
                fields(obj, &["true", "false"])?;
                let when_true = doc::member(obj, "true").filter(|v| *v != b"null");
                let when_false = doc::member(obj, "false").filter(|v| *v != b"null");
                if let Some(t) = when_true {
                    json_string_or_container(t)?;
                }
                if let Some(f) = when_false {
                    json_string_or_container(f)?;
                }
                Some(PredicateCriteria {
                    when_true,
                    when_false,
                })
            }
            None => None,
        };
        Kind::Predicate(criteria)
    } else if doc::names(Some(kind), "choice") {
        fields(raw, &["type", "instructions", "criteria"])?;
        let criteria = member(raw, "criteria")?;
        let mut len = 0usize;
        for (_, value) in doc::Members::new(criteria).ok_or("choice criteria must be an object")? {
            if len == MAX_CHOICES {
                return Err("too many decision options");
            }
            if value != b"null" {
                json_string_or_container(value)?;
            }
            len += 1;
        }
        if len < 2 {
            return Err("choice requires 2 to 255 options");
        }
        Kind::Choice(Options::from_object(criteria, len, choice_option))
    } else if doc::names(Some(kind), "score") {
        fields(raw, &["type", "instructions", "criteria"])?;
        let criteria = member(raw, "criteria")?;
        let mut len = 0usize;
        for item in doc::Elems::new(criteria).ok_or("score criteria must be an array")? {
            if len == MAX_LEVELS {
                return Err("score accepts 2 to 10 levels");
            }
            json_string_or_container(item)?;
            len += 1;
        }
        if len < 2 {
            return Err("score accepts 2 to 10 levels");
        }
        Kind::Score(Options::new(criteria, len, score_option))
    } else {
        return Err("unsupported Jev decision question type");
    };
    Ok(Question {
        name: Some(key),
        instructions: instructions.map(Instructions::Raw),
        kind,
    })
}

fn choice_option<'a>(key: &'a [u8], value: &'a [u8]) -> Result<OptionText<'a>> {
    Ok(OptionText {
        value: key,
        description: (value != b"null").then_some(value),
    })
}

fn score_option(item: &[u8]) -> Result<OptionText<'_>> {
    Ok(OptionText {
        value: item,
        description: None,
    })
}

pub(crate) fn answer<'a>(request: &Request<'_>, reply: &'a [u8]) -> Result<Answer<'a>> {
    decision::document(reply, decision::REPLY_LIMIT)?;
    if doc::member(reply, "error").is_some_and(|value| value != b"null")
        || doc::member(reply, "detail").is_some_and(|value| value != b"null")
    {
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
    let answers = member(reply, "answers")?;
    let count = request.question_count();
    if doc::member_count(answers) != Some(count) {
        return Err("provider answer count mismatch");
    }
    let answers = decision::slots(answers, |name| id_index(name, Some(b'q')))?;
    Ok(Answer::new(model, answers, verdict, raw_usage.map(usage)))
}

fn usage(usage: &[u8]) -> Usage<'_> {
    let count = |name: &str| doc::member(usage, name).filter(|value| token(value).is_some());
    Usage {
        input_tokens: count("input_tokens"),
        output_tokens: count("output_tokens"),
        output_settles: true,
        total_tokens: None,
        derive_total: true,
    }
}

fn verdict<'b>(answer: &'b [u8], question: &Question<'b>) -> Result<Verdict<'b>> {
    match &question.kind {
        Kind::Predicate(_) => {
            if !doc::names(doc::member(answer, "type"), "noul") {
                return Err("provider answer type mismatch");
            }
            let value = member(answer, "noul")?;
            probability(value)?;
            Ok(Verdict::Predicate { probability: value })
        }
        Kind::Choice(options) => {
            if !doc::names(doc::member(answer, "type"), "choice") {
                return Err("provider answer type mismatch");
            }
            let confidence = member(answer, "confidence")?;
            probability(confidence)?;
            let probabilities = member(answer, "probabilities")?;
            if doc::member_count(probabilities) != Some(options.len()) {
                return Err("provider option count mismatch");
            }
            let chosen = member(answer, "choice")?;
            let mut picked = None;
            for (index, option) in options.iter().enumerate() {
                if doc::names(Some(chosen), id_text(&id(b'c', index))) {
                    picked = Some((index, option?.value));
                    break;
                }
            }
            let (index, value) = picked.ok_or("unknown provider choice")?;
            let slots = decision::slots(probabilities, |name| id_index(name, Some(b'c')))?;
            check_distribution(
                &slots,
                options.len(),
                DistributionCheck {
                    tolerance: DISPLAY_ROUNDED_SUM,
                    pick: Some(index),
                    score: None,
                },
            )?;
            Ok(Verdict::Choice {
                value,
                confidence,
                options: *options,
                probabilities: Probabilities::new(
                    probabilities,
                    |name| id_index(name, Some(b'c')),
                    judged_probability,
                ),
            })
        }
        Kind::Score(options) => {
            if !doc::names(doc::member(answer, "type"), "score") {
                return Err("provider answer type mismatch");
            }
            let confidence = member(answer, "confidence")?;
            probability(confidence)?;
            let probabilities = member(answer, "probabilities")?;
            if doc::member_count(probabilities) != Some(options.len()) {
                return Err("provider option count mismatch");
            }
            let value = member(answer, "score")?;
            let number = doc::Decimal::from_json(value).ok_or("invalid score")?;
            let max_level = [b'0' + (options.len() - 1) as u8];
            if !number.is_between(b"0", &max_level) {
                return Err("score outside rubric");
            }
            let legend = member(answer, "legend")?;
            if doc::member_count(legend) != Some(options.len()) {
                return Err("provider legend mismatch");
            }
            for index in 0..options.len() {
                let digits = [b'0' + index as u8];
                let entry = member(legend, core::str::from_utf8(&digits).unwrap_or(""))?;
                json_string_or_container(entry)?;
            }
            let level = core::str::from_utf8(value)
                .ok()
                .and_then(|text| text.parse::<f64>().ok())
                .ok_or("invalid score")?;
            let slots = decision::slots(probabilities, |name| id_index(name, None))?;
            let winner = check_distribution(
                &slots,
                options.len(),
                DistributionCheck {
                    tolerance: DISPLAY_ROUNDED_SUM,
                    pick: None,
                    score: Some((level, HALF_HUNDREDTH)),
                },
            )?;
            Ok(Verdict::Score {
                score: value,
                confidence,
                level: winner.index,
                options: *options,
                probabilities: Probabilities::new(
                    probabilities,
                    |name| id_index(name, None),
                    judged_probability,
                ),
            })
        }
    }
}

/// Parses a Jev error envelope (`{"detail": <string | {error_type?, message?} | [{msg}]>}`).
pub(crate) fn error(reply: &[u8]) -> Result<FarError<'_>> {
    decision::document(reply, decision::REPLY_LIMIT)?;
    let detail = member(reply, "detail")?;
    match detail.first() {
        Some(b'"') => {
            let words = doc::text(detail).ok_or("invalid provider error envelope")?;
            Ok((None, words))
        }
        Some(b'{') => {
            let error_type = doc::member(detail, "error_type").and_then(doc::text);
            let words = match doc::member(detail, "message") {
                Some(message) => {
                    string(message, false)?;
                    doc::text(message).ok_or("invalid provider error envelope")?
                }
                None => core::str::from_utf8(detail)
                    .map(Cow::Borrowed)
                    .map_err(|_| "invalid provider error envelope")?,
            };
            Ok((error_type, words))
        }
        Some(b'[') => {
            let first = doc::Elems::new(detail)
                .and_then(|mut elems| elems.next())
                .ok_or("invalid provider error envelope")?;
            let msg = member(first, "msg")?;
            string(msg, false)?;
            let words = doc::text(msg).ok_or("invalid provider error envelope")?;
            Ok((None, words))
        }
        _ => Err("invalid provider error envelope"),
    }
}
