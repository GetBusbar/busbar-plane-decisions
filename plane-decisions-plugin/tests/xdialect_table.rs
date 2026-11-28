// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE GUARD OF THE DECISIONS PAIR TABLE (card XD-3; DESIGN-REFINE 24.1.2, 24.2 G6 and G7). OUR OWN
//! TEST, never called conformance. The table (`tests/vendor_spec/xdialect/`) is run on the real
//! binary by the engine's `e2e_xdialect_decisions`; this guard keeps it whole in the plane's own CI:
//!
//! 1. it reads (every pinned document verified by its digest, every case a cell names);
//! 2. every caller route the plane declares, against every dialect it declares, has a row, and no
//!    row names a caller or a dialect the plane does not have: a dialect a DD-* card adds fails here
//!    until each new pair is decided, served or refused;
//! 3. every row's caller spelling is the caller's documented request, every served row's scripted
//!    far-end answer matches its documented HTTP status, and every refused row emits the caller's
//!    documented error shape;
//! 4. every transcribed document (`xdialect/*.schema.json`) is a shape the table reads, and every
//!    line it says it rests on is in the pinned source it names;
//! 5. the plane agrees with the table: each row driven through the safe test host is declined at
//!    the attempt exactly when the row says refused (a refused pair dials nothing); a row core
//!    refuses 404 before any attempt (no destination) is core's refusal rendered in the caller's
//!    error document.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use busbar_plugin_sdk::json::{JsonContainerTrait, JsonValueMutTrait, JsonValueTrait, Value};
use busbar_plugin_sdk::{
    fail::refused::R_NOT_FOUND,
    plane as p,
    records::{Reply, Writer},
    types::{Bytes, Pair, Str},
};
use busbar_plugin_test::spec::{self, Cell, Expect, MessageKind, Mode, Refusal, Table};
use busbar_plugin_test::suites::{harness::Harness, PlaneIn};
use busbar_plugin_test::{FakeNeeds, PlaneOut, TargetIn};

/// The plane's caller routes, as the table names them: the caller, its route id and path
/// (`dialect::ROUTES`), and the table's operation. A route the plane adds fails
/// [`declared_routes_match_table_callers_and_model_listings`] until it is a caller here and in the
/// table.
const CALLERS: &[(&str, u32, &str, &str)] = &[
    ("jev", 1, "/v1/systemone", "decide"),
    ("nanojev", 2, "/api/evaluate", "decide"),
    ("classify", 3, "/busbar/decisions/v1/classify", "classify"),
    ("openai-decisions", 4, "/v1/decisions", "decide"),
];

/// The ABI method mask bits for this plane's GET and POST routes.
const METHOD_GET: u32 = 1;
const METHOD_POST: u32 = 1 << 2;

const MODEL_LISTINGS: &[(u32, &str)] = &[(5, "/busbar/decisions/v1/models"), (6, "/v1/models")];

const TYPESAFE_OPENAPI: &[u8] = include_bytes!("vendor_spec/typesafe-openapi.json");
const NANOJEV_SCHEMA: &[u8] = include_bytes!("vendor_spec/xdialect/nanojev.schema.json");
const OPENAI_SCHEMA: &[u8] = include_bytes!("vendor_spec/xdialect/openai-decisions.schema.json");
const GEMINI_SCHEMA: &[u8] = include_bytes!("vendor_spec/xdialect/google-decisions.schema.json");

/// The upstream model deploy.yaml maps each dialect's member to (the attempt's `Target.member`).
fn member_model(dialect: &str) -> String {
    if dialect == "gemini-decisions" {
        "gemini-decision-1".to_owned()
    } else {
        format!("m-{dialect}")
    }
}

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vendor_spec/xdialect")
}

fn table() -> Table {
    Table::load(&dir()).unwrap_or_else(|why| panic!("the decisions table is refused:\n{why}"))
}

fn host() -> Harness {
    Harness::admit(&busbar_plane_decisions::PLUGIN, FakeNeeds::new()).expect("the plane admits")
}

/// The declared dialects and the route ids, method masks and paths core reads from D_ROUTE.
fn declared() -> (BTreeSet<Box<str>>, BTreeSet<(u32, u32, Box<str>)>) {
    let harness = host();
    let described = harness
        .registry()
        .described(harness.identity())
        .expect("the admitted image has a describe");
    let plane = described
        .plane_describe()
        .expect("the plane describe decodes");
    let routes = plane
        .routes
        .into_iter()
        .map(|route| (route.route, route.methods, route.pattern))
        .collect();
    (plane.protocols.into_iter().collect(), routes)
}

/// A spelling with the cell's dialects written in for `{upstream}` and `{caller}`.
fn expanded(value: &Value, caller: &str, upstream: &str) -> Value {
    let text = busbar_plugin_sdk::json::to_string(value).expect("a spelling serializes");
    let text = text
        .replace("{upstream}", upstream)
        .replace("{caller}", caller);
    busbar_plugin_sdk::json::parse_str(&text).expect("an expanded spelling is JSON")
}

/// The value at a JSON pointer of member names (`/error/message`), as the cases spell one.
fn at<'v>(value: &'v Value, pointer: &str) -> Option<&'v Value> {
    pointer
        .split('/')
        .skip(1)
        .try_fold(value, |value, name| value.get(name))
}

#[test]
fn the_table_reads_and_every_pinned_document_is_verified() {
    let table = table();
    assert!(!table.cells.is_empty(), "the table has rows");
    assert!(
        table.shapes.documents() >= 5,
        "TypeSafe's OpenAPI and the four transcriptions are verified"
    );
}

