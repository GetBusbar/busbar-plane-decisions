//! Dialect registry indexed by [`DIALECTS`]. Dialects import only [`crate::ir`]; cross-dialect
//! translations join one dialect's reader with another's writer here through the canonical
//! decision IR.

pub(crate) mod gemini_decisions;
pub(crate) mod jev;
pub(crate) mod nanojev;
pub(crate) mod openai_decisions;

use crate::doc::Put;
use crate::ir::answer::Answer;
use crate::ir::classify;
use crate::ir::decision::{self, FarError, Result};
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
    "typesafe-danger-zone-images",
    "typesafe-danger-zone-long-context",
];

/// Returns true when `ingress` and `target` speak the same native wire and use the zero-overhead
/// relay fast path.
pub(crate) const fn is_native_relay(ingress: u32, target: u32) -> bool {
    matches!(
        (ingress, target),
        (DIALECT_JEV, DIALECT_JEV)
            | (DIALECT_NANOJEV, DIALECT_NANOJEV)
            | (DIALECT_GEMINI | DIALECT_OPENAI, DIALECT_OPENAI)
    )
}

pub(crate) const fn answer(ingress: u32, far: u32) -> Answer {
    if is_native_relay(ingress, far) {
        match far {
            DIALECT_OPENAI => openai_decisions::ANSWER,
            _ => Answer::RELAYED,
        }
    } else {
        Answer {
            rendered: true,
            relays_wait: false,
        }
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

/// Checks whether `ingress` can target `target`; every known `(ingress, target)` pair is served
/// either by native relay or canonical-IR cross-translation.
pub(crate) const fn reaches(ingress: u32, target: u32) -> Result<()> {
    match (ingress, target) {
        (
            DIALECT_JEV | DIALECT_NANOJEV | DIALECT_GEMINI | DIALECT_OPENAI,
            DIALECT_JEV | DIALECT_NANOJEV | DIALECT_GEMINI | DIALECT_OPENAI,
        ) => Ok(()),
        _ => Err(crate::plane::FOREIGN_DIALECT),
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
        DIALECT_GEMINI | DIALECT_OPENAI => gemini_decisions::write::error(status, code, text, put),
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

fn read_request(ingress: u32, body: &[u8]) -> Result<decision::Request<'_>> {
    match ingress {
        DIALECT_JEV => jev::read::request(body),
        DIALECT_NANOJEV => nanojev::read::request(body),
        DIALECT_GEMINI | DIALECT_OPENAI => openai_decisions::read::request(body),
        _ => Err(crate::plane::FOREIGN_DIALECT),
    }
}

/// Translates `body` from `ingress` to `target` through the canonical decision IR into `bytes`,
/// or returns `None` for the zero-overhead native relay fast path. Skips `decision::document`
/// validation when `*validated` is already `true`, and latches `*validated = true` once checked.
pub(crate) fn write_request_with(
    pair: (u32, u32),
    body: &[u8],
    has_attachments: bool,
    validated: &mut bool,
    model: &str,
    bytes: &mut Vec<u8>,
) -> Option<Result<()>> {
    let (ingress, target) = pair;
    if is_native_relay(ingress, target) {
        return None;
    }
    if has_attachments {
        return Some(Err(
            "multipart attachments cannot be translated to another dialect",
        ));
    }
    if !*validated {
        if let Err(why) = decision::document(body, decision::REQUEST_LIMIT) {
            return Some(Err(why));
        }
        *validated = true;
    }
    Some(
        read_request(ingress, body).and_then(|request| match target {
            DIALECT_GEMINI => gemini_decisions::write::encode(&request, model, bytes),
            DIALECT_OPENAI => openai_decisions::write::encode(&request, model, bytes),
            DIALECT_JEV => jev::write::encode(&request, model, bytes),
            DIALECT_NANOJEV => nanojev::write::encode(&request, bytes),
            _ => Err(crate::plane::FOREIGN_DIALECT),
        }),
    )
}

#[cfg(test)]
pub(crate) fn write_request(
    ingress: u32,
    target: u32,
    body: &[u8],
    has_attachments: bool,
    model: &str,
    bytes: &mut Vec<u8>,
) -> Option<Result<()>> {
    let mut validated = false;
    write_request_with(
        (ingress, target),
        body,
        has_attachments,
        &mut validated,
        model,
        bytes,
    )
}

/// Translates `reply` from `far` back into `ingress`'s wire response format through the canonical
/// decision IR.
pub(crate) fn read_answer(
    ingress: u32,
    far: u32,
    body: &[u8],
    reply: &[u8],
    fallback_model: &str,
    bytes: &mut Vec<u8>,
) -> Result<()> {
    let request = read_request(ingress, body)?;
    let answer = match far {
        DIALECT_GEMINI => gemini_decisions::read::answer(&request, reply)?,
        DIALECT_OPENAI => openai_decisions::read::answer(&request, reply)?,
        DIALECT_JEV => jev::read::answer(&request, reply)?,
        DIALECT_NANOJEV => nanojev::read::answer(&request, reply, fallback_model)?,
        _ => return Err(crate::plane::FOREIGN_DIALECT),
    };
    match ingress {
        DIALECT_GEMINI | DIALECT_OPENAI => {
            openai_decisions::write::answer(&request, &answer, bytes)
        }
        DIALECT_JEV => jev::write::answer(&request, &answer, bytes),
        DIALECT_NANOJEV => nanojev::write::answer(&request, &answer, bytes),
        _ => Err(crate::plane::FOREIGN_DIALECT),
    }
}

/// Parses an upstream error body in `far`'s error envelope.
pub(crate) fn read_error(far: u32, reply: &[u8]) -> Result<FarError<'_>> {
    match far {
        DIALECT_GEMINI => gemini_decisions::read::error(reply),
        DIALECT_OPENAI => openai_decisions::read::error(reply),
        DIALECT_JEV => jev::read::error(reply),
        DIALECT_NANOJEV => nanojev::read::error(reply),
        _ => Err(crate::plane::FOREIGN_DIALECT),
    }
}

/// The usage of a dialect this registry does not name. Its parent is longer than any member name the
/// reading compares, so no count is read: a success bills nothing and is stated unread.
const FOREIGN_USAGE: Usage = Usage {
    parent: b"<no usage: the registry does not name this dialect>",
    counted: &[(b"", "/usage"), (b"", "/usage"), (b"", "/usage")],
    required: true,
    native: true,
    input_only: false,
    tokens_suffice: false,
};

pub(crate) const fn usage(far: u32) -> &'static Usage {
    match far {
        DIALECT_JEV => &jev::USAGE,
        DIALECT_NANOJEV => &nanojev::USAGE,
        DIALECT_GEMINI => &gemini_decisions::USAGE,
        DIALECT_OPENAI => &openai_decisions::USAGE,
        _ => &FOREIGN_USAGE,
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
        DIALECT_JEV => {
            jev::write::classification(request, upstream, out);
            Ok(())
        }
        _ => Err(crate::plane::FOREIGN_DIALECT),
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
        DIALECT_JEV => jev::read::classification,
        _ => return Err(crate::plane::FOREIGN_DIALECT),
    };
    request.normalize(reply, read, out)
}

#[cfg(test)]
#[path = "../tests/gemini.rs"]
mod pair_tests;

#[cfg(test)]
#[path = "../tests/reaches.rs"]
mod reaches_tests;
