use super::*;
use busbar_plugin_sdk::json::{json, JsonContainerTrait, JsonValueTrait, Value};
fn request() -> Request {
    Request::parse(br#"{"version":1,"model":"classifier","messages":[{"role":"user","text":"hello"}],"tiers":[{"label":"easy","description":"simple"},{"label":"hard","description":"complex"}]}"#).unwrap()
}
fn normalized(r: &Request, bytes: &[u8], dialect: u32) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    crate::dialect::classify_answer(dialect, r, bytes, &mut out).map(|()| out)
}
fn provider_body(r: &Request, dialect: u32, upstream: Option<&str>) -> Vec<u8> {
    let mut out = Vec::new();
    crate::dialect::classify_request(dialect, r, upstream, &mut out)
        .expect("the dialect writes this classify request");
    out
}
// Canonical sorted-key serialization because sonic-rs does not guarantee object key order.
fn json_val<V: JsonContainerTrait + JsonValueTrait>(v: &V) -> &V {
    v
}

fn spelled(value: &Value) -> Vec<u8> {
    fn spell(value: &Value, out: &mut Vec<u8>) {
        let value = json_val(value);
        if let Some(object) = value.as_object() {
            let mut members: Vec<(&str, &Value)> = object
                .iter()
                .map(|(k, v)| (AsRef::<str>::as_ref(k), v))
                .collect();
            members.sort_by(|a, b| a.0.cmp(b.0));
            out.push(b'{');
            for (at, (name, member)) in members.into_iter().enumerate() {
                if at != 0 {
                    out.push(b',');
                }
                busbar_plugin_sdk::json::to_writer(&mut *out, name).unwrap();
                out.push(b':');
                spell(member, out);
            }
            out.push(b'}');
        } else if let Some(array) = value.as_array() {
            out.push(b'[');
            for (at, element) in array.iter().enumerate() {
                if at != 0 {
                    out.push(b',');
                }
                spell(element, out);
            }
            out.push(b']');
        } else {
            busbar_plugin_sdk::json::to_writer(&mut *out, value).unwrap();
        }
    }
    let mut out = Vec::new();
    spell(value, &mut out);
    out
}
fn spelled_text(value: &Value) -> String {
    String::from_utf8(spelled(value)).unwrap()
}
#[test]
fn classification_preserves_absent_confidence_and_validates_probabilities() {
    let r = request();
    let out=normalized(&r,br#"{"answers":{"complexity":{"type":"choice","choice":"easy","probabilities":{"easy":0.9,"hard":0.1}}}}"#,0).unwrap();
    assert!(busbar_plugin_sdk::json::parse::<Value>(&out).unwrap()["confidence"].is_null());
    for body in [
        json!({"choice":"arbitrary","confidence":1.0}),
        json!({"choice":"easy","confidence":1.1}),
        json!({"choice":"easy","probabilities":{"easy":0.8}}),
        json!({"choice":"easy","probabilities":{"easy":0.8,"hard":0.8}}),
        json!({"choice":"easy","probabilities":{"easy":0.2,"hard":0.8}}),
    ] {
        let mut body = body;
        body["type"] = json!("choice");
        assert!(normalized(
            &r,
            &busbar_plugin_sdk::json::to_vec(&json!({"answers":{"complexity":body}})).unwrap(),
            0
        )
        .is_err());
    }
}

#[test]
fn classification_preserves_confidence_when_float_encoding_changes_its_value() {
    use crate::dialect::{DIALECT_GEMINI, DIALECT_JEV, DIALECT_OPENAI};

    let r = request();
    for (source, expected) in [
        ("1E0", b"1.0".as_slice()),
        ("0.999999999999999999", b"0.999999999999999999"),
        ("1E-400", b"1E-400"),
    ] {
        let jev = format!(
            r#"{{"answers":{{"complexity":{{"type":"choice","choice":"easy","confidence":{source}}}}}}}"#
        );
        let gemini = format!(
            r#"{{"answers":{{"q000":{{"type":"choice","choice":"c000","confidence":{source},"probabilities":{{"c000":1,"c001":0}}}}}}}}"#
        );
        let openai =
            format!(r#"{{"answers":[{{"type":"choice","choice":"easy","confidence":{source}}}]}}"#);
        for (dialect, answer) in [
            (DIALECT_JEV, jev),
            (DIALECT_GEMINI, gemini),
            (DIALECT_OPENAI, openai),
        ] {
            if dialect == DIALECT_GEMINI && source == "1E-400" {
                assert_eq!(
                    normalized(&r, answer.as_bytes(), dialect),
                    Err("confidence contradicts probabilities")
                );
                continue;
            }
            let out = normalized(&r, answer.as_bytes(), dialect).unwrap();
            assert_eq!(
                doc::member(&out, "confidence"),
                Some(expected),
                "dialect {dialect}, source {source}"
            );
        }
    }
}

#[test]
fn classification_accepts_probability_sums_on_both_tolerance_boundaries() {
    use crate::dialect::{DIALECT_JEV, DIALECT_OPENAI};

    let r = request();
    for (easy, hard, accepted) in [
        ("0.999999", "0", true),
        ("1", "0.000001", true),
        ("0.905001", "0.095", true),
        ("0.999998999999", "0", false),
        ("1", "0.000001000001", false),
    ] {
        let answer = format!(
            r#"{{"answers":[{{"type":"choice","choice":"easy","probabilities":[{{"value":"easy","probability":{easy}}},{{"value":"hard","probability":{hard}}}]}}]}}"#
        );
        let result = normalized(&r, answer.as_bytes(), DIALECT_OPENAI);
        if accepted {
            assert!(result.is_ok(), "{easy} + {hard}: {result:?}");
        } else {
            assert_eq!(result, Err("unnormalized probabilities"), "{easy} + {hard}");
        }
    }
    for (easy, hard, accepted) in [
        ("0.99", "0", true),
        ("1", "0.01", true),
        ("0.989", "0", false),
        ("1", "0.011", false),
    ] {
        let answer = format!(
            r#"{{"answers":{{"complexity":{{"type":"choice","choice":"easy","probabilities":{{"easy":{easy},"hard":{hard}}}}}}}}}"#
        );
        let result = normalized(&r, answer.as_bytes(), DIALECT_JEV);
        if accepted {
            assert!(result.is_ok(), "jev {easy} + {hard}: {result:?}");
        } else {
            assert_eq!(
                result,
                Err("unnormalized probabilities"),
                "jev {easy} + {hard}"
            );
        }
    }
}

#[test]
fn openai_classification_refuses_excess_probabilities_before_checking_their_members() {
    let answer = br#"{"answers":[{"type":"choice","choice":"easy","probabilities":[{"value":"easy","probability":0.9},{"value":"hard","probability":0.1},{"value":"easy"}]}]}"#;
    assert_eq!(
        normalized(&request(), answer, crate::dialect::DIALECT_OPENAI),
        Err("incomplete probabilities")
    );
}

#[test]
fn classification_compares_written_probabilities_exactly() {
    let r = request();
    let answer = |easy: &str, hard: &str| {
        format!(
            r#"{{"answers":{{"complexity":{{"type":"choice","choice":"easy","probabilities":{{"easy":{easy},"hard":{hard}}}}}}}}}"#
        )
    };
    let equal = answer("0.5", "5e-1");
    assert!(normalized(&r, equal.as_bytes(), crate::dialect::DIALECT_JEV).is_ok());
    let lower = answer("0.499999999999999999", "0.500000000000000001");
    assert_eq!(
        normalized(&r, lower.as_bytes(), crate::dialect::DIALECT_JEV),
        Err("choice contradicts probabilities")
    );
    let above_one = answer("1.000000000000000001", "0");
    assert_eq!(
        normalized(&r, above_one.as_bytes(), crate::dialect::DIALECT_JEV),
        Err("invalid probabilities")
    );
}

/// Each dialect's sum tolerance is its provider's own: NanoJev's server accepts 1e-5 (its float32
/// softmax), Gemini and Jev round for display (0.01), and OpenAI stays exact within 1e-6.
#[test]
fn classification_sum_tolerance_follows_each_provider_contract() {
    use crate::dialect::{DIALECT_GEMINI, DIALECT_JEV, DIALECT_NANOJEV, DIALECT_OPENAI};

    let r = request();
    let nanojev = |hard: &str| {
        format!(
            r#"{{"states":[{{"id":"complexity","answers":{{"complexity":{{"type":"choice","choice":"hard","probabilities":{{"easy":0.4,"hard":{hard}}}}}}}}}]}}"#
        )
    };
    assert!(normalized(&r, nanojev("0.600005").as_bytes(), DIALECT_NANOJEV).is_ok());
    assert_eq!(
        normalized(&r, nanojev("0.600011").as_bytes(), DIALECT_NANOJEV),
        Err("unnormalized probabilities")
    );
    let openai = br#"{"answers":[{"type":"choice","choice":"hard","probabilities":[{"value":"easy","probability":0.4},{"value":"hard","probability":0.600005}]}]}"#;
    assert_eq!(
        normalized(&r, openai, DIALECT_OPENAI),
        Err("unnormalized probabilities")
    );
    let jev_rounded = br#"{"answers":{"complexity":{"type":"choice","choice":"hard","probabilities":{"easy":0.4,"hard":0.595}}}}"#;
    assert!(normalized(&r, jev_rounded, DIALECT_JEV).is_ok());
    let jev_bad = br#"{"answers":{"complexity":{"type":"choice","choice":"hard","probabilities":{"easy":0.4,"hard":0.5}}}}"#;
    assert_eq!(
        normalized(&r, jev_bad, DIALECT_JEV),
        Err("unnormalized probabilities")
    );
    let three = Request::parse(br#"{"version":1,"model":"classifier","messages":[{"role":"user","text":"hello"}],"tiers":[{"label":"a","description":"a"},{"label":"b","description":"b"},{"label":"c","description":"c"}]}"#).unwrap();
    let jev_three = br#"{"answers":{"complexity":{"type":"choice","choice":"a","probabilities":{"a":0.33,"b":0.33,"c":0.33}}}}"#;
    assert!(normalized(&three, jev_three, DIALECT_JEV).is_ok());
    let gemini = |hard: &str| {
        format!(
            r#"{{"answers":{{"q000":{{"type":"choice","choice":"c001","confidence":0.6,"probabilities":{{"c000":0.4,"c001":{hard}}}}}}}}}"#
        )
    };
    assert!(normalized(&r, gemini("0.595").as_bytes(), DIALECT_GEMINI).is_ok());
    // 0.497 and 0.503 both display as 0.5: the choice may be either of the tied options.
    let tie = gemini("0.5").replace("0.4", "0.5").replace("0.6", "0.5");
    assert!(normalized(&r, tie.as_bytes(), DIALECT_GEMINI).is_ok());
    assert_eq!(
        normalized(&r, gemini("0.5").as_bytes(), DIALECT_GEMINI),
        Err("unnormalized probabilities")
    );
}

#[test]
fn classification_validates_escapes_in_provider_metadata() {
    use crate::dialect::DIALECT_JEV;

    let r = request();
    let invalid = br#"{
        "answers":{"complexity":{"type":"choice","choice":"easy"}},
        "metadata":{"note":"\u006G"}
    }"#;
    assert_eq!(
        normalized(&r, invalid, DIALECT_JEV),
        Err("invalid classifier JSON")
    );

    let valid = br#"{
        "answers":{"complexity":{"type":"choice","choice":"easy"}},
        "metadata":{"note":"\u0061"}
    }"#;
    let out = normalized(&r, valid, DIALECT_JEV).unwrap();
    assert!(doc::names(doc::member(&out, "label"), "easy"));
}

#[test]
fn classification_allows_only_empty_containers_at_the_depth_boundary() {
    use crate::dialect::DIALECT_JEV;
    use crate::ir::request::{self, MAX_PARSE_DEPTH};

    let r = request();
    let opens = "[".repeat(MAX_PARSE_DEPTH - 1);
    let closes = "]".repeat(MAX_PARSE_DEPTH - 1);
    let answer = |leaf: &str| {
        format!(
            r#"{{"answers":{{"complexity":{{"type":"choice","choice":"easy"}}}},"metadata":{opens}{leaf}{closes}}}"#
        )
    };
    for leaf in ["{ }", "[ ]"] {
        let body = answer(leaf);
        assert!(normalized(&r, body.as_bytes(), DIALECT_JEV).is_ok());
        assert!(!request::valid(body.as_bytes()));
    }
    for leaf in [r#"{"note":"ok"}"#, "[null]", "[[]]"] {
        let body = answer(leaf);
        assert_eq!(
            normalized(&r, body.as_bytes(), DIALECT_JEV),
            Err("invalid classifier JSON")
        );
    }
}

#[test]
fn classification_requires_unique_answer_and_probability_names() {
    let r = request();
    let valid = br#"{"answers":{"complexity":{"type":"choice","choice":"easy","probabilities":{"easy":0.9,"h\u0061rd":0.1}}}}"#;
    assert!(normalized(&r, valid, 0).is_ok());
    let extra = br#"{"answers":{"complexity":{"type":"choice","choice":"easy","probabilities":{"easy":0.9,"hard":0.1,"extra":0}}}}"#;
    assert_eq!(normalized(&r, extra, 0), Err("incomplete probabilities"));
    for duplicate in [
        br#"{"answers":{"complexity":{"type":"choice","choice":"easy"},"complexity":{"type":"choice","choice":"easy"}}}"#.as_slice(),
        br#"{"answers":{"complexity":{"type":"choice","choice":"easy","probabilities":{"easy":0.9,"hard":0.1,"h\u0061rd":0.1}}}}"#,
    ] {
        assert_eq!(
            normalized(&r, duplicate, 0),
            Err("invalid classifier JSON or duplicate object member")
        );
    }
}

#[test]
fn classification_dialect_requests_and_nano_answer() {
    let r = request();
    let j: Value = busbar_plugin_sdk::json::parse(&provider_body(&r, 0, Some("pinned"))).unwrap();
    assert_eq!(j["model"], "pinned");
    assert_eq!(j["questions"]["complexity"]["type"], "choice");
    let n: Value = busbar_plugin_sdk::json::parse(&provider_body(&r, 1, None)).unwrap();
    assert_eq!(n["states"][0]["id"], "complexity");
    assert_eq!(
        n.as_object().unwrap().len(),
        1,
        "NanoJev only accepts the states envelope"
    );
    let result=normalized(&r,br#"{"states":[{"id":"complexity","answers":{"complexity":{"type":"choice","choice":"hard","confidence":0.99}}}]}"#,1).unwrap();
    assert!(
        busbar_plugin_sdk::json::parse::<Value>(&result).unwrap()["confidence"].is_null(),
        "unrecognized NanoJev confidence is not assigned Jev semantics"
    );
}
/// The bytes the provider and the caller read are the ones the document tree wrote.
#[test]
fn classification_bytes_are_the_documents_serialization() {
    let r = request();
    let criteria = json!({
        "easy": spelled_text(&json!({"description":"simple","examples":[]})),
        "hard": spelled_text(&json!({"description":"complex","examples":[]})),
    });
    let questions =
        json!({"complexity":{"type":"choice","instructions":INSTRUCTIONS,"criteria":criteria}});
    let state = json!([{"role":"user","text":"hello"}]);
    assert_eq!(
        provider_body(&r, 0, Some("pinned")),
        spelled(&json!({"model":"pinned","state":state,"questions":questions}))
    );
    assert_eq!(
        provider_body(&r, 1, None),
        spelled(
            &json!({"states":[{"id":"complexity","state":spelled_text(&state),"questions":questions}]})
        )
    );
    let answer = br#"{"answers":{"complexity":{"type":"choice","choice":"easy","confidence":1E0,"probabilities":{"hard":0.1e0,"easy":9E-1}}}}"#;
    assert_eq!(
        String::from_utf8(normalized(&r, answer, 0).unwrap()).unwrap(),
        r#"{"confidence":1.0,"label":"easy","probabilities":{"easy":9e-1,"hard":0.1e+0},"schema":"jev-choice-v1","source":"jev","version":1}"#
    );
}

const INVALID_REQUEST: &str = "invalid classification version, tiers, or text window";

fn tiers_json(labels: impl Iterator<Item = String>) -> String {
    let tiers: Vec<String> = labels
        .map(|label| format!(r#"{{"label":"{label}","description":"d"}}"#))
        .collect();
    tiers.join(",")
}

fn n_tiers(n: usize) -> String {
    tiers_json((0..n).map(|at| format!("t{at:03}")))
}

fn body_with(version: u32, messages: &str, tiers: &str) -> String {
    format!(
        r#"{{"version":{version},"model":"classifier","messages":[{messages}],"tiers":[{tiers}]}}"#
    )
}

fn user(text: &str) -> String {
    format!(r#"{{"role":"user","text":"{text}"}}"#)
}

fn parse_str(body: &str) -> core::result::Result<Request, &'static str> {
    Request::parse(body.as_bytes())
}

#[test]
fn classify_request_document_is_bounded_at_65536_bytes() {
    let at = |n: usize| body_with(1, &user(&"x".repeat(n)), &n_tiers(2));
    let base = at(1).len();
    let fits = at(MAX_BYTES - base + 1);
    assert_eq!(fits.len(), MAX_BYTES);
    assert!(parse_str(&fits).is_ok());
    let over = at(MAX_BYTES - base + 2);
    assert_eq!(over.len(), MAX_BYTES + 1);
    assert_eq!(
        parse_str(&over).unwrap_err(),
        "classification input exceeds byte limit"
    );
}

#[test]
fn classify_request_tier_count_is_two_to_thirty_two_distinct() {
    let ok = |tiers: &str| parse_str(&body_with(1, &user("hi"), tiers));
    assert_eq!(ok(&n_tiers(1)).unwrap_err(), INVALID_REQUEST);
    assert_eq!(ok(&n_tiers(0)).unwrap_err(), INVALID_REQUEST);
    assert_eq!(ok(&n_tiers(2)).unwrap().tiers().len(), 2);
    assert_eq!(ok(&n_tiers(32)).unwrap().tiers().len(), 32);
    assert_eq!(ok(&n_tiers(33)).unwrap_err(), INVALID_REQUEST);
    let twice = tiers_json(["a", "b", "a"].into_iter().map(String::from));
    assert_eq!(ok(&twice).unwrap_err(), INVALID_REQUEST);
}

#[test]
fn classify_request_tier_label_is_one_to_128_bytes() {
    let ok = |label: String| {
        parse_str(&body_with(
            1,
            &user("hi"),
            &tiers_json([label, "other".to_string()].into_iter()),
        ))
    };
    assert_eq!(ok(String::new()).unwrap_err(), INVALID_REQUEST);
    assert!(ok("a".into()).is_ok());
    assert!(ok("a".repeat(128)).is_ok());
    assert_eq!(ok("a".repeat(129)).unwrap_err(), INVALID_REQUEST);
    // The bound is bytes, not characters: 64 two-byte characters fit, 65 do not.
    assert!(ok("é".repeat(64)).is_ok());
    assert_eq!(ok("é".repeat(65)).unwrap_err(), INVALID_REQUEST);
}

#[test]
fn classify_request_tier_description_must_not_be_empty() {
    let body = body_with(
        1,
        &user("hi"),
        r#"{"label":"a","description":""},{"label":"b","description":"d"}"#,
    );
    assert_eq!(parse_str(&body).unwrap_err(), INVALID_REQUEST);
    let examples = body_with(
        1,
        &user("hi"),
        r#"{"label":"a","description":"d","examples":["x"]},{"label":"b","description":"d"}"#,
    );
    assert!(parse_str(&examples).is_ok());
}

#[test]
fn classify_request_version_must_be_one_and_model_nonempty() {
    for version in [0, 2] {
        assert_eq!(
            parse_str(&body_with(version, &user("hi"), &n_tiers(2))).unwrap_err(),
            INVALID_REQUEST
        );
    }
    let no_model = body_with(1, &user("hi"), &n_tiers(2)).replace("classifier", "");
    assert_eq!(parse_str(&no_model).unwrap_err(), INVALID_REQUEST);
}

#[test]
fn classify_request_window_is_at_most_33_messages() {
    let window = |n: usize| {
        let mut messages: Vec<String> = (0..n - 1)
            .map(|at| {
                let role = if at.is_multiple_of(2) {
                    "user"
                } else {
                    "assistant"
                };
                format!(r#"{{"role":"{role}","text":"m"}}"#)
            })
            .collect();
        messages.push(user("last"));
        parse_str(&body_with(1, &messages.join(","), &n_tiers(2)))
    };
    assert_eq!(window(33).unwrap().messages().count(), 33);
    assert_eq!(window(34).unwrap_err(), INVALID_REQUEST);
    assert_eq!(
        parse_str(&body_with(1, "", &n_tiers(2))).unwrap_err(),
        INVALID_REQUEST
    );
}

#[test]
fn classify_request_window_ends_in_a_nonempty_user_message_of_known_roles() {
    let tiers = n_tiers(2);
    let ok = |messages: &str| parse_str(&body_with(1, messages, &tiers));
    let assistant = r#"{"role":"assistant","text":"a"}"#;
    assert!(ok(&format!("{},{}", assistant, user("q"))).is_ok());
    // The window ends in an assistant message.
    assert_eq!(
        ok(&format!("{},{}", user("q"), assistant)).unwrap_err(),
        INVALID_REQUEST
    );
    // The last user message is empty.
    assert_eq!(ok(&user("")).unwrap_err(), INVALID_REQUEST);
    // An earlier message may be empty; only the last is held to text.
    assert!(ok(&format!("{},{}", user(""), user("q"))).is_ok());
    // Only user and assistant roles exist.
    for role in ["system", "tool", "User", ""] {
        let odd = format!(r#"{{"role":"{role}","text":"x"}}"#);
        assert_eq!(
            ok(&format!("{},{}", odd, user("q"))).unwrap_err(),
            INVALID_REQUEST
        );
        assert_eq!(
            ok(&format!("{},{}", user("q"), odd)).unwrap_err(),
            INVALID_REQUEST
        );
    }
}

#[test]
fn gemini_classify_writer_refuses_assistant_turns_and_foreign_models() {
    use crate::dialect::DIALECT_GEMINI;
    let write = |r: &Request, upstream: Option<&str>| {
        let mut out = Vec::new();
        crate::dialect::classify_request(DIALECT_GEMINI, r, upstream, &mut out).map(|()| out)
    };
    let on_gemini = |messages: &str| {
        parse_str(&body_with(1, messages, &n_tiers(2)).replace("classifier", "gemini-decision-1"))
            .unwrap()
    };
    let with_assistant = on_gemini(&format!(
        r#"{},{{"role":"assistant","text":"a"}},{}"#,
        user("q"),
        user("r")
    ));
    let err = write(&with_assistant, None).unwrap_err();
    assert!(err.contains("carries no role"), "{err}");
    // The caller's own model is not gemini-decision-1, and no upstream is given.
    let err = write(&request(), None).unwrap_err();
    assert!(
        err.contains("requires upstream model gemini-decision-1"),
        "{err}"
    );
    // An upstream of the right model is written, whatever the caller named.
    let out = write(&request(), Some("gemini-decision-1")).unwrap();
    assert!(String::from_utf8(out)
        .unwrap()
        .starts_with(r#"{"model":"gemini-decision-1","#));
    assert!(write(&on_gemini(&user("q")), None).is_ok());
}

#[test]
fn openai_classify_writer_writes_the_upstream_model_else_the_callers() {
    use crate::dialect::DIALECT_OPENAI;
    let r = request();
    let upstream = provider_body(&r, DIALECT_OPENAI, Some("gpt-up"));
    assert!(String::from_utf8(upstream)
        .unwrap()
        .contains(r#""model":"gpt-up""#));
    let own = String::from_utf8(provider_body(&r, DIALECT_OPENAI, None)).unwrap();
    assert!(own.contains(r#""model":"classifier""#));
    assert!(!own.contains("gpt-up"));
}

#[test]
fn nanojev_declines_a_whitespace_only_tier_label_before_dispatch() {
    use crate::dialect::{classify_request, DIALECT_JEV, DIALECT_NANOJEV};
    for blank in [r" \t", r"\u001c\u001d\u001e\u001f", r"\u2003\u00a0"] {
        let tiers = tiers_json([blank.to_string(), "hard".to_string()].into_iter());
        let r = parse_str(&body_with(1, &user("hi"), &tiers)).unwrap();
        let mut out = Vec::new();
        assert!(classify_request(DIALECT_NANOJEV, &r, None, &mut out).is_err());
        assert!(out.is_empty());
        assert!(classify_request(DIALECT_JEV, &r, None, &mut out).is_ok());
    }
}

#[test]
fn a_tier_label_is_bounded_in_utf8_bytes() {
    let parse = |label: &str| {
        let body = format!(
            r#"{{"version":1,"model":"m","messages":[{{"role":"user","text":"hi"}}],"tiers":[{{"label":"{label}","description":"x"}},{{"label":"b","description":"y"}}]}}"#
        );
        Request::parse(body.as_bytes()).map(|_| ())
    };
    assert_eq!(parse(&"é".repeat(64)), Ok(()));
    assert_eq!(
        parse(&"é".repeat(65)),
        Err("invalid classification version, tiers, or text window")
    );
}

#[test]
fn classification_normalize_validates_in_one_fused_pass() {
    use crate::counts::{get, VALIDITY_WALKS, WALKED_BYTES};
    use crate::dialect::DIALECT_JEV;

    let r = request();
    let pad = "x".repeat(8192);
    let body = format!(
        r#"  {{"answers":{{"complexity":{{"type":"choice","choice":"easy"}}}},"metadata":"{pad}"}}  "#
    );
    let walks_before = get(&VALIDITY_WALKS);
    let walked_before = get(&WALKED_BYTES);
    let out = normalized(&r, body.as_bytes(), DIALECT_JEV).unwrap();
    let walks = get(&VALIDITY_WALKS) - walks_before;
    let walked = get(&WALKED_BYTES) - walked_before;
    assert!(doc::names(doc::member(&out, "label"), "easy"));
    assert_eq!(walks, 1, "expected a single validation walk");
    assert!(
        walked < body.len() * 3 / 2,
        "expected fused validation without separate unique_names/trimmed walks: walked {walked} bytes for {} bytes",
        body.len()
    );
}

#[test]
fn classification_handles_spilled_objects_escaped_duplicates_and_error_precedence() {
    use crate::dialect::DIALECT_JEV;

    let r = request();
    let meta_body = |keys: &[String]| -> String {
        let pairs: Vec<String> = keys
            .iter()
            .enumerate()
            .map(|(i, k)| format!(r#""{k}":{i}"#))
            .collect();
        format!(
            r#"{{"answers":{{"complexity":{{"type":"choice","choice":"easy"}}}},"metadata":{{{}}}}}"#,
            pairs.join(",")
        )
    };

    for count in [16usize, 17, 20] {
        let keys: Vec<String> = (0..count).map(|i| format!("k{i:02}")).collect();
        assert!(
            normalized(&r, meta_body(&keys).as_bytes(), DIALECT_JEV).is_ok(),
            "count={count}"
        );
    }

    let mut dup_spilled: Vec<String> = (0..18).map(|i| format!("k{i:02}")).collect();
    dup_spilled.push(r"\u006b00".to_string());
    assert_eq!(
        normalized(&r, meta_body(&dup_spilled).as_bytes(), DIALECT_JEV),
        Err("invalid classifier JSON or duplicate object member")
    );

    // Syntax error retains precedence over an earlier duplicate key.
    let dup_and_bad_syntax = br#"{"answers":{"complexity":{"type":"choice","choice":"easy"}},"metadata":{"a":1,"a":2,"bad":"\u006G"}}"#;
    assert_eq!(
        normalized(&r, dup_and_bad_syntax, DIALECT_JEV),
        Err("invalid classifier JSON")
    );
}

/// The request, its messages and its tiers are objects with named members. A positional array
/// names no model for core to route by, so it is no classify request.
#[test]
fn classify_request_members_are_named_never_positional() {
    let message = r#"{"role":"user","text":"hi"}"#;
    let (easy, hard) = (
        r#"{"label":"easy","description":"d"}"#,
        r#"{"label":"hard","description":"d"}"#,
    );
    let body = |message: &str, easy: &str| {
        format!(
            r#"{{"version":1,"model":"classifier","messages":[{message}],"tiers":[{easy},{hard}]}}"#
        )
    };
    assert!(parse_str(&body(message, easy)).is_ok());
    for positional in [
        r#"[1,"classifier",[["user","hi"]],[["easy","d",[]],["hard","d",[]]]]"#.to_string(),
        body(r#"["user","hi"]"#, easy),
        body(message, r#"["easy","d",[]]"#),
    ] {
        assert_eq!(
            parse_str(&positional).unwrap_err(),
            "invalid classification request",
            "{positional}"
        );
    }
}

/// Every tier's probability is found in one walk of the object that holds them all, never by a
/// walk of it per tier.
#[test]
fn classification_probabilities_are_indexed_in_one_walk() {
    use crate::counts::{get, WALKED_BYTES};
    use crate::dialect::{DIALECT_GEMINI, DIALECT_JEV};

    let r = parse_str(&body_with(1, &user("hi"), &n_tiers(32))).unwrap();
    let share = format!("0.03125{}", "0".repeat(1800));
    let answer = |name: fn(usize) -> String| {
        let shares: Vec<String> = (0..32)
            .map(|at| format!(r#""{}":{share}"#, name(at)))
            .collect();
        format!(
            r#"{{"type":"choice","choice":"{}","confidence":0.03125,"probabilities":{{{}}}}}"#,
            name(0),
            shares.join(",")
        )
    };
    let jev = answer(|at| format!("t{at:03}"));
    let gemini = answer(|at| format!("c{at:03}"));
    for (dialect, reply) in [
        (
            DIALECT_JEV,
            format!(r#"{{"answers":{{"complexity":{jev}}}}}"#),
        ),
        (
            DIALECT_GEMINI,
            format!(r#"{{"answers":{{"q000":{gemini}}}}}"#),
        ),
    ] {
        let before = get(&WALKED_BYTES);
        let out = normalized(&r, reply.as_bytes(), dialect).unwrap();
        let walked = get(&WALKED_BYTES) - before;
        assert!(doc::names(doc::member(&out, "label"), "t000"));
        assert!(
            walked < 16 * reply.len(),
            "dialect {dialect}: {walked} bytes walked for {}",
            reply.len()
        );
    }
}
