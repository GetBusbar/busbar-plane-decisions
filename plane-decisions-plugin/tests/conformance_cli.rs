// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

#[allow(dead_code)]
#[path = "../examples/conformance_report/main.rs"]
mod cli;

use busbar_plugin_sdk::json::{JsonValueTrait, Value};

fn run_jev(tag: &str, subject: &str) -> (Result<(), String>, Option<String>) {
    let root = std::env::temp_dir().join(format!("decisions-cli-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("scratch");
    let verdict = r#"{"spec":{"name":"mandu5/jevcompat","revision":"9f861a85"},"controls":{"control":"pass","negative_control":"graded-red"},"cases":{"not_applicable":[]}}"#;
    std::fs::write(root.join("verdict.json"), verdict).expect("verdict fixture");
    std::fs::write(root.join("subject.json"), subject).expect("subject fixture");
    let path = root.to_str().expect("path").to_owned();
    let result = cli::test_jev(&[path.clone(), path]);
    let output = std::fs::read_to_string(root.join("report.json")).ok();
    std::fs::remove_dir_all(root).expect("cleanup");
    (result, output)
}

#[test]
fn the_jev_cli_preserves_native_verdict_beside_our_stricter_policy() {
    let subject = r#"{"results":[{"id":"must","status":"pass"},{"id":"should","status":"fail"}],"summary":{"verdict":"conformant","MUST":{"passed":1,"failed":0,"skipped":0,"tested":1},"SHOULD":{"passed":0,"failed":1,"skipped":0,"tested":1}}}"#;
    let (result, output) = run_jev("native", subject);
    result.expect("read native report");
    let v: Value =
        busbar_plugin_sdk::json::parse_str(&output.expect("report written")).expect("JSON");
    assert_eq!(v["kit"]["verdict"].as_str(), Some("conformant"));
    assert_eq!(v["ours"][0]["origin"].as_str(), Some("ours"));
    assert_eq!(v["ours"][0]["passed"].as_bool(), Some(false));
    assert_eq!(v["passed"].as_u64(), Some(1));
    assert_eq!(v["failed"].as_u64(), Some(1));
    assert_eq!(v["total"].as_u64(), Some(2));
}

#[test]
fn the_jev_cli_rejects_a_result_without_native_summary() {
    let (result, output) = run_jev("missing-summary", r#"{"results":[]}"#);
    assert!(
        result.is_err(),
        "missing kit summary must not produce a report"
    );
    assert!(
        output.is_none(),
        "unreadable native result has no published report"
    );
}
