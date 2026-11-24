// SPDX-License-Identifier: Apache-2.0
// Gemini's served protocol exchange through the generic safe test facade; no live credentials.
use busbar_plugin_abi::{
    plane as p,
    records::{tag, Reply, U32Rec, Writer},
};
use busbar_plugin_test::suites::{harness::Harness, PlaneIn};
use busbar_plugin_test::{FakeNeeds, PlaneOut, TargetIn};
use sonic_rs::{JsonValueTrait, Value};

fn request() -> PlaneIn<'static> {
    PlaneIn {
        route: 4,
        flags: 0,
        auth: 1,
        method: "POST",
        path: "/v1/decisions",
        query: "",
        headers: &[],
        identity: &[],
        request_id: 1,
        carrier: 0,
        work: "",
        ticket_record: &[],
    }
}

fn target() -> TargetIn<'static> {
    TargetIn {
        attempt: 1,
        flags: 0,
        protocol: "gemini-decisions",
        member: "gemini-decision-1",
        base_path: "",
        upstream: "https://generativelanguage.googleapis.com",
        provider: "configured-google",
        params: &[],
        admission: &[],
    }
}

const INPUT: &[u8] = br#"{"model":"alias","input":"Evidence","questions":[{"type":"predicate","instructions":"Check"}]}"#;
const ANSWER: &[u8] = br#"{"answers":{"q000":{"type":"noul","noul":0.8,"confidence":0.6}},"usage":{"total_input_tokens":31,"total_output_tokens":0,"total_tokens":31}}"#;

