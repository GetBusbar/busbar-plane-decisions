//! The `nanojev` reader: a NanoJev answer read into the classify contract, and what a NanoJev
//! request asks beyond the plane's read of it ([`REQUEST`]).

use crate::doc;
use crate::ir::classify::{only_element, Answer, Request, Result, FLOAT32_SOFTMAX_SUM, NULL};
use crate::ir::request::Rules;

/// The members that close the normalized answer of a NanoJev member.
const PROVENANCE: &[u8] = br#","schema":"nanojev-choice-v1","source":"nanojev","version":1}"#;

/// A NanoJev answer `value`: exactly one state, `complexity`, whose `answers` map holds the one
/// question. Native NanoJev Choice has probabilities but no confidence field, so none is read.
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

/// What a NanoJev request asks beyond the plane's read: none; its server answers every malformed
/// request 400.
pub(crate) const REQUEST: Rules = Rules::PLAIN;

/// The native request's model, splice location and hook document as borrowed IR facts.
pub(crate) fn facts(body: &[u8]) -> crate::ir::decision::RequestFacts<'_> {
    crate::ir::decision::RequestFacts::read(body)
}
