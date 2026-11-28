//! The classify contract read and written through each dialect of the registry: the requests a
//! member is sent and the normalized answer its reply becomes.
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
/// `value` as the document writer spells it (`doc`: members in name order, the way
/// `serde_json::Value` spelled them). A sonic-rs object keeps no member order of its own, so
/// its `to_vec` cannot be the oracle.
fn spelled(value: &Value) -> Vec<u8> {
    fn spell(value: &Value, out: &mut Vec<u8>) {
        if let Some(object) = value.as_object() {
            let mut members: Vec<(&str, &Value)> = object.iter().collect();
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
/// [`spelled`], as the text a JSON string carries.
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
            r#"{{"answers":{{"q000":{{"type":"choice","choice":"c000","confidence":{source},"probabilities":{{"c000":0.9,"c001":0.1}}}}}}}}"#
        );
        let openai =
            format!(r#"{{"answers":[{{"type":"choice","choice":"easy","confidence":{source}}}]}}"#);
        for (dialect, answer) in [
            (DIALECT_JEV, jev),
            (DIALECT_GEMINI, gemini),
            (DIALECT_OPENAI, openai),
        ] {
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
    let r = request();
    for (easy, hard, accepted) in [
        ("0.999999", "0", true),
        ("1", "0.000001", true),
        ("0.905001", "0.095", true),
        ("0.999998999999", "0", false),
        ("1", "0.000001000001", false),
    ] {
        let answer = format!(
            r#"{{"answers":{{"complexity":{{"type":"choice","choice":"easy","probabilities":{{"easy":{easy},"hard":{hard}}}}}}}}}"#
        );
        let result = normalized(&r, answer.as_bytes(), crate::dialect::DIALECT_JEV);
        if accepted {
            assert!(result.is_ok(), "{easy} + {hard}: {result:?}");
        } else {
            assert_eq!(result, Err("unnormalized probabilities"), "{easy} + {hard}");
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
