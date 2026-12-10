//! The registry's pair decision ([`super::reaches`], [`super::classify_reaches`]): which member
//! a caller's request is represented to, and the reason a refused pair's 400 names. Moved from
//! `plane.rs` (card DECISIONS-IR-S3); the pair table `cells.tsv` is run against the real binary by
//! the engine's `e2e_xdialect_decisions` suite, not by a test in this repository.

use super::{classify_reaches, reaches, LEGACY_ADMISSION, NO_LEGACY_MAPPING, NO_LEGACY_WRITER};
use crate::dialect;
use crate::driven;

#[test]
fn gemini_ingress_and_target_are_explicitly_paired() {
    assert!(reaches(dialect::DIALECT_GEMINI, dialect::DIALECT_GEMINI).is_ok());
    for legacy in [dialect::DIALECT_JEV, dialect::DIALECT_NANOJEV] {
        assert_eq!(
            reaches(legacy, dialect::DIALECT_GEMINI),
            Err(LEGACY_ADMISSION)
        );
        assert_eq!(
            reaches(dialect::DIALECT_GEMINI, legacy),
            Err(NO_LEGACY_WRITER)
        );
        assert!(reaches(legacy, legacy).is_ok());
    }
}

/// A legacy ingress reaches only a member of its own dialect (card XD-3, design flag 6): the
/// plane relays its body with only `model` spliced, and a jev body (TypeSafe OpenAPI 0.2.0
/// `SystemOneRequest`, `{model, state, questions}`) is no NanoJev request (NanoJev d087a108
/// `validate_request`: exactly `{"states": [...]}`), nor the other way round; no published
/// mapping joins them. The pair is declined, nothing is dialled, and the caller reads 400 naming
/// that in its own envelope.
#[test]
fn a_legacy_ingress_reaches_no_member_of_the_other_legacy_dialect() {
    assert_eq!(
        reaches(dialect::DIALECT_JEV, dialect::DIALECT_NANOJEV),
        Err(NO_LEGACY_MAPPING)
    );
    assert_eq!(
        reaches(dialect::DIALECT_NANOJEV, dialect::DIALECT_JEV),
        Err(NO_LEGACY_MAPPING)
    );
}

/// The classify route writes a jev, a nanojev, an OpenAI and a Gemini request (card
/// DECISIONS-IR-S3-S1): every dialect of the plane is reached; a request one writer cannot render
/// is refused by that writer.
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

/// The OpenAI Decisions wire (route 4) reaches an `openai-decisions` member (relayed) as it
/// reaches a Gemini one (translated); `/v1/systemone` and `/api/evaluate` reach neither.
#[test]
fn the_openai_decisions_wire_alone_reaches_an_openai_decisions_member() {
    let openai = driven::dialect_of("openai-decisions").expect("openai-decisions is a dialect");
    let (ingress, _) = driven::route_of(4).expect("route 4 is OpenAI's wire");
    assert!(reaches(ingress, openai).is_ok());
    assert!(reaches(ingress, dialect::DIALECT_GEMINI).is_ok());
    for legacy in [dialect::DIALECT_JEV, dialect::DIALECT_NANOJEV] {
        assert_eq!(reaches(legacy, openai), Err(LEGACY_ADMISSION));
        assert_eq!(reaches(openai, legacy), Err(NO_LEGACY_WRITER));
        assert_eq!(reaches(ingress, legacy), Err(NO_LEGACY_WRITER));
    }
}
