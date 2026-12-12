// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Byte-for-byte wire-golden test pinning all plugin FFI crossings against `wire_golden.txt`.

mod golden;

use busbar_plugin_sdk::fail::refused;
use busbar_plugin_sdk::plane::{
    P_BODY, P_END, P_ERROR, P_EXHAUSTED, P_HEAD, RENDER_CATALOG, RENDER_REFUSAL, RQ_INLINE_TARGET,
};
use golden::{
    candidate_identity, catalog, coalesced, core, head, refusal, up, Open, Render, Req, Script,
    Step, Tgt,
};

const SETTINGS: &[u8] =
    br#"{"models":{"jev":{"provider":"typesafe","upstream_model":"jev-1.13.0"}},"hooks":[]}"#;

const JSON: &[(&str, &str)] = &[("content-type", "application/json")];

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

fn hex(text: &str) -> String {
    use std::fmt::Write as _;
    text.bytes().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn crossing<'w>(wire: &'w str, label: &str) -> &'w str {
    wire.lines()
        .find(|line| line.starts_with(&format!("{label} ")))
        .unwrap_or_else(|| panic!("no {label} crossing in:\n{wire}"))
}

const PREDICATE: &[u8] = br#"{"model":"public-alias","input":"Evidence","questions":[{"type":"predicate","instructions":"Is it true?"}]}"#;

const GEMINI_ANSWER: &[u8] = br#"{"answers":{"q000":{"type":"noul","noul":0.8,"confidence":0.8}},"usage":{"total_input_tokens":31,"total_output_tokens":0,"total_tokens":31}}"#;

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

fn gemini_member() -> Tgt<'static> {
    Tgt {
        member: "gemini-decision-1",
        ..member("gemini-decisions")
    }
}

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

