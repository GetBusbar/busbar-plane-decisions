//! The `/v1/decisions` limits at their boundaries: the document's bytes and nesting, the options
//! of a choice and the levels of a score, and the decoded inline media a request carries.
use crate::dialect::{gemini_decisions::write, openai_decisions};
use crate::ir::decision::{self, Request};

const DOCUMENT_ERROR: &str = "decision document exceeds byte or depth limit";

/// The request as an attempt reads it: the document check, then the parse.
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

/// A request carrying four audio clips whose decoded sizes are `sizes`, each a `wav` of `A` bytes
/// base64-encoded (a size that is not a multiple of three ends in padding).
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
    // Exactly the limit: accepted.
    let at_limit = audio_body([each; 4]);
    let out = encoded(at_limit.as_bytes()).expect("media at the limit is accepted");
    assert!(out.len() > MEDIA_LIMIT);
    drop(out);
    drop(at_limit);
    // One decoded byte over: refused, though no one clip is large.
    let over = audio_body([each, each, each, each + 1]);
    assert_eq!(
        encoded(over.as_bytes()),
        Err("decoded media exceeds 20 MiB")
    );
    // Just under is accepted.
    let under = audio_body([each, each, each, each - 1]);
    assert!(encoded(under.as_bytes()).is_ok());
}
