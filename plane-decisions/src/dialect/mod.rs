//! The one registry of the plane's dialects. The core reaches a dialect only through these
//! functions and tables, each keyed by a dialect's index in [`DIALECTS`] (the word a member's
//! `Target.protocol` carries); nothing is built at boot. Each dialect module reads into or renders
//! from the IR ([`crate::ir`]) and never reaches another dialect: a translation is one dialect's
//! reader and another's writer, joined here.

pub(crate) mod gemini_decisions;
pub(crate) mod jev;
pub(crate) mod nanojev;
pub(crate) mod openai_decisions;

use crate::doc::Put;
use crate::ir::answer::Answer;
use crate::ir::classify;
use crate::ir::decision::Result;
use crate::ir::request::Rules;
use crate::ir::usage::Usage;
use crate::ops;

/// The dialects this plane speaks, in index order: `jev` ([`DIALECT_JEV`]), `nanojev`
/// ([`DIALECT_NANOJEV`]), `gemini-decisions` ([`DIALECT_GEMINI`]) and `openai-decisions`
/// ([`DIALECT_OPENAI`]). They are the words a member's `Target.protocol` carries.
pub(crate) const DIALECTS: &[&str] = &["jev", "nanojev", "gemini-decisions", "openai-decisions"];

/// The index of `jev` in [`DIALECTS`].
pub(crate) const DIALECT_JEV: u32 = 0;

/// The index of `nanojev` in [`DIALECTS`].
pub(crate) const DIALECT_NANOJEV: u32 = 1;

/// Google's native Decisions endpoint; credentials remain host-owned.
pub(crate) const DIALECT_GEMINI: u32 = 2;

/// OpenAI's own Decisions endpoint: route 4's wire, relayed as it came, `model` alone spliced.
pub(crate) const DIALECT_OPENAI: u32 = 3;

/// The routes this plane declares, `(route id, path, dialect index, op class)`. The id is what
/// core hands back in `PlaneReq.route`; the classification route is jev's.
pub(crate) const ROUTES: &[(u32, &str, u32, &str)] = &[
    (1, jev::PATH, DIALECT_JEV, jev::OP),
    (2, ops::PATH_EVALUATE, DIALECT_NANOJEV, ops::OP_EVALUATE),
    (3, classify::PATH, DIALECT_JEV, ops::OP_CLASSIFY),
    (4, ops::PATH_DECISIONS, DIALECT_GEMINI, ops::OP_DECISIONS),
];

/// The claims a member's dialect is sent at, `(verb, target, dialect)`: each dialect's one
/// decision call.
pub(crate) const CLAIMS: &[(&str, &str, u32)] = &[
    ("POST", jev::PATH, DIALECT_JEV),
    ("POST", ops::PATH_EVALUATE, DIALECT_NANOJEV),
    ("POST", "/v1beta/decisions", DIALECT_GEMINI),
    ("POST", ops::PATH_DECISIONS, DIALECT_OPENAI),
];

/// The dialect a refusal on a path no route names is rendered in: System One's envelope.
pub(crate) const UNROUTED: u32 = DIALECT_JEV;

/// The client head fields this plane reads (D_HEAD_READ; a trailing `*` is a prefix). Core lends a plane no
/// client head field it did not state, and never a credential carrier. The plane reads `content-type` (a
/// decision call's form), and a same-protocol relay hands the far end the caller's own head (`accept`,
/// `user-agent` and the vendor SDK families `openai-*`, `x-stainless-*`, `x-goog-*`; a carrier inside a prefix,
/// `x-goog-api-key`, is withheld by core whatever is stated here).
pub(crate) const HEAD_READ: &[&str] = &[
    "accept",
    "content-type",
    "user-agent",
    "openai-*",
    "x-stainless-*",
    "x-goog-*",
];

