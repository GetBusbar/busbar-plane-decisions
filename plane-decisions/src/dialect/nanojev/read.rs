//! `nanojev` request, response, error, and classify response reader.

use std::borrow::Cow;

use crate::ir::classify::{
    only_element, Answer as ClassifyAnswer, Request as ClassifyRequest, FLOAT32_SOFTMAX_SUM, NULL,
};
use crate::ir::decision::{
    self, check_distribution, fields, id, id_index, id_text, is_blank_text, judged_probability,
    member, non_empty_state, probability, string, token, Answer, DistributionCheck, FarError, Kind,
    OptionText, Options, PredicateCriteria, Probabilities, Question, Request, Result, Verdict,
    HALF_HUNDREDTH, MAX_CHOICES, MAX_LEVELS, MAX_QUESTIONS, MISSING,
};
use crate::ir::request::Rules;
use crate::{doc, spans};

const PROVENANCE: &[u8] = br#","schema":"nanojev-choice-v1","source":"nanojev","version":1}"#;

// Native NanoJev Choice responses carry probabilities but no documented confidence field.
pub(crate) fn classification<'a>(
    request: &ClassifyRequest,
    value: &'a [u8],
) -> crate::ir::classify::Result<ClassifyAnswer<'a>> {
    let state = doc::member(value, "states")
        .and_then(only_element)
        .ok_or("invalid classifier states")?;
    if !doc::names(doc::member(state, "id"), "complexity") {
        return Err("classifier state mismatch");
    }
    let answer = doc::member(state, "answers")
        .and_then(|answers| doc::member(answers, "complexity"))
        .unwrap_or(NULL);
    request.choice(answer, false, FLOAT32_SOFTMAX_SUM, PROVENANCE)
}

pub(crate) const REQUEST: Rules = Rules::PLAIN;

pub(crate) fn facts(body: &[u8]) -> crate::ir::decision::RequestFacts<'_> {
    crate::ir::decision::RequestFacts::read(body)
}

const TOP: [&str; 2] = ["model", "states"];

fn nonempty_text(raw: &[u8]) -> Result<()> {
    string(raw, true)?;
    if is_blank_text(raw) {
        return Err("NanoJev requires non-whitespace text");
    }
    Ok(())
}

pub(crate) fn request(body: &[u8]) -> Result<Request<'_>> {
    let mut top: [Option<&[u8]>; 2] = [None; 2];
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
    let [model, states] = top;
    if let Some(model) = model {
        string(model, true)?;
    }
    let states = states.ok_or(MISSING)?;
    let mut elems = doc::Elems::new(states).ok_or("states must be an array")?;
    let single = elems.next().ok_or("states must not be empty")?;
    if elems.next().is_some() {
        return Err(
            "multi-state NanoJev batch requests cannot be translated to a single-state dialect",
        );
    }
    fields(single, &["id", "state", "questions"])?;
    let id = member(single, "id")?;
    nonempty_text(id)?;
    let state = member(single, "state")?;
    non_empty_state(state)?;
    let questions = member(single, "questions")?;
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
        Some(id),
        (questions, len),
        parse_question,
    ))
}

fn parse_question<'a>(key: &'a [u8], raw: &'a [u8]) -> Result<Question<'a>> {
    nonempty_text(key)?;
    let kind = member(raw, "type")?;
    let instructions = member(raw, "instructions")?;
    nonempty_text(instructions)?;
    let kind = if doc::names(Some(kind), "boolean") {
        fields(raw, &["type", "instructions", "criteria"])?;
        let criteria = match doc::member(raw, "criteria") {
            Some(obj) => {
                fields(obj, &["false", "true"])?;
                let when_true = doc::member(obj, "true");
                let when_false = doc::member(obj, "false");
                if let Some(t) = when_true {
                    nonempty_text(t)?;
                }
                if let Some(f) = when_false {
                    nonempty_text(f)?;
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
        for (opt_key, opt_val) in
            doc::Members::new(criteria).ok_or("choice criteria must be an object")?
        {
            if len == MAX_CHOICES {
                return Err("too many decision options");
            }
            nonempty_text(opt_key)?;
            nonempty_text(opt_val)?;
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
            nonempty_text(item)?;
            len += 1;
        }
        if len < 2 {
            return Err("score accepts 2 to 10 levels");
        }
        Kind::Score(Options::new(criteria, len, score_option))
    } else {
        return Err("unsupported NanoJev decision question type");
    };
    Ok(Question {
        name: Some(key),
        instructions: Some(instructions),
        kind,
    })
}

fn choice_option<'a>(key: &'a [u8], value: &'a [u8]) -> Result<OptionText<'a>> {
    Ok(OptionText {
        value: key,
        description: Some(value),
    })
}

fn score_option(item: &[u8]) -> Result<OptionText<'_>> {
    Ok(OptionText {
        value: item,
        description: None,
    })
}

pub(crate) fn answer<'a>(
    request: &Request<'_>,
    reply: &'a [u8],
    fallback_model: &'a str,
) -> Result<Answer<'a>> {
    decision::document(reply, decision::REPLY_LIMIT)?;
    if doc::member(reply, "error").is_some_and(|value| value != b"null") {
        return Err("provider returned an error in a success response");
    }
    let state = doc::member(reply, "states")
        .and_then(only_element)
        .ok_or("invalid provider states")?;
    if !doc::names(doc::member(state, "id"), "s000") {
        return Err("provider state id mismatch");
    }
    let answers = member(state, "answers")?;
    let count = request.question_count();
    if doc::member_count(answers) != Some(count) {
        return Err("provider answer count mismatch");
    }
    let answers = decision::slots(answers, |name| id_index(name, Some(b'q')))?;
    Ok(Answer::new(
        Cow::Borrowed(fallback_model),
        answers,
        verdict,
        None,
    ))
}

