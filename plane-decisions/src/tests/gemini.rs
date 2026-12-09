use busbar_plugin_sdk::json::{json, JsonContainerTrait, JsonValueTrait, Value};

fn json_val<V: JsonContainerTrait + JsonValueTrait>(v: &V) -> &V {
    v
}

use super::{
    gemini_decisions::{read, write},
    openai_decisions,
};
use crate::dialect;
use crate::ir::decision::{self, Request};
use crate::{
    doc,
    reading::{FarEndReading, Source},
};

const PREDICATE: &[u8] = br#"{"model":"public-alias","input":"Evidence","questions":[{"type":"predicate","instructions":"Is it true?"}]}"#;
const ANSWER: &[u8] = br#"{"answers":{"q000":{"type":"noul","noul":0.8,"confidence":0.8}},"usage":{"total_input_tokens":31,"total_output_tokens":0,"total_tokens":31}}"#;

/// The request as an attempt reads it: the document check the session's body has passed, then
/// the parse.
fn parsed(body: &[u8]) -> Result<Request<'_>, &'static str> {
    decision::document(body, decision::REQUEST_LIMIT)?;
    openai_decisions::read::request(body)
}

fn encoded(body: &[u8]) -> Result<Vec<u8>, &'static str> {
    let request = parsed(body)?;
    let mut output = Vec::new();
    write::encode(&request, "gemini-decision-1", &mut output)?;
    Ok(output)
}

fn normalized(body: &[u8], answer: &[u8]) -> Result<Vec<u8>, &'static str> {
    let request = parsed(body)?;
    let mut output = Vec::new();
    let answer = read::answer(&request, answer)?;
    openai_decisions::write::answer(&request, &answer, &mut output)?;
    Ok(output)
}