#[test]
fn ntom_cross_translation_round_trips_every_foreign_pair_over_the_ffi_wire() {
    const JEV_REQ: &[u8] = br#"{"model":"alias","state":"Charged twice.","questions":{"billing":{"type":"noul","instructions":"Is this billing?"}}}"#;
    const NANOJEV_REQ: &[u8] = br#"{"model":"alias","states":[{"id":"s1","state":"Charged twice.","questions":{"billing":{"type":"boolean","instructions":"Is this billing?"}}}]}"#;
    const OPENAI_REQ: &[u8] = br#"{"model":"alias","input":"Charged twice.","questions":[{"name":"billing","type":"predicate","instructions":"Is this billing?"}]}"#;

    const JEV_UP_ANS: &[u8] = br#"{"model":"jev-latest","answers":{"q000":{"type":"noul","noul":0.98}},"usage":{"input_tokens":120,"output_tokens":12}}"#;
    const NANOJEV_UP_ANS: &[u8] = br#"{"execution":{"states":1,"questions":1},"states":[{"id":"s000","answers":{"q000":{"type":"boolean","probabilities":{"false":0.02,"true":0.98},"p_true":0.98,"value":true}}}]}"#;
    const OPENAI_UP_ANS: &[u8] = br#"{"model":"gpt-decisions","answers":[{"name":"billing","type":"predicate","probability":0.98}],"usage":{"input_tokens":152,"output_tokens":0,"total_tokens":152}}"#;
    const GEMINI_UP_ANS: &[u8] = br#"{"answers":{"q000":{"type":"noul","noul":0.98,"confidence":0.98}},"usage":{"total_input_tokens":152,"total_output_tokens":0,"total_tokens":152}}"#;

    let script = |label: &'static str,
                  route: u32,
                  path: &'static str,
                  req_body: &'static [u8],
                  protocol: &'static str,
                  upstream_model: &'static str,
                  up_body: &'static [u8]| Script {
        label,
        open: Open::Request(Req {
            headers: CALLER_HEAD,
            ..req(route, path, req_body)
        }),
        steps: vec![
            Step::Upstream(Tgt {
                protocol,
                member: upstream_model,
                upstream: protocol,
                ..Tgt::default()
            }),
            up(P_HEAD, head(200, JSON)),
            up(P_BODY, up_body.to_vec()),
            up(P_END, Vec::new()),
            Step::End,
        ],
    };

    let scripts = [
        script(
            "jev_to_nanojev",
            1,
            "/v1/systemone",
            JEV_REQ,
            "nanojev",
            "m-nano",
            NANOJEV_UP_ANS,
        ),
        script(
            "jev_to_openai",
            1,
            "/v1/systemone",
            JEV_REQ,
            "openai-decisions",
            "gpt-decisions",
            OPENAI_UP_ANS,
        ),
        script(
            "jev_to_gemini",
            1,
            "/v1/systemone",
            JEV_REQ,
            "gemini-decisions",
            "gemini-decision-1",
            GEMINI_UP_ANS,
        ),
        script(
            "nanojev_to_jev",
            2,
            "/api/evaluate",
            NANOJEV_REQ,
            "jev",
            "jev-latest",
            JEV_UP_ANS,
        ),
        script(
            "nanojev_to_openai",
            2,
            "/api/evaluate",
            NANOJEV_REQ,
            "openai-decisions",
            "gpt-decisions",
            OPENAI_UP_ANS,
        ),
        script(
            "nanojev_to_gemini",
            2,
            "/api/evaluate",
            NANOJEV_REQ,
            "gemini-decisions",
            "gemini-decision-1",
            GEMINI_UP_ANS,
        ),
        script(
            "openai_to_jev",
            4,
            "/v1/decisions",
            OPENAI_REQ,
            "jev",
            "jev-latest",
            JEV_UP_ANS,
        ),
        script(
            "openai_to_nanojev",
            4,
            "/v1/decisions",
            OPENAI_REQ,
            "nanojev",
            "m-nano",
            NANOJEV_UP_ANS,
        ),
        script(
            "openai_to_gemini",
            4,
            "/v1/decisions",
            OPENAI_REQ,
            "gemini-decisions",
            "gemini-decision-1",
            GEMINI_UP_ANS,
        ),
    ];

    let wire = golden::plane(&busbar_plane_decisions::PLUGIN, SETTINGS, &scripts, &[]);
    for (label, up_path, down_needle, ledger_class) in [
        (
            "jev_to_nanojev",
            "/api/evaluate",
            r#""noul":0.98"#,
            "decision",
        ),
        (
            "jev_to_openai",
            "/v1/decisions",
            r#""noul":0.98"#,
            "input_tokens",
        ),
        (
            "jev_to_gemini",
            "/v1beta/decisions",
            r#""noul":0.98"#,
            "input_tokens",
        ),
        (
            "nanojev_to_jev",
            "/v1/systemone",
            r#""p_true":0.98"#,
            "request",
        ),
        (
            "nanojev_to_openai",
            "/v1/decisions",
            r#""p_true":0.98"#,
            "input_tokens",
        ),
        (
            "nanojev_to_gemini",
            "/v1beta/decisions",
            r#""p_true":0.98"#,
            "input_tokens",
        ),
        (
            "openai_to_jev",
            "/v1/systemone",
            r#""probability":0.98"#,
            "request",
        ),
        (
            "openai_to_nanojev",
            "/api/evaluate",
            r#""probability":0.98"#,
            "decision",
        ),
        (
            "openai_to_gemini",
            "/v1beta/decisions",
            r#""probability":0.98"#,
            "input_tokens",
        ),
    ] {
        let up_line = crossing(&wire, &format!("{label}.0.upstream"));
        let down_line = crossing(&wire, &format!("{label}.3.piece"));
        assert!(up_line.contains(&hex(up_path)), "{label} path:\n{wire}");
        assert!(
            !up_line.contains(&hex("openai-organization")),
            "{label} must not relay caller headers on translated call:\n{wire}"
        );
        assert!(
            down_line.contains(&hex(down_needle)),
            "{label} translated answer missing {down_needle}:\n{wire}"
        );
        assert!(
            down_line.contains(&hex(ledger_class)),
            "{label} missing ledger class {ledger_class}:\n{wire}"
        );
    }
}

