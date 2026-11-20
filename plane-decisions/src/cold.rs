// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The off-path words and records the request path needs now and then: this plane's own refusal
//! answer, and the log and audit lines for a rewrite it refuses or a count it cannot read. Each
//! builds its text for one rare event, so none is on a request's way; they are kept out of line.

use std::fmt::Write as _;

use busbar_plugin_abi::fail::{failed, Fail};
use busbar_plugin_abi::host::{Host, HostExt};
use busbar_plugin_abi::plane::{self, tag, AuditRec, Respond};
use busbar_plugin_abi::records::{tag as rtag, Out, Writer};

use crate::codec::{CONTENT_TYPE_JSON, FIELD_CONTENT_TYPE};
use crate::driven;

/// RESPOND, the document type, the dialect's error envelope and END: this plane's own answer.
#[cold]
#[inline(never)]
pub(crate) fn respond_local(
    out: &mut Out<'_>,
    dialect: u32,
    status: u16,
    text: &str,
) -> Result<(), Fail> {
    out.put_pod(
        tag::RESPOND,
        &Respond {
            status: u32::from(status),
            flags: 0,
        },
    )?;
    out.put_pair(rtag::PAIR, FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
    // The envelope goes out as ONE BODY record: `render`'s answer is RESPOND PAIR* BODY? (TRAILERS PAIR*)?
    // END (busbar-plugin-abi kinds/plane.rs `render`; core's plane adapter faults a second BODY), so it is
    // built whole first, in a buffer this refusal makes and releases.
    let mut body = Vec::new();
    driven::refusal_body(dialect, status, text, &mut |piece: &[u8]| {
        body.extend_from_slice(piece);
    });
    if out.put(tag::BODY, &body).is_err() {
        return Err(Fail::failed(failed::F_LIMIT));
    }
    out.put(tag::END, &[])?;
    Ok(())
}

/// The warning that a request-stage hook's rewrite named another model than the request's.
/// `named` is the first of the model it named.
#[cold]
#[inline(never)]
pub(crate) fn rewrite_names_another_model(h: &Host, named: &str) {
    let mut words = String::new();
    let _ = write!(
        words,
        "a request-stage hook's rewrite names another model, `{}`, than the request's; the \
         plane refuses the rewrite, never switching the provider",
        named.escape_debug()
    );
    h.log(busbar_plugin_abi::host::level::WARN, &words);
}

/// The log line for an answer with no representable count at `pointer`, at `level`, and, where
/// the count was `refused`, the audit row that says so.
#[cold]
#[inline(never)]
pub(crate) fn unreadable_count(
    h: &Host,
    level: u32,
    pointer: &str,
    consequence: &str,
    refused: bool,
    out: &mut Out<'_>,
) -> Result<(), Fail> {
    let mut words = String::new();
    let _ = write!(
        words,
        "the far end's answer has no representable count at `{pointer}`: usage is unreadable; \
         {consequence}"
    );
    h.log(level, &words);
    if refused {
        const ACTION: &str = "usage.count_refused";
        let audit = AuditRec {
            verdict: plane::AUDIT_REJECTED,
            action_len: ACTION.len() as u32,
        };
        let mut tail = Vec::with_capacity(ACTION.len() + pointer.len());
        tail.extend_from_slice(ACTION.as_bytes());
        tail.extend_from_slice(pointer.as_bytes());
        out.put_pod_tail(tag::AUDIT, &audit, &tail)?;
    }
    Ok(())
}
