//! NO DIALECT AUTH (boundary extraction, PL-I-10): this plane states no outbound credential
//! presentation. How an upstream's key travels (the header it is placed in, the prefix families) is
//! the operator's provider `auth` binding in core, so a plane never names a vendor's header.

use busbar_plugin_abi::plane::tag;
use busbar_plugin_test::fake_needs::FakeNeeds;
use busbar_plugin_test::suites::harness::Harness;

/// The describe items the plane states, as admitted through the safe test host.
fn described_items() -> Vec<(u16, Vec<u8>)> {
    let harness = Harness::admit(&crate::PLUGIN, FakeNeeds::new())
        .unwrap_or_else(|refusal| panic!("the plane is admitted: {refusal:?}"));
    harness
        .registry()
        .described(harness.identity())
        .expect("the admitted image has a describe")
        .items
}

/// The numbers of the retired dialect-auth items: `D_DIALECT_AUTH` and its nested `DA_*` fields. The
/// numbers stay reserved forever, so the check names them and not a constant that may be removed.
const DIALECT_AUTH_FIRST: u16 = 0x0186;
const DIALECT_AUTH_LAST: u16 = 0x018D;

#[test]
fn describe_states_no_dialect_auth_item() {
    let items = described_items();
    let dialects = items.iter().filter(|(t, _)| *t == tag::D_DIALECT).count();
    assert_eq!(
        dialects, 4,
        "the plane still declares its four dialects: the check below is not vacuous"
    );
    let found: Vec<u16> = items
        .iter()
        .map(|(t, _)| *t)
        .filter(|t| (DIALECT_AUTH_FIRST..=DIALECT_AUTH_LAST).contains(t))
        .collect();
    assert!(
        found.is_empty(),
        "no D_DIALECT_AUTH or DA_* item may be declared: {found:?}"
    );
}

#[test]
fn describe_names_no_vendor_header() {
    for (item, body) in described_items() {
        let text = String::from_utf8_lossy(&body);
        assert!(
            !text.contains("x-goog-api-key"),
            "describe item {item:#06x} names a vendor credential header"
        );
    }
}