#[test]
fn gemini_native_exchange_is_bounded_and_settles_only_reported_tokens() {
    let host = Harness::admit(&busbar_plane_decisions::PLUGIN, FakeNeeds::new()).unwrap();
    let port = host.open_plane("gemini-fixture", b"{}").unwrap();
    let mut estimates = Vec::new();
    let mut session = port
        .request(&request(), INPUT, &mut |out| {
            if let PlaneOut::Expect {
                class,
                amount,
                scale,
            } = out
            {
                estimates.push((class.to_owned(), amount, scale));
            }
        })
        .unwrap();
    assert_eq!(
        estimates,
        [("decision".to_owned(), 0, 0), ("request".to_owned(), 0, 0)]
    );
    let (mut method, mut path, mut body, mut headers) =
        (String::new(), String::new(), Vec::new(), Vec::new());
    port.upstream(&mut session, &target(), &mut |out| match out {
        PlaneOut::UpMethod(value) => method.push_str(value),
        PlaneOut::UpPath(value) => path.push_str(value),
        PlaneOut::UpBody(value) => body.extend_from_slice(value),
        PlaneOut::Header(name, value) => headers.push((name.to_owned(), value.to_vec())),
        _ => {}
    })
    .unwrap();
    assert_eq!(method, "POST");
    assert_eq!(path, "/v1beta/decisions");
    assert_eq!(body, br#"{"model":"gemini-decision-1","input":[{"type":"text","text":"Evidence"}],"questions":{"q000":{"instructions":"Check","type":"noul"}}}"#);
    assert_eq!(
        headers,
        [("content-type".to_owned(), b"application/json".to_vec())]
    );
    let mut head = Reply::new();
    head.put_pod(tag::H_STATUS, &U32Rec { value: 200, _r: 0 })
        .unwrap();
    port.piece(
        &mut session,
        p::FROM_UPSTREAM,
        0,
        p::P_HEAD,
        head.as_bytes(),
        &mut |_| panic!("no client head before validation"),
    )
    .unwrap();
    for piece in ANSWER.chunks(7) {
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            p::P_BODY,
            piece,
            &mut |_| panic!("no partial answer"),
        )
        .unwrap();
    }
    let (mut status, mut result, mut usage, mut ended) = (None, Vec::new(), Vec::new(), false);
    port.piece(
        &mut session,
        p::FROM_UPSTREAM,
        0,
        p::P_END,
        &[],
        &mut |out| match out {
            PlaneOut::Respond { status: value } => status = Some(value),
            PlaneOut::Body(value) => result.extend_from_slice(value),
            PlaneOut::Usage {
                class,
                amount,
                scale,
                source,
            } => usage.push((class.to_owned(), amount, scale, source)),
            PlaneOut::End => ended = true,
            _ => {}
        },
    )
    .unwrap();
    assert_eq!(status, Some(200));
    assert!(ended);
    assert_eq!(result, br#"{"model":"gemini-decision-1","answers":[{"type":"predicate","probability":0.8}],"usage":{"input_tokens":31,"output_tokens":0,"total_tokens":31}}"#);
    assert_eq!(
        usage,
        [
            ("input_tokens".to_owned(), 31, 0, p::SRC_REPORTED),
            ("output_tokens".to_owned(), 0, 0, p::SRC_REPORTED)
        ]
    );
    port.end(session, &mut |_| panic!("end cannot charge twice"))
        .unwrap();
}

#[test]
fn malformed_answer_still_bills_reported_input_and_valid_errors_preserve_advice() {
    let host = Harness::admit(&busbar_plane_decisions::PLUGIN, FakeNeeds::new()).unwrap();
    let port = host.open_plane("gemini-errors", b"{}").unwrap();
    let reported = [
        ("input_tokens".to_owned(), 31, 0, p::SRC_REPORTED),
        ("output_tokens".to_owned(), 0, 0, p::SRC_REPORTED),
    ];
    let method_error = br#"{"error":{"message":"Method Not Allowed"}}"#.as_slice();
    let cases = [
        (
            200,
            br#"{"answers":{},"usage":{"total_input_tokens":31,"total_output_tokens":0,"total_tokens":31}}"#.as_slice(),
            502,
            reported.as_slice(),
        ),
        (
            429,
            br#"{"error": {"code":"rate_limited","message":"retry later"}}"#,
            429,
            &[],
        ),
        (429, br#"{"error":"retry later"}"#, 502, &[]),
        (401, br#"{"error":{"message":"unauthorized"}}"#, 401, &[]),
        (401, br#"{"error":"bad envelope"}"#, 502, &[]),
        (405, method_error, 405, &[]),
        (405, br#"{"error":"Method Not Allowed"}"#, 502, &[]),
        (400, method_error, 400, &[]),
        (
            200,
            br#"{"answers":{"q000":{"type":"noul","noul":0.8,"confidence":0.4}}"#,
            502,
            &[],
        ),
    ];
    for (upstream_status, upstream_body, expected, expected_usage) in cases {
        let mut usage = Vec::new();
        let mut collect_usage = |out: PlaneOut<'_>| {
            if let PlaneOut::Usage {
                class,
                amount,
                scale,
                source,
            } = out
            {
                usage.push((class.to_owned(), amount, scale, source));
            }
        };
        let mut session = port.request(&request(), INPUT, &mut collect_usage).unwrap();
        port.upstream(&mut session, &target(), &mut collect_usage)
            .unwrap();
        let mut head = Reply::new();
        head.put_pod(
            tag::H_STATUS,
            &U32Rec {
                value: upstream_status,
                _r: 0,
            },
        )
        .unwrap();
        head.put_pair(tag::PAIR, "retry-after", b"7").unwrap();
        head.put_pair(tag::PAIR, "WWW-Authenticate", b"Bearer")
            .unwrap();
        head.put_pair(tag::PAIR, "www-authenticate", b"Basic realm=\"p\"")
            .unwrap();
        head.put_pair(tag::PAIR, "Allow", b"GET, HEAD").unwrap();
        head.put_pair(tag::PAIR, "x-provider-detail", b"internal")
            .unwrap();
        head.put_pair(tag::PAIR, "allow", b"").unwrap();
        head.put_pair(tag::PAIR, "ALLOW", b"POST").unwrap();
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            p::P_HEAD,
            head.as_bytes(),
            &mut collect_usage,
        )
        .unwrap();
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            p::P_BODY,
            upstream_body,
            &mut collect_usage,
        )
        .unwrap();
        let mut challenges = Vec::new();
        let (mut status, mut body, mut retry, mut allow) = (None, Vec::new(), None, Vec::new());
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            p::P_END,
            &[],
            &mut |out| match out {
                PlaneOut::Respond { status: value } => status = Some(value),
                PlaneOut::Body(value) => body.extend_from_slice(value),
                PlaneOut::Header("retry-after", value) => retry = Some(value.to_vec()),
                PlaneOut::Header("allow", value) => allow.push(value.to_vec()),
                PlaneOut::Header("www-authenticate", value) => challenges.push(value.to_vec()),
                PlaneOut::Header("content-type", value) => assert_eq!(value, b"application/json"),
                PlaneOut::Header(name, _) => panic!("unexpected response field {name}"),
                out => collect_usage(out),
            },
        )
        .unwrap();
        port.end(session, &mut collect_usage).unwrap();
        assert_eq!(status, Some(expected));
        assert_eq!(usage.as_slice(), expected_usage);
        match (upstream_status, expected) {
            (400, 400) | (401, 401) | (405, 405) | (429, 429) => {
                // The far end's words, in the OpenAI caller's error object, never its own envelope.
                let far: Value = sonic_rs::from_slice(upstream_body).unwrap();
                let error: Value = sonic_rs::from_slice(&body).unwrap();
                assert_eq!(
                    error["error"]["message"].as_str(),
                    far["error"]["message"].as_str()
                );
                assert!(error["error"]["type"].as_str().is_some(), "{error:?}");
                assert_eq!(retry, Some(b"7".to_vec()));
            }
            (401 | 405 | 429, 502) => {
                let error: Value = sonic_rs::from_slice(&body).unwrap();
                assert_eq!(
                    error["error"]["message"].as_str(),
                    Some("invalid provider error envelope")
                );
                assert_eq!(retry, None);
            }
            _ => {}
        }
        if expected == 401 {
            assert_eq!(
                challenges,
                [b"Bearer".to_vec(), b"Basic realm=\"p\"".to_vec()]
            );
        } else {
            assert!(challenges.is_empty());
        }
        if expected == 405 {
            assert_eq!(allow, [b"GET, HEAD".to_vec(), Vec::new(), b"POST".to_vec()]);
        } else {
            assert!(allow.is_empty(), "unexpected Allow on {expected}");
        }
    }
}

#[test]
fn a_new_gemini_attempt_drops_the_previous_405_fields() {
    let host = Harness::admit(&busbar_plane_decisions::PLUGIN, FakeNeeds::new()).unwrap();
    let port = host.open_plane("gemini-allow-retry", b"{}").unwrap();
    let mut session = port.request(&request(), INPUT, &mut |_| {}).unwrap();
    let mut candidate = target();
    let mut head = Reply::new();
    head.put_pod(tag::H_STATUS, &U32Rec { value: 405, _r: 0 })
        .unwrap();
    let head_without_allow = head.len();
    head.put_pair(tag::PAIR, "Allow", b"GET").unwrap();
    for (attempt, head, last) in [
        (1, head.as_bytes(), p::P_ERROR),
        (2, &head.as_bytes()[..head_without_allow], p::P_END),
    ] {
        candidate.attempt = attempt;
        port.upstream(&mut session, &candidate, &mut |_| {})
            .unwrap();
        for (flags, bytes) in [
            (p::P_HEAD, head),
            (
                p::P_BODY,
                br#"{"error":{"message":"Method Not Allowed"}}"#.as_slice(),
            ),
        ] {
            port.piece(
                &mut session,
                p::FROM_UPSTREAM,
                0,
                flags,
                bytes,
                &mut |out| assert!(matches!(out, PlaneOut::Attempt { .. })),
            )
            .unwrap();
        }
        let mut status = None;
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            last,
            &[],
            &mut |out| match out {
                PlaneOut::Respond { status: value } => status = Some(value),
                PlaneOut::Header("allow", _) => panic!("Allow from the cut attempt"),
                _ => {}
            },
        )
        .unwrap();
        assert_eq!(status, (attempt == 2).then_some(405));
    }
    port.end(session, &mut |_| {}).unwrap();
}

