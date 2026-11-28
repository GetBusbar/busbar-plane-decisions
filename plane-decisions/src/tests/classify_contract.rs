//! The classify contract the site promises (`/busbar/decisions/v1/classify`): 2 to 32 tiers, a
//! checked answer, and the units a success bills. Every refusal sits beside its accepted neighbour.
//! The plane's docs state no probability-sum tolerance, so only structural checks are asserted.
use busbar_plugin_sdk::fail::refused;
use busbar_plugin_sdk::json::{JsonContainerTrait, JsonValueTrait, Value};
use busbar_plugin_sdk::plane as p;
use busbar_plugin_sdk::records::{tag, Reply, U32Rec, Writer};
use busbar_plugin_test::suites::{harness::Harness, PlaneIn};
use busbar_plugin_test::{FakeNeeds, PlaneOut, PortError, TargetIn};

use crate::dialect::{self, classify_answer, classify_request};
use crate::driven::tail;
use crate::ir::classify::{Request, PATH};
use crate::reading::{FarEndReading, Source, Units};

fn body(tiers: &[String]) -> Vec<u8> {
    let list = tiers
        .iter()
        .map(|t| format!(r#"{{"label":"{t}","description":"d"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"{{"version":1,"model":"classifier","messages":[{{"role":"user","text":"hi"}}],"tiers":[{list}]}}"#
    )
    .into_bytes()
}

fn named(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("t{i:02}")).collect()
}

fn request(n: usize) -> Result<Request, &'static str> {
    Request::parse(&body(&named(n)))
}

fn normalize(r: &Request, answer: &str) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    classify_answer(dialect::DIALECT_JEV, r, answer.as_bytes(), &mut out).map(|()| out)
}

fn answer(choice: &str, probabilities: &str) -> String {
    format!(
        r#"{{"answers":{{"complexity":{{"type":"choice","choice":"{choice}","probabilities":{probabilities}}}}}}}"#
    )
}

#[test]
fn the_path_is_the_versioned_classify_route() {
    assert_eq!(PATH, "/busbar/decisions/v1/classify");
}

