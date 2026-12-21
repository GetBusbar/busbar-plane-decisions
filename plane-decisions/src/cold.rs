// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Out-of-line cold helpers for local refusals, diagnostics, and open-time setup.

use std::fmt::Write as _;

use busbar_plugin_sdk::host::HostExt;
use busbar_plugin_sdk::plane;
use busbar_plugin_sdk::typed::plane::{Res, Sink};
use busbar_plugin_sdk::typed::{failed, Ctx, Fail};

use crate::codec::{CONTENT_TYPE_JSON, FIELD_CONTENT_TYPE};

#[cold]
#[inline(never)]
pub(crate) fn respond_local(out: &mut impl Sink, dialect: u32, status: u16, text: &str) -> Res {
    out.respond(u32::from(status), 0)?;
    out.pair(FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
    // `render` permits at most one BODY record (core faults a second), so buffer the full envelope.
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

/// Builds the default `D_PROTOCOL_AUTH` binding for `dialect` when a member omits `auth:`.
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

const STYLE_API_KEY: &str = "api-key";

const STYLE_BEARER: &str = "bearer";

/// Builds the open-time catalog index; last entry wins for repeated member names.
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

#[cold]
#[inline(never)]
pub(crate) fn escaped_key_decodes_to(raw_key: &[u8], key: &str) -> bool {
    busbar_plugin_sdk::json::parse::<String>(raw_key).is_ok_and(|k| k == key)
}
