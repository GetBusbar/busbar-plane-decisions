// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The one 401 in the route's own dialect (D311): every decisions route states D_REFUSAL_ENVELOPE, so
//! core asks the plane to render its 401 to an unverified caller, and the plane answers it in the
//! route's error envelope with core's own words, never declining. The engine's
//! `e2e_unverified_dialect` proves the same bytes on the real binary.

use busbar_plugin_sdk::{
    plane as p,
    records::{Reply, Writer},
};
use busbar_plugin_test::suites::{harness::Harness, PlaneIn};
use busbar_plugin_test::{FakeNeeds, PlaneOut};

/// The jev decision route (`POST /v1/systemone`).
const R_SYSTEMONE: u32 = 1;

/// The jev dialect's authentication refusal (TypeSafe OpenAPI 0.2.0 error envelope), carrying
/// core's words for the 401.
const JEV_UNVERIFIED: &[u8] =
    br#"{"detail":{"error_type":"authentication_error","message":"authentication required"}}"#;

fn systemone() -> PlaneIn<'static> {
    PlaneIn {
        route: R_SYSTEMONE,
        flags: 0,
        auth: 0,
        method: "POST",
        path: "/v1/systemone",
        query: "",
        headers: &[],
        identity: &[],
        request_id: 1,
        carrier: 0,
        work: "",
        ticket_record: &[],
    }
}

#[test]
fn an_unverified_callers_401_is_rendered_in_the_jev_envelope() {
    let harness = Harness::admit(&busbar_plane_decisions::PLUGIN, FakeNeeds::new())
        .expect("the plane admits");
    let port = harness
        .open_plane("unverified-envelope", b"{}")
        .expect("the plane opens");
    let mut refusal = Reply::new();
    refusal
        .put_pod_tail(
            p::tag::REFUSAL,
            &p::RefusalRec {
                status: 401,
                code: 0,
            },
            b"authentication required",
        )
        .expect("a refusal record");
    let (mut status, mut headers, mut body) = (None, Vec::new(), Vec::new());
    port.render(
        &systemone(),
        p::RENDER_REFUSAL,
        refusal.as_bytes(),
        &mut |out| match out {
            PlaneOut::Respond { status: s } => status = Some(s),
            PlaneOut::Header(name, value) => headers.push((name.to_owned(), value.to_vec())),
            PlaneOut::Body(piece) => body.extend_from_slice(piece),
            _ => {}
        },
    )
    .expect("the plane renders core's 401 rather than declining it");
    assert_eq!(status, Some(401));
    assert_eq!(body, JEV_UNVERIFIED, "{}", String::from_utf8_lossy(&body));
    assert!(
        headers
            .iter()
            .any(|(n, v)| n.eq_ignore_ascii_case("content-type") && v == b"application/json"),
        "{headers:?}"
    );
}
