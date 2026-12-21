//! `jev` classify response reader and request validation rules.

use crate::doc;
use crate::ir::classify::{Answer, Request, Result, EXACT_SUM, NULL};
use crate::ir::request::Rules;

const PROVENANCE: &[u8] = br#","schema":"jev-choice-v1","source":"jev","version":1}"#;

pub(crate) fn classification<'a>(request: &Request, value: &'a [u8]) -> Result<Answer<'a>> {
    let answer = doc::member(value, "answers")
        .and_then(|answers| doc::member(answers, "complexity"))
        .unwrap_or(NULL);
    request.choice(answer, true, EXACT_SUM, PROVENANCE)
}

// TypeSafe OpenAPI 0.2.0 returns 422 `HTTPValidationError` for malformed bodies / non-string `model`.
pub(crate) const REQUEST: Rules = Rules {
    unadmitted: 422,
    ..Rules::PLAIN
};

pub(crate) fn facts(body: &[u8]) -> crate::ir::decision::RequestFacts<'_> {
    crate::ir::decision::RequestFacts::read(body)
}
