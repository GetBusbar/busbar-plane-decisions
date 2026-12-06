use super::*;
use crate::codec::tests::read_raw;
use crate::dialect::{self, jev};
use crate::ir::request::{named_in, read_model, splice_parts, At, Unrouted};
use crate::ops;
use crate::reading::reported;

#[test]
fn gemini_decisions_endpoint_is_a_distinct_native_protocol() {
    let dialect = dialect_of("gemini-decisions").expect("Gemini Decisions is advertised");
    assert_eq!(route_of(4), Some((dialect, "decisions")));
    let target = attempt_request(dialect).expect("Gemini has a native target");
    assert_eq!(target.verb, "POST");
    assert_eq!(target.target, "/v1beta/decisions");
    assert_ne!(target.target, jev::PATH);
}

fn rewritten(body: &[u8], rewrite: &[u8], routed: &str) -> Result<Option<Vec<u8>>, NotApplied> {
    let mut scratch = Scratch::default();
    let read = readable(body);
    let caller_model = read.as_ref().ok().and_then(Option::as_ref);
    rewritten_read(body, caller_model, rewrite, routed, &mut scratch).map(|applied| {
        applied.map(|applied| match applied {
            Rewrite::Unchanged => body.to_vec(),
            Rewrite::Replaced => scratch.out.clone(),
        })
    })
}

fn refusal_body(dialect: u32, status: u16, text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    crate::dialect::refusal_body(dialect, status, text, &mut |piece| {
        out.extend_from_slice(piece)
    });
    out
}

fn readable(body: &[u8]) -> Result<Option<ModelRead>, Unrouted> {
    read_model(body).map(|model| model.map(|(model, _)| model))
}

fn spliced(body: &[u8], upstream: &str) -> Option<Vec<u8>> {
    let (named, at) = read_model(body).ok().flatten()?;
    let mut scratch = Vec::new();
    splice_parts(body, Some((&named, at)), Some(upstream), &mut scratch).map(|parts| parts.concat())
}

fn canon(text: &str) -> Option<String> {
    if !valid(text.as_bytes()) {
        return None;
    }
    let mut scratch = Scratch::default();
    let (out, entries) = scratch.parts();
    crate::doc::respell(crate::doc::trimmed(text.as_bytes())?, out, entries)
        .then(|| String::from_utf8_lossy(&scratch.out).into_owned())
}

impl RelayedFields {
    fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }
}

