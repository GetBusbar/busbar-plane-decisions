use super::*;

/// The pointer a request names the model it is routed over at: its top-level `model`. Routing
/// metadata, never decision content.
const PTR_MODEL: &str = "/model";

/// The raw bytes at one declared pointer of a body: the crate's tests' reference reader (the plane
/// reads the far end's answer in one pass instead).
pub(crate) fn read_raw<'u>(body: &'u [u8], pointer: &str) -> Option<&'u [u8]> {
    let mut at = crate::doc::trimmed(body)?;
    for key in pointer.split('/').skip(1) {
        at = crate::doc::member(at, key)?;
    }
    Some(at)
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
    use busbar_plugin_sdk::json::JsonValueTrait;
    let parsed: busbar_plugin_sdk::json::Value =
        busbar_plugin_sdk::json::parse(&body).expect("valid JSON");
    assert_eq!(parsed["detail"]["message"].as_str(), Some(message));
}

/// [`put_error_body`], collected.
fn error_body(code: &str, message: &str) -> Vec<u8> {
    let mut out = Vec::new();
    put_error_body(code, message, &mut |piece| out.extend_from_slice(piece));
    out
}
