//! `openai-decisions` request and classify response reader.

use crate::ir::classify;
use crate::ir::decision::{
    fields, member, string, Kind, OptionText, Options, Question, Request, Result, MAX_LEVELS,
    MISSING,
};
use crate::{doc, spans};

pub(crate) fn facts(body: &[u8]) -> crate::ir::decision::RequestFacts<'_> {
    crate::ir::decision::RequestFacts::read(body)
}

pub(crate) fn bounded_facts(body: &[u8], limit: usize) -> crate::ir::decision::RequestFacts<'_> {
    crate::ir::decision::RequestFacts::read_bounded(body, limit)
}

const TOP: [&str; 6] = ["model", "input", "questions", "images", "audio", "videos"];

pub(crate) fn request(body: &[u8]) -> Result<Request<'_>> {
    let mut top: [Option<&[u8]>; 6] = [None; 6];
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
    let [model, input, raw, images, audio, videos] = top;
    if images.is_some() {
        return Err("array input uses ordered input_image parts");
    }
    string(model.ok_or(MISSING)?, true)?;
    let input = input.ok_or(MISSING)?;
    let raw = raw.ok_or(MISSING)?;
    let mut len = 0;
    for question in doc::Elems::new(raw).ok_or("questions must be an array")? {
        if len == MAX_QUESTIONS {
            return Err("Gemini compatibility accepts at most 128 questions");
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

fn parse_question(raw: &[u8]) -> Result<Question<'_>> {
    let kind = member(raw, "type")?;
    let instructions = member(raw, "instructions")?;
    string(instructions, true)?;
    let name = doc::member(raw, "name");
    if let Some(name) = name {
        string(name, false)?;
    }
    let kind = if doc::names(Some(kind), "predicate") {
        fields(raw, &["type", "name", "instructions"])?;
        Kind::Predicate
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
        return Err("unsupported Gemini question type");
    };
    Ok(Question {
        name,
        instructions,
        kind,
    })
}

const MAX_CHOICES: usize = 255;
const MAX_QUESTIONS: usize = 128;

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
            string(value, score)?;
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
            classify::consistent(request.tiers(), chosen, numbers, classify::EXACT_SUM)?;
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
