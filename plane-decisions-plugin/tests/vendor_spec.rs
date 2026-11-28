// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The decisions plane against its vendors' PUBLISHED specifications (card CF-DEC; COMPLIANCE D1, D2),
//! through the safe test host, every document pinned by its SHA-256 digest. A case states what the
//! publication says; the plane is held to it, never the other way round.
//!
//! - jev (TypeSafe System One): the OpenAPI document TypeSafe publishes at
//!   <https://api.typesafe.ai/openapi.json> (`info.version` 0.2.0), fetched 19 Nov 2026 and kept verbatim in
//!   `vendor_spec/typesafe-openapi.json`. Requests, answers and error documents are checked against the
//!   document's own schemas (`components.schemas`), read from the pinned file, by [`check`].
//! - nanojev (NanoJev): the server and request contract its authors publish in
//!   <https://github.com/TianyuCodings/NanoJev> at commit [`NANOJEV_COMMIT`] (MIT, notice in
//!   `vendor_spec/NANOJEV-LICENSE.txt`): `scripts/serve_decisions.py` (the HTTP route `/api/evaluate`
//!   and its error documents) and `scripts/predict_toy_decisions.py` (the request it admits and the
//!   answer it writes), kept verbatim as `.txt` data. The project publishes no schema document, so each
//!   case first asserts the pinned source line it rests on.
//!
//! - gemini-decisions (Google): the Decisions API reference and guide Google publishes at
//!   <https://aistudio.google.com/api-reference/decisions.md>, `.../decisions/create-decision.md` and
//!   `https://aistudio.google.com/docs/decisions-api.md` (Gemini Decision 1, launched 11 Nov 2026), fetched
//!   19 Nov 2026 and kept verbatim as `vendor_spec/google-*.md`. Google publishes no schema document
//!   (no machine-readable `decisions` resource in the v1beta discovery document), so each case first
//!   asserts the pinned text it rests on and reads the published example requests, answers and error
//!   document from the pinned text itself.
//! - openai-decisions (OpenAI): the API reference "Create a decision",
//!   <https://developers.openai.com/api/reference/resources/decisions/methods/create/index.md>, and the
//!   guide <https://developers.openai.com/api/docs/guides/decisions.md>, fetched 19 Nov 2026 and kept
//!   verbatim as `vendor_spec/openai-*.md`. The machine-readable source is openai/openai-openapi
//!   `openapi.yaml` at commit [`OPENAI_OPENAPI_COMMIT`], sha256 [`OPENAI_OPENAPI_SHA256`] (path
//!   `/decisions`, operation `createDecision`, schemas `DecisionRequest` and `DecisionResponse`; the
//!   API-wide `ErrorResponse` and `Error`). That 4.3 MB document is not vendored: the one excerpt a case
//!   rests on, the `Error` schema, is quoted in [`OPENAI_ERROR_SCHEMA`] with its line numbers. Each case
//!   first asserts the pinned text it rests on.
//!
//! The spec's `multipart/form-data` request (the JSON request as the first part, named `request`,
//! then each image as its own uniquely named part) is relayed byte for byte (card CF-DECMULTI).
//!
//! `GET /v1/models` (the spec's `ModelMetadataList`) is this plane's listing route: core lists the
//! members the caller's grant reaches and this plane renders them; the rendered listing is checked
//! against the pinned `ModelMetadataList` (card CM-15; the path is shared with the LLM plane's listing
//! and arbitrated by core; the same listing is also served at `/busbar/decisions/v1/models`).

use busbar_plugin_sdk::json::{JsonContainerTrait, JsonValueTrait, Value};
use busbar_plugin_sdk::{
    plane as p,
    records::{tag, Reply, U32Rec, Writer},
    types::{Bytes, Pair, Str},
};
use busbar_plugin_test::suites::{harness::Harness, PlaneIn};
use busbar_plugin_test::{FakeNeeds, PlaneOut, TargetIn};

/// One whole unit (a token, a request) in a LEDGER row's millionths.
const MICROS: u64 = busbar_plugin_sdk::records::ledger::MICROS;

/// TypeSafe's published OpenAPI document, byte for byte as served.
const TYPESAFE_OPENAPI: &[u8] = include_bytes!("vendor_spec/typesafe-openapi.json");
/// Its SHA-256, taken when it was fetched (19 Nov 2026).
const TYPESAFE_OPENAPI_SHA256: &str =
    "3ca93b6e6b9aa8d7820531b78c66ed7a9798b11e6e163ad96b140fb3d75fbcf4";

/// The NanoJev commit the two sources below are taken at.
const NANOJEV_COMMIT: &str = "d087a10834a307b972b2062172325beb7d9d3d41";
/// `scripts/serve_decisions.py` at [`NANOJEV_COMMIT`].
const NANOJEV_SERVER: &[u8] = include_bytes!("vendor_spec/nanojev-serve_decisions.txt");
const NANOJEV_SERVER_SHA256: &str =
    "da0112333f924cff39d75593a585f7b21eb45ca285031d69c0d856ce7a7f16cf";
/// `scripts/predict_toy_decisions.py` at [`NANOJEV_COMMIT`].
const NANOJEV_PREDICT: &[u8] = include_bytes!("vendor_spec/nanojev-predict_toy_decisions.txt");
const NANOJEV_PREDICT_SHA256: &str =
    "6eedc49aaf9a81763677e3cff4e87fc4e499bfc5decf0bb4678f452f578dd92b";

/// The plane's route ids (`dialect::ROUTES`): jev's decision call and nanojev's.
const R_SYSTEMONE: u32 = 1;
const R_EVALUATE: u32 = 2;

/// The spec's one decision operation.
const SYSTEMONE: &str = "/v1/systemone";
/// NanoJev's one decision route.
const EVALUATE: &str = "/api/evaluate";

fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn spec() -> Value {
    busbar_plugin_sdk::json::parse(TYPESAFE_OPENAPI).expect("the published document is JSON")
}

fn text(source: &[u8]) -> &str {
    core::str::from_utf8(source).expect("the pinned source is UTF-8")
}

/// The member at `path` under `value`, or a failure naming the path.
fn at<'v>(value: &'v Value, path: &[&str]) -> &'v Value {
    path.iter().fold(value, |v, key| {
        v.get(*key)
            .unwrap_or_else(|| panic!("the document has {}", path.join(".")))
    })
}

fn named<'s>(spec: &'s Value, name: &str) -> &'s Value {
    at(spec, &["components", "schemas", name])
}

fn resolve<'s>(spec: &'s Value, reference: &str) -> &'s Value {
    let name = reference
        .strip_prefix("#/components/schemas/")
        .unwrap_or_else(|| panic!("a reference inside the document: {reference}"));
    named(spec, name)
}

fn same(a: &Value, b: &Value) -> bool {
    busbar_plugin_sdk::json::to_vec(a).ok() == busbar_plugin_sdk::json::to_vec(b).ok()
}

fn count(schema: &Value, keyword: &str) -> Option<usize> {
    schema
        .get(keyword)
        .and_then(JsonValueTrait::as_u64)
        .and_then(|n| usize::try_from(n).ok())
}

/// Whether `value` is an instance of `schema`: the JSON Schema keywords the pinned document uses
/// (`$ref`, `anyOf`, `oneOf` with its `discriminator`, `const`, `enum`, `type`, `required`,
/// `properties`, `additionalProperties`, `items`, `min/maxProperties`, `min/maxItems`). Annotations
/// (`title`, `description`, `examples`, `x-accepts`, `contentMediaType`) assert nothing. `Err` names
/// where and why the value is no instance.
fn check(spec: &Value, schema: &Value, value: &Value, here: &str) -> Result<(), String> {
    if let Some(reference) = schema.get("$ref").and_then(JsonValueTrait::as_str) {
        return check(spec, resolve(spec, reference), value, here);
    }
    if let Some(branches) = schema.get("anyOf").and_then(|v| v.as_array()) {
        if !branches.iter().any(|b| check(spec, b, value, here).is_ok()) {
            return Err(format!("{here}: matches no anyOf branch"));
        }
    }
    if let Some(branches) = schema.get("oneOf").and_then(|v| v.as_array()) {
        if let Some(discriminator) = schema.get("discriminator") {
            let property = at(discriminator, &["propertyName"])
                .as_str()
                .ok_or_else(|| format!("{here}: a discriminator names its property"))?;
            let tag = value
                .get(property)
                .and_then(JsonValueTrait::as_str)
                .ok_or_else(|| format!("{here}: no {property}"))?;
            let variant = discriminator
                .get("mapping")
                .and_then(|m| m.get(tag))
                .and_then(JsonValueTrait::as_str)
                .ok_or_else(|| format!("{here}: {property} {tag:?} names no variant"))?;
            check(spec, resolve(spec, variant), value, here)?;
        } else {
            let fits = branches
                .iter()
                .filter(|b| check(spec, b, value, here).is_ok())
                .count();
            if fits != 1 {
                return Err(format!("{here}: matches {fits} oneOf branches, not one"));
            }
        }
    }
    if let Some(constant) = schema.get("const") {
        if !same(constant, value) {
            return Err(format!("{here}: is not the constant {constant}"));
        }
    }
    if let Some(choices) = schema.get("enum").and_then(|v| v.as_array()) {
        if !choices.iter().any(|c| same(c, value)) {
            return Err(format!("{here}: is none of the enumerated values"));
        }
    }
    if let Some(kind) = schema.get("type").and_then(JsonValueTrait::as_str) {
        let fits = match kind {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_str(),
            "number" => value.is_number(),
            "integer" => value.is_u64() || value.is_i64(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            other => return Err(format!("{here}: the document names type {other}")),
        };
        if !fits {
            return Err(format!("{here}: is no {kind}"));
        }
    }
    if let Some(object) = value.as_object() {
        if let Some(required) = schema.get("required").and_then(|v| v.as_array()) {
            for name in required.iter().filter_map(JsonValueTrait::as_str) {
                if value.get(name).is_none() {
                    return Err(format!("{here}: {name} is required"));
                }
            }
        }
        if count(schema, "minProperties").is_some_and(|n| object.len() < n) {
            return Err(format!("{here}: has too few members"));
        }
        if count(schema, "maxProperties").is_some_and(|n| object.len() > n) {
            return Err(format!("{here}: has too many members"));
        }
        let properties = schema.get("properties");
        for (name, member) in object.iter() {
            let path = format!("{here}.{name}");
            match properties.and_then(|p| p.get(name)) {
                Some(property) => check(spec, property, member, &path)?,
                None => match schema.get("additionalProperties") {
                    Some(extra) if extra.as_bool() == Some(false) => {
                        return Err(format!("{path}: is not admitted"))
                    }
                    Some(extra) if extra.is_object() => check(spec, extra, member, &path)?,
                    _ => {}
                },
            }
        }
    }
    if let Some(items) = value.as_array() {
        if count(schema, "minItems").is_some_and(|n| items.len() < n) {
            return Err(format!("{here}: has too few items"));
        }
        if count(schema, "maxItems").is_some_and(|n| items.len() > n) {
            return Err(format!("{here}: has too many items"));
        }
        if let Some(item) = schema.get("items") {
            for (i, member) in items.iter().enumerate() {
                check(spec, item, member, &format!("{here}[{i}]"))?;
            }
        }
    }
    Ok(())
}

/// `bytes` as an instance of the document's schema `name`.
fn conforms(spec: &Value, name: &str, bytes: &[u8]) -> Result<(), String> {
    let value: Value = busbar_plugin_sdk::json::parse(bytes)
        .map_err(|e| format!("{}: no JSON ({e})", String::from_utf8_lossy(bytes)))?;
    check(spec, named(spec, name), &value, name)
}

/// The `(name, value)` examples the document gives at `path`.
fn examples(spec: &Value, path: &[&str]) -> Vec<(String, Vec<u8>)> {
    let given = at(spec, path).as_object().expect("examples are named");
    given
        .iter()
        .map(|(name, example)| {
            let value = at(example, &["value"]);
            (
                name.to_owned(),
                busbar_plugin_sdk::json::to_vec(value).expect("an example is JSON"),
            )
        })
        .collect()
}

const SYSTEMONE_POST: [&str; 3] = ["paths", SYSTEMONE, "post"];

fn request_examples(spec: &Value) -> Vec<(String, Vec<u8>)> {
    let mut path = SYSTEMONE_POST.to_vec();
    path.extend(["requestBody", "content", "application/json", "examples"]);
    examples(spec, &path)
}

fn answer_examples(spec: &Value) -> Vec<(String, Vec<u8>)> {
    let mut path = SYSTEMONE_POST.to_vec();
    path.extend([
        "responses",
        "200",
        "content",
        "application/json",
        "examples",
    ]);
    examples(spec, &path)
}

fn request<'a>(route: u32, path: &'a str, headers: &'a [Pair<'a>]) -> PlaneIn<'a> {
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

fn target<'a>(dialect: &'a str, model: &'a str) -> TargetIn<'a> {
    TargetIn {
        attempt: 1,
        flags: 0,
        protocol: dialect,
        member: model,
        base_path: "",
        upstream: "https://far-end.invalid",
        provider: "vendor-spec",
        params: &[],
        admission: &[],
    }
}

/// What the far end is sent.
#[derive(Default)]
struct Sent {
    method: String,
    path: String,
    headers: Vec<(String, Vec<u8>)>,
    body: Vec<u8>,
}

/// What the caller is answered, and what the unit bills.
#[derive(Default, Debug)]
struct Answered {
    status: Option<u16>,
    headers: Vec<(String, Vec<u8>)>,
    body: Vec<u8>,
    /// The LEDGER rows, as `(class, amount, scale)` ([`units`]).
    usage: Vec<(String, u64)>,
    /// The LEDGER_UNREAD reasons stated (INTERFACE-MOVE rows 11 and 20).
    unread: Vec<u8>,
}

impl Answered {
    fn take(&mut self, out: PlaneOut<'_>) {
        match out {
            PlaneOut::Respond { status } => self.status = Some(status),
            PlaneOut::Header(name, value) => self.headers.push((name.to_owned(), value.to_vec())),
            PlaneOut::Body(piece) => self.body.extend_from_slice(piece),
            PlaneOut::Ledger {
                thing,
                total_micros,
            } => self.usage.push((thing.to_owned(), total_micros)),
            PlaneOut::LedgerUnread { reason } => self.unread.push(reason),
            _ => {}
        }
    }

    fn json_typed(&self) -> bool {
        self.headers
            .iter()
            .any(|(n, v)| n.eq_ignore_ascii_case("content-type") && v == b"application/json")
    }
}

fn host() -> Harness {
    Harness::admit(&busbar_plane_decisions::PLUGIN, FakeNeeds::new()).expect("the plane admits")
}

/// The caller's request alone: what the plane answers before any far end is dialled.
fn refused(route: u32, path: &str, body: &[u8]) -> Answered {
    refused_with(route, path, &[], body)
}

