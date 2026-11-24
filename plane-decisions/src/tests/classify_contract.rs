//! The classify contract the site promises (`/busbar/decisions/v1/classify`): 2 to 32 tiers, a
//! checked answer, and the units a success bills. Every refusal sits beside its accepted neighbour.
//! The plane's docs state no probability-sum tolerance, so only structural checks are asserted.
use crate::classification::{Request, PATH};
use crate::driven::tail;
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
    r.normalize(answer.as_bytes(), tail::DIALECT_JEV, &mut out)
        .map(|()| out)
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
        ("negative", answer("t00", r#"{"t00":1.25,"t01":-0.25}"#)),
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
    read(tail::DIALECT_JEV, answer).counts(Some(200)).unwrap()
}

#[test]
fn an_omitted_count_bills_one_decision() {
    let [decision, input, output, fee] = counts(r#"{"answers":{}}"#);
    let decision = decision.unwrap();
    assert_eq!(decision.class, tail::CLASS_DECISION_INDEX);
    assert_eq!((decision.source, decision.amount), (Source::Floor, 1));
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
    let reading = read(tail::DIALECT_JEV, r#"{"error":"boom"}"#);
    assert_eq!(reading.counts(Some(500)).unwrap(), [None; 4]);
    assert_eq!(
        read(tail::DIALECT_JEV, r#"{"error":"boom"}"#)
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
    r.normalize(answer.as_bytes(), tail::DIALECT_OPENAI, &mut out)
        .map(|()| out)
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
    r.provider_body(tail::DIALECT_OPENAI, Some("gpt-6-luna"), &mut out);
    let instructions = "Select the tier that best describes the complexity of the latest user request, using preceding messages only as context.";
    let expected = format!(
        r#"{{"input":[{{"content":"hello","role":"assistant","type":"message"}},{{"content":"hi","role":"user","type":"message"}}],"model":"gpt-6-luna","questions":[{{"choices":[{{"description":"{{\"description\":\"d\",\"examples\":[]}}","value":"t00"}},{{"description":"{{\"description\":\"e\",\"examples\":[]}}","value":"t01"}}],"instructions":"{instructions}","name":"complexity","type":"choice"}}]}}"#
    );
    assert_eq!(String::from_utf8(out).unwrap(), expected);
    // Without an upstream model the caller's own is sent.
    let mut caller = Vec::new();
    r.provider_body(tail::DIALECT_OPENAI, None, &mut caller);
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
        r.provider_body(tail::DIALECT_OPENAI, None, &mut out);
        use sonic_rs::JsonContainerTrait;
        let sent: sonic_rs::Value = sonic_rs::from_slice(&out).unwrap();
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
                r#"[{"value":"t00","probability":0.75},{"value":"t01","probability":0.125},{"value":"zzz","probability":0.125}]"#,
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
    let [decision, input, output, fee] = read(tail::DIALECT_OPENAI, answer)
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

/// A hook's accepted classification document drives both the provider request and answer check.
/// An invalid replacement must refuse without changing the previously accepted request.
#[test]
fn classification_rewrite_refreshes_the_adapter_and_refuses_invalid_documents() {
    use busbar_plugin_abi::{
        fail::refused,
        plane as p,
        records::{tag, Reply, U32Rec, Writer},
    };
    use busbar_plugin_test::{
        suites::{harness::Harness, PlaneIn},
        FakeNeeds, PlaneOut, PortError, TargetIn,
    };

    let host = Harness::admit(&crate::PLUGIN, FakeNeeds::new()).unwrap();
    let port = host.open_plane("classification-rewrite", b"{}").unwrap();
    let req = PlaneIn {
        route: 3,
        flags: 0,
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
        dialect: "jev",
        model: "upstream-classifier",
        base_path: "",
        upstream: "https://example.invalid",
        provider: "fixture",
        params: &[],
        admission: &[],
    };
    let original = body(&named(2));
    let replacement = br#"{"version":1,"model":"classifier","messages":[{"role":"user","text":"Sort these books"}],"tiers":[{"label":"easy","description":"Simple request"},{"label":"hard","description":"Complex request"}]}"#;
    let envelope = |document: &[u8]| {
        sonic_rs::to_vec(&sonic_rs::json!({
            "messages": [{"role": "user", "content": std::str::from_utf8(document).unwrap()}],
            "tools": [],
        }))
        .unwrap()
    };
    for reject_invalid in [false, true] {
        let mut session = port.request(&req, &original, &mut |_| {}).unwrap();
        port.rewrite(&mut session, &envelope(replacement), &mut |_| {})
            .unwrap();
        if reject_invalid {
            for invalid in [br#"{"version":1,"tiers":[]}"#.as_slice(), br#"{"version":2,"model":"classifier","messages":[{"role":"user","text":"hi"}],"tiers":[{"label":"a","description":"d"},{"label":"b","description":"d"}]}"#.as_slice()] {
                assert!(matches!(port.rewrite(&mut session, &envelope(invalid), &mut |_| {}),
                    Err(PortError::Refused {code: refused::R_INVALID, ..})));
            }
        }
        let mut sent = Vec::new();
        port.upstream(&mut session, &target, &mut |out| {
            if let PlaneOut::UpBody(bytes) = out {
                sent.extend_from_slice(bytes);
            }
        })
        .unwrap();
        let mut expected = Vec::new();
        Request::parse(replacement).unwrap().provider_body(
            tail::DIALECT_JEV,
            Some(target.model),
            &mut expected,
        );
        assert_eq!(
            sent, expected,
            "the accepted replacement survives invalid rewrites"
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
            &mut |_| {},
        )
        .unwrap();
        let answer = answer("easy", r#"{"easy":0.75,"hard":0.25}"#);
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            p::P_BODY,
            answer.as_bytes(),
            &mut |_| {},
        )
        .unwrap();
        let mut normalized = Vec::new();
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            p::P_END,
            &[],
            &mut |out| {
                if let PlaneOut::Body(bytes) = out {
                    normalized.extend_from_slice(bytes);
                }
            },
        )
        .unwrap();
        assert!(String::from_utf8(normalized)
            .unwrap()
            .contains(r#""label":"easy""#));
        port.end(session, &mut |_| {}).unwrap();
    }
}