#[test]
fn classify_rewrites_keep_the_upstream_request_and_normalized_answer_in_sync() {
    let harness = Harness::admit(&crate::PLUGIN, FakeNeeds::new()).unwrap();
    let port = harness.open_plane("classify-rewrite", b"{}").unwrap();
    let req = PlaneIn {
        route: 3,
        flags: p::RQ_PROJECT,
        auth: 1,
        method: "POST",
        path: PATH,
        query: "",
        headers: &[],
        identity: &[],
        request_id: 1,
        carrier: 0,
        work: "",
        ticket_record: &[],
    };
    let target = TargetIn {
        attempt: 1,
        flags: 0,
        protocol: "jev",
        member: "provider-classifier",
        base_path: "",
        upstream: "https://classifier.example",
        provider: "fixture",
        params: &[],
        admission: &[],
    };
    let original = br#"{"version":1,"model":"classifier","messages":[{"role":"user","text":"Summarize the note"}],"tiers":[{"label":"short","description":"A short task"},{"label":"detailed","description":"A task requiring detail"}]}"#;
    let short = busbar_plugin_sdk::json::json!({"label": "short", "description": "A short task"});
    let multi_step = busbar_plugin_sdk::json::json!({"label": "multi-step", "description": "A task with several steps"});
    let mut head = Reply::new();
    head.put_pod(tag::H_STATUS, &U32Rec { value: 200, _r: 0 })
        .unwrap();

    for (tiers, accepted, question, tier) in [
        (
            busbar_plugin_sdk::json::json!([short, multi_step.clone()]),
            true,
            "Rewrite the note",
            "multi-step",
        ),
        (
            busbar_plugin_sdk::json::json!([multi_step]),
            false,
            "Summarize the note",
            "detailed",
        ),
    ] {
        let rewrite = busbar_plugin_sdk::json::to_vec(&busbar_plugin_sdk::json::json!({
            "messages": [{"role": "user", "content": {
                "version": 1,
                "messages": [{"role": "user", "text": "Rewrite the note"}],
                "tiers": tiers,
            }}],
            "tools": [],
        }))
        .unwrap();
        let mut session = port.request(&req, original, &mut |_| {}).unwrap();
        let result = port.rewrite(&mut session, &rewrite, &mut |_| {});
        if accepted {
            result.unwrap();
        } else {
            assert!(matches!(
                result,
                Err(PortError::Refused {
                    code: refused::R_INVALID,
                    ..
                })
            ));
        }

        let mut sent = Vec::new();
        port.upstream(&mut session, &target, &mut |out| {
            if let PlaneOut::UpBody(bytes) = out {
                sent.extend_from_slice(bytes);
            }
        })
        .unwrap();
        let sent: Value = busbar_plugin_sdk::json::parse(&sent).unwrap();
        assert_eq!(sent["model"].as_str(), Some("provider-classifier"));
        assert_eq!(sent["state"][0]["text"].as_str(), Some(question));
        let criteria = &sent["questions"]["complexity"]["criteria"];
        assert!(criteria[tier].as_str().is_some());
        assert_eq!(criteria["multi-step"].as_str().is_some(), accepted);
        assert_eq!(criteria["detailed"].as_str().is_some(), !accepted);

        let probabilities = format!(r#"{{"{tier}":0.75,"short":0.25}}"#);
        let provider_answer = answer(tier, &probabilities);
        let (mut status, mut response) = (None, Vec::new());
        for (flags, bytes) in [
            (p::P_HEAD, head.as_bytes()),
            (p::P_BODY, provider_answer.as_bytes()),
            (p::P_END, &[]),
        ] {
            port.piece(
                &mut session,
                p::FROM_UPSTREAM,
                0,
                flags,
                bytes,
                &mut |out| match out {
                    PlaneOut::Respond { status: value } => status = Some(value),
                    PlaneOut::Body(bytes) => response.extend_from_slice(bytes),
                    _ => {}
                },
            )
            .unwrap();
        }
        assert_eq!(status, Some(200));
        let response: Value = busbar_plugin_sdk::json::parse(&response).unwrap();
        assert_eq!(response["label"].as_str(), Some(tier));
        assert_eq!(response["probabilities"][tier].as_f64(), Some(0.75));
        assert_eq!(response["probabilities"]["short"].as_f64(), Some(0.25));
        port.end(session, &mut |_| {}).unwrap();
    }
}

#[test]
fn tier_count_is_two_to_thirty_two() {
    assert!(request(1).is_err(), "1 tier is refused");
    assert!(request(2).is_ok(), "2 tiers are accepted");
    assert!(request(32).is_ok(), "32 tiers are accepted");
    assert!(request(33).is_err(), "33 tiers are refused");
    assert!(request(0).is_err(), "no tiers is refused");
}

#[test]
fn a_duplicate_or_empty_tier_name_is_refused() {
    assert!(Request::parse(&body(&["a".into(), "b".into()])).is_ok());
    assert!(Request::parse(&body(&["a".into(), "a".into()])).is_err());
    assert!(Request::parse(&body(&["a".into(), String::new()])).is_err());
}

#[test]
fn a_valid_answer_is_normalized_and_each_malformed_one_is_not() {
    let r = request(2).unwrap();
    let ok = answer("t00", r#"{"t00":0.75,"t01":0.25}"#);
    let out = normalize(&r, &ok).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains(r#""label":"t00""#));
    // Each malformed neighbour of the accepted answer above.
    for (why, bad) in [
        ("missing", answer("t00", r#"{"t00":0.75}"#)),
        ("negative", answer("t00", r#"{"t00":1,"t01":-0.0000001}"#)),
        (
            "not a number",
            answer("t00", r#"{"t00":"0.75","t01":0.25}"#),
        ),
        ("null member", answer("t00", r#"{"t00":0.75,"t01":null}"#)),
        (
            "more than the tiers",
            answer("t00", r#"{"t00":0.5,"t01":0.25,"t02":0.25}"#),
        ),
        ("fewer than the tiers", answer("t00", r#"{"t00":1.0}"#)),
        ("not an object", answer("t00", "[0.75,0.25]")),
        ("unknown label", answer("zzz", r#"{"t00":0.75,"t01":0.25}"#)),
    ] {
        assert!(normalize(&r, &bad).is_err(), "{why} must be malformed");
    }
}

#[test]
fn thirty_two_tiers_need_all_thirty_two_probabilities() {
    let r = request(32).unwrap();
    let full = |n: usize| {
        let share = 1.0 / 32.0;
        let members = (0..n)
            .map(|i| format!(r#""t{i:02}":{share}"#))
            .collect::<Vec<_>>()
            .join(",");
        answer("t00", &format!("{{{members}}}"))
    };
    assert!(normalize(&r, &full(32)).is_ok());
    assert!(normalize(&r, &full(31)).is_err());
}

fn read(dialect: u32, answer: &str) -> FarEndReading {
    let mut reading = FarEndReading::for_dialect(dialect);
    reading.piece(answer.as_bytes());
    reading
}

fn counts(answer: &str) -> [Option<Units>; 4] {
    read(dialect::DIALECT_JEV, answer)
        .counts(Some(200))
        .unwrap()
}

#[test]
fn an_omitted_count_is_absent_and_bills_no_decision() {
    let [decision, input, output, fee] = counts(r#"{"answers":{}}"#);
    let decision = decision.unwrap();
    assert_eq!(decision.class, tail::CLASS_DECISION_INDEX);
    assert_eq!((decision.source, decision.amount), (Source::Absent, 0));
    assert!(input.is_none() && output.is_none());
    assert_eq!(fee.unwrap().class, tail::CLASS_FEE_INDEX);
}

#[test]
fn a_reported_count_and_the_token_classes_are_recorded() {
    let [decision, input, output, _] =
        counts(r#"{"answers":{},"usage":{"units":1,"input_tokens":12,"output_tokens":3}}"#);
    let decision = decision.unwrap();
    assert_eq!((decision.source, decision.amount), (Source::Reported, 1));
    let input = input.unwrap();
    assert_eq!(input.class, tail::CLASS_INPUT_TOKENS_INDEX);
    assert_eq!(input.amount, 12);
    let output = output.unwrap();
    assert_eq!(output.class, tail::CLASS_OUTPUT_TOKENS_INDEX);
    assert_eq!(output.amount, 3);
}

#[test]
fn a_failed_answer_bills_nothing() {
    let reading = read(dialect::DIALECT_JEV, r#"{"error":"boom"}"#);
    assert_eq!(reading.counts(Some(500)).unwrap(), [None; 4]);
    assert_eq!(
        read(dialect::DIALECT_JEV, r#"{"error":"boom"}"#)
            .counts(Some(200))
            .unwrap(),
        [None; 4]
    );
}

// openai-decisions: the classify route over OpenAI's Decisions wire. Each case first asserts the
// line of the pinned reference it rests on (`vendor_spec/openai-create-decision.md`, DD-1's pin).

const OPENAI_REFERENCE: &str =
    include_str!("../../../plane-decisions-plugin/tests/vendor_spec/openai-create-decision.md");

/// Asserts that line `line` (1-based) of the pinned OpenAI reference holds `text`.
fn pinned(line: usize, text: &str) {
    let found = OPENAI_REFERENCE.lines().nth(line - 1).unwrap_or_default();
    assert!(
        found.contains(text),
        "pinned reference line {line} is {found:?}, not {text:?}"
    );
}

fn openai(choice: &str, confidence: &str, probabilities: &str) -> String {
    format!(
        r#"{{"answers":[{{"type":"choice","name":"complexity","choice":{choice},"confidence":{confidence},"probabilities":{probabilities}}}],"model":"gpt-6-luna","usage":{{"input_tokens":12,"output_tokens":3,"total_tokens":15}}}}"#
    )
}

const PUBLISHED_PROBABILITIES: &str =
    r#"[{"value":"t01","probability":0.25},{"value":"t00","probability":0.75}]"#;

fn normalize_openai(r: &Request, answer: &str) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    classify_answer(dialect::DIALECT_OPENAI, r, answer.as_bytes(), &mut out).map(|()| out)
}

#[test]
fn openai_request_is_input_messages_and_one_choice_question() {
    pinned(463, "`Choice object { choices, instructions, type, name }`");
    pinned(467, "`choices: array of object { value, description }`");
    pinned(
        469,
        "Provide between 2 and 255 choices. Each choice must be unique.",
    );
    pinned(507, "`type: \"choice\" (default: \"choice\")`");
    pinned(111, "`role: \"user\" (default: \"user\")`");
    pinned(223, "`role: \"assistant\" (default: \"assistant\")`");
    let r = Request::parse(
        br#"{"version":1,"model":"classifier","messages":[{"role":"assistant","text":"hello"},{"role":"user","text":"hi"}],"tiers":[{"label":"t00","description":"d"},{"label":"t01","description":"e"}]}"#,
    )
    .unwrap();
    let mut out = Vec::new();
    classify_request(dialect::DIALECT_OPENAI, &r, Some("gpt-6-luna"), &mut out)
        .expect("an OpenAI Decisions writer renders every classify request");
    let instructions = "Select the tier that best describes the complexity of the latest user request, using preceding messages only as context.";
    let expected = format!(
        r#"{{"input":[{{"content":"hello","role":"assistant","type":"message"}},{{"content":"hi","role":"user","type":"message"}}],"model":"gpt-6-luna","questions":[{{"choices":[{{"description":"{{\"description\":\"d\",\"examples\":[]}}","value":"t00"}},{{"description":"{{\"description\":\"e\",\"examples\":[]}}","value":"t01"}}],"instructions":"{instructions}","name":"complexity","type":"choice"}}]}}"#
    );
    assert_eq!(String::from_utf8(out).unwrap(), expected);
    // Without an upstream model the caller's own is sent.
    let mut caller = Vec::new();
    classify_request(dialect::DIALECT_OPENAI, &r, None, &mut caller)
        .expect("an OpenAI Decisions writer renders every classify request");
    assert!(String::from_utf8(caller)
        .unwrap()
        .contains(r#""model":"classifier""#));
}

#[test]
fn openai_tiers_fit_the_published_choice_bounds() {
    pinned(469, "Provide between 2 and 255 choices.");
    // 2 to 32 tiers is inside OpenAI's 2 to 255 unique choices.
    for n in [2, 32] {
        let r = request(n).unwrap();
        let mut out = Vec::new();
        classify_request(dialect::DIALECT_OPENAI, &r, None, &mut out)
            .expect("an OpenAI Decisions writer renders every classify request");
        let sent: busbar_plugin_sdk::json::Value = busbar_plugin_sdk::json::parse(&out).unwrap();
        let choices = sent["questions"][0]["choices"].as_array().unwrap().len();
        assert_eq!(choices, n);
    }
}

#[test]
fn openai_published_choice_answer_is_normalized() {
    pinned(617, "`Choice object { choice, confidence, name, 2 more }`");
    pinned(619, "`choice: string or boolean`");
    pinned(629, "`confidence: number`");
    pinned(
        635,
        "`probabilities: array of object { probability, value }`",
    );
    let r = request(2).unwrap();
    let ok = openai(r#""t00""#, "0.75", PUBLISHED_PROBABILITIES);
    assert_eq!(
        String::from_utf8(normalize_openai(&r, &ok).unwrap()).unwrap(),
        r#"{"confidence":0.75,"label":"t00","probabilities":{"t00":0.75,"t01":0.25},"schema":"openai-choice-v1","source":"openai-decisions","version":1}"#
    );
    // An absent or null confidence stays null; absent probabilities stay null.
    let bare = r#"{"answers":[{"type":"choice","name":"complexity","choice":"t01"}]}"#;
    assert_eq!(
        String::from_utf8(normalize_openai(&r, bare).unwrap()).unwrap(),
        r#"{"confidence":null,"label":"t01","probabilities":null,"schema":"openai-choice-v1","source":"openai-decisions","version":1}"#
    );
}

#[test]
fn openai_each_unsupported_answer_is_refused() {
    pinned(599, "A refusal has `type: \"refusal\"`");
    pinned(687, "`Refusal object { name, type }`");
    pinned(695, "`type: \"refusal\" (default: \"refusal\")`");
    pinned(619, "`choice: string or boolean`");
    pinned(641, "`value: string or boolean`");
    pinned(651, "`type: \"choice\" (default: \"choice\")`");
    let r = request(2).unwrap();
    let wrap = |answers: &str| format!(r#"{{"answers":{answers}}}"#);
    let good = r#"{"type":"choice","choice":"t00","confidence":0.75,"probabilities":[{"value":"t00","probability":0.75},{"value":"t01","probability":0.25}]}"#;
    assert!(normalize_openai(&r, &wrap(&format!("[{good}]"))).is_ok());
    for (why, bad) in [
        (
            "a refusal answer",
            wrap(r#"[{"type":"refusal","name":"complexity"}]"#),
        ),
        (
            "a boolean choice",
            wrap(r#"[{"type":"choice","choice":true,"confidence":1}]"#),
        ),
        ("a second answer", wrap(&format!("[{good},{good}]"))),
        ("no answer", wrap("[]")),
        ("answers not an array", wrap(good)),
        ("answers absent", "{}".to_string()),
        (
            "a predicate answer",
            wrap(r#"[{"type":"predicate","probability":0.5}]"#),
        ),
        (
            "a label of no tier",
            wrap(r#"[{"type":"choice","choice":"zzz","confidence":1}]"#),
        ),
        (
            "a numeric choice",
            wrap(r#"[{"type":"choice","choice":0,"confidence":1}]"#),
        ),
        (
            "confidence above one",
            openai(r#""t00""#, "1.5", PUBLISHED_PROBABILITIES),
        ),
        (
            "confidence below zero",
            openai(r#""t00""#, "-0.5", PUBLISHED_PROBABILITIES),
        ),
        (
            "confidence a string",
            openai(r#""t00""#, r#""0.75""#, PUBLISHED_PROBABILITIES),
        ),
        (
            "a tier left out of the probabilities",
            openai(r#""t00""#, "0.75", r#"[{"value":"t00","probability":1}]"#),
        ),
        (
            "a tier named twice",
            openai(
                r#""t00""#,
                "0.75",
                r#"[{"value":"t00","probability":0.5},{"value":"t00","probability":0.5}]"#,
            ),
        ),
        (
            "a value of no tier",
            openai(
                r#""t00""#,
                "0.75",
                r#"[{"value":"t00","probability":0.75},{"value":"zzz","probability":0.25}]"#,
            ),
        ),
        (
            "a boolean probability value",
            openai(
                r#""t00""#,
                "0.75",
                r#"[{"value":"t00","probability":0.75},{"value":true,"probability":0.25}]"#,
            ),
        ),
        (
            "probabilities not summing to one",
            openai(
                r#""t00""#,
                "0.75",
                r#"[{"value":"t00","probability":0.75},{"value":"t01","probability":0.5}]"#,
            ),
        ),
        (
            "a choice the probabilities contradict",
            openai(
                r#""t00""#,
                "0.75",
                r#"[{"value":"t00","probability":0.25},{"value":"t01","probability":0.75}]"#,
            ),
        ),
        (
            "a probability that is a string",
            openai(
                r#""t00""#,
                "0.75",
                r#"[{"value":"t00","probability":"0.75"},{"value":"t01","probability":0.25}]"#,
            ),
        ),
        (
            "probabilities as an object",
            openai(r#""t00""#, "0.75", r#"{"t00":0.75,"t01":0.25}"#),
        ),
    ] {
        assert!(normalize_openai(&r, &bad).is_err(), "{why} must be refused");
    }
}

#[test]
fn openai_usage_bills_tokens_as_reported_with_no_decision_floor() {
    pinned(629, "`confidence: number`");
    let answer =
        r#"{"answers":[],"usage":{"input_tokens":12,"output_tokens":3,"total_tokens":15}}"#;
    let [decision, input, output, fee] = read(dialect::DIALECT_OPENAI, answer)
        .counts(Some(200))
        .unwrap();
    assert!(decision.is_none() && fee.is_none(), "no decision, no fee");
    let input = input.unwrap();
    assert_eq!(input.class, tail::CLASS_INPUT_TOKENS_INDEX);
    assert_eq!((input.source, input.amount), (Source::Reported, 12));
    let output = output.unwrap();
    assert_eq!(output.class, tail::CLASS_OUTPUT_TOKENS_INDEX);
    assert_eq!((output.source, output.amount), (Source::Reported, 3));
}

fn normalize_gemini(r: &Request, answer: &str) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    classify_answer(dialect::DIALECT_GEMINI, r, answer.as_bytes(), &mut out).map(|()| out)
}

/// Card DECISIONS-IR-S3-S1: a classify request is rendered as Gemini's native request (google
/// guide: `model` is `gemini-decision-1`, `input` is `Content[]`, `questions` a map of `Question`
/// whose `choice` criteria are a map of strings). The window is one text part and the choice
/// question has the tiers in label order, each the decision option text `{value, description}`.
#[test]
fn gemini_request_is_one_text_part_and_one_choice_question() {
    let r = Request::parse(
        br#"{"version":1,"model":"classifier","messages":[{"role":"user","text":"earlier"},{"role":"user","text":"hi"}],"tiers":[{"label":"t01","description":"e","examples":["x"]},{"label":"t00","description":"d"}]}"#,
    )
    .unwrap();
    let mut out = Vec::new();
    classify_request(
        dialect::DIALECT_GEMINI,
        &r,
        Some("gemini-decision-1"),
        &mut out,
    )
    .expect("a user-only window is rendered for gemini-decision-1");
    let instructions = "Select the tier that best describes the complexity of the JSON field latest_user_request, using the context array only as background.";
    let expected = format!(
        r#"{{"model":"gemini-decision-1","input":[{{"type":"text","text":"{{\"context\":[\"earlier\"],\"latest_user_request\":\"hi\"}}"}}],"questions":{{"q000":{{"instructions":"{instructions}","type":"choice","criteria":{{"c000":"{{\"value\":\"t00\",\"description\":\"{{\\\"description\\\":\\\"d\\\",\\\"examples\\\":[]}}\"}}","c001":"{{\"value\":\"t01\",\"description\":\"{{\\\"description\\\":\\\"e\\\",\\\"examples\\\":[\\\"x\\\"]}}\"}}"}}}}}}}}"#
    );
    assert_eq!(String::from_utf8(out).unwrap(), expected);
    // Each criterion is a JSON text: the option's value is the tier label, its description the
    // criterion text the OpenAI writer sends.
    let sent: busbar_plugin_sdk::json::Value =
        busbar_plugin_sdk::json::parse_str(&expected).unwrap();
    let option: busbar_plugin_sdk::json::Value = busbar_plugin_sdk::json::parse_str(
        sent["questions"]["q000"]["criteria"]["c001"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(option["value"].as_str(), Some("t01"));
    assert_eq!(
        option["description"].as_str(),
        Some(r#"{"description":"e","examples":["x"]}"#)
    );
}

#[test]
fn gemini_keeps_turns_distinct_when_their_text_joins_identically() {
    let first = "a\"\\\n\u{1}雪";
    let first_two = format!("{first}b");
    let joined = format!("{first_two}c");
    for window in [
        &[first, "b", "c"][..],
        &[first_two.as_str(), "c"][..],
        &[first, "bc"][..],
        &["", first_two.as_str(), "c"][..],
        &["a", "\"\\\n\u{1}雪bc"][..],
    ] {
        assert_eq!(window.concat(), joined);
        let (latest, context) = window.split_last().unwrap();
        let messages: Vec<_> = window
            .iter()
            .map(|text| busbar_plugin_sdk::json::json!({"role": "user", "text": text}))
            .collect();
        let body = busbar_plugin_sdk::json::json!({
            "version": 1,
            "model": "gemini-decision-1",
            "messages": messages,
            "tiers": [
                {"label": "easy", "description": "A simple request"},
                {"label": "hard", "description": "A complex request"}
            ]
        });
        let request = Request::parse(&busbar_plugin_sdk::json::to_vec(&body).unwrap()).unwrap();
        let mut out = Vec::new();
        classify_request(dialect::DIALECT_GEMINI, &request, None, &mut out).unwrap();

        let sent: Value = busbar_plugin_sdk::json::parse(&out).unwrap();
        let parts = sent["input"].as_array().unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0]["type"].as_str(), Some("text"));
        let text = parts[0]["text"].as_str().unwrap();
        let prompt: Value = busbar_plugin_sdk::json::parse_str(text).unwrap();
        assert_eq!(
            prompt,
            busbar_plugin_sdk::json::json!({"context": context, "latest_user_request": latest})
        );
    }
}

/// The caller's model is sent where the member names no upstream model, and Gemini's requests
/// are for `gemini-decision-1` alone: any other model is refused, nothing written. Gemini's input
/// has no role, so a window with an assistant turn is refused, never sent as the user's.
#[test]
fn gemini_refuses_another_model_and_an_assistant_turn() {
    let r = request(2).unwrap();
    let mut out = Vec::new();
    assert_eq!(
        classify_request(dialect::DIALECT_GEMINI, &r, None, &mut out),
        Err("Gemini Decisions requires upstream model gemini-decision-1")
    );
    assert_eq!(
        classify_request(dialect::DIALECT_GEMINI, &r, Some("gemini-pro"), &mut out),
        Err("Gemini Decisions requires upstream model gemini-decision-1")
    );
    assert!(out.is_empty());
    let assisted = Request::parse(
        br#"{"version":1,"model":"gemini-decision-1","messages":[{"role":"assistant","text":"hello"},{"role":"user","text":"hi"}],"tiers":[{"label":"t00","description":"d"},{"label":"t01","description":"e"}]}"#,
    )
    .unwrap();
    assert_eq!(
        classify_request(dialect::DIALECT_GEMINI, &assisted, None, &mut out),
        Err(
            "Gemini Decisions input carries no role: a classify window with an assistant message has no gemini-decisions request"
        )
    );
    assert!(out.is_empty());
    let own = Request::parse(
        br#"{"version":1,"model":"gemini-decision-1","messages":[{"role":"user","text":"hi"}],"tiers":[{"label":"t00","description":"d"},{"label":"t01","description":"e"}]}"#,
    )
    .unwrap();
    classify_request(dialect::DIALECT_GEMINI, &own, None, &mut out)
        .expect("the caller's own gemini-decision-1 is sent");
    assert_eq!(
        out,
        br#"{"model":"gemini-decision-1","input":[{"type":"text","text":"hi"}],"questions":{"q000":{"instructions":"Select the tier that best describes the complexity of the latest user request, using preceding messages only as context.","type":"choice","criteria":{"c000":"{\"value\":\"t00\",\"description\":\"{\\\"description\\\":\\\"d\\\",\\\"examples\\\":[]}\"}","c001":"{\"value\":\"t01\",\"description\":\"{\\\"description\\\":\\\"e\\\",\\\"examples\\\":[]}\"}"}}}}"#
    );
}

/// Gemini's `choice` answer (google guide: `choice`, `probabilities`, `confidence`, under the
/// question's key) is read back by criterion key into the tier labels.
#[test]
fn gemini_choice_answer_is_normalized() {
    let r = request(2).unwrap();
    let ok = r#"{"answers":{"q000":{"type":"choice","choice":"c001","confidence":0.75,"probabilities":{"c000":0.25,"c001":0.75}}},"usage":{"total_input_tokens":12,"total_output_tokens":0,"total_tokens":12}}"#;
    assert_eq!(
        String::from_utf8(normalize_gemini(&r, ok).unwrap()).unwrap(),
        r#"{"confidence":0.75,"label":"t01","probabilities":{"t00":0.25,"t01":0.75},"schema":"gemini-choice-v1","source":"gemini-decisions","version":1}"#
    );
}

#[test]
fn gemini_each_unsupported_answer_is_refused() {
    let r = request(2).unwrap();
    let wrap = |answer: &str| format!(r#"{{"answers":{{"q000":{answer}}}}}"#);
    let good = r#"{"type":"choice","choice":"c000","confidence":0.75,"probabilities":{"c000":0.75,"c001":0.25}}"#;
    assert!(normalize_gemini(&r, &wrap(good)).is_ok());
    for (why, bad) in [
        (
            "a second answer",
            format!(r#"{{"answers":{{"q000":{good},"q001":{good}}}}}"#),
        ),
        ("another key", format!(r#"{{"answers":{{"q001":{good}}}}}"#)),
        ("no answers", r#"{"usage":{}}"#.to_owned()),
        (
            "a noul answer",
            wrap(r#"{"type":"noul","noul":0.5,"confidence":0.5}"#),
        ),
        (
            "a label, not a key",
            wrap(
                r#"{"type":"choice","choice":"t00","confidence":0.75,"probabilities":{"c000":0.75,"c001":0.25}}"#,
            ),
        ),
        (
            "an unknown key",
            wrap(
                r#"{"type":"choice","choice":"c002","confidence":0.75,"probabilities":{"c000":0.75,"c001":0.25}}"#,
            ),
        ),
        (
            "no confidence",
            wrap(r#"{"type":"choice","choice":"c000","probabilities":{"c000":0.75,"c001":0.25}}"#),
        ),
        (
            "a confidence above one",
            wrap(
                r#"{"type":"choice","choice":"c000","confidence":1.5,"probabilities":{"c000":0.75,"c001":0.25}}"#,
            ),
        ),
        (
            "no probabilities",
            wrap(r#"{"type":"choice","choice":"c000","confidence":0.75}"#),
        ),
        (
            "a missing key",
            wrap(
                r#"{"type":"choice","choice":"c000","confidence":0.75,"probabilities":{"c000":1.0}}"#,
            ),
        ),
        (
            "a foreign key",
            wrap(
                r#"{"type":"choice","choice":"c000","confidence":0.75,"probabilities":{"c000":0.75,"c009":0.25}}"#,
            ),
        ),
        (
            "unnormalized",
            wrap(
                r#"{"type":"choice","choice":"c000","confidence":0.75,"probabilities":{"c000":0.75,"c001":0.75}}"#,
            ),
        ),
        (
            "a contradicted choice",
            wrap(
                r#"{"type":"choice","choice":"c001","confidence":0.75,"probabilities":{"c000":0.75,"c001":0.25}}"#,
            ),
        ),
        (
            "an error",
            format!(r#"{{"answers":{{"q000":{good}}},"error":{{"message":"m","code":"safety"}}}}"#),
        ),
    ] {
        assert!(
            normalize_gemini(&r, &bad).is_err(),
            "{why} is accepted: {bad}"
        );
    }
}
