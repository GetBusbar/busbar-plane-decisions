//! The `nanojev` reader: a NanoJev answer read into the classify contract.

use crate::doc;
use crate::ir::classify::{only_element, Answer, Request, Result, NULL};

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
    request.choice(answer, false, PROVENANCE)
}
