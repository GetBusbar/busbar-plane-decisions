//! The one registry of the plane's dialects. The core reaches a dialect only through these
//! functions, each a `match` on the dialect word a member's `Target.dialect` carries
//! ([`tail`]); nothing is built at boot. Each dialect module reads into or renders from the IR
//! ([`crate::ir`]) and never reaches another dialect: a translation is one dialect's reader and
//! another's writer, joined here.

pub(crate) mod gemini_decisions;
pub(crate) mod openai_decisions;

use crate::driven::tail;
use crate::ir::decision::Result;

/// Read the caller's governance facts. The typed-question ingress and its native relay share
/// their reader; legacy dialects retain the common document facts until their readers move here.
pub(crate) fn read_facts(ingress: u32, body: &[u8]) -> crate::ir::decision::RequestFacts<'_> {
    match ingress {
        tail::DIALECT_GEMINI | tail::DIALECT_OPENAI => openai_decisions::read::facts(body),
        _ => crate::ir::decision::RequestFacts::read(body),
    }
}

/// The far end's request for an attempt at a member of the `target` dialect, in `bytes`: `None`
/// where the attempt relays the caller's bytes as they are; else the caller's typed-question
/// `body` read into the IR and rendered for `model`, or the reason it cannot be.
pub(crate) fn write_request(
    target: u32,
    body: &[u8],
    model: &str,
    bytes: &mut Vec<u8>,
) -> Option<Result<()>> {
    match target {
        tail::DIALECT_GEMINI => Some(
            openai_decisions::read::request(body)
                .and_then(|request| gemini_decisions::write::encode(&request, model, bytes)),
        ),
        _ => None,
    }
}

/// The caller's answer, in `bytes`, from a SUCCESSFUL `reply` of a member of the `far` dialect
/// whose request was rendered from the caller's typed-question `body` ([`write_request`]).
pub(crate) fn read_answer(far: u32, body: &[u8], reply: &[u8], bytes: &mut Vec<u8>) -> Result<()> {
    match far {
        tail::DIALECT_GEMINI => openai_decisions::read::request(body).and_then(|request| {
            let answer = gemini_decisions::read::answer(&request, reply)?;
            openai_decisions::write::answer(&request, &answer, bytes)
        }),
        _ => Err("the member's dialect relays its answer as it is"),
    }
}

#[cfg(test)]
#[path = "../tests/gemini.rs"]
mod pair_tests;
