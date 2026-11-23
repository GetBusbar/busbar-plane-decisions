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

/// The plane states where its member sets sit (D_GROUP_PATH `/pools/*`) and the words it names them and
/// its members by (D_METRIC_LABEL), so core names none of them itself.
#[test]
fn describe_states_its_member_sets_and_words() {
    let harness = Harness::admit(&crate::PLUGIN, FakeNeeds::new())
        .unwrap_or_else(|refusal| panic!("the plane is admitted: {refusal:?}"));
    let described = harness
        .registry()
        .described(harness.identity())
        .expect("the admitted image has a describe");
    let groups: Vec<&str> = described.paths(tag::D_GROUP_PATH).collect();
    assert_eq!(groups, ["/pools/*"]);
    let words: Vec<(String, String)> = described
        .items
        .iter()
        .filter(|(t, _)| *t == 0x01B6)
        .map(|(_, bytes)| {
            let (mut slot, mut word) = (String::new(), String::new());
            for rec in busbar_plugin_abi::records::Records::new(&bytes[..]).flatten() {
                let text = String::from_utf8(rec.body.to_vec()).expect("text");
                if rec.tag == 0x01B7 {
                    slot = text;
                } else if rec.tag == 0x01B8 {
                    word = text;
                }
            }
            (slot, word)
        })
        .collect();
    let want: Vec<(String, String)> = [
        ("member_set_label", "pool"),
        ("member_label", "model"),
        ("noun.member_set", "pool"),
        ("noun.member_sets", "pools"),
        ("noun.member", "model"),
        ("noun.members", "models"),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect();
    assert_eq!(words, want);
}
