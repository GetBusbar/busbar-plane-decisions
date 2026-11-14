// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Hook projection exercised through the plane door ABI.

#![allow(unsafe_code)]

mod door_harness;

use busbar_contract::abi::mechanism::call::Outcome;
use door_harness::{open, open_with, Bufs, Given};

const SYSTEMONE: &str = "/v1/systemone";
const TWO: &str = r#"{"models":{"a":{"provider":"typesafe"},"b":{"provider":"typesafe"}}}"#;

/// A hook's rewrite envelope, as the kernel hands it: one turn whose content is the
/// request document `document`.
fn rewrite_of(document: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "messages": [{ "role": "user", "content": document }],
        "tools": [],
    }))
    .expect("JSON")
}

#[test]
fn a_decisions_request_is_projected_for_the_hooks() {
    let door = open(TWO);
    let body = br#"{"model":"b", "state":{"amount":7}}"#;
    assert_eq!(door.arrive(1, body).outcome, Outcome::Ready);
    let view = door.project(1, SYSTEMONE, body, None);
    assert_eq!(view.outcome, Some(Outcome::Ready), "{view:?}");
    assert_eq!(
        (view.pool.as_str(), view.dialect.as_str()),
        ("b", "jev"),
        "{view:?}"
    );
    let text = String::from_utf8(body.to_vec()).expect("UTF-8");
    assert_eq!(view.turns, vec![("user".to_string(), text.clone())]);
    assert_eq!(
        (view.message_count, view.total_chars),
        (1, text.chars().count() as u64)
    );
    assert_eq!(view.body.as_deref(), Some(&body[..]));
    assert_eq!(view.rewritten, None, "no rewrite was handed");
}

/// The second dialect's request is projected in its own dialect, over its own models.
#[test]
fn a_nanojev_request_is_projected_in_its_dialect() {
    let door = open_with(
        r#"{"models":{"n":{"provider":"np"},"j":{"provider":"typesafe"}}}"#,
        &[("np", "nanojev"), ("typesafe", "jev")],
    );
    let body = br#"{"input":{}}"#;
    let view = door.project(1, "/api/evaluate", body, None);
    assert_eq!(
        (view.outcome, view.pool.as_str(), view.dialect.as_str()),
        (Some(Outcome::Ready), "n", "nanojev"),
        "{view:?}"
    );
}

