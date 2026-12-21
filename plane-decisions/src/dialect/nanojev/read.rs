//! `nanojev` classify response reader and request rules.

use crate::doc;
use crate::ir::classify::{only_element, Answer, Request, Result, FLOAT32_SOFTMAX_SUM, NULL};
use crate::ir::request::Rules;

const PROVENANCE: &[u8] = br#","schema":"nanojev-choice-v1","source":"nanojev","version":1}"#;

// Native NanoJev Choice responses carry probabilities but no documented confidence field.
pub(crate) fn classification<'a>(request: &Request, value: &'a [u8]) -> Result<Answer<'a>> {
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