#[test]
fn declared_routes_match_table_callers_and_model_listings() {
    let (_, routes) = declared();
    let expected = CALLERS
        .iter()
        .map(|&(_, id, path, _)| (id, METHOD_POST, Box::from(path)))
        .chain(
            MODEL_LISTINGS
                .iter()
                .map(|&(id, path)| (id, METHOD_GET, Box::from(path))),
        )
        .collect::<BTreeSet<(u32, u32, Box<str>)>>();
    assert_eq!(
        routes, expected,
        "the declared route ids, method masks and paths match the POST callers and GET listings"
    );
}

#[test]
fn every_caller_has_a_row_for_every_declared_dialect() {
    let (dialects, _) = declared();
    let table = table();
    let mut missing = Vec::new();
    for (caller, _, _, op) in CALLERS {
        for dialect in &dialects {
            if !table
                .cells
                .iter()
                .any(|c| c.caller == *caller && c.upstream == dialect.as_ref() && c.op == *op)
            {
                missing.push(format!("{caller}->{dialect} {op}"));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "pairs with no row (decide each, served or refused): {missing:?}"
    );
    for cell in &table.cells {
        assert!(
            CALLERS
                .iter()
                .any(|(c, _, _, op)| *c == cell.caller && *op == cell.op),
            "cells.tsv:{}: `{} {}` is no caller route of the plane",
            cell.line,
            cell.caller,
            cell.op
        );
        assert!(
            dialects.contains(cell.upstream.as_str()),
            "cells.tsv:{}: `{}` is no dialect the plane declares ({dialects:?})",
            cell.line,
            cell.upstream
        );
        // The plane streams no answer: every row is a whole one.
        assert_eq!(cell.mode, Mode::Whole, "cells.tsv:{}", cell.line);
    }
}

fn caller_route<'a>(caller: &str, op: &str, whole: &'a Value) -> Result<(u32, &'a str), String> {
    let &(_, route, expected, _) = CALLERS
        .iter()
        .find(|(c, _, _, operation)| *c == caller && *operation == op)
        .ok_or_else(|| format!("{caller} {op} is no caller route"))?;
    let path = whole
        .get("path")
        .and_then(JsonValueTrait::as_str)
        .ok_or_else(|| "the caller spells no whole request path".to_owned())?;
    if path != expected {
        return Err(format!("expected caller path {expected:?}, got {path:?}"));
    }
    Ok((route, path))
}

fn check_caller_request(
    table: &Table,
    caller: &str,
    op: &str,
    whole: &Value,
) -> Result<(), String> {
    caller_route(caller, op, whole)?;
    let body = whole
        .get("body")
        .ok_or_else(|| "the caller spells no whole body".to_owned())?;
    table.shapes.check(caller, op, MessageKind::Request, body)?;
    if caller == "nanojev" && body.get("model").is_some() {
        // The Busbar shape validates the routing model. The remaining body is a NanoJev request.
        let mut native = body.clone();
        native
            .as_object_mut()
            .expect("a request with a routing model is an object")
            .remove(&"model");
        let shape = spec::schema("nanojev.schema.json", NANOJEV_SCHEMA, "#/$defs/Request")
            .map_err(|why| why.to_string())?;
        shape
            .check(&native)
            .map_err(|why| format!("NanoJev request without the routing model: {why}"))?;
    }
    if caller == "jev" {
        // The OpenAPI request-body schema does not enforce the header required by POST /v1/systemone.
        let has_box = body["questions"]
            .as_object()
            .expect("the Jev request schema requires a question map")
            .iter()
            .any(|(_, question)| {
                question.get("type").and_then(|kind| kind.as_str()) == Some("box")
            });
        let has_opt_in = whole
            .get("headers")
            .and_then(|headers| headers.as_object())
            .is_some_and(|headers| {
                headers.iter().any(|(name, value)| {
                    name.eq_ignore_ascii_case("TypeSafe-Danger-Zone-Images")
                        && value.as_str() == Some("true")
                })
            });
        if (body.get("assets").is_some() || has_box) && !has_opt_in {
            return Err(
                "Jev assets and box questions require TypeSafe-Danger-Zone-Images: true".into(),
            );
        }
    }
    if caller == "classify" {
        let last = body["messages"]
            .as_array()
            .and_then(|messages| messages.last())
            .expect("the classify request schema requires a nonempty message array");
        if last["role"].as_str() != Some("user") || last["text"].as_str().is_none_or(str::is_empty)
        {
            return Err("the classify window must end in a nonempty user message".to_owned());
        }
        let mut labels = BTreeSet::new();
        for tier in body["tiers"]
            .as_array()
            .expect("the classify request schema requires a tier array")
            .iter()
        {
            let label = tier["label"]
                .as_str()
                .expect("the classify request schema requires a string label");
            if !labels.insert(label) {
                return Err(format!("duplicate classify tier label {label:?}"));
            }
        }
    }
    if caller == "openai-decisions" {
        for (index, question) in body["questions"]
            .as_array()
            .expect("the OpenAI request schema requires a question array")
            .iter()
            .enumerate()
        {
            if question["type"].as_str() != Some("choice") {
                continue;
            }
            let mut values = BTreeSet::new();
            for choice in question["choices"]
                .as_array()
                .expect("the OpenAI choice schema requires a choice array")
                .iter()
            {
                let value = &choice["value"];
                // The schema allows strings and booleans. Keep their types in the key.
                if !values.insert((value.as_str(), value.as_bool())) {
                    return Err(format!(
                        "duplicate OpenAI choice value {value:?} in questions[{index}]"
                    ));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn jev_image_requests_require_the_documented_opt_in() {
    let table = table();
    let caller = expanded(&table.cases["jev-image"].caller["jev"], "jev", "jev");
    let whole = &caller["whole"];
    check_caller_request(&table, "jev", "decide", whole).expect("the pinned fixture conforms");

    let mut missing_header = whole.clone();
    missing_header
        .as_object_mut()
        .expect("the fixture spells a whole request")
        .remove(&"headers")
        .expect("the fixture contains the opt-in header");
    let error = check_caller_request(&table, "jev", "decide", &missing_header)
        .expect_err("the image request requires the opt-in");
    assert!(error.contains("TypeSafe-Danger-Zone-Images"), "{error}");
}

#[test]
fn caller_path_must_match_the_declared_route() {
    let table = table();
    let mut whole = table.cases["classify-jev"].caller["classify"]["whole"].clone();
    whole["path"] = busbar_plugin_sdk::json::json!("/busbar/decisions/v1/classiffy");
    let error = check_caller_request(&table, "classify", "classify", &whole)
        .expect_err("a misspelled caller path must fail the guard");
    assert!(error.contains("expected caller path"), "{error}");
}

#[test]
fn classify_windows_end_in_a_nonempty_user_message() {
    let table = table();
    let mut whole = table.cases["classify-jev"].caller["classify"]["whole"].clone();
    whole["body"]["messages"] = busbar_plugin_sdk::json::json!([
        {"role": "assistant", "text": ""},
        {"role": "user", "text": "Continue"}
    ]);
    check_caller_request(&table, "classify", "classify", &whole)
        .expect("an empty assistant turn can precede a nonempty user turn");

    for last in [
        busbar_plugin_sdk::json::json!({"role": "assistant", "text": "See above"}),
        busbar_plugin_sdk::json::json!({"role": "user", "text": ""}),
    ] {
        whole["body"]["messages"][1] = last;
        let error = check_caller_request(&table, "classify", "classify", &whole)
            .expect_err("an invalid final turn must fail the guard");
        assert!(
            error.contains("must end in a nonempty user message"),
            "{error}"
        );
    }
}

#[test]
fn classify_request_tier_labels_are_distinct() {
    let table = table();
    let whole = &table.cases["classify-jev"].caller["classify"]["whole"];
    check_caller_request(&table, "classify", "classify", whole)
        .expect("the pinned fixture conforms");

    let mut duplicate = whole.clone();
    duplicate["body"]["tiers"][1]["label"] = whole["body"]["tiers"][0]["label"].clone();
    let error = check_caller_request(&table, "classify", "classify", &duplicate)
        .expect_err("the same label is invalid even when the descriptions differ");
    assert!(error.contains("duplicate classify tier label"), "{error}");
}

#[test]
fn openai_question_instruction_arrays_require_documented_content_parts() {
    let table = table();
    for case in ["openai-predicate", "openai-choice", "openai-score"] {
        let caller = expanded(
            &table.cases[case].caller["openai-decisions"],
            "openai-decisions",
            "openai-decisions",
        );
        let mut whole = caller["whole"].clone();
        whole["body"]["questions"][0]["instructions"] = busbar_plugin_sdk::json::json!([
            {"type": "input_text", "text": "Read this"},
            {"type": "input_image", "image_url": "https://example.com/image.png", "detail": "original"},
            {"type": "input_json", "data": [{"example": true}]}
        ]);
        check_caller_request(&table, "openai-decisions", "decide", &whole)
            .expect("all three documented parts conform");

        for invalid in [
            Value::new_null(),
            busbar_plugin_sdk::json::json!({"type": "input_text"}),
            busbar_plugin_sdk::json::json!({"type": "input_text", "text": "Read this", "prompt_cache_breakpoint": {"mode": "explicit"}}),
            busbar_plugin_sdk::json::json!({"type": "input_image", "image_url": "https://example.com/image.png", "file_id": "file-123"}),
            busbar_plugin_sdk::json::json!({"type": "input_json", "data": ["invalid"]}),
        ] {
            whole["body"]["questions"][0]["instructions"] =
                busbar_plugin_sdk::json::json!([invalid]);
            assert!(
                check_caller_request(&table, "openai-decisions", "decide", &whole).is_err(),
                "{case} accepted invalid instructions: {whole:?}"
            );
        }
    }
}

#[test]
fn openai_message_json_parts_require_objects() {
    let table = table();
    let mut whole = table.cases["openai-image"].caller["openai-decisions"]["whole"].clone();
    whole["body"]["input"] = busbar_plugin_sdk::json::json!([{
        "type": "message",
        "role": "user",
        "content": [
            {"type": "input_text", "text": "Read this", "prompt_cache_breakpoint": {"mode": "explicit"}},
            {"type": "input_json", "data": {"nested": [true, null]}}
        ]
    }]);
    check_caller_request(&table, "openai-decisions", "decide", &whole)
        .expect("a JSON object and a text part with a cache breakpoint conform");

    for valid in [
        busbar_plugin_sdk::json::json!([{"nested": false}, {"nested": null}]),
        busbar_plugin_sdk::json::json!([]),
    ] {
        whole["body"]["input"][0]["content"][1]["data"] = valid;
        check_caller_request(&table, "openai-decisions", "decide", &whole)
            .expect("an array of objects conforms");
    }
    for invalid in [
        busbar_plugin_sdk::json::json!("plain text"),
        busbar_plugin_sdk::json::json!([123]),
        busbar_plugin_sdk::json::json!([{}, false]),
    ] {
        whole["body"]["input"][0]["content"][1]["data"] = invalid;
        assert!(
            check_caller_request(&table, "openai-decisions", "decide", &whole).is_err(),
            "the message accepted invalid JSON data: {whole:?}"
        );
    }
}

#[test]
fn openai_message_parts_match_their_role() {
    let table = table();
    let mut whole = table.cases["openai-image"].caller["openai-decisions"]["whole"].clone();
    let input_text = busbar_plugin_sdk::json::json!({"type": "input_text", "text": "Read this"});
    let input_json =
        busbar_plugin_sdk::json::json!({"type": "input_json", "data": {"nested": true}});
    let output_text = busbar_plugin_sdk::json::json!({"type": "output_text", "text": "I read it"});
    whole["body"]["input"] = busbar_plugin_sdk::json::json!([
        {"role": "developer", "content": [input_text.clone()]},
        {"role": "system", "type": "message", "content": [input_text.clone()]},
        {"role": "user", "content": [input_json.clone()]},
        {"role": "assistant", "type": "message", "content": [
            output_text.clone(), {"type": "refusal", "refusal": "I cannot share it"}
        ]}
    ]);
    check_caller_request(&table, "openai-decisions", "decide", &whole)
        .expect("each message uses content parts documented for its role");

    for (role, part) in [
        ("developer", input_json.clone()),
        ("system", input_json.clone()),
        ("assistant", input_json),
        ("assistant", input_text),
        ("user", output_text),
    ] {
        whole["body"]["input"] =
            busbar_plugin_sdk::json::json!([{"role": role, "content": [part]}]);
        assert!(
            check_caller_request(&table, "openai-decisions", "decide", &whole).is_err(),
            "{role} accepted a part for another role: {whole:?}"
        );
    }
}

#[test]
fn openai_choices_require_distinct_typed_values() {
    let table = table();
    let mut whole = table.cases["openai-choice"].caller["openai-decisions"]["whole"].clone();
    whole["body"]["questions"][0]["choices"] = busbar_plugin_sdk::json::json!([
        {"value": "true", "description": "Spelled true"},
        {"value": true, "description": "Boolean true"},
        {"value": "false", "description": "Spelled false"},
        {"value": false, "description": "Boolean false"}
    ]);
    check_caller_request(&table, "openai-decisions", "decide", &whole)
        .expect("strings and booleans with the same spelling are distinct");

    for duplicate in [
        busbar_plugin_sdk::json::json!("true"),
        busbar_plugin_sdk::json::json!(true),
    ] {
        whole["body"]["questions"][0]["choices"][3]["value"] = duplicate;
        let error = check_caller_request(&table, "openai-decisions", "decide", &whole)
            .expect_err("the same typed value is invalid even when descriptions differ");
        assert!(error.contains("duplicate OpenAI choice value"), "{error}");
    }
}

#[test]
fn gemini_image_requests_require_an_image_source() {
    let table = table();
    let body = busbar_plugin_sdk::json::json!({
        "model": "gemini-decision-1",
        "input": {"type": "image", "mime_type": "image/png"},
        "questions": {"q000": {"type": "noul", "instructions": "Does the image show damage?"}}
    });
    let check = |body: &Value| {
        table
            .shapes
            .check("gemini-decisions", "decide", MessageKind::Request, body)
    };
    assert!(
        check(&body).is_err(),
        "an image with only a MIME type has no source"
    );
    for (member, source) in [("data", "AA=="), ("uri", "https://example.com/image.png")] {
        let mut with_source = body.clone();
        with_source["input"]
            .as_object_mut()
            .expect("the input is an image object")
            .insert(member, Value::from(source));
        check(&with_source).unwrap_or_else(|error| panic!("an image with {member}: {error}"));
    }
}

#[test]
fn nanojev_routed_requests_preserve_the_vendor_request_shape() {
    let table = table();
    let caller = expanded(
        &table.cases["nanojev-routed"].caller["nanojev"],
        "nanojev",
        "jev",
    );
    let whole = &caller["whole"];
    check_caller_request(&table, "nanojev", "decide", whole)
        .expect("the pinned routed fixture conforms");

    for (member, invalid) in [
        ("id", Value::from(" ")),
        ("state", Value::new_null()),
        ("questions", busbar_plugin_sdk::json::json!({})),
        (
            "questions",
            busbar_plugin_sdk::json::json!({"billing": {"type": "choice", "instructions": "Choose a label"}}),
        ),
    ] {
        let mut invalid_request = whole.clone();
        invalid_request["body"]["states"][0][member] = invalid;
        assert!(
            check_caller_request(&table, "nanojev", "decide", &invalid_request).is_err(),
            "the routed request accepted an invalid state {member}: {invalid_request:?}"
        );
    }
}

fn jev_answer_schema(op: &str, status: u16) -> Result<String, String> {
    static OPENAPI: LazyLock<Value> = LazyLock::new(|| {
        busbar_plugin_sdk::json::parse(TYPESAFE_OPENAPI)
            .expect("TypeSafe's OpenAPI document is JSON")
    });
    static SHAPE_ROWS: LazyLock<Vec<spec::ShapeRow>> = LazyLock::new(|| {
        spec::shape_rows(include_str!("vendor_spec/xdialect/shapes.tsv"))
            .expect("shapes.tsv parses")
    });

    let status_key = status.to_string();
    let component = OPENAPI
        .pointer([
            "paths",
            "/v1/systemone",
            "post",
            "responses",
            status_key.as_str(),
            "content",
            "application/json",
            "schema",
            "$ref",
        ])
        .and_then(|value| value.as_str())
        .ok_or_else(|| format!("Jev /v1/systemone has no schema reference for HTTP {status}"))?;

    // A success body can satisfy the permissive 422 schema, so require its component for this op.
    let registered = SHAPE_ROWS.iter().any(|row| {
        row.protocol == "jev"
            && row.op == op
            && row.kind == MessageKind::Answer
            && row.document == "typesafe-openapi.json"
            && row.reader == "schema"
            && (row.pointer == component
                || component.strip_prefix('#') == Some(row.pointer.as_str()))
    });
    if !registered {
        return Err(format!(
            "Jev {op} has no registered answer for HTTP {status} ({component})"
        ));
    }
    Ok(format!(
        "#/paths/~1v1~1systemone/post/responses/{status}/content/application~1json/schema"
    ))
}

/// Scripted answers match both the operation's registered answer shapes and the provider's
/// schema for the scripted HTTP status.
fn check_scripted_answer(
    table: &Table,
    upstream: &str,
    op: &str,
    answer: &Value,
) -> Result<(), String> {
    let null = Value::new_null();
    let body = answer.get("body").unwrap_or(&null);
    table
        .shapes
        .check(upstream, op, MessageKind::Answer, body)?;
    // The pair-table runner defaults a missing or unreadable status to 200.
    let status = answer
        .get("status")
        .and_then(|value| value.as_u64())
        .and_then(|status| u16::try_from(status).ok())
        .unwrap_or(200);
    let success = (200..300).contains(&status);
    let jev_pointer;
    let (name, document, pointer) = match upstream {
        "jev" => {
            jev_pointer = jev_answer_schema(op, status)?;
            (
                "typesafe-openapi.json",
                TYPESAFE_OPENAPI,
                jev_pointer.as_str(),
            )
        }
        "nanojev" => {
            // nanojev-serve_decisions.txt, Handler.do_POST on /api/evaluate.
            let pointer = match status {
                200 => "#/$defs/Answer",
                400 | 500 => "#/$defs/Error",
                _ => {
                    return Err(format!(
                        "NanoJev /api/evaluate does not return HTTP {status}"
                    ))
                }
            };
            ("nanojev.schema.json", NANOJEV_SCHEMA, pointer)
        }
        "openai-decisions" => (
            "openai-decisions.schema.json",
            OPENAI_SCHEMA,
            if success {
                "#/$defs/Decision"
            } else {
                "#/$defs/ErrorResponse"
            },
        ),
        "gemini-decisions" => (
            "google-decisions.schema.json",
            GEMINI_SCHEMA,
            if success {
                "#/$defs/Answer"
            } else {
                "#/$defs/Error"
            },
        ),
        _ => return Ok(()),
    };
    let shape = spec::schema(name, document, pointer).map_err(|why| why.to_string())?;
    shape
        .check(body)
        .map_err(|why| format!("{upstream} HTTP {status}: {why}"))
}

#[test]
fn jev_scripted_answers_match_the_schema_for_their_status() {
    let table = table();
    for case in ["jev-predicate", "jev-error"] {
        let answer = &table.cases[case].upstream["jev"]["whole"]["answer"];
        check_scripted_answer(&table, "jev", "decide", answer)
            .expect("the pinned fixture conforms");
    }

    let validation_body =
        r#"{"detail":[{"loc":["body","state"],"msg":"Field required","type":"missing"}]}"#;
    for (status, conforms) in [(422, true), (200, false), (400, false)] {
        let answer = busbar_plugin_sdk::json::parse_str(&format!(
            r#"{{"status":{status},"body":{validation_body}}}"#
        ))
        .expect("the test response is JSON");
        let result = check_scripted_answer(&table, "jev", "decide", &answer);
        assert_eq!(result.is_ok(), conforms, "Jev HTTP {status}: {result:?}");
    }

    // The pinned OpenAPI leaves `detail` optional for a 422 response.
    let without_detail = busbar_plugin_sdk::json::json!({"status": 422, "body": {}});
    check_scripted_answer(&table, "jev", "decide", &without_detail)
        .expect("Jev's published 422 schema allows an empty object");
}

#[test]
fn nanojev_scripted_answers_match_the_schema_for_their_status() {
    let table = table();
    for (case, op, success) in [
        ("nanojev-predicate", "decide", true),
        ("nanojev-error", "decide", false),
        ("classify-nanojev", "classify", true),
    ] {
        let answer = &table.cases[case].upstream["nanojev"]["whole"]["answer"];
        check_scripted_answer(&table, "nanojev", op, answer).expect("the pinned fixture conforms");
        for (status, conforms) in [
            (200_u64, success),
            (400, !success),
            (500, !success),
            (404, false),
        ] {
            let mut answer = answer.clone();
            answer["status"] = Value::from(status);
            let result = check_scripted_answer(&table, "nanojev", op, &answer);
            assert_eq!(
                result.is_ok(),
                conforms,
                "{case} at NanoJev HTTP {status}: {result:?}"
            );
        }
    }
}

#[test]
fn nanojev_execution_requires_a_question_count() {
    let table = table();
    let answer = &table.cases["nanojev-predicate"].upstream["nanojev"]["whole"]["answer"];
    check_scripted_answer(&table, "nanojev", "decide", answer)
        .expect("the pinned fixture conforms");

    let mut invalid_count = answer.clone();
    invalid_count["body"]["execution"]["questions"] = Value::from("1");
    assert!(
        check_scripted_answer(&table, "nanojev", "decide", &invalid_count).is_err(),
        "NanoJev accepted a string as the execution question count"
    );
    let mut missing_count = answer.clone();
    missing_count["body"]["execution"]
        .as_object_mut()
        .expect("the execution metadata is an object")
        .remove(&"questions")
        .expect("the fixture contains the question count");
    assert!(
        check_scripted_answer(&table, "nanojev", "decide", &missing_count).is_err(),
        "NanoJev accepted an answer without the execution question count"
    );
}

#[test]
fn nanojev_state_answers_require_variant_members_and_value_types() {
    let table = table();
    for (case, question, required, wrong_value) in [
        (
            "nanojev-predicate",
            "billing",
            &["p_true"][..],
            Value::from("true"),
        ),
        ("nanojev-choice", "tone", &["choice"][..], Value::from(true)),
        (
            "nanojev-score",
            "urgency",
            &["score", "level"][..],
            Value::from("0.7"),
        ),
    ] {
        let answer = &table.cases[case].upstream["nanojev"]["whole"]["answer"];
        check_scripted_answer(&table, "nanojev", "decide", answer)
            .expect("the pinned fixture conforms");
        for &member in required {
            let mut missing = answer.clone();
            missing["body"]["states"][0]["answers"][question]
                .as_object_mut()
                .expect("the state answer is an object")
                .remove(&member)
                .expect("the fixture contains the variant member");
            assert!(
                check_scripted_answer(&table, "nanojev", "decide", &missing).is_err(),
                "{case} accepted without {member}"
            );
        }

        let mut invalid = answer.clone();
        invalid["body"]["states"][0]["answers"][question]["value"] = wrong_value;
        assert!(
            check_scripted_answer(&table, "nanojev", "decide", &invalid).is_err(),
            "{case} accepted with the wrong value type"
        );
    }

    let mut mixed = table.cases["nanojev-predicate"].upstream["nanojev"]["whole"]["answer"].clone();
    mixed["body"]["states"][0]["answers"]["billing"]
        .as_object_mut()
        .expect("the state answer is an object")
        .insert("choice", Value::from("calm"));
    assert!(
        check_scripted_answer(&table, "nanojev", "decide", &mixed).is_err(),
        "NanoJev accepted a boolean answer with a choice field"
    );
}

#[test]
fn openai_and_gemini_scripted_answers_match_the_schema_for_their_status() {
    let table = table();
    for (upstream, op, success_case) in [
        ("openai-decisions", "decide", "openai-predicate"),
        ("gemini-decisions", "decide", "openai-predicate"),
        ("gemini-decisions", "classify", "classify-gemini"),
    ] {
        for (case, success) in [(success_case, true), ("openai-error", false)] {
            let answer = &table.cases[case].upstream[upstream]["whole"]["answer"];
            check_scripted_answer(&table, upstream, op, answer)
                .expect("the pinned fixture conforms");
            for (status, conforms) in [(201_u64, success), (500, !success)] {
                let mut answer = answer.clone();
                answer["status"] = Value::from(status);
                let result = check_scripted_answer(&table, upstream, op, &answer);
                assert_eq!(
                    result.is_ok(),
                    conforms,
                    "{case} on {upstream} {op} at HTTP {status}: {result:?}"
                );
            }
        }
    }
}

#[test]
fn classification_scripts_require_a_registered_answer_shape() {
    let table = table();
    for (upstream, case) in [
        ("jev", "jev-error"),
        ("nanojev", "nanojev-error"),
        ("openai-decisions", "openai-error"),
    ] {
        let answer = &table.cases[case].upstream[upstream]["whole"]["answer"];
        check_scripted_answer(&table, upstream, "decide", answer)
            .expect("the vendor error is a valid scripted decide answer");
        assert!(
            check_scripted_answer(&table, upstream, "classify", answer).is_err(),
            "{upstream}: the classify operation registers only a success answer"
        );
    }

    let answer = &table.cases["classify-jev"].upstream["jev"]["whole"]["answer"];
    check_scripted_answer(&table, "jev", "classify", answer)
        .expect("the Jev classify success fixture conforms");
    let mut wrong_status = answer.clone();
    wrong_status["status"] = Value::from(422_u64);
    assert!(
        check_scripted_answer(&table, "jev", "classify", &wrong_status).is_err(),
        "Jev classify accepted a success body at an unregistered 422 status"
    );
}

#[test]
fn openai_refusal_shape_requires_code_and_param() {
    let table = table();
    let body = busbar_plugin_sdk::json::json!({
        "error": {
            "type": "invalid_request_error",
            "message": "an OpenAI Decisions request has no published mapping to a legacy Decisions dialect",
            "code": "decision_request_refused",
            "param": null
        }
    });
    table
        .shapes
        .check("openai-decisions", "decide", MessageKind::Error, &body)
        .expect("the OpenAI refusal conforms");
    for member in ["code", "param"] {
        let mut missing = body.clone();
        missing["error"]
            .as_object_mut()
            .expect("the error body is an object")
            .remove(&member)
            .expect("the control contains the required member");
        assert!(
            table
                .shapes
                .check("openai-decisions", "decide", MessageKind::Error, &missing)
                .is_err(),
            "OpenAI refusal accepted without {member}"
        );
    }
}

#[test]
fn every_spelling_is_its_dialects_documented_message() {
    let table = table();
    let mut faults = Vec::new();
    for cell in &table.cells {
        let case = &table.cases[&cell.case];
        let at = format!(
            "cells.tsv:{} ({}, case {})",
            cell.line,
            cell.label(),
            case.id
        );
        let caller = expanded(&case.caller[&cell.caller], &cell.caller, &cell.upstream);
        if let Err(why) = check_caller_request(&table, &cell.caller, &cell.op, &caller["whole"]) {
            faults.push(format!("{at}: the caller's request: {why}"));
        }
        match &cell.expect {
            Expect::Served => {
                let upstream = &case.upstream[&cell.upstream];
                match upstream.get("whole").and_then(|w| w.get("answer")) {
                    Some(answer) => {
                        if let Err(why) =
                            check_scripted_answer(&table, &cell.upstream, &cell.op, answer)
                        {
                            faults.push(format!("{at}: the scripted far-end answer: {why}"));
                        }
                    }
                    None => faults.push(format!("{at}: a served row scripts no far-end answer")),
                }
            }
            Expect::Refused(_) => {
                if !table.shapes.has(&cell.caller, &cell.op, MessageKind::Error) {
                    faults.push(format!(
                        "{at}: no error shape for {} {}",
                        cell.caller, cell.op
                    ));
                }
                if caller.get("error").is_none() {
                    faults.push(format!(
                        "{at}: the case states where {}'s error holds its kind and words",
                        cell.caller
                    ));
                }
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
fn every_transcription_is_read_and_rests_on_pinned_lines() {
    let dir = dir();
    let root = spec::plane_root(&dir).expect("the plane repository holds the table");
    let shapes = std::fs::read_to_string(dir.join("shapes.tsv")).expect("shapes.tsv");
    let mut faults = Vec::new();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("the table's directory")
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".schema.json"))
        })
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "the table transcribes its prose documents"
    );
    for file in files {
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if !shapes.contains(&format!("xdialect/{name}")) {
            faults.push(format!("{name} is no document shapes.tsv reads"));
        }
        let document: Value =
            busbar_plugin_sdk::json::parse(&std::fs::read(&file).expect("the transcription"))
                .expect("a transcription is JSON");
        let rests = document
            .get("x-rests-on")
            .and_then(|r| r.as_array())
            .map(|r| r.iter().cloned().collect::<Vec<Value>>())
            .unwrap_or_default();
        if rests.is_empty() {
            faults.push(format!("{name} names no pinned line it rests on"));
        }
        for rest in rests {
            let (Some(source), Some(says)) = (
                rest.get("document").and_then(|d| d.as_str()),
                rest.get("says").and_then(|s| s.as_str()),
            ) else {
                faults.push(format!(
                    "{name}: a rests-on entry names a document and its words"
                ));
                continue;
            };
            match std::fs::read_to_string(root.join(source)) {
                Ok(text) => {
                    if let Err(why) = spec::named_line(source, &text, says) {
                        faults.push(format!("{name}: {why}"));
                    }
                }
                Err(error) => faults.push(format!("{name}: {source}: {error}")),
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// A caller's request on its route, as core hands it to the plane.
fn plane_in<'a>(route: u32, path: &'a str, headers: &'a [Pair<'a>]) -> PlaneIn<'a> {
    PlaneIn {
        route,
        flags: 0,
        auth: 1,
        method: "POST",
        path,
        query: "",
        headers,
        identity: &[],
        request_id: 1,
        carrier: 0,
        work: "",
        ticket_record: &[],
    }
}

/// THE PLANE AGREES WITH THE TABLE (finding G6, design flag 6): each row's request, offered to a
/// member of the row's upstream dialect, is declined exactly when the row is refused. Before card
/// XD-3 a jev request was sent untranslated to a nanojev member, and back.
#[test]
fn the_plane_declines_exactly_the_refused_rows() {
    let table = table();
    let harness = host();
    let port = harness
        .open_plane("xdialect-guard", b"{}")
        .expect("the plane opens");
    let mut faults = Vec::new();
    for cell in &table.cells {
        let case = &table.cases[&cell.case];
        let caller = expanded(&case.caller[&cell.caller], &cell.caller, &cell.upstream);
        let whole = &caller["whole"];
        let (route, path) = match caller_route(&cell.caller, &cell.op, whole) {
            Ok(route) => route,
            Err(why) => {
                faults.push(format!("cells.tsv:{} ({}): {why}", cell.line, cell.label()));
                continue;
            }
        };
        let body = whole
            .get("body")
            .map(|b| busbar_plugin_sdk::json::to_vec(b).expect("a body serializes"))
            .unwrap_or_default();
        let mut headers = Vec::new();
        if let Some(content_type) = whole.get("content_type").and_then(|value| value.as_str()) {
            headers.push(Pair {
                name: Str::new("content-type"),
                value: Bytes::new(content_type.as_bytes()),
            });
        }
        if let Some(explicit) = whole.get("headers").and_then(|value| value.as_object()) {
            for (name, value) in explicit.iter() {
                let value = value.as_str().expect("a caller header is a string");
                headers.push(Pair {
                    name: Str::new(name),
                    value: Bytes::new(value.as_bytes()),
                });
            }
        }
        let request = plane_in(route, path, &headers);
        // A row core refuses before any member is chosen (404 no_destination: the request names
        // no model and the node configures no default; RULING NO-DEFAULT-ROUTE-403-OR-404) reaches
        // no attempt of the plane: the plane's part is core's refusal, rendered in the caller's
        // own error document, billing nothing.
        if let Expect::Refused(refusal) = &cell.expect {
            if refusal.status == NO_DESTINATION_STATUS {
                let mut record = Reply::new();
                record
                    .put_pod_tail(
                        p::tag::REFUSAL,
                        &p::RefusalRec {
                            status: u32::from(NO_DESTINATION_STATUS),
                            code: R_NOT_FOUND,
                        },
                        NO_DESTINATION_WORDS.as_bytes(),
                    )
                    .expect("a refusal record");
                let (mut status, mut answer, mut billed) = (None, Vec::new(), false);
                if let Err(error) = port.render(
                    &request,
                    p::RENDER_REFUSAL,
                    record.as_bytes(),
                    &mut |out| match out {
                        PlaneOut::Respond { status: s } => status = Some(s),
                        PlaneOut::Body(bytes) => answer.extend_from_slice(bytes),
                        PlaneOut::Ledger { .. } => billed = true,
                        _ => {}
                    },
                ) {
                    faults.push(format!(
                        "cells.tsv:{}: core's refusal is not rendered: {error:?}",
                        cell.line
                    ));
                    continue;
                }
                faults.extend(refusal_faults(
                    &table, cell, &caller, refusal, status, &answer,
                ));
                if billed {
                    faults.push(format!(
                        "cells.tsv:{} ({}): the plane billed core's refusal",
                        cell.line,
                        cell.label()
                    ));
                }
                continue;
            }
        }
        let mut answered = false;
        let mut billed = false;
        let mut session = match port.request(&request, &body, &mut |out| match out {
            PlaneOut::Respond { .. } => answered = true,
            PlaneOut::Ledger { .. } => billed = true,
            _ => {}
        }) {
            Ok(session) => session,
            Err(error) => {
                faults.push(format!(
                    "cells.tsv:{}: the request failed: {error:?}",
                    cell.line
                ));
                continue;
            }
        };
        if answered {
            faults.push(format!(
                "cells.tsv:{} ({}): the plane answered the caller before any attempt",
                cell.line,
                cell.label()
            ));
            port.end(session, &mut |_| {}).ok();
            continue;
        }
        let model = member_model(&cell.upstream);
        let target = TargetIn {
            attempt: 1,
            flags: 0,
            protocol: &cell.upstream,
            member: &model,
            base_path: "",
            upstream: "http://127.0.0.1:9",
            provider: "xdialect-guard",
            params: &[],
            admission: &[],
        };
        let mut verdicts = Vec::new();
        let mut outbound = 0;
        if let Err(error) = port.upstream(&mut session, &target, &mut |out| match out {
            PlaneOut::Attempt { verdict, .. } => verdicts.push(verdict),
            PlaneOut::Header(..)
            | PlaneOut::UpCarrier { .. }
            | PlaneOut::UpProtocol(_)
            | PlaneOut::UpMethod(_)
            | PlaneOut::UpPath(_)
            | PlaneOut::UpScope(_)
            | PlaneOut::UpBody(_)
            | PlaneOut::UpMsg { .. }
            | PlaneOut::UpEnd
            | PlaneOut::UpCut
            | PlaneOut::UpNew { .. }
            | PlaneOut::ExMsg { .. } => outbound += 1,
            PlaneOut::Ledger { .. } => billed = true,
            _ => {}
        }) {
            faults.push(format!(
                "cells.tsv:{}: the attempt failed: {error:?}",
                cell.line
            ));
        }
        let refused = matches!(cell.expect, Expect::Refused(_));
        let expected_verdicts: &[u32] = if refused { &[p::ATT_DECLINE] } else { &[] };
        if verdicts.as_slice() != expected_verdicts {
            faults.push(format!(
                "cells.tsv:{} ({}): expected attempt verdicts {expected_verdicts:?}, got {verdicts:?}",
                cell.line,
                cell.label(),
            ));
        }
        if refused && outbound > 0 {
            faults.push(format!(
                "cells.tsv:{} ({}): a refused attempt emitted {outbound} outbound request records",
                cell.line,
                cell.label(),
            ));
        }
        // A refused row, its members exhausted, is answered the row's 400 in the caller's own
        // error document, its words the reason the pair is refused (card DECISIONS-IR-S3).
        if let Expect::Refused(refusal) = &cell.expect {
            let mut status = None;
            let mut answer = Vec::new();
            if let Err(error) = port.piece(
                &mut session,
                p::FROM_CORE,
                0,
                p::P_EXHAUSTED,
                &[],
                &mut |out| match out {
                    PlaneOut::Respond { status: s } => status = Some(s),
                    PlaneOut::Body(bytes) => answer.extend_from_slice(bytes),
                    PlaneOut::Ledger { .. } => billed = true,
                    _ => {}
                },
            ) {
                faults.push(format!(
                    "cells.tsv:{}: the exhausted attempt failed: {error:?}",
                    cell.line
                ));
            }
            faults.extend(refusal_faults(
                &table, cell, &caller, refusal, status, &answer,
            ));
        }
        if let Err(error) = port.end(session, &mut |out| {
            billed |= matches!(out, PlaneOut::Ledger { .. });
        }) {
            faults.push(format!(
                "cells.tsv:{} ({}): ending the request failed: {error:?}",
                cell.line,
                cell.label()
            ));
        }
        if refused && billed {
            faults.push(format!(
                "cells.tsv:{} ({}): the plane billed a refused request",
                cell.line,
                cell.label()
            ));
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// Core's refusal of a request that names no destination this node serves (RULING
/// NO-DEFAULT-ROUTE-403-OR-404, engine d1d5583e62 `port_admission::no_destination_refusal`): 404,
/// code `R_NOT_FOUND`, core's words (`admission_table::TEXT_NO_ROUTE`).
const NO_DESTINATION_STATUS: u16 = 404;
const NO_DESTINATION_WORDS: &str = "the requested resource was not found";

/// What a refused row's answer, `status` and `answer`, gets wrong against the row: the caller's
/// documented error shape, the row's status, its kind (none for `-`) and its words.
fn refusal_faults(
    table: &Table,
    cell: &Cell,
    caller: &Value,
    refusal: &Refusal,
    status: Option<u16>,
    answer: &[u8],
) -> Vec<String> {
    let mut faults = Vec::new();
    let said: Result<Value, _> = busbar_plugin_sdk::json::parse(answer);
    let shape = said
        .as_ref()
        .map_err(|error| format!("invalid JSON: {error}"))
        .and_then(|body| {
            table
                .shapes
                .check(&cell.caller, &cell.op, MessageKind::Error, body)
        });
    if let Err(why) = shape {
        faults.push(format!(
            "cells.tsv:{} ({}): the caller's refusal body: {why}",
            cell.line,
            cell.label()
        ));
    }
    let error = caller.get("error");
    let field = |name| {
        error
            .and_then(|e| e.get(name))
            .and_then(|w| w.as_str())
            .and_then(|pointer| said.as_ref().ok().and_then(|said| at(said, pointer)))
    };
    let kind = field("kind");
    let kind_matches = if refusal.kind == "-" {
        kind.is_none()
    } else {
        kind.and_then(|value| value.as_str()) == Some(refusal.kind.as_str())
    };
    let words = field("words").and_then(|value| value.as_str());
    if status != Some(refusal.status) || !kind_matches || words != Some(refusal.words.as_str()) {
        faults.push(format!(
            "cells.tsv:{} ({}): the table says {} {} {:?}, the plane answered {status:?} {}",
            cell.line,
            cell.label(),
            refusal.status,
            refusal.kind,
            refusal.words,
            String::from_utf8_lossy(answer)
        ));
    }
    faults
}