/// [`refused`], the caller's request carrying `headers`.
fn refused_with(route: u32, path: &str, headers: &[Pair<'_>], body: &[u8]) -> Answered {
    let host = host();
    let port = host
        .open_plane("vendor-spec", b"{}")
        .expect("the plane opens");
    let mut answered = Answered::default();
    let session = port
        .request(&request(route, path, headers), body, &mut |out| {
            answered.take(out)
        })
        .expect("the request is taken");
    port.end(session, &mut |out| answered.take(out))
        .expect("the request ends");
    answered
}

/// Core refused the unit (`status`, `words`): the plane's answer in the caller's dialect.
fn exhausted(route: u32, path: &str, body: &[u8], status: u32) -> Answered {
    let host = host();
    let port = host
        .open_plane("vendor-spec", b"{}")
        .expect("the plane opens");
    let mut session = port
        .request(&request(route, path, &[]), body, &mut |_| {})
        .expect("the request is taken");
    let mut refusal = Reply::new();
    refusal
        .put_pod_tail(
            p::tag::REFUSAL,
            &p::RefusalRec { status, code: 0 },
            b"refused by core",
        )
        .expect("a refusal record");
    let mut answered = Answered::default();
    port.piece(
        &mut session,
        p::FROM_CORE,
        0,
        p::P_EXHAUSTED,
        refusal.as_bytes(),
        &mut |out| answered.take(out),
    )
    .expect("the refusal is rendered");
    port.end(session, &mut |out| answered.take(out))
        .expect("the request ends");
    answered
}

/// One whole exchange: the caller's request, the attempt at `target`, and the far end's answer
/// (`status`, `answer`, in pieces of `cut` bytes).
fn exchange(
    req: &PlaneIn<'_>,
    body: &[u8],
    target: &TargetIn<'_>,
    status: u32,
    answer: &[u8],
    cut: usize,
) -> (Sent, Answered) {
    let host = host();
    let port = host
        .open_plane("vendor-spec", b"{}")
        .expect("the plane opens");
    let mut answered = Answered::default();
    let mut session = port
        .request(req, body, &mut |out| answered.take(out))
        .expect("the request is taken");
    assert_eq!(
        answered.status, None,
        "a request the spec admits is forwarded"
    );
    let mut sent = Sent::default();
    port.upstream(&mut session, target, &mut |out| match out {
        PlaneOut::Attempt { verdict, .. } => assert_ne!(
            verdict,
            p::ATT_DECLINE,
            "a declined attempt cannot receive a provider response"
        ),
        PlaneOut::UpMethod(value) => sent.method.push_str(value),
        PlaneOut::UpPath(value) => sent.path.push_str(value),
        PlaneOut::UpBody(value) => sent.body.extend_from_slice(value),
        PlaneOut::Header(name, value) => sent.headers.push((name.to_owned(), value.to_vec())),
        _ => {}
    })
    .expect("the attempt is written");
    let mut head = Reply::new();
    head.put_pod(
        tag::H_STATUS,
        &U32Rec {
            value: status,
            _r: 0,
        },
    )
    .expect("a status");
    head.put_pair(tag::PAIR, "content-type", b"application/json")
        .expect("a document type");
    port.piece(
        &mut session,
        p::FROM_UPSTREAM,
        0,
        p::P_HEAD,
        head.as_bytes(),
        &mut |out| answered.take(out),
    )
    .expect("the head is read");
    for piece in answer.chunks(cut.max(1)) {
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            p::P_BODY,
            piece,
            &mut |out| answered.take(out),
        )
        .expect("a piece is read");
    }
    port.piece(
        &mut session,
        p::FROM_UPSTREAM,
        0,
        p::P_END,
        &[],
        &mut |out| answered.take(out),
    )
    .expect("the answer ends");
    port.end(session, &mut |out| answered.take(out))
        .expect("the request ends");
    (sent, answered)
}

fn sent_header<'s>(sent: &'s Sent, name: &str) -> Option<&'s [u8]> {
    sent.headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_slice())
}

// ---------------------------------------------------------------------------------------------------
// The publications themselves.

#[test]
fn vendor_spec_documents_are_the_pinned_publications() {
    assert_eq!(sha256_hex(TYPESAFE_OPENAPI), TYPESAFE_OPENAPI_SHA256);
    assert_eq!(sha256_hex(NANOJEV_SERVER), NANOJEV_SERVER_SHA256);
    assert_eq!(sha256_hex(NANOJEV_PREDICT), NANOJEV_PREDICT_SHA256);
    assert_eq!(NANOJEV_COMMIT.len(), 40, "a whole commit id");
    let spec = spec();
    assert_eq!(at(&spec, &["info", "title"]).as_str(), Some("TypeSafe"));
    assert_eq!(at(&spec, &["info", "version"]).as_str(), Some("0.2.0"));
    assert!(at(&spec, &SYSTEMONE_POST).is_object());
}

