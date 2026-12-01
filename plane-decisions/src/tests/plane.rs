// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The plane module's unit tests: the far end's head, failure classes, projections, routes and refusals.

use super::*;
use busbar_plugin_sdk::plane::{tag, RefusalRec};
use busbar_plugin_sdk::records::{tag as rtag, Reply, U32Rec, Writer};

/// THE PLANE DECLARES ONE LEDGER SUM (D_LEDGER_SUM): `tokens` over exactly its token classes
/// (every class it declares but `decision` and `request`, each once), read back by the engine's own loader
/// rule (`unit_sum::read`). `decision` and `request` are units as classes, outside the sum.
#[test]
fn the_tokens_sum_is_the_token_classes() {
    use busbar_plugin_sdk::unit_sum;
    let declared = |class: &str| tail::BILLABLE_CLASSES.contains(&class);
    let body = unit_sum::body(tail::TOKENS_SUM, &tail::TOKEN_CLASSES)
        .expect("each text fits one length byte");
    let sum = unit_sum::read(&body, &declared).expect("a loadable sum");
    assert_eq!(sum.name, "tokens");
    let members = sum
        .classes
        .collect::<Result<Vec<_>, _>>()
        .expect("judged members");
    assert_eq!(members, ["input_tokens", "output_tokens"]);
    let token_classes: Vec<&str> = tail::BILLABLE_CLASSES
        .iter()
        .copied()
        .filter(|class| *class != tail::CLASS_DECISION && *class != tail::CLASS_REQUEST)
        .collect();
    assert_eq!(
        members, token_classes,
        "the sum is every token class, no other"
    );
    assert!(!members.contains(&tail::CLASS_DECISION));
    assert!(!members.contains(&tail::CLASS_REQUEST));
}

#[test]
fn every_route_names_a_dialect_and_an_op_class_it_serves() {
    for (id, path, dialect, op) in crate::dialect::ROUTES {
        assert_eq!(driven::route_of(*id), Some((*dialect, *op)));
        assert!(path.starts_with('/'));
        assert!((*dialect as usize) < crate::dialect::DIALECTS.len());
    }
    assert_eq!(driven::route_of(0), None);
}

#[test]
fn a_projection_whose_minimum_size_exceeds_the_limit_does_not_reserve() {
    let body = b"{}";
    let expected = br#"{"messages":[{"role":"user","content":"{}"}]}"#;
    let mut bytes = Vec::new();
    let too_small = expected.len() - 1;
    let too_large = Err("decision document exceeds byte limit");

    assert_eq!(bounded_projection(body, too_small, &mut bytes), too_large);
    assert!(bytes.is_empty());
    assert_eq!(bytes.capacity(), 0);

    bounded_projection(body, expected.len(), &mut bytes).unwrap();
    assert_eq!(bytes.as_slice(), expected);

    let capacity = bytes.capacity();
    assert_eq!(bounded_projection(body, too_small, &mut bytes), too_large);
    assert!(bytes.is_empty());
    assert_eq!(bytes.capacity(), capacity);
}

#[test]
fn the_projection_is_bounded_after_json_escaping() {
    let mut bytes = Vec::new();
    bounded_projection(br#"{"input":"a\"b"}"#, decision::REQUEST_LIMIT, &mut bytes).unwrap();
    assert_eq!(
        bytes,
        br#"{"messages":[{"role":"user","content":"{\"input\":\"a\\\"b\"}"}]}"#
    );
    let body = format!(r#"{{"input":"{}"}}"#, "\\\\".repeat(8 * 1024 * 1024));
    assert!(body.len() < decision::REQUEST_LIMIT);
    assert!(bounded_projection(body.as_bytes(), decision::REQUEST_LIMIT, &mut bytes).is_err());
    assert!(bytes.is_empty());
    // The legacy ingress states no bound: the same turn, whatever its size.
    assert!(bounded_projection(body.as_bytes(), usize::MAX, &mut bytes).is_ok());
    assert!(bytes.len() > decision::REQUEST_LIMIT);
}

#[test]
fn route_ids_are_unique_and_nonzero() {
    let mut ids: Vec<u32> = crate::dialect::ROUTES.iter().map(|r| r.0).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), crate::dialect::ROUTES.len());
    assert!(!ids.contains(&0));
}

#[test]
fn the_far_ends_head_is_read_for_status_type_and_wait() {
    let mut head = Reply::new();
    head.put_pod(rtag::H_STATUS, &U32Rec { value: 429, _r: 0 })
        .unwrap();
    head.put_pair(rtag::PAIR, "Content-Type", b"application/json")
        .unwrap();
    head.put_pair(rtag::PAIR, "retry-after", b"7").unwrap();
    let read = Head::of(head.as_bytes()).unwrap();
    assert_eq!(read.status, 429);
    assert_eq!(read.content_type, Some(&b"application/json"[..]));
    assert_eq!(read.retry_after_s, 7);
}

#[test]
fn a_head_without_a_status_is_a_protocol_failure() {
    let mut head = Reply::new();
    head.put_pair(rtag::PAIR, "content-type", b"x").unwrap();
    assert!(Head::of(head.as_bytes()).is_err());
}

#[test]
fn only_a_non_success_has_a_failure_class() {
    assert_eq!(failure_class(200), None);
    assert_eq!(failure_class(302), None);
    assert_eq!(failure_class(401), Some(plane::FC_AUTH));
    assert_eq!(failure_class(402), Some(plane::FC_BILLING));
    assert_eq!(failure_class(422), Some(plane::FC_CLIENT));
    assert_eq!(failure_class(429), Some(plane::FC_RATE_LIMIT));
    assert_eq!(failure_class(500), Some(plane::FC_SERVER));
    assert_eq!(failure_class(503), Some(plane::FC_OVERLOADED));
    assert_eq!(failure_class(504), Some(plane::FC_TIMEOUT));
}

#[test]
fn a_body_with_a_known_non_success_status_skips_only_the_usage_scan() {
    let body = br#"{"usage":{"units":2}}"#;
    for (status, scan) in [
        (None, true),
        (Some(199), false),
        (Some(200), true),
        (Some(299), true),
        (Some(300), false),
        (Some(429), false),
    ] {
        for rendered in [false, true] {
            let mut session = Session {
                status,
                far_answer: Answer {
                    rendered,
                    ..Answer::RELAYED
                },
                ..Session::default()
            };
            let mut out = Staged::new();
            Decisions::far_end_body(&mut session, body, &mut out).unwrap();

            if scan {
                let counts = session.reading.counts(Some(200)).unwrap();
                assert_eq!(counts[0].map(|units| units.amount), Some(2));
            } else {
                assert_eq!(session.reading, FarEndReading::default());
            }
            if rendered {
                assert_eq!(session.classified.as_slice(), body);
                assert!(out.is_empty());
            } else {
                let mut expected = Staged::new();
                expected.body(body).unwrap();
                assert_eq!(out.len(), expected.len());
            }
        }
    }
}

#[test]
fn a_refusal_record_is_read_for_its_status_and_words() {
    let mut arg = Reply::new();
    arg.put_pod_tail(
        tag::REFUSAL,
        &RefusalRec {
            status: 429,
            code: refused::R_RATE_LIMITED,
        },
        b"slow down",
    )
    .unwrap();
    assert_eq!(refusal_of(arg.as_bytes()).unwrap(), (429, "slow down"));
    assert!(refusal_of(&[]).is_err());
}
