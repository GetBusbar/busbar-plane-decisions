use super::*;

const PTR_MODEL: &str = "/model";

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

#[test]
fn a_request_is_read_at_its_top_level_model() {
    use crate::ir::request::{named_in, read_model};
    let both = read_model(br#"{"state":{"model":"inner"},"model":"jev"}"#);
    assert_eq!(named_in(&both), Ok(Some("jev")));
    let nested = read_model(br#"{"state":{"model":"inner"}}"#);
    assert_eq!(named_in(&nested), Ok(None));
}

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
    fn json_val<V: JsonValueTrait>(v: &V) -> &V {
        v
    }
    let parsed: busbar_plugin_sdk::json::Value =
        busbar_plugin_sdk::json::parse(&body).expect("valid JSON");
    assert_eq!(
        json_val(&parsed)["detail"]["message"].as_str(),
        Some(message)
    );
}

fn error_body(code: &str, message: &str) -> Vec<u8> {
    let mut out = Vec::new();
    put_error_body(code, message, &mut |piece| out.extend_from_slice(piece));
    out
}