#[test]
fn unsupported_profiles_and_questions_decline_without_upstream_bytes() {
    let host = Harness::admit(&busbar_plane_decisions::PLUGIN, FakeNeeds::new()).unwrap();
    let port = host.open_plane("gemini-declines", b"{}").unwrap();
    for (route, dialect, body, invalid) in [
        (
            4,
            "jev",
            INPUT,
            Some("an OpenAI Decisions request has no published mapping to a legacy Decisions dialect"),
        ),
        (
            1,
            "gemini-decisions",
            br#"{"model":"alias","state":"Evidence","questions":{"q":{"type":"noul","instructions":"Check"}}}"#,
            Some("a legacy Decisions ingress reaches only a member of its own dialect until the host selects an admission estimate per profile"),
        ),
        (
            4,
            "gemini-decisions",
            br#"{"model":"alias","input":"Evidence","questions":[{"type":"box","instructions":"Locate"}]}"#,
            Some("unsupported Gemini question type"),
        ),
        (4, "unknown-decisions", INPUT, None),
    ] {
        let mut req = request();
        req.route = route;
        req.path = if route == 1 { "/v1/systemone" } else { "/v1/decisions" };
        let mut session = port.request(&req, body, &mut |_| {}).unwrap();
        let mut candidate = target();
        candidate.protocol = dialect;
        let mut attempt_reason = None;
        port.upstream(&mut session, &candidate, &mut |out| match out {
            PlaneOut::Attempt { verdict, reason, .. } => {
                assert_eq!(verdict, p::ATT_DECLINE);
                attempt_reason = Some(reason.to_owned());
            }
            _ => panic!("declined candidate must emit no request bytes"),
        }).unwrap();
        assert_eq!(
            attempt_reason.as_deref(),
            Some(invalid.unwrap_or("the member speaks a dialect the decisions plane does not"))
        );
        let mut refusal = Reply::new();
        refusal.put_pod_tail(p::tag::REFUSAL, &p::RefusalRec {status: 503, code: 0}, b"exhausted").unwrap();
        let (mut status, mut response) = (None, Vec::new());
        port.piece(&mut session, p::FROM_CORE, 0, p::P_EXHAUSTED, refusal.as_bytes(), &mut |out| match out {
            PlaneOut::Respond { status: value } => status = Some(value),
            PlaneOut::Body(value) => response.extend_from_slice(value),
            _ => {}
        }).unwrap();
        assert_eq!(status, Some(if invalid.is_some() { 400 } else { 503 }));
        let response: Value = sonic_rs::from_slice(&response).unwrap();
        let envelope = if route == 1 { "detail" } else { "error" };
        assert_eq!(
            response[envelope]["message"].as_str(),
            Some(invalid.unwrap_or("exhausted"))
        );
        port.end(session, &mut |_| {}).unwrap();
    }
}

