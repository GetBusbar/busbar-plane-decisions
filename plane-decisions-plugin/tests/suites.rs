// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The kind's conformance (IF §14, through `busbar-plugin-test` only): the plane suite over the plugin's own
//! static and, in CI, its release cdylib through admit (`BUSBAR_PLUGIN_CDYLIB`), with C-DIALECT-AUTH's plugin
//! arm (both dialects state `Header{}`, the default bearer presentation, in `describe`); and the migrate suite
//! (round 31: `open` is the whole of this plane's boot, it holds no data, so any older bag opens canonical).
//!
//! The cases are the plane's own answers: a body this plane refuses before core is asked for anything. The far
//! end's usage reading and the document code are unit-tested in the logic crate.

use busbar_plugin_test::fake_needs::FakeNeeds;
use busbar_plugin_test::suites::{self, MigrateExpect, PlaneCase, PlaneIn};

/// What an operator writes today: the section as 1.5.x wrote it (models, hooks, catalogue: all core's now).
const OPERATOR_BAG: &[u8] =
    br#"{"models": {"jev": {"provider": "typesafe", "upstream_model": "jev-1.13.0"}}, "hooks": []}"#;

/// The route ids this plane declares (`tail::ROUTES`): jev's decision call, nanojev's, the classification.
const R_SYSTEMONE: u32 = 1;
const R_EVALUATE: u32 = 2;

fn request(route: u32, path: &'static str) -> PlaneIn<'static> {
    PlaneIn {
        route,
        flags: 0,
        auth: 1,
        method: "POST",
        path,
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
fn the_plane_suite() {
    let cases = [
        PlaneCase {
            req: request(4, "/v1/decisions"),
            body: br#"{"input":"text","questions":[]}"#,
            upstream: &[],
            lookups: &[],
            expect_status: 400,
        },
        PlaneCase {
            req: request(4, "/v1/decisions"),
            body: br#"{"model":"first","model":"second","input":"text"}"#,
            upstream: &[],
            lookups: &[],
            expect_status: 400,
        },
        // jev reports a body it cannot read as a validation error.
        PlaneCase {
            req: request(R_SYSTEMONE, "/v1/systemone"),
            body: b"not json",
            upstream: &[],
            lookups: &[],
            expect_status: 422,
        },
        // nanojev keeps the malformed-request status.
        PlaneCase {
            req: request(R_EVALUATE, "/api/evaluate"),
            body: b"{",
            upstream: &[],
            lookups: &[],
            expect_status: 400,
        },
        // A `model` that names nothing is refused, not routed.
        PlaneCase {
            req: request(R_SYSTEMONE, "/v1/systemone"),
            body: br#"{"model":"","state":{}}"#,
            upstream: &[],
            lookups: &[],
            expect_status: 400,
        },
    ];
    suites::plane(
        &busbar_plane_decisions::PLUGIN,
        OPERATOR_BAG,
        FakeNeeds::new(),
        &cases,
    );
}

#[test]
fn a_1_5_5_section_opens_canonical_with_nothing_to_write_back() {
    suites::migrate(
        &busbar_plane_decisions::PLUGIN,
        OPERATOR_BAG,
        FakeNeeds::new(),
        MigrateExpect::Settled {
            config: None,
            core_cfg: &[],
        },
    );
}