/// The head fields this plane's upstream protocols carry a credential in (D_UPSTREAM_CARRIER): Gemini's
/// `x-goog-api-key` (`gemini_decisions::KEY_HEADER`; the others present `authorization`, core's own carrier).
/// Core adds them to its declared carrier set, so a caller's copy is never lent to this plane, labelled or seen
/// by a hook, even under the `x-goog-*` read prefix above.
pub(crate) const UPSTREAM_CARRIERS: &[&str] = &[gemini_decisions::KEY_HEADER];

/// The default outbound binding a keyed member of the `dialect` (index) states when it names no
/// `auth:` (D_PROTOCOL_AUTH): the style word and its settings JSON. Core binds both opaquely.
pub(crate) fn protocol_auth(dialect: u32, word: &str) -> (&'static str, String) {
    match dialect {
        DIALECT_GEMINI => (
            STYLE_API_KEY,
            format!(
                "{{\"header\":\"{}\",\"own\":{{}},\"passthrough\":{{}},\"families\":[],\"protocol\":\"{word}\"}}",
                gemini_decisions::KEY_HEADER
            ),
        ),
        _ => (
            STYLE_BEARER,
            format!("{{\"own\":{{}},\"passthrough\":{{}},\"families\":[],\"protocol\":\"{word}\"}}"),
        ),
    }
}

/// The style word of a key presented in a named header.
const STYLE_API_KEY: &str = "api-key";

/// The style word of a key presented as `Authorization: Bearer`.
const STYLE_BEARER: &str = "bearer";

/// How the core carries an answer of a member of the `far` dialect to the caller ([`Answer`]).
pub(crate) const fn answer(far: u32) -> Answer {
    match far {
        DIALECT_GEMINI => gemini_decisions::ANSWER,
        DIALECT_OPENAI => openai_decisions::ANSWER,
        _ => Answer::RELAYED,
    }
}

/// A caller's request sent as a form: the JSON request is one part of it, the rest relayed as
/// sent. Only the `jev` dialect has one ([`read_form`]).
pub(crate) use jev::form::{Form, REWRITE_SPLITS};

/// Read the caller's [`Form`] and whether it has attachments. Returns `Ok(None)` for a request
/// sent as JSON and an error for a form the plane cannot read as the far end would.
pub(crate) fn read_form<'t>(
    ingress: u32,
    types: impl Iterator<Item = &'t [u8]>,
    body: &[u8],
) -> core::result::Result<Option<(Form, bool)>, &'static str> {
    match ingress {
        DIALECT_JEV => jev::form::read(types, body),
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

/// Whether a request that arrived on the `ingress` dialect is represented to a member of the
/// `target` dialect, else the reason the caller's 400 names. The OpenAI Decisions wire (route 4,
/// tagged `gemini-decisions`) is relayed to an `openai-decisions` member and read into the
/// decision IR for Gemini's writer ([`write_request`]); a legacy request is relayed, `model`
/// alone spliced, to a member of its own dialect. Every other pair is refused: the pair table
/// `plane-decisions-plugin/tests/vendor_spec/xdialect/cells.tsv` states each reason.
pub(crate) const fn reaches(ingress: u32, target: u32) -> Result<()> {
    match (ingress, target) {
        (DIALECT_GEMINI | DIALECT_OPENAI, DIALECT_GEMINI | DIALECT_OPENAI)
        | (DIALECT_JEV, DIALECT_JEV)
        | (DIALECT_NANOJEV, DIALECT_NANOJEV) => Ok(()),
        (DIALECT_GEMINI | DIALECT_OPENAI, _) => Err(NO_LEGACY_WRITER),
        (DIALECT_JEV, DIALECT_NANOJEV) | (DIALECT_NANOJEV, DIALECT_JEV) => Err(NO_LEGACY_MAPPING),
        _ => Err(LEGACY_ADMISSION),
    }
}

/// Whether the classify contract is represented to a member of the `target` dialect: every
/// dialect's writer renders it ([`classify_request`]) and its reader reads the answer
/// ([`classify_answer`]); a request one writer cannot render is refused there, by its reason.
pub(crate) const fn classify_reaches(target: u32) -> Result<()> {
    match target {
        DIALECT_JEV | DIALECT_NANOJEV | DIALECT_OPENAI | DIALECT_GEMINI => Ok(()),
        _ => Err("the classify contract names no writer for the member's dialect"),
    }
}

/// What a caller's request at a route of the `ingress` dialect asks beyond the plane's one read of
/// it ([`crate::ir::request::read_model`]), as its request reader states it; a dialect with no
/// route of its own is judged by the read alone.
pub(crate) const fn request(ingress: u32) -> &'static Rules {
    match ingress {
        DIALECT_JEV => &jev::read::REQUEST,
        DIALECT_NANOJEV => &nanojev::read::REQUEST,
        DIALECT_GEMINI => &gemini_decisions::REQUEST,
        _ => &Rules::PLAIN,
    }
}