#[test]
fn exhaustion_preserves_core_refusal_after_any_prepared_attempt() {
    let host = Harness::admit(&busbar_plane_decisions::PLUGIN, FakeNeeds::new()).unwrap();
    let port = host.open_plane("gemini-exhaustion", b"{}").unwrap();
    let compatible = ("gemini-decisions", "gemini-decision-1", None);
    let wrong_model_reason = "Gemini Decisions requires upstream model gemini-decision-1";
    let wrong_model = (
        "gemini-decisions",
        "another-model",
        Some(wrong_model_reason),
    );
    let wrong_dialect = (
        "jev",
        "alias",
        Some("an OpenAI Decisions request has no published mapping to a legacy Decisions dialect"),
    );
    let foreign = (
        "unknown-decisions",
        "alias",
        Some("the member speaks a dialect the decisions plane does not"),
    );
    let core_reason = "upstream unavailable";
    let mut refusal = Reply::new();
    refusal
        .put_pod_tail(
            p::tag::REFUSAL,
            &p::RefusalRec {
                status: 503,
                code: 0,
            },
            core_reason.as_bytes(),
        )
        .unwrap();

    for (case, candidates, expected_status, expected_reason) in [
        (
            "prepared then declined",
            [compatible, wrong_model].as_slice(),
            503,
            core_reason,
        ),
        (
            "declined then prepared",
            [wrong_model, compatible].as_slice(),
            503,
            core_reason,
        ),
        (
            "only declined",
            [wrong_dialect, wrong_model, foreign].as_slice(),
            400,
            wrong_model_reason,
        ),
        ("only prepared", [compatible].as_slice(), 503, core_reason),
    ] {
        let mut session = port.request(&request(), INPUT, &mut |_| {}).unwrap();
        for (index, &(dialect, model, expected_decline)) in candidates.iter().enumerate() {
            let mut candidate = target();
            candidate.attempt = u32::try_from(index + 1).unwrap();
            candidate.protocol = dialect;
            candidate.member = model;
            let mut decline = None;
            let mut sent_body = false;
            port.upstream(&mut session, &candidate, &mut |out| match out {
                PlaneOut::Attempt {
                    verdict, reason, ..
                } => {
                    assert_eq!(verdict, p::ATT_DECLINE, "{case}");
                    decline = Some(reason.to_owned());
                }
                PlaneOut::UpBody(body) => sent_body = !body.is_empty(),
                PlaneOut::UpMethod(_) | PlaneOut::UpPath(_) | PlaneOut::Header(_, _) => {
                    assert!(
                        expected_decline.is_none(),
                        "{case}: declined request emitted a head"
                    );
                }
                _ => panic!("{case}: unexpected upstream output"),
            })
            .unwrap();
            assert_eq!(decline.as_deref(), expected_decline, "{case}");
            assert_eq!(sent_body, expected_decline.is_none(), "{case}");
            // A failed send before the response head yields no FROM_UPSTREAM pieces.
        }
        let mut status = None;
        let mut body = Vec::new();
        port.piece(
            &mut session,
            p::FROM_CORE,
            0,
            p::P_EXHAUSTED,
            refusal.as_bytes(),
            &mut |out| match out {
                PlaneOut::Respond { status: value } => status = Some(value),
                PlaneOut::Body(value) => body.extend_from_slice(value),
                PlaneOut::Usage { .. } => panic!("{case}: exhaustion billed usage"),
                _ => {}
            },
        )
        .unwrap();
        assert_eq!(status, Some(expected_status), "{case}");
        let response: Value = sonic_rs::from_slice(&body).unwrap();
        assert_eq!(
            response["error"]["message"].as_str(),
            Some(expected_reason),
            "{case}"
        );
        port.end(session, &mut |_| {}).unwrap();
    }
}

