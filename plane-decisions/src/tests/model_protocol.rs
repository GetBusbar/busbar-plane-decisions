//! MODEL PROTOCOL (PV-8): a decisions model that names `provider:` states no protocol; the provider
//! entry states it, and core refuses a restated one. The plane reads the dialect of a target from
//! `Target.protocol` alone and reads no model-level word.

use crate::dialect;
use crate::driven;
use crate::plane::FOREIGN_DIALECT;
use busbar_plugin_abi::plane::tag;
use busbar_plugin_test::fake_needs::FakeNeeds;
use busbar_plugin_test::suites::harness::Harness;

const DOC: &str = include_str!("../../../docs/decisions.md");
const README: &str = include_str!("../../../README.md");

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

/// Read the body of a block in the documented YAML fragment.
fn stanza<'a>(
    mut lines: impl Iterator<Item = &'a str>,
    heading: &str,
) -> impl Iterator<Item = &'a str> {
    let indent = heading.len() - heading.trim_start().len();
    assert!(
        lines.any(|line| line == heading),
        "the fragment shows `{heading}`"
    );
    lines.take_while(move |line| {
        let content = line.trim_start();
        content.is_empty() || line.len() - content.len() > indent
    })
}

#[test]
fn documented_fragment_uses_the_provider_protocol() {
    let text = fragment();
    let models = stanza(stanza(text.lines(), "decisions:"), "  models:");
    let model: Vec<_> = stanza(models, "    classifier:").collect();
    assert!(
        model.contains(&"      provider: decision-service"),
        "{text}"
    );
    assert!(
        !model.iter().any(|line| {
            let field = line.trim_start();
            field.starts_with("protocol:") || field.starts_with("dialect:")
        }),
        "the example uses the provider protocol by omitting the model override:\n{text}"
    );
}

#[test]
fn docs_describe_the_required_provider_and_optional_protocol_override() {
    for (name, doc) in [("docs/decisions.md", DOC), ("README.md", README)] {
        assert!(
            doc.contains("Every model must name a `provider:` entry."),
            "{name} must document the required provider reference"
        );
        assert!(
            doc.contains("A model's optional `protocol` overrides the provider's protocol.")
                && doc.contains("Without an override, core uses the provider's protocol."),
            "{name} must document protocol precedence"
        );
    }
}

#[test]
fn documented_fragment_shows_the_provider_entry_stating_the_protocol() {
    let providers = stanza(fragment().lines(), "providers:");
    let mut provider = stanza(providers, "  decision-service:");
    let word = provider
        .find_map(|line| line.strip_prefix("    protocol:"))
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
fn plane_leaves_protocol_configuration_to_core() {
    let harness = Harness::admit(&crate::PLUGIN, FakeNeeds::new())
        .unwrap_or_else(|refusal| panic!("the plane is admitted: {refusal:?}"));
    let items = harness
        .registry()
        .described(harness.identity())
        .expect("the admitted image has a describe")
        .items;
    let schema = items
        .iter()
        .find_map(|(item, body)| (*item == tag::D_PROVIDER_SCHEMA).then_some(body))
        .expect("the plane declares its provider schema");
    assert_eq!(
        String::from_utf8_lossy(schema),
        r#"{"type":"object","additionalProperties":false,"properties":{}}"#
    );

    for (item, body) in items {
        let text = String::from_utf8_lossy(&body);
        assert!(
            !text.contains("/protocol"),
            "describe item {item:#06x} declares a plugin-owned protocol path"
        );
    }
}
