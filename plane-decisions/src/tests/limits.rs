use crate::dialect::{gemini_decisions::write, openai_decisions};
use crate::ir::decision::{self, Request};

const DOCUMENT_ERROR: &str = "decision document exceeds byte or depth limit";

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

fn nested(depth: usize) -> Vec<u8> {
    format!("{}{}", "[".repeat(depth), "]".repeat(depth)).into_bytes()
}

#[test]
fn a_document_nested_exactly_100_deep_is_accepted_and_101_refused() {
    let limit = decision::REQUEST_LIMIT;
    assert_eq!(decision::bounded(&nested(100), limit), Ok(()));
    assert_eq!(decision::document(&nested(100), limit), Ok(()));
    assert_eq!(decision::bounded(&nested(101), limit), Err(DOCUMENT_ERROR));
    assert_eq!(decision::document(&nested(101), limit), Err(DOCUMENT_ERROR));
}

#[test]
fn a_document_of_exactly_the_limit_is_accepted_and_one_more_byte_refused() {
    for limit in [2_usize, 64, 4096] {
        let mut body = vec![b' '; limit];
        body[0] = b'[';
        body[limit - 1] = b']';
        assert_eq!(decision::bounded(&body, limit), Ok(()), "{limit}");
        assert_eq!(decision::document(&body, limit), Ok(()), "{limit}");
        body.push(b' ');
        assert_eq!(decision::bounded(&body, limit), Err(DOCUMENT_ERROR));
        assert_eq!(decision::document(&body, limit), Err(DOCUMENT_ERROR));
    }
    assert_eq!(decision::bounded(b"", 0), Ok(()));
    assert_eq!(decision::bounded(b" ", 0), Err(DOCUMENT_ERROR));
}

