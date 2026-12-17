//! The `jev` reader: a System One answer read into the classify contract, and what a System One
//! request asks beyond the plane's read of it ([`REQUEST`]).

use crate::doc;
use crate::ir::classify::{Answer, Request, Result, EXACT_SUM, NULL};
use crate::ir::request::Rules;

/// The members that close the normalized answer of a System One member.
const PROVENANCE: &[u8] = br#","schema":"jev-choice-v1","source":"jev","version":1}"#;

/// A System One answer `value`: its `answers` map's one question, whose documented
/// `confidence` is read.
pub(crate) fn classification<'a>(request: &Request, value: &'a [u8]) -> Result<Answer<'a>> {
    let answer = doc::member(value, "answers")
        .and_then(|answers| doc::member(answers, "complexity"))
        .unwrap_or(NULL);
    request.choice(answer, true, EXACT_SUM, PROVENANCE)
}

/// What a System One request asks beyond the plane's read: a body its request schema does not
/// admit (no JSON, or a `model` that is no string) is a request validation failure, 422
/// `HTTPValidationError` (TypeSafe's published OpenAPI 0.2.0); the read alone judges it.
pub(crate) const REQUEST: Rules = Rules {
    unadmitted: 422,
    ..Rules::PLAIN
};

/// The native request's model, splice location and hook document as borrowed IR facts.
pub(crate) fn facts(body: &[u8]) -> crate::ir::decision::RequestFacts<'_> {
    crate::ir::decision::RequestFacts::read(body)
}