#[test]
fn a_rewrite_alters_the_request_the_far_end_receives() {
    let door = open(TWO);
    let body = b"{\"model\":\"a\",  \"state\":{\"amount\":7}, \"trace\":\"t-1\"}";
    assert_eq!(door.arrive(1, body).outcome, Outcome::Ready);
    let view = door.project(
        1,
        SYSTEMONE,
        body,
        Some(&rewrite_of(r#"{"state":{"amount":0}}"#)),
    );

    let want: &[u8] = br#"{"model":"a","state":{"amount":0}}"#;
    assert_eq!(view.outcome, Some(Outcome::Ready), "{view:?}");
    assert_eq!(view.rewritten.as_deref(), Some(want), "{view:?}");
    assert_eq!(
        view.body.as_deref(),
        Some(want),
        "the rewritten request is projected"
    );

    let kept = view.rewritten.expect("a rewritten body is answered");
    let mut bufs = Bufs::new(1 << 16);
    door.piece(1, Given::attempt(1), &mut bufs);
    let sent = door.piece(1, Given::caller(&kept), &mut bufs);
    assert!(sent.far, "{sent:?}");
    assert_eq!(sent.bytes, want);
}

/// RED (audit r1 r1-prod0-1): a rewrite that leaves the request as it was is still a rewrite: the
/// door answers the request's own bytes as `rewritten` (never "no rewrite"), so the kernel keeps them.
#[test]
fn an_identity_rewrite_is_answered_as_the_request() {
    for document in [r#"{"state":{}}"#, r#"{"model":"a","state":{}}"#] {
        let door = open(TWO);
        let body = b"{\"model\":\"a\",  \"state\":{ }}";
        assert_eq!(door.arrive(1, body).outcome, Outcome::Ready);
        let view = door.project(1, SYSTEMONE, body, Some(&rewrite_of(document)));
        assert_eq!(view.outcome, Some(Outcome::Ready), "{view:?}");
        assert_eq!(view.rewritten.as_deref(), Some(&body[..]), "{view:?}");
        assert_eq!(view.body.as_deref(), Some(&body[..]), "{view:?}");
    }
}

/// Redaction by omission: a member the hook's document omits is dropped from the
/// request, so a hook redacts by omission.
#[test]
fn a_rewrite_redacts_by_omission() {
    let door = open(TWO);
    let body = br#"{"model":"a","state":{"amount":7},"pii":{"ssn":"123-45-6789"}}"#;
    let view = door.project(
        1,
        SYSTEMONE,
        body,
        Some(&rewrite_of(r#"{"state":{"amount":7}}"#)),
    );
    let want: &[u8] = br#"{"model":"a","state":{"amount":7}}"#;
    assert_eq!(view.rewritten.as_deref(), Some(want), "{view:?}");
}

#[test]
fn a_redaction_applies_over_a_deeply_nested_body() {
    let door = open(TWO);
    let deep = format!("{}{}", "[".repeat(70), "]".repeat(70));
    let body =
        format!(r#"{{"model":"a","deep":{deep},"pii":{{"ssn":"123-45-6789"}},"state":{{}}}}"#);
    let view = door.project(
        1,
        SYSTEMONE,
        body.as_bytes(),
        Some(&rewrite_of(r#"{"state":{},"deep":[]}"#)),
    );
    assert_eq!(view.outcome, Some(Outcome::Ready), "{view:?}");
    let kept = view.rewritten.expect("the hook's rewrite applies");
    assert!(
        !String::from_utf8_lossy(&kept).contains("123-45-6789"),
        "the omitted field reaches the far end"
    );

    let mut bufs = Bufs::new(1 << 16);
    assert_eq!(door.arrive(1, br#"{"model":"a"}"#).outcome, Outcome::Ready);
    door.piece(1, Given::attempt(1), &mut bufs);
    let sent = door.piece(1, Given::caller(&kept), &mut bufs);
    assert!(sent.far, "{sent:?}");
    assert_eq!(
        sent.bytes, kept,
        "the far end is sent the kept rewrite, byte for byte"
    );
}

#[test]
fn a_rewrite_naming_another_model_is_refused() {
    let door = open(TWO);
    let body = br#"{"model":"a","state":{}}"#;
    let switched = door.project(
        1,
        SYSTEMONE,
        body,
        Some(&rewrite_of(r#"{"model":"b","state":{}}"#)),
    );
    assert_eq!(switched.outcome, Some(Outcome::Refused), "{switched:?}");
    // The refusal is the plane's, and its log says so, naming the model the rewrite tried.
    assert!(
        switched
            .logs
            .iter()
            .any(|l| l.contains("names another model, `b`")),
        "{:?}",
        switched.logs
    );
    let same = door.project(
        1,
        SYSTEMONE,
        body,
        Some(&rewrite_of(r#"{"model":"a","state":{"x":1}}"#)),
    );
    assert_eq!(
        same.rewritten.as_deref(),
        Some(&br#"{"model":"a","state":{"x":1}}"#[..]),
        "{same:?}"
    );
}

#[test]
fn a_refused_rewrite_cannot_inject_control_characters_into_its_log() {
    let door = open(TWO);
    let body = br#"{"model":"a","state":{}}"#;
    let document = serde_json::json!({"model": "forged\n\r\u{1b}[31m", "state": {}}).to_string();
    let view = door.project(1, SYSTEMONE, body, Some(&rewrite_of(&document)));
    assert_eq!(view.outcome, Some(Outcome::Refused), "{view:?}");
    let log = view
        .logs
        .iter()
        .find(|line| line.contains("names another model"))
        .expect("refusal log");
    assert!(log.contains(r"forged\n\r\u{1b}[31m"), "{log:?}");
    assert!(!log.chars().any(char::is_control), "{log:?}");
}

/// A rewrite that does not apply leaves the request as it was: the view is the caller's
/// request, and nothing is answered as rewritten.
#[test]
fn a_rewrite_that_does_not_apply_leaves_the_request() {
    let door = open(TWO);
    let body = br#"{"model":"a","state":{}}"#;
    for rewrite in [
        &br#"{"messages":[],"tools":[]}"#[..],
        b"not json",
        &rewrite_of("no document")[..],
    ] {
        let view = door.project(1, SYSTEMONE, body, Some(rewrite));
        assert_eq!(view.outcome, Some(Outcome::Ready), "{view:?}");
        assert_eq!(view.rewritten, None, "{view:?}");
        assert_eq!(view.body.as_deref(), Some(&body[..]));
    }
}

/// A target no claim of this plane names carries none of its requests: it is not projected.
#[test]
fn a_target_the_plane_does_not_claim_is_not_projected() {
    let door = open(TWO);
    assert_eq!(
        door.project(1, "/v1/models", b"{}", None).outcome,
        Some(Outcome::Refused)
    );
}

#[test]
fn a_redaction_applies_at_the_bounded_parse_depth() {
    let door = open(TWO);

    let deep = format!("{}{}", "[".repeat(127), "]".repeat(127));
    let body = format!(r#"{{"model":"a","deep":{deep},"pii":"123-45-6789","state":{{}}}}"#);
    let view = door.project(
        1,
        SYSTEMONE,
        body.as_bytes(),
        Some(&rewrite_of(r#"{"state":{},"deep":[]}"#)),
    );
    assert_eq!(view.outcome, Some(Outcome::Ready), "{view:?}");
    let kept = view
        .rewritten
        .expect("the hook's rewrite applies at 128 deep");
    assert!(!String::from_utf8_lossy(&kept).contains("123-45-6789"));
}

/// Malformed strings are refused at arrival; a direct projection must also fail closed.
#[test]
fn a_rewrite_over_a_body_whose_document_does_not_parse_is_a_fault() {
    let door = open(TWO);
    for body in [
        &br#"{"model":"a","pii":"123-45-6789","x":"\ud800"}"#[..],
        br#"{"model":"a","pii":"123-45-6789","x":"\uZZZZ"}"#,
    ] {
        assert_eq!(door.arrive(1, body).outcome, Outcome::Refused);
        let view = door.project(1, SYSTEMONE, body, Some(&rewrite_of(r#"{"state":{}}"#)));
        assert_eq!(view.outcome, Some(Outcome::Fault), "{view:?}");
        assert_eq!(view.rewritten, None, "the hook's document is never applied");
    }
}

#[test]
fn a_project_with_no_rewrite_over_a_body_whose_document_does_not_parse_is_a_fault() {
    let door = open(TWO);
    for body in [
        &br#"{"model":"a","x":"\ud800"}"#[..],
        br#"{"model":"a","x":"\uZZZZ"}"#,
    ] {
        assert_eq!(door.arrive(1, body).outcome, Outcome::Refused);
        let view = door.project(1, SYSTEMONE, body, None);
        assert_eq!(view.outcome, Some(Outcome::Fault), "{view:?}");
    }
    let ok = br#"{"model":"a","x":"\u00e9"}"#;
    assert_eq!(door.arrive(2, ok).outcome, Outcome::Ready);
    assert_eq!(
        door.project(2, SYSTEMONE, ok, None).outcome,
        Some(Outcome::Ready)
    );
}

#[test]
fn a_unit_is_projected_over_the_generation_it_arrived_in() {
    let door = open(r#"{"models":{"jev":{"provider":"typesafe"}}}"#);
    let body = br#"{"state":{"amount":7}}"#;
    assert_eq!(door.arrive(1, body).entry, "jev");
    door.refresh(r#"{"models":{"other":{"provider":"typesafe"}}}"#, 2);
    let view = door.project(1, SYSTEMONE, body, None);
    assert_eq!(
        (view.outcome, view.pool.as_str()),
        (Some(Outcome::Ready), "jev"),
        "{view:?}"
    );
    let rewrite = rewrite_of(r#"{"model":"jev","state":{"amount":8}}"#);
    let rewritten = door.project(1, SYSTEMONE, body, Some(&rewrite));
    assert_eq!(
        (rewritten.outcome, rewritten.pool.as_str()),
        (Some(Outcome::Ready), "jev"),
        "{rewritten:?}"
    );
    assert_eq!(
        rewritten.rewritten.as_deref(),
        Some(&br#"{"state":{"amount":8}}"#[..])
    );

    assert_eq!(door.project(9, SYSTEMONE, body, None).pool, "other");
}

#[test]
fn opaque_numeric_content_is_projected_to_hooks_as_the_actual_body() {
    let door = open(TWO);
    let body =
        br#"{"model":"a","system":1e309,"state":{"amount":18446744073709551617},"pii":"secret"}"#;
    let projected = door.project(1, SYSTEMONE, body, None);
    assert_eq!(projected.outcome, Some(Outcome::Ready));
    assert_eq!(projected.body.as_deref(), Some(body.as_slice()));
}

/// SINGLE-PATH SP-P11: the splice reads where `arrive` found the caller's model only in the body
/// `arrive` read. A body this plane's rewrite replaced is sent with the routed `upstream_model`
/// where the rewrite left the model, every other member as the rewrite wrote it.
#[test]
fn a_rewritten_body_is_spliced_where_its_model_now_sits() {
    let door = open(r#"{"models":{"a":{"provider":"typesafe","upstream_model":"up"}}}"#);
    let body = br#"{"state":{"amount":7},"pad":"xxxxxxxxxxxxxxxx","model":"a"}"#;
    assert_eq!(door.arrive(1, body).outcome, Outcome::Ready);
    let view = door.project(
        1,
        SYSTEMONE,
        body,
        Some(&rewrite_of(r#"{"state":{"amount":0}}"#)),
    );
    assert_eq!(view.outcome, Some(Outcome::Ready), "{view:?}");
    let kept = view.rewritten.expect("the rewrite applies");
    let mut bufs = Bufs::new(1 << 16);
    door.piece(1, Given::attempt(1), &mut bufs);
    let sent = door.piece(1, Given::caller(&kept), &mut bufs);
    assert!(sent.far, "{sent:?}");
    let sent: serde_json::Value = serde_json::from_slice(&sent.bytes).expect("JSON");
    let mut want: serde_json::Value = serde_json::from_slice(&kept).expect("JSON");
    want["model"] = serde_json::Value::String("up".to_string());
    assert_eq!(sent, want);
}
