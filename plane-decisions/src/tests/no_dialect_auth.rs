//! DIALECT AUTH (additive-first, DEC-AUTHSTYLE; precedent STREAM-AUTHSTYLE, ARCH-E15 18:48): a 1.5.5
//! keyed provider whose `protocol` this plane declares and that states no `auth:` is migrated, never
//! refused. Core picks its outbound presentation from the admitted image's D_DIALECT_AUTH row for the
//! dialect (core's auth bindings, BUSBAR-9007 when none), so the image states one row per dialect:
//! `jev`, `nanojev` and `openai-decisions` present the key as `Authorization: Bearer` (no key header),
//! `gemini-decisions` in `x-goog-api-key`. The rows go once core's providers library states that
//! default itself.

use busbar_plugin_test::fake_needs::FakeNeeds;
use busbar_plugin_test::suites::harness::Harness;

#[test]
fn the_admitted_image_states_the_outbound_presentation_of_each_dialect() {
    let harness = Harness::admit(&crate::PLUGIN, FakeNeeds::new())
        .unwrap_or_else(|refusal| panic!("the plane is admitted: {refusal:?}"));
    let identity = harness.identity();
    let rows: Vec<(String, String)> = harness
        .registry()
        .dialect_auth()
        .into_iter()
        .filter(|(image, _)| *image == identity)
        .flat_map(|(_, rows)| rows)
        .map(|row| (row.dialect.to_string(), format!("{:?}", row.present)))
        .collect();
    let mut dialects: Vec<&str> = rows.iter().map(|(dialect, _)| dialect.as_str()).collect();
    dialects.sort_unstable();
    assert_eq!(
        dialects,
        ["gemini-decisions", "jev", "nanojev", "openai-decisions"],
        "one row per dialect the plane declares"
    );
    for (dialect, present) in &rows {
        assert!(present.starts_with("Header"), "{dialect}: {present}");
        let key_header = if dialect == "gemini-decisions" {
            "key_header: Some(\"x-goog-api-key\")"
        } else {
            "key_header: None"
        };
        assert!(present.contains(key_header), "{dialect}: {present}");
    }
}
