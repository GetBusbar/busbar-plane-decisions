//! MODEL PROTOCOL (PV-8): a decisions model that names `provider:` states no protocol; the provider
//! entry states it, and core refuses a restated one. The plane reads the dialect of a target from
//! `Target.dialect` alone and reads no model-level word.

use crate::dialect;
use crate::driven;
use crate::plane::FOREIGN_DIALECT;
use busbar_plugin_abi::plane::tag;
use busbar_plugin_test::fake_needs::FakeNeeds;
use busbar_plugin_test::suites::harness::Harness;

const DOC: &str = include_str!("../../../docs/decisions.md");

/// The YAML fragment under "Configure a model".
fn fragment() -> &'static str {
    let section = DOC
        .split("## Configure a model")
        .nth(1)
        .expect("the doc has a Configure a model section");
    let open = section
        .find("```yaml\n")
        .expect("the section has a fragment")
        + "```yaml\n".len();
    let body = &section[open..];
    &body[..body.find("```").expect("the fragment closes")]
}

#[test]
fn documented_fragment_opens_a_model_that_names_a_provider_and_no_protocol() {
    let text = fragment();
    assert!(text.contains("provider: decision-service"), "{text}");
    // The provider entry (above `decisions:`) states the protocol; the models beneath it state none.
    let models = text
        .find("decisions:")
        .map(|at| &text[at..])
        .expect("the fragment shows the decisions models");
    assert!(
        !models
            .lines()
            .any(|l| l.trim_start().starts_with("protocol:")),
        "a model that names provider: states no protocol; the provider entry states it:\n{text}"
    );
    assert!(
        !DOC.contains("A model can inherit its protocol from its provider"),
        "the retired inheritance sentence is gone"
    );
    assert!(
        DOC.contains("the provider entry states the protocol"),
        "the doc says where the protocol is stated"
    );
}

#[test]
fn documented_fragment_shows_the_provider_entry_stating_the_protocol() {
    let text = fragment();
    let provider = text
        .find("providers:")
        .map(|at| &text[at..])
        .expect("the fragment shows the provider entry beside the model");
    let word = provider
        .lines()
        .find_map(|l| l.trim().strip_prefix("protocol:"))
        .map(str::trim)
        .expect("the provider entry states protocol");
    assert!(
        driven::dialect_of(word).is_some(),
        "the entry's protocol `{word}` is one of the plane's words"
    );
}

#[test]
fn dialect_is_read_from_the_target_word_alone() {
    for (index, word) in dialect::DIALECTS.iter().enumerate() {
        assert_eq!(driven::dialect_of(word), Some(index as u32));
    }
}

#[test]
fn a_dialect_that_is_not_the_planes_is_refused_in_the_planes_words() {
    for word in ["", "openai", "JEV", "anthropic-messages", "inherit"] {
        assert_eq!(
            driven::dialect_of(word),
            None,
            "`{word}` is not a word of the plane"
        );
    }
    assert_eq!(
        FOREIGN_DIALECT,
        "the member speaks a dialect the decisions plane does not"
    );
}

#[test]
fn plane_states_no_model_level_protocol_key() {
    let harness = Harness::admit(&crate::PLUGIN, FakeNeeds::new())
        .unwrap_or_else(|refusal| panic!("the plane is admitted: {refusal:?}"));
    let items = harness
        .registry()
        .described(harness.identity())
        .expect("the admitted image has a describe")
        .items;
    for (item, body) in items {
        if item == tag::D_PROVIDER_SCHEMA {
            let text = String::from_utf8_lossy(&body);
            assert!(!text.contains("protocol"), "provider schema: {text}");
        }
        let text = String::from_utf8_lossy(&body);
        assert!(
            !text.contains("/protocol"),
            "describe item {item:#06x} reads a model-level protocol"
        );
    }
}