#[test]
fn an_empty_request_body_is_unparsable_and_a_decision_body_is_read() {
    assert_eq!(readable(b""), Err(Unrouted::Unparsable));
    assert_eq!(readable(b"{\"state\":{}}"), Ok(None));
    assert_eq!(
        readable(br#"{"model":"jev","state":{}}"#),
        Ok(Some(ModelRead::Text("jev".to_string())))
    );
}

#[test]
fn a_model_that_is_no_name_is_refused_and_a_name_is_stated() {
    let read = |body: &[u8]| named_in(&read_model(body)).map(|n| n.map(str::to_string));
    assert_eq!(read(br#"{"model":"jev"}"#), Ok(Some("jev".to_string())));
    assert_eq!(read(br#"{"state":{"model":"inner"}}"#), Ok(None));
    assert_eq!(read(br#"{"model":""}"#), Err(Unrouted::NotAName));
    assert_eq!(read(br#"{"model":null}"#), Err(Unrouted::NotAString));
    assert_eq!(read(br#"{"model":["a"]}"#), Err(Unrouted::NotAString));
    assert_eq!(read(b"not json"), Err(Unrouted::Unparsable));
    let status =
        |ingress: u32, unrouted: &Unrouted| crate::dialect::request(ingress).status(unrouted);
    assert_eq!(status(dialect::DIALECT_JEV, &Unrouted::Unparsable), 422);
    assert_eq!(status(dialect::DIALECT_NANOJEV, &Unrouted::Unparsable), 400);
    assert_eq!(status(dialect::DIALECT_JEV, &Unrouted::NotAName), 400);
    // TypeSafe's OpenAPI: a `model` that is no string fails request validation (422).
    assert_eq!(status(dialect::DIALECT_JEV, &Unrouted::NotAString), 422);
    assert_eq!(status(dialect::DIALECT_NANOJEV, &Unrouted::NotAString), 400);
    assert_eq!(status(dialect::DIALECT_GEMINI, &Unrouted::NotAString), 400);
}

#[test]
fn duplicate_top_level_model_keys_are_refused() {
    for body in [
        br#"{"model":"restricted","model":"basic"}"#.as_slice(),
        br#"{"model":"restricted","\u006dodel":"basic"}"#.as_slice(),
        br#"{"model":null,"model":"basic"}"#.as_slice(),
    ] {
        assert_eq!(
            read_model(body),
            Err(Unrouted::Unparsable),
            "{}",
            String::from_utf8_lossy(body)
        );
    }
    // A nested `model` key inside another member is not a duplicate of the top-level routing key.
    assert_eq!(
        named_in(&read_model(br#"{"model":"jev","state":{"model":"inner"}}"#)),
        Ok(Some("jev"))
    );
}

#[test]
fn a_root_object_naming_model_twice_is_refused_on_every_legacy_route() {
    // Core routes by one `model` while the relayed bytes keep the other: a far end reading the
    // first would serve a model core never authorized. Each route refuses it before forwarding.
    for body in [
        br#"{"model":"premium-internal","model":"cheap","state":{}}"#.as_slice(),
        br#"{"model":"cheap","state":{},"model":"cheap"}"#,
        br#"{"mod\u0065l":"premium-internal","model":"cheap"}"#,
        br#"{"model":null,"model":"cheap"}"#,
    ] {
        assert_eq!(
            read_model(body),
            Err(Unrouted::Unparsable),
            "{}",
            String::from_utf8_lossy(body)
        );
        for (ingress, refused) in [(dialect::DIALECT_JEV, 422), (dialect::DIALECT_NANOJEV, 400)] {
            let facts = dialect::read_facts(ingress, body);
            let unrouted = facts.named().unwrap_err();
            assert_eq!(unrouted, Unrouted::Unparsable);
            assert_eq!(dialect::request(ingress).status(&unrouted), refused);
        }
    }
    // One top-level `model` beside a nested one is still read, and where it sits is kept.
    let body = br#"{"model":"cheap","state":{"model":"premium-internal"}}"#;
    assert_eq!(
        read_model(body),
        Ok(Some((
            ModelRead::Text("cheap".to_string()),
            At { start: 9, end: 16 }
        )))
    );
}

#[test]
fn a_route_names_its_dialect_and_op_class() {
    assert_eq!(route_of(1), Some((dialect::DIALECT_JEV, jev::OP)));
    assert_eq!(
        route_of(2),
        Some((dialect::DIALECT_NANOJEV, ops::OP_EVALUATE))
    );
    assert_eq!(route_of(3), Some((dialect::DIALECT_JEV, ops::OP_CLASSIFY)));
    assert_eq!(
        route_of(4),
        Some((dialect::DIALECT_GEMINI, ops::OP_DECISIONS))
    );
    assert_eq!(route_of(u32::MAX), None);
}

#[test]
fn a_dialect_is_found_by_its_word() {
    assert_eq!(dialect_of("jev"), Some(dialect::DIALECT_JEV));
    assert_eq!(dialect_of("nanojev"), Some(dialect::DIALECT_NANOJEV));
    assert_eq!(dialect_of("openai"), None);
}
#[test]
fn openai_decisions_is_a_far_end_dialect_at_its_own_claim() {
    let dialect = dialect_of("openai-decisions").expect("OpenAI Decisions is advertised");
    let target = attempt_request(dialect).expect("OpenAI Decisions has a claim");
    assert_eq!(target.verb, "POST");
    assert_eq!(target.target, ops::PATH_DECISIONS);
    assert!(dialect::ROUTES.iter().all(|(_, _, d, _)| *d != dialect));
    assert_eq!(
        dialect_at(ops::PATH_DECISIONS),
        Some(dialect::DIALECT_GEMINI)
    );
}

#[test]
fn a_dialect_no_claim_names_is_never_dialled() {
    let unknown = u32::try_from(dialect::DIALECTS.len()).expect("few dialects");
    assert_eq!(attempt_request(unknown), None);
}

#[test]
fn an_attempt_request_is_the_dialects_head() {
    let r = attempt_request(dialect::DIALECT_JEV).expect("jev is dialled");
    assert_eq!(r.verb, "POST");
    assert_eq!(r.target, "/v1/systemone");
    assert_eq!(r.fields, [("content-type", &b"application/json"[..])]);
}

// Sentinel distinguishing `Source::Absent` from a reported zero count.
const ABSENT: u64 = u64::MAX;

fn row(units: Units) -> (u32, u64) {
    if units.source == Source::Absent {
        (units.class, ABSENT)
    } else {
        (units.class, units.amount)
    }
}

fn billed(status: u32, body: &[u8]) -> Result<Vec<(u32, u64)>, UnreadableUsage> {
    let mut reading = FarEndReading::default();
    reading.piece(body);
    reading
        .counts(Some(status))
        .map(|c| c.into_iter().flatten().map(row).collect())
}

const DECISION: u32 = tail::CLASS_DECISION_INDEX;
const FEE: u32 = tail::CLASS_FEE_INDEX;
const INPUT: u32 = tail::CLASS_INPUT_TOKENS_INDEX;
const OUTPUT: u32 = tail::CLASS_OUTPUT_TOKENS_INDEX;

#[test]
fn the_count_is_read_over_the_whole_answer_across_pieces() {
    let mut reading = FarEndReading::default();
    let a = br#"{"request_id":"req_1","usage":{"un"#;
    let b = br#"its":42},"answers":{"decision":"approve"}}"#;
    reading.piece(a);
    reading.piece(b);
    let counts = reading.counts(Some(200)).expect("a whole count");
    assert_eq!(
        counts[0],
        Some(Units {
            class: DECISION,
            source: Source::Reported,
            amount: 42
        })
    );
}

#[test]
fn an_error_answer_bills_nothing() {
    assert_eq!(
        billed(
            200,
            br#"{"error":{"code":"invalid_state"},"usage":{"units":3}}"#
        ),
        Ok(vec![])
    );
}

#[test]
fn a_success_bills_the_count_it_reports_or_states_it_absent() {
    assert_eq!(
        billed(200, br#"{}"#),
        Ok(vec![(DECISION, ABSENT), (FEE, 1)])
    );
    assert_eq!(
        billed(200, br#"{"usage":{}}"#),
        Ok(vec![(DECISION, ABSENT), (FEE, 1)])
    );
    assert_eq!(
        billed(201, br#"{"usage":{"units":3}}"#),
        Ok(vec![(DECISION, 3), (FEE, 1)])
    );
    assert_eq!(
        billed(299, br#"{"usage":{"units":3}}"#),
        Ok(vec![(DECISION, 3), (FEE, 1)])
    );
    assert_eq!(
        billed(200, br#"{"usage":{"units":3},"error":null}"#),
        Ok(vec![(DECISION, 3), (FEE, 1)]),
        "a null error is no error"
    );
    let max = format!(r#"{{"usage":{{"units":{}}}}}"#, i64::MAX / 1_000_000);
    assert_eq!(
        billed(200, max.as_bytes()),
        Ok(vec![(DECISION, (i64::MAX / 1_000_000) as u64), (FEE, 1)])
    );
    // A stated zero is a reported count: not an absent count, and not nothing.
    assert_eq!(
        billed(200, br#"{"usage":{"units":0}}"#),
        Ok(vec![(DECISION, 0), (FEE, 1)])
    );
}

#[test]
fn a_non_success_bills_nothing() {
    for status in [199, 300, 301, 304, 400, 422, 500, 503] {
        assert_eq!(
            billed(status, br#"{"usage":{"units":2}}"#),
            Ok(vec![]),
            "{status}"
        );
    }
    let mut reading = FarEndReading::default();
    reading.piece(br#"{"usage":{"units":2}}"#);
    assert_eq!(
        reading.counts(None),
        Ok([None; 4]),
        "no status read, no bill"
    );
}

#[test]
fn an_unrepresentable_usage_member_fails_loudly() {
    for units in [
        "-1".to_string(),
        "0.0000001".to_string(),
        "9223372036854.775808".to_string(),
        "9223372036855".to_string(),
        "\"7\"".to_string(),
        "{}".to_string(),
        (i64::MAX as u64 + 1).to_string(),
        u64::MAX.to_string(),
    ] {
        let body = format!(r#"{{"usage":{{"units":{units}}}}}"#);
        assert_eq!(
            billed(200, body.as_bytes()),
            Err(UnreadableUsage(crate::codec::PTR_USAGE_UNITS)),
            "{body}"
        );
    }
    assert_eq!(
        billed(200, br#"{"usage":{"units":1,"output_tokens":-2}}"#),
        Err(UnreadableUsage(crate::codec::PTR_USAGE_OUTPUT_TOKENS))
    );
}

#[test]
fn a_null_usage_count_is_absent_not_unreadable() {
    // null at a non-required count is absent: it is Absent (stated unread), not refused.
    assert_eq!(
        billed(200, br#"{"usage":{"units":null}}"#),
        Ok(vec![(DECISION, ABSENT), (FEE, 1)])
    );
    // null tokens with a present decision count: the decision count is reported, tokens absent.
    assert_eq!(
        billed(
            200,
            br#"{"usage":{"units":3,"input_tokens":null,"output_tokens":null}}"#
        ),
        Ok(vec![(DECISION, 3), (FEE, 1)])
    );
    // null tokens with an absent decision count: the decision is Absent.
    assert_eq!(
        billed(
            200,
            br#"{"usage":{"input_tokens":null,"output_tokens":null}}"#
        ),
        Ok(vec![(DECISION, ABSENT), (FEE, 1)])
    );
}

#[test]
fn absent_and_reported_sources_are_distinguished() {
    // An absent /usage/units is Absent, never Reported, and carries no amount.
    let mut reading = FarEndReading::default();
    reading.piece(br#"{"usage":{}}"#);
    let absent = reading.counts(Some(200)).unwrap()[0].unwrap();
    assert_eq!(absent.source, Source::Absent, "absent units must be Absent");
    assert_eq!(absent.amount, 0);

    // A null /usage/units is also Absent (not unreadable).
    let mut reading = FarEndReading::default();
    reading.piece(br#"{"usage":{"units":null}}"#);
    let absent = reading.counts(Some(200)).unwrap()[0].unwrap();
    assert_eq!(absent.source, Source::Absent, "null units must be Absent");
    assert_eq!(absent.amount, 0);

    // An explicit /usage/units of 1 is Reported, not Absent.
    let mut reading = FarEndReading::default();
    reading.piece(br#"{"usage":{"units":1}}"#);
    let reported = reading.counts(Some(200)).unwrap()[0].unwrap();
    assert_eq!(
        reported.source,
        Source::Reported,
        "explicit units:1 must be Reported"
    );
    assert_eq!(reported.amount, 1);

    // The fee unit is always Reported.
    let mut reading = FarEndReading::default();
    reading.piece(br#"{"usage":{"units":5}}"#);
    let fee = reading.counts(Some(200)).unwrap()[3].unwrap();
    assert_eq!(fee.source, Source::Reported);
    assert_eq!(fee.amount, 1);
}

#[test]
fn a_success_bills_the_tokens_it_reports() {
    assert_eq!(
        billed(
            200,
            br#"{"usage":{"units":2,"input_tokens":12,"output_tokens":5}}"#
        ),
        Ok(vec![(DECISION, 2), (INPUT, 12), (OUTPUT, 5), (FEE, 1)])
    );
    assert_eq!(
        billed(200, br#"{"usage":{"input_tokens":9}}"#),
        Ok(vec![(DECISION, ABSENT), (INPUT, 9), (FEE, 1)])
    );
    assert_eq!(
        billed(200, br#"{"usage":{"input_tokens":0,"output_tokens":0}}"#),
        Ok(vec![(INPUT, 0), (OUTPUT, 0), (FEE, 1)]),
        "a stated zero token count is reported, not absent; both tokens stated and no decision \
         count is the far end declaring none (no gap)"
    );
}

#[test]
fn the_counts_never_read_state_or_answers() {
    assert_eq!(
        billed(
            200,
            br#"{"usage":{"units":7},"state":{"usage":{"units":999}},"answers":{"units":888}}"#
        ),
        Ok(vec![(DECISION, 7), (FEE, 1)])
    );
}

#[test]
fn nanojev_refusals_are_the_servers_error_document() {
    // NanoJev's serve_decisions.py answers every refusal `{"error": <words>}`, at any status.
    assert_eq!(
        refusal_body(
            dialect::DIALECT_NANOJEV,
            403,
            "the caller may not perform this operation"
        ),
        br#"{"error":"the caller may not perform this operation"}"#
    );
    assert_eq!(
        refusal_body(dialect::DIALECT_NANOJEV, 401, "no key"),
        br#"{"error":"no key"}"#
    );
    assert_eq!(
        refusal_body(dialect::DIALECT_NANOJEV, 404, "no provider"),
        br#"{"error":"no provider"}"#
    );
    for status in [422, 429, 500, 503] {
        assert_eq!(
            refusal_body(dialect::DIALECT_NANOJEV, status, "x\"y"),
            br#"{"error":"x\"y"}"#
        );
    }
}

#[test]
fn the_splice_rewrites_the_top_level_model_value_alone() {
    let body = br#"{"model" : "jev", "state":{"model":"jev"}}"#;
    assert_eq!(
        spliced(body, "jev-1.13.0").as_deref(),
        Some(&br#"{"model" : "jev-1.13.0", "state":{"model":"jev"}}"#[..])
    );
    assert_eq!(spliced(body, "jev"), None, "the same name passes through");
    assert_eq!(
        spliced(br#"{"state":{}}"#, "x"),
        None,
        "no model to rewrite"
    );
    assert_eq!(spliced(br#"{"model":3}"#, "x"), None, "not a name");
    assert_eq!(
        spliced(br#"{"model":"a"}"#, "q\"x").as_deref(),
        Some(&br#"{"model":"q\"x"}"#[..]),
        "the value is written as a JSON string"
    );
}

#[test]
fn invalid_cached_model_spans_leave_the_splice_scratch_untouched() {
    let body = br#"{"model":"m"}"#;
    let named = ModelRead::Text("m".to_owned());
    let mut scratch = b"previous".to_vec();
    for (start, end) in [(11, 9), (9, 9), (9, body.len() + 1), (usize::MAX, 12)] {
        assert!(splice_parts(
            body,
            Some((&named, At { start, end })),
            Some("up"),
            &mut scratch
        )
        .is_none());
        assert_eq!(scratch, b"previous");
    }
}

#[test]
fn the_request_fee_is_counted_on_a_success_alone() {
    let mut ok = FarEndReading::default();
    ok.piece(br#"{"usage":{"units":3}}"#);
    let fee = ok.counts(Some(200)).expect("a success")[3].expect("a success owes its fee");
    assert_eq!(
        (fee.class, fee.amount, fee.source),
        (FEE, 1, Source::Reported)
    );

    assert_eq!(
        ok.counts(Some(422)),
        Ok([None; 4]),
        "a refused request owes none"
    );
    assert_eq!(ok.counts(Some(500)), Ok([None; 4]));
    assert_eq!(ok.counts(None), Ok([None; 4]), "no status read, no fee");
    assert_eq!(
        billed(200, br#"{"error":{"code":"x","message":"y"}}"#),
        Ok(vec![]),
        "an error answer owes none"
    );
}

#[test]
fn every_caller_field_but_the_governed_set_is_relayed() {
    let caller: [(&[u8], &[u8]); 6] = [
        (b"X-Trace", b"a"),
        (b"content-type", b"text/plain"),
        (b"Host", b"busbar.example"),
        (b"x-trace", b"b"),
        (b"Accept-Encoding", b"gzip"),
        (b"accept-language", b"en"),
    ];
    let kept = relayed_fields(caller);
    assert_eq!(
        kept.iter()
            .map(|(n, v)| (n.to_vec(), v.to_vec()))
            .collect::<Vec<_>>(),
        vec![
            (b"x-trace".to_vec(), b"a".to_vec()),
            (b"x-trace".to_vec(), b"b".to_vec()),
            (b"accept-language".to_vec(), b"en".to_vec()),
        ]
    );
    assert!(relayed_fields(std::iter::empty()).is_empty());
}

#[test]
fn only_the_planes_own_fields_are_judged_unrelayed() {
    for name in NOT_RELAYED {
        let field: [(&[u8], &[u8]); 1] = [(name.as_bytes(), b"v")];
        assert!(relayed_fields(field).is_empty(), "`{name}` is relayed");
    }
    let lent: [(&[u8], &[u8]); 2] = [(b"X-Trace", b"kept"), (b"X-Request-Id", b"r-1")];
    assert_eq!(
        relayed_fields(lent)
            .iter()
            .map(|(n, v)| (n.to_vec(), v.to_vec()))
            .collect::<Vec<_>>(),
        vec![
            (b"x-trace".to_vec(), b"kept".to_vec()),
            (b"x-request-id".to_vec(), b"r-1".to_vec()),
        ]
    );
}

#[test]
fn relayed_fields_judges_each_caller_field_exactly_once() {
    use crate::counts::{get, FIELD_JUDGEMENTS};
    let caller: [(&[u8], &[u8]); 6] = [
        (b"X-Trace", b"a"),
        (b"content-type", b"text/plain"),
        (b"Host", b"busbar.example"),
        (b"x-trace", b"b"),
        (b"Accept-Encoding", b"gzip"),
        (b"accept-language", b"en"),
    ];
    let before = get(&FIELD_JUDGEMENTS);
    let kept = relayed_fields(caller);
    assert_eq!(get(&FIELD_JUDGEMENTS) - before, caller.len());
    assert_eq!(kept.iter().count(), 3);
    let before = get(&FIELD_JUDGEMENTS);
    drop(relayed_fields(std::iter::empty()));
    assert_eq!(get(&FIELD_JUDGEMENTS) - before, 0);
}

#[test]
fn relayed_fields_defers_reservations_until_first_surviving_header() {
    use crate::counts::{get, FIELD_JUDGEMENTS};

    let only_filtered: [(&[u8], &[u8]); 4] = [
        (b"Content-Type", b"application/json"),
        (b"HOST", b"busbar.example"),
        (b"Accept-Encoding", b"gzip, br"),
        (b"content-type", b"text/plain"),
    ];
    let before = get(&FIELD_JUDGEMENTS);
    let kept = relayed_fields(only_filtered);
    assert_eq!(get(&FIELD_JUDGEMENTS) - before, only_filtered.len());
    assert!(kept.is_empty());
    assert_eq!(kept.bytes.capacity(), 0);
    assert_eq!(kept.ends.capacity(), 0);

    // Filtered prefix followed by one trailing surviving field reserves only for that field.
    let trailing_surviving: [(&[u8], &[u8]); 3] = [
        (b"Content-Type", b"application/json"),
        (b"Host", b"busbar.example"),
        (b"X-Trace", b"only-kept"),
    ];
    let before = get(&FIELD_JUDGEMENTS);
    let kept = relayed_fields(trailing_surviving);
    assert_eq!(get(&FIELD_JUDGEMENTS) - before, trailing_surviving.len());
    assert_eq!(
        kept.iter()
            .map(|(n, v)| (n.to_vec(), v.to_vec()))
            .collect::<Vec<_>>(),
        vec![(b"x-trace".to_vec(), b"only-kept".to_vec())]
    );
    assert_eq!(kept.bytes.capacity(), b"X-Trace".len() + b"only-kept".len());
    assert_eq!(kept.ends.capacity(), 1);
}

/// The money rule's reading of a whole answer by its declared pointers, as the body would be read
/// kept whole: the reference the piece-by-piece reading is held to.
fn by_pointer(status: u32, body: &[u8]) -> Result<Vec<(u32, u64)>, UnreadableUsage> {
    let ok = (200..300).contains(&status) && read_raw(body, "/error").is_none_or(|e| e == b"null");
    if !ok {
        return Ok(vec![]);
    }

    if !body.trim_ascii_start().starts_with(b"{") {
        return Err(UnreadableUsage(crate::codec::PTR_USAGE_UNITS));
    }
    let count = |p: &'static str| match read_raw(body, p) {
        None => Ok(None),
        Some(raw) => count(raw)
            .map(|n| Some(reported(0, n).amount))
            .ok_or(UnreadableUsage(p)),
    };
    let units = count(crate::codec::PTR_USAGE_UNITS)?;
    let input = count(crate::codec::PTR_USAGE_INPUT_TOKENS)?;
    let output = count(crate::codec::PTR_USAGE_OUTPUT_TOKENS)?;
    let mut out = Vec::new();
    match units {
        Some(n) => out.push((DECISION, n)),
        // A jev far end that declares no decision count states its usage whole in its tokens.
        None if input.is_some() && output.is_some() => {}
        None => out.push((DECISION, ABSENT)),
    }
    if let Some(n) = input {
        out.push((INPUT, n));
    }
    if let Some(n) = output {
        out.push((OUTPUT, n));
    }
    out.push((FEE, 1));
    Ok(out)
}

/// The answer read in two pieces split at `at`.
fn split_billed(status: u32, body: &[u8], at: usize) -> Result<Vec<(u32, u64)>, UnreadableUsage> {
    let mut reading = FarEndReading::default();
    reading.piece(&body[..at]);
    reading.piece(&body[at..]);
    reading
        .counts(Some(status))
        .map(|c| c.into_iter().flatten().map(row).collect())
}

#[test]
fn the_reading_is_the_pointers_reading_wherever_the_pieces_split() {
    let answers: [&[u8]; 14] = [
        br#"{"request_id":"req_1","usage":{"units":42},"answers":{"decision":"approve"}}"#,
        br#" { "usage" : { "input_tokens" : 12 , "units" : 3, "output_tokens":5 } } "#,
        br#"{"answers":{"usage":{"units":9}},"usage":{"units":2}}"#,
        br#"{"state":{"error":"x","usage":{"units":"q"}},"usage":{}}"#,
        br#"{"error":null,"usage":{"units":7}}"#,
        br#"{"error":{"code":"x","message":"y"},"usage":{"units":3}}"#,
        br#"{"error":"down"}"#,
        br#"{"usage":{"units":7.5}}"#,
        br#"{"usage":{"units":"7"}}"#,
        br#"{"usage":{"units":[1]}}"#,
        br#"{"usage":{"units":99999999999999999999999999}}"#,
        br#"{"a\"usage":{"units":"no"},"usage":{"output_tokens":-1}}"#,
        br#"{"usage":"n/a","x":[{"usage":{"units":7}}]}"#,
        br#"[{"usage":{"units":5}}]"#,
    ];
    for body in answers {
        for status in [200, 500] {
            let want = by_pointer(status, body);
            for at in 0..=body.len() {
                assert_eq!(
                    split_billed(status, body, at),
                    want,
                    "{status} {} split at {at}",
                    String::from_utf8_lossy(body)
                );
            }
        }
    }
}

/// Malformed bodies give the same result at every split point: the streaming reader must not
/// change its reading depending on where a piece boundary falls in broken JSON.
#[test]
fn malformed_bodies_are_split_consistent() {
    let malformed: &[&[u8]] = &[
        // Truncated mid-value: no closing brace.
        br#"{"usage":{"units":7"#,
        // Truncated inside a string.
        br#"{"error":"trunc"#,
        // Garbage after the opening brace.
        br#"{"usage":{"units":3},,}"#,
        // Array root (not an object): the reader rejects it.
        br#"[{"usage":{"units":5}}]"#,
    ];
    for body in malformed {
        for status in [200, 500] {
            // The whole-body reading is the reference for every split.
            let mut whole = FarEndReading::default();
            whole.piece(body);
            let want = whole.counts(Some(status));
            for at in 0..=body.len() {
                let mut reading = FarEndReading::default();
                reading.piece(&body[..at]);
                reading.piece(&body[at..]);
                assert_eq!(
                    reading.counts(Some(status)),
                    want,
                    "{status} {} split at {at}",
                    String::from_utf8_lossy(body)
                );
            }
        }
    }
}

/// An answer of any size is read whole, its count found past a megabyte of other bytes. This test
/// only checks that the count is found; it does not check allocation.
#[test]
fn a_large_answer_is_read_without_keeping_it() {
    let mut reading = FarEndReading::default();
    reading.piece(br#"{"answers":{"blob":""#);
    let filler = [b'x'; 4096];
    for _ in 0..256 {
        reading.piece(&filler);
    }
    reading.piece(br#""},"usage":{"units":4}}"#);
    assert_eq!(
        reading.counts(Some(200)).map(|c| c[0].map(|u| u.amount)),
        Ok(Some(4))
    );
}

/// The counts of a `nanojev` answer, `(class, amount)`.
fn nanojev_billed(status: u32, body: &[u8]) -> Result<Vec<(u32, u64)>, UnreadableUsage> {
    let mut reading = FarEndReading::for_dialect(dialect::DIALECT_NANOJEV);
    reading.piece(body);
    reading
        .counts(Some(status))
        .map(|c| c.into_iter().flatten().map(row).collect())
}

#[test]
fn a_nanojev_answer_bills_its_execution_states() {
    assert_eq!(
        nanojev_billed(200, br#"{"execution":{"states":3},"result":{}}"#),
        Ok(vec![(DECISION, 3), (FEE, 1)])
    );
    assert_eq!(
        nanojev_billed(
            200,
            br#"{"usage":{"units":9,"input_tokens":4},"execution":{"states":1}}"#
        ),
        Ok(vec![(DECISION, 1), (FEE, 1)]),
        "jev's usage members are not nanojev's"
    );
    for missing in [
        &br#"{"result":{}}"#[..],
        br#"{"execution":{}}"#,
        br#"{"usage":{"units":2}}"#,
    ] {
        assert_eq!(
            nanojev_billed(200, missing),
            Err(UnreadableUsage(crate::codec::PTR_EXECUTION_STATES)),
            "{}",
            String::from_utf8_lossy(missing)
        );
    }
    assert_eq!(
        nanojev_billed(200, br#"{"execution":{"states":2.5}}"#),
        Ok(vec![(DECISION, 2_500_000), (FEE, 1)])
    );
    assert_eq!(
        nanojev_billed(500, br#"{"result":{}}"#),
        Ok(vec![]),
        "a failure bills nothing"
    );

    let body = br#"{"execution" : {"trace":[{"states":99}], "states" : 12}}"#;
    for at in 0..=body.len() {
        let mut reading = FarEndReading::for_dialect(dialect::DIALECT_NANOJEV);
        reading.piece(&body[..at]);
        reading.piece(&body[at..]);
        assert_eq!(
            reading.counts(Some(200)).map(|c| c[0].map(|u| u.amount)),
            Ok(Some(12)),
            "split at {at}"
        );
    }
}

#[test]
fn a_nanojev_200_with_error_bills_nothing() {
    // A 200 whose body carries `/error` (not null) is not a success: bills nothing.
    assert_eq!(
        nanojev_billed(
            200,
            br#"{"error":{"code":"x","message":"y"},"execution":{"states":3}}"#
        ),
        Ok(vec![]),
        "a 200 with a non-null /error must not bill"
    );
    assert_eq!(
        nanojev_billed(200, br#"{"error":"down","execution":{"states":5}}"#),
        Ok(vec![]),
        "a string /error at 200 must not bill"
    );
    // A null /error is not an error: it bills normally.
    assert_eq!(
        nanojev_billed(200, br#"{"error":null,"execution":{"states":2}}"#),
        Ok(vec![(DECISION, 2), (FEE, 1)]),
        "a null /error at 200 must still bill"
    );
    // Non-200 non-500 statuses also bill nothing.
    assert_eq!(
        nanojev_billed(429, br#"{"execution":{"states":1}}"#),
        Ok(vec![]),
        "a 429 must not bill"
    );
    // Split-equivalence for nanojev error-at-200.
    let body = br#"{"error":{"code":"x"},"execution":{"states":3}}"#;
    for at in 0..=body.len() {
        let mut reading = FarEndReading::for_dialect(dialect::DIALECT_NANOJEV);
        reading.piece(&body[..at]);
        reading.piece(&body[at..]);
        assert_eq!(
            reading.counts(Some(200)),
            Ok([None; 4]),
            "nanojev error-at-200 split at {at}"
        );
    }
}

#[test]
fn a_success_with_no_count_is_absent_not_a_far_end_count() {
    let mut none = FarEndReading::default();
    none.piece(br#"{"answers":{}}"#);
    let counts = none.counts(Some(200)).expect("a success");
    assert_eq!(
        counts[0],
        Some(Units {
            class: DECISION,
            source: Source::Absent,
            amount: 0
        })
    );
    assert_eq!(counts[3].map(|f| f.source), Some(Source::Reported));
    let mut stated = FarEndReading::default();
    stated.piece(br#"{"usage":{"units":5}}"#);
    let counts = stated.counts(Some(200)).expect("a success");
    assert_eq!(counts[0].map(|d| d.source), Some(Source::Reported));
}

#[test]
fn a_target_names_its_claims_dialect() {
    assert_eq!(dialect_at("/v1/systemone"), Some(dialect::DIALECT_JEV));
    assert_eq!(dialect_at("/v1/systemone?x=1"), Some(dialect::DIALECT_JEV));
    assert_eq!(dialect_at("/api/evaluate"), Some(dialect::DIALECT_NANOJEV));
    assert_eq!(dialect_at("/v1/models"), None);
}

/// A hook's rewrite envelope as the kernel hands it: one message whose content is
/// `document`.
fn rewrite_of(document: &str) -> Vec<u8> {
    busbar_plugin_sdk::json::to_vec(&busbar_plugin_sdk::json::json!({
        "messages": [{ "role": "user", "content": document }],
        "tools": [],
    }))
    .expect("JSON")
}

/// THE REWRITE REPLACES THE REQUEST WHOLESALE: the members the document
/// states, the caller's own bytes kept where a value is unchanged, the caller's `model` kept, and a
/// member the caller did not send added.
#[test]
fn a_rewrite_replaces_the_request_with_its_document() {
    let body = b"{ \"state\" : {\"amount\": 7},\n  \"model\":\"m\", \"note\": [1, 2] }";
    let out = rewritten(
        body,
        &rewrite_of(r#"{"state":{"amount":0},"note":[1,2]}"#),
        "m",
    )
    .expect("the model is the routed one")
    .expect("applied");
    assert_eq!(
        String::from_utf8(out).expect("UTF-8"),
        r#"{"state":{"amount":0},"model":"m","note":[1, 2]}"#
    );
    let added = rewritten(
        br#"{"state":{}}"#,
        &rewrite_of(r#"{"state":{},"context":{"k":1}}"#),
        "m",
    )
    .expect("no model named")
    .expect("applied");
    assert_eq!(added, br#"{"state":{},"context":{"k":1}}"#);
    let into_empty = rewritten(b"{}", &rewrite_of(r#"{"state":1}"#), "m")
        .expect("no model named")
        .expect("applied");
    assert_eq!(into_empty, br#"{"state":1}"#);

    let bare = br#"{"messages":[{"state":2}],"tools":[]}"#;
    assert_eq!(
        rewritten(br#"{"state":1}"#, bare, "m")
            .expect("no model named")
            .expect("applied"),
        br#"{"state":2}"#
    );
}

#[test]
fn a_member_the_rewrite_omits_is_dropped() {
    let body = br#"{"model":"m","state":{"amount":7},"pii":{"ssn":"123-45-6789"}}"#;
    let out = rewritten(body, &rewrite_of(r#"{"state":{"amount":7}}"#), "m")
        .expect("no other model named")
        .expect("applied");
    assert_eq!(out, br#"{"model":"m","state":{"amount":7}}"#);
    assert!(!String::from_utf8_lossy(&out).contains("123-45-6789"));
}

/// A nested member name that repeats is a value the hook never saw (it read the last one): the
/// caller's own bytes for that member never reach the far end, whether the document is unchanged
/// or changes another member.
#[test]
fn a_nested_duplicate_the_hook_never_saw_is_not_relayed() {
    let body = br#"{"model":"m","state":{"note":"SECRET-1","note":"ok"},"x":1}"#;
    let unchanged = rewritten(body, &rewrite_of(r#"{"state":{"note":"ok"},"x":1}"#), "m")
        .expect("the routed model")
        .expect("applied");
    assert!(
        !String::from_utf8_lossy(&unchanged).contains("SECRET-1"),
        "{}",
        String::from_utf8_lossy(&unchanged)
    );
    assert_eq!(unchanged, br#"{"model":"m","state":{"note":"ok"},"x":1}"#);
    let changed = rewritten(body, &rewrite_of(r#"{"state":{"note":"ok"},"x":2}"#), "m")
        .expect("the routed model")
        .expect("applied");
    assert_eq!(changed, br#"{"model":"m","state":{"note":"ok"},"x":2}"#);
    // An escaped spelling of the same name is the same name.
    let escaped = br#"{"model":"m","state":[{"n\u006fte":"SECRET-2","note":"ok"}]}"#;
    let out = rewritten(escaped, &rewrite_of(r#"{"state":[{"note":"ok"}]}"#), "m")
        .expect("the routed model")
        .expect("applied");
    assert_eq!(out, br#"{"model":"m","state":[{"note":"ok"}]}"#);
    // Without a repeat the caller's own bytes are kept as before.
    let plain = br#"{"model":"m","state":{"note" : "ok"},"x":1}"#;
    let kept = rewritten(plain, &rewrite_of(r#"{"state":{"note":"ok"},"x":2}"#), "m")
        .expect("the routed model")
        .expect("applied");
    assert_eq!(kept, br#"{"model":"m","state":{"note" : "ok"},"x":2}"#);
}

/// A rewrite whose `model` is no string is refused without its value being named: the refusal is
/// logged, and the value may hold decision content.
#[test]
fn a_rewrite_naming_a_non_string_model_does_not_state_it() {
    let body = br#"{"model":"m","state":{}}"#;
    let refused = rewritten(
        body,
        &rewrite_of(r#"{"model":{"ssn":"SECRET-3"},"state":{}}"#),
        "m",
    );
    let Err(NotApplied::Model(ModelRewritten { named })) = refused else {
        panic!("a non-string model is refused: {refused:?}");
    };
    assert_eq!(named, "<an object>");
}

#[test]
fn a_rewrite_naming_another_model_is_refused() {
    let body = br#"{"model":"m","state":{}}"#;
    assert_eq!(
        rewritten(body, &rewrite_of(r#"{"model":"other","state":{}}"#), "m"),
        Err(NotApplied::Model(ModelRewritten {
            named: "other".into()
        }))
    );
    let same = rewritten(body, &rewrite_of(r#"{"model":"m","state":{"a":1}}"#), "m")
        .expect("the routed model")
        .expect("applied");
    assert_eq!(same, br#"{"model":"m","state":{"a":1}}"#);

    assert_eq!(
        rewritten(
            br#"{"state":{}}"#,
            &rewrite_of(r#"{"model":"m","state":{}}"#),
            "m"
        ),
        Ok(Some(br#"{"state":{}}"#.to_vec()))
    );
}

#[test]
fn a_rewrite_refusal_keeps_the_first_64_decoded_characters() {
    let body = br#"{"model":"m","state":{}}"#;
    let plain = "한".repeat(63);
    let escaped = r"\u00e9".repeat(61);
    for (model, named) in [
        (format!(r#""{plain}🙂x""#), format!("{plain}🙂")),
        (
            format!(r#""{escaped}\/\n\uD83D\uDE42\u00e7""#),
            format!("{}/\n🙂", "é".repeat(61)),
        ),
    ] {
        let rewrite = format!(r#"{{"messages":[{{"content":{{"model":{model}}}}}]}}"#);
        assert_eq!(
            rewritten(body, rewrite.as_bytes(), "m"),
            Err(NotApplied::Model(ModelRewritten {
                named: named.into()
            }))
        );
    }
}

#[test]
fn a_rewrite_applies_over_a_body_nested_past_the_span_scanners_depth() {
    let deep = format!("{}{}", "[".repeat(70), "]".repeat(70));
    let body = format!(r#"{{"model":"m","deep":{deep},"pii":"123-45-6789","state":{{}}}}"#);
    let out = rewritten(body.as_bytes(), &rewrite_of(r#"{"state":{}}"#), "m")
        .expect("no other model named")
        .expect("the hook's rewrite applies");
    let out: busbar_plugin_sdk::json::Value = busbar_plugin_sdk::json::parse(&out).expect("JSON");
    assert_eq!(
        out,
        busbar_plugin_sdk::json::json!({"model": "m", "state": {}})
    );
}

/// A rewrite whose document is the request as it stands is an applied identity: the kernel refuses a
/// rewrite that answers no replacement, so the same bytes are answered, not `None`.
#[test]
fn an_identity_rewrite_answers_the_request_bytes() {
    let body = br#"{"state":{"amount":7}}"#;
    assert_eq!(
        rewritten(body, &rewrite_of(r#"{"state":{"amount":7}}"#), "m"),
        Ok(Some(body.to_vec()))
    );
    let with_model = br#"{ "model":"m", "state":{} }"#;
    assert_eq!(
        rewritten(with_model, &rewrite_of(r#"{"state":{}}"#), "m"),
        Ok(Some(with_model.to_vec()))
    );
}

/// A rewrite that names no document, or meets a body that is no object, leaves the request as it was
/// The kernel refuses it, which fails closed.
#[test]
fn a_rewrite_that_does_not_apply_leaves_the_request() {
    let body = br#"{"state":{"amount":7}}"#;
    for rewrite in [
        br#"{"messages":[],"tools":[]}"#,
        &rewrite_of("not a document")[..],
        b"not json",
    ] {
        assert_eq!(rewritten(body, rewrite, "m"), Ok(None));
    }
    assert_eq!(
        rewritten(b"[1,2]", &rewrite_of(r#"{"state":1}"#), "m"),
        Ok(None)
    );
}

/// Content names never select a different JSON parser or numeric range.
#[test]
fn opaque_numbers_are_valid_under_every_content_key() {
    for number in [
        "1e309",
        "-1e400",
        "18446744073709551617",
        "27.0",
        "-0",
        "1e99999999999999999999",
    ] {
        assert_eq!(readable(number.as_bytes()), Ok(None));
        for key in [
            "x",
            "system",
            "stream",
            "stream_options",
            "__busbar_gemini_json_array",
        ] {
            let body = format!(r#"{{"model":"m","{key}":[{number}]}}"#);
            assert_eq!(
                readable(body.as_bytes()),
                Ok(Some(ModelRead::Text("m".to_string())))
            );
            assert!(valid(body.as_bytes()));
            let expected = body.replacen(r#""model":"m""#, r#""model":"upstream""#, 1);
            assert_eq!(
                spliced(body.as_bytes(), "upstream"),
                Some(expected.into_bytes())
            );
        }
    }
}

#[test]
fn invalid_strings_are_refused_in_every_position() {
    for value in [
        r#""\uZZZZ""#,
        r#""\u12G4""#,
        r#""\ud800""#,
        r#""\udc00""#,
        r#""\udc00\ud800""#,
        r#""\u"   ""#,
    ] {
        for body in [
            value.to_string(),
            format!("[{value}]"),
            format!(r#"{{"model":"m","x":{value}}}"#),
            format!(r#"{{"model":"m","system":{value}}}"#),
            format!(r#"{{"model":"m","x":{{{value}:1}}}}"#),
        ] {
            assert_eq!(
                readable(body.as_bytes()),
                Err(Unrouted::Unparsable),
                "{body}"
            );
            assert!(!valid(body.as_bytes()), "{body}");
            assert!(canon(&body).is_none(), "{body}");
        }
    }
    for body in [
        br#"{"model":"m","x":"\u00e9\ud83d\ude00"}"#.as_slice(),
        br#"["\"\\\/\b\f\n\r\t"]"#,
    ] {
        assert!(readable(body).is_ok());
        assert!(valid(body));
    }
}

#[test]
fn numeric_grammar_and_depth_still_bound_opaque_documents() {
    for number in [
        "01", "-01", "1.", "1e", "1e+", "+1", "NaN", "Infinity", "--1",
    ] {
        let body = format!(r#"{{"model":"m","x":{number}}}"#);
        assert_eq!(readable(body.as_bytes()), Err(Unrouted::Unparsable));
    }
    for depth in [127, 128, 200, 1000] {
        let body = format!(
            r#"{{"model":"m","x":{}{}}}"#,
            "[".repeat(depth),
            "]".repeat(depth)
        );
        assert_eq!(readable(body.as_bytes()).is_ok(), depth < MAX_PARSE_DEPTH);
    }
    let hidden = format!(
        r#"{{"model":"m","x":"\uAAA\","y":{}{}}}"#,
        "[".repeat(200),
        "]".repeat(200)
    );
    assert_eq!(readable(hidden.as_bytes()), Err(Unrouted::Unparsable));
}

#[test]
fn rewrites_preserve_untouched_large_numbers_exactly() {
    let mantissa = format!("0.{}1", "0".repeat(2000));
    for (exponent, stored_exponent) in [
        ("e12300", "e+12300"),
        ("E12300", "e+12300"),
        ("e+12300", "e+12300"),
        ("e-12300", "e-12300"),
    ] {
        let number = format!("{mantissa}{exponent}");
        let body = format!(r#"{{"model":"m","x":{number},"pii":"secret","state":{{}}}}"#);
        assert!(valid(body.as_bytes()), "valid exact document");
        // The document tree preserves every digit but normalizes exponent syntax. The rewrite must
        // preserve the caller's original bytes, including that syntax, for untouched values.
        assert_eq!(
            canon(&number).as_deref(),
            Some(format!("{mantissa}{stored_exponent}").as_str())
        );
        let replacement = format!(r#"{{"x":{number},"state":{{}}}}"#);
        let actual = rewritten(body.as_bytes(), &rewrite_of(&replacement), "m")
            .expect("applied")
            .expect("redacted");
        let expected = format!(r#"{{"model":"m","x":{number},"state":{{}}}}"#);
        assert_eq!(actual, expected.as_bytes());
    }
}

#[test]
fn a_rewrite_over_a_body_that_does_not_parse_is_a_fault_before_the_rewrite_is_read() {
    let echo = br#"{"messages":[{"role":"user","content":"{\"x\":\"\\ud800\"}"}],"tools":[]}"#;
    for body in [
        &br#"{"model":"m","pii":"123-45-6789","x":"\ud800"}"#[..],
        br#"["\ud800"]"#,
    ] {
        for rewrite in [&echo[..], &rewrite_of(r#"{"state":{}}"#)[..], b"not json"] {
            assert_eq!(rewritten(body, rewrite, "m"), Err(NotApplied::Fault));
        }
    }
    assert_eq!(rewritten(br#"{"model":"m"}"#, b"not json", "m"), Ok(None));

    assert_eq!(
        rewritten(b"{\"model\":", &rewrite_of(r#"{"state":{}}"#), "m"),
        Err(NotApplied::Fault)
    );
}

#[test]
fn a_member_name_is_compared_with_its_escapes_decoded() {
    /// An answer, and what it bills.
    type Case = (&'static [u8], Vec<(u32, u64)>);
    let cases: [Case; 5] = [
        (
            br#"{"usage":{"\u0075nits":7}}"#,
            vec![(DECISION, 7), (FEE, 1)],
        ),
        (
            br#"{"\u0075sage":{"units":4}}"#,
            vec![(DECISION, 4), (FEE, 1)],
        ),
        (
            br#"{"usage":{"units":2,"input\u005Ftokens":3,"\/output_tokens":5}}"#,
            vec![(DECISION, 2), (INPUT, 3), (FEE, 1)],
        ),
        (
            br#"{"\u0065rror":{"code":"x"},"usage":{"units":3}}"#,
            vec![],
        ),
        (
            br#"{"err\\or":{"code":"x"},"usage":{"units":3}}"#,
            vec![(DECISION, 3), (FEE, 1)],
        ),
    ];
    for (body, want) in cases {
        for at in 0..=body.len() {
            assert_eq!(
                split_billed(200, body, at),
                Ok(want.clone()),
                "{} split at {at}",
                String::from_utf8_lossy(body)
            );
        }
        assert_eq!(by_pointer(200, body), Ok(want), "the pointers read it so");
    }
    assert_eq!(
        nanojev_billed(200, br#"{"execution":{"\u0073tates":6}}"#),
        Ok(vec![(DECISION, 6), (FEE, 1)])
    );
}

#[test]
fn a_large_rewrite_preserves_kept_bytes_and_applies_changes() {
    const MEMBERS: usize = 2000;
    let members: Vec<String> = (0..MEMBERS).map(|i| format!(r#""k{i}":{i}"#)).collect();
    let body = format!(r#"{{"model":"m",{}}}"#, members.join(","));

    let kept: Vec<String> = (1..MEMBERS)
        .map(|i| {
            if i == 7 {
                r#""k7":"seven""#.to_string()
            } else {
                format!(r#""k{i}":{i}"#)
            }
        })
        .collect();
    let document = format!("{{{}}}", kept.join(","));
    let out = rewritten(body.as_bytes(), &rewrite_of(&document), "m")
        .expect("applies")
        .expect("changes the request");
    assert_eq!(
        String::from_utf8(out).expect("UTF-8"),
        format!(r#"{{"model":"m",{}}}"#, kept.join(","))
    );
}

#[test]
fn bytes_after_the_answer_document_cannot_replace_its_usage_or_error() {
    for (first, want) in [
        (
            &br#"{"usage":{"units":5}}"#[..],
            vec![(DECISION, 5), (FEE, 1)],
        ),
        (&br#"{"error":{"code":"x"}}"#[..], vec![]),
    ] {
        for suffix in [
            &br#"}{"usage":{"units":9}}"#[..],
            br#"{"error":{}}"#,
            br#"{"error":null,"usage":{"units":9}}"#,
        ] {
            let mut body = first.to_vec();
            body.extend_from_slice(suffix);
            for at in 0..=body.len() {
                let mut reading = FarEndReading::default();
                reading.piece(&body[..at]);
                reading.piece(&body[at..]);
                let counts: Vec<_> = reading
                    .counts(Some(200))
                    .expect("the first document has readable usage")
                    .into_iter()
                    .flatten()
                    .map(|u| (u.class, u.amount))
                    .collect();
                assert_eq!(counts, want, "split at {at}: {body:?}");
            }
        }
    }
}

/// A duplicate usage parent replaces the whole earlier value, as the pointer reader does, even
/// when its replacement carries no counts.
#[test]
fn a_repeated_usage_parent_replaces_all_its_counts() {
    let bodies: &[&[u8]] = &[
        br#"{"usage":{"units":500,"input_tokens":90},"usage":{"units":2}}"#,
        br#"{"usage":{"units":500},"usage":{}}"#,
        br#"{"usage":{"units":500},"usage":null}"#,
        br#"{"usage":{"units":500},"usage":7}"#,
        br#"{"usage":{"units":500},"usage":"none"}"#,
        br#"{"usage":{"units":"bad"},"usage":{}}"#,
        br#"{"usage":{"units":500,"output_tokens":90},"\u0075sage":{"input_tokens":2}}"#,
    ];
    for body in bodies {
        let want = by_pointer(200, body);
        for at in 0..=body.len() {
            assert_eq!(split_billed(200, body, at), want, "{body:?} split at {at}");
        }
    }
    for replacement in ["{}", "null", "7", "\"none\""] {
        let body = format!(r#"{{"execution":{{"states":500}},"\u0065xecution":{replacement}}}"#);
        for at in 0..=body.len() {
            let mut reading = FarEndReading::for_dialect(dialect::DIALECT_NANOJEV);
            reading.piece(&body.as_bytes()[..at]);
            reading.piece(&body.as_bytes()[at..]);
            assert_eq!(
                reading.counts(Some(200)),
                Err(UnreadableUsage(crate::codec::PTR_EXECUTION_STATES)),
                "{body} split at {at}"
            );
            assert_eq!(
                reading.floored(Some(200))[0].map(|u| u.source),
                Some(Source::Absent)
            );
        }
    }
}

#[test]
fn a_cut_in_a_replacement_usage_parent_cannot_bill_the_superseded_counts() {
    for (dialect, prefix) in [
        (
            dialect::DIALECT_JEV,
            &br#"{"usage":{"units":500},"usage":{"units":2"#[..],
        ),
        (
            dialect::DIALECT_NANOJEV,
            &br#"{"execution":{"states":500},"execution":{"states":2"#[..],
        ),
    ] {
        let mut reading = FarEndReading::for_dialect(dialect);
        reading.piece(prefix);
        assert_eq!(reading.cut(Some(200)), [None; 4], "{prefix:?}");
    }
}

#[test]
fn an_identity_rewrite_does_not_resurrect_an_earlier_duplicate_member() {
    let body = br#"{"model":"jev","state":"SSN 123-45-6789","state":"ok"}"#;
    let out = rewritten(body, &rewrite_of(r#"{"state":"ok"}"#), "jev")
        .expect("applies")
        .expect("a rewrite document");
    let text = String::from_utf8(out).expect("UTF-8");
    assert!(!text.contains("123-45-6789"), "{text}");
    assert!(text.contains(r#""state":"ok""#), "{text}");
    // A body with no repeated member is still forwarded byte for byte.
    let plain = br#"{"model":"jev", "state" : "ok"}"#;
    assert_eq!(
        rewritten(plain, &rewrite_of(r#"{"state":"ok"}"#), "jev").expect("applies"),
        Some(plain.to_vec())
    );
}

#[test]
fn a_cut_after_a_repeated_count_cannot_bill_the_superseded_count() {
    for (dialect, prefix) in [
        (
            dialect::DIALECT_JEV,
            &br#"{"usage":{"units":500,"units":2"#[..],
        ),
        (dialect::DIALECT_JEV, br#"{"usage":{"units":500,"units":"#),
        (dialect::DIALECT_JEV, br#"{"usage":{"units":500,"units""#),
        (dialect::DIALECT_JEV, br#"{"usage":{"units":500},"usage""#),
        (dialect::DIALECT_JEV, br#"{"usage":{"units":500},"usage":"#),
        (
            dialect::DIALECT_NANOJEV,
            br#"{"execution":{"states":500,"states":2"#,
        ),
    ] {
        let mut reading = FarEndReading::for_dialect(dialect);
        reading.piece(prefix);
        assert_eq!(
            reading.cut(Some(200))[0],
            None,
            "{}",
            String::from_utf8_lossy(prefix)
        );
    }
    // A count read whole and never repeated still bills on a cut, and a whole answer's last
    // duplicate still wins.
    let mut reading = FarEndReading::for_dialect(dialect::DIALECT_JEV);
    reading.piece(br#"{"usage":{"units":500,"other":1"#);
    assert_eq!(reading.cut(Some(200))[0].map(|u| u.amount), Some(500));
    assert_eq!(
        billed(200, br#"{"usage":{"units":500,"units":2}}"#),
        Ok(vec![(DECISION, 2), (FEE, 1)])
    );
}

#[test]
fn a_cut_only_lets_an_established_error_suppress_completed_counts() {
    let kept = [
        Some(Units {
            class: DECISION,
            source: Source::Reported,
            amount: 2,
        }),
        None,
        None,
        None,
    ];
    for (error, expected) in [
        ("", kept),
        ("n", kept),
        ("nu", kept),
        ("nul", kept),
        ("null", kept),
        ("f", [None; 4]),
        ("t", [None; 4]),
        ("-", [None; 4]),
        ("0", [None; 4]),
        ("\"", [None; 4]),
        ("[", [None; 4]),
        ("{", [None; 4]),
        (r#"true,"error":n"#, [None; 4]),
        (r#"true,"error":nu"#, [None; 4]),
        (r#"true,"error":nul"#, [None; 4]),
        (r#"true,"error":null"#, kept),
    ] {
        let body = format!(r#"{{"usage":{{"units":2}},"error":{error}"#);
        for at in 0..=body.len() {
            let mut reading = FarEndReading::default();
            reading.piece(&body.as_bytes()[..at]);
            reading.piece(&body.as_bytes()[at..]);
            assert_eq!(reading.cut(Some(200)), expected, "{body} split at {at}");
            assert_eq!(reading.cut(None), [None; 4]);
            assert_eq!(reading.cut(Some(503)), [None; 4]);
        }
    }
    assert_eq!(
        billed(200, br#"{"usage":{"units":2},"error":true,"error":null}"#),
        Ok(vec![(DECISION, 2), (FEE, 1)])
    );
}

#[test]
fn exact_decimal_counts_survive_every_fragment_boundary() {
    for (raw, amount, source) in [
        ("27.5", 27_500_000, Source::ReportedMicros),
        ("27.1", 27_100_000, Source::ReportedMicros),
        ("27.0", 27, Source::Reported),
        ("1e3", 1000, Source::Reported),
        ("0.000001", 1, Source::ReportedMicros),
        ("0.000000", 0, Source::Reported),
        ("0e+2147483648", 0, Source::Reported),
        ("-0e2147483648", 0, Source::Reported),
        ("0.000E-2147483649", 0, Source::Reported),
        ("0e99999999999999999999999999999", 0, Source::Reported),
        (
            "9223372036854.775807",
            i64::MAX as u64,
            Source::ReportedMicros,
        ),
    ] {
        for (dialect, parent, field) in [(0, "usage", "units"), (1, "execution", "states")] {
            let body = format!(r#"{{"{parent}":{{"{field}":{raw}}}}}"#);
            for at in 0..=body.len() {
                let mut reading = FarEndReading::for_dialect(dialect);
                reading.piece(&body.as_bytes()[..at]);
                reading.piece(&body.as_bytes()[at..]);
                assert_eq!(
                    reading.counts(Some(200)).unwrap()[0],
                    Some(Units {
                        class: DECISION,
                        source,
                        amount,
                    }),
                    "{body} split at {at}"
                );
            }
        }
    }
}

#[test]
fn a_malformed_usage_member_does_not_bill_and_readable_siblings_do() {
    for units in [
        r#""units" 4"#,
        r#""units" : : 4"#,
        r#""units" 2 : 4"#,
        r#""units": , 4"#,
        r#""units":"four" 4"#,
        r#""units":{"amount":4} 4"#,
        r#""units":9,"units" 4"#,
    ] {
        let body = format!(r#"{{"usage":{{"input_tokens":3,{units},"output_tokens":5}}}}"#);
        for at in 0..=body.len() {
            let mut reading = FarEndReading::default();
            reading.piece(&body.as_bytes()[..at]);
            reading.piece(&body.as_bytes()[at..]);
            assert_eq!(
                reading.counts(Some(200)),
                Err(UnreadableUsage(crate::codec::PTR_USAGE_UNITS)),
                "{body} split at {at}"
            );
            let kept = reading.floored(Some(200));
            assert_eq!(kept[0], None);
            assert_eq!(kept[1].map(|u| u.amount), Some(3));
            assert_eq!(kept[2].map(|u| u.amount), Some(5));
            assert_eq!(reading.cut(Some(200)), [None, kept[1], kept[2], None]);
        }
    }
}

#[test]
fn a_usage_parent_only_reads_its_associated_object_value() {
    for usage in [
        r#""usage" {"units":2}"#,
        r#""usage" :: {"units":2}"#,
        r#""usage" null : {"units":2}"#,
        r#""usage":null {"units":2}"#,
    ] {
        let body = format!(r#"{{"usage":{{"units":9}}, {usage}}}"#);
        for at in 0..=body.len() {
            let mut reading = FarEndReading::default();
            reading.piece(&body.as_bytes()[..at]);
            reading.piece(&body.as_bytes()[at..]);
            let counts = reading.counts(Some(200)).unwrap();
            assert_eq!(
                counts[0].map(|u| u.source),
                Some(Source::Absent),
                "{body} split at {at}"
            );
            assert_eq!(reading.cut(Some(200)), [None; 4]);
        }
    }
}

#[test]
fn an_error_member_only_reads_its_associated_value() {
    for (error, success) in [
        (r#""error" true"#, true),
        (r#""error" :: true"#, true),
        (r#""error":null true"#, true),
        (r#""error":true,"error" null"#, false),
        (r#""error":true,"error" :: null"#, false),
    ] {
        let body = format!(r#"{{"usage":{{"units":2}}, {error}}}"#);
        for at in 0..=body.len() {
            let mut reading = FarEndReading::default();
            reading.piece(&body.as_bytes()[..at]);
            reading.piece(&body.as_bytes()[at..]);
            assert_eq!(reading.success(Some(200)), success, "{body} split at {at}");
            assert_eq!(
                reading.cut(Some(200))[0].map(|u| u.amount),
                success.then_some(2)
            );
        }
    }
}

#[test]
fn a_usage_scalar_requires_an_object_member_delimiter() {
    for tail in [":0", " [0]", "{}", " \"text\"", "]", " 1"] {
        let body = format!(r#"{{"usage":{{"input_tokens":3,"units":2{tail}}}}}"#);
        for split in 0..=body.len() {
            let mut reading = FarEndReading::default();
            reading.piece(&body.as_bytes()[..split]);
            reading.piece(&body.as_bytes()[split..]);
            assert!(reading.counts(Some(200)).is_err(), "{tail} at {split}");
            let kept = reading.floored(Some(200));
            assert_eq!(kept[0], None);
            assert_eq!(kept[1].map(|units| units.amount), Some(3));
            assert_eq!(reading.cut(Some(200)), [None, kept[1], None, None]);
        }
    }

    let mut reading = FarEndReading::default();
    reading.piece(br#"{"usage":{"units":2  "#);
    assert_eq!(reading.cut(Some(200))[0].map(|units| units.amount), Some(2));
    reading.piece(b" }}");
    assert_eq!(reading.counts(Some(200)).unwrap()[0].unwrap().amount, 2);
}

#[test]
fn normal_eof_marks_a_count_without_a_value_as_unreadable() {
    for body in [
        br#"{"usage":{"input_tokens":3,"units""#.as_slice(),
        br#"{"usage":{"input_tokens":3,"units":2,"units""#,
        br#"{"usage":{"input_tokens":3,"units":"#,
        br#"{"usage":{"input_tokens":3,"units":  "#,
    ] {
        for at in 0..=body.len() {
            let mut reading = FarEndReading::default();
            reading.piece(&body[..at]);
            reading.piece(&body[at..]);
            assert_eq!(
                reading.counts(Some(200)),
                Err(UnreadableUsage(crate::codec::PTR_USAGE_UNITS))
            );
            let kept = reading.floored(Some(200));
            assert_eq!(kept[0], None);
            assert_eq!(kept[1].map(|u| u.amount), Some(3));
            assert_eq!(reading.cut(Some(200)), [None, kept[1], None, None]);
        }
    }
}

#[test]
fn a_colon_separated_count_at_eof_settles_only_on_normal_completion() {
    let body = b"{\"usage\" \r\n : {\"input_tokens\" : 3, \"units\"\t: 2.5";
    for at in 0..=body.len() {
        let mut reading = FarEndReading::default();
        reading.piece(&body[..at]);
        reading.piece(&body[at..]);
        let counts = reading.counts(Some(200)).unwrap();
        assert_eq!(
            counts[0],
            Some(Units {
                class: DECISION,
                source: Source::ReportedMicros,
                amount: 2_500_000,
            }),
            "split at {at}"
        );
        assert_eq!(counts[1].map(|u| u.amount), Some(3));
        assert_eq!(reading.cut(Some(200)), [None, counts[1], None, None]);
    }
}

#[test]
fn refused_decision_counts_never_become_a_floor() {
    for raw in [
        "0.0000001",
        "9223372036854.775808",
        "9223372036855",
        "-1",
        "0e",
        "0e+",
        "0e-",
        "0e+-1",
        "0e1e2",
        "0e２",
        "00e2147483648",
        "0.e2147483648",
        "+0e2147483648",
        "1e2147483648",
        "1e-2147483649",
        "0e999999999999999999999999999999",
    ] {
        let body =
            format!(r#"{{"usage":{{"units":{raw},"input_tokens":27.1,"output_tokens":0}}}}"#);
        let mut reading = FarEndReading::default();
        reading.piece(body.as_bytes());
        assert!(reading.counts(Some(200)).is_err(), "{raw}");
        let kept = reading.floored(Some(200));
        assert_eq!(kept[0], None, "{raw}");
        assert_eq!(
            kept[1],
            Some(Units {
                class: INPUT,
                source: Source::ReportedMicros,
                amount: 27_100_000
            })
        );
        assert_eq!(
            kept[2],
            Some(Units {
                class: OUTPUT,
                source: Source::Reported,
                amount: 0
            })
        );
        assert_eq!(kept[3].map(|u| u.amount), Some(1));
    }
}

#[test]
fn a_cut_bills_only_completed_exact_decimal_counts() {
    let mut reading = FarEndReading::default();
    reading.piece(br#"{"usage":{"units":27.5,"input_tokens":27.1"#);
    assert_eq!(
        reading.cut(Some(200)),
        [
            Some(Units {
                class: DECISION,
                source: Source::ReportedMicros,
                amount: 27_500_000,
            }),
            None,
            None,
            None
        ]
    );
    reading.piece(br#", "output_tokens":0.0000001}}"#);
    assert_eq!(
        reading.cut(Some(200))[1],
        Some(Units {
            class: INPUT,
            source: Source::ReportedMicros,
            amount: 27_100_000,
        })
    );
    assert_eq!(reading.cut(Some(200))[2], None);
}

/// Malformed documents (bad structure, a bad literal, a bad escape, bytes that are not UTF-8) are
/// refused by both the routing read and the whole-body check; well-formed literals pass.
#[test]
fn a_malformed_document_is_refused_where_it_breaks() {
    for bad in [
        &br#"{1:2}"#[..],
        br#"{"a" 1}"#,
        br#"{"a":1 "b":2}"#,
        br#"[1 2]"#,
        br#"[{"a" 1}]"#,
        br#"[{"a":1 "b":2}]"#,
        br#"[fals]"#,
        b"\"\xff\"",
        br#"["\ud800"]"#,
        br#"["\x"]"#,
    ] {
        assert!(!valid(bad), "{}", String::from_utf8_lossy(bad));
        assert!(readable(bad).is_err(), "{}", String::from_utf8_lossy(bad));
    }
    for good in [
        &br#"[false, true, null]"#[..],
        br#"{"model":"m","f":false}"#,
    ] {
        assert!(valid(good), "{}", String::from_utf8_lossy(good));
        assert!(readable(good).is_ok(), "{}", String::from_utf8_lossy(good));
    }
}

/// A string is valid where every escape is whole and every surrogate is half of a pair, high
/// half first; an empty container counts toward the depth as a full one does.
#[test]
fn a_string_is_valid_only_with_whole_escapes_and_paired_surrogates() {
    assert!(valid(br#""a\u00e9""#));
    assert!(valid(br#""\ud83d\ude00""#));
    assert!(valid(br#""\ud83d\ude00\u0000""#));
    for bad in [
        &br#""\ud800""#[..],
        br#""\ud800A""#,
        br#""\ud800\ud800""#,
        br#""\ude00\ud83d""#,
        br#""\ud83d \ude00""#,
        br#""\ud83d\ude0""#,
    ] {
        assert!(!valid(bad), "{}", String::from_utf8_lossy(bad));
    }
    for (depth, held) in [(127, true), (128, true), (129, false)] {
        let body = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert_eq!(valid(body.as_bytes()), held, "{depth}");
        let body = format!(r#"{}{{}}{}"#, "[".repeat(depth - 1), "]".repeat(depth - 1));
        assert_eq!(valid(body.as_bytes()), held, "{depth}");
    }
}

/// A repeated member name is found at any depth and under any spelling; every other value reads.
#[test]
fn unique_names_reads_every_value_and_finds_a_repeat_at_any_depth() {
    assert!(unique_names(
        br#"{"a":[true,false,-1,1.5,1e400,null,"s",{"b":1,"c":{"b":2}}]}"#
    ));
    assert!(!unique_names(br#"[{"a":1,"\u0061":2}]"#));
    assert!(!unique_names(br#"{"x":{"y":[{"z":1,"z":2}]}}"#));
    assert!(!unique_names(b"{"));
}

/// The names of a deeply nested document are judged in one walk of it: a nested value is never
/// skipped over by its parent and then walked again, once per level it sits under.
#[test]
fn unique_names_walks_a_nested_document_once() {
    use crate::counts::{get, WALKED_BYTES};
    let depth = 64;
    let leaf = "0,".repeat(4096);
    let body = format!("{}[{leaf}0]{}", r#"{"a":"#.repeat(depth), "}".repeat(depth));
    let before = get(&WALKED_BYTES);
    assert!(unique_names(body.as_bytes()));
    let walked = get(&WALKED_BYTES) - before;
    // A walk per level passes over the leaf 64 times; one walk, about once.
    assert!(
        walked < 2 * body.len(),
        "{walked} bytes walked for {}",
        body.len()
    );
    let repeated = format!(
        "{}{{\"b\":1,\"b\":2}}{}",
        r#"{"a":"#.repeat(depth),
        "}".repeat(depth)
    );
    assert!(!unique_names(repeated.as_bytes()));
}

/// A request that is not UTF-8 is counted as its lossy text, one replacement per bad byte.
#[test]
fn a_request_that_is_not_utf8_is_counted_lossily() {
    assert_eq!(chars_of(b"\xffab"), 3);
    assert_eq!(chars_of("é!".as_bytes()), 2);
}

/// A rewrite that names no document leaves the request as it is; the document is the last
/// message that resolves to an object.
#[test]
fn a_rewrite_names_its_document_by_the_last_object_message() {
    let body = br#"{"model":"m","state":{"a":1}}"#;
    for none in [
        &br#"[]"#[..],
        br#"{"messages":{}}"#,
        br#"{"tools":[]}"#,
        br#"{"messages":[{"role":"user"},7,{"content":7},{"content":"not json"},{"content":"[1]"}]}"#,
    ] {
        assert_eq!(
            rewritten(body, none, "m"),
            Ok(None),
            "{}",
            String::from_utf8_lossy(none)
        );
    }
    // The role-less message wins over the earlier object content and the trailing unusable messages.
    let out = rewritten(
        body,
        br#"{"messages":[{"role":"user","content":{"state":{"a":3}}},{"state":{"a":2}},{"role":"user"},{"content":5}]}"#,
        "m",
    )
    .expect("the routed model")
    .expect("applied");
    assert_eq!(out, br#"{"model":"m","state":{"a":2}}"#);
}

/// A rewrite whose `model` is an array or a scalar other than the routed name is refused, the array
/// named by its kind and the number normalized.
#[test]
fn a_rewrite_naming_an_array_or_number_model_is_refused_by_kind() {
    let body = br#"{"model":"m","state":{}}"#;
    for (model, named) in [
        ("[1]", "<an array>"),
        ("7", "7"),
        ("1E2", "1e+2"),
        ("true", "true"),
    ] {
        assert_eq!(
            rewritten(
                body,
                &rewrite_of(&format!(r#"{{"model":{model},"state":{{}}}}"#)),
                "m"
            ),
            Err(NotApplied::Model(ModelRewritten {
                named: named.into()
            })),
            "{model}"
        );
    }
}

#[test]
fn a_rewrite_refusal_bounds_the_normalized_number() {
    let body = br#"{"model":"m"}"#;
    let mantissa = "7".repeat(61);
    for (model, named) in [
        ("7".repeat(65), "7".repeat(64)),
        (format!("{mantissa}E2345"), format!("{mantissa}e+2")),
        (format!("{mantissa}E-2345"), format!("{mantissa}e-2")),
    ] {
        let rewrite = format!(r#"{{"messages":[{{"content":{{"model":{model}}}}}]}}"#);
        assert_eq!(
            rewritten(body, rewrite.as_bytes(), "m"),
            Err(NotApplied::Model(ModelRewritten {
                named: named.into()
            }))
        );
    }
}

/// A count spelled in 32 bytes or more is unreadable, even when its value is exact.
#[test]
fn a_count_spelled_past_the_scalar_cap_is_unreadable() {
    let long = format!("2.{}", "0".repeat(29));
    assert_eq!(long.len(), 31);
    assert_eq!(
        billed(200, format!(r#"{{"usage":{{"units":{long}}}}}"#).as_bytes())
            .expect("31 bytes read")[0],
        (DECISION, 2)
    );
    let longer = format!("{long}0");
    assert_eq!(
        billed(
            200,
            format!(r#"{{"usage":{{"units":{longer}}}}}"#).as_bytes()
        ),
        Err(UnreadableUsage(crate::codec::PTR_USAGE_UNITS))
    );
}

/// Member names are compared decoded: an escaped spelling of `usage` or `units` is the member,
/// and names carrying other escapes (or non-ASCII ones) are not.
#[test]
fn escaped_member_names_are_read_decoded() {
    let body =
        br#"{"\b\f\n\r\t":1,"\u00e9":{"units":9},"us\u0061ge":{"\u0075nits":4,"x\nunits":5}}"#;
    assert_eq!(billed(200, body).expect("a whole count")[0], (DECISION, 4));
}

#[test]
fn unknown_key_escapes_do_not_name_or_replace_a_reported_count() {
    let body = br#"{"usage":{"units":4,"uni\ts":1,"un\its":2},"u\sage":{"units":3},"err\or":true}"#;
    for at in 0..=body.len() {
        let mut reading = FarEndReading::default();
        reading.piece(&body[..at]);
        reading.piece(&body[at..]);
        let expected = Some(Units {
            class: DECISION,
            source: Source::Reported,
            amount: 4,
        });
        assert_eq!(
            reading.counts(Some(200)).unwrap()[0],
            expected,
            "split at {at}"
        );
        assert_eq!(reading.cut(Some(200))[0], expected, "split at {at}");
    }
}

#[test]
fn a_non_object_root_has_no_more_settlement_fields_to_read() {
    let mut reading = FarEndReading::default();
    reading.piece(b"  [");
    let root = reading.clone();
    reading.piece(br#"0, {"usage":{"units":4},"description":"#);
    assert_eq!(reading, root);
    assert_eq!(reading.cut(Some(200)), [None; 4]);
}

/// A non-success bills nothing, whether read whole, after an unreadable count, or cut.
#[test]
fn a_non_success_bills_nothing_on_every_path() {
    let mut reading = FarEndReading::default();
    reading.piece(br#"{"usage":{"units":"x"}}"#);
    assert_eq!(reading.counts(Some(500)), Ok([None; 4]));
    assert_eq!(reading.floored(Some(500)), [None; 4]);
    assert_eq!(reading.cut(Some(500)), [None; 4]);
    assert_ne!(reading.floored(Some(200)), [None; 4]);
}

#[test]
fn jev_refusals_follow_the_published_error_envelope() {
    for (status, error_type) in [
        (400, "api_usage_error"),
        (401, "authentication_error"),
        (403, "permission_denied"),
        (404, "not_found"),
        (429, "rate_limit_error"),
        (500, "internal_error"),
        (503, "internal_error"),
    ] {
        let message = "kernel says: \"refused\"\n한글";
        let body = refusal_body(dialect::DIALECT_JEV, status, message);
        let value: busbar_plugin_sdk::json::Value = busbar_plugin_sdk::json::parse(&body).unwrap();
        assert_eq!(
            value,
            busbar_plugin_sdk::json::json!({"detail": {"error_type": error_type, "message": message}})
        );
    }
    let body = refusal_body(dialect::DIALECT_JEV, 422, "invalid request body");
    let value: busbar_plugin_sdk::json::Value = busbar_plugin_sdk::json::parse(&body).unwrap();
    assert_eq!(
        value,
        busbar_plugin_sdk::json::json!({"detail": [{"loc": ["body"], "msg": "invalid request body", "type": "value_error"}]})
    );
}

/// Answers the far-end reading is pinned over: strings with and without escapes in values and
/// names, `\u` escapes, nested and repeated usage, a closed root with bytes after it, and roots
/// that are no object.
const READING_ANSWERS: &[&[u8]] = &[
    b"\xEF\xBB\xBF{\"usage\":{\"units\":2}}",
    b"\xEF{\"usage\":{\"units\":2}}",
    br#"{"answers":{"blob":"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"},"usage":{"units":4}}"#,
    br#"{"answers":{"blob":"a\"b\\c\u0022d\n"},"usage":{"units":4,"input_tokens":12}}"#,
    br#"{"note":"\"usage\":{\"units\":9}","usage":{"un\u0069ts":2.5,"output_tokens":"7"}}"#,
    br#"{"usage":{"units":1},"usage":{"input_tokens":3}} {"usage":{"units":8}}"#,
    br#"{"error":null,"usage":{"units":"\\"}, "tail":"\u00e9\u00e9"}"#,
    br#"{"error":{"message":"no \"quota\""},"usage":{"units":1}}"#,
    br#"{"execution":{"states":3,"x":"\\\\\\"}}"#,
    br#"["usage",{"units":1}]"#,
    br#""a string \" root""#,
    br#"  {"a":[["deep","\\"],{"usage":{"units":5}}],"usage":{"units":6}}"#,
    br#"{"usage":{"units":123456789012345678901234567890123}}"#,
    br#"{"u\"sage":1,"usage":{"units":2}}"#,
];

/// The reading byte by byte, as [`FarEndReading::piece`] read before it skipped string insides.
fn byte_reading(dialect: u32, pieces: &[&[u8]]) -> FarEndReading {
    let mut reading = FarEndReading::for_dialect(dialect);
    for piece in pieces {
        for &b in *piece {
            reading.byte(b);
        }
    }
    reading
}

/// The skipping piece reader reaches exactly the state of the byte-by-byte one, wherever the
/// answer is cut into pieces, and `settled` answers what ending a copy's scalar did.
#[test]
fn the_skipping_piece_reader_is_the_byte_reader() {
    for dialect in [dialect::DIALECT_JEV, dialect::DIALECT_NANOJEV] {
        for answer in READING_ANSWERS {
            for cut in 0..=answer.len() {
                let (head, rest) = answer.split_at(cut);
                let mut skipping = FarEndReading::for_dialect(dialect);
                skipping.piece(head);
                assert_eq!(
                    skipping,
                    byte_reading(dialect, &[head]),
                    "{:?} cut at {cut}",
                    String::from_utf8_lossy(answer)
                );
                let mut whole = skipping.clone();
                whole.end_scalar();
                assert_eq!(skipping.settled(), (whole.error, whole.members));
                skipping.piece(rest);
                let expected = byte_reading(dialect, &[head, rest]);
                assert_eq!(skipping, expected, "{:?}", String::from_utf8_lossy(answer));
                let mut whole = skipping.clone();
                whole.end_scalar();
                assert_eq!(skipping.settled(), (whole.error, whole.members));
            }
        }
    }
}

#[test]
fn entry_resolved_once() {
    use crate::counts::{get, DIALECT_LOOKUPS};
    let lookups = get(&DIALECT_LOOKUPS);
    for (id, _, dialect, op) in dialect::ROUTES {
        assert_eq!(super::route_of(*id), Some((*dialect, *op)));
    }
    assert_eq!(
        get(&DIALECT_LOOKUPS) - lookups,
        0,
        "a request's dialect is its route's"
    );
    // The counter does count: a lookup by path moves it, once each.
    for (_, path, dialect, _) in dialect::ROUTES {
        assert_eq!(dialect_at(path), Some(*dialect));
    }
    assert_eq!(get(&DIALECT_LOOKUPS) - lookups, dialect::ROUTES.len());
    // The plane looks a dialect up by path in one place, the refusal `render` (which holds no
    // session), so no request pays for a lookup.
    let plane = include_str!("../plane.rs");
    let calls: Vec<usize> = plane
        .match_indices("dialect_at(")
        .map(|(at, _)| at)
        .collect();
    let render = plane.find("fn render(").expect("the plane's render");
    let after = render
        + plane[render..]
            .find("\nimpl Decisions {")
            .expect("the impl after render");
    assert_eq!(calls.len(), 1, "one lookup by path in the plane");
    assert!((render..after).contains(&calls[0]), "it is render's");
}

/// The plane reads the model and its location once per body and reuses them for every splice.
#[test]
fn the_plane_never_searches_a_body_it_already_read() {
    use crate::counts::{get, VALIDITY_WALKS};

    let plane = include_str!("../plane.rs");
    assert!(plane.contains("request::splice_parts("));
    assert!(plane.contains("out.up_body_parts(&parts)"));
    assert_eq!(
        plane.matches("crate::dialect::read_facts(").count(),
        2,
        "one read at request, one of a hook's rewritten body"
    );
    assert_eq!(
        plane.matches("request::read_model(").count(),
        0,
        "the plane reads facts through the IR registry"
    );
    let ir = include_str!("../ir/decision.rs");
    assert_eq!(
        ir.matches("request::read_model(").count(),
        1,
        "the IR reader obtains the model and its location in one syntax walk"
    );
    let walks = get(&VALIDITY_WALKS);
    for body in [br#"{"model":"before"}"#.as_slice(), br#"{"model":"after"}"#] {
        let facts = crate::dialect::read_facts(crate::dialect::DIALECT_OPENAI, body);
        let (named, at) = facts.model.expect("readable body").expect("named model");
        let mut scratch = Vec::new();
        for _ in 0..2 {
            let [prefix, model, suffix] =
                splice_parts(body, Some((&named, at)), Some("up"), &mut scratch).unwrap();
            assert!(core::ptr::eq(prefix, &body[..at.start]));
            assert!(core::ptr::eq(suffix, &body[at.end..]));
            assert_eq!(model, br#""up""#);
            assert_eq!(scratch, br#""up""#);
        }
    }
    assert_eq!(get(&VALIDITY_WALKS) - walks, 2);
}

#[test]
fn only_a_complete_initial_utf8_bom_precedes_measured_usage() {
    let body = br#"{"usage":{"units":7}}"#;
    for (prefix, accepted) in [
        (b"\xEF\xBB\xBF ".as_slice(), true),
        (b" \t", true),
        (b"\xEF", false),
        (b"\xBB\xBF", false),
        (b"\xEF \xBB\xBF", false),
        (b" \xEF\xBB\xBF", false),
    ] {
        let mut reading = FarEndReading::default();
        for byte in prefix.iter().chain(body) {
            reading.piece(std::slice::from_ref(byte));
        }
        if accepted {
            assert_eq!(reading.counts(Some(200)).unwrap()[0].unwrap().amount, 7);
        } else {
            assert!(reading.counts(Some(200)).is_err());
            assert_eq!(
                reading.floored(Some(200))[0].map(|units| units.source),
                Some(Source::Absent)
            );
        }
    }
}

#[test]
fn a_cut_diagnoses_only_a_measurement_already_refused() {
    let mut reading = FarEndReading::default();
    reading.piece(br#"{"usage":{"units":"bad","input_tokens":2},"other":"#);
    assert_eq!(
        reading.cut_refused(Some(200)),
        Some(crate::codec::PTR_USAGE_UNITS)
    );
    assert!(reading.cut_refused(Some(503)).is_none());

    let mut pending = FarEndReading::default();
    pending.piece(br#"{"usage":{"units":"#);
    assert!(pending.cut_refused(Some(200)).is_none());
}

#[test]
fn legacy_negative_signed_zero_is_a_reported_zero() {
    for number in ["-0", "-0.0", "-0e-12", "-0.000e+200"] {
        let body = format!(r#"{{"usage":{{"units":{number}}}}}"#);
        let mut reading = FarEndReading::default();
        reading.piece(body.as_bytes());
        let units = reading.counts(Some(200)).unwrap()[0].unwrap();
        assert_eq!((units.source, units.amount), (Source::Reported, 0));
    }
}

#[test]
fn relayed_fields_walks_caller_headers_in_one_pass() {
    use std::cell::Cell;

    #[derive(Clone)]
    struct CountingIter<'a> {
        items: &'a [(&'a [u8], &'a [u8])],
        at: usize,
        yields: &'a Cell<usize>,
    }

    impl<'a> Iterator for CountingIter<'a> {
        type Item = (&'a [u8], &'a [u8]);

        fn next(&mut self) -> Option<Self::Item> {
            let item = *self.items.get(self.at)?;
            self.at += 1;
            self.yields.set(self.yields.get() + 1);
            Some(item)
        }
    }

    let caller: [(&[u8], &[u8]); 6] = [
        (b"X-Trace", b"a"),
        (b"content-type", b"text/plain"),
        (b"Host", b"busbar.example"),
        (b"x-trace", b"b"),
        (b"Accept-Encoding", b"gzip"),
        (b"accept-language", b"en"),
    ];
    let yields = Cell::new(0);
    let kept = relayed_fields(CountingIter {
        items: &caller,
        at: 0,
        yields: &yields,
    });
    assert_eq!(
        kept.iter().collect::<Vec<_>>(),
        vec![
            (&b"x-trace"[..], &b"a"[..]),
            (&b"x-trace"[..], &b"b"[..]),
            (&b"accept-language"[..], &b"en"[..]),
        ]
    );
    assert_eq!(
        yields.get(),
        caller.len(),
        "relayed_fields must visit each caller header once without re-walking retained headers"
    );
}

#[test]
fn unique_names_handles_inline_and_spilled_escaped_duplicates() {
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
        assert!(unique_names(make_obj(&keys).as_bytes()), "count={count}");
    }

    let mut dup_inline: Vec<String> = (0..15).map(|i| format!("k{i:02}")).collect();
    dup_inline.push(r"\u006b00".to_string());
    assert!(!unique_names(make_obj(&dup_inline).as_bytes()));

    let mut dup_spilled: Vec<String> = (0..18).map(|i| format!("k{i:02}")).collect();
    dup_spilled.push(r"\u006b00".to_string());
    assert!(!unique_names(make_obj(&dup_spilled).as_bytes()));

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
    assert!(!unique_names(make_obj(&escaped_first).as_bytes()));
}

#[test]
fn multipart_form_handles_inline_and_spilled_part_names() {
    let ct: &[u8] = b"multipart/form-data; boundary=b0";
    let build = |names: &[String]| -> Vec<u8> {
        let mut body = Vec::new();
        for name in names {
            body.extend_from_slice(b"--b0\r\nContent-Disposition: form-data; name=\"");
            body.extend_from_slice(name.as_bytes());
            body.extend_from_slice(b"\"\r\n\r\n{}\r\n");
        }
        body.extend_from_slice(b"--b0--\r\n");
        body
    };

    for total in [16usize, 17, 20] {
        let mut names = vec!["request".to_string()];
        names.extend((1..total).map(|i| format!("img{i:02}")));
        let body = build(&names);
        let parsed = dialect::read_form(dialect::DIALECT_JEV, [ct].into_iter(), &body)
            .expect("unique parts")
            .expect("is multipart");
        assert!(parsed.1, "total={total} has attachments");
    }

    let mut dup_names = vec!["request".to_string()];
    dup_names.extend((1..18).map(|i| format!("img{i:02}")));
    dup_names.push("img01".to_string());
    let dup_body = build(&dup_names);
    assert!(dialect::read_form(dialect::DIALECT_JEV, [ct].into_iter(), &dup_body).is_err());
}

#[test]
fn escaped_model_key_and_span_are_read_for_bounded_and_unbounded_dialects() {
    let body = br#"{"input":"hi","mo\u0064el":"alias-1","questions":[]}"#;
    for ingress in [
        dialect::DIALECT_JEV,
        dialect::DIALECT_NANOJEV,
        dialect::DIALECT_GEMINI,
        dialect::DIALECT_OPENAI,
    ] {
        let facts = dialect::read_facts(ingress, body);
        let (named, at) = facts
            .model
            .expect("valid JSON")
            .expect("escaped model found");
        assert_eq!(named, ModelRead::Text("alias-1".to_string()));
        assert_eq!(&body[at.start..at.end], br#""alias-1""#);
    }
}

/// A hook's rewrite of a deeply nested document compares and re-spells it in a fixed number of
/// walks: a nested value is not walked again for every level it sits under.
#[test]
fn a_rewrite_walks_a_nested_document_a_fixed_number_of_times() {
    use crate::counts::{get, WALKED_BYTES};
    let levels = 50;
    let leaf = "0,".repeat(4096);
    let nested = |last: u8| {
        format!(
            r#"{{"model":"m","state":{}[{leaf}{last}]{}}}"#,
            r#"{"a":["#.repeat(levels),
            "]}".repeat(levels)
        )
    };
    let (body, wanted) = (nested(0), nested(1));
    let rewrite = format!(r#"{{"messages":[{{"role":"user","content":{wanted}}}]}}"#);
    let before = get(&WALKED_BYTES);
    let applied = rewritten(body.as_bytes(), rewrite.as_bytes(), "m");
    let walked = get(&WALKED_BYTES) - before;
    assert_eq!(applied, Ok(Some(wanted.into_bytes())));
    // One walk per level is over 100 of them for each of the comparison's sides and the spelling.
    let sent = body.len() + rewrite.len();
    assert!(walked < 16 * sent, "{walked} bytes walked for {sent}");
}