#[test]
fn untranslatable_features_fail_closed_with_400_in_callers_envelope() {
    const JEV_BOX: &[u8] = br#"{"model":"alias","state":"photo","questions":{"rect":{"type":"box","instructions":"Find it"}}}"#;
    const NANOJEV_MULTI: &[u8] = br#"{"model":"alias","states":[{"id":"s1","state":"a","questions":{"q":{"type":"boolean","instructions":"x"}}},{"id":"s2","state":"b","questions":{"q":{"type":"boolean","instructions":"y"}}}]}"#;
    const OPENAI_IMG: &[u8] = br#"{"model":"alias","input":[{"type":"message","role":"user","content":[{"type":"input_image","image_url":"data:image/png;base64,AA=="}]}],"questions":[{"type":"predicate","instructions":"Check"}]}"#;
    const JEV_MULTIPART: &[u8] = b"--b0\r\nContent-Disposition: form-data; name=\"request\"\r\nContent-Type: application/json\r\n\r\n{\"model\":\"alias\",\"state\":\"photo\",\"questions\":{\"q\":{\"type\":\"noul\",\"instructions\":\"Check\"}}}\r\n--b0\r\nContent-Disposition: form-data; name=\"img\"\r\nContent-Type: image/png\r\n\r\nPNG\r\n--b0--\r\n";

    let fail_script = |label: &'static str, request: Req<'static>, protocol: &'static str| Script {
        label,
        open: Open::Request(request),
        steps: vec![
            Step::Upstream(Tgt {
                protocol,
                member: "target",
                upstream: protocol,
                ..Tgt::default()
            }),
            core(P_EXHAUSTED, refusal(503, refused::R_NO_ROUTE, "exhausted")),
            Step::End,
        ],
    };

    let scripts = [
        fail_script(
            "jev_box",
            req(1, "/v1/systemone", JEV_BOX),
            "openai-decisions",
        ),
        fail_script(
            "jev_multipart",
            Req {
                headers: &[("content-type", "multipart/form-data; boundary=b0")],
                ..req(1, "/v1/systemone", JEV_MULTIPART)
            },
            "nanojev",
        ),
        fail_script(
            "nanojev_multi",
            req(2, "/api/evaluate", NANOJEV_MULTI),
            "jev",
        ),
        fail_script("openai_img", req(4, "/v1/decisions", OPENAI_IMG), "nanojev"),
    ];

    let wire = golden::plane(&busbar_plane_decisions::PLUGIN, SETTINGS, &scripts, &[]);
    for (label, envelope_needle, reason_needle) in [
        (
            "jev_box",
            r#""error_type":"api_usage_error""#,
            "Jev box questions cannot be translated",
        ),
        (
            "jev_multipart",
            r#""error_type":"api_usage_error""#,
            "multipart attachments cannot be translated",
        ),
        (
            "nanojev_multi",
            r#"{"error":""#,
            "multi-state NanoJev batch requests cannot be translated",
        ),
        (
            "openai_img",
            r#""type":"invalid_request_error""#,
            "image input cannot be translated",
        ),
    ] {
        let exhausted = crossing(&wire, &format!("{label}.1.piece"));
        assert!(
            exhausted.contains(&hex(envelope_needle)),
            "{label} expected 400 in caller envelope ({envelope_needle}):\n{wire}"
        );
        assert!(
            exhausted.contains(&hex(reason_needle)),
            "{label} expected feature refusal reason ({reason_needle}):\n{wire}"
        );
    }
}

