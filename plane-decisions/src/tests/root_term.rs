//! ROOT TERM AND CALLER CLASS (boundary extraction, D1 and D6; PL-I-4): the plane names the one
//! root config key it owns, and states each route's caller class. It states no credential mask.

use busbar_plugin_sdk::plane::tag;
use busbar_plugin_test::fake_needs::FakeNeeds;
use busbar_plugin_test::suites::harness::Harness;

/// `CALLER_HOLDER` of the frozen interface names: a credential holder, verified by core.
const CALLER_HOLDER: u32 = 1;

fn described_items() -> Vec<(u16, Vec<u8>)> {
    let harness = Harness::admit(&crate::PLUGIN, FakeNeeds::new())
        .unwrap_or_else(|refusal| panic!("the plane is admitted: {refusal:?}"));
    harness
        .registry()
        .described(harness.identity())
        .expect("the admitted image has a describe")
        .items
}

fn word(body: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(body[at * 4..at * 4 + 4].try_into().unwrap())
}

#[test]
fn describe_states_the_one_root_term() {
    let items = described_items();
    let terms: Vec<&[u8]> = items
        .iter()
        .filter(|(t, _)| *t == tag::D_ROOT_TERM)
        .map(|(_, b)| b.as_slice())
        .collect();
    assert_eq!(terms, [b"decisions".as_slice()]);
}

#[test]
fn every_route_states_a_holder_caller_and_no_credential_mask() {
    let items = described_items();
    let routes: Vec<&Vec<u8>> = items
        .iter()
        .filter(|(t, _)| *t == tag::D_ROUTE)
        .map(|(_, b)| b)
        .collect();
    assert!(!routes.is_empty(), "the plane declares routes");
    for route in routes {
        let id = word(route, 0);
        assert_eq!(word(route, 3), 0, "route {id} states no credential mask");
        let callers: Vec<&Vec<u8>> = items
            .iter()
            .filter(|(t, b)| *t == tag::D_ROUTE_CALLER && word(b, 0) == id)
            .map(|(_, b)| b)
            .collect();
        assert_eq!(
            callers.len(),
            1,
            "route {id} states exactly one caller class"
        );
        assert_eq!(callers[0].len(), 8);
        assert_eq!(word(callers[0], 1), CALLER_HOLDER);
    }
}

/// `D_ROUTE_ADMISSION` (0x019A): four words (route, scope, money, callers), then the walk kind text.
const D_ROUTE_ADMISSION: u16 = 0x019A;

#[test]
fn the_walk_kind_is_the_root_term() {
    let items = described_items();
    let root: Vec<&[u8]> = items
        .iter()
        .filter(|(t, _)| *t == tag::D_ROOT_TERM)
        .map(|(_, b)| b.as_slice())
        .collect();
    assert_eq!(root.len(), 1, "one root term");
    let admissions: Vec<&Vec<u8>> = items
        .iter()
        .filter(|(t, _)| *t == D_ROUTE_ADMISSION)
        .map(|(_, b)| b)
        .collect();
    assert!(!admissions.is_empty(), "every route states an admission");
    for body in admissions {
        assert_eq!(
            &body[16..],
            root[0],
            "route {} judges under the root term, so its grant is allowed_{}",
            word(body, 0),
            String::from_utf8_lossy(root[0])
        );
    }
}

/// CF8-DECISIONS-AUTHSHAPE: every route asks core to render each of its refusals through the plane
/// (D_REFUSAL_ENVELOPE, `RouteHeaderRec` with no tail). The plane declines rendering for
/// authentication failures so core's original 401 and challenge reach the caller.
#[test]
fn every_route_states_its_refusal_envelope() {
    let items = described_items();
    let routes: Vec<u32> = items
        .iter()
        .filter(|(t, _)| *t == tag::D_ROUTE)
        .map(|(_, b)| word(b, 0))
        .collect();
    assert!(!routes.is_empty(), "the plane declares routes");
    let envelopes: Vec<&Vec<u8>> = items
        .iter()
        .filter(|(t, _)| *t == tag::D_REFUSAL_ENVELOPE)
        .map(|(_, b)| b)
        .collect();
    assert!(
        envelopes.iter().all(|b| b.len() == 8 && word(b, 1) == 0),
        "a refusal envelope item is one route id and a reserved zero"
    );
    let mut declared: Vec<u32> = envelopes.iter().map(|b| word(b, 0)).collect();
    declared.sort();
    let mut expected = routes;
    expected.sort();
    assert_eq!(declared, expected, "exactly one per route");
}