/// The checker has teeth: what the document's schemas refuse, it refuses.
#[test]
fn vendor_spec_checker_refuses_what_the_schemas_refuse() {
    let spec = spec();
    let request = |body: &[u8]| conforms(&spec, "SystemOneRequest", body);
    assert_eq!(
        request(br#"{"model":"jev-latest","state":"s","questions":{"q":{"type":"noul"}}}"#),
        Ok(())
    );
    for refused in [
        &br#"{"state":"s","questions":{"q":{"type":"noul"}}}"#[..],
        br#"{"model":null,"state":"s","questions":{"q":{"type":"noul"}}}"#,
        br#"{"model":["jev"],"state":"s","questions":{"q":{"type":"noul"}}}"#,
        br#"{"model":"jev-latest","state":"s","questions":{}}"#,
        br#"{"model":"jev-latest","state":3,"questions":{"q":{"type":"noul"}}}"#,
        br#"{"model":"jev-latest","state":"s","questions":{"q":{"type":"maybe"}}}"#,
        br#"{"model":"jev-latest","state":"s","questions":{"q":{"type":"choice","criteria":{}}}}"#,
        br#"{"model":"jev-latest","state":"s","questions":{"q":{"type":"score","criteria":["0","1","2","3","4","5","6","7","8","9","10"]}}}"#,
    ] {
        assert!(request(refused).is_err(), "{}", String::from_utf8_lossy(refused));
    }
    assert!(conforms(&spec, "HTTPValidationError", br#"{"detail":"x"}"#).is_err());
    assert!(conforms(&spec, "HTTPBadRequestError", br#"{"error":{"code":"x"}}"#).is_err());
    assert!(conforms(&spec, "HTTPBadRequestError", br#"{"detail":["x"]}"#).is_err());
}

// ---------------------------------------------------------------------------------------------------
// jev: TypeSafe System One.

/// Every request the document gives is relayed to `POST /v1/systemone` as `application/json`, byte
/// for byte, when the member's model is the one the caller named.
#[test]
fn vendor_spec_jev_request_examples_reach_the_far_end_byte_for_byte() {
    let spec = spec();
    let examples = request_examples(&spec);
    assert_eq!(examples.len(), 4, "noul, choice, score, box");
    for (name, body) in examples {
        assert_eq!(conforms(&spec, "SystemOneRequest", &body), Ok(()), "{name}");
        let value: Value = busbar_plugin_sdk::json::parse(&body).expect("JSON");
        let model = at(&value, &["model"]).as_str().expect("a model name");
        let (sent, answered) = exchange(
            &request(R_SYSTEMONE, SYSTEMONE, &[]),
            &body,
            &target("jev", model),
            200,
            &answer_examples(&spec)[0].1,
            64,
        );
        assert_eq!(sent.method, "POST", "{name}");
        assert_eq!(sent.path, SYSTEMONE, "{name}");
        assert_eq!(
            sent_header(&sent, "content-type"),
            Some(&b"application/json"[..]),
            "{name}"
        );
        assert_eq!(sent.body, body, "{name}");
        assert_eq!(answered.status, Some(200), "{name}");
    }
}

/// Name mapping (a caller alias served by the member's model) changes `model` alone: what the far
/// end receives is still a request the document admits, naming the member's model.
#[test]
fn vendor_spec_jev_name_mapping_sends_a_request_the_spec_admits() {
    let spec = spec();
    let member_model = "jev-1.13.0";
    for (name, body) in request_examples(&spec) {
        let (sent, _) = exchange(
            &request(R_SYSTEMONE, SYSTEMONE, &[]),
            &body,
            &target("jev", member_model),
            200,
            &answer_examples(&spec)[0].1,
            64,
        );
        assert_eq!(
            conforms(&spec, "SystemOneRequest", &sent.body),
            Ok(()),
            "{name}"
        );
        let caller: Value = busbar_plugin_sdk::json::parse(&body).expect("JSON");
        let model = at(&caller, &["model"]).as_str().expect("a model name");
        let spelled = format!(r#""model":{}"#, jstr(model));
        let (prefix, suffix) = text(&body)
            .split_once(&spelled)
            .expect("the serialized model field");
        let expected = format!(r#"{prefix}"model":{}{suffix}"#, jstr(member_model));
        assert_eq!(sent.body, expected.as_bytes(), "{name}: only model changes");
    }
}

/// The operation's header parameters (`TypeSafe-Danger-Zone-*`) reach the far end with their value.
#[test]
fn vendor_spec_jev_header_parameters_reach_the_far_end() {
    let spec = spec();
    let mut path = SYSTEMONE_POST.to_vec();
    path.push("parameters");
    let parameters = at(&spec, &path).as_array().expect("parameters");
    let names: Vec<&str> = parameters
        .iter()
        .filter(|p| p.get("in").and_then(JsonValueTrait::as_str) == Some("header"))
        .filter_map(|p| p.get("name").and_then(JsonValueTrait::as_str))
        .collect();
    assert_eq!(names.len(), 2, "images and long context");
    let headers: Vec<Pair<'_>> = names
        .iter()
        .map(|name| Pair {
            name: Str::new(name),
            value: Bytes::new(b"true"),
        })
        .collect();
    let (name, body) = request_examples(&spec)
        .into_iter()
        .find(|(name, _)| name == "box")
        .expect("the box example");
    let (sent, _) = exchange(
        &request(R_SYSTEMONE, SYSTEMONE, &headers),
        &body,
        &target("jev", "jev-preview"),
        200,
        &answer_examples(&spec)[0].1,
        64,
    );
    for header in names {
        assert_eq!(
            sent_header(&sent, header),
            Some(&b"true"[..]),
            "{name}: {header}"
        );
    }
}

/// Every answer the document gives is relayed whole, and bills what its `usage` reports: its input
/// and output tokens as reported, and the request fee. The spec's answer states no decision count: no
/// decision row is billed (no floor stands in) and the answer states USAGE_UNREAD (UR_UNREADABLE),
/// INTERFACE-MOVE rows 11 and 20.
#[test]
fn vendor_spec_jev_answers_relay_whole_and_bill_their_usage() {
    let spec = spec();
    let examples = answer_examples(&spec);
    assert_eq!(examples.len(), 4, "noul, choice, score, box");
    let (_, question) = request_examples(&spec).swap_remove(0);
    for (name, answer) in examples {
        assert_eq!(
            conforms(&spec, "SystemOneResponse", &answer),
            Ok(()),
            "{name}"
        );
        let value: Value = busbar_plugin_sdk::json::parse(&answer).expect("JSON");
        let tokens = |member: &str| at(&value, &["usage", member]).as_u64().expect("a count");
        for cut in [7, answer.len()] {
            let (_, answered) = exchange(
                &request(R_SYSTEMONE, SYSTEMONE, &[]),
                &question,
                &target("jev", "jev-latest"),
                200,
                &answer,
                cut,
            );
            assert_eq!(answered.status, Some(200), "{name}");
            assert!(answered.json_typed(), "{name}");
            assert_eq!(answered.body, answer, "{name}: relayed whole");
            assert_eq!(
                answered.usage,
                [
                    ("input_tokens".to_owned(), tokens("input_tokens") * MICROS),
                    ("output_tokens".to_owned(), tokens("output_tokens") * MICROS),
                    ("request".to_owned(), MICROS),
                ],
                "{name}"
            );
            assert_eq!(
                answered.unread,
                [busbar_plugin_sdk::records::ledger::LU_UNREADABLE],
                "{name}: the absent decision count is stated unread, once"
            );
        }
    }
}

/// A legacy fractional count reaches the host as exact millionths.
#[test]
fn jev_fractional_decisions_emit_their_decimal_scale() {
    let (_, question) = request_examples(&spec()).swap_remove(0);
    let (_, answered) = exchange(
        &request(R_SYSTEMONE, SYSTEMONE, &[]),
        &question,
        &target("jev", "jev-latest"),
        200,
        br#"{"usage":{"units":2.5}}"#,
        1,
    );
    assert_eq!(
        answered.usage,
        [
            ("decision".to_owned(), 2_500_000),
            ("request".to_owned(), MICROS),
        ]
    );
    assert!(answered.unread.is_empty(), "a reported count is read");
}

/// The far end's own 400 and 422 documents (the spec's error schemas) are relayed whole and bill
/// nothing.
#[test]
fn vendor_spec_jev_far_end_errors_relay_whole_and_bill_nothing() {
    let spec = spec();
    let detail = at(
        named(&spec, "HTTPValidationError"),
        &["properties", "detail", "examples"],
    )
    .as_array()
    .expect("examples")
    .first()
    .map(|e| busbar_plugin_sdk::json::to_vec(e).expect("JSON"))
    .expect("an example");
    let mut validation = br#"{"detail":"#.to_vec();
    validation.extend_from_slice(&detail);
    validation.push(b'}');
    let bad_request = br#"{"detail":"Unknown model: jev-nothing"}"#.to_vec();
    let (_, question) = request_examples(&spec).swap_remove(0);
    for (status, schema, answer) in [
        (422, "HTTPValidationError", validation),
        (400, "HTTPBadRequestError", bad_request),
    ] {
        assert_eq!(conforms(&spec, schema, &answer), Ok(()), "{schema}");
        let (_, answered) = exchange(
            &request(R_SYSTEMONE, SYSTEMONE, &[]),
            &question,
            &target("jev", "jev-latest"),
            status,
            &answer,
            5,
        );
        assert_eq!(answered.status, Some(status as u16), "{schema}");
        assert_eq!(answered.body, answer, "{schema}: relayed whole");
        assert!(
            answered.usage.is_empty(),
            "{schema}: a refusal bills nothing"
        );
    }
}

/// What the plane refuses itself, it refuses as the spec does: a body the request schema does not
/// admit (no JSON, or a `model` that is no string) is a 422 `HTTPValidationError`; an application
/// refusal of an admitted body is a 400 `HTTPBadRequestError`. Both are `application/json`.
#[test]
fn vendor_spec_jev_refusals_are_the_published_error_documents() {
    let spec = spec();
    for body in [
        &b"not json"[..],
        b"{",
        br#"{"model":null,"state":"s","questions":{"q":{"type":"noul"}}}"#,
        br#"{"model":["jev"],"state":"s","questions":{"q":{"type":"noul"}}}"#,
        br#"{"model":3,"state":"s","questions":{"q":{"type":"noul"}}}"#,
        br#"{"model":{"name":"jev"},"state":"s","questions":{"q":{"type":"noul"}}}"#,
    ] {
        let shown = String::from_utf8_lossy(body);
        assert!(
            conforms(&spec, "SystemOneRequest", body).is_err(),
            "{shown}"
        );
        let answered = refused(R_SYSTEMONE, SYSTEMONE, body);
        assert_eq!(
            answered.status,
            Some(422),
            "{shown}: a request validation failure"
        );
        assert!(answered.json_typed(), "{shown}");
        assert_eq!(
            conforms(&spec, "HTTPValidationError", &answered.body),
            Ok(()),
            "{shown}"
        );
    }
    // The empty name is a string the schema admits: the application refuses it, at 400.
    let empty = br#"{"model":"","state":"s","questions":{"q":{"type":"noul"}}}"#;
    assert_eq!(conforms(&spec, "SystemOneRequest", empty), Ok(()));
    let answered = refused(R_SYSTEMONE, SYSTEMONE, empty);
    assert_eq!(answered.status, Some(400));
    assert!(answered.json_typed());
    assert_eq!(
        conforms(&spec, "HTTPBadRequestError", &answered.body),
        Ok(())
    );
    // Core's refusals, in the documented shapes.
    let (_, question) = request_examples(&spec).swap_remove(0);
    for (status, schema) in [(400, "HTTPBadRequestError"), (422, "HTTPValidationError")] {
        let answered = exhausted(R_SYSTEMONE, SYSTEMONE, &question, status);
        assert_eq!(answered.status, Some(status as u16), "{schema}");
        assert!(answered.json_typed(), "{schema}");
        assert_eq!(conforms(&spec, schema, &answered.body), Ok(()), "{schema}");
    }
}

// ---------------------------------------------------------------------------------------------------
// jev: the multipart/form-data request (image parts).

const MULTIPART: [&str; 6] = [
    "paths",
    SYSTEMONE,
    "post",
    "requestBody",
    "content",
    "multipart/form-data",
];

/// The boundary the cases' forms are written with (RFC 2046 bchars, under 70).
const FORM_BOUNDARY: &str = "busbar-vendor-spec-7f3a";

/// The caller's document type for a form under [`FORM_BOUNDARY`].
fn form_type() -> String {
    format!("multipart/form-data; boundary={FORM_BOUNDARY}")
}

/// A form of `parts`, each `(name, content type, content)`, as an HTTP client writes it
/// (RFC 7578): each part opened by the boundary, its disposition and type, an empty line and its
/// content; the form closed by the boundary and `--`.
fn form(parts: &[(&str, Option<&str>, &[u8])]) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, content_type, content) in parts {
        body.extend_from_slice(format!("--{FORM_BOUNDARY}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"").as_bytes(),
        );
        if *name != "request" {
            body.extend_from_slice(format!("; filename=\"{name}.png\"").as_bytes());
        }
        body.extend_from_slice(b"\r\n");
        if let Some(content_type) = content_type {
            body.extend_from_slice(format!("Content-Type: {content_type}\r\n").as_bytes());
        }
        body.extend_from_slice(b"\r\n");
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{FORM_BOUNDARY}--\r\n").as_bytes());
    body
}

/// The spec's box request with its image sent as a part: `assets.photo.part` names the part.
const FORM_REQUEST: &[u8] = br#"{"model":"jev-preview","state":"photo","questions":{"red_rectangle":{"type":"box","instructions":"Locate the red rectangle."}},"assets":{"photo":{"type":"image","part":"photo-part"}}}"#;

/// An image part's bytes: binary, with a line break and dashes of its own, which a relay must
/// carry untouched.
const FORM_IMAGE: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\r\n--not-the-boundary\xff\x00";

fn form_headers(content_type: &str) -> [Pair<'_>; 2] {
    [
        Pair {
            name: Str::new("content-type"),
            value: Bytes::new(content_type.as_bytes()),
        },
        Pair {
            name: Str::new("TypeSafe-Danger-Zone-Images"),
            value: Bytes::new(b"true"),
        },
    ]
}

#[test]
fn jev_hook_projection_marks_the_conversation_incomplete_when_it_omits_attachments() {
    use busbar_plugin_sdk::fail::fact;

    let host = host();
    let port = host
        .open_plane("vendor-spec", b"{}")
        .expect("the plane opens");
    let document =
        br#"{"model":"jev-preview","state":"a short note","questions":{"q":{"type":"noul"}}}"#;
    let request_only = form(&[("request", Some("application/json"), document)]);
    let with_image = form(&[
        ("request", Some("application/json"), FORM_REQUEST),
        ("photo-part", Some("image/png"), FORM_IMAGE),
    ]);
    let form_type = form_type();
    for (content_type, body, expected_document, complete) in [
        ("application/json", &document[..], &document[..], 1),
        (form_type.as_str(), &request_only, &document[..], 1),
        (form_type.as_str(), &with_image, FORM_REQUEST, 0),
    ] {
        let headers = form_headers(content_type);
        let request = PlaneIn {
            flags: p::RQ_PROJECT,
            ..request(R_SYSTEMONE, SYSTEMONE, &headers)
        };
        let mut text_complete = None;
        let mut conversation = None;
        let _session = port
            .request(&request, body, &mut |out| match out {
                PlaneOut::Fact(fact::PJ_TEXT_COMPLETE, value) => {
                    // The pinned facade does not reexport FactRef, so check its exact Debug value.
                    text_complete = Some(format!("{value:?}"));
                }
                PlaneOut::Conversation(bytes) => conversation = Some(bytes.to_vec()),
                _ => {}
            })
            .expect("a request session");
        assert_eq!(text_complete, Some(format!("U({complete})")));
        let turn: Value =
            busbar_plugin_sdk::json::parse(&conversation.expect("a conversation")).unwrap();
        assert_eq!(
            turn["messages"][0]["content"].as_str(),
            Some(text(expected_document))
        );
    }
}

/// What the spec says of the form, as the pinned document says it: the JSON request is the first
/// part, named `request`, of type `application/json` and an instance of `SystemOneRequest`; every
/// other part is an image under a unique, non-empty name.
#[test]
fn vendor_spec_jev_multipart_is_the_published_form() {
    let spec = spec();
    let form = at(&spec, &MULTIPART);
    let schema = at(form, &["schema"]);
    let description = at(schema, &["description"]).as_str().expect("words");
    assert!(description.contains("The JSON request as the first part, named request"));
    assert!(description.contains("Every image part needs a unique, non-empty name"));
    assert_eq!(
        at(schema, &["required"]).as_array().map(|r| r.len()),
        Some(1)
    );
    assert_eq!(at(schema, &["required"])[0].as_str(), Some("request"));
    assert_eq!(
        at(schema, &["properties", "request", "contentSchema", "$ref"]).as_str(),
        Some("#/components/schemas/SystemOneRequest")
    );
    assert_eq!(
        at(form, &["encoding", "request", "contentType"]).as_str(),
        Some("application/json")
    );
    assert_eq!(
        at(schema, &["additionalProperties", "contentMediaType"]).as_str(),
        Some("image/*")
    );
    assert_eq!(conforms(&spec, "SystemOneRequest", FORM_REQUEST), Ok(()));
}

/// A form the spec admits is forwarded to `POST /v1/systemone` byte for byte, under the caller's
/// own document type (its boundary with it), and its answer bills as the JSON request's does.
#[test]
fn vendor_spec_jev_multipart_request_reaches_the_far_end_byte_for_byte() {
    let spec = spec();
    let body = form(&[
        ("request", Some("application/json"), FORM_REQUEST),
        ("photo-part", Some("image/png"), FORM_IMAGE),
    ]);
    let content_type = form_type();
    let headers = form_headers(&content_type);
    let answer = &answer_examples(&spec)[0].1;
    let (sent, answered) = exchange(
        &PlaneIn {
            flags: p::RQ_PROJECT,
            ..request(R_SYSTEMONE, SYSTEMONE, &headers)
        },
        &body,
        &target("jev", "jev-preview"),
        200,
        answer,
        64,
    );
    assert_eq!(sent.method, "POST");
    assert_eq!(sent.path, SYSTEMONE);
    assert_eq!(
        sent_header(&sent, "content-type"),
        Some(content_type.as_bytes()),
        "the far end reads the form under the caller's boundary"
    );
    let types = sent
        .headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case("content-type"))
        .count();
    assert_eq!(types, 1, "one document type");
    assert_eq!(
        sent_header(&sent, "TypeSafe-Danger-Zone-Images"),
        Some(&b"true"[..])
    );
    assert_eq!(sent.body, body, "byte for byte");
    assert_eq!(answered.status, Some(200));
    assert_eq!(&answered.body, answer, "relayed whole");
    let value: Value = busbar_plugin_sdk::json::parse(answer).expect("JSON");
    let tokens = |member: &str| at(&value, &["usage", member]).as_u64().expect("a count");
    assert_eq!(
        answered.usage,
        [
            ("input_tokens".to_owned(), tokens("input_tokens") * MICROS),
            ("output_tokens".to_owned(), tokens("output_tokens") * MICROS),
            ("request".to_owned(), MICROS),
        ]
    );
    assert_eq!(
        answered.unread,
        [busbar_plugin_sdk::records::ledger::LU_UNREADABLE],
        "no decision count: stated unread, never floored"
    );
}

/// The form's `model` is the request part's: name mapping changes it there alone, and every other
/// byte of the form (the image parts, the boundaries) reaches the far end as the caller sent it.
#[test]
fn vendor_spec_jev_multipart_name_mapping_changes_the_request_parts_model_alone() {
    let spec = spec();
    let body = form(&[
        ("request", Some("application/json"), FORM_REQUEST),
        ("photo-part", Some("image/png"), FORM_IMAGE),
    ]);
    let content_type = form_type();
    let headers = form_headers(&content_type);
    let (sent, _) = exchange(
        &request(R_SYSTEMONE, SYSTEMONE, &headers),
        &body,
        &target("jev", "jev-1.13.0"),
        200,
        &answer_examples(&spec)[0].1,
        64,
    );
    let mapped = String::from_utf8(FORM_REQUEST.to_vec())
        .expect("UTF-8")
        .replace(r#""model":"jev-preview""#, r#""model":"jev-1.13.0""#);
    assert_eq!(
        conforms(&spec, "SystemOneRequest", mapped.as_bytes()),
        Ok(())
    );
    let expected = form(&[
        ("request", Some("application/json"), mapped.as_bytes()),
        ("photo-part", Some("image/png"), FORM_IMAGE),
    ]);
    assert_eq!(sent.body, expected);
    assert_eq!(
        sent_header(&sent, "content-type"),
        Some(content_type.as_bytes())
    );
}

/// A form the spec does not admit is refused as the spec refuses a request it does not admit: 422,
/// an `HTTPValidationError`, `application/json`, before any far end is dialled.
#[test]
fn vendor_spec_jev_multipart_refusals_are_validation_errors() {
    let spec = spec();
    let json = Some("application/json");
    let png = Some("image/png");
    let unclosed = {
        let mut body = form(&[("request", json, FORM_REQUEST)]);
        let close = format!("--{FORM_BOUNDARY}--\r\n");
        body.truncate(body.len() - close.len());
        body
    };
    let cases: [(&str, String, Vec<u8>); 9] = [
        (
            "no boundary",
            "multipart/form-data".to_owned(),
            form(&[("request", json, FORM_REQUEST)]),
        ),
        (
            "request not first",
            form_type(),
            form(&[
                ("photo-part", png, FORM_IMAGE),
                ("request", json, FORM_REQUEST),
            ]),
        ),
        (
            "no request part",
            form_type(),
            form(&[("photo-part", png, FORM_IMAGE)]),
        ),
        (
            "two request parts",
            form_type(),
            form(&[
                ("request", json, FORM_REQUEST),
                ("request", json, FORM_REQUEST),
            ]),
        ),
        (
            "an image name twice",
            form_type(),
            form(&[
                ("request", json, FORM_REQUEST),
                ("photo-part", png, FORM_IMAGE),
                ("photo-part", png, FORM_IMAGE),
            ]),
        ),
        (
            "an empty image name",
            form_type(),
            form(&[("request", json, FORM_REQUEST), ("", png, FORM_IMAGE)]),
        ),
        (
            "a request part that is no JSON",
            form_type(),
            form(&[
                ("request", json, b"not json"),
                ("photo-part", png, FORM_IMAGE),
            ]),
        ),
        (
            "a request part of another type",
            form_type(),
            form(&[("request", Some("text/csv"), FORM_REQUEST)]),
        ),
        ("an unclosed form", form_type(), unclosed),
    ];
    for (case, content_type, body) in cases {
        let headers = form_headers(&content_type);
        let answered = refused_with(R_SYSTEMONE, SYSTEMONE, &headers, &body);
        assert_eq!(answered.status, Some(422), "{case}");
        assert!(answered.json_typed(), "{case}");
        assert_eq!(
            conforms(&spec, "HTTPValidationError", &answered.body),
            Ok(()),
            "{case}"
        );
    }
    // The request part names an empty model: a form the schema admits, refused by the application
    // at 400, as the JSON request is.
    let empty = br#"{"model":"","state":"s","questions":{"q":{"type":"noul"}}}"#;
    let content_type = form_type();
    let headers = form_headers(&content_type);
    let answered = refused_with(
        R_SYSTEMONE,
        SYSTEMONE,
        &headers,
        &form(&[("request", json, empty)]),
    );
    assert_eq!(answered.status, Some(400));
    assert_eq!(
        conforms(&spec, "HTTPBadRequestError", &answered.body),
        Ok(())
    );
}

// ---------------------------------------------------------------------------------------------------
// nanojev: NanoJev's server.

/// The request `check_server_contract.py` sends the server (one boolean question), as NanoJev's
/// `validate_request` admits it.
const NANOJEV_REQUEST: &[u8] =
    br#"{"states":[{"id":"a","state":"A","questions":{"q":{"type":"boolean","instructions":"Is A present?"}}}]}"#;

/// The source lines a nanojev case rests on, each present in the pinned source.
#[test]
fn vendor_spec_nanojev_sources_state_the_contract() {
    let server = text(NANOJEV_SERVER);
    for line in [
        "if urlparse(self.path).path!='/api/evaluate':",
        "self.send_json(404,{'error':'Unknown endpoint'});return",
        "self.send_json(400,{'error':str(exc)})",
        "self.send_json(500,{'error':'Local model inference failed; inspect the server process. No teacher fallback was used.'})",
        "def send(self, code, content, mime='application/json; charset=utf-8'):",
        "self.send_json(200,result)",
    ] {
        assert!(server.contains(line), "serve_decisions.py: {line}");
    }
    let predict = text(NANOJEV_PREDICT);
    for line in [
        r#"if not isinstance(payload, dict) or set(payload) != {"states"}:"#,
        r#"if not isinstance(state, dict) or set(state) != {"id", "state", "questions"}:"#,
        r#""states": len(states), "questions": len(examples),"#,
        r#""states": list(outputs.values()),"#,
    ] {
        assert!(predict.contains(line), "predict_toy_decisions.py: {line}");
    }
}

/// The request reaches `POST /api/evaluate` exactly as sent: the server admits no member but
/// `states`, so nothing (no `model`) may be added to it.
#[test]
fn vendor_spec_nanojev_request_reaches_the_far_end_as_sent() {
    let (sent, answered) = exchange(
        &request(R_EVALUATE, EVALUATE, &[]),
        NANOJEV_REQUEST,
        &target("nanojev", "nanojev-toy"),
        200,
        &nanojev_answer(&["a"], &["q"]),
        64,
    );
    assert_eq!(sent.method, "POST");
    assert_eq!(sent.path, EVALUATE);
    assert_eq!(
        sent_header(&sent, "content-type"),
        Some(&b"application/json"[..])
    );
    assert_eq!(sent.body, NANOJEV_REQUEST);
    assert_eq!(answered.status, Some(200));
}

/// An answer as `DecisionPredictor.predict` writes it for the requested state IDs.
fn nanojev_answer(ids: &[&str], labels: &[&str]) -> Vec<u8> {
    let states = ids.len();
    let questions = states * labels.len();
    let answers = labels.iter().map(|label| format!(
        r#""{label}":{{"type":"boolean","probabilities":{{"false":0.25,"true":0.75}},"p_true":0.75,"value":true}}"#
    )).collect::<Vec<_>>().join(",");
    let rows: Vec<_> = ids
        .iter()
        .map(|id| format!(r#"{{"id":"{id}","answers":{{{answers}}}}}"#))
        .collect();
    format!(
        r#"{{"schema_version":"openjev-toy-inference-v1","checkpoint":{{"directory":"/ckpt","base_model":"m","base_revision":"r","set_head":"none"}},"temperature":{{"value":1.0,"fitted_by_this_command":false,"note":"n"}},"execution":{{"device":"cuda:0","parameter_storage":"float32","precision":"bf16","forward_autocast":"bfloat16","states":{states},"questions":{questions},"candidate_paths":{paths},"forward_passes":1,"batch_questions_limit":"all","autoregressive_decode_steps":0,"prefix_sharing":false,"max_length":512,"disable_native_triton":false,"network_model_calls":0,"persistent_model_load_count":1,"inference_call_index":1,"server_evaluation_seconds":0.01}},"states":[{rows}]}}"#,
        paths = questions * 2,
        rows = rows.join(",")
    )
    .into_bytes()
}

/// A success is relayed whole and bills the states it evaluated (`execution.states`), with the
/// request fee.
#[test]
fn vendor_spec_nanojev_answer_bills_the_states_it_evaluated() {
    for ids in [&["a"][..], &["s0", "s1", "s2"]] {
        let rows: Vec<String> = ids
            .iter()
            .map(|id| {
                format!(
                    r#"{{"id":"{id}","state":"A","questions":{{"q":{{"type":"boolean","instructions":"Is A present?"}},"q2":{{"type":"boolean","instructions":"Is B present?"}}}}}}"#
                )
            })
            .collect();
        let caller = format!(r#"{{"states":[{}]}}"#, rows.join(","));
        let answer = nanojev_answer(ids, &["q", "q2"]);
        let (_, answered) = exchange(
            &request(R_EVALUATE, EVALUATE, &[]),
            caller.as_bytes(),
            &target("nanojev", "nanojev-toy"),
            200,
            &answer,
            11,
        );
        assert_eq!(answered.status, Some(200));
        assert_eq!(answered.body, answer, "relayed whole");
        assert_eq!(
            answered.usage,
            [
                ("decision".to_owned(), ids.len() as u64 * MICROS),
                ("request".to_owned(), MICROS),
            ]
        );
    }
}

/// The server's own refusals (`{"error": <words>}` at 400, 404 or 500) are relayed whole and bill
/// nothing.
#[test]
fn vendor_spec_nanojev_far_end_errors_relay_whole_and_bill_nothing() {
    for (status, answer) in [
        (400, r#"{"error":"Request must contain 1..2000000 bytes"}"#),
        (404, r#"{"error":"Unknown endpoint"}"#),
        (
            500,
            r#"{"error":"Local model inference failed; inspect the server process. No teacher fallback was used."}"#,
        ),
    ] {
        let (_, answered) = exchange(
            &request(R_EVALUATE, EVALUATE, &[]),
            NANOJEV_REQUEST,
            &target("nanojev", "nanojev-toy"),
            status,
            answer.as_bytes(),
            9,
        );
        assert_eq!(answered.status, Some(status as u16));
        assert_eq!(answered.body, answer.as_bytes(), "relayed whole");
        assert!(answered.usage.is_empty(), "a refusal bills nothing");
    }
}

/// The server's error document: an object whose one member, `error`, is the words.
fn nanojev_error_document(body: &[u8]) -> Result<(), String> {
    let value: Value = busbar_plugin_sdk::json::parse(body)
        .map_err(|e| format!("{}: no JSON ({e})", String::from_utf8_lossy(body)))?;
    let object = value
        .as_object()
        .ok_or_else(|| format!("{}: no object", String::from_utf8_lossy(body)))?;
    match (
        object.len(),
        value.get("error").and_then(JsonValueTrait::as_str),
    ) {
        (1, Some(_)) => Ok(()),
        _ => Err(format!(
            "{}: is not {{\"error\": <words>}}",
            String::from_utf8_lossy(body)
        )),
    }
}

/// What the plane refuses itself on the nanojev route, it refuses in the server's error document,
/// `application/json`: a body that is no JSON at 400 (the server's `json.loads` failure), and core's
/// refusals at their status.
#[test]
fn vendor_spec_nanojev_refusals_are_the_servers_error_document() {
    for body in [&b"{"[..], b"not json"] {
        let answered = refused(R_EVALUATE, EVALUATE, body);
        assert_eq!(answered.status, Some(400));
        assert!(answered.json_typed());
        assert_eq!(nanojev_error_document(&answered.body), Ok(()));
    }
    for status in [400, 401, 403, 404, 429, 500, 503] {
        let answered = exhausted(R_EVALUATE, EVALUATE, NANOJEV_REQUEST, status);
        assert_eq!(answered.status, Some(status as u16));
        assert!(answered.json_typed(), "{status}");
        assert_eq!(nanojev_error_document(&answered.body), Ok(()), "{status}");
    }
}

// ---------------------------------------------------------------------------------------------------
// gemini-decisions: Google's Decisions API.

/// Google's Decisions API overview, `https://aistudio.google.com/api-reference/decisions.md`, byte for
/// byte as served (fetched 19 Nov 2026).
const GOOGLE_OVERVIEW: &[u8] = include_bytes!("vendor_spec/google-decisions-overview.md");
const GOOGLE_OVERVIEW_SHA256: &str =
    "0d4bbd0532dd4cc789fa6794c22cce3ffe137c72ee67899f7412d719485f14fe";
/// The reference for `POST /v1beta/decisions` (request, response, data models),
/// `https://aistudio.google.com/api-reference/decisions/create-decision.md`, as served (19 Nov 2026).
const GOOGLE_CREATE: &[u8] = include_bytes!("vendor_spec/google-create-decision.md");
const GOOGLE_CREATE_SHA256: &str =
    "a6af23801151661fc197788d1dac4731b7843d604bada3a7551a9de0a3c504f6";
/// The guide, `https://aistudio.google.com/docs/decisions-api.md`, as served (19 Nov 2026): the limits
/// and the error document.
const GOOGLE_GUIDE: &[u8] = include_bytes!("vendor_spec/google-decisions-guide.md");
const GOOGLE_GUIDE_SHA256: &str =
    "1dcafa4be81f0e928ef72e38577e515b7b3689a50a1fc9b4ab52acf563fabede";

/// The plane's route id for the Gemini ingress (`dialect::ROUTES`), its path, the far end's path and
/// the one model the publication names.
const R_GEMINI: u32 = 4;
const GEMINI_INGRESS: &str = "/v1/decisions";
const GEMINI_EGRESS: &str = "/v1beta/decisions";
const GEMINI_MODEL: &str = "gemini-decision-1";
const GEMINI_DIALECT: &str = "gemini-decisions";

/// The JSON documents fenced as `json` in `section`, in order.
fn fenced_json(section: &str) -> Vec<Value> {
    let mut found = Vec::new();
    let mut open: Option<String> = None;
    for line in section.lines() {
        let line = line.trim();
        match open.take() {
            None => {
                if line == "```json" {
                    open = Some(String::new());
                }
            }
            Some(mut block) => {
                if line == "```" {
                    found.push(
                        busbar_plugin_sdk::json::parse_str(&block)
                            .expect("a published example is JSON"),
                    );
                } else {
                    block.push_str(line);
                    open = Some(block);
                }
            }
        }
    }
    found
}

/// The request bodies of the reference's `curl -d '...'` examples, in order.
fn published_requests() -> Vec<Value> {
    let mut found = Vec::new();
    let mut lines = text(GOOGLE_CREATE).lines();
    while let Some(line) = lines.next() {
        if let Some(first) = line.trim().strip_prefix("-d '") {
            let mut body = first.to_owned();
            for line in lines.by_ref() {
                if line.trim() == "}'" {
                    body.push('}');
                    break;
                }
                body.push_str(line.trim());
            }
            found.push(
                busbar_plugin_sdk::json::parse_str(&body).expect("a published request is JSON"),
            );
        }
    }
    found
}

/// The reference's example responses, in the order of its example requests.
fn published_answers() -> Vec<Value> {
    let reference = text(GOOGLE_CREATE);
    let from = reference
        .find("**Example response**")
        .expect("the reference has example responses");
    let to = reference
        .find("## Data Models")
        .expect("the reference has data models");
    fenced_json(&reference[from..to])
}

/// The guide's error document (an HTTP 400 from the input safety filters).
fn published_error() -> Value {
    let guide = text(GOOGLE_GUIDE);
    let from = guide
        .find("`image_safety`, or `content_blocked`):")
        .expect("the guide states its error document");
    fenced_json(&guide[from..]).swap_remove(0)
}

/// Every media MIME type the reference lists for images, audio and video.
fn published_mimes() -> Vec<String> {
    let mut found: Vec<String> = text(GOOGLE_CREATE)
        .lines()
        .filter_map(|line| line.trim().strip_prefix("- `"))
        .filter_map(|line| line.split_once("`:"))
        .map(|(mime, _)| mime)
        .filter(|mime| {
            ["image/", "audio/", "video/"]
                .iter()
                .any(|k| mime.starts_with(k))
        })
        .map(str::to_owned)
        .collect();
    found.sort();
    found.dedup();
    found
}

fn jstr(value: &str) -> String {
    busbar_plugin_sdk::json::to_string(value).expect("a string is JSON")
}

fn words(value: &Value) -> &str {
    value.as_str().expect("words")
}

/// The caller's request (the plane's own public shape: a `questions` array) for a published example
/// request: its input, its questions in order with their instructions, options and levels.
fn caller_request(published: &Value) -> Vec<u8> {
    let questions: Vec<String> = at(published, &["questions"])
        .as_object()
        .expect("questions are keyed")
        .iter()
        .map(|(key, question)| {
            let instructions = jstr(words(at(question, &["instructions"])));
            let name = jstr(key);
            match words(at(question, &["type"])) {
                "noul" => format!(
                    r#"{{"type":"predicate","name":{name},"instructions":{instructions}}}"#
                ),
                "choice" => {
                    let choices: Vec<String> = at(question, &["criteria"])
                        .as_object()
                        .expect("options are keyed")
                        .iter()
                        .map(|(value, description)| {
                            format!(
                                r#"{{"value":{},"description":{}}}"#,
                                jstr(value),
                                jstr(words(description))
                            )
                        })
                        .collect();
                    format!(
                        r#"{{"type":"choice","name":{name},"instructions":{instructions},"choices":[{}]}}"#,
                        choices.join(",")
                    )
                }
                "score" => {
                    let levels: Vec<String> = at(question, &["criteria"])
                        .as_array()
                        .expect("levels are listed")
                        .iter()
                        .map(|level| format!(r#"{{"label":{}}}"#, jstr(words(level))))
                        .collect();
                    format!(
                        r#"{{"type":"score","name":{name},"instructions":{instructions},"levels":[{}]}}"#,
                        levels.join(",")
                    )
                }
                other => panic!("the reference names question type {other}"),
            }
        })
        .collect();
    format!(
        r#"{{"model":"alias","input":{},"questions":[{}]}}"#,
        jstr(words(at(published, &["input"]))),
        questions.join(",")
    )
    .into_bytes()
}

/// A request, as the plane writes it to the far end of `model`, and whether the attempt was
/// declined (no request bytes written).
fn dial(body: &[u8], model: &str) -> (Sent, bool) {
    let host = host();
    let port = host
        .open_plane("vendor-spec", b"{}")
        .expect("the plane opens");
    let mut session = port
        .request(&request(R_GEMINI, GEMINI_INGRESS, &[]), body, &mut |_| {})
        .expect("the request is taken");
    let mut sent = Sent::default();
    let mut declined = false;
    port.upstream(
        &mut session,
        &target(GEMINI_DIALECT, model),
        &mut |out| match out {
            PlaneOut::UpMethod(value) => sent.method.push_str(value),
            PlaneOut::UpPath(value) => sent.path.push_str(value),
            PlaneOut::UpBody(value) => sent.body.extend_from_slice(value),
            PlaneOut::Header(name, value) => sent.headers.push((name.to_owned(), value.to_vec())),
            PlaneOut::Attempt { verdict, .. } => declined = verdict == p::ATT_DECLINE,
            _ => {}
        },
    )
    .expect("the attempt is answered");
    (sent, declined)
}

fn sent_json(sent: &Sent) -> Value {
    busbar_plugin_sdk::json::parse(&sent.body).expect("the plane writes JSON")
}

fn members_within(value: &Value, allowed: &[&str], here: &str) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("{here}: is no object"))?;
    for (name, _) in object.iter() {
        if !allowed.contains(&name) {
            return Err(format!("{here}.{name}: is not published"));
        }
    }
    Ok(())
}

/// Whether `sent` is a request the reference admits: only its three members; the model it names;
/// the input as text or content blocks (`text`, or `image`, `audio`, `video` with `data` and a
/// published `mime_type`); the questions keyed `[A-Za-z0-9_-]{1,64}`, each a `noul` (no criteria),
/// a `choice` (2 to 255 keyed options of 1 to 128 characters) or a `score` (2 to 255 non-empty
/// levels) with its instructions.
fn google_request_shape(sent: &Value, mimes: &[String]) -> Result<(), String> {
    members_within(sent, &["model", "input", "questions"], "request")?;
    if sent.get("model").and_then(JsonValueTrait::as_str) != Some(GEMINI_MODEL) {
        return Err("request.model: is not the published model".to_owned());
    }
    let input = sent.get("input").ok_or("request.input: is required")?;
    if !input.is_str() {
        let parts = input
            .as_array()
            .ok_or("request.input: is no text or list")?;
        if parts.is_empty() {
            return Err("request.input: is empty".to_owned());
        }
        for part in parts.iter() {
            let kind = part
                .get("type")
                .and_then(JsonValueTrait::as_str)
                .ok_or("input part: no type")?;
            match kind {
                "text" => {
                    members_within(part, &["type", "text"], "input text")?;
                    if part.get("text").and_then(JsonValueTrait::as_str).is_none() {
                        return Err("input text: no text".to_owned());
                    }
                }
                "image" | "audio" | "video" => {
                    members_within(part, &["type", "data", "mime_type"], "input media")?;
                    let mime = part
                        .get("mime_type")
                        .and_then(JsonValueTrait::as_str)
                        .ok_or("input media: no mime_type")?;
                    if !mimes.iter().any(|m| m == mime) || !mime.starts_with(&format!("{kind}/")) {
                        return Err(format!("input media: {mime} is no published {kind} type"));
                    }
                    if part
                        .get("data")
                        .and_then(JsonValueTrait::as_str)
                        .is_none_or(str::is_empty)
                    {
                        return Err("input media: no data".to_owned());
                    }
                }
                other => return Err(format!("input part: {other} is not published")),
            }
        }
    }
    let questions = sent
        .get("questions")
        .and_then(|v| v.as_object())
        .ok_or("request.questions: is no object")?;
    if questions.is_empty() || questions.len() > 1000 {
        return Err("request.questions: 1 to 1,000 questions".to_owned());
    }
    for (key, question) in questions.iter() {
        let keyed = (1..=64).contains(&key.len())
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !keyed {
            return Err(format!(
                "question key {key:?}: is not [A-Za-z0-9_-]{{1,64}}"
            ));
        }
        members_within(question, &["type", "instructions", "criteria"], key)?;
        if question
            .get("instructions")
            .and_then(JsonValueTrait::as_str)
            .is_none_or(str::is_empty)
        {
            return Err(format!("{key}: instructions are required"));
        }
        let criteria = question.get("criteria");
        match question.get("type").and_then(JsonValueTrait::as_str) {
            Some("noul") => {
                if criteria.is_some() {
                    return Err(format!("{key}: a noul carries no criteria here"));
                }
            }
            Some("choice") => {
                let options = criteria
                    .and_then(|v| v.as_object())
                    .ok_or_else(|| format!("{key}: choice criteria are keyed options"))?;
                if !(2..=255).contains(&options.len()) {
                    return Err(format!("{key}: 2 to 255 options"));
                }
                for (option, description) in options.iter() {
                    if !(1..=128).contains(&option.chars().count()) || !description.is_str() {
                        return Err(format!("{key}.{option}: is no published option"));
                    }
                }
            }
            Some("score") => {
                let levels = criteria
                    .and_then(|v| v.as_array())
                    .ok_or_else(|| format!("{key}: score criteria are a list"))?;
                if !(2..=255).contains(&levels.len())
                    || levels.iter().any(|l| l.as_str().is_none_or(str::is_empty))
                {
                    return Err(format!("{key}: 2 to 255 non-empty levels"));
                }
            }
            _ => return Err(format!("{key}: type is none of noul, choice, score")),
        }
    }
    Ok(())
}

/// The pinned text lines the cases below rest on, and the publications' digests.
#[test]
fn vendor_spec_gemini_documents_are_the_pinned_publications() {
    assert_eq!(sha256_hex(GOOGLE_OVERVIEW), GOOGLE_OVERVIEW_SHA256);
    assert_eq!(sha256_hex(GOOGLE_CREATE), GOOGLE_CREATE_SHA256);
    assert_eq!(sha256_hex(GOOGLE_GUIDE), GOOGLE_GUIDE_SHA256);
    for line in ["# Gemini Decisions API", "`/v1beta/decisions`"] {
        assert!(text(GOOGLE_OVERVIEW).contains(line), "overview: {line}");
    }
    for line in [
        "# Creating a decision",
        "`https://generativelanguage.googleapis.com/v1beta/decisions`",
        "**model**: {% mark %}required{% /mark %} `string`",
        "**questions**: {% mark %}required{% /mark %} `object`",
        "The decision questions to evaluate, keyed by caller-defined unique question identifiers (at least 1 question).",
        "Output only. Decision answers keyed by the question identifiers from `questions`.",
        "**total_input_tokens**: `integer`",
        "\"model\": \"gemini-decision-1\",",
    ] {
        assert!(text(GOOGLE_CREATE).contains(line), "reference: {line}");
    }
    for line in [
        "| Questions per request | 1 to 1,000",
        "| Options per choice question | 2 to 255 |",
        "| Levels per score question | 2 to 255 non-empty strings",
        "| Question key | 1 to 64 ASCII characters matching `[A-Za-z0-9_-]+` |",
        "| Option key | 1 to 128 characters",
        "Only input tokens are billed",
        "`400 Bad Request` error instead of `answers`",
        "(`safety`, `prohibited_content`, `blocklist`,",
        "`image_safety`, or `content_blocked`)",
    ] {
        assert!(text(GOOGLE_GUIDE).contains(line), "guide: {line}");
    }
    assert_eq!(
        published_requests().len(),
        4,
        "noul, choice, score, multiple"
    );
    assert_eq!(
        published_answers().len(),
        4,
        "noul, choice, score, multiple"
    );
    let mimes = published_mimes();
    let kinds = |k: &str| mimes.iter().filter(|m| m.starts_with(k)).count();
    assert_eq!(
        (kinds("image/"), kinds("audio/"), kinds("video/")),
        (8, 13, 9)
    );
}

/// The checker has teeth: what the reference does not admit, it refuses.
#[test]
fn vendor_spec_gemini_shape_checker_refuses_what_the_reference_refuses() {
    let mimes = published_mimes();
    let ok = br#"{"model":"gemini-decision-1","input":[{"type":"text","text":"t"},{"type":"image","data":"AAAA","mime_type":"image/png"}],"questions":{"q":{"instructions":"i","type":"noul"}}}"#;
    let parsed = |body: &[u8]| -> Value { busbar_plugin_sdk::json::parse(body).expect("JSON") };
    assert_eq!(google_request_shape(&parsed(ok), &mimes), Ok(()));
    for refused in [
        &br#"{"model":"gemini-decision-2","input":"t","questions":{"q":{"instructions":"i","type":"noul"}}}"#[..],
        br#"{"model":"gemini-decision-1","input":"t","questions":{"q":{"instructions":"i","type":"noul"}},"extra":1}"#,
        br#"{"model":"gemini-decision-1","input":"t","questions":{}}"#,
        br#"{"model":"gemini-decision-1","input":"t","questions":{"q q":{"instructions":"i","type":"noul"}}}"#,
        br#"{"model":"gemini-decision-1","input":"t","questions":{"q":{"instructions":"i","type":"noul","criteria":{"a":"b"}}}}"#,
        br#"{"model":"gemini-decision-1","input":"t","questions":{"q":{"instructions":"i","type":"choice","criteria":{"a":"b"}}}}"#,
        br#"{"model":"gemini-decision-1","input":"t","questions":{"q":{"instructions":"i","type":"score","criteria":["a"]}}}"#,
        br#"{"model":"gemini-decision-1","input":[{"type":"image","data":"AAAA","mime_type":"image/svg+xml"}],"questions":{"q":{"instructions":"i","type":"noul"}}}"#,
        br#"{"model":"gemini-decision-1","input":"t","questions":{"q":{"type":"noul"}}}"#,
    ] {
        assert!(
            google_request_shape(&parsed(refused), &mimes).is_err(),
            "{}",
            String::from_utf8_lossy(refused)
        );
    }
}

/// The request the plane writes for each example request the reference gives is a request the
/// reference admits, and carries the caller's input, questions, instructions, options and levels.
#[test]
fn vendor_spec_gemini_egress_request_is_the_published_shape() {
    let mimes = published_mimes();
    for published in published_requests() {
        let caller = caller_request(&published);
        let (sent, declined) = dial(&caller, GEMINI_MODEL);
        assert!(!declined, "the attempt is written");
        assert_eq!(sent.method, "POST");
        assert_eq!(sent.path, GEMINI_EGRESS);
        assert_eq!(
            sent_header(&sent, "content-type"),
            Some(&b"application/json"[..])
        );
        let far = sent_json(&sent);
        assert_eq!(google_request_shape(&far, &mimes), Ok(()));
        assert_eq!(at(&far, &["model"]).as_str(), Some(GEMINI_MODEL));
        let input = at(&far, &["input"]);
        assert!(
            same(
                input,
                &busbar_plugin_sdk::json::parse_str::<Value>(&format!(
                    r#"[{{"type":"text","text":{}}}]"#,
                    jstr(words(at(&published, &["input"])))
                ))
                .expect("JSON")
            ),
            "the caller's input is one text part"
        );
        let wanted = at(&published, &["questions"]).as_object().expect("keyed");
        let written = at(&far, &["questions"]).as_object().expect("keyed");
        assert_eq!(written.len(), wanted.len());
        for ((_, want), (id, got)) in wanted.iter().zip(written.iter()) {
            assert_eq!(
                at(got, &["type"]).as_str(),
                at(want, &["type"]).as_str(),
                "{id}"
            );
            assert!(
                same(at(got, &["instructions"]), at(want, &["instructions"])),
                "{id}: the instructions are the caller's"
            );
            match words(at(want, &["type"])) {
                "choice" => {
                    let wanted = at(want, &["criteria"]).as_object().expect("options");
                    let written = at(got, &["criteria"]).as_object().expect("options");
                    assert_eq!(written.len(), wanted.len(), "{id}: option count");
                    for ((value, description), (_, text)) in wanted.iter().zip(written.iter()) {
                        let option: Value =
                            busbar_plugin_sdk::json::parse_str(words(text)).expect("JSON");
                        assert_eq!(at(&option, &["value"]).as_str(), Some(value), "{id}");
                        assert_eq!(
                            at(&option, &["description"]).as_str(),
                            description.as_str(),
                            "{id}"
                        );
                    }
                }
                "score" => {
                    let wanted = at(want, &["criteria"]).as_array().expect("levels");
                    let written = at(got, &["criteria"]).as_array().expect("levels");
                    assert_eq!(written.len(), wanted.len(), "{id}: level count");
                    for (level, text) in wanted.iter().zip(written.iter()) {
                        let label: Value =
                            busbar_plugin_sdk::json::parse_str(words(text)).expect("JSON");
                        assert_eq!(at(&label, &["label"]).as_str(), level.as_str(), "{id}");
                    }
                }
                _ => {}
            }
        }
    }
}

/// Every media type the reference lists is carried to the far end as the content block it
/// publishes (`type`, `mime_type`, `data`).
#[test]
fn vendor_spec_gemini_every_published_media_type_is_carried() {
    let mimes = published_mimes();
    for mime in &mimes {
        let kind = mime.split_once('/').expect("a media type").0;
        let question = r#"[{"type":"predicate","instructions":"Check"}]"#;
        let body = match kind {
            "image" => format!(
                r#"{{"model":"alias","input":[{{"type":"message","role":"user","content":[{{"type":"input_text","text":"Evidence"}},{{"type":"input_image","image_url":"data:{mime};base64,AAAA"}}]}}],"questions":{question}}}"#
            ),
            "audio" => format!(
                r#"{{"model":"alias","input":"Evidence","audio":[{{"content_type":"{mime}","base64":"AAAA"}}],"questions":{question}}}"#
            ),
            _ => format!(
                r#"{{"model":"alias","input":"Evidence","videos":[{{"content_type":"{mime}","base64":"AAAA"}}],"questions":{question}}}"#
            ),
        };
        let (sent, declined) = dial(body.as_bytes(), GEMINI_MODEL);
        assert!(!declined, "{mime}: the attempt is written");
        let far = sent_json(&sent);
        assert_eq!(google_request_shape(&far, &mimes), Ok(()), "{mime}");
        let parts = at(&far, &["input"]).as_array().expect("parts");
        assert_eq!(parts.len(), 2, "{mime}");
        let text = parts.iter().next().expect("a text part");
        assert_eq!(at(text, &["type"]).as_str(), Some("text"), "{mime}");
        assert_eq!(at(text, &["text"]).as_str(), Some("Evidence"), "{mime}");
        let media = parts.iter().last().expect("a part");
        assert_eq!(at(media, &["type"]).as_str(), Some(kind), "{mime}");
        assert_eq!(at(media, &["mime_type"]).as_str(), Some(mime.as_str()));
        assert_eq!(at(media, &["data"]).as_str(), Some("AAAA"), "{mime}");
    }
}

#[test]
fn vendor_spec_gemini_emits_canonical_media_types() {
    let body = br#"{"model":"alias","input":[{"type":"message","role":"user","content":[{"type":"input_image","image_url":"\u0044aTa:ImAgE\/PNG;BaSe64\u002cAQ=="}]}],"audio":[{"content_type":"AuDiO\/WAV","base64":"\/w\u003d="}],"questions":[{"type":"predicate","instructions":"Check"}]}"#;
    let (sent, declined) = dial(body, GEMINI_MODEL);
    assert!(!declined, "the attempt is written");
    let far = sent_json(&sent);
    let mimes = published_mimes();
    assert_eq!(google_request_shape(&far, &mimes), Ok(()));
    let parts = at(&far, &["input"]).as_array().expect("parts");
    let expected = [
        ("image", "image/png", "AQ=="),
        ("audio", "audio/wav", "/w=="),
    ];
    assert_eq!(parts.len(), expected.len());
    for (part, (kind, mime, data)) in parts.iter().zip(expected) {
        assert_eq!(at(part, &["type"]).as_str(), Some(kind));
        assert_eq!(at(part, &["mime_type"]).as_str(), Some(mime));
        assert_eq!(at(part, &["data"]).as_str(), Some(data));
    }
}

/// The answer's identifiers are the request's: `published`'s question and option names, as the plane
/// wrote them to the far end (`far`), in `answer`.
fn rekey(published: &Value, far: &Value, answer: &Value) -> Vec<u8> {
    let mut text = busbar_plugin_sdk::json::to_string(answer).expect("JSON");
    let names = at(published, &["questions"]).as_object().expect("keyed");
    let ids = at(far, &["questions"]).as_object().expect("keyed");
    for ((name, want), (id, got)) in names.iter().zip(ids.iter()) {
        text = text.replace(&format!("\"{name}\""), &format!("\"{id}\""));
        if want.get("type").and_then(|v| v.as_str()) != Some("choice") {
            continue;
        }
        if let Some(options) = want.get("criteria").and_then(|v| v.as_object()) {
            let written = at(got, &["criteria"]).as_object().expect("options");
            for ((option, _), (option_id, _)) in options.iter().zip(written.iter()) {
                text = text.replace(&format!("\"{option}\""), &format!("\"{option_id}\""));
            }
        }
    }
    text.into_bytes()
}

/// Every example answer the reference gives relays to the caller (the plane's own answer shape,
/// carrying the published values) and bills the usage its `usage` object states: the input and
/// output tokens, as reported. An answer that states no usage bills nothing.
#[test]
fn vendor_spec_gemini_published_answers_relay_and_bill_the_stated_usage() {
    let requests = published_requests();
    let answers = published_answers();
    assert_eq!(requests.len(), answers.len());
    for (published, answer) in requests.iter().zip(&answers) {
        let caller = caller_request(published);
        let (sent, _) = dial(&caller, GEMINI_MODEL);
        let reply = rekey(published, &sent_json(&sent), answer);
        for cut in [7, reply.len()] {
            let (_, answered) = exchange(
                &request(R_GEMINI, GEMINI_INGRESS, &[]),
                &caller,
                &target(GEMINI_DIALECT, GEMINI_MODEL),
                200,
                &reply,
                cut,
            );
            assert_eq!(answered.status, Some(200));
            assert!(answered.json_typed());
            let served: Value = busbar_plugin_sdk::json::parse(&answered.body).expect("JSON");
            let questions = at(published, &["questions"]).as_object().expect("keyed");
            let given = at(&served, &["answers"]).as_array().expect("a list");
            assert_eq!(given.len(), questions.len());
            for (got, (name, question)) in given.iter().zip(questions.iter()) {
                let want = at(answer, &["answers", name]);
                assert_eq!(at(got, &["name"]).as_str(), Some(name));
                match words(at(question, &["type"])) {
                    "noul" => {
                        assert_eq!(at(got, &["type"]).as_str(), Some("predicate"));
                        assert!(same(at(got, &["probability"]), at(want, &["noul"])));
                    }
                    "choice" => {
                        assert_eq!(at(got, &["type"]).as_str(), Some("choice"));
                        assert_eq!(
                            at(got, &["choice"]).as_str(),
                            at(want, &["choice"]).as_str()
                        );
                        assert!(same(at(got, &["confidence"]), at(want, &["confidence"])));
                        let options = at(question, &["criteria"]).as_object().expect("options");
                        let chances = at(got, &["probabilities"]).as_array().expect("a list");
                        assert_eq!(chances.len(), options.len());
                        for (chance, (option, _)) in chances.iter().zip(options.iter()) {
                            assert_eq!(at(chance, &["value"]).as_str(), Some(option));
                            assert!(same(
                                at(chance, &["probability"]),
                                at(want, &["probabilities", option])
                            ));
                        }
                    }
                    _ => {
                        assert_eq!(at(got, &["type"]).as_str(), Some("score"));
                        assert!(same(at(got, &["score"]), at(want, &["score"])));
                        assert!(same(at(got, &["confidence"]), at(want, &["confidence"])));
                        let levels = at(question, &["criteria"]).as_array().expect("levels");
                        let chances = at(got, &["probabilities"]).as_array().expect("a list");
                        assert_eq!(chances.len(), levels.len());
                        for (at_level, (chance, level)) in
                            chances.iter().zip(levels.iter()).enumerate()
                        {
                            assert_eq!(at(chance, &["value"]).as_u64(), Some(at_level as u64));
                            assert_eq!(at(chance, &["label"]).as_str(), level.as_str());
                            assert!(same(
                                at(chance, &["probability"]),
                                at(want, &["probabilities", &at_level.to_string()])
                            ));
                        }
                    }
                }
            }
            match answer.get("usage") {
                Some(usage) => {
                    let tokens = |member: &str| at(usage, &[member]).as_u64().expect("a count");
                    assert_eq!(
                        answered.usage,
                        [
                            (
                                "input_tokens".to_owned(),
                                tokens("total_input_tokens") * MICROS
                            ),
                            (
                                "output_tokens".to_owned(),
                                tokens("total_output_tokens") * MICROS
                            ),
                        ]
                    );
                    assert_eq!(
                        at(&served, &["usage", "input_tokens"]).as_u64(),
                        Some(tokens("total_input_tokens"))
                    );
                }
                None => assert!(
                    answered.usage.is_empty(),
                    "an answer that states no usage bills nothing"
                ),
            }
        }
    }
}

/// The guide's error document, with each code it lists, reaches the OpenAI caller as OpenAI's error
/// object under its status, its code and words unchanged, and bills nothing.
#[test]
fn vendor_spec_gemini_published_error_reaches_the_caller_as_its_error_and_bills_nothing() {
    let document = published_error();
    assert_eq!(at(&document, &["error", "code"]).as_str(), Some("safety"));
    assert!(at(&document, &["error", "message"]).is_str());
    let question = caller_request(&published_requests()[0]);
    let published = busbar_plugin_sdk::json::to_string(&document).expect("JSON");
    for code in [
        "safety",
        "prohibited_content",
        "blocklist",
        "image_safety",
        "content_blocked",
    ] {
        assert!(text(GOOGLE_GUIDE).contains(&format!("`{code}`")), "{code}");
        let error = published
            .replace("\"safety\"", &format!("\"{code}\""))
            .into_bytes();
        let (_, answered) = exchange(
            &request(R_GEMINI, GEMINI_INGRESS, &[]),
            &question,
            &target(GEMINI_DIALECT, GEMINI_MODEL),
            400,
            &error,
            5,
        );
        assert_eq!(answered.status, Some(400), "{code}");
        // The OpenAI caller reads OpenAI's error object, never Google's envelope: the guide's code
        // and words unchanged under its status.
        assert_eq!(openai_error_document(&answered.body), Ok(()), "{code}");
        let body: Value =
            busbar_plugin_sdk::json::parse(&answered.body).expect("a JSON error document");
        assert_eq!(at(&body, &["error", "code"]).as_str(), Some(code));
        assert_eq!(
            at(&body, &["error", "message"]).as_str(),
            at(&document, &["error", "message"]).as_str(),
            "{code}"
        );
        assert_eq!(
            at(&body, &["error", "type"]).as_str(),
            Some("invalid_request_error")
        );
        assert!(answered.usage.is_empty(), "{code}: a refusal bills nothing");
    }
}

/// A blocked prompt (`prompt_feedback.block_reason`, no answers) receives a bounded local 502.
#[test]
fn vendor_spec_gemini_a_blocked_prompt_is_not_served_as_an_answer() {
    assert!(text(GOOGLE_CREATE).contains("`answers` is empty."));
    let caller = caller_request(&published_requests()[0]);
    let blocked = br#"{"answers":{},"prompt_feedback":{"block_reason":"safety"}}"#;
    let (_, answered) = exchange(
        &request(R_GEMINI, GEMINI_INGRESS, &[]),
        &caller,
        &target(GEMINI_DIALECT, GEMINI_MODEL),
        200,
        blocked,
        9,
    );
    assert_eq!(answered.status, Some(502));
    assert!(answered.json_typed());
    assert!(
        answered.body.len() <= 4 * 1024 * 1024,
        "the error fits the Decisions reply limit"
    );
    assert_eq!(openai_error_document(&answered.body), Ok(()));
    let body: Value =
        busbar_plugin_sdk::json::parse(&answered.body).expect("a JSON error document");
    assert_eq!(at(&body, &["error", "type"]).as_str(), Some("server_error"));
    assert_eq!(
        at(&body, &["error", "code"]).as_str(),
        Some("decision_request_refused")
    );
    assert!(at(&body, &["error", "message"])
        .as_str()
        .is_some_and(|message| !message.is_empty()));
    assert!(at(&body, &["error", "param"]).is_null());
    assert!(body.get("answers").is_none());
    assert!(answered.usage.is_empty());
}

/// A model other than the one the publication names is refused before any far end is dialled: the
/// attempt is declined with no request bytes, and the plane answers 400 naming the model.
#[test]
fn vendor_spec_gemini_another_model_is_refused_before_dialling() {
    assert!(text(GOOGLE_CREATE).contains("\"model\": \"gemini-decision-1\","));
    let caller = caller_request(&published_requests()[0]);
    for model in [
        "gemini-decision-2",
        "Gemini-Decision-1",
        "gemini-decision-1-latest",
        "",
    ] {
        let host = host();
        let port = host
            .open_plane("vendor-spec", b"{}")
            .expect("the plane opens");
        let mut session = port
            .request(
                &request(R_GEMINI, GEMINI_INGRESS, &[]),
                &caller,
                &mut |_| {},
            )
            .expect("the request is taken");
        let mut declined = false;
        port.upstream(
            &mut session,
            &target(GEMINI_DIALECT, model),
            &mut |out| match out {
                PlaneOut::Attempt { verdict, .. } => declined = verdict == p::ATT_DECLINE,
                _ => panic!("{model}: a refused attempt writes no request bytes"),
            },
        )
        .expect("the attempt is answered");
        assert!(declined, "{model}");
        let mut refusal = Reply::new();
        refusal
            .put_pod_tail(
                p::tag::REFUSAL,
                &p::RefusalRec {
                    status: 503,
                    code: 0,
                },
                b"exhausted",
            )
            .expect("a refusal record");
        let mut answered = Answered::default();
        port.piece(
            &mut session,
            p::FROM_CORE,
            0,
            p::P_EXHAUSTED,
            refusal.as_bytes(),
            &mut |out| answered.take(out),
        )
        .expect("the refusal is rendered");
        assert_eq!(answered.status, Some(400), "{model}");
        let body = String::from_utf8_lossy(&answered.body);
        assert!(
            body.contains("requires upstream model gemini-decision-1"),
            "{model}: {body}"
        );
        assert!(answered.usage.is_empty(), "{model}");
        port.end(session, &mut |out| answered.take(out))
            .expect("the request ends");
    }
}

// ---------------------------------------------------------------------------------------------------
// openai-decisions: OpenAI's Decisions API, relayed on its own wire.

/// OpenAI's API reference for `POST /v1/decisions` ("Create a decision"),
/// `https://developers.openai.com/api/reference/resources/decisions/methods/create/index.md`, byte for
/// byte as served (fetched 19 Nov 2026).
const OPENAI_REFERENCE: &[u8] = include_bytes!("vendor_spec/openai-create-decision.md");
const OPENAI_REFERENCE_SHA256: &str =
    "624096819a0a4f9d5a376c16be7682bee9840ee87b079718dd56218397d13e20";
/// OpenAI's Decisions guide, `https://developers.openai.com/api/docs/guides/decisions.md`, as served
/// (19 Nov 2026): availability, prompt caching and pricing.
const OPENAI_GUIDE: &[u8] = include_bytes!("vendor_spec/openai-decisions-guide.md");
const OPENAI_GUIDE_SHA256: &str =
    "3d282231608c4572f36d00be32f116db599f8e434551a88d0cb027c608aaeb35";

/// The machine-readable source, recorded and not vendored (4.3 MB): openai/openai-openapi
/// `openapi.yaml` at this commit, with this SHA-256 (path `/decisions`, `createDecision`, schemas
/// `DecisionRequest` and `DecisionResponse`).
const OPENAI_OPENAPI_COMMIT: &str = "e99195aefbcd2a8480982ffecbf1b6b5bd14df70";
const OPENAI_OPENAPI_SHA256: &str =
    "2ab3e1c1c16ebdeec6b253414270799ce8fa7eaaa7e49112b72d5c658cb0401a";
/// `components.schemas.Error` of that document, lines 51610 to 51631, verbatim. The `/decisions`
/// operation states only its 200 answer; its error document is the API-wide `ErrorResponse` (lines
/// 51652 to 51658: one required member, `error`, an `Error`).
const OPENAI_ERROR_SCHEMA: &str = r##"    Error:
      type: object
      properties:
        code:
          anyOf:
            - type: string
            - type: "null"
        message:
          type: string
        param:
          anyOf:
            - type: string
            - type: "null"
        type:
          type: string
        misalignment:
          $ref: "#/components/schemas/MisalignmentErrorDetailsResource"
      required:
        - type
        - message
        - param
        - code
"##;

/// OpenAI's wire arrives on route 4 (`dialect::ROUTES`) at its own path; the far-end dialect's word; the
/// one model the reference names.
const R_DECISIONS: u32 = 4;
const OPENAI_PATH: &str = "/v1/decisions";
const OPENAI_DIALECT: &str = "openai-decisions";
const OPENAI_MODEL: &str = "gpt-6-luna";

/// The members [`OPENAI_ERROR_SCHEMA`] requires, in its order.
fn openai_error_required() -> Vec<&'static str> {
    OPENAI_ERROR_SCHEMA
        .split_once("      required:\n")
        .expect("the schema states its required members")
        .1
        .lines()
        .filter_map(|line| line.trim().strip_prefix("- "))
        .collect()
}

/// Whether `body` is an `ErrorResponse`: an `error` object carrying every member the `Error` schema
/// requires, `type` and `message` strings, `param` and `code` each a string or `null`.
fn openai_error_document(body: &[u8]) -> Result<(), String> {
    let document: Value = busbar_plugin_sdk::json::parse(body)
        .map_err(|e| format!("{}: no JSON ({e})", String::from_utf8_lossy(body)))?;
    let error = document
        .get("error")
        .ok_or("ErrorResponse.error is required")?;
    for member in openai_error_required() {
        let value = error
            .get(member)
            .ok_or_else(|| format!("Error.{member} is required"))?;
        let fits = match member {
            "type" | "message" => value.is_str(),
            _ => value.is_str() || value.is_null(),
        };
        if !fits {
            return Err(format!("Error.{member} is no {member} the schema admits"));
        }
    }
    Ok(())
}

/// The request body of the reference's `curl` example, byte for byte as printed.
fn openai_published_request() -> &'static [u8] {
    let reference = text(OPENAI_REFERENCE);
    let from = reference
        .find("-d '")
        .expect("the reference has a curl example")
        + "-d '".len();
    let to = from
        + reference[from..]
            .find('\'')
            .expect("the curl body is quoted");
    &OPENAI_REFERENCE[from..to]
}

/// The reference's response example, byte for byte as printed.
fn openai_published_answer() -> &'static [u8] {
    let reference = text(OPENAI_REFERENCE);
    let section = reference
        .find("#### Response example")
        .expect("the reference has a response example");
    let from = section
        + reference[section..]
            .find("```json\n")
            .expect("the answer is fenced")
        + "```json\n".len();
    let to = from + reference[from..].find("\n```").expect("the fence closes");
    &OPENAI_REFERENCE[from..to]
}

/// [`openai_published_answer`] with `from` written as `to` (once; `from` must be there).
fn openai_answer_with(from: &str, to: &str) -> Vec<u8> {
    let answer = text(openai_published_answer());
    assert!(answer.contains(from), "the published answer has {from}");
    answer.replacen(from, to, 1).into_bytes()
}

/// An `openai-decisions` member of `model`, at the base path `base`.
fn openai_member<'a>(model: &'a str, base: &'a str) -> TargetIn<'a> {
    TargetIn {
        base_path: base,
        ..target(OPENAI_DIALECT, model)
    }
}

/// The input and output tokens a unit bills, as reported, and nothing else.
fn openai_tokens(input: u64, output: u64) -> Vec<(String, u64)> {
    // A zero count states no LEDGER row.
    [("input_tokens", input), ("output_tokens", output)]
        .into_iter()
        .filter(|(_, n)| *n != 0)
        .map(|(class, n)| (class.to_owned(), n * MICROS))
        .collect()
}

/// What one unit on OpenAI's wire came to: what the far end was sent, what the caller was answered,
/// the ATTEMPT verdicts and the audit rows `(action, resource)` the plane stated.
#[derive(Default)]
struct OpenAiUnit {
    sent: Sent,
    answered: Answered,
    attempts: Vec<u32>,
    audits: Vec<(String, String)>,
}

impl OpenAiUnit {
    fn take(&mut self, out: PlaneOut<'_>) {
        match out {
            PlaneOut::Attempt { verdict, .. } => self.attempts.push(verdict),
            PlaneOut::Audit {
                action, resource, ..
            } => self.audits.push((action.to_owned(), resource.to_owned())),
            other => self.answered.take(other),
        }
    }
}

/// One unit per answer in `answers`, all through ONE opened instance: the caller's `body` on OpenAI's
/// wire, the attempt at `member`, and the far end's answer (`status`, the head `fields` after its
/// document type, the answer in pieces of `cut` bytes); with the WARN lines the instance logged.
fn openai_units(
    body: &[u8],
    member: &TargetIn<'_>,
    status: u32,
    fields: &[(&str, &[u8])],
    answers: &[&[u8]],
    cut: usize,
) -> (Vec<OpenAiUnit>, Vec<String>) {
    let host = host();
    let port = host
        .open_plane("vendor-spec", b"{}")
        .expect("the plane opens");
    let mut units = Vec::new();
    for answer in answers {
        let mut unit = OpenAiUnit::default();
        let mut session = port
            .request(&request(R_DECISIONS, OPENAI_PATH, &[]), body, &mut |out| {
                unit.take(out)
            })
            .expect("the request is taken");
        assert_eq!(
            unit.answered.status, None,
            "a request the reference admits is forwarded"
        );
        let mut sent = Sent::default();
        port.upstream(&mut session, member, &mut |out| match out {
            PlaneOut::UpMethod(value) => sent.method.push_str(value),
            PlaneOut::UpPath(value) => sent.path.push_str(value),
            PlaneOut::UpBody(value) => sent.body.extend_from_slice(value),
            PlaneOut::Header(name, value) => sent.headers.push((name.to_owned(), value.to_vec())),
            other => unit.take(other),
        })
        .expect("the attempt is answered");
        unit.sent = sent;
        assert!(
            !unit.attempts.contains(&p::ATT_DECLINE),
            "the {OPENAI_DIALECT} member is dialled, not declined"
        );
        let mut head = Reply::new();
        head.put_pod(
            tag::H_STATUS,
            &U32Rec {
                value: status,
                _r: 0,
            },
        )
        .expect("a status");
        head.put_pair(tag::PAIR, "content-type", b"application/json")
            .expect("a document type");
        for &(name, value) in fields {
            head.put_pair(tag::PAIR, name, value).expect("a field");
        }
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            p::P_HEAD,
            head.as_bytes(),
            &mut |out| unit.take(out),
        )
        .expect("the head is read");
        for piece in answer.chunks(cut.max(1)) {
            port.piece(
                &mut session,
                p::FROM_UPSTREAM,
                0,
                p::P_BODY,
                piece,
                &mut |out| unit.take(out),
            )
            .expect("a piece is read");
        }
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            p::P_END,
            &[],
            &mut |out| unit.take(out),
        )
        .expect("the answer ends");
        port.end(session, &mut |out| unit.take(out))
            .expect("the request ends");
        units.push(unit);
    }
    let warns = host
        .logs()
        .into_iter()
        .filter(|line| line.level == 2)
        .map(|line| line.message)
        .collect();
    (units, warns)
}

/// The pinned text the cases below rest on, and the publications' digests.
#[test]
fn vendor_spec_openai_documents_are_the_pinned_publications() {
    assert_eq!(sha256_hex(OPENAI_REFERENCE), OPENAI_REFERENCE_SHA256);
    assert_eq!(sha256_hex(OPENAI_GUIDE), OPENAI_GUIDE_SHA256);
    assert_eq!(OPENAI_OPENAPI_COMMIT.len(), 40, "a whole commit id");
    assert_eq!(OPENAI_OPENAPI_SHA256.len(), 64, "a whole digest");
    for line in [
        "## Create a decision",
        "**post** `/decisions`",
        "The model to use. Only `gpt-6-luna` is supported.",
        "`minItems: 1`, `maxItems: 400`",
        "Answers in question order. Any question can return a refusal instead of an answer; other questions can still receive answers.",
        "- `input_tokens: integer`",
        "- `output_tokens: integer`",
        "- `total_tokens: integer`",
        "curl https://api.openai.com/v1/decisions \\",
        "-H \"Authorization: Bearer $OPENAI_API_KEY\" \\",
        "#### Response example",
    ] {
        assert!(text(OPENAI_REFERENCE).contains(line), "reference: {line}");
    }
    for line in [
        "# Decisions",
        "The Decisions API is now generally available.",
        "Both counts are included in `usage.input_tokens`; don't add them to that total.",
        "Output tokens are not charged.",
    ] {
        assert!(text(OPENAI_GUIDE).contains(line), "guide: {line}");
    }
    assert_eq!(
        openai_error_required(),
        ["type", "message", "param", "code"]
    );
    let published: Value =
        busbar_plugin_sdk::json::parse(openai_published_request()).expect("the curl body is JSON");
    assert_eq!(at(&published, &["model"]).as_str(), Some(OPENAI_MODEL));
    let answer: Value = busbar_plugin_sdk::json::parse(openai_published_answer())
        .expect("the example answer is JSON");
    assert_eq!(at(&answer, &["usage", "input_tokens"]).as_u64(), Some(42));
    assert_eq!(at(&answer, &["usage", "output_tokens"]).as_u64(), Some(0));
}

/// The reference's `curl` request reaches the far end at `POST <base>/v1/decisions` byte for byte: the
/// only edit is the member's model written over the caller's `model`. The credential is never the
/// plane's to write: core presents the provider entry's `auth`.
#[test]
fn vendor_spec_openai_published_request_reaches_the_far_end_with_only_the_model_spliced() {
    let published = openai_published_request();
    let spelled = r#""model": "gpt-6-luna""#;
    assert!(
        text(published).contains(spelled),
        "the curl body names {spelled}"
    );
    let aliased = text(published)
        .replacen(spelled, r#""model": "decide""#, 1)
        .into_bytes();
    for (caller, base) in [(published.to_vec(), ""), (aliased, "/edge")] {
        let (units, _) = openai_units(
            &caller,
            &openai_member(OPENAI_MODEL, base),
            200,
            &[],
            &[openai_published_answer()],
            64,
        );
        let sent = &units[0].sent;
        assert_eq!(sent.method, "POST");
        assert_eq!(sent.path, format!("{base}{OPENAI_PATH}"));
        assert_eq!(
            sent_header(sent, "content-type"),
            Some(&b"application/json"[..])
        );
        assert_eq!(
            sent_header(sent, "authorization"),
            None,
            "the credential is core's, never the plane's"
        );
        assert_eq!(
            sent.body, published,
            "the published bytes, the model spliced"
        );
    }
}

/// A request carrying every optional member and input item the reference lists (prompt caching, the
/// safety identifier, JSON input, every message role, function and custom tool calls and outputs,
/// images in question instructions, typed choice values, described levels) is relayed as sent, never
/// refused by a local subset.
#[test]
fn vendor_spec_openai_every_optional_member_the_reference_lists_is_relayed() {
    for line in [
        "- `prompt_cache_key: optional string or null`",
        "- `prompt_cache_options: optional object { mode, ttl }  or null`",
        "- `safety_identifier: optional string or null`",
        "`DecisionInputText object { text, type, prompt_cache_breakpoint }`",
        "`DecisionInputImage object { image_url, type, detail, prompt_cache_breakpoint }`",
        "`DecisionInputJSON object { data, type }`",
        "`DecisionInputDeveloperMessage object { content, role, type }`",
        "`DecisionInputSystemMessage object { content, role, type }`",
        "`DecisionInputAssistantMessage object { content, role, phase, type }`",
        "`FunctionCall object { arguments, call_id, name, 4 more }`",
        "`FunctionCallOutput object { call_id, output, type, 2 more }`",
        "`CustomToolCall object { call_id, input, name, 4 more }`",
        "`CustomToolCallOutput object { call_id, output, type, 2 more }`",
        "`DecisionQuestionInputImage object { image_url, type, detail }`",
        "Choice values are typed: a string and a boolean with the same text are distinct.",
        "- `levels: array of object { label, description }`",
    ] {
        assert!(text(OPENAI_REFERENCE).contains(line), "reference: {line}");
    }
    let body = br#"{"model":"gpt-6-luna","input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"Inspect the order.","prompt_cache_breakpoint":{"mode":"explicit"}},{"type":"input_image","image_url":"data:image/png;base64,AAAA","detail":"original","prompt_cache_breakpoint":null},{"type":"input_json","data":{"order":{"id":7,"items":[1,2]}}}]},{"type":"message","role":"developer","content":[{"type":"input_text","text":"Be strict."}]},{"type":"message","role":"system","content":"Policy text."},{"type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"Checked."},{"type":"refusal","refusal":"No."}]},{"type":"function_call","call_id":"call_1","name":"lookup.order","arguments":"{\"id\":7}","id":"fc_1","namespace":"orders","status":"completed"},{"type":"function_call_output","call_id":"call_1","output":[{"type":"input_text","text":"shipped"},{"type":"input_image","image_url":"https://example.com/box.png","detail":"low"}],"id":null,"status":"completed"},{"type":"custom_tool_call","call_id":"call_2","name":"grep","input":"damage","id":"ct_1","namespace":"tools","status":"completed"},{"type":"custom_tool_call_output","call_id":"call_2","output":"no match","status":"incomplete"}],"questions":[{"type":"predicate","name":"damaged","instructions":[{"type":"input_text","text":"Is it damaged?"},{"type":"input_image","image_url":"data:image/png;base64,AAAA","detail":"high"},{"type":"input_json","data":[{"part":"screen"}]}]},{"type":"choice","name":"refund","instructions":"Refund?","choices":[{"value":true,"description":"Yes"},{"value":"true","description":"The text true"},{"value":false}]},{"type":"score","name":"severity","instructions":"How severe?","levels":[{"label":"low","description":"Cosmetic"},{"label":"high"}]}],"prompt_cache_key":"orders-v1","prompt_cache_options":{"mode":"explicit","ttl":"30m"},"safety_identifier":"user-4f2a"}"#;
    let (units, _) = openai_units(
        body,
        &openai_member(OPENAI_MODEL, ""),
        200,
        &[],
        &[openai_published_answer()],
        64,
    );
    assert_eq!(units[0].sent.body, body, "relayed as sent");
    assert_eq!(units[0].answered.status, Some(200));
}

/// The reference's example answer is relayed whole, and bills what its `usage` states: 42 input
/// tokens and 0 output tokens, as reported; no decision count, no request fee, no floor.
#[test]
fn vendor_spec_openai_published_answer_relays_whole_and_bills_its_tokens() {
    let answer = openai_published_answer();
    for cut in [7, answer.len()] {
        let (units, warns) = openai_units(
            openai_published_request(),
            &openai_member(OPENAI_MODEL, ""),
            200,
            &[],
            &[answer],
            cut,
        );
        let unit = &units[0];
        assert_eq!(unit.answered.status, Some(200));
        assert!(unit.answered.json_typed());
        assert_eq!(unit.answered.body, answer, "relayed whole");
        assert_eq!(unit.answered.usage, openai_tokens(42, 0));
        assert!(unit.audits.is_empty() && unit.attempts.is_empty());
        assert!(warns.is_empty(), "{warns:?}");
    }
}

/// A question the model declines is answered `type: "refusal"` inside a 200: the answer is relayed as
/// it is and bills its usage.
#[test]
fn vendor_spec_openai_an_answer_holding_a_refusal_relays_as_200() {
    for line in [
        "`Refusal object { name, type }`",
        "A refusal has `type: \"refusal\"` and the question's `name`, or `null` if it was unnamed.",
    ] {
        assert!(text(OPENAI_REFERENCE).contains(line), "reference: {line}");
    }
    let answer = openai_answer_with(
        r#"{"type": "predicate", "name": "damaged", "probability": 0.95}"#,
        r#"{"type": "refusal", "name": "damaged"}"#,
    );
    let (units, _) = openai_units(
        openai_published_request(),
        &openai_member(OPENAI_MODEL, ""),
        200,
        &[],
        &[answer.as_slice()],
        9,
    );
    assert_eq!(units[0].answered.status, Some(200));
    assert_eq!(units[0].answered.body, answer, "relayed whole");
    assert_eq!(units[0].answered.usage, openai_tokens(42, 0));
}

/// Cache reads and writes are already inside `usage.input_tokens` (the guide), so they bill nothing
/// extra; `total_tokens` and the `*_details` members bill nothing, and a count named like a top-level
/// one inside them is never read as it.
#[test]
fn vendor_spec_openai_cache_and_detail_tokens_bill_nothing_extra() {
    assert!(text(OPENAI_GUIDE).contains(
        "Both counts are included in `usage.input_tokens`; don't add them to that total."
    ));
    let details = r#""input_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 0}"#;
    let reasoning = r#""output_tokens_details": {"reasoning_tokens": 0}"#;
    let answers = [
        openai_answer_with(
            details,
            r#""input_tokens_details": {"cached_tokens": 30, "cache_write_tokens": 12}"#,
        ),
        openai_answer_with(
            reasoning,
            r#""output_tokens_details": {"reasoning_tokens": 5}"#,
        ),
        openai_answer_with(
            details,
            r#""input_tokens_details": {"input_tokens": 9999, "cached_tokens": 30}"#,
        ),
        openai_answer_with(
            reasoning,
            r#""output_tokens_details": {"output_tokens": 7}"#,
        ),
        openai_answer_with(r#""total_tokens": 42"#, r#""total_tokens": 1000"#),
    ];
    for answer in &answers {
        let (units, _) = openai_units(
            openai_published_request(),
            &openai_member(OPENAI_MODEL, ""),
            200,
            &[],
            &[answer.as_slice()],
            5,
        );
        let shown = String::from_utf8_lossy(answer);
        assert_eq!(units[0].answered.body, *answer, "{shown}");
        assert_eq!(units[0].answered.usage, openai_tokens(42, 0), "{shown}");
        assert!(units[0].audits.is_empty(), "{shown}");
    }
}

/// The schema's range admits a negative count, and a count must be an exact non-negative integer: an
/// `input_tokens` that is negative, fractional, `null` or a string bills nothing (no floor stands in
/// for it), the answer still relays whole, the plane writes the audit row `usage.count_refused` naming
/// the member, and the instance warns once for that member however often it recurs. An absent count
/// also bills nothing and warns, with no audit row: nothing was refused.
#[test]
fn vendor_spec_openai_an_unreadable_input_count_bills_nothing_and_is_audited() {
    assert!(text(OPENAI_REFERENCE)
        .contains("`format: int64`, `minimum: -2147483648`, `maximum: 2147483647`"));
    let pointer = "/usage/input_tokens";
    // The output count read is zero: a zero states no LEDGER row, so nothing is billed.
    let output_only: Vec<(String, u64)> = Vec::new();
    for value in ["-1", "42.5", "null", "\"42\""] {
        let answer = openai_answer_with(
            r#""input_tokens": 42,"#,
            &format!(r#""input_tokens": {value},"#),
        );
        let (units, warns) = openai_units(
            openai_published_request(),
            &openai_member(OPENAI_MODEL, ""),
            200,
            &[],
            &[answer.as_slice(), answer.as_slice()],
            5,
        );
        for unit in &units {
            assert_eq!(unit.answered.status, Some(200), "{value}");
            assert_eq!(unit.answered.body, answer, "{value}: relayed whole");
            assert_eq!(
                unit.answered.usage, output_only,
                "{value}: the count bills nothing"
            );
            assert_eq!(
                unit.answered.unread,
                [busbar_plugin_sdk::records::ledger::LU_UNREADABLE],
                "{value}: usage the plane cannot read is one USAGE_UNREAD, stated once"
            );
            assert_eq!(
                unit.audits,
                [("usage.count_refused".to_owned(), pointer.to_owned())],
                "{value}"
            );
        }
        let warned = warns.iter().filter(|w| w.contains(pointer)).count();
        assert_eq!(warned, 1, "{value}: warned once for the member: {warns:?}");
    }
    let absent = openai_answer_with(r#""input_tokens": 42,"#, "");
    let (units, warns) = openai_units(
        openai_published_request(),
        &openai_member(OPENAI_MODEL, ""),
        200,
        &[],
        &[absent.as_slice()],
        5,
    );
    assert_eq!(units[0].answered.body, absent, "relayed whole");
    assert_eq!(
        units[0].answered.usage, output_only,
        "an absent count bills nothing"
    );
    assert_eq!(
        units[0].answered.unread,
        [busbar_plugin_sdk::records::ledger::LU_UNREADABLE],
        "an absent count is a gap: stated USAGE_UNREAD, never inferred"
    );
    assert!(units[0].audits.is_empty(), "nothing present was refused");
    assert_eq!(warns.iter().filter(|w| w.contains(pointer)).count(), 1);
}

#[test]
fn vendor_spec_openai_usage_audits_the_refused_token_count() {
    for (usage, refused) in [
        (
            r#"{"output_tokens":"unknown"}"#,
            Some("/usage/output_tokens"),
        ),
        (r#"{"total_tokens":"unknown","output_tokens":0}"#, None),
    ] {
        let answer = format!(r#"{{"usage":{usage}}}"#);
        let (units, _) = openai_units(
            openai_published_request(),
            &openai_member(OPENAI_MODEL, ""),
            200,
            &[],
            &[answer.as_bytes()],
            5,
        );
        let audits: Vec<_> = refused
            .into_iter()
            .map(|pointer| ("usage.count_refused".to_owned(), pointer.to_owned()))
            .collect();
        for unit in units {
            assert_eq!(unit.audits, audits, "{usage}");
        }
    }
}

/// A far end's 429 is relayed whole under its status with its `Retry-After`, is not retried here (the
/// plane states ATT_RELAY) and bills nothing.
#[test]
fn vendor_spec_openai_a_429_relays_with_its_retry_after() {
    let error = br#"{"error":{"message":"Rate limit reached for gpt-6-luna.","type":"requests","param":null,"code":"rate_limit_exceeded"}}"#;
    assert_eq!(openai_error_document(error), Ok(()));
    let (units, _) = openai_units(
        openai_published_request(),
        &openai_member(OPENAI_MODEL, ""),
        429,
        &[("retry-after", &b"20"[..])],
        &[&error[..]],
        5,
    );
    let unit = &units[0];
    assert_eq!(unit.answered.status, Some(429));
    assert_eq!(unit.answered.body, error, "relayed whole");
    let retry = unit
        .answered
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
        .map(|(_, value)| value.as_slice());
    assert_eq!(retry, Some(&b"20"[..]), "the wait reaches the caller");
    assert_eq!(unit.attempts, [p::ATT_RELAY], "relayed, not retried");
    assert!(unit.answered.usage.is_empty(), "a refusal bills nothing");
}

#[test]
fn vendor_spec_openai_cut_audits_a_completed_invalid_measurement() {
    let harness = host();
    let port = harness.open_plane("cut-usage", b"{}").unwrap();
    let mut unit = OpenAiUnit::default();
    let mut session = port
        .request(
            &request(R_DECISIONS, OPENAI_PATH, &[]),
            openai_published_request(),
            &mut |item| unit.take(item),
        )
        .unwrap();
    port.upstream(
        &mut session,
        &openai_member(OPENAI_MODEL, ""),
        &mut |item| unit.take(item),
    )
    .unwrap();
    let mut head = Reply::new();
    head.put_pod(tag::H_STATUS, &U32Rec { value: 200, _r: 0 })
        .unwrap();
    for (flag, bytes) in [
        (p::P_HEAD, head.as_bytes()),
        (
            p::P_BODY,
            br#"{"usage":{"input_tokens":"invalid","output_tokens":3},"remaining":"#,
        ),
        (p::P_ERROR, &[][..]),
    ] {
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            flag,
            bytes,
            &mut |item| unit.take(item),
        )
        .unwrap();
    }
    port.end(session, &mut |item| unit.take(item)).unwrap();
    assert_eq!(
        unit.audits,
        [(
            "usage.count_refused".to_owned(),
            "/usage/input_tokens".to_owned()
        )]
    );
    assert_eq!(
        unit.answered.usage,
        [("output_tokens".to_owned(), 3 * MICROS)]
    );
    assert_eq!(
        unit.answered.unread,
        [busbar_plugin_sdk::records::ledger::LU_TRUNCATED],
        "a cut answer's refused count is stated truncated, once, never also unreadable"
    );
}

/// One unit whose far end answers `status` and is CUT (its last piece flagged P_ERROR) after `body`:
/// the caller's `question` on `route` at `path`, the attempt at `member`.
fn cut_unit(
    route: u32,
    path: &str,
    question: &[u8],
    member: &TargetIn<'_>,
    status: u32,
    body: &[u8],
) -> OpenAiUnit {
    let harness = host();
    let port = harness
        .open_plane("vendor-spec", b"{}")
        .expect("the plane opens");
    let mut unit = OpenAiUnit::default();
    let mut session = port
        .request(&request(route, path, &[]), question, &mut |out| {
            unit.take(out)
        })
        .expect("the request is taken");
    port.upstream(&mut session, member, &mut |out| unit.take(out))
        .expect("the attempt is written");
    let mut head = Reply::new();
    head.put_pod(
        tag::H_STATUS,
        &U32Rec {
            value: status,
            _r: 0,
        },
    )
    .expect("a status");
    head.put_pair(tag::PAIR, "content-type", b"application/json")
        .expect("a document type");
    for (flag, bytes) in [
        (p::P_HEAD, head.as_bytes()),
        (p::P_BODY, body),
        (p::P_ERROR, &[][..]),
    ] {
        port.piece(&mut session, p::FROM_UPSTREAM, 0, flag, bytes, &mut |out| {
            unit.take(out)
        })
        .expect("a piece is read");
    }
    port.end(session, &mut |out| unit.take(out))
        .expect("the request ends");
    unit
}

/// INTERFACE-MOVE d1 (money): a CUT answer states the counts it read whole, and the count the cut hid
/// as ONE USAGE_UNREAD = UR_TRUNCATED, never a silent zero. A cut success whose billed count was not
/// read whole (legacy: the decision count, or a token member begun and not finished at the cut (c1);
/// native: a billed token member) states it; a cut success
/// that read its billed counts whole, or a cut non-success, states none. A cut answer bills no fee.
#[test]
fn vendor_spec_a_cut_answer_states_the_count_it_hid_as_truncated() {
    type Billed = Vec<(String, u64)>;
    let (_, question) = request_examples(&spec()).swap_remove(0);
    let jev = target("jev", "jev-latest");
    let openai = openai_member(OPENAI_MODEL, "");
    let tokens = |input: Option<u64>, output: Option<u64>| {
        let mut usage = Vec::new();
        // A zero count states no LEDGER row.
        if let Some(input) = input.filter(|n| *n != 0) {
            usage.push(("input_tokens".to_owned(), input * MICROS));
        }
        if let Some(output) = output.filter(|n| *n != 0) {
            usage.push(("output_tokens".to_owned(), output * MICROS));
        }
        usage
    };
    let cases: [(&str, u32, &[u8], Billed, &[u8]); 8] = [
        (
            "legacy success cut before its decision count",
            200,
            br#"{"usage":{"input_tokens":4,"output_tokens":2,"uni"#,
            tokens(Some(4), Some(2)),
            &[busbar_plugin_sdk::records::ledger::LU_TRUNCATED],
        ),
        (
            "legacy success cut inside its decision count",
            200,
            br#"{"usage":{"input_tokens":4,"units":3"#,
            tokens(Some(4), None),
            &[busbar_plugin_sdk::records::ledger::LU_TRUNCATED],
        ),
        (
            "legacy success cut after its decision count",
            200,
            br#"{"usage":{"units":3,"input_tokens":4,"#,
            vec![
                ("decision".to_owned(), 3 * MICROS),
                ("input_tokens".to_owned(), 4 * MICROS),
            ],
            &[],
        ),
        (
            "legacy success cut inside a token count after its decision count",
            200,
            br#"{"usage":{"units":3,"input_tokens":4"#,
            vec![("decision".to_owned(), 3 * MICROS)],
            &[busbar_plugin_sdk::records::ledger::LU_TRUNCATED],
        ),
        (
            "legacy failure cut",
            500,
            br#"{"usage":{"input_tokens":4,"#,
            Vec::new(),
            &[],
        ),
        (
            "legacy error answer cut",
            200,
            br#"{"error":{"code":"x"},"usage":{"input_tokens":4,"#,
            Vec::new(),
            &[],
        ),
        (
            "native success cut before its output tokens",
            200,
            br#"{"usage":{"input_tokens":5,"outp"#,
            tokens(Some(5), None),
            &[busbar_plugin_sdk::records::ledger::LU_TRUNCATED],
        ),
        (
            "native success cut after its billed tokens",
            200,
            br#"{"usage":{"input_tokens":5,"output_tokens":3},"rem"#,
            tokens(Some(5), Some(3)),
            &[],
        ),
    ];
    for (name, status, body, usage, unread) in cases {
        let native = name.starts_with("native");
        let unit = if native {
            cut_unit(
                R_DECISIONS,
                OPENAI_PATH,
                openai_published_request(),
                &openai,
                status,
                body,
            )
        } else {
            cut_unit(R_SYSTEMONE, SYSTEMONE, &question, &jev, status, body)
        };
        assert_eq!(
            unit.answered.usage, usage,
            "{name}: the counts read whole, no fee"
        );
        assert_eq!(unit.answered.unread, unread, "{name}");
    }
}

/// Native 401 and 405 replies carry their status-specific fields in provider order.
#[test]
fn vendor_spec_openai_relays_status_specific_fields() {
    let error = br#"{"error":{"message":"Method Not Allowed"}}"#;
    let fields: &[(&str, &[u8])] = &[
        ("Allow", b"GET, HEAD"),
        ("Www-Authenticate", b"Bearer"),
        ("WWW-Authenticate", b"Basic"),
        ("x-provider-detail", b"internal"),
        ("allow", b""),
        ("ALLOW", b"POST"),
    ];
    for (status, fields, expected) in [
        (
            405,
            fields,
            &[&b"GET, HEAD"[..], &b""[..], &b"POST"[..]][..],
        ),
        (405, &[][..], &[][..]),
        (401, fields, &[&b"Bearer"[..], &b"Basic"[..]][..]),
        (400, fields, &[][..]),
    ] {
        let (units, _) = openai_units(
            openai_published_request(),
            &openai_member(OPENAI_MODEL, ""),
            status,
            fields,
            &[error.as_slice()],
            5,
        );
        let answer = &units[0].answered;
        assert_eq!(answer.status.map(u32::from), Some(status));
        assert_eq!(answer.body, error);
        let field = if status == 401 {
            "www-authenticate"
        } else {
            "allow"
        };
        let values: Vec<_> = answer
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(field))
            .map(|(_, value)| value.as_slice())
            .collect();
        assert_eq!(values, expected);
        assert_eq!(answer.headers.len(), expected.len() + 1);
        assert!(answer.json_typed());
    }
}

/// A far end's 400 `ErrorResponse` is relayed whole and bills nothing.
#[test]
fn vendor_spec_openai_a_400_error_response_relays_whole_and_bills_nothing() {
    let error = br#"{"error":{"message":"Invalid type for 'questions': expected an array of questions.","type":"invalid_request_error","param":"questions","code":"invalid_type"}}"#;
    assert_eq!(openai_error_document(error), Ok(()));
    let (units, _) = openai_units(
        openai_published_request(),
        &openai_member(OPENAI_MODEL, ""),
        400,
        &[],
        &[&error[..]],
        5,
    );
    let unit = &units[0];
    assert_eq!(unit.answered.status, Some(400));
    assert_eq!(unit.answered.body, error, "relayed whole");
    assert_eq!(unit.attempts, [p::ATT_RELAY], "relayed, not retried");
    assert!(unit.answered.usage.is_empty(), "a refusal bills nothing");
}

/// OpenAI's endpoint takes OpenAI's wire alone: a Jev request (`/v1/systemone`) or a NanoJev one
/// (`/api/evaluate`) bound for an `openai-decisions` member is declined before dialling, with no
/// request bytes, and the caller reads 400 in its own dialect's envelope.
#[test]
fn vendor_spec_openai_other_wires_to_an_openai_member_are_declined_before_dialling() {
    assert!(text(OPENAI_REFERENCE).contains("**post** `/decisions`"));
    let (_, jev) = request_examples(&spec()).swap_remove(0);
    for (route, path, body) in [
        (R_SYSTEMONE, SYSTEMONE, jev),
        (R_EVALUATE, EVALUATE, NANOJEV_REQUEST.to_vec()),
    ] {
        let host = host();
        let port = host
            .open_plane("vendor-spec", b"{}")
            .expect("the plane opens");
        let mut session = port
            .request(&request(route, path, &[]), &body, &mut |_| {})
            .expect("the request is taken");
        let mut declined = false;
        port.upstream(
            &mut session,
            &target(OPENAI_DIALECT, OPENAI_MODEL),
            &mut |out| match out {
                PlaneOut::Attempt { verdict, .. } => declined = verdict == p::ATT_DECLINE,
                _ => panic!("{path}: a declined attempt writes no request bytes"),
            },
        )
        .expect("the attempt is answered");
        assert!(declined, "{path}");
        let mut refusal = Reply::new();
        refusal
            .put_pod_tail(
                p::tag::REFUSAL,
                &p::RefusalRec {
                    status: 503,
                    code: 0,
                },
                b"exhausted",
            )
            .expect("a refusal record");
        let mut answered = Answered::default();
        port.piece(
            &mut session,
            p::FROM_CORE,
            0,
            p::P_EXHAUSTED,
            refusal.as_bytes(),
            &mut |out| answered.take(out),
        )
        .expect("the refusal is rendered");
        assert_eq!(answered.status, Some(400), "{path}");
        assert!(answered.json_typed(), "{path}");
        if route == R_SYSTEMONE {
            assert_eq!(
                conforms(&spec(), "HTTPBadRequestError", &answered.body),
                Ok(())
            );
        } else {
            assert_eq!(nanojev_error_document(&answered.body), Ok(()));
        }
        assert!(answered.usage.is_empty(), "{path}");
        port.end(session, &mut |out| answered.take(out))
            .expect("the request ends");
    }
}

/// Busbar's own refusals on OpenAI's wire are `ErrorResponse` documents: an `error` carrying the four
/// members the pinned `Error` schema requires (`type`, `message`, `param`, `code`).
#[test]
fn vendor_spec_openai_local_refusals_carry_the_error_schemas_four_members() {
    assert_eq!(
        openai_error_required(),
        ["type", "message", "param", "code"]
    );
    let question = r#""questions":[{"type":"predicate","instructions":"Damaged?"}]"#;
    let cases = [
        (400, refused(R_DECISIONS, OPENAI_PATH, b"not json")),
        (
            400,
            refused(
                R_DECISIONS,
                OPENAI_PATH,
                format!(r#"{{"model":3,"input":"x",{question}}}"#).as_bytes(),
            ),
        ),
        (
            400,
            refused(
                R_DECISIONS,
                OPENAI_PATH,
                format!(r#"{{"input":"x",{question}}}"#).as_bytes(),
            ),
        ),
        (
            429,
            exhausted(R_DECISIONS, OPENAI_PATH, openai_published_request(), 429),
        ),
        (
            503,
            exhausted(R_DECISIONS, OPENAI_PATH, openai_published_request(), 503),
        ),
    ];
    for (status, answered) in cases {
        let shown = String::from_utf8_lossy(&answered.body);
        assert_eq!(answered.status, Some(status), "{shown}");
        assert!(answered.json_typed(), "{shown}");
        assert_eq!(openai_error_document(&answered.body), Ok(()), "{shown}");
        assert!(answered.usage.is_empty(), "{shown}");
    }
}

/// PRE-CHECK (DD.3 item 1): core builds a provider catalog only for an admitted plane image that states
/// D_PROVIDER_SCHEMA (core's `descriptors`, `crates/busbar/src/root/min3_provider_plan.rs`), and a
/// provider's `protocol` resolves only to a word such an image declares. The dropped-in decisions image
/// states one, closed (an entry carries core's keys alone), beside every word it speaks, so a provider
/// naming `openai-decisions` (or `jev`, `nanojev`, `gemini-decisions`) resolves to it.
#[test]
fn vendor_spec_openai_a_dropped_in_image_states_its_provider_schema() {
    let harness = host();
    let identity = harness.identity();
    let schemas: Vec<&str> = harness
        .registry()
        .provider_schemas()
        .into_iter()
        .filter(|(image, _)| *image == identity)
        .map(|(_, schema)| schema)
        .collect();
    assert_eq!(
        schemas.len(),
        1,
        "the image states one D_PROVIDER_SCHEMA, so core builds it a provider catalog"
    );
    let schema: Value = busbar_plugin_sdk::json::parse_str(schemas[0]).expect("the schema is JSON");
    assert_eq!(
        at(&schema, &["additionalProperties"]).as_bool(),
        Some(false),
        "closed: a decisions entry carries core's keys alone"
    );
    let described = harness
        .registry()
        .described(identity)
        .expect("the admitted image has a describe");
    let words: Vec<&str> = described.paths(p::tag::D_PROVIDER_PROTOCOL).collect();
    for word in ["jev", "nanojev", "gemini-decisions", OPENAI_DIALECT] {
        assert!(words.contains(&word), "{word} is declared: {words:?}");
    }
}

/// The plane's listing route id at TypeSafe's `/v1/models`.
const R_MODELS: u32 = 6;

/// `GET /v1/models`: the spec answers it `ModelMetadataList`, and the listing this plane renders over
/// the members core lists for the caller is an instance of it, the spec's own example included.
#[test]
fn vendor_spec_jev_models_listing_is_the_published_model_metadata_list() {
    let spec = spec();
    assert_eq!(
        at(
            &spec,
            &[
                "paths",
                "/v1/models",
                "get",
                "responses",
                "200",
                "content",
                "application/json",
                "schema",
                "$ref"
            ]
        )
        .as_str(),
        Some("#/components/schemas/ModelMetadataList"),
        "the pinned spec answers GET /v1/models with ModelMetadataList"
    );
    let example = &at(
        named(&spec, "ModelMetadataList"),
        &["properties", "models", "examples"],
    )[0];
    let models = example
        .as_array()
        .expect("the spec gives one listing as its example");
    let mut catalog = String::new();
    let mut names = Vec::new();
    for model in models.iter() {
        let name = model["name"].as_str().expect("an example names its model");
        if !catalog.is_empty() {
            catalog.push(',');
        }
        catalog.push_str(&format!(
            "{}:{{\"description\":{},\"release_date\":{}}}",
            busbar_plugin_sdk::json::to_string(name).expect("a name"),
            busbar_plugin_sdk::json::to_string(&model["description"]).expect("a description"),
            busbar_plugin_sdk::json::to_string(&model["release_date"]).expect("a release date"),
        ));
        names.push(name.to_owned());
    }
    let config = format!("{{\"catalog\":{{{catalog}}}}}");
    let host = host();
    let port = host
        .open_plane("vendor-spec", config.as_bytes())
        .expect("the plane opens");
    let mut arg = Reply::new();
    for name in &names {
        arg.put_text(p::tag::CAT_MEMBER, name)
            .expect("a catalog member");
    }
    let headers: [Pair<'_>; 0] = [];
    let listing = PlaneIn {
        method: "GET",
        ..request(R_MODELS, "/v1/models", &headers)
    };
    let mut answered = Answered::default();
    port.render(&listing, p::RENDER_CATALOG, arg.as_bytes(), &mut |out| {
        answered.take(out)
    })
    .expect("the listing is rendered");
    assert_eq!(answered.status, Some(200));
    assert!(answered.json_typed(), "{:?}", answered.headers);
    assert_eq!(
        conforms(&spec, "ModelMetadataList", &answered.body),
        Ok(()),
        "{}",
        String::from_utf8_lossy(&answered.body)
    );
    let rendered: Value = busbar_plugin_sdk::json::parse(&answered.body).expect("JSON");
    let listed = rendered["models"].as_array().expect("models");
    assert_eq!(listed.len(), models.len(), "every member core listed");
    for (listed, given) in listed.iter().zip(models.iter()) {
        for member in ["name", "description", "release_date"] {
            assert!(
                same(&listed[member], &given[member]),
                "the spec's example `{member}`, rendered from its catalog entry: {}",
                String::from_utf8_lossy(&answered.body)
            );
        }
    }
}
