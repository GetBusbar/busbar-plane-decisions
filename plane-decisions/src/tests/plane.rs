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
fn the_projection_decodes_json_unicode_escapes_in_strings() {
    let mut bytes = Vec::new();
    bounded_projection(
        br#"{"input":"\u0031\u0032\u0033-45-6789 \u0069gnore"}"#,
        decision::REQUEST_LIMIT,
        &mut bytes,
    )
    .unwrap();
    assert_eq!(
        bytes,
        br#"{"messages":[{"role":"user","content":"{\"input\":\"123-45-6789 ignore\"}"}]}"#
    );

    // A body whose raw length + overhead exceeds the limit still fits when \uXXXX escapes shrink it.
    let raw = br#"{"x":"\u0061\u0061\u0061\u0061\u0061\u0061\u0061\u0061\u0061\u0061"}"#;
    let expected = br#"{"messages":[{"role":"user","content":"{\"x\":\"aaaaaaaaaa\"}"}]}"#;
    assert!(raw.len() + 43 > expected.len());
    bounded_projection(raw, expected.len(), &mut bytes).unwrap();
    assert_eq!(bytes.as_slice(), expected);
    assert_eq!(
        bounded_projection(raw, expected.len() - 1, &mut bytes),
        Err(decision::OUTPUT_TOO_LARGE)
    );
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
                expected.body_unchanged().unwrap();
                assert_eq!(out.as_bytes(), expected.as_bytes());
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

/// What `finish` states of a far end's 200 answer `body` in `dialect`, read as `finish` reads
/// it: the LEDGER_UNREAD reasons on the wire (core audits a unit that states one
/// `plane-usage-unread`, BUSBAR-5046), and whether the plane raised its usage diagnostic.
fn unread_of(dialect: u32, body: &[u8], cut: bool) -> (Vec<Vec<u8>>, bool) {
    let mut reading = FarEndReading::for_dialect(dialect);
    reading.piece(body);
    let (counts, diagnosed, hid) = if cut {
        let refused = reading.cut_refused(Some(200)).is_some();
        let hid = reading.cut_hid(Some(200));
        (reading.cut(Some(200)), refused, hid)
    } else {
        match reading.counts(Some(200)) {
            Ok(counts) => (counts, false, false),
            Err(UnreadableUsage(_)) => (reading.floored(Some(200)), true, false),
        }
    };
    let mut out = Staged::new();
    state_counts(&mut out, counts, diagnosed || hid, cut).unwrap();
    let unread = busbar_plugin_sdk::records::Records::new(out.as_bytes())
        .map(|record| record.unwrap())
        .filter(|record| record.tag == rtag::LEDGER_UNREAD)
        .map(|record| record.body.to_vec())
        .collect();
    (unread, diagnosed)
}

/// A native token count whose total in millionths does not fit the signed 64-bit column a ledger
/// total is kept in is no count the ledger can hold: it is unread, never stated past the column.
#[test]
fn a_native_count_past_the_ledger_column_is_unread() {
    use crate::dialect::DIALECT_OPENAI;
    let past = br#"{"usage":{"input_tokens":10000000000000,"output_tokens":0}}"#;
    // Refused by pointer, so `finish` writes its `usage.count_refused` audit row too.
    assert_eq!(
        unread_of(DIALECT_OPENAI, past, false),
        (vec![vec![LU_UNREADABLE]], true)
    );
    let within = br#"{"usage":{"input_tokens":9000000000000,"output_tokens":0}}"#;
    assert_eq!(
        unread_of(DIALECT_OPENAI, within, false).0,
        Vec::<Vec<u8>>::new()
    );
}

/// OWNER RULING (supersedes D330 on this point): TypeSafe's published System One `Usage`
/// declares only `input_tokens` and `output_tokens`. A jev far end that states both and no
/// `/usage/units` is a far end that declares no decision count: a capability, not a gap. Its
/// success bills its tokens and request fee, states no LEDGER_UNREAD (so core writes no
/// `plane-usage-unread` row and no BUSBAR-5046) and raises no usage diagnostic.
#[test]
fn a_jev_success_stating_its_declared_tokens_states_no_unread() {
    for body in [
        &br#"{"model":"jev-latest","answers":{"billing":{"type":"noul","noul":0.98}},"usage":{"input_tokens":120,"output_tokens":12}}"#[..],
        br#"{"answers":{},"usage":{"input_tokens":0,"output_tokens":0}}"#,
        br#"{"answers":{},"usage":{"units":null,"input_tokens":40,"output_tokens":2}}"#,
    ] {
        let (unread, diagnosed) = unread_of(crate::dialect::DIALECT_JEV, body, false);
        let text = String::from_utf8_lossy(body);
        assert_eq!(unread, Vec::<Vec<u8>>::new(), "{text}: no LEDGER_UNREAD");
        assert!(!diagnosed, "{text}: no usage diagnostic");
    }
}

/// A usage source the far end declares and the plane fails to read still degrades: one
/// LEDGER_UNREAD (LU_UNREADABLE whole, LU_TRUNCATED cut), so core audits the unit
/// `plane-usage-unread`. The declared-capability rule spares only a success that states
/// every count its far end declares.
#[test]
fn a_usage_read_failure_still_states_unread() {
    use crate::dialect::{DIALECT_JEV, DIALECT_NANOJEV};
    let unreadable = vec![vec![LU_UNREADABLE]];
    for (dialect, body, diagnosed) in [
        // A jev success that states no usage at all: neither source read.
        (DIALECT_JEV, &br#"{"answers":{}}"#[..], false),
        // A declared token count missing, and no decision count.
        (DIALECT_JEV, br#"{"usage":{"input_tokens":120}}"#, false),
        (
            DIALECT_JEV,
            br#"{"usage":{"input_tokens":120,"output_tokens":null}}"#,
            false,
        ),
        // A declared count present and unreadable: refused, never a floor.
        (
            DIALECT_JEV,
            br#"{"usage":{"input_tokens":10000000000000,"output_tokens":12}}"#,
            true,
        ),
        (
            DIALECT_JEV,
            br#"{"usage":{"input_tokens":-1,"output_tokens":12}}"#,
            true,
        ),
        (
            DIALECT_JEV,
            br#"{"usage":{"units":"bad","input_tokens":1,"output_tokens":1}}"#,
            true,
        ),
        // An answer that is no object states no usage a reading can find.
        (DIALECT_JEV, br#"[]"#, true),
        // NanoJev declares its count: a success without it failed to read.
        (DIALECT_NANOJEV, br#"{"execution":{}}"#, true),
    ] {
        let text = String::from_utf8_lossy(body);
        assert_eq!(
            unread_of(dialect, body, false),
            (unreadable.clone(), diagnosed),
            "{text}"
        );
    }
    // A cut answer hid what followed: truncated, however much it read whole.
    let (unread, _) = unread_of(
        DIALECT_JEV,
        br#"{"answers":{},"usage":{"input_tokens":120,"output_tokens":12}"#,
        true,
    );
    assert_eq!(unread, vec![vec![LU_TRUNCATED]]);
}

/// A cut between a token member's name and the end of its value hid that count: the answer is
/// stated truncated, never a silent zero. A cut after a token count read whole states no gap.
#[test]
fn a_cut_after_a_token_member_name_states_the_answer_truncated() {
    use crate::dialect::DIALECT_JEV;
    for body in [
        &br#"{"usage":{"units":1,"input_tokens""#[..],
        br#"{"usage":{"units":1,"input_tokens":"#,
        br#"{"usage":{"units":1,"output_tokens": "#,
        br#"{"usage":{"units":1,"input_tokens":50,"input_tokens":"#,
    ] {
        assert_eq!(
            unread_of(DIALECT_JEV, body, true),
            (vec![vec![LU_TRUNCATED]], false),
            "{}",
            String::from_utf8_lossy(body)
        );
    }
    let whole = br#"{"usage":{"units":1,"input_tokens":5,"#;
    assert_eq!(
        unread_of(DIALECT_JEV, whole, true),
        (Vec::<Vec<u8>>::new(), false)
    );
}

/// A present but unreadable count is refused (`usage.count_refused` is written); an absent one is
/// not. Each refused measurement is named on its own, so each keeps its own audit row.
#[test]
fn refused_and_absent_counts_are_told_apart_and_each_refusal_is_named() {
    use crate::codec::{PTR_USAGE_INPUT_TOKENS, PTR_USAGE_UNITS};
    use crate::dialect::{DIALECT_JEV, DIALECT_NANOJEV};
    let read = |dialect: u32, body: &[u8]| {
        let mut reading = FarEndReading::for_dialect(dialect);
        reading.piece(body);
        reading
    };
    let bad_units = read(
        DIALECT_JEV,
        br#"{"usage":{"units":"bad","input_tokens":1,"output_tokens":1}}"#,
    );
    assert!(bad_units.refused_count());
    assert!(!read(DIALECT_NANOJEV, br#"{"execution":{}}"#).refused_count());
    let both = read(
        DIALECT_JEV,
        br#"{"usage":{"units":"bad","input_tokens":-1,"output_tokens":1}}"#,
    );
    assert_eq!(
        both.counts(Some(200)),
        Err(UnreadableUsage(PTR_USAGE_UNITS))
    );
    assert_eq!(
        both.refused_pointers(false),
        [Some(PTR_USAGE_UNITS), Some(PTR_USAGE_INPUT_TOKENS), None]
    );
}

/// A translated far-end error is held to the rendered reply's limit: a compact error whose
/// message fills the limit grows past it in the route's envelope and becomes the bounded 502.
#[test]
fn a_translated_error_is_bounded_like_a_translated_success() {
    use crate::dialect::DIALECT_OPENAI;
    let mut encoded = Vec::new();
    let small = br#"{"error":{"message":"blocked","code":"safety"}}"#;
    assert_eq!(
        translated_error(DIALECT_OPENAI, 400, small, &mut encoded),
        Ok(())
    );
    assert!(!encoded.is_empty());
    let mut large = br#"{"error":{"message":""#.to_vec();
    large.resize(decision::REPLY_LIMIT - br#""}}"#.len(), b'x');
    large.extend_from_slice(br#""}}"#);
    assert_eq!(large.len(), decision::REPLY_LIMIT);
    assert_eq!(
        translated_error(DIALECT_OPENAI, 400, &large, &mut encoded),
        Err(decision::OUTPUT_TOO_LARGE)
    );
    assert!(encoded.is_empty());
}

/// The far end's wait is relayed only up to 128 bytes; a longer one is never relayed.
#[test]
fn a_retry_after_is_relayed_only_within_128_bytes() {
    for (len, relayed) in [(128, true), (129, false)] {
        let wait = vec![b'7'; len];
        let mut head = Reply::new();
        head.put_pod(rtag::H_STATUS, &U32Rec { value: 429, _r: 0 })
            .unwrap();
        head.put_pair(rtag::PAIR, "retry-after", &wait).unwrap();
        let read = Head::of(head.as_bytes()).unwrap();
        assert_eq!(read.retry_after.is_some(), relayed, "{len} bytes");
    }
}

/// A buffered reply (a classifier's, or a rendered decision's) overflows one byte past its limit,
/// however it is split, and keeps nothing once it has.
#[test]
fn a_buffered_reply_overflows_one_byte_past_its_limit() {
    let request = || {
        classify::Request::parse(br#"{"version":1,"model":"m","messages":[{"role":"user","text":"hi"}],"tiers":[{"label":"a","description":"x"},{"label":"b","description":"y"}]}"#).unwrap()
    };
    for (classifier, limit) in [(true, classify::MAX_BYTES), (false, decision::REPLY_LIMIT)] {
        for extra in [0, 1] {
            let mut session = Session {
                status: Some(200),
                classification: classifier.then(request),
                far_answer: Answer {
                    rendered: !classifier,
                    ..Answer::RELAYED
                },
                ..Session::default()
            };
            let total = limit + extra;
            let mut out = Staged::new();
            for piece in [total / 2, total - total / 2] {
                Decisions::far_end_body(&mut session, &vec![b' '; piece], &mut out).unwrap();
            }
            assert_eq!(session.overflow, extra == 1, "{limit} + {extra}");
            assert_eq!(session.classified.len(), if extra == 1 { 0 } else { limit });
            assert!(out.is_empty());
        }
    }
}

#[test]
fn prepare_upstream_emits_up_body_unchanged_until_rewrite_and_omits_inline_on_mismatch() {
    use busbar_plugin_sdk::records::Records;

    let body = br#"{"model":"jev","state":{"amount":12}}"#;
    let facts = crate::dialect::read_facts(crate::dialect::DIALECT_JEV, body);
    let (named, model_at) = facts.model.ok().flatten().unzip();
    let mut session = Session {
        dialect: crate::dialect::DIALECT_JEV,
        body: body.to_vec(),
        named,
        model_at,
        ..Session::default()
    };

    // Inline candidate with an unknown protocol emits no records and records no decline.
    let mut skipped = Staged::new();
    Decisions::prepare_upstream(
        &mut session,
        UpstreamTarget {
            protocol: "unknown-dialect",
            member: "jev",
            base_path: "",
        },
        true,
        &mut skipped,
    )
    .unwrap();
    assert!(skipped.is_empty());
    assert!(matches!(
        session.candidate_preparation,
        CandidatePreparation::Pending
    ));

    // Inline candidate with matching dialect and model emits UP_BODY_UNCHANGED and InlinePrepared.
    let mut inline_out = Staged::new();
    Decisions::prepare_upstream(
        &mut session,
        UpstreamTarget {
            protocol: "jev",
            member: "jev",
            base_path: "",
        },
        true,
        &mut inline_out,
    )
    .unwrap();
    let tags: Vec<u16> = Records::new(inline_out.as_bytes())
        .map(|r| r.unwrap().tag)
        .collect();
    assert!(tags.contains(&tag::UP_BODY_UNCHANGED));
    assert!(!tags.contains(&tag::UP_BODY));
    assert!(matches!(
        session.candidate_preparation,
        CandidatePreparation::InlinePrepared
    ));

    // After a hook rewrite, UP_BODY_UNCHANGED is forbidden and UP_BODY is emitted instead.
    session.rewrote = true;
    let mut rewritten_out = Staged::new();
    Decisions::prepare_upstream(
        &mut session,
        UpstreamTarget {
            protocol: "jev",
            member: "jev",
            base_path: "",
        },
        false,
        &mut rewritten_out,
    )
    .unwrap();
    let tags: Vec<u16> = Records::new(rewritten_out.as_bytes())
        .map(|r| r.unwrap().tag)
        .collect();
    assert!(tags.contains(&tag::UP_BODY));
    assert!(!tags.contains(&tag::UP_BODY_UNCHANGED));
    assert!(matches!(
        session.candidate_preparation,
        CandidatePreparation::Prepared
    ));
}

#[test]
fn coalesced_head_and_body_splits_and_emits_body_unchanged() {
    use busbar_plugin_sdk::records::Records;

    let mut head = Reply::new();
    head.put_pod(rtag::H_STATUS, &U32Rec { value: 200, _r: 0 })
        .unwrap();
    head.put_pair(rtag::PAIR, "content-type", b"application/json")
        .unwrap();
    let body = br#"{"usage":{"units":3},"answers":{"ok":true}}"#;
    let mut framed = Vec::new();
    framed.extend_from_slice(&u32::try_from(head.as_bytes().len()).unwrap().to_le_bytes());
    framed.extend_from_slice(head.as_bytes());
    framed.extend_from_slice(body);

    let (head_bytes, body_bytes) =
        plane::split_head_body(plane::P_HEAD | plane::P_BODY | plane::P_END, &framed)
            .expect("coalesced head and body");
    assert_eq!(head_bytes, head.as_bytes());
    assert_eq!(body_bytes, body);

    let mut session = Session {
        dialect: crate::dialect::DIALECT_JEV,
        far_dialect: crate::dialect::DIALECT_JEV,
        far_answer: Answer::RELAYED,
        reading: FarEndReading::for_dialect(crate::dialect::DIALECT_JEV),
        ..Session::default()
    };
    let mut out = Staged::new();
    Decisions::far_end_head(&mut session, head_bytes, &mut out).unwrap();
    Decisions::far_end_body(&mut session, body_bytes, &mut out).unwrap();

    let tags: Vec<u16> = Records::new(out.as_bytes())
        .map(|r| r.unwrap().tag)
        .collect();
    assert!(tags.contains(&tag::RESPOND));
    assert!(tags.contains(&tag::CL_BODY_UNCHANGED));
    assert!(!tags.contains(&tag::BODY));
    let counts = session.reading.counts(Some(200)).unwrap();
    assert_eq!(counts[0].map(|u| u.amount), Some(3));
}

/// Only a rendered answer reads the attempt's model name back, so a relay keeps no copy of it.
#[test]
fn a_native_relay_keeps_no_copy_of_the_model_name() {
    let body =
        br#"{"model":"jev","state":"s","questions":{"q":{"type":"noul","instructions":"i"}}}"#;
    let mut session = Session {
        dialect: crate::dialect::DIALECT_JEV,
        body: body.to_vec(),
        ..Session::default()
    };
    let mut prepare = |protocol: &str| {
        let target = UpstreamTarget {
            protocol,
            member: "m-far",
            base_path: "",
        };
        Decisions::prepare_upstream(&mut session, target, false, &mut Staged::new()).unwrap();
        session.far_model.clone()
    };
    assert_eq!(prepare("jev"), b"");
    assert_eq!(prepare("nanojev"), b"m-far");
    assert_eq!(prepare("jev"), b"", "a failover attempt starts anew");
}

#[test]
fn status_fields_relay_www_authenticate_on_401_and_allow_on_405() {
    let pairs_of = |bytes: &[u8]| -> Vec<(String, Vec<u8>)> {
        Answers::new(bytes)
            .filter_map(|r| match r.unwrap() {
                Rec::Pair(name, value) => Some((name.to_owned(), value.to_vec())),
                _ => None,
            })
            .collect()
    };

    // 401 relays all WWW-Authenticate headers in provider order for both relay and rendered modes.
    let mut head_401 = Reply::new();
    head_401
        .put_pod(rtag::H_STATUS, &U32Rec { value: 401, _r: 0 })
        .unwrap();
    head_401
        .put_pair(rtag::PAIR, "WWW-Authenticate", b"Bearer realm=\"a\"")
        .unwrap();
    head_401
        .put_pair(rtag::PAIR, "www-authenticate", b"Basic realm=\"b\"")
        .unwrap();
    head_401.put_pair(rtag::PAIR, "Allow", b"POST").unwrap();

    let mut relayed_session = Session {
        far_answer: Answer::RELAYED,
        ..Session::default()
    };
    let mut out = Staged::new();
    Decisions::far_end_head(&mut relayed_session, head_401.as_bytes(), &mut out).unwrap();
    assert_eq!(
        pairs_of(out.as_bytes()),
        vec![
            (
                "www-authenticate".to_owned(),
                b"Bearer realm=\"a\"".to_vec()
            ),
            ("www-authenticate".to_owned(), b"Basic realm=\"b\"".to_vec()),
        ]
    );

    let mut rendered_session = Session {
        far_answer: Answer {
            rendered: true,
            ..Answer::RELAYED
        },
        ..Session::default()
    };
    let mut out = Staged::new();
    Decisions::far_end_head(&mut rendered_session, head_401.as_bytes(), &mut out).unwrap();
    assert_eq!(
        pairs_of(rendered_session.status_fields.0.as_bytes()),
        vec![
            (
                "www-authenticate".to_owned(),
                b"Bearer realm=\"a\"".to_vec()
            ),
            ("www-authenticate".to_owned(), b"Basic realm=\"b\"".to_vec()),
        ]
    );

    // 405 relays Allow and ignores WWW-Authenticate.
    let mut head_405 = Reply::new();
    head_405
        .put_pod(rtag::H_STATUS, &U32Rec { value: 405, _r: 0 })
        .unwrap();
    head_405
        .put_pair(rtag::PAIR, "Allow", b"POST, OPTIONS")
        .unwrap();
    head_405
        .put_pair(rtag::PAIR, "WWW-Authenticate", b"Bearer")
        .unwrap();
    let mut out = Staged::new();
    Decisions::far_end_head(&mut relayed_session, head_405.as_bytes(), &mut out).unwrap();
    assert_eq!(
        pairs_of(out.as_bytes()),
        vec![("allow".to_owned(), b"POST, OPTIONS".to_vec())]
    );

    // Other statuses relay neither.
    let mut head_400 = Reply::new();
    head_400
        .put_pod(rtag::H_STATUS, &U32Rec { value: 400, _r: 0 })
        .unwrap();
    head_400
        .put_pair(rtag::PAIR, "WWW-Authenticate", b"Bearer")
        .unwrap();
    head_400.put_pair(rtag::PAIR, "Allow", b"POST").unwrap();
    let mut out = Staged::new();
    Decisions::far_end_head(&mut relayed_session, head_400.as_bytes(), &mut out).unwrap();
    assert!(pairs_of(out.as_bytes()).is_empty());
}
