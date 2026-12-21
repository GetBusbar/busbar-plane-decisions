//! Dialect registry indexed by [`DIALECTS`]. Dialects import only [`crate::ir`]; cross-dialect
//! translations join one dialect's reader with another's writer here.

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

pub(crate) const DIALECTS: &[&str] = &["jev", "nanojev", "gemini-decisions", "openai-decisions"];

pub(crate) const DIALECT_JEV: u32 = 0;

pub(crate) const DIALECT_NANOJEV: u32 = 1;

pub(crate) const DIALECT_GEMINI: u32 = 2;

pub(crate) const DIALECT_OPENAI: u32 = 3;

/// `(route_id, path, dialect_index, op_class)`.
pub(crate) const ROUTES: &[(u32, &str, u32, &str)] = &[
    (1, jev::PATH, DIALECT_JEV, jev::OP),
    (2, ops::PATH_EVALUATE, DIALECT_NANOJEV, ops::OP_EVALUATE),
    (3, classify::PATH, DIALECT_JEV, ops::OP_CLASSIFY),
    (4, ops::PATH_DECISIONS, DIALECT_GEMINI, ops::OP_DECISIONS),
];

/// `(method, target_path, dialect_index)`.
pub(crate) const CLAIMS: &[(&str, &str, u32)] = &[
    ("POST", jev::PATH, DIALECT_JEV),
    ("POST", ops::PATH_EVALUATE, DIALECT_NANOJEV),
    ("POST", "/v1beta/decisions", DIALECT_GEMINI),
    ("POST", ops::PATH_DECISIONS, DIALECT_OPENAI),
];

pub(crate) const UNROUTED: u32 = DIALECT_JEV;

/// Client headers requested via `D_HEAD_READ` (trailing `*` is a prefix). Core always withholds
/// credential carriers such as `x-goog-api-key` even when matched by a prefix.
pub(crate) const HEAD_READ: &[&str] = &[
    "accept",
    "content-type",
    "user-agent",
    "openai-*",
    "x-stainless-*",
    "x-goog-*",
];

pub(crate) const fn answer(far: u32) -> Answer {
    match far {
        DIALECT_GEMINI => gemini_decisions::ANSWER,
        DIALECT_OPENAI => openai_decisions::ANSWER,
        _ => Answer::RELAYED,
    }
}

pub(crate) use jev::form::{Form, REWRITE_SPLITS};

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

const NO_LEGACY_MAPPING: &str = "jev and nanojev have no published mapping between them";

// Legacy keyed ingress uses a preselection jev admission estimate until host selects per profile.
const LEGACY_ADMISSION: &str = "a legacy Decisions ingress reaches only a member of its own dialect until the host selects an admission estimate per profile";

const NO_LEGACY_WRITER: &str =
    "an OpenAI Decisions request has no published mapping to a legacy Decisions dialect";

/// Checks whether `ingress` can target `target`; refusal matrix is pinned in
/// `plane-decisions-plugin/tests/vendor_spec/xdialect/cells.tsv`.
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

pub(crate) const fn classify_reaches(target: u32) -> Result<()> {
    match target {
        DIALECT_JEV | DIALECT_NANOJEV | DIALECT_OPENAI | DIALECT_GEMINI => Ok(()),
        _ => Err("the classify contract names no writer for the member's dialect"),
    }
}

pub(crate) const fn request(ingress: u32) -> &'static Rules {
    match ingress {
        DIALECT_JEV => &jev::read::REQUEST,
        DIALECT_NANOJEV => &nanojev::read::REQUEST,
        DIALECT_GEMINI => &gemini_decisions::REQUEST,
        _ => &Rules::PLAIN,
    }
}

pub(crate) fn refusal_body(dialect: u32, status: u16, text: &str, put: Put<'_>) {
    error_body(dialect, status, Some("decision_request_refused"), text, put);
}

/// Renders an error in `dialect`'s envelope (falling back to `jev`; envelopes without `code` drop it).
pub(crate) fn error_body(dialect: u32, status: u16, code: Option<&str>, text: &str, put: Put<'_>) {
    match dialect {
        DIALECT_GEMINI => gemini_decisions::write::error(status, code, text, put),
        DIALECT_NANOJEV => nanojev::write::refusal(text, put),
        _ => jev::write::refusal(status, text, put),
    }
}

pub(crate) fn read_facts(ingress: u32, body: &[u8]) -> crate::ir::decision::RequestFacts<'_> {
    match (ingress, request(ingress).bound) {
        (DIALECT_JEV, _) => jev::read::facts(body),
        (DIALECT_NANOJEV, _) => nanojev::read::facts(body),
        (DIALECT_GEMINI | DIALECT_OPENAI, Some(limit)) => {
            openai_decisions::read::bounded_facts(body, limit)
        }
        (DIALECT_GEMINI | DIALECT_OPENAI, None) => openai_decisions::read::facts(body),
        (_, Some(limit)) => crate::ir::decision::RequestFacts::read_bounded(body, limit),
        (_, None) => crate::ir::decision::RequestFacts::read(body),
    }
}

/// Returns body slices with the routing-hint `model` stripped when `target` rejects it upstream.
pub(crate) fn routed_parts(target: u32, body: &[u8]) -> Result<Option<[&[u8]; 3]>> {
    match target {
        DIALECT_NANOJEV => nanojev::write::routed(body).map(Some),
        _ => Ok(None),
    }
}

/// Translates `body` for `target` into `bytes`, or returns `None` for direct relay.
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

pub(crate) fn read_answer(far: u32, body: &[u8], reply: &[u8], bytes: &mut Vec<u8>) -> Result<()> {
    match far {
        DIALECT_GEMINI => openai_decisions::read::request(body).and_then(|request| {
            let answer = gemini_decisions::read::answer(&request, reply)?;
            openai_decisions::write::answer(&request, &answer, bytes)
        }),
        _ => Err("the member's dialect relays its answer as it is"),
    }
}

pub(crate) const fn usage(far: u32) -> &'static Usage {
    match far {
        DIALECT_NANOJEV => &nanojev::USAGE,
        DIALECT_GEMINI => &gemini_decisions::USAGE,
        DIALECT_OPENAI => &openai_decisions::USAGE,
        _ => &jev::USAGE,
    }
}

pub(crate) const fn key_header(dialect: u32) -> Option<&'static str> {
    match dialect {
        DIALECT_GEMINI => Some(gemini_decisions::KEY_HEADER),
        _ => None,
    }
}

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
        DIALECT_NANOJEV => nanojev::write::classification(request, out),
        _ => {
            jev::write::classification(request, upstream, out);
            Ok(())
        }
    }
}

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
