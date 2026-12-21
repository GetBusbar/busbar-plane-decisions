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
