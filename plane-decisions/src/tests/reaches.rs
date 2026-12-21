use super::{classify_reaches, reaches};
use crate::dialect;
use crate::plane::FOREIGN_DIALECT;

const ALL_DIALECTS: [u32; 4] = [
    dialect::DIALECT_JEV,
    dialect::DIALECT_NANOJEV,
    dialect::DIALECT_GEMINI,
    dialect::DIALECT_OPENAI,
];

#[test]
fn every_known_ingress_and_target_pair_is_reachable() {
    for ingress in ALL_DIALECTS {
        for target in ALL_DIALECTS {
            assert!(
                reaches(ingress, target).is_ok(),
                "expected ({ingress}, {target}) to be reachable"
            );
        }
        assert_eq!(reaches(ingress, 99), Err(FOREIGN_DIALECT));
        assert_eq!(reaches(99, ingress), Err(FOREIGN_DIALECT));
    }
}

#[test]
fn classify_reaches_the_members_it_writes_a_request_for() {
    for served in [
        dialect::DIALECT_JEV,
        dialect::DIALECT_NANOJEV,
        dialect::DIALECT_OPENAI,
        dialect::DIALECT_GEMINI,
    ] {
        assert!(classify_reaches(served).is_ok());
    }
}

#[test]
fn native_relay_fast_path_applies_only_to_matching_wire_pairs() {
    use super::{answer, is_native_relay};
    use crate::driven;

    let openai = driven::dialect_of("openai-decisions").expect("openai-decisions is a dialect");
    let (decisions_route, _) = driven::route_of(4).expect("route 4 is /v1/decisions");
    for ingress in ALL_DIALECTS {
        for target in ALL_DIALECTS {
            let expected_native = (ingress == dialect::DIALECT_JEV
                && target == dialect::DIALECT_JEV)
                || (ingress == dialect::DIALECT_NANOJEV && target == dialect::DIALECT_NANOJEV)
                || ((ingress == dialect::DIALECT_GEMINI || ingress == dialect::DIALECT_OPENAI)
                    && target == dialect::DIALECT_OPENAI);
            assert_eq!(
                is_native_relay(ingress, target),
                expected_native,
                "native relay mismatch for ({ingress}, {target})"
            );
            assert_eq!(
                answer(ingress, target).rendered,
                !expected_native,
                "rendered mode mismatch for ({ingress}, {target})"
            );
        }
    }
    assert!(is_native_relay(decisions_route, openai));
    assert!(answer(decisions_route, openai).relays_wait);
    assert!(!answer(decisions_route, dialect::DIALECT_GEMINI).relays_wait);
}

#[path = "ntom.rs"]
mod ntom;
