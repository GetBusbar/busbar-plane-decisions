//! MEMBER PATH (ROOT-TERM-CUT G4; CM-1): the plane states where its members sit in its `decisions:`
//! block (D_UPSTREAM_PATH `/models/*`). Core reads each entry there with its member grammar and
//! serves it on this plane alone; a plane that stated none would route no configured model.

use busbar_plugin_abi::plane::tag;
use busbar_plugin_test::fake_needs::FakeNeeds;
use busbar_plugin_test::suites::harness::Harness;

#[test]
fn describe_states_its_members_at_models() {
    let harness = Harness::admit(&crate::PLUGIN, FakeNeeds::new())
        .unwrap_or_else(|refusal| panic!("the plane is admitted: {refusal:?}"));
    let described = harness
        .registry()
        .described(harness.identity())
        .expect("the admitted image has a describe");
    let paths: Vec<&str> = described.paths(tag::D_UPSTREAM_PATH).collect();
    assert_eq!(
        paths,
        ["/models/*"],
        "every `decisions.models` entry is one member of this plane"
    );
}
