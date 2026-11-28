//! SESSION CEILING (OPEN-3 row 4): a plane states the longest a session of its protocol can live
//! (`D_SESSION_CEILING_S`, 0x019C) only when its vendor specification says so. The decisions
//! plane's vendors (TypeSafe's OpenAPI document, the NanoJev server and request contract, Gemini's
//! and OpenAI's decisions endpoints) publish one request and one answer per call: no session, no maximum
//! duration. The specification is silent, so the plane states none (absent = none, no borrowed
//! number) and the engine's own request deadline governs.

use busbar_plugin_test::fake_needs::FakeNeeds;
use busbar_plugin_test::suites::harness::Harness;

/// The plane describe item the session ceiling rides in (engine contract, plane 2.0, additive).
const D_SESSION_CEILING_S: u16 = 0x019C;

/// The pinned vendor documents, byte for byte as the vendor-spec suite reads them.
const VENDOR_DOCUMENTS: [(&str, &[u8]); 5] = [
    (
        "typesafe-openapi.json",
        include_bytes!("../../../plane-decisions-plugin/tests/vendor_spec/typesafe-openapi.json"),
    ),
    (
        "nanojev-serve_decisions.txt",
        include_bytes!(
            "../../../plane-decisions-plugin/tests/vendor_spec/nanojev-serve_decisions.txt"
        ),
    ),
    (
        "nanojev-predict_toy_decisions.txt",
        include_bytes!(
            "../../../plane-decisions-plugin/tests/vendor_spec/nanojev-predict_toy_decisions.txt"
        ),
    ),
    (
        "google-create-decision.md",
        include_bytes!(
            "../../../plane-decisions-plugin/tests/vendor_spec/google-create-decision.md"
        ),
    ),
    (
        "openai-create-decision.md",
        include_bytes!(
            "../../../plane-decisions-plugin/tests/vendor_spec/openai-create-decision.md"
        ),
    ),
];

#[test]
fn session_ceiling_is_not_stated_because_the_vendor_specifications_are_silent() {
    for (name, bytes) in VENDOR_DOCUMENTS {
        let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
        for word in ["session", "websocket", "maximum duration"] {
            assert!(
                !text.contains(word),
                "{name} now mentions {word:?}: read it and state the ceiling it gives, cited"
            );
        }
    }
    let harness = Harness::admit(&crate::PLUGIN, FakeNeeds::new())
        .unwrap_or_else(|refusal| panic!("the plane is admitted: {refusal:?}"));
    let items = harness
        .registry()
        .described(harness.identity())
        .expect("the admitted image has a describe")
        .items;
    assert!(
        !items.is_empty(),
        "the plane still states its routes: the check below is not vacuous"
    );
    assert!(
        items.iter().all(|(tag, _)| *tag != D_SESSION_CEILING_S),
        "the decisions plane states no session ceiling (vendor specifications are silent)"
    );
}
