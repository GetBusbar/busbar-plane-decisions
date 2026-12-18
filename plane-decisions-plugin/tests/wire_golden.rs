// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The plugin's wire, byte for byte: the golden transcript (`wire_golden.txt`) of every crossing core makes into this
//! image (describe, check, open; the conformance requests it refuses itself; a forwarded decision per dialect through
//! `upstream`, the upstream's head, body and end, and `end`; a translated decision; a hook's rewrite; a retried and an
//! exhausted attempt; an upstream that fails mid-response; a cancelled session; and the refusal and catalog renders)
//! was recorded from the image before its port to the typed interface, and the image must answer exactly it. A changed
//! byte fails here with the transcript.

mod golden;

use busbar_plugin_sdk::fail::refused;
use busbar_plugin_sdk::plane::{
    P_BODY, P_END, P_ERROR, P_EXHAUSTED, P_HEAD, RENDER_CATALOG, RENDER_REFUSAL,
};
use golden::{catalog, core, head, refusal, up, Open, Render, Req, Script, Step, Tgt};

const SETTINGS: &[u8] =
    br#"{"models":{"jev":{"provider":"typesafe","upstream_model":"jev-1.13.0"}},"hooks":[]}"#;

const JSON: &[(&str, &str)] = &[("content-type", "application/json")];

/// The member every attempt goes to, in `protocol`'s dialect.
fn member(protocol: &str) -> Tgt<'_> {
    Tgt {
        protocol,
        member: "jev",
        upstream: "typesafe",
        ..Tgt::default()
    }
}

fn req(route: u32, path: &'static str, body: &'static [u8]) -> Req<'static> {
    Req {
        route,
        path,
        headers: JSON,
        body,
        ..Req::default()
    }
}

/// A forwarded request through one attempt answered `status` with `body`, then ended.
fn relayed(
    label: &'static str,
    request: Req<'static>,
    protocol: &'static str,
    status: u32,
    body: &[u8],
) -> Script<'static> {
    Script {
        label,
        open: Open::Request(request),
        steps: vec![
            Step::Upstream(member(protocol)),
            up(P_HEAD, head(status, JSON)),
            up(P_BODY, body.to_vec()),
            up(P_END, Vec::new()),
            Step::End,
        ],
    }
}

/// A request the plane answers itself, then ended.
fn local(label: &'static str, request: Req<'static>) -> Script<'static> {
    Script {
        label,
        open: Open::Request(request),
        steps: vec![Step::End],
    }
}

const JEV: &[u8] = br#"{"model":"jev","state":{"amount":12}}"#;
const JEV_ANSWER: &[u8] =
    br#"{"request_id":"req_1","usage":{"units":42},"answers":{"decision":"approve"}}"#;
const CLASSIFY: &[u8] = br#"{"version":1,"model":"jev","messages":[{"role":"user","text":"hello"}],"tiers":[{"label":"easy","description":"simple"},{"label":"hard","description":"complex"}]}"#;
const CLASSIFY_ANSWER: &[u8] = br#"{"answers":{"complexity":{"type":"choice","choice":"easy","probabilities":{"easy":0.9,"hard":0.1}}},"usage":{"units":2,"input_tokens":12,"output_tokens":5}}"#;
const GEMINI: &[u8] =
    br#"{"model":"jev","input":"text","questions":[{"id":"q1","text":"approve?"}]}"#;