#[test]
fn cut_attempt_usage_is_emitted_before_the_next_attempt_resets_buffers() {
    let host = Harness::admit(&busbar_plane_decisions::PLUGIN, FakeNeeds::new()).unwrap();
    let port = host.open_plane("gemini-retry", b"{}").unwrap();
    let mut session = port.request(&request(), INPUT, &mut |_| {}).unwrap();
    for attempt in [1, 2] {
        let mut usage = Vec::new();
        let mut candidate = target();
        candidate.attempt = attempt;
        port.upstream(&mut session, &candidate, &mut |_| {})
            .unwrap();
        let mut head = Reply::new();
        head.put_pod(tag::H_STATUS, &U32Rec { value: 200, _r: 0 })
            .unwrap();
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            p::P_HEAD,
            head.as_bytes(),
            &mut |_| {},
        )
        .unwrap();
        let body = if attempt == 1 {
            br#"{"usage":{"total_input_tokens":17,"total_output_tokens":0,"total_tokens":1"#
                .as_slice()
        } else {
            ANSWER
        };
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            p::P_BODY,
            body,
            &mut |_| {},
        )
        .unwrap();
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            if attempt == 1 { p::P_ERROR } else { p::P_END },
            &[],
            &mut |out| {
                if let PlaneOut::Usage {
                    class,
                    amount,
                    scale,
                    source,
                } = out
                {
                    usage.push((class.to_owned(), amount, scale, source));
                }
            },
        )
        .unwrap();
        let input = if attempt == 1 { 17 } else { 31 };
        assert_eq!(
            usage,
            [
                ("input_tokens".to_owned(), input, 0, p::SRC_REPORTED),
                ("output_tokens".to_owned(), 0, 0, p::SRC_REPORTED),
            ]
        );
    }
    port.end(session, &mut |_| panic!("no third debit"))
        .unwrap();
}

