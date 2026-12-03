use crate::dialect::HEAD_READ;

const ENGINE_FORMER_LITERALS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "x-api-key",
    "api-key",
    "x-goog-api-key",
    "x-amz-security-token",
    "x-admin-token",
];

#[test]
fn every_stated_name_is_legal_unique_and_within_the_limit() {
    assert!(HEAD_READ.len() <= 64, "at most 64 D_HEAD_READ items");
    for name in HEAD_READ {
        assert!(
            busbar_plugin_sdk::plane::head_read_ok(name),
            "{name} is not a legal D_HEAD_READ body"
        );
    }
    let mut sorted = HEAD_READ.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        HEAD_READ.len(),
        "a D_HEAD_READ name is stated twice"
    );
}

#[test]
fn the_plane_states_no_credential_carrier_the_engine_used_to_name() {
    // Google's own header family is stated as a prefix that also covers its key header; core
    // withholds that one by name whatever a plane states.
    const WITHHELD_BY_CORE: &str = "x-goog-api-key";
    for carrier in ENGINE_FORMER_LITERALS {
        assert_eq!(
            lends(carrier),
            *carrier == WITHHELD_BY_CORE,
            "{carrier} is a credential carrier: core never lends it, a plane never states it"
        );
    }
}

/// Whether core lends the caller's field `name`: one the plane states, exactly or by a `prefix*`.
fn lends(name: &str) -> bool {
    HEAD_READ
        .iter()
        .any(|stated| match stated.strip_suffix('*') {
            Some(stem) => name.starts_with(stem),
            None => *stated == name,
        })
}

/// Core lends only what the plane states, so a header TypeSafe requires of its callers (its image
/// opt-in) reaches a native relay only when it is stated here.
#[test]
fn every_caller_header_typesafe_declares_is_lent() {
    const SPEC: &str =
        include_str!("../../../plane-decisions-plugin/tests/vendor_spec/typesafe-openapi.json");
    let declared: Vec<String> = SPEC
        .split(r#"{"name":""#)
        .skip(1)
        .filter_map(|rest| rest.split_once(r#"","in":"header""#))
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect();
    assert_eq!(
        declared,
        [
            "typesafe-danger-zone-images",
            "typesafe-danger-zone-long-context"
        ]
    );
    for name in &declared {
        assert!(lends(name), "{name} is dropped before the relay");
    }
}