fn verdict<'b>(answer: &'b [u8], question: &Question<'b>) -> Result<Verdict<'b>> {
    match &question.kind {
        Kind::Predicate(_) => {
            if !doc::names(doc::member(answer, "type"), "boolean") {
                return Err("provider answer type mismatch");
            }
            let p_true = member(answer, "p_true")?;
            let p_true_dec = probability(p_true)?;
            let probabilities = member(answer, "probabilities")?;
            if doc::member_count(probabilities) != Some(2) {
                return Err("provider option count mismatch");
            }
            let prob_false = member(probabilities, "false")?;
            let prob_true = member(probabilities, "true")?;
            let prob_false_dec = probability(prob_false)?;
            let prob_true_dec = probability(prob_true)?;
            if p_true_dec.cmp(prob_true_dec).is_ne() {
                return Err("provider p_true contradicts probabilities");
            }
            let mut slots = [None; decision::MAX_SLOTS];
            slots[0] = Some(prob_false);
            slots[1] = Some(prob_true);
            check_distribution(
                &slots,
                2,
                DistributionCheck {
                    tolerance: FLOAT32_SOFTMAX_SUM,
                    pick: None,
                    strict_first_tie: false,
                    score: None,
                },
            )?;
            let value = member(answer, "value")?;
            match value {
                b"true" if prob_false_dec.cmp(prob_true_dec).is_gt() => {
                    return Err("provider boolean value contradicts probabilities");
                }
                b"false" if prob_true_dec.cmp(prob_false_dec).is_gt() => {
                    return Err("provider boolean value contradicts probabilities");
                }
                b"true" | b"false" => {}
                _ => return Err("invalid provider boolean value"),
            }
            Ok(Verdict::Predicate {
                probability: p_true,
            })
        }
        Kind::Choice(options) => {
            if !doc::names(doc::member(answer, "type"), "choice") {
                return Err("provider answer type mismatch");
            }
            let chosen = member(answer, "choice")?;
            let value_field = member(answer, "value")?;
            if !doc::same(chosen, value_field) {
                return Err("provider choice contradicts value");
            }
            let probabilities = member(answer, "probabilities")?;
            if doc::member_count(probabilities) != Some(options.len()) {
                return Err("provider option count mismatch");
            }
            let mut picked = None;
            for (index, option) in options.iter().enumerate() {
                if doc::names(Some(chosen), id_text(&id(b'c', index))) {
                    picked = Some((index, option?.value));
                    break;
                }
            }
            let (index, value) = picked.ok_or("unknown provider choice")?;
            let slots = decision::slots(probabilities, |name| id_index(name, Some(b'c')))?;
            let winner = check_distribution(
                &slots,
                options.len(),
                DistributionCheck {
                    tolerance: FLOAT32_SOFTMAX_SUM,
                    pick: Some(index),
                    strict_first_tie: false,
                    score: None,
                },
            )?;
            let confidence = slots[index].unwrap_or(winner.raw);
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
            let score = member(answer, "score")?;
            let score_dec = doc::Decimal::from_json(score).ok_or("invalid score")?;
            let max_level = [b'0' + (options.len() - 1) as u8];
            if !score_dec.is_between(b"0", &max_level) {
                return Err("score outside rubric");
            }
            let value_field = member(answer, "value")?;
            let value_dec = doc::Decimal::from_json(value_field).ok_or("invalid score")?;
            if value_dec.cmp(score_dec).is_ne() {
                return Err("provider score contradicts value");
            }
            let level = token(member(answer, "level")?)
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n < options.len())
                .ok_or("invalid score level")?;
            let probabilities = member(answer, "probabilities")?;
            if doc::member_count(probabilities) != Some(options.len()) {
                return Err("provider option count mismatch");
            }
            let score_f64 = core::str::from_utf8(score)
                .ok()
                .and_then(|text| text.parse::<f64>().ok())
                .ok_or("invalid score")?;
            let slots = decision::slots(probabilities, |name| id_index(name, None))?;
            let winner = check_distribution(
                &slots,
                options.len(),
                DistributionCheck {
                    tolerance: FLOAT32_SOFTMAX_SUM,
                    pick: Some(level),
                    strict_first_tie: false,
                    score: Some((score_f64, HALF_HUNDREDTH)),
                },
            )?;
            let confidence = slots[level].unwrap_or(winner.raw);
            Ok(Verdict::Score {
                score,
                confidence,
                level,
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

/// Parses a NanoJev error body (`{"error": <string>}`).
pub(crate) fn error(reply: &[u8]) -> Result<FarError<'_>> {
    decision::document(reply, decision::REPLY_LIMIT)?;
    let message = member(reply, "error")?;
    string(message, false)?;
    let words = doc::text(message).ok_or("invalid provider error envelope")?;
    Ok((None, words))
}
