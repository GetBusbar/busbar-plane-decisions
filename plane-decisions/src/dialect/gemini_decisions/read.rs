//! The `gemini-decisions` answer reader: Gemini's native Decisions answer, judged against the
//! decision IR it answers and stated as the IR's answer, borrowing the far end's bytes.

use crate::doc;
use crate::ir::classify;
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
    let raw_usage = doc::member(reply, "usage");
    if let Some(usage) = raw_usage {
        validate_modality_usage(usage)?;
    }
    let answers = member(reply, "answers")?;
    let count = request.question_count();
    if doc::member_count(answers) != Some(count) {
        return Err("provider answer count mismatch");
    }
    // Each question's answer is found in this one walk, keyed by its id: never by a walk of the
    // whole answers per question.
    let answers = decision::slots(answers, |name| id_index(name, Some(b'q')))?;
    Ok(Answer::new(
        super::MODEL,
        answers,
        verdict,
        raw_usage.map(usage),
    ))
}

fn validate_modality_usage(usage: &[u8]) -> Result<()> {
    if usage.first() != Some(&b'{') {
        return Err("invalid provider usage object");
    }
    for modalities in [
        "input_tokens_by_modality",
        "cached_tokens_by_modality",
        "output_tokens_by_modality",
        "tool_use_tokens_by_modality",
    ]
    .into_iter()
    .filter_map(|name| doc::member(usage, name))
    {
        for (at, modality) in doc::Elems::new(modalities)
            .ok_or("invalid provider modality usage")?
            .enumerate()
        {
            if at == 16 {
                return Err("provider modality usage exceeds metadata bound");
            }
            fields(modality, &["modality", "tokens"])?;
            let name = Some(member(modality, "modality")?);
            if !["text", "image", "audio", "video", "document"]
                .into_iter()
                .any(|known| doc::names(name, known))
                || token(member(modality, "tokens")?).is_none()
            {
                return Err("invalid provider modality usage");
            }
        }
    }
    Ok(())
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

/// `answer`, the far end's answer to `question`, judged against it. [`answer`] has already checked
/// that the reply has unique member names.
fn verdict<'b>(answer: &'b [u8], question: &Question<'b>) -> Result<Verdict<'b>> {
    match &question.kind {
        Kind::Predicate => {
            if !doc::names(doc::member(answer, "type"), "noul") {
                return Err("provider answer type mismatch");
            }
            let value = member(answer, "noul")?;
            let (exact, p) =
                classify::checked_probability(value).ok_or("invalid provider probability")?;
            if !exact.is_between(b"0.01", b"0.99") {
                return Err("invalid noul probability");
            }
            check_confidence(
                confidence_value(member(answer, "confidence")?)?,
                p.max(1.0 - p),
            )?;
            Ok(Verdict::Predicate { probability: value })
        }
        Kind::Choice(options) | Kind::Score(options) => {
            let score = matches!(&question.kind, Kind::Score(_));
            let expected = if score { "score" } else { "choice" };
            if !doc::names(doc::member(answer, "type"), expected) {
                return Err("provider answer type mismatch");
            }
            let confidence = member(answer, "confidence")?;
            let reported = confidence_value(confidence)?;
            let probabilities = member(answer, "probabilities")?;
            if doc::member_count(probabilities) != Some(options.len()) {
                return Err("provider option count mismatch");
            }
            if score {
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
                    string(
                        member(legend, core::str::from_utf8(&digits).unwrap_or(""))?,
                        true,
                    )?;
                }
                let level = core::str::from_utf8(value)
                    .ok()
                    .and_then(|text| text.parse::<f64>().ok())
                    .ok_or("invalid score")?;
                let winner = distribution(probabilities, options.len(), None, None, Some(level))?;
                check_confidence(reported, winner)?;
                Ok(Verdict::Score {
                    score: value,
                    confidence,
                    options: *options,
                    probabilities: Probabilities::new(
                        probabilities,
                        |name| id_index(name, None),
                        judged,
                    ),
                })
            } else {
                let chosen = member(answer, "choice")?;
                let mut picked = None;
                for (index, option) in options.iter().enumerate() {
                    if doc::names(Some(chosen), id_text(&id(b'c', index))) {
                        picked = Some((index, option?.value));
                        break;
                    }
                }
                let (index, value) = picked.ok_or("unknown provider choice")?;
                let winner =
                    distribution(probabilities, options.len(), Some(b'c'), Some(index), None)?;
                check_confidence(reported, winner)?;
                Ok(Verdict::Choice {
                    value,
                    confidence,
                    options: *options,
                    probabilities: Probabilities::new(
                        probabilities,
                        |name| id_index(name, Some(b'c')),
                        judged,
                    ),
                })
            }
        }
    }
}

/// A probability the far end states for an option: a number from 0 to 1.
fn judged(raw: &[u8]) -> Result<()> {
    probability(raw).map(|_| ())
}

// The guide shows distributions summing to 0.999 and 1.01. Bound the total drift even
// for 255 choices, where half a hundredth per option would admit an all-zero answer.
const SUM_TOLERANCE: f64 = 0.01;
const HALF_HUNDREDTH: f64 = 0.005;

fn confidence_value(raw: &[u8]) -> Result<f64> {
    classify::checked_probability(raw)
        .map(|(_, value)| value)
        .ok_or("invalid provider probability")
}

fn check_confidence(reported: f64, winner: f64) -> Result<()> {
    if (reported - winner).abs() > HALF_HUNDREDTH + f64::EPSILON {
        return Err("confidence contradicts probabilities");
    }
    Ok(())
}

