//! NO RETIRED ITEM (1.6 final ABI): the admitted describe states no D_DIALECT (now
//! D_PROVIDER_PROTOCOL), no D_DIALECT_AUTH row and no DA_* member, and no route credential-header
//! or challenge item. The default outbound binding of a keyed member is stated per protocol word as
//! D_PROTOCOL_AUTH (style and settings; core binds both opaquely, the plane never sees the key).

use busbar_plugin_abi::plane::tag;
use busbar_plugin_test::fake_needs::FakeNeeds;
use busbar_plugin_test::suites::harness::Harness;

/// The retired describe tags by their frozen numbers (their names are gone from `tag`).
const RETIRED: [(u16, &str); 11] = [
    (0x0181, "D_DIALECT"),
    (0x0186, "D_DIALECT_AUTH"),
    (0x0187, "DA_KEY_HEADER"),
    (0x0188, "DA_OWN_HEADER"),
    (0x0189, "DA_PASSTHROUGH_HEADER"),
    (0x018A, "DA_FAMILY"),
    (0x018B, "DA_SIGN_SERVICE"),
    (0x018C, "DA_REGION_AFTER"),
    (0x018D, "DA_REGION_DEFAULT"),
    (0x018E, "D_ROUTE_CRED_HEADER"),
    (0x019B, "D_ROUTE_CHALLENGE"),
];

#[test]
fn the_admitted_describe_states_no_retired_item() {
    let harness = Harness::admit(&crate::PLUGIN, FakeNeeds::new())
        .unwrap_or_else(|refusal| panic!("the plane is admitted: {refusal:?}"));
    let described = harness
        .registry()
        .described(harness.identity())
        .expect("the admitted image has a describe");
    for (number, name) in RETIRED {
        assert!(
            described.items.iter().all(|(t, _)| *t != number),
            "{name} ({number:#06x}) is retired and must not be described"
        );
    }
    let protocols: Vec<&str> = described.paths(tag::D_PROVIDER_PROTOCOL).collect();
    assert_eq!(
        protocols.len(),
        4,
        "the four protocol words ride D_PROVIDER_PROTOCOL: {protocols:?}"
    );
}

/// The nested `D_PROTOCOL_AUTH` item's three TEXT members (protocol word, style, settings).
fn texts(body: &[u8]) -> Vec<String> {
    busbar_plugin_abi::records::Records::new(body)
        .map(|rec| {
            let rec = rec.expect("a well-formed nested record");
            assert_eq!(rec.tag, busbar_plugin_abi::records::tag::TEXT);
            rec.text().expect("utf-8 text").to_owned()
        })
        .collect()
}

#[test]
fn each_protocol_states_its_default_outbound_binding_byte_for_byte() {
    let harness = Harness::admit(&crate::PLUGIN, FakeNeeds::new())
        .unwrap_or_else(|refusal| panic!("the plane is admitted: {refusal:?}"));
    let described = harness
        .registry()
        .described(harness.identity())
        .expect("the admitted image has a describe");
    let mut rows: Vec<Vec<String>> = described
        .items
        .iter()
        .filter(|(t, _)| *t == tag::D_PROTOCOL_AUTH)
        .map(|(_, body)| texts(body))
        .collect();
    rows.sort();
    let bearer = |word: &str| {
        vec![
            word.to_owned(),
            "bearer".to_owned(),
            format!(
                "{{\"own\":{{}},\"passthrough\":{{}},\"families\":[],\"protocol\":\"{word}\"}}"
            ),
        ]
    };
    let mut expected = vec![
        bearer("jev"),
        bearer("nanojev"),
        bearer("openai-decisions"),
        vec![
            "gemini-decisions".to_owned(),
            "api-key".to_owned(),
            "{\"header\":\"x-goog-api-key\",\"own\":{},\"passthrough\":{},\"families\":[],\"protocol\":\"gemini-decisions\"}".to_owned(),
        ],
    ];
    expected.sort();
    assert_eq!(rows, expected);
}
