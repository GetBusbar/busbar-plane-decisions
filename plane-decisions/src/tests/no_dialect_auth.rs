//! NO RETIRED ITEM (1.6 final ABI): the admitted describe states no D_DIALECT (now
//! D_PROVIDER_PROTOCOL), no D_DIALECT_AUTH row and no DA_* member, and no route credential-header
//! or challenge item. The outbound presentation of a keyed member is the plane's own `auth:`
//! `{style, settings}` fill, never a describe row.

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
