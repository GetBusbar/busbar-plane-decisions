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
//!    far-end answer the upstream's documented answer, and every refused row's caller has a
//!    documented error shape;
//! 4. every transcribed document (`xdialect/*.schema.json`) is a shape the table reads, and every
//!    line it says it rests on is in the pinned source it names;
//! 5. the plane agrees with the table: each row driven through the safe test host is declined at
//!    the attempt exactly when the row says refused (a refused pair dials nothing).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use busbar_plugin_abi::plane as p;
use busbar_plugin_test::spec::{self, Expect, MessageKind, Mode, Table};
use busbar_plugin_test::suites::{harness::Harness, PlaneIn};
use busbar_plugin_test::{FakeNeeds, PlaneOut, TargetIn};
use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, JsonValueTrait, Value};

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

/// The upstream model deploy.yaml maps each dialect's member to (the attempt's `Target.model`).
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
    (plane.dialects.into_iter().collect(), routes)
}

/// A spelling with the cell's dialects written in for `{upstream}` and `{caller}`.
fn expanded(value: &Value, caller: &str, upstream: &str) -> Value {
    let text = sonic_rs::to_string(value).expect("a spelling serializes");
    let text = text
        .replace("{upstream}", upstream)
        .replace("{caller}", caller);
    sonic_rs::from_str(&text).expect("an expanded spelling is JSON")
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

fn check_caller_request(table: &Table, caller: &str, op: &str, body: &Value) -> Result<(), String> {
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
    Ok(())
}

#[test]
fn nanojev_routed_requests_preserve_the_vendor_request_shape() {
    let table = table();
    let caller = expanded(
        &table.cases["nanojev-routed"].caller["nanojev"],
        "nanojev",
        "jev",
    );
    let body = &caller["whole"]["body"];
    check_caller_request(&table, "nanojev", "decide", body)
        .expect("the pinned routed fixture conforms");

    for (member, invalid) in [
        ("id", Value::from(" ")),
        ("state", Value::new_null()),
        ("questions", sonic_rs::json!({})),
        (
            "questions",
            sonic_rs::json!({"billing": {"type": "choice", "instructions": "Choose a label"}}),
        ),
    ] {
        let mut body = body.clone();
        body["states"][0][member] = invalid;
        assert!(
            check_caller_request(&table, "nanojev", "decide", &body).is_err(),
            "the routed request accepted an invalid state {member}: {body:?}"
        );
    }
}

/// Scripted answers match the operation's registered shapes and, for Jev and NanoJev, the
/// endpoint's schema for their HTTP status.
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
    match upstream {
        "jev" => {
            let pointer = format!(
                "#/paths/~1v1~1systemone/post/responses/{status}/content/application~1json/schema"
            );
            let shape = spec::schema("typesafe-openapi.json", TYPESAFE_OPENAPI, &pointer)
                .map_err(|why| why.to_string())?;
            shape
                .check(body)
                .map_err(|why| format!("Jev HTTP {status}: {why}"))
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
            let shape = spec::schema("nanojev.schema.json", NANOJEV_SCHEMA, pointer)
                .map_err(|why| why.to_string())?;
            shape
                .check(body)
                .map_err(|why| format!("NanoJev HTTP {status}: {why}"))
        }
        _ => Ok(()),
    }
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
        let answer = sonic_rs::from_str(&format!(
            r#"{{"status":{status},"body":{validation_body}}}"#
        ))
        .expect("the test response is JSON");
        let result = check_scripted_answer(&table, "jev", "decide", &answer);
        assert_eq!(result.is_ok(), conforms, "Jev HTTP {status}: {result:?}");
    }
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
fn classification_scripts_require_a_registered_answer_shape() {
    let table = table();
    for (upstream, case) in [("jev", "jev-error"), ("nanojev", "nanojev-error")] {
        let answer = &table.cases[case].upstream[upstream]["whole"]["answer"];
        check_scripted_answer(&table, upstream, "decide", answer)
            .expect("the vendor error is a valid scripted decide answer");
        assert!(
            check_scripted_answer(&table, upstream, "classify", answer).is_err(),
            "{upstream}: the classify operation registers only a success answer"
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
        match caller.get("whole").and_then(|w| w.get("body")) {
            Some(body) => {
                if let Err(why) = check_caller_request(&table, &cell.caller, &cell.op, body) {
                    faults.push(format!("{at}: the caller's request: {why}"));
                }
            }
            None => faults.push(format!("{at}: the caller spells no whole body")),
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
            sonic_rs::from_slice(&std::fs::read(&file).expect("the transcription"))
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
fn plane_in(route: u32, path: &'static str) -> PlaneIn<'static> {
    PlaneIn {
        route,
        flags: 0,
        auth: 1,
        method: "POST",
        path,
        query: "",
        headers: &[],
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
        let (_, route, path, _) = CALLERS
            .iter()
            .find(|(c, _, _, op)| *c == cell.caller && *op == cell.op)
            .expect("every row's caller is a route (checked above)");
        let caller = expanded(&case.caller[&cell.caller], &cell.caller, &cell.upstream);
        let body = caller
            .get("whole")
            .and_then(|w| w.get("body"))
            .map(|b| sonic_rs::to_vec(b).expect("a body serializes"))
            .unwrap_or_default();
        let mut answered = false;
        let mut billed = false;
        let mut session =
            match port.request(&plane_in(*route, *path), &body, &mut |out| match out {
                PlaneOut::Respond { .. } => answered = true,
                PlaneOut::Usage { .. } => billed = true,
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
            dialect: &cell.upstream,
            model: &model,
            base_path: "",
            upstream: "http://127.0.0.1:9",
            provider: "xdialect-guard",
            params: &[],
            admission: &[],
        };
        let mut declined = false;
        if let Err(error) = port.upstream(&mut session, &target, &mut |out| match out {
            PlaneOut::Attempt { verdict, .. } => declined |= verdict == p::ATT_DECLINE,
            PlaneOut::Usage { .. } => billed = true,
            _ => {}
        }) {
            faults.push(format!(
                "cells.tsv:{}: the attempt failed: {error:?}",
                cell.line
            ));
        }
        let refused = matches!(cell.expect, Expect::Refused(_));
        if declined != refused {
            faults.push(format!(
                "cells.tsv:{} ({}): the table says {}, the plane {} the member",
                cell.line,
                cell.label(),
                if refused { "refused" } else { "served" },
                if declined { "declined" } else { "dialled" }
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
                    PlaneOut::Usage { .. } => billed = true,
                    _ => {}
                },
            ) {
                faults.push(format!(
                    "cells.tsv:{}: the exhausted attempt failed: {error:?}",
                    cell.line
                ));
            }
            let said: Option<Value> = sonic_rs::from_slice(&answer).ok();
            let error = caller.get("error");
            let field = |name| {
                error
                    .and_then(|e| e.get(name))
                    .and_then(|w| w.as_str())
                    .and_then(|pointer| said.as_ref().and_then(|said| at(said, pointer)))
            };
            let kind = field("kind");
            let kind_matches = if refusal.kind == "-" {
                kind.is_none()
            } else {
                kind.and_then(|value| value.as_str()) == Some(refusal.kind.as_str())
            };
            let words = field("words").and_then(|value| value.as_str());
            if status != Some(refusal.status)
                || !kind_matches
                || words != Some(refusal.words.as_str())
            {
                faults.push(format!(
                    "cells.tsv:{} ({}): the table says {} {} {:?}, the plane answered {status:?} {}",
                    cell.line,
                    cell.label(),
                    refusal.status,
                    refusal.kind,
                    refusal.words,
                    String::from_utf8_lossy(&answer)
                ));
            }
        }
        port.end(session, &mut |out| {
            billed |= matches!(out, PlaneOut::Usage { .. });
        })
        .ok();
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
