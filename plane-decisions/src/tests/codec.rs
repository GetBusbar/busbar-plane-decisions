use super::*;

/// The raw bytes at one declared pointer of a body: the crate's tests' reference reader (the door
/// reads the far end's answer in one pass instead).
pub(crate) fn read_raw<'u>(body: &'u [u8], pointer: &str) -> Option<&'u [u8]> {
    match busbar_contract::spans::resolve_pointer(body, pointer) {
        busbar_contract::spans::Resolved::Found(span) => body.get(span.start..span.end),
        _ => None,
    }
}

const SUCCESS: &[u8] =
    br#"{"request_id":"req_1","usage":{"units":42},"answers":{"decision":"approve"}}"#;

#[test]
fn reads_the_declared_pointers_off_a_success_body() {
    assert_eq!(read_raw(SUCCESS, PTR_USAGE_UNITS), Some(&b"42"[..]));
    assert_eq!(read_raw(SUCCESS, PTR_USAGE_INPUT_TOKENS), None);
}

/// A request is read at its top-level `model` alone (DECISIONS D8b), never at a `model` nested in
/// its `state`.
#[test]
fn a_request_is_read_at_its_top_level_model() {
    assert_eq!(
        read_raw(br#"{"state":{"model":"inner"},"model":"jev"}"#, PTR_MODEL),
        Some(&br#""jev""#[..])
    );
    assert_eq!(read_raw(br#"{"state":{"model":"inner"}}"#, PTR_MODEL), None);
}

/// No pointer the plane reads passes through a `state` or `answers` member (a member merely
/// spelled with those letters, as NanoJev's `/execution/states`, is another member).
#[test]
fn no_declared_pointer_names_state_or_answers() {
    for p in [
        PTR_MODEL,
        PTR_USAGE_UNITS,
        PTR_USAGE_INPUT_TOKENS,
        PTR_USAGE_OUTPUT_TOKENS,
        PTR_EXECUTION_STATES,
    ] {
        assert!(
            !p.split('/').any(|seg| seg == "state" || seg == "answers"),
            "{p}"
        );
    }
}

#[test]
fn the_error_body_is_the_dialects_shape() {
    assert_eq!(
        error_body("not_found", "no \"such\" model"),
        br#"{"detail":{"error_type":"not_found","message":"no \"such\" model"}}"#
    );
    let message = "a\\b\nline\u{1}ctl \"q\"";
    let body = error_body("not_found", message);
    let parsed: serde_json::Value = serde_json::from_slice(&body).expect("valid JSON");
    assert_eq!(parsed["detail"]["message"], message);
}

/// The error body is the bytes the `format!` of two `Value`s wrote, for every escape serde makes.
#[test]
fn the_error_body_is_the_formatted_value_body() {
    for (code, message) in [
        ("internal", ""),
        ("invalid_params", "no \"such\" model"),
        ("rate_limit", "back\\slash / slash \u{e9} \u{1f600}"),
        ("x", "\u{0}\u{1}\u{8}\u{9}\u{a}\u{c}\u{d}\u{1f}\u{7f}"),
    ] {
        let formatted = format!(
            "{{\"error\":{{\"code\":{},\"message\":{}}}}}",
            serde_json::Value::from(code),
            serde_json::Value::from(message),
        );
        assert_eq!(error_body(code, message), formatted.into_bytes());
    }
}

/// The error body is the bytes the `format!` of two `Value`s wrote, for every escape serde makes.
#[test]
fn the_error_body_is_the_formatted_value_body() {
    for (code, message) in [
        ("internal", ""),
        ("invalid_params", "no \"such\" model"),
        ("rate_limit", "back\\slash / slash \u{e9} \u{1f600}"),
        ("x", "\u{0}\u{1}\u{8}\u{9}\u{a}\u{c}\u{d}\u{1f}\u{7f}"),
    ] {
        let formatted = format!(
            "{{\"error\":{{\"code\":{},\"message\":{}}}}}",
            serde_json::Value::from(code),
            serde_json::Value::from(message),
        );
        assert_eq!(error_body(code, message), formatted.into_bytes());
    }
}

/// [`put_error_body`], collected.
fn error_body(code: &str, message: &str) -> Vec<u8> {
    let mut out = Vec::new();
    put_error_body(code, message, &mut |piece| out.extend_from_slice(piece));
    out
}
