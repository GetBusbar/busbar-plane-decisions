// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The jev dialect's model listing (TypeSafe OpenAPI 0.2.0, `ModelMetadataList`): the plane
//! declares the catalog route and renders core's granted members as
//! `{"models":[{"name","description","release_date"}]}`, never the OpenAI `{"data":[]}` list.

use busbar_plugin_sdk::json::{JsonContainerTrait, JsonValueTrait, Value};
use busbar_plugin_sdk::{
    plane as p,
    records::{Reply, Writer},
};
use busbar_plugin_test::suites::{harness::Harness, PlaneIn};
use busbar_plugin_test::{FakeNeeds, PlaneOut};

/// The route id this plane gives its model listing.
const R_MODELS: u32 = 5;

/// `RouteRec.methods` GET bit.
const METHOD_GET: u32 = 1;

/// Where this plane serves its listing under its own `/busbar/decisions` prefix.
const LISTING_PATH: &str = "/busbar/decisions/v1/models";

fn host() -> Harness {
    Harness::admit(&busbar_plane_decisions::PLUGIN, FakeNeeds::new()).expect("the plane admits")
}

fn listing_request() -> PlaneIn<'static> {
    PlaneIn {
        route: R_MODELS,
        flags: 0,
        auth: 1,
        method: "GET",
        path: LISTING_PATH,
        query: "",
        headers: &[],
        identity: &[],
        request_id: 1,
        carrier: 0,
        work: "",
        ticket_record: &[],
    }
}

/// What the plane answered to a catalog render over `members`, its settings being `config`.
fn rendered(config: &[u8], members: &[&str]) -> (Option<u16>, Vec<(String, Vec<u8>)>, Vec<u8>) {
    let harness = host();
    let port = harness
        .open_plane("models-listing", config)
        .expect("the plane opens");
    let mut arg = Reply::new();
    for member in members {
        arg.put_text(p::tag::CAT_MEMBER, member)
            .expect("a catalog member");
    }
    let (mut status, mut headers, mut body) = (None, Vec::new(), Vec::new());
    port.render(
        &listing_request(),
        p::RENDER_CATALOG,
        arg.as_bytes(),
        &mut |out| match out {
            PlaneOut::Respond { status: s } => status = Some(s),
            PlaneOut::Header(name, value) => headers.push((name.to_owned(), value.to_vec())),
            PlaneOut::Body(piece) => body.extend_from_slice(piece),
            _ => {}
        },
    )
    .expect("the catalog is rendered");
    (status, headers, body)
}

#[test]
fn describe_declares_a_catalog_route_under_the_decisions_prefix() {
    let harness = host();
    let described = harness
        .registry()
        .described(harness.identity())
        .expect("the admitted image has a describe");
    let route = described
        .items
        .iter()
        .find(|(tag, body)| {
            *tag == p::tag::D_ROUTE && body.get(16..) == Some(LISTING_PATH.as_bytes())
        })
        .map(|(_, body)| body.clone())
        .expect("a D_ROUTE item at the listing path");
    let word = |at: usize| u32::from_le_bytes(route[at * 4..at * 4 + 4].try_into().unwrap());
    assert_eq!(word(0), R_MODELS);
    assert_eq!(word(1), METHOD_GET, "a listing is read with GET");
    assert_eq!(word(2), p::ROUTE_CATALOG, "core answers it with render");
}

#[test]
fn the_jev_listing_is_models_with_name_description_and_release_date() {
    let config = br#"{"models":{"jev-latest":{"provider":"p"},"other":{"provider":"p"}},
        "catalog":{"jev-latest":{"description":"General-purpose \"system one\" model.","release_date":"2026-09-15"},
                   "other":{"description":"Another.","release_date":"2026-01-02"},
                   "restricted":{"description":"Private catalog metadata","release_date":"2026-02-03"}}}"#;
    let (status, headers, body) = rendered(config, &["jev-latest", "other"]);
    assert_eq!(status, Some(200));
    assert!(
        headers
            .iter()
            .any(|(n, v)| n.eq_ignore_ascii_case("content-type") && v == b"application/json"),
        "{headers:?}"
    );
    let document: Value = busbar_plugin_sdk::json::parse(&body).expect("the listing is JSON");
    let object = document.as_object().expect("an object");
    assert_eq!(object.len(), 1, "only `models`, no OpenAI `data`/`object`");
    let models = document["models"].as_array().expect("models is an array");
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["name"].as_str(), Some("jev-latest"));
    assert_eq!(
        models[0]["description"].as_str(),
        Some("General-purpose \"system one\" model.")
    );
    assert_eq!(models[0]["release_date"].as_str(), Some("2026-09-15"));
    assert_eq!(models[1]["name"].as_str(), Some("other"));
    assert_eq!(models[1]["release_date"].as_str(), Some("2026-01-02"));
}

#[test]
fn a_member_with_no_catalog_entry_is_still_listed_and_none_lists_empty() {
    let (_, _, body) = rendered(br#"{"models":{"bare":{"provider":"p"}}}"#, &["bare"]);
    let document: Value = busbar_plugin_sdk::json::parse(&body).expect("JSON");
    let models = document["models"].as_array().expect("models");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0]["name"].as_str(), Some("bare"));
    assert!(models[0]["description"].is_str());
    assert!(models[0]["release_date"].is_str());

    let (status, _, body) = rendered(b"{}", &[]);
    assert_eq!(status, Some(200));
    let document: Value = busbar_plugin_sdk::json::parse(&body).expect("JSON");
    assert_eq!(document["models"].as_array().map(|m| m.len()), Some(0));
}

/// TypeSafe's own listing path, `GET /v1/models`, is also this plane's listing route (6): the LLM
/// plane lists there too, and core arbitrates the shared path by what the caller may see (card
/// CM-15). The LLM plane's other listing paths (`/v1beta/models`, `/v1/models/{*rest}`) are no
/// TypeSafe path and this plane declares none of them.
#[test]
fn describe_declares_the_jev_listing_at_v1_models_and_no_other_llm_listing_path() {
    let harness = host();
    let described = harness
        .registry()
        .described(harness.identity())
        .expect("the admitted image has a describe");
    let paths: Vec<String> = described
        .items
        .iter()
        .filter(|(tag, _)| *tag == p::tag::D_ROUTE)
        .map(|(_, body)| String::from_utf8_lossy(&body[16..]).into_owned())
        .collect();
    assert!(
        paths.iter().any(|path| path == LISTING_PATH),
        "the listing route is declared: {paths:?}"
    );
    let shared = described
        .items
        .iter()
        .find(|(tag, body)| *tag == p::tag::D_ROUTE && body.get(16..) == Some(b"/v1/models"))
        .map(|(_, body)| body.clone())
        .expect("a D_ROUTE item at /v1/models");
    let word = |at: usize| u32::from_le_bytes(shared[at * 4..at * 4 + 4].try_into().unwrap());
    assert_eq!(word(0), 6, "the TypeSafe path is its own route");
    assert_eq!(word(1), METHOD_GET, "a listing is read with GET");
    assert_eq!(word(2), p::ROUTE_CATALOG, "core answers it with render");
    for path in &paths {
        assert!(
            path != "/v1beta/models" && !path.starts_with("/v1/models/"),
            "{path} is no TypeSafe listing path: {paths:?}"
        );
    }
}