/// A refusal the kernel decided, its status and message unchanged, in the error envelope of the
/// `dialect` the caller's route speaks ([`error_body`], code `decision_request_refused`).
pub(crate) fn refusal_body(dialect: u32, status: u16, text: &str, put: Put<'_>) {
    error_body(dialect, status, Some("decision_request_refused"), text, put);
}

/// An error, its status, code and words unchanged, in the error envelope of the `dialect` the
/// caller's route speaks, handed to `put` a piece at a time: the one place a caller's error shape
/// is chosen, for core's refusals and a far end's own error alike. A dialect with no envelope of
/// its own answers in System One's; an envelope with no code member drops `code`.
pub(crate) fn error_body(dialect: u32, status: u16, code: Option<&str>, text: &str, put: Put<'_>) {
    match dialect {
        DIALECT_GEMINI => gemini_decisions::write::error(status, code, text, put),
        DIALECT_NANOJEV => nanojev::write::refusal(text, put),
        _ => jev::write::refusal(status, text, put),
    }
}

/// Read the caller's governance facts through its ingress dialect's reader. The typed-question
/// ingress and its native relay share a reader; each legacy dialect states its own facts.
pub(crate) fn read_facts(ingress: u32, body: &[u8]) -> crate::ir::decision::RequestFacts<'_> {
    match ingress {
        DIALECT_JEV => jev::read::facts(body),
        DIALECT_NANOJEV => nanojev::read::facts(body),
        DIALECT_GEMINI | DIALECT_OPENAI => openai_decisions::read::facts(body),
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
        DIALECT_GEMINI => Some(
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
        DIALECT_GEMINI => openai_decisions::read::request(body).and_then(|request| {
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
        DIALECT_NANOJEV => &nanojev::USAGE,
        DIALECT_GEMINI => &gemini_decisions::USAGE,
        DIALECT_OPENAI => &openai_decisions::USAGE,
        _ => &jev::USAGE,
    }
}

/// The request a classify `request` asks of a member of the `target` dialect, for `upstream`
/// (else the caller's own model), appended to `out`: the dialect's writer renders the contract,
/// else names why this request has no request of that dialect.
pub(crate) fn classify_request(
    target: u32,
    request: &classify::Request,
    upstream: Option<&str>,
    out: &mut Vec<u8>,
) -> classify::Result<()> {
    match target {
        DIALECT_GEMINI => gemini_decisions::write::classification(request, upstream, out),
        DIALECT_OPENAI => {
            openai_decisions::write::classification(request, upstream, out);
            Ok(())
        }
        DIALECT_NANOJEV => {
            nanojev::write::classification(request, out);
            Ok(())
        }
        _ => {
            jev::write::classification(request, upstream, out);
            Ok(())
        }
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
        DIALECT_GEMINI => gemini_decisions::read::classification,
        DIALECT_OPENAI => openai_decisions::read::classification,
        DIALECT_NANOJEV => nanojev::read::classification,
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