#[test]
fn predicate_uses_selected_native_model_and_restores_array_result() {
    assert_eq!(encoded(PREDICATE).unwrap(), br#"{"model":"gemini-decision-1","input":[{"type":"text","text":"Evidence"}],"questions":{"q000":{"instructions":"Is it true?","type":"noul"}}}"#);
    assert_eq!(normalized(PREDICATE, ANSWER).unwrap(), br#"{"model":"gemini-decision-1","answers":[{"name":null,"type":"predicate","probability":0.8}],"usage":{"input_tokens":31,"input_tokens_details":{"cache_write_tokens":0,"cached_tokens":0},"output_tokens":0,"output_tokens_details":{"reasoning_tokens":0},"total_tokens":31}}"#);
    let mut bytes = Vec::new();
    let request = openai_decisions::read::request(PREDICATE).unwrap();
    assert!(write::encode(&request, "gemini-generic-llm", &mut bytes).is_err());
}

#[test]
fn predicate_normalization_uses_exact_noul_limits() {
    for (noul, expected) in [
        ("1e-2", Ok(())),
        ("9.9e-1", Ok(())),
        ("0.00999999999999999999", Err("invalid noul probability")),
        ("0.99000000000000000001", Err("invalid noul probability")),
    ] {
        let answer = format!(
            r#"{{"answers":{{"q000":{{"type":"noul","noul":{noul},"confidence":0.99}}}}}}"#
        );
        assert_eq!(
            normalized(PREDICATE, answer.as_bytes()).map(|_| ()),
            expected,
            "{noul}"
        );
    }
}

#[test]
fn typed_choices_repeated_names_and_order_survive_a_reordered_provider_map() {
    let body = br#"{"model":"alias","input":"Evidence","questions":[{"name":"repeat","type":"choice","instructions":"Select","choices":[{"value":true},{"value":"true","description":"literal text"}]},{"name":"repeat","type":"predicate","instructions":"Check"}]}"#;
    let request = encoded(body).unwrap();
    let criteria = doc::member(
        doc::member(doc::member(&request, "questions").unwrap(), "q000").unwrap(),
        "criteria",
    )
    .unwrap();
    assert_eq!(
        doc::member(criteria, "c000"),
        Some(&br#""{\"value\":true}""#[..])
    );
    assert_eq!(
        doc::member(criteria, "c001"),
        Some(&br#""{\"value\":\"true\",\"description\":\"literal text\"}""#[..])
    );
    let answer = br#"{"answers":{"q001":{"type":"noul","noul":0.7,"confidence":0.7},"q000":{"type":"choice","choice":"c000","confidence":0.8,"probabilities":{"c001":0.2,"c000":0.8}}}}"#;
    let result = normalized(body, answer).unwrap();
    assert_eq!(result, br#"{"model":"gemini-decision-1","answers":[{"name":"repeat","type":"choice","choice":true,"confidence":0.8,"probabilities":[{"value":true,"probability":0.8},{"value":"true","probability":0.2}]},{"name":"repeat","type":"predicate","probability":0.7}],"usage":{"input_tokens":0,"input_tokens_details":{"cache_write_tokens":0,"cached_tokens":0},"output_tokens":0,"output_tokens_details":{"reasoning_tokens":0},"total_tokens":0}}"#);
}

#[test]
fn score_labels_and_fractional_score_are_restored_without_confidence_inference() {
    let body = br#"{"model":"alias","input":"Evidence","questions":[{"type":"score","instructions":"Rate","levels":[{"label":"low","description":"small"},{"label":"high"}]}]}"#;
    let answer = r#"{"answers":{"\u0071000":{"type":"score","score":0.75,"confidence":0.75,"probabilities":{"1":0.75,"\u0030":0.25},"legend":{"0":"native low","\u0031":"native high"}}}}"#;
    assert_eq!(normalized(body, answer.as_bytes()).unwrap(), br#"{"model":"gemini-decision-1","answers":[{"name":null,"type":"score","score":0.75,"confidence":0.75,"probabilities":[{"value":0,"label":"low","probability":0.25},{"value":1,"label":"high","probability":0.75}]}],"usage":{"input_tokens":0,"input_tokens_details":{"cache_write_tokens":0,"cached_tokens":0},"output_tokens":0,"output_tokens_details":{"reasoning_tokens":0},"total_tokens":0}}"#);
    for (from, to, message) in [
        (
            r#""answers":{"#,
            r#""answers":{"q001":{},"#,
            "provider answer count mismatch",
        ),
        (
            r#""probabilities":{"#,
            r#""probabilities":{"2":0,"#,
            "provider option count mismatch",
        ),
        (
            r#""legend":{"#,
            r#""legend":{"2":"extra","#,
            "provider legend mismatch",
        ),
    ] {
        assert_eq!(
            normalized(body, answer.replace(from, to).as_bytes()),
            Err(message)
        );
    }
    for (field, replacement, expected) in [
        (
            r#""score":0.75"#,
            r#""score":1.000000000000000001"#,
            "score outside rubric",
        ),
        (
            r#""confidence":0.75"#,
            r#""confidence":0.2"#,
            "confidence contradicts probabilities",
        ),
        (
            r#""confidence":0.75"#,
            r#""confidence":1.000000000000000001"#,
            "invalid provider probability",
        ),
        (
            r#""\u0030":0.25"#,
            r#""\u0030":1.000000000000000001"#,
            "invalid provider probability",
        ),
    ] {
        assert_eq!(
            normalized(body, answer.replace(field, replacement).as_bytes()),
            Err(expected)
        );
    }
}

/// Google's answers sum to one, pick the most likely option and score the weighted level; its
/// guide's display-rounded examples (sums 0.999 and 1.01) still pass.
#[test]
fn choice_and_score_answers_must_be_coherent_distributions() {
    let choice = br#"{"model":"m","input":"x","questions":[{"type":"choice","instructions":"Pick","choices":[{"value":"a"},{"value":"b"},{"value":"c"},{"value":"d"}]}]}"#;
    let answer = |pick: &str, p: [&str; 4]| {
        format!(
            r#"{{"answers":{{"q000":{{"type":"choice","choice":"{pick}","confidence":{},"probabilities":{{"c000":{},"c001":{},"c002":{},"c003":{}}}}}}}}}"#,
            p[0], p[0], p[1], p[2], p[3]
        )
    };
    for (pick, p, expected) in [
        ("c000", ["0.99", "0.004", "0.003", "0.002"], Ok(())),
        ("c000", ["0.25", "0.25", "0.25", "0.25"], Ok(())),
        // A near-tie rounded for display: any of the equal options may be the most likely one.
        ("c001", ["0.25", "0.25", "0.25", "0.25"], Ok(())),
        (
            "c000",
            ["0.001", "0.001", "0.001", "0.001"],
            Err("unnormalized provider probabilities"),
        ),
        (
            "c001",
            ["0.7", "0.1", "0.1", "0.1"],
            Err("provider choice contradicts probabilities"),
        ),
    ] {
        assert_eq!(
            normalized(choice, answer(pick, p).as_bytes()).map(|_| ()),
            expected,
            "{pick} {p:?}"
        );
    }

    let wrong = answer("c000", ["0.7", "0.1", "0.1", "0.1"])
        .replace(r#""confidence":0.7"#, r#""confidence":0.3"#);
    assert_eq!(
        normalized(choice, wrong.as_bytes()),
        Err("confidence contradicts probabilities")
    );

    let score = br#"{"model":"m","input":"x","questions":[{"type":"score","instructions":"Rate","levels":[{"label":"a"},{"label":"b"},{"label":"c"}]}]}"#;
    let answer = |level: &str| {
        format!(
            r#"{{"answers":{{"q000":{{"type":"score","score":{level},"confidence":0.83,"legend":{{"0":"a","1":"b","2":"c"}},"probabilities":{{"0":0.03,"1":0.83,"2":0.15}}}}}}}}"#
        )
    };
    assert!(normalized(score, answer("1.12").as_bytes()).is_ok());
    for level in ["0.2", "1.14"] {
        assert_eq!(
            normalized(score, answer(level).as_bytes()).map(|_| ()),
            Err("score contradicts probabilities")
        );
    }
}

#[test]
fn rounded_scores_respect_the_available_probability_mass() {
    let body = br#"{"model":"m","input":"x","questions":[{"type":"score","instructions":"Rate","levels":[{"label":"a"},{"label":"b"},{"label":"c"},{"label":"d"},{"label":"e"},{"label":"f"},{"label":"g"},{"label":"h"},{"label":"i"},{"label":"j"}]}]}"#;
    // At most 0.005 can move nine levels, plus 0.005 for rounding the score itself.
    let impossible = Err("score contradicts probabilities");
    for (zero, nine, score, expected) in [
        (1, 0, 0.05, Ok(())),
        (1, 0, 0.06, impossible),
        (1, 0, 0.20, impossible),
        (0, 1, 8.95, Ok(())),
        (0, 1, 8.94, impossible),
    ] {
        let answer = json!({"answers": {"q000": {
            "type": "score", "score": score, "confidence": 1,
            "legend": {"0":"a","1":"b","2":"c","3":"d","4":"e","5":"f","6":"g","7":"h","8":"i","9":"j"},
            "probabilities": {"0":zero,"1":0,"2":0,"3":0,"4":0,"5":0,"6":0,"7":0,"8":0,"9":nine}
        }}});
        let bytes = busbar_plugin_sdk::json::to_vec(&answer).unwrap();
        assert_eq!(normalized(body, &bytes).map(|_| ()), expected, "{score}");
    }
}

#[test]
fn a_keyed_systemone_request_is_not_this_ingress() {
    let body = br#"{"model":"alias","state":{"a":1},"questions":{"safety":{"type":"noul","instructions":"Check","criteria":{"true":"safe","false":"unsafe"}}}}"#;
    assert!(encoded(body).is_err());
    let body = br#"{"model":"alias","input":"x","questions":{"safety":{"type":"noul","instructions":"Check"}}}"#;
    assert!(encoded(body).is_err());
}

#[test]
fn multiple_user_messages_keep_distinct_boundaries_when_the_text_joins_identically() {
    let first = "a\"\\\n\u{1}雪";
    let instructions = "Compare the first and second messages.\nUse the caller's criterion.";
    for (input, expected) in [
        (
            json!([
                {"role": "user", "content": [
                    {"type": "input_text", "text": first},
                    {"type": "input_text", "text": "b"}
                ]},
                {"role": "user", "content": "c"}
            ]),
            [
                json!({"message": 1, "text": first}),
                json!({"message": 1, "text": "b"}),
                json!({"message": 2, "text": "c"}),
            ],
        ),
        (
            json!([
                {"role": "user", "content": first},
                {"role": "user", "content": [
                    {"type": "input_text", "text": "b"},
                    {"type": "input_text", "text": "c"}
                ]}
            ]),
            [
                json!({"message": 1, "text": first}),
                json!({"message": 2, "text": "b"}),
                json!({"message": 2, "text": "c"}),
            ],
        ),
    ] {
        let body = json!({
            "model": "alias", "input": input,
            "questions": [{"type": "predicate", "instructions": instructions}]
        });
        let wire = encoded(&busbar_plugin_sdk::json::to_vec(&body).unwrap()).unwrap();
        let sent: Value = busbar_plugin_sdk::json::parse(&wire).unwrap();
        let sent = json_val(&sent);
        // Simulate Gemini's concatenation of adjacent parts, then parse each record independently.
        let joined: String = sent["input"]
            .as_array()
            .unwrap()
            .iter()
            .map(|part| {
                assert_eq!(part["type"].as_str(), Some("text"));
                part["text"].as_str().unwrap()
            })
            .collect();
        let records: Vec<Value> = joined
            .lines()
            .map(|line| busbar_plugin_sdk::json::parse_str(line).unwrap())
            .collect();
        assert_eq!(records.as_slice(), expected.as_slice());
        assert_eq!(
            sent["questions"]["q000"]["instructions"].as_str(),
            Some(instructions)
        );
    }
}

#[test]
fn image_records_keep_images_with_their_user_messages_and_preserve_order() {
    let body = br#"{"model":"alias","input":[{"role":"user","content":[{"type":"input_text","text":"before"},{"type":"input_image","image_url":"data:image/png;base64,AA=="},{"type":"input_text","text":"after"}]},{"role":"user","content":[]},{"role":"user","content":[{"type":"input_image","image_url":"data:image/jpeg;base64,/w=="},{"type":"input_text","text":"last"}]}],"audio":[{"content_type":"audio/wav","base64":"/w=="}],"videos":[{"content_type":"video/mp4","base64":"AA=="}],"questions":[{"type":"predicate","instructions":"Check"}]}"#;
    let wire = encoded(body).unwrap();
    let expected = concat!(
        r#"[{"type":"text","text":"{\"message\":1,\"text\":\"before\"}\n"},"#,
        r#"{"type":"text","text":"{\"message\":1,\"image\":1}\n"},"#,
        r#"{"type":"image","mime_type":"image/png","data":"AA=="},"#,
        r#"{"type":"text","text":"{\"message\":1,\"text\":\"after\"}\n"},"#,
        r#"{"type":"text","text":"{\"message\":2}\n"},"#,
        r#"{"type":"text","text":"{\"message\":3,\"image\":2}\n"},"#,
        r#"{"type":"image","mime_type":"image/jpeg","data":"/w=="},"#,
        r#"{"type":"text","text":"{\"message\":3,\"text\":\"last\"}\n"},"#,
        r#"{"type":"audio","mime_type":"audio/wav","data":"/w=="},"#,
        r#"{"type":"video","mime_type":"video/mp4","data":"AA=="}]"#,
    );
    assert_eq!(doc::member(&wire, "input"), Some(expected.as_bytes()));
}

#[test]
fn empty_message_records_alone_do_not_make_input_nonempty() {
    let body = br#"{"model":"alias","input":[{"role":"user","content":[]},{"role":"user","content":[]}],"questions":[{"type":"predicate","instructions":"Check"}]}"#;
    assert_eq!(encoded(body), Err("input must not be empty"));

    let with_audio = br#"{"model":"alias","input":[{"role":"user","content":[]},{"role":"user","content":[]}],"audio":["data:audio/wav;base64,AA=="],"questions":[{"type":"predicate","instructions":"Check"}]}"#;
    let wire = encoded(with_audio).unwrap();
    let expected = br#"[{"type":"text","text":"{\"message\":1}\n"},{"type":"text","text":"{\"message\":2}\n"},{"type":"audio","mime_type":"audio/wav","data":"AA=="}]"#;
    assert_eq!(doc::member(&wire, "input"), Some(expected.as_slice()));
}

#[test]
fn inline_media_preserves_content_order_then_audio_then_video() {
    let body = r#"{"model":"alias","input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"before"},{"type":"input_image","image_url":"data:image/png;base64,AA=="},{"type":"input_text","text":"after"}]}],"audio":[{"content_type":"audio/wav","base64":"/w=="}],"videos":["data:video/mp4;base64,AA=="],"questions":[{"type":"predicate","instructions":"Check"}]}"#;
    let wire = encoded(body.as_bytes()).unwrap();
    assert_eq!(doc::member(&wire, "input"), Some(&br#"[{"type":"text","text":"before"},{"type":"image","mime_type":"image/png","data":"AA=="},{"type":"text","text":"after"},{"type":"audio","mime_type":"audio/wav","data":"/w=="},{"type":"video","mime_type":"video/mp4","data":"AA=="}]"#[..]));
    for replacement in [
        r"\u0064ata:Image\/PNG;BASE64,AA==",
        r"data:image\/png;base64,AA\u003d=",
        r"data:image/png;base64\u002CAA==",
        r"data:image/png;base64\u002cAA\u003d=",
    ] {
        let escaped = body.replace("data:image/png;base64,AA==", replacement);
        assert_eq!(encoded(escaped.as_bytes()).unwrap(), wire);
    }
    let escaped = body
        .replace(
            "data:image/png;base64,AA==",
            r"\u0064ata:image\/png;base64\u002cAA==",
        )
        .replace("audio/wav", r"audio\/wav")
        .replace("/w==", r"\/w\u003d=");
    assert_eq!(encoded(escaped.as_bytes()).unwrap(), wire);
    let earlier_comma = body.replace(
        "data:image/png;base64,AA==",
        r"data:image\/png;base64\u002cAAA,",
    );
    assert_eq!(
        encoded(earlier_comma.as_bytes()),
        Err("invalid media base64")
    );
    for replacement in [
        "https://example.invalid/image.png",
        "data:image/png;base64,AA=",
        "data:application/pdf;base64,AA==",
    ] {
        let malformed = body.replace("data:image/png;base64,AA==", replacement);
        assert!(encoded(malformed.as_bytes()).is_err(), "{replacement}");
    }
    let object = body.replace(
        r#""data:image/png;base64,AA==""#,
        r#"{"content_type":"image/png","base64":"AA=="}"#,
    );
    assert_eq!(
        encoded(object.as_bytes()),
        Err("decision field must be a string")
    );
}

#[test]
fn media_data_urls_decode_percent_escapes_before_validating_base64() {
    let body = r#"{"model":"alias","input":[{"role":"user","content":[{"type":"input_image","image_url":"data:image/png;base64,+/8="}]}],"audio":["data:audio/wav;base64,AA=="],"questions":[{"type":"predicate","instructions":"Check"}]}"#;
    let escaped = body
        .replace(
            "data:image/png;base64,+/8=",
            r"data:Image\/PNG;BASE64\u002c%2b%2F8\u00253D",
        )
        .replace(
            "data:audio/wav;base64,AA==",
            "data:audio/wav;base64,%41A%3d%3D",
        );
    let wire = encoded(body.as_bytes()).unwrap();
    assert_eq!(encoded(escaped.as_bytes()).unwrap(), wire);
    let literal_plus = body.replace("+/8=", "+%2F8%3D");
    assert_eq!(encoded(literal_plus.as_bytes()).unwrap(), wire);

    for invalid in [
        "AA=%",
        "%GG%3D",
        "%FF%2F8%3D",
        "AB%3D%3D",
        "AA%3D",
        "AA%253D%3D",
    ] {
        let malformed = body.replace("+/8=", invalid);
        assert_eq!(
            encoded(malformed.as_bytes()),
            Err("invalid media base64"),
            "{invalid}"
        );
    }

    let object = body.replace(
        r#""data:audio/wav;base64,AA==""#,
        r#"{"content_type":"audio/wav","base64":"AA%3d%3D"}"#,
    );
    assert_eq!(encoded(object.as_bytes()), Err("invalid media base64"));
}

#[test]
fn user_message_type_defaults_to_message() {
    let body = |message: &str| {
        format!(
            r#"{{"model":"alias","input":[{message}],"questions":[{{"type":"predicate","instructions":"Check"}}]}}"#
        )
    };
    let explicit = body(r#"{"type":"message","role":"user","content":"Evidence"}"#);
    let implicit = body(r#"{"role":"user","content":"Evidence"}"#);
    let expected = encoded(explicit.as_bytes()).unwrap();
    assert_eq!(encoded(implicit.as_bytes()).unwrap(), expected);

    for message in [
        r#"{"type":"other","role":"user","content":"Evidence"}"#,
        r#"{"type":null,"role":"user","content":"Evidence"}"#,
        r#"{"role":"assistant","content":"Evidence"}"#,
        r#"{"content":"Evidence"}"#,
        r#"{"role":"user","content":"Evidence","extra":true}"#,
    ] {
        assert!(encoded(body(message).as_bytes()).is_err(), "{message}");
    }
}

#[test]
fn unsupported_and_ambiguous_requests_are_refused_before_encoding() {
    for body in [
        br#"{"model":"a","model":"b","input":"x","questions":[{"type":"predicate","instructions":"x"}]}"#.as_slice(),
        br#"{"model":"a","input":"x","questions":[]}"#,
        br#"{"model":"a","input":"x","stream":true,"questions":[{"type":"predicate","instructions":"x"}]}"#,
        br#"{"model":"a","input":"x","questions":[{"type":"box","instructions":"x"}]}"#,
        br#"{"model":"a","input":"x","questions":[{"type":"choice","instructions":"x","choices":[{"value":"same"},{"value":"sa\u006de"}]}]}"#,
        br#"{"model":"a","input":[{"type":"message","role":"assistant","content":"x"}],"questions":[{"type":"predicate","instructions":"x"}]}"#,
    ] {
        assert!(encoded(body).is_err(), "{}", String::from_utf8_lossy(body));
    }
    let question = r#"{"type":"predicate","instructions":"x"}"#;
    let body = format!(
        r#"{{"model":"a","input":"x","questions":[{}]}}"#,
        vec![question; 129].join(",")
    );
    assert!(openai_decisions::read::request(body.as_bytes()).is_err());
    let mut bytes = Vec::new();
    let mut bounded = decision::Output::new(&mut bytes, 3);
    bounded.raw(b"1234");
    assert!(bounded.finish().is_err());
    assert!(bytes.is_empty());
    assert!(decision::document(b"{}", 1).is_err());
    let deep = format!("{}0{}", "[".repeat(101), "]".repeat(101));
    assert!(decision::document(deep.as_bytes(), decision::REQUEST_LIMIT).is_err());
}

#[test]
fn malformed_provider_answers_do_not_become_success() {
    // Each answer has one fault, so the refusal it names is the check that found it.
    for (answer, expected) in [
        (
            br#"{"answers":{"unknown":{"type":"noul","noul":0.8,"confidence":0.8}}}"#.as_slice(),
            decision::MISSING,
        ),
        (
            br#"{"answers":{"q000":{"type":"noul","noul":0.8}}}"#,
            decision::MISSING,
        ),
        (
            br#"{"answers":{"q000":{"type":"noul","noul":0.2,"confidence":0.2}}}"#,
            "confidence contradicts probabilities",
        ),
        (
            br#"{"answers":{"q000":{"type":"noul","noul":1,"confidence":1}}}"#,
            "invalid noul probability",
        ),
        (
            br#"{"answers":{"q000":{"type":"choice","noul":0.8,"confidence":0.8}}}"#,
            "provider answer type mismatch",
        ),
        (
            br#"{"error":{"code":400},"answers":{"q000":{"type":"noul","noul":0.8,"confidence":0.8}}}"#,
            "provider returned an error in a success response",
        ),
        (
            br#"{"answers":{"q000":{"type":"noul","noul":0.8,"noul":0.7,"confidence":0.7}}}"#,
            crate::ir::request::DOCUMENT_INVALID_ERROR,
        ),
    ] {
        assert_eq!(
            normalized(PREDICATE, answer),
            Err(expected),
            "{}",
            String::from_utf8_lossy(answer)
        );
    }
}

#[test]
fn native_usage_is_exact_integer_tokens_with_no_decision_or_request_floor() {
    // Exact integer token counts up to the ledger column bound (i64::MAX micro-units) are read.
    for count in [0, 31, 9_223_372_036_853, 9_223_372_036_854] {
        let body = format!(
            r#"{{"usage":{{"total_input_tokens":{count},"total_output_tokens":0,"total_tokens":{count}}}}}"#
        );
        for chunk in [1, 7, 64] {
            let mut reading = FarEndReading::for_dialect(dialect::DIALECT_GEMINI);
            for piece in body.as_bytes().chunks(chunk) {
                reading.piece(piece);
            }
            let units = reading.counts(Some(200)).unwrap();
            assert_eq!(units[0], None);
            assert_eq!(units[3], None);
            assert_eq!(units[1].unwrap().amount, count);
            assert_eq!(units[1].unwrap().source, Source::Reported);
            assert_eq!(units[2].unwrap().amount, 0);
        }
    }
    for over in [9_223_372_036_855_u64, u64::MAX] {
        let body = format!(
            r#"{{"usage":{{"total_input_tokens":{over},"total_output_tokens":0,"total_tokens":{over}}}}}"#
        );
        let mut reading = FarEndReading::for_dialect(dialect::DIALECT_GEMINI);
        reading.piece(body.as_bytes());
        assert_eq!(
            reading.counts(Some(200)).unwrap_err(),
            crate::reading::UnreadableUsage("/usage/total_tokens")
        );
    }
    for value in ["null", "1.0", "1e3", "-1", "18446744073709551616", "\"3\""] {
        assert_eq!(decision::token(value.as_bytes()), None, "{value}");
    }
}

#[test]
fn missing_or_inconsistent_usage_preserves_only_known_siblings() {
    for (body, output, refused) in [
        (
            br#"{"usage":{"total_input_tokens":17,"total_output_tokens":0,"total_tokens":18}}"#
                .as_slice(),
            Some(0),
            true,
        ),
        (
            br#"{"usage":{"total_input_tokens":17,"total_output_tokens":null,"total_tokens":17}}"#,
            None,
            true,
        ),
        (
            br#"{"usage":{"total_input_tokens":17,"total_output_tokens":2,"total_tokens":19}}"#,
            None,
            true,
        ),
        (br#"{"usage":{"total_input_tokens":17}}"#, None, false),
    ] {
        let mut reading = FarEndReading::for_dialect(dialect::DIALECT_GEMINI);
        reading.piece(body);
        assert!(reading.counts(Some(200)).is_err());
        assert_eq!(reading.refused_count(), refused);
        let counts = reading.floored(Some(200));
        assert_eq!(counts[0], None);
        assert_eq!(counts[1].unwrap().amount, 17);
        assert_eq!(counts[2].map(|units| units.amount), output);
        assert_eq!(counts[3], None);
    }
    for (body, pointer) in [
        (
            br#"{"usage":{"total_output_tokens":2}}"#.as_slice(),
            "/usage/total_output_tokens",
        ),
        (
            br#"{"usage":{"total_input_tokens":17,"total_tokens":18}}"#,
            "/usage/total_tokens",
        ),
    ] {
        let mut reading = FarEndReading::for_dialect(dialect::DIALECT_GEMINI);
        reading.piece(body);
        assert_eq!(reading.counts(Some(200)).unwrap_err().0, pointer);
        assert!(reading.refused_count());
    }
    let mut empty = FarEndReading::for_dialect(dialect::DIALECT_GEMINI);
    empty.piece(b"{}");
    assert!(empty.counts(Some(200)).is_err());
    assert!(!empty.refused_count());
    assert_eq!(empty.floored(Some(200)), [None; 4]);
    let mut cut = FarEndReading::for_dialect(dialect::DIALECT_GEMINI);
    cut.piece(br#"{"usage":{"total_input_tokens":17,"total_output_tokens":0,"total_tokens":1"#);
    assert_eq!(cut.cut(Some(200))[1].unwrap().amount, 17);
    assert_eq!(cut.cut(Some(200))[0], None);
    assert_eq!(cut.cut(Some(503)), [None; 4]);
}

#[test]
fn native_usage_names_each_refusal_on_complete_and_cut_answers() {
    let total = "/usage/total_tokens";
    let input = "/usage/total_input_tokens";
    let output = "/usage/total_output_tokens";
    for ((i, o, t), first, refused) in [
        (("17", "2", "19"), output, [Some(total), None, Some(output)]),
        (
            ("17", "null", "19"),
            output,
            [Some(total), None, Some(output)],
        ),
        (("-1", "2", "19"), input, [None, Some(input), Some(output)]),
        (("-1", "0", "-1"), total, [Some(total), Some(input), None]),
    ] {
        let body = format!(
            r#"{{"usage":{{"total_input_tokens":{i},"total_output_tokens":{o},"total_tokens":{t}}}"#
        );
        let mut reading = FarEndReading::for_dialect(dialect::DIALECT_GEMINI);
        reading.piece(body.as_bytes());
        assert_eq!(reading.cut_refused(Some(200)), Some(first));
        assert_eq!(reading.refused_pointers(true), refused);
        reading.piece(b"}");
        assert_eq!(reading.counts(Some(200)).unwrap_err().0, first);
        assert_eq!(reading.refused_pointers(false), refused);
    }
}

#[test]
fn question_and_choice_boundary_ids_do_not_collide() {
    let question = r#"{"type":"predicate","instructions":"x"}"#;
    let body = format!(
        r#"{{"model":"a","input":"x","questions":[{}]}}"#,
        vec![question; 128].join(",")
    );
    let wire = encoded(body.as_bytes()).unwrap();
    let questions = doc::member(&wire, "questions").unwrap();
    assert_eq!(doc::distinct_keys(questions), Some(128));
    assert!(doc::member(questions, "q000").is_some());
    assert!(doc::member(questions, "q127").is_some());
    let options: Vec<_> = (0..255)
        .map(|at| format!(r#"{{"value":"option{at}"}}"#))
        .collect();
    let body = format!(
        r#"{{"model":"a","input":"x","questions":[{{"type":"choice","instructions":"x","choices":[{}]}}]}}"#,
        options.join(",")
    );
    let wire = encoded(body.as_bytes()).unwrap();
    let question = doc::member(doc::member(&wire, "questions").unwrap(), "q000").unwrap();
    let criteria = doc::member(question, "criteria").unwrap();
    assert_eq!(doc::distinct_keys(criteria), Some(255));
    assert!(doc::member(criteria, "c254").is_some());
}

#[test]
fn media_cardinality_limits_are_enforced_at_the_boundary() {
    let questions = r#"[{"type":"predicate","instructions":"x"}]"#;
    for (name, mime, maximum) in [("audio", "audio/wav", 4), ("videos", "video/mp4", 2)] {
        let clip = format!(r#""data:{mime};base64,AA==""#);
        for count in [maximum, maximum + 1] {
            let body = format!(
                r#"{{"model":"a","input":"x","{name}":[{}],"questions":{questions}}}"#,
                vec![clip.as_str(); count].join(",")
            );
            assert_eq!(encoded(body.as_bytes()).is_ok(), count == maximum);
        }
    }
    // An image is an ordered part of the input, never a top-level list.
    let part = r#"{"type":"input_image","image_url":"data:image/png;base64,AA=="}"#;
    for count in [16, 17] {
        let body = format!(
            r#"{{"model":"a","input":[{{"type":"message","role":"user","content":[{}]}}],"questions":{questions}}}"#,
            vec![part; count].join(",")
        );
        assert_eq!(encoded(body.as_bytes()).is_ok(), count == 16);
    }
    let body = format!(
        r#"{{"model":"a","input":"x","images":["data:image/png;base64,AA=="],"questions":{questions}}}"#
    );
    assert!(encoded(body.as_bytes()).is_err());
}

#[test]
fn a_supplied_usage_section_is_an_object() {
    let answers = r#"{"q000":{"type":"noul","noul":0.8,"confidence":0.8}}"#;
    let without = format!(r#"{{"answers":{answers}}}"#);
    assert!(normalized(PREDICATE, without.as_bytes()).is_ok());
    let null_usage = format!(r#"{{"answers":{answers},"usage":null}}"#);
    assert!(normalized(PREDICATE, null_usage.as_bytes()).is_ok());
    for invalid in [r#""unknown""#, "[]", "0"] {
        let body = format!(r#"{{"answers":{answers},"usage":{invalid}}}"#);
        assert!(matches!(
            normalized(PREDICATE, body.as_bytes()),
            Err("invalid provider usage object")
        ));
    }
}

#[test]
fn modality_metadata_is_validated_without_duplicating_token_billing() {
    let answer = String::from_utf8(ANSWER.to_vec()).unwrap().replace(
        r#""total_input_tokens":31"#,
        concat!(
            r#""input_tokens_by_modality":[{"modality":"t\u0065xt","tokens":25},"#,
            r#"{"modality":"image","tokens":2},{"modality":"audio","tokens":2},"#,
            r#"{"modality":"video","tokens":1},{"modality":"document","tokens":1}],"total_input_tokens":31"#,
        ),
    );
    let result = normalized(PREDICATE, answer.as_bytes()).unwrap();
    assert_eq!(
        doc::member(&result, "usage"),
        Some(
            &br#"{"input_tokens":31,"input_tokens_details":{"cache_write_tokens":0,"cached_tokens":0},"output_tokens":0,"output_tokens_details":{"reasoning_tokens":0},"total_tokens":31}"#[..]
        )
    );
    let bad = answer.replace(r#""tokens":25"#, r#""tokens":-1"#);
    assert!(normalized(PREDICATE, bad.as_bytes()).is_err());
    for invalid in ["TEXT", "other"] {
        let bad = answer.replace(r"t\u0065xt", invalid);
        assert!(normalized(PREDICATE, bad.as_bytes()).is_err(), "{invalid}");
        let mut reading = FarEndReading::for_dialect(dialect::DIALECT_GEMINI);
        reading.piece(bad.as_bytes());
        let counts = reading.counts(Some(200)).unwrap();
        assert_eq!(counts[1].unwrap().amount, 31);
        assert_eq!(counts[2].unwrap().amount, 0);
    }
    let inconsistent = answer.replace(r#""total_tokens":31"#, r#""total_tokens":32"#);
    let result = normalized(PREDICATE, inconsistent.as_bytes()).unwrap();
    assert_eq!(
        doc::member(doc::member(&result, "usage").unwrap(), "total_tokens"),
        None
    );
}

#[test]
fn sibling_modality_metadata_uses_the_same_validation_and_headline_counts() {
    let answer = core::str::from_utf8(ANSWER).unwrap();
    let expected = normalized(PREDICATE, ANSWER).unwrap();
    let entry = r#"{"modality":"text","tokens":1}"#;
    let bounded = format!("[{}]", [entry; 16].join(","));
    let oversized = format!("[{}]", [entry; 17].join(","));
    for name in [
        "cached_tokens_by_modality",
        "output_tokens_by_modality",
        "tool_use_tokens_by_modality",
    ] {
        let with_metadata = |metadata: &str| {
            answer.replace(
                r#""total_input_tokens":31"#,
                &format!(r#""{name}":{metadata},"total_input_tokens":31"#),
            )
        };
        let valid = with_metadata(&bounded);
        assert_eq!(
            normalized(PREDICATE, valid.as_bytes()).unwrap(),
            expected,
            "{name}"
        );
        for invalid in [
            "{}",
            r#"[{"modality":"unknown","tokens":1}]"#,
            r#"[{"modality":"text","tokens":-1}]"#,
            &oversized,
        ] {
            let bad = with_metadata(invalid);
            assert!(
                normalized(PREDICATE, bad.as_bytes()).is_err(),
                "{name} {invalid}"
            );
            let mut reading = FarEndReading::for_dialect(dialect::DIALECT_GEMINI);
            reading.piece(bad.as_bytes());
            let counts = reading.counts(Some(200)).unwrap();
            assert_eq!(counts[1].unwrap().amount, 31);
            assert_eq!(counts[2].unwrap().amount, 0);
        }
    }
}

/// OpenAI's Decision object states every answer's `name`: the question's name, or `null` for an
/// unnamed question (`name: string or null`, vendor_spec/openai-create-decision.md).
#[test]
fn an_unnamed_questions_answer_states_a_null_name() {
    let result = normalized(PREDICATE, ANSWER).unwrap();
    let answer = doc::Elems::new(doc::member(&result, "answers").unwrap())
        .unwrap()
        .next()
        .unwrap();
    assert_eq!(doc::member(answer, "name"), Some(&b"null"[..]));
}

/// Distinct choice values are told apart without comparing each with every earlier one: 255 long
/// values that share a prefix are judged in about n log n comparisons of that prefix, not n².
#[test]
fn distinct_choice_values_are_judged_without_comparing_every_pair() {
    use crate::counts::{get, UNESCAPED_STEPS};
    let prefix = "x".repeat(1000);
    let choices: Vec<String> = (0..255)
        .map(|at| format!(r#"{{"value":"{prefix}{at:03}"}}"#))
        .collect();
    let body = format!(
        r#"{{"model":"m","input":"x","questions":[{{"type":"choice","instructions":"Pick","choices":[{}]}}]}}"#,
        choices.join(",")
    );
    let before = get(&UNESCAPED_STEPS);
    assert!(openai_decisions::read::request(body.as_bytes()).is_ok());
    let steps = get(&UNESCAPED_STEPS) - before;
    // Every pair compared steps through about 255 * 254 / 2 * 2 * 1003 string bytes (65 M).
    assert!(steps < 255 * 255 * 1000 / 4, "{steps} string steps");
}

/// A reply is read in walks proportional to its length: each question's answer, and each option's
/// probability, is found in one walk of the object that holds it, never by a walk of that whole
/// object per question or per option.
#[test]
fn a_reply_is_read_without_a_walk_per_question_or_per_option() {
    use crate::counts::{get, WALKED_BYTES};
    let walked = |body: &str, answer: &str| {
        let before = get(&WALKED_BYTES);
        normalized(body.as_bytes(), answer.as_bytes()).unwrap();
        get(&WALKED_BYTES) - before
    };

    // 128 predicates, each answer padded with a member the reader passes over.
    let questions: Vec<&str> = (0..128)
        .map(|_| r#"{"type":"predicate","instructions":"Is it true?"}"#)
        .collect();
    let body = format!(
        r#"{{"model":"m","input":"x","questions":[{}]}}"#,
        questions.join(",")
    );
    let pad = "p".repeat(500);
    let answers: Vec<String> = (0..128)
        .map(|at| {
            format!(r#""q{at:03}":{{"type":"noul","noul":0.8,"confidence":0.8,"pad":"{pad}"}}"#)
        })
        .collect();
    let answer = format!(r#"{{"answers":{{{}}}}}"#, answers.join(","));
    let read = walked(&body, &answer);
    assert!(
        read < 32 * (body.len() + answer.len()),
        "{read} bytes walked for {} bytes",
        body.len() + answer.len()
    );

    // One choice of 255 options, each probability spelled long.
    let choices: Vec<String> = (0..255)
        .map(|at| format!(r#"{{"value":"v{at:03}"}}"#))
        .collect();
    let body = format!(
        r#"{{"model":"m","input":"x","questions":[{{"type":"choice","instructions":"Pick","choices":[{}]}}]}}"#,
        choices.join(",")
    );
    // One certain option: the distribution sums to one and the choice is its most likely.
    let digits = "0".repeat(200);
    let probabilities: Vec<String> = (0..255)
        .map(|at| format!(r#""c{at:03}":{}.{digits}"#, u8::from(at == 0)))
        .collect();
    let answer = format!(
        r#"{{"answers":{{"q000":{{"type":"choice","choice":"c000","confidence":1,"probabilities":{{{}}}}}}}}}"#,
        probabilities.join(",")
    );
    let read = walked(&body, &answer);
    assert!(
        read < 32 * (body.len() + answer.len()),
        "{read} bytes walked for {} bytes",
        body.len() + answer.len()
    );
    let empty = answer
        .replace("1.", "0.")
        .replace(r#""confidence":1"#, r#""confidence":0"#);
    assert_eq!(
        normalized(body.as_bytes(), empty.as_bytes()),
        Err("unnormalized provider probabilities")
    );
}

#[test]
fn choice_options_detect_escaped_duplicates_across_spill_boundary() {
    let make_body = |values: &[String]| -> String {
        let choices: Vec<String> = values
            .iter()
            .map(|v| format!(r#"{{"value":"{v}"}}"#))
            .collect();
        format!(
            r#"{{"model":"m","input":"x","questions":[{{"type":"choice","instructions":"Pick","choices":[{}]}}]}}"#,
            choices.join(",")
        )
    };

    for count in [16usize, 17, 20] {
        let values: Vec<String> = (0..count).map(|i| format!("v{i:02}")).collect();
        assert!(
            openai_decisions::read::request(make_body(&values).as_bytes()).is_ok(),
            "count={count}"
        );
    }

    let mut dup_spilled: Vec<String> = (0..18).map(|i| format!("v{i:02}")).collect();
    dup_spilled.push(r"\u007600".to_string());
    assert_eq!(
        openai_decisions::read::request(make_body(&dup_spilled).as_bytes()).err(),
        Some("duplicate typed choice value")
    );

    let mut escaped_first: Vec<String> = (0..18)
        .map(|i| {
            if i == 0 {
                r"\u007600".to_string()
            } else {
                format!("v{i:02}")
            }
        })
        .collect();
    escaped_first.push("v00".to_string());
    assert_eq!(
        openai_decisions::read::request(make_body(&escaped_first).as_bytes()).err(),
        Some("duplicate typed choice value")
    );
}

/// A browser recording's data URL names its codec between the media type and `;base64`.
#[test]
fn a_data_url_media_type_may_carry_parameters() {
    let body = |url: &str| {
        format!(
            r#"{{"model":"a","input":"x","audio":["{url}"],"questions":[{{"type":"predicate","instructions":"x"}}]}}"#
        )
    };
    let plain = encoded(body("data:audio/webm;base64,AA==").as_bytes()).unwrap();
    for url in [
        "data:audio/webm;codecs=opus;base64,AA==",
        "data:audio/webm;codecs=opus;rate=48000;BASE64,AA==",
        r"data:audio\/webm;codecs=opus;base64\u002cAA==",
    ] {
        assert_eq!(encoded(body(url).as_bytes()).as_ref(), Ok(&plain), "{url}");
    }
    for url in [
        "data:audio/webm,AA==",
        "data:audio/webm;base64;codecs=opus,AA==",
    ] {
        assert_eq!(
            encoded(body(url).as_bytes()),
            Err("invalid base64 media type"),
            "{url}"
        );
    }
}

#[test]
fn openai_usage_omits_counts_above_int32_max() {
    let at_max = br#"{"answers":{"q000":{"type":"noul","noul":0.8,"confidence":0.8}},"usage":{"total_input_tokens":2147483647,"total_output_tokens":0,"total_tokens":2147483647}}"#;
    let out = normalized(PREDICATE, at_max).unwrap();
    let usage = doc::member(&out, "usage").unwrap();
    assert_eq!(doc::member(usage, "input_tokens"), Some(&b"2147483647"[..]));
    assert_eq!(doc::member(usage, "output_tokens"), Some(&b"0"[..]));
    assert_eq!(doc::member(usage, "total_tokens"), Some(&b"2147483647"[..]));

    let over_max = br#"{"answers":{"q000":{"type":"noul","noul":0.8,"confidence":0.8}},"usage":{"total_input_tokens":2147483648,"total_output_tokens":0,"total_tokens":2147483648}}"#;
    let out = normalized(PREDICATE, over_max).unwrap();
    let usage = doc::member(&out, "usage").unwrap();
    assert_eq!(doc::member(usage, "input_tokens"), None);
    assert_eq!(doc::member(usage, "output_tokens"), Some(&b"0"[..]));
    assert_eq!(doc::member(usage, "total_tokens"), None);
}
