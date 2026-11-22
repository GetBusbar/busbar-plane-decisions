//! The `jev` reader: a System One answer read into the classify contract.

use crate::doc;
use crate::ir::classify::{Answer, Request, Result, NULL};

/// The members that close the normalized answer of a System One member.
const PROVENANCE: &[u8] = br#","schema":"jev-choice-v1","source":"jev","version":1}"#;

/// A System One answer `value`: its `answers` map's one question, whose documented
/// `confidence` is read.
pub(crate) fn classification<'a>(request: &Request, value: &'a [u8]) -> Result<Answer<'a>> {
    let answer = doc::member(value, "answers")
        .and_then(|answers| doc::member(answers, "complexity"))
        .unwrap_or(NULL);
    request.choice(answer, true, PROVENANCE)
}