/// The OpenAI Decisions error document (`#/$defs/ErrorResponse`: `type`, `message`, `param` and
/// `code` all required) the table's openai-decisions caller reads.
const OPENAI_SCHEMA: &[u8] = include_bytes!("vendor_spec/xdialect/openai-decisions.schema.json");

/// A Gemini far end's own error (`{"error":{"code":"safety","message":...}}`) is never the OpenAI
/// caller's answer: the caller reads OpenAI's error object, the far end's status and words
/// unchanged (engine loop 40269, e2e_xdialect_decisions openai-decisions->gemini-decisions
/// openai-error: "/error: \"type\" is a required property").
#[test]
fn an_openai_caller_reads_a_gemini_error_as_an_openai_error_object() {
    let words = "Request blocked due to safety violations (harmful content). Please modify your input and retry.";
    let far_error = format!(r#"{{"error":{{"code":"safety","message":"{words}"}}}}"#);
    let host = Harness::admit(&busbar_plane_decisions::PLUGIN, FakeNeeds::new()).unwrap();
    let port = host.open_plane("gemini-error-envelope", b"{}").unwrap();
    let mut session = port.request(&request(), INPUT, &mut |_| {}).unwrap();
    port.upstream(&mut session, &target(), &mut |_| {}).unwrap();
    let mut head = Reply::new();
    head.put_pod(tag::H_STATUS, &U32Rec { value: 400, _r: 0 })
        .unwrap();
    port.piece(
        &mut session,
        p::FROM_UPSTREAM,
        0,
        p::P_HEAD,
        head.as_bytes(),
        &mut |_| {},
    )
    .unwrap();
    port.piece(
        &mut session,
        p::FROM_UPSTREAM,
        0,
        p::P_BODY,
        far_error.as_bytes(),
        &mut |_| {},
    )
    .unwrap();
    let (mut status, mut body) = (None, Vec::new());
    port.piece(
        &mut session,
        p::FROM_UPSTREAM,
        0,
        p::P_END,
        &[],
        &mut |out| match out {
            PlaneOut::Respond { status: value } => status = Some(value),
            PlaneOut::Body(value) => body.extend_from_slice(value),
            _ => {}
        },
    )
    .unwrap();
    port.end(session, &mut |_| {}).unwrap();
    assert_eq!(status, Some(400));
    let error: Value = sonic_rs::from_slice(&body).unwrap();
    busbar_plugin_test::spec::schema(
        "openai-decisions.schema.json",
        OPENAI_SCHEMA,
        "#/$defs/ErrorResponse",
    )
    .expect("the OpenAI error schema compiles")
    .check(&error)
    .unwrap_or_else(|why| {
        panic!(
            "not an OpenAI error object: {why}; read {}",
            String::from_utf8_lossy(&body)
        )
    });
    assert_eq!(
        error["error"]["type"].as_str(),
        Some("invalid_request_error")
    );
    assert_eq!(error["error"]["message"].as_str(), Some(words));
}
