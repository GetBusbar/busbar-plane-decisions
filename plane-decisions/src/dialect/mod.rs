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

/// Why a request of one legacy dialect reaches no member of the other: jev and nanojev are
/// customer dialects with no published mapping between them, and the plane invents none.
const NO_LEGACY_MAPPING: &str = "jev and nanojev have no published mapping between them";

/// Why a legacy request reaches no typed-question member: the legacy keyed ingress keeps its
/// preselection jev admission estimate, so a member of another dialect waits for the host to
/// select an admission estimate per profile (a host change, not the plane's).
const LEGACY_ADMISSION: &str = "a legacy Decisions ingress reaches only a member of its own dialect until the host selects an admission estimate per profile";

/// Why an OpenAI Decisions request reaches no legacy member: no published mapping renders the
/// decision IR as a System One or a NanoJev request, and the plane invents none.
const NO_LEGACY_WRITER: &str =
    "an OpenAI Decisions request has no published mapping to a legacy Decisions dialect";

/// Why the classify contract reaches no Gemini member: no writer renders it as a native request.
const NO_CLASSIFY_WRITER: &str = "the classify contract has no gemini-decisions request writer";

/// Whether a request that arrived on the `ingress` dialect is represented to a member of the
/// `target` dialect, else the reason the caller's 400 names. The OpenAI Decisions wire (route 4,
/// tagged `gemini-decisions`) is relayed to an `openai-decisions` member and read into the
/// decision IR for Gemini's writer ([`write_request`]); a legacy request is relayed, `model`
/// alone spliced, to a member of its own dialect. Every other pair is refused: the pair table
/// `plane-decisions-plugin/tests/vendor_spec/xdialect/cells.tsv` states each reason.
pub(crate) const fn reaches(ingress: u32, target: u32) -> Result<()> {
    match (ingress, target) {
        (
            tail::DIALECT_GEMINI | tail::DIALECT_OPENAI,
            tail::DIALECT_GEMINI | tail::DIALECT_OPENAI,
        )
        | (tail::DIALECT_JEV, tail::DIALECT_JEV)
        | (tail::DIALECT_NANOJEV, tail::DIALECT_NANOJEV) => Ok(()),
        (tail::DIALECT_GEMINI | tail::DIALECT_OPENAI, _) => Err(NO_LEGACY_WRITER),
        (tail::DIALECT_JEV, tail::DIALECT_NANOJEV) | (tail::DIALECT_NANOJEV, tail::DIALECT_JEV) => {
            Err(NO_LEGACY_MAPPING)
        }
        _ => Err(LEGACY_ADMISSION),
    }
}

/// Whether the classify contract is represented to a member of the `target` dialect: the
/// dialects whose writer renders it ([`classify_request`]) and whose reader reads the answer
/// ([`classify_answer`]), else the reason the caller's 400 names.
pub(crate) const fn classify_reaches(target: u32) -> Result<()> {
    match target {
        tail::DIALECT_JEV | tail::DIALECT_NANOJEV | tail::DIALECT_OPENAI => Ok(()),
        _ => Err(NO_CLASSIFY_WRITER),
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

#[cfg(test)]
#[path = "../tests/reaches.rs"]
mod reaches_tests;
