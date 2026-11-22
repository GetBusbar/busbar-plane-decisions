//! The one registry of the plane's dialects. The core reaches a dialect only through these
//! functions, each a `match` on the dialect word a member's `Target.dialect` carries
//! ([`tail`]); nothing is built at boot. Each dialect module reads into or renders from the IR
//! ([`crate::ir`]) and never reaches another dialect: a translation is one dialect's reader and
//! another's writer, joined here.

pub(crate) mod gemini_decisions;
pub(crate) mod jev;
pub(crate) mod nanojev;
pub(crate) mod openai_decisions;

use crate::driven::tail;
use crate::ir::classify;
use crate::ir::decision::Result;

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
            gemini_decisions::read::normalize(&request, gemini_decisions::MODEL, reply, bytes)
        }),
        _ => Err("the member's dialect relays its answer as it is"),
    }
}

/// The request a classify `request` asks of a member of the `target` dialect, for `upstream`
/// (else the caller's own model), appended to `out`: the dialect's writer renders the contract.
pub(crate) fn classify_request(
    target: u32,
    request: &classify::Request,
    upstream: Option<&str>,
    out: &mut Vec<u8>,
) {
    match target {
        tail::DIALECT_OPENAI => openai_decisions::write::classification(request, upstream, out),
        tail::DIALECT_NANOJEV => nanojev::write::classification(request, out),
        _ => jev::write::classification(request, upstream, out),
    }
}

/// The normalized classify answer, appended to `out`, from the `reply` of a member of the `far`
/// dialect to `request`: the dialect's reader reads the reply into the contract.
pub(crate) fn classify_answer(
    far: u32,
    request: &classify::Request,
    reply: &[u8],
    out: &mut Vec<u8>,
) -> classify::Result<()> {
    let read: classify::Reader = match far {
        tail::DIALECT_OPENAI => openai_decisions::read::classification,
        tail::DIALECT_NANOJEV => nanojev::read::classification,
        _ => jev::read::classification,
    };
    request.normalize(reply, read, out)
}

#[cfg(test)]
#[path = "../tests/gemini.rs"]
mod pair_tests;
