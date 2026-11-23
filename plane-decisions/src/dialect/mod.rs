//! The one registry of the plane's dialects. The core reaches a dialect only through these
//! functions, each a `match` on the dialect word a member's `Target.dialect` carries
//! ([`tail`]); nothing is built at boot. Each dialect module reads into or renders from the IR
//! ([`crate::ir`]) and never reaches another dialect: a translation is one dialect's reader and
//! another's writer, joined here.

pub(crate) mod gemini_decisions;
pub(crate) mod jev;
pub(crate) mod nanojev;
pub(crate) mod openai_decisions;

use crate::doc::Put;
use crate::driven::tail;
use crate::ir::classify;
use crate::ir::decision::Result;
use crate::ir::request::Rules;
use crate::ir::usage::Usage;

/// A caller's request sent as a form: the JSON request is one part of it, the rest relayed as
/// sent. Only the `jev` dialect has one ([`read_form`]).
pub(crate) use jev::form::{Form, REWRITE_SPLITS};

/// The form a caller's request of the `ingress` dialect is sent in ([`Form`]), read from its
/// document types (`types`) and its `body`: `Ok(None)` where the request is the JSON document
/// itself (a dialect with no form, or a request that is none), else the reason the plane refuses
/// it (a 422: a form the plane cannot read as the far end would).
pub(crate) fn read_form<'t>(
    ingress: u32,
    types: impl Iterator<Item = &'t [u8]>,
    body: &[u8],
) -> core::result::Result<Option<Form>, &'static str> {
    match ingress {
        tail::DIALECT_JEV => jev::form::read(types, body),
        _ => Ok(None),
    }
}

/// What a caller's request at a route of the `ingress` dialect asks beyond the plane's one read of
/// it ([`crate::ir::request::read_model`]), as its request reader states it; a dialect with no
/// route of its own is judged by the read alone.
pub(crate) const fn request(ingress: u32) -> &'static Rules {
    match ingress {
        tail::DIALECT_JEV => &jev::read::REQUEST,
        tail::DIALECT_NANOJEV => &nanojev::read::REQUEST,
        tail::DIALECT_GEMINI => &gemini_decisions::REQUEST,
        _ => &Rules::PLAIN,
    }
}

/// A refusal the kernel decided, its status and message unchanged, in the error envelope of the
/// `dialect` the caller's route speaks, handed to `put` a piece at a time; a dialect with no
/// envelope of its own answers in System One's.
pub(crate) fn refusal_body(dialect: u32, status: u16, text: &str, put: Put<'_>) {
    match dialect {
        tail::DIALECT_GEMINI => gemini_decisions::write::refusal(status, text, put),
        tail::DIALECT_NANOJEV => nanojev::write::refusal(text, put),
        _ => jev::write::refusal(status, text, put),
    }
}

/// Read the caller's governance facts through its ingress dialect's reader. The typed-question
/// ingress and its native relay share a reader; each legacy dialect states its own facts.
pub(crate) fn read_facts(ingress: u32, body: &[u8]) -> crate::ir::decision::RequestFacts<'_> {
    match ingress {
        tail::DIALECT_JEV => jev::read::facts(body),
        tail::DIALECT_NANOJEV => nanojev::read::facts(body),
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

/// Where an answer of a member of the `far` dialect states what it bills; a dialect this plane
/// does not name is read as System One's.
pub(crate) const fn usage(far: u32) -> &'static Usage {
    match far {
        tail::DIALECT_NANOJEV => &nanojev::USAGE,
        tail::DIALECT_GEMINI => &gemini_decisions::USAGE,
        tail::DIALECT_OPENAI => &openai_decisions::USAGE,
        _ => &jev::USAGE,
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
