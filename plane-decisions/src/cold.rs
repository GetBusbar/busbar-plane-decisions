// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The off-path words and records the request path needs now and then: this plane's own refusal
//! answer, and the log and audit lines for a rewrite it refuses or a count it cannot read. Each
//! builds its text for one rare event, so none is on a request's way; they are kept out of line.

use std::fmt::Write as _;

use busbar_plugin_sdk::host::HostExt;
use busbar_plugin_sdk::plane;
use busbar_plugin_sdk::typed::plane::{Res, Sink};
use busbar_plugin_sdk::typed::{Ctx, Fail, failed};

use crate::codec::{CONTENT_TYPE_JSON, FIELD_CONTENT_TYPE};

/// RESPOND, the document type, the dialect's error envelope and END: this plane's own answer.
#[cold]
#[inline(never)]
pub(crate) fn respond_local(out: &mut impl Sink, dialect: u32, status: u16, text: &str) -> Res {
    out.respond(u32::from(status), 0)?;
    out.pair(FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
    // The envelope goes out as ONE BODY record: `render`'s answer is RESPOND PAIR* BODY? (TRAILERS PAIR*)?
    // END (busbar-plugin-abi kinds/plane.rs `render`; core's plane adapter faults a second BODY), so it is
    // built whole first, in a buffer this refusal makes and releases.
    let mut body = Vec::new();
    crate::dialect::refusal_body(dialect, status, text, &mut |piece: &[u8]| {
        body.extend_from_slice(piece);
    });
    if out.body(&body).is_err() {
        return Err(Fail::failed(failed::F_LIMIT));
    }
    out.end()?;
    Ok(())
}

/// The warning that a request-stage hook's rewrite named another model than the request's.
/// `named` is the first of the model it named.
#[cold]
#[inline(never)]
pub(crate) fn rewrite_names_another_model(cx: Ctx, named: &str) {
    let mut words = String::new();
    let _ = write!(
        words,
        "a request-stage hook's rewrite names another model, `{}`, than the request's; the \
         plane refuses the rewrite, never switching the provider",
        named.escape_debug()
    );
    cx.services()
        .log(busbar_plugin_sdk::host::level::WARN, &words);
}

/// The log line for an answer with no representable count at `pointer`, at `level`, and, where
/// the count was `refused`, the audit row that says so.
#[cold]
#[inline(never)]
pub(crate) fn unreadable_count(
    cx: Ctx,
    level: u32,
    pointer: &str,
    consequence: &str,
    refused: bool,
    out: &mut impl Sink,
) -> Res {
    let mut words = String::new();
    let _ = write!(
        words,
        "the far end's answer has no representable count at `{pointer}`: usage is unreadable; \
         {consequence}"
    );
    cx.services().log(level, &words);
    if refused {
        out.audit(plane::AUDIT_REJECTED, "usage.count_refused", pointer)?;
    }
    Ok(())
}

/// The default outbound binding a keyed member of the `dialect` (index) states when it names no
/// `auth:` (D_PROTOCOL_AUTH): the style word and its settings JSON. Core binds both opaquely. Built
/// once per protocol word at describe, never on a request's way.
#[cold]
#[inline(never)]
pub(crate) fn protocol_auth(dialect: u32, word: &str) -> (&'static str, String) {
    let mut settings = String::new();
    let style = if let Some(header) = crate::dialect::key_header(dialect) {
        let _ = write!(
            settings,
            "{{\"header\":\"{header}\",\"own\":{{}},\"passthrough\":{{}},\"families\":[],\"protocol\":\"{word}\"}}",
        );
        STYLE_API_KEY
    } else {
        let _ = write!(
            settings,
            "{{\"own\":{{}},\"passthrough\":{{}},\"families\":[],\"protocol\":\"{word}\"}}"
        );
        STYLE_BEARER
    };
    (style, settings)
}

/// The style word of a key presented in a named header.
const STYLE_API_KEY: &str = "api-key";

/// The style word of a key presented as `Authorization: Bearer`.
const STYLE_BEARER: &str = "bearer";

/// The listing's catalog index ([`crate::listing::Catalog`]), built once at open from the settings
/// (never on a request's way): each member's rendered tail, the last entry of a repeated name winning.
#[cold]
#[inline(never)]
pub(crate) fn catalog(settings: &[u8]) -> crate::listing::Catalog {
    let mut index = crate::listing::Catalog::new();
    if let Some(catalog) = crate::doc::member(settings, "catalog") {
        let _ = crate::spans::scan(catalog, 0, |field| {
            if let Some(name) = crate::doc::text(field.raw_key) {
                let mut tail = Vec::new();
                let entry = catalog.get(field.value_start..field.value_end);
                crate::listing::entry_tail(entry, &mut tail);
                index.insert(String::from(name), tail);
            }
        });
    }
    index
}

/// Whether an escaped member name decodes to `key`; decoding takes one allocation.
#[cold]
#[inline(never)]
pub(crate) fn escaped_key_decodes_to(raw_key: &[u8], key: &str) -> bool {
    busbar_plugin_sdk::json::parse::<String>(raw_key).is_ok_and(|k| k == key)
}