/// A choice or score answer's `count` probabilities judged as one distribution, in one walk: they
/// sum to one within Google's display rounding, the `pick`ed option is at least as likely as any
/// other, and a `score` is their probability-weighted level.
fn distribution(
    probabilities: &[u8],
    count: usize,
    prefix: Option<u8>,
    pick: Option<usize>,
    score: Option<f64>,
) -> Result<f64> {
    let slots = decision::slots(probabilities, |name| id_index(name, prefix))?;
    let mut sum = 0.0_f64;
    let mut base = 0.0;
    let mut remaining = 1.0_f64;
    let mut room = [0.0; decision::MAX_LEVELS];
    let mut highest = None;
    let mut winner = (0, 0.0_f64);
    for (at, raw) in slots.iter().take(count).enumerate() {
        let raw = raw.ok_or(decision::MISSING)?;
        let (exact, approximate) =
            classify::checked_probability(raw).ok_or("invalid provider probability")?;
        sum += approximate;
        if score.is_some() {
            // Start each level at its lowest possible probability after display rounding.
            let low = (approximate - HALF_HUNDREDTH).max(0.0);
            base += at as f64 * low;
            remaining -= low;
            room[at] = (approximate + HALF_HUNDREDTH).min(1.0) - low;
        }
        if highest.is_none_or(|highest: doc::Decimal<'_>| exact.cmp(highest).is_gt()) {
            highest = Some(exact);
            // The generated IDs sort in index order. Exact ties go to the first ID.
            winner = (at, approximate);
        }
    }
    let n = count as f64;
    if (sum - 1.0).abs() > SUM_TOLERANCE + n * f64::EPSILON {
        return Err("unnormalized provider probabilities");
    }
    if pick.is_some_and(|at| at != winner.0) {
        return Err("provider choice contradicts probabilities");
    }
    if let Some(score) = score {
        let rooms = room[..count].iter().copied().enumerate();
        let remaining = remaining.max(0.0);
        let min = base + extra_score(remaining, rooms.clone());
        let max = base + extra_score(remaining, rooms.rev());
        let slack = HALF_HUNDREDTH + n * n * f64::EPSILON;
        if score < min - slack || score > max + slack {
            return Err("score contradicts probabilities");
        }
    }
    Ok(winner.1)
}

/// Distribute the remaining probability mass up to each level's upper bound, lowest
/// levels first for the minimum expectation or highest first for the maximum.
fn extra_score(mut mass: f64, rooms: impl Iterator<Item = (usize, f64)>) -> f64 {
    let mut extra = 0.0;
    for (level, room) in rooms {
        let added = mass.min(room);
        extra += level as f64 * added;
        mass -= added;
    }
    extra
}

/// The place a member name states, compared decoded: `prefix` and three digits (`q007`, `c012`, as
/// [`id`] writes them), or with no prefix one digit (a rubric point); `None` for any other name.
fn id_index(raw_name: &[u8], prefix: Option<u8>) -> Option<usize> {
    let mut name = doc::Unescaped::of(raw_name);
    if let Some(prefix) = prefix {
        if name.next()? != prefix {
            return None;
        }
    }
    let mut at = 0;
    for _ in 0..if prefix.is_some() { 3 } else { 1 } {
        let digit = name.next().filter(u8::is_ascii_digit)?;
        at = at * 10 + usize::from(digit - b'0');
    }
    name.next().is_none().then_some(at)
}

fn probability(raw: &[u8]) -> Result<doc::Decimal<'_>> {
    doc::Decimal::from_json(raw)
        .filter(|value| value.is_between(b"0", b"1"))
        .ok_or("invalid provider probability")
}

/// The members that close the normalized classify answer of a Gemini Decisions member.
const CLASSIFICATION_PROVENANCE: &[u8] =
    br#","schema":"gemini-choice-v1","source":"gemini-decisions","version":1}"#;

/// A native Decisions answer `value` to the classify request [`super::write::classification`]
/// wrote, read into the contract: `answers` holds exactly the one question it asked, of type
/// `choice`, whose `choice` names one tier by its criterion key; `confidence` is a number from 0
/// to 1 and `probabilities` names every criterion key once and nothing else (Google requires both
/// of a `choice` answer). [`classify::Request::normalize`] has already checked for unique names.
pub(crate) fn classification<'a>(
    request: &classify::Request,
    value: &'a [u8],
) -> classify::Result<classify::Answer<'a>> {
    if doc::member(value, "error").is_some_and(|error| error != classify::NULL) {
        return Err("provider returned an error in a success response");
    }
    let answer = doc::member(value, "answers")
        .filter(|answers| doc::member_count(answers) == Some(1))
        .and_then(|answers| doc::member(answers, id_text(&id(b'q', 0))))
        .ok_or("invalid classifier answers")?;
    if !doc::names(doc::member(answer, "type"), "choice") {
        return Err("unsupported classifier answer schema");
    }
    let tiers = request.tiers();
    let chosen = doc::member(answer, "choice")
        .and_then(|choice| {
            (0..tiers.len()).find(|at| doc::names(Some(choice), id_text(&id(b'c', *at))))
        })
        .ok_or("unknown classifier label")?;
    let confidence = doc::member(answer, "confidence")
        .and_then(classify::Confidence::parse)
        .ok_or("invalid confidence")?;
    let numbers = doc::member(answer, "probabilities")
        .filter(|map| doc::member_count(map) == Some(tiers.len()))
        .map(classify::Probs::Placed)
        .ok_or("incomplete probabilities")?;
    let (first, winner) = classify::consistent(tiers, chosen, numbers, SUM_TOLERANCE)?;
    if first != chosen {
        return Err("choice contradicts probabilities");
    }
    check_confidence(confidence.approximate, winner)?;
    Ok(classify::Answer {
        chosen,
        confidence: Some(confidence),
        probabilities: Some(numbers),
        provenance: CLASSIFICATION_PROVENANCE,
    })
}