#[test]
fn single_ask_request_and_coalesced_piece_complete_in_two_ffi_calls() {
    let cand = Tgt {
        attempt: 1,
        ..member("jev")
    };
    let identity = candidate_identity(&cand);
    let head_bytes = head(200, JSON);
    let scripts = [
        Script {
            label: "single_ask",
            open: Open::Request(Req {
                flags: RQ_INLINE_TARGET,
                identity: &identity,
                ..req(1, "/v1/systemone", JEV)
            }),
            steps: vec![
                up(P_HEAD | P_BODY | P_END, coalesced(&head_bytes, JEV_ANSWER)),
                Step::End,
            ],
        },
        Script {
            label: "failover",
            open: Open::Request(Req {
                flags: RQ_INLINE_TARGET,
                identity: &identity,
                ..req(1, "/v1/systemone", JEV)
            }),
            steps: vec![
                Step::Upstream(Tgt {
                    attempt: 1,
                    protocol: "unknown-dialect",
                    member: "jev",
                    upstream: "typesafe",
                    ..Tgt::default()
                }),
                core(P_EXHAUSTED, refusal(503, refused::R_NO_ROUTE, "exhausted")),
                Step::End,
            ],
        },
    ];
    let wire = golden::plane(&busbar_plane_decisions::PLUGIN, SETTINGS, &scripts, &[]);

    // Describe declares D_SINGLE_ASK (0x01D0).
    let describe = crossing(&wire, "describe");
    assert!(describe.contains("d001000000000000"), "{describe}");

    // Single-ask request emits inline upstream with UP_BODY_UNCHANGED (0x0206).
    let req_line = crossing(&wire, "single_ask.request");
    assert!(req_line.contains("0602000000000000"), "{req_line}");
    assert!(req_line.contains(&hex("/v1/systemone")), "{req_line}");

    // Coalesced piece emits RESPOND, CL_BODY_UNCHANGED (0x0207), END, LEDGER, FINISH_CLOSED (0x0209).
    let piece_line = crossing(&wire, "single_ask.0.piece");
    assert!(piece_line.contains("0702000000000000"), "{piece_line}");
    assert!(piece_line.contains("0902000000000000"), "{piece_line}");
    assert!(piece_line.contains(&hex("decision")), "{piece_line}");
    // Session was retired by FINISH_CLOSED, so Step::End was never invoked.
    assert!(!wire.contains("single_ask.1.end"), "{wire}");

    // Failover when core discards inline and calls upstream(attempt=1) still surfaces the decline.
    let failover_up = crossing(&wire, "failover.0.upstream");
    assert!(
        failover_up.contains(&hex("the member speaks a dialect")),
        "{failover_up}"
    );
}

#[test]
fn each_refused_count_is_audited_in_a_row_of_its_own() {
    let refused = br#"{"usage":{"units":"bad","input_tokens":-1,"output_tokens":1},"answers":{}}"#;
    let past_column = br#"{"usage":{"input_tokens":10000000000000,"output_tokens":0}}"#;
    let mut cut = relayed(
        "cut",
        req(1, "/v1/systemone", JEV),
        "jev",
        200,
        br#"{"usage":{"units":"bad","#,
    );
    cut.steps[3] = up(P_ERROR, refusal(502, refused::R_NO_ROUTE, "reset"));
    let scripts = [
        relayed("refused", req(1, "/v1/systemone", JEV), "jev", 200, refused),
        relayed(
            "past-column",
            decision_call(),
            "openai-decisions",
            200,
            past_column,
        ),
        cut,
        relayed("read", req(1, "/v1/systemone", JEV), "jev", 200, JEV_ANSWER),
    ];
    let wire = golden::plane(&busbar_plane_decisions::PLUGIN, SETTINGS, &scripts, &[]);
    for (label, pointers) in [
        ("refused", &["/usage/units", "/usage/input_tokens"][..]),
        ("past-column", &["/usage/input_tokens"]),
        ("cut", &["/usage/units"]),
        ("read", &[]),
    ] {
        let last = crossing(&wire, &format!("{label}.3.piece"));
        let rows = last.matches(&hex("usage.count_refused")).count();
        assert_eq!(rows, pointers.len(), "{label}: {last}");
        for pointer in pointers {
            let row = hex(&format!("usage.count_refused{pointer}"));
            assert!(last.contains(&row), "{label} {pointer}: {last}");
        }
    }
}