fn choice_body(options: usize) -> String {
    let values: Vec<String> = (0..options)
        .map(|at| format!(r#"{{"value":"v{at}"}}"#))
        .collect();
    format!(
        r#"{{"model":"m","input":"x","questions":[{{"type":"choice","instructions":"i","choices":[{}]}}]}}"#,
        values.join(",")
    )
}

fn score_body(levels: usize) -> String {
    let labels: Vec<String> = (0..levels)
        .map(|at| format!(r#"{{"label":"l{at}"}}"#))
        .collect();
    format!(
        r#"{{"model":"m","input":"x","questions":[{{"type":"score","instructions":"i","levels":[{}]}}]}}"#,
        labels.join(",")
    )
}

#[test]
fn a_choice_question_has_two_to_255_options() {
    assert_eq!(
        parsed(choice_body(1).as_bytes()).err(),
        Some("choice requires 2 to 255 options")
    );
    assert!(parsed(choice_body(2).as_bytes()).is_ok());
    assert!(parsed(choice_body(255).as_bytes()).is_ok());
    assert_eq!(
        parsed(choice_body(256).as_bytes()).err(),
        Some("too many decision options")
    );
}

#[test]
fn a_score_question_has_two_to_ten_levels() {
    assert_eq!(
        parsed(score_body(1).as_bytes()).err(),
        Some("score accepts 2 to 10 levels")
    );
    assert!(parsed(score_body(2).as_bytes()).is_ok());
    assert!(parsed(score_body(10).as_bytes()).is_ok());
    assert_eq!(
        parsed(score_body(11).as_bytes()).err(),
        Some("too many decision options")
    );
}

const MEDIA_LIMIT: usize = 20 * 1024 * 1024;

fn audio_body(sizes: [usize; 4]) -> String {
    let clip = |size: usize| {
        let mut data = "AAAA".repeat(size / 3);
        match size % 3 {
            0 => {}
            1 => data.push_str("AA=="),
            _ => data.push_str("AAA="),
        }
        format!(r#"{{"content_type":"audio/wav","base64":"{data}"}}"#)
    };
    let clips: Vec<String> = sizes.into_iter().map(clip).collect();
    format!(
        r#"{{"model":"m","input":"x","audio":[{}],"questions":[{{"type":"predicate","instructions":"i"}}]}}"#,
        clips.join(",")
    )
}

#[test]
fn decoded_media_is_bounded_at_20_mib_in_aggregate() {
    let each = MEDIA_LIMIT / 4;
    let at_limit = audio_body([each; 4]);
    let out = encoded(at_limit.as_bytes()).expect("media at the limit is accepted");
    assert!(out.len() > MEDIA_LIMIT);
    drop(out);
    drop(at_limit);
    let over = audio_body([each, each, each, each + 1]);
    assert_eq!(
        encoded(over.as_bytes()),
        Err("decoded media exceeds 20 MiB")
    );
    let under = audio_body([each, each, each, each - 1]);
    assert!(encoded(under.as_bytes()).is_ok());
}

#[test]
fn decision_document_validates_in_one_fused_pass() {
    use crate::counts::{get, VALIDITY_WALKS, WALKED_BYTES};

    let pad = "x".repeat(4096);
    let body = format!(
        r#"{{"model":"m","input":"{pad}","questions":[{{"type":"predicate","instructions":"ok"}}]}}"#
    );
    let walks_before = get(&VALIDITY_WALKS);
    let walked_before = get(&WALKED_BYTES);
    assert_eq!(
        decision::document(body.as_bytes(), decision::REQUEST_LIMIT),
        Ok(())
    );
    assert_eq!(get(&VALIDITY_WALKS) - walks_before, 1);
    assert_eq!(
        get(&WALKED_BYTES) - walked_before,
        0,
        "decision::document must validate depth, syntax, and unique keys in one fused pass"
    );
}

#[test]
fn decision_document_enforces_escaped_duplicates_spill_and_precedence() {
    const INVALID_OR_DUP: &str = "invalid decision JSON or duplicate object member";
    let limit = decision::REQUEST_LIMIT;

    let make_obj = |keys: &[String]| -> String {
        let pairs: Vec<String> = keys
            .iter()
            .enumerate()
            .map(|(i, k)| format!(r#""{k}":{i}"#))
            .collect();
        format!("{{{}}}", pairs.join(","))
    };

    for count in [16usize, 17, 20] {
        let keys: Vec<String> = (0..count).map(|i| format!("k{i:02}")).collect();
        assert_eq!(
            decision::document(make_obj(&keys).as_bytes(), limit),
            Ok(()),
            "count={count}"
        );
    }

    let mut dup_spilled: Vec<String> = (0..18).map(|i| format!("k{i:02}")).collect();
    dup_spilled.push(r"\u006b00".to_string());
    assert_eq!(
        decision::document(make_obj(&dup_spilled).as_bytes(), limit),
        Err(INVALID_OR_DUP)
    );

    let mut escaped_first: Vec<String> = (0..18)
        .map(|i| {
            if i == 0 {
                r"\u006b00".to_string()
            } else {
                format!("k{i:02}")
            }
        })
        .collect();
    escaped_first.push("k00".to_string());
    assert_eq!(
        decision::document(make_obj(&escaped_first).as_bytes(), limit),
        Err(INVALID_OR_DUP)
    );

    // Depth limit takes precedence over duplicate keys and invalid UTF-8.
    let deep = format!(
        r#"{{"a":1,"a":2,"deep":{}{}}}"#,
        "[".repeat(100),
        "]".repeat(100)
    );
    assert_eq!(
        decision::document(deep.as_bytes(), limit),
        Err(DOCUMENT_ERROR)
    );

    let mut bad_utf8_deep = vec![0xFFu8];
    bad_utf8_deep.extend_from_slice(&nested(101));
    assert_eq!(
        decision::document(&bad_utf8_deep, limit),
        Err(DOCUMENT_ERROR)
    );

    // Byte limit takes precedence over invalid syntax.
    assert_eq!(decision::document(b"not json", 4), Err(DOCUMENT_ERROR));
}

/// Member names are told apart at their first differing byte: one long name costs its own length
/// once, never once per other name, and the order is still that of the decoded text.
#[test]
fn a_long_member_name_is_not_read_again_for_every_other_name() {
    use crate::counts::key_bytes;
    use crate::doc::Spelled;
    use std::fmt::Write as _;

    let long = "x".repeat(1024 * 1024);
    for name in [format!("A{long}"), format!(r"A{long}\n")] {
        let mut body = format!(r#"{{"model":"m","{name}":0"#);
        // Each short name sorts just after the long one, so each insertion meets it.
        for at in (0..10_000).rev() {
            write!(body, r#","B{at:07}":0"#).unwrap();
        }
        body.push('}');
        let before = key_bytes();
        assert_eq!(
            decision::document(body.as_bytes(), decision::REQUEST_LIMIT),
            Ok(())
        );
        let facts = decision::RequestFacts::read_bounded(body.as_bytes(), decision::REQUEST_LIMIT);
        assert_eq!(facts.document_error, None);
        let read = key_bytes() - before;
        // Rescanning the long name costs 2 * 10,000 * 1 MiB.
        assert!(read < 16 * body.len(), "{read} for {} bytes", body.len());
    }

    let names = [
        r#""""#,
        r#""a""#,
        r#""ab""#,
        r#""b""#,
        r#""\u0061""#,
        r#""\u0061b""#,
        r#""a\u0062""#,
        r#""a\\""#,
        r#""a\n""#,
        r#""a\u0000""#,
        r#""é""#,
        r#""\u00e9""#,
        r#""😀""#,
        r#""\ud83d\ude00""#,
        r#""\uffff""#,
    ];
    let decoded =
        |name: &str| busbar_plugin_sdk::json::parse::<String>(name.as_bytes()).expect("a string");
    for left in names {
        for right in names {
            let (a, b) = (Spelled(left.as_bytes()), Spelled(right.as_bytes()));
            let expected = decoded(left).cmp(&decoded(right));
            assert_eq!(a.cmp(&b), expected, "{left} and {right}");
            assert_eq!(a == b, expected.is_eq(), "{left} and {right}");
        }
    }
}