#[test]
fn the_wire_is_the_recorded_golden() {
    let scripts = vec![
        // The conformance requests (testing/conformance/cases.toml) the plane refuses itself.
        local(
            "conf.unreadable",
            req(4, "/v1/decisions", br#"{"input":"text","questions":[]}"#),
        ),
        local(
            "conf.two-models",
            req(
                4,
                "/v1/decisions",
                br#"{"model":"first","model":"second","input":"text"}"#,
            ),
        ),
        local("conf.jev-not-json", req(1, "/v1/systemone", b"not json")),
        local("conf.nanojev-open", req(2, "/api/evaluate", b"{")),
        local(
            "conf.empty-model",
            req(1, "/v1/systemone", br#"{"model":"","state":{}}"#),
        ),
        local("unknown-route", req(99, "/nowhere", JEV)),
        // A decision per dialect, relayed.
        relayed("jev", req(1, "/v1/systemone", JEV), "jev", 200, JEV_ANSWER),
        relayed(
            "nanojev",
            req(2, "/api/evaluate", br#"{"model":"jev","states":[{"id":"s","state":{"model":"nested","amount":1.20},"questions":{"q":{"type":"boolean","instructions":"Check"}}}]}"#),
            "nanojev",
            200,
            JEV_ANSWER,
        ),
        relayed(
            "classify",
            req(3, "/busbar/decisions/v1/classify", CLASSIFY),
            "jev",
            200,
            CLASSIFY_ANSWER,
        ),
        relayed(
            "gemini",
            req(4, "/v1/decisions", GEMINI),
            "gemini-decisions",
            200,
            JEV_ANSWER,
        ),
        relayed(
            "openai",
            req(4, "/v1/decisions", GEMINI),
            "openai-decisions",
            200,
            JEV_ANSWER,
        ),
        // A jev call sent to a Gemini member: translated both ways.
        relayed(
            "translated",
            req(1, "/v1/systemone", JEV),
            "gemini-decisions",
            200,
            JEV_ANSWER,
        ),
        // The far end's own failures: the caller's, relayed; a rate limit, retried then exhausted.
        relayed(
            "relayed-422",
            req(1, "/v1/systemone", JEV),
            "jev",
            422,
            br#"{"detail":{"error_type":"invalid_state","message":"no"}}"#,
        ),
        Script {
            label: "exhausted",
            open: Open::Request(req(1, "/v1/systemone", JEV)),
            steps: vec![
                Step::Upstream(member("jev")),
                up(P_HEAD, head(429, &[("retry-after", "7")])),
                up(P_BODY, br#"{"error":{"code":"rate_limited"}}"#.to_vec()),
                up(P_END, Vec::new()),
                Step::Upstream(Tgt {
                    attempt: 1,
                    ..member("jev")
                }),
                up(P_HEAD, head(503, JSON)),
                up(P_END, Vec::new()),
                core(
                    P_EXHAUSTED,
                    refusal(503, refused::R_NO_ROUTE, "every member failed"),
                ),
                Step::End,
            ],
        },
        // An upstream that fails after the client response began.
        Script {
            label: "cut",
            open: Open::Request(req(1, "/v1/systemone", JEV)),
            steps: vec![
                Step::Upstream(member("jev")),
                up(P_HEAD, head(200, JSON)),
                up(P_BODY, br#"{"request_id":"req_1","usage":{"un"#.to_vec()),
                up(P_ERROR, refusal(502, refused::R_NO_ROUTE, "reset")),
                Step::End,
            ],
        },
        // A hook's rewrite that names no request document (refused: the original request goes
        // on), then the attempt. `an_applied_rewrite_reaches_the_attempt` asserts an applied one.
        Script {
            label: "rewrite",
            open: Open::Request(req(3, "/busbar/decisions/v1/classify", CLASSIFY)),
            steps: vec![
                Step::Rewrite(br#"{"messages":[{"role":"user","text":"rewritten"}]}"#),
                Step::Upstream(member("jev")),
                up(P_HEAD, head(200, JSON)),
                up(P_BODY, CLASSIFY_ANSWER.to_vec()),
                up(P_END, Vec::new()),
                Step::End,
            ],
        },
        // A session core cancels (no `end`).
        Script {
            label: "cancelled",
            open: Open::Request(req(1, "/v1/systemone", JEV)),
            steps: vec![Step::Upstream(member("jev"))],
        },
    ];
    let renders = vec![
        Render {
            label: "refusal.jev",
            req: req(1, "/v1/systemone", b""),
            what: RENDER_REFUSAL,
            arg: refusal(401, refused::R_AUTH_REQUIRED, "a credential is required"),
        },
        Render {
            label: "refusal.gemini",
            req: req(4, "/v1/decisions", b""),
            what: RENDER_REFUSAL,
            arg: refusal(402, refused::R_BUDGET, "over budget"),
        },
        Render {
            label: "catalog.busbar",
            req: Req {
                method: "GET",
                ..req(5, "/busbar/decisions/v1/models", b"")
            },
            what: RENDER_CATALOG,
            arg: catalog(&["jev"]),
        },
        Render {
            label: "catalog.v1",
            req: Req {
                method: "GET",
                ..req(6, "/v1/models", b"")
            },
            what: RENDER_CATALOG,
            arg: catalog(&["jev"]),
        },
    ];
    let wire = golden::plane(
        &busbar_plane_decisions::PLUGIN,
        SETTINGS,
        &scripts,
        &renders,
    );
    assert!(
        wire == std::hint::black_box(include_str!("wire_golden.txt")),
        "the wire moved; this image answers:\n<<<GOLDEN\n{wire}GOLDEN>>>"
    );
}

/// The transcript's spelling of `text`: its bytes in lower-case hex.
fn hex(text: &str) -> String {
    use std::fmt::Write as _;
    text.bytes().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// The transcript line of the crossing labelled `label`.
fn crossing<'w>(wire: &'w str, label: &str) -> &'w str {
    wire.lines()
        .find(|line| line.starts_with(&format!("{label} ")))
        .unwrap_or_else(|| panic!("no {label} crossing in:\n{wire}"))
}

/// A typed-question decision on OpenAI's wire, as the public `/v1/decisions` route takes it.
const PREDICATE: &[u8] = br#"{"model":"public-alias","input":"Evidence","questions":[{"type":"predicate","instructions":"Is it true?"}]}"#;

/// Google's native answer to [`PREDICATE`].
const GEMINI_ANSWER: &[u8] = br#"{"answers":{"q000":{"type":"noul","noul":0.8,"confidence":0.8}},"usage":{"total_input_tokens":31,"total_output_tokens":0,"total_tokens":31}}"#;

/// The caller's head on a decision call: its document type and its SDK's own fields.
const CALLER_HEAD: &[(&str, &str)] = &[
    ("content-type", "application/json"),
    ("user-agent", "caller-sdk/1"),
    ("openai-organization", "org-caller"),
];

fn decision_call() -> Req<'static> {
    Req {
        headers: CALLER_HEAD,
        ..req(4, "/v1/decisions", PREDICATE)
    }
}

/// A Gemini Decisions member, its upstream model the one Google serves.
fn gemini_member() -> Tgt<'static> {
    Tgt {
        member: "gemini-decision-1",
        ..member("gemini-decisions")
    }
}

/// Only a relay of the caller's own protocol hands the far end the caller's head (D_HEAD_READ): a
/// request the plane renders for another dialect's member carries none of the caller's SDK fields.
#[test]
fn the_callers_head_reaches_only_a_relay_of_its_own_protocol() {
    let scripts = [
        Script {
            label: "translated",
            open: Open::Request(decision_call()),
            steps: vec![Step::Upstream(gemini_member()), Step::End],
        },
        Script {
            label: "relayed",
            open: Open::Request(decision_call()),
            steps: vec![Step::Upstream(member("openai-decisions")), Step::End],
        },
    ];
    let wire = golden::plane(&busbar_plane_decisions::PLUGIN, SETTINGS, &scripts, &[]);
    let relayed = crossing(&wire, "relayed.0.upstream");
    let translated = crossing(&wire, "translated.0.upstream");
    for field in ["user-agent", "openai-organization"] {
        assert!(relayed.contains(&hex(field)), "{field} relayed:\n{wire}");
        assert!(
            !translated.contains(&hex(field)),
            "{field} reached a translated attempt:\n{wire}"
        );
    }
}

/// A far end's `Retry-After` is kept only on a preserved non-success: a translated success answers
/// without it.
#[test]
fn a_translated_success_carries_no_retry_after() {
    let answered = |status: u32, body: &[u8]| Script {
        label: if status == 200 { "success" } else { "limited" },
        open: Open::Request(decision_call()),
        steps: vec![
            Step::Upstream(gemini_member()),
            up(
                P_HEAD,
                head(
                    status,
                    &[("content-type", "application/json"), ("retry-after", "7")],
                ),
            ),
            up(P_BODY, body.to_vec()),
            up(P_END, Vec::new()),
            Step::End,
        ],
    };
    let scripts = [
        answered(200, GEMINI_ANSWER),
        answered(429, br#"{"error":{"code":429,"message":"slow down"}}"#),
    ];
    let wire = golden::plane(&busbar_plane_decisions::PLUGIN, SETTINGS, &scripts, &[]);
    let success = crossing(&wire, "success.3.piece");
    let limited = crossing(&wire, "limited.3.piece");
    assert!(success.contains(&hex(r#""probability":0.8"#)), "{wire}");
    assert!(!success.contains(&hex("retry-after")), "{wire}");
    assert!(limited.contains(&hex("retry-after")), "{wire}");
}

/// A hook's rewrite naming a whole request document in `content` is applied: the attempt carries
/// the rewritten window, never the caller's. A rewrite naming no document is refused and the
/// caller's request goes on unchanged.
#[test]
fn an_applied_rewrite_reaches_the_attempt() {
    const APPLIED: &[u8] = br#"{"messages":[{"role":"user","content":{"version":1,"model":"jev","messages":[{"role":"user","text":"rewritten"}],"tiers":[{"label":"easy","description":"simple"},{"label":"hard","description":"complex"}]}}]}"#;
    const REFUSED: &[u8] = br#"{"messages":[{"role":"user","text":"rewritten"}]}"#;
    let script = |label: &'static str, rewrite: &'static [u8]| Script {
        label,
        open: Open::Request(req(3, "/busbar/decisions/v1/classify", CLASSIFY)),
        steps: vec![
            Step::Rewrite(rewrite),
            Step::Upstream(member("jev")),
            Step::End,
        ],
    };
    let scripts = [script("applied", APPLIED), script("refused", REFUSED)];
    let wire = golden::plane(&busbar_plane_decisions::PLUGIN, SETTINGS, &scripts, &[]);
    let applied = crossing(&wire, "applied.1.upstream");
    assert!(applied.contains(&hex("rewritten")), "{wire}");
    assert!(!applied.contains(&hex("hello")), "{wire}");
    let refused = crossing(&wire, "refused.1.upstream");
    assert!(refused.contains(&hex("hello")), "{wire}");
    assert!(!refused.contains(&hex("rewritten")), "{wire}");
}