#[test]
fn an_unusable_classifier_reply_is_answered_502_classification_unavailable() {
    let classify = || req(3, "/busbar/decisions/v1/classify", CLASSIFY);
    // A usable answer after 64 KiB of padding: the reply as a whole is past the limit.
    let mut overflow = relayed(
        "overflow",
        classify(),
        "jev",
        200,
        " ".repeat(65_537).as_bytes(),
    );
    overflow
        .steps
        .insert(3, up(P_BODY, CLASSIFY_ANSWER.to_vec()));
    let scripts = [
        overflow,
        relayed("failed", classify(), "jev", 500, CLASSIFY_ANSWER),
        relayed("malformed", classify(), "jev", 200, br#"{"answers":{}}"#),
        relayed("usable", classify(), "jev", 200, CLASSIFY_ANSWER),
    ];
    let wire = golden::plane(&busbar_plane_decisions::PLUGIN, SETTINGS, &scripts, &[]);
    // RESPOND (0x0100) with its little-endian status.
    let status = |status: u8, high: u8| format!("0001000008000000{status:02x}{high:02x}0000");
    for last in ["overflow.4.piece", "failed.3.piece", "malformed.3.piece"] {
        let answer = crossing(&wire, last);
        assert!(answer.contains(&status(0xf6, 0x01)), "{answer}");
        assert!(
            answer.contains(&hex(r#""code":"classification_unavailable""#)),
            "{answer}"
        );
        assert!(!answer.contains(&hex(r#""label""#)), "{answer}");
    }
    let usable = crossing(&wire, "usable.3.piece");
    assert!(usable.contains(&status(0xc8, 0x00)), "{usable}");
    assert!(usable.contains(&hex(r#""label":"easy""#)), "{usable}");
}

const FORM: &str = "--b\r\nContent-Disposition: form-data; name=\"request\"\r\nContent-Type: application/json\r\n\r\n{\"model\":\"jev\",\"state\":{\"amount\":12}}\r\n--b\r\nContent-Disposition: form-data; name=\"photo\"\r\nContent-Type: image/png\r\n\r\nPNG\r\n--b--\r\n";

#[test]
fn a_rewritten_form_is_spliced_inside_its_request_part() {
    const REWRITE: &[u8] = br#"{"messages":[{"role":"user","content":{"model":"jev","state":{"amount":7,"note":"rewritten"}}}]}"#;
    let script = |label: &'static str, steps: Vec<Step<'static>>| Script {
        label,
        open: Open::Request(Req {
            headers: &[("content-type", "multipart/form-data; boundary=b")],
            ..req(1, "/v1/systemone", FORM.as_bytes())
        }),
        steps,
    };
    let far = || {
        Step::Upstream(Tgt {
            member: "jev-1.13.0",
            ..member("jev")
        })
    };
    let scripts = [
        script("sent", vec![far(), Step::End]),
        script("rewritten", vec![Step::Rewrite(REWRITE), far(), Step::End]),
    ];
    let wire = golden::plane(&busbar_plane_decisions::PLUGIN, SETTINGS, &scripts, &[]);
    let sent = std::str::from_utf8(JEV).expect("UTF-8");
    for (last, document) in [
        (
            "sent.0.upstream",
            r#"{"model":"jev-1.13.0","state":{"amount":12}}"#,
        ),
        (
            "rewritten.1.upstream",
            r#"{"model":"jev-1.13.0","state":{"amount":7,"note":"rewritten"}}"#,
        ),
    ] {
        let attempt = crossing(&wire, last);
        assert!(
            attempt.contains(&hex(&FORM.replace(sent, document))),
            "{attempt}"
        );
    }
}

#[test]
fn a_caller_who_leaves_mid_answer_still_has_its_usage_stated_once() {
    use busbar_plugin_sdk::plane::P_CLIENT_GONE;

    let gone = || core(P_CLIENT_GONE, Vec::new());
    let script = |label: &'static str, protocol: &'static str, pieces: Vec<Step<'static>>| {
        let mut steps = vec![Step::Upstream(member(protocol))];
        steps.extend(pieces);
        steps.push(Step::End);
        Script {
            label,
            open: Open::Request(if protocol == "jev" {
                req(1, "/v1/systemone", JEV)
            } else {
                decision_call()
            }),
            steps,
        }
    };
    let read = br#"{"usage":{"input_tokens":31,"output_tokens":2},"answers":["#;
    let scripts = [
        script(
            "unread",
            "jev",
            vec![up(P_HEAD, head(200, JSON)), gone(), gone()],
        ),
        script(
            "read",
            "openai-decisions",
            vec![
                up(P_HEAD, head(200, JSON)),
                up(P_BODY, read.to_vec()),
                gone(),
            ],
        ),
        script("failed", "jev", vec![up(P_HEAD, head(429, JSON)), gone()]),
        script("unanswered", "jev", vec![gone()]),
        script(
            "over",
            "jev",
            vec![
                up(P_HEAD, head(200, JSON)),
                up(P_ERROR, refusal(502, refused::R_NO_ROUTE, "reset")),
                gone(),
            ],
        ),
    ];
    let wire = golden::plane(&busbar_plane_decisions::PLUGIN, SETTINGS, &scripts, &[]);
    // LEDGER_UNREAD (0x62), one byte: LU_TRUNCATED.
    let truncated = "62000000010000000200000000000000";
    for (label, stated) in [
        ("unread.2.piece", truncated),
        ("unread.3.piece", ""),
        ("failed.2.piece", ""),
        ("unanswered.1.piece", ""),
        ("over.2.piece", truncated),
        ("over.3.piece", ""),
    ] {
        assert_eq!(crossing(&wire, label), format!("{label} 0 {stated}"));
    }
    let counted = crossing(&wire, "read.3.piece");
    assert!(counted.contains(&hex("input_tokens")), "{counted}");
    assert!(counted.contains(&hex("output_tokens")), "{counted}");
    assert!(!counted.contains(truncated), "{counted}");
}

#[test]
fn a_cut_upstream_on_classify_or_translation_renders_its_own_502() {
    let scripts = [
        Script {
            label: "classify_cut",
            open: Open::Request(req(3, "/busbar/decisions/v1/classify", CLASSIFY)),
            steps: vec![
                Step::Upstream(member("jev")),
                up(P_HEAD, head(200, JSON)),
                up(P_BODY, br#"{"answers":{"complexity":"#.to_vec()),
                up(P_ERROR, refusal(502, refused::R_NO_ROUTE, "reset")),
                Step::End,
            ],
        },
        Script {
            label: "translate_cut",
            open: Open::Request(decision_call()),
            steps: vec![
                Step::Upstream(gemini_member()),
                up(P_HEAD, head(200, JSON)),
                up(P_BODY, br#"{"answers":{"q000":"#.to_vec()),
                up(P_ERROR, refusal(502, refused::R_NO_ROUTE, "reset")),
                Step::End,
            ],
        },
    ];
    let wire = golden::plane(&busbar_plane_decisions::PLUGIN, SETTINGS, &scripts, &[]);
    let classify_cut = crossing(&wire, "classify_cut.3.piece");
    assert!(
        classify_cut.contains(&hex("classification_unavailable")),
        "{classify_cut}"
    );
    let translate_cut = crossing(&wire, "translate_cut.3.piece");
    assert!(
        translate_cut.contains(&hex("upstream decision response was truncated")),
        "{translate_cut}"
    );
    assert!(
        translate_cut.contains(&hex("server_error")),
        "{translate_cut}"
    );
}
