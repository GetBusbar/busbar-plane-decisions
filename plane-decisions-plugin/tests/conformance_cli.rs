// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

use super as cli;

use busbar_plugin_sdk::json::{JsonValueTrait, Value};

fn json_val<V: JsonValueTrait>(v: &V) -> &V {
    v
}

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
    let v = json_val(&v);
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

#[cfg(unix)]
fn scratch(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("decisions-jev-run-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("scratch");
    root
}

#[cfg(unix)]
fn jev_run(out: &std::path::Path, command: &[&str]) -> String {
    let mut args = vec![out.to_str().expect("path").to_owned(), "--".to_owned()];
    args.extend(command.iter().map(|part| (*part).to_owned()));
    format!("{:?}", cli::jev_run(&args))
}

#[cfg(unix)]
fn exit_code(code: u8) -> String {
    format!("{:?}", std::process::ExitCode::from(code))
}

#[cfg(unix)]
#[test]
fn jev_run_clears_stale_verdicts_before_the_product_runs() {
    let root = scratch("stale");
    let out = root.join("evidence");
    let suite = out.join("decisions-jev");
    std::fs::create_dir_all(&suite).expect("suite dir");
    let stale = r#"{"schema":"busbar.conformance.verdict/1","suite":"jev","status":"pass","armed":true,"reason":"STALE"}"#;
    for file in [
        out.join("report.json"),
        out.join("verdict.json"),
        suite.join("verdict.json"),
    ] {
        std::fs::write(file, stale).expect("stale fixture");
    }
    // The product exits 0 and writes nothing: the old pass must not stand for this run.
    let exit = jev_run(&out, &["true"]);
    assert_eq!(exit, exit_code(1), "a run with no verdict is not a pass");
    assert!(!out.join("report.json").exists(), "no report is guessed");
    assert!(!suite.join("verdict.json").exists());
    let verdict = std::fs::read_to_string(out.join("verdict.json")).expect("verdict written");
    assert!(!verdict.contains("STALE"), "{verdict}");
    assert!(verdict.contains(r#""status":"fail""#), "{verdict}");
    assert!(
        verdict.contains("no verdict file (product command exit 0)"),
        "{verdict}"
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[cfg(unix)]
#[test]
fn jev_run_returns_the_products_own_failing_exit() {
    let root = scratch("exit");
    let out = root.join("evidence");
    let exit = jev_run(&out, &["sh", "-c", "exit 3"]);
    assert_eq!(exit, exit_code(3));
    let verdict = std::fs::read_to_string(out.join("verdict.json")).expect("verdict written");
    assert!(verdict.contains(r#""status":"fail""#), "{verdict}");
    assert!(verdict.contains("(product command exit 3)"), "{verdict}");
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[cfg(unix)]
#[test]
fn jev_run_refuses_a_symbolic_link_as_the_evidence_directory() {
    let root = scratch("symlink");
    let target = root.join("target");
    std::fs::create_dir_all(&target).expect("target");
    let link = root.join("link");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");
    let marker = root.join("ran");
    let exit = jev_run(&link, &["sh", "-c", &format!("touch {}", marker.display())]);
    assert_eq!(exit, exit_code(2));
    assert!(!marker.exists(), "the product must not run");
    assert_eq!(
        std::fs::read_dir(&target).expect("target").count(),
        0,
        "nothing is written through the link"
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[cfg(unix)]
#[test]
fn jev_run_refuses_a_suite_directory_that_is_not_a_directory() {
    let root = scratch("suite-file");
    let out = root.join("evidence");
    std::fs::create_dir_all(&out).expect("out");
    std::fs::write(out.join("decisions-jev"), "x").expect("file in the suite's place");
    let marker = root.join("ran");
    let exit = jev_run(&out, &["sh", "-c", &format!("touch {}", marker.display())]);
    assert_eq!(exit, exit_code(2));
    assert!(!marker.exists(), "the product must not run");
    assert!(!out.join("verdict.json").exists());
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[cfg(unix)]
#[test]
fn jev_run_never_passes_on_a_stale_subject_or_without_its_report() {
    let root = scratch("fresh-subject");
    let out = root.join("evidence");
    let suite = out.join("decisions-jev");
    std::fs::create_dir_all(&suite).expect("suite dir");
    std::fs::write(suite.join("subject.json"), r#"{"results":[],"summary":{}}"#)
        .expect("stale subject");
    let pass = r#"{"schema":"busbar.conformance.verdict/2","suite":"decisions-jev","status":"pass","reason":""}"#;
    let product = format!(
        "printf '%s' '{pass}' > {}",
        suite.join("verdict.json").display()
    );
    let exit = jev_run(&out, &["sh", "-c", &product]);
    assert_eq!(
        exit,
        exit_code(1),
        "a pass without its report is not a pass"
    );
    assert!(
        !suite.join("subject.json").exists(),
        "the stale subject is cleared"
    );
    assert!(!out.join("report.json").exists());
    let verdict = std::fs::read_to_string(out.join("verdict.json")).expect("verdict written");
    assert!(verdict.contains(r#""status":"fail""#), "{verdict}");
    assert!(verdict.contains("no report.json written"), "{verdict}");
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[cfg(unix)]
#[test]
fn jev_run_fails_when_product_passes_but_ours_does_not_hold() {
    let root = scratch("ours-fails");
    let out = root.join("evidence");
    let suite = out.join("decisions-jev");
    std::fs::create_dir_all(&suite).expect("suite dir");
    let verdict_json = r#"{"schema":"busbar.conformance.verdict/2","suite":"decisions-jev","status":"pass","reason":"","spec":{"name":"mandu5/jevcompat","revision":"9f861a85"},"controls":{"control":"pass","negative_control":"graded-red"},"cases":{"not_applicable":[]}}"#;
    let subject_json = r#"{"results":[{"id":"must","status":"pass"},{"id":"should","status":"fail"}],"summary":{"verdict":"conformant","MUST":{"passed":1,"failed":0,"skipped":0,"tested":1},"SHOULD":{"passed":0,"failed":1,"skipped":0,"tested":1}}}"#;
    let product = format!(
        "printf '%s' '{verdict_json}' > {} && printf '%s' '{subject_json}' > {}",
        suite.join("verdict.json").display(),
        suite.join("subject.json").display(),
    );
    let exit = jev_run(&out, &["sh", "-c", &product]);
    assert_eq!(
        exit,
        exit_code(1),
        "a product pass must fail when ours does not hold"
    );
    assert!(out.join("report.json").exists(), "report.json is written");
    let verdict = std::fs::read_to_string(out.join("verdict.json")).expect("verdict written");
    assert!(verdict.contains(r#""status":"fail""#), "{verdict}");
    assert!(
        verdict.contains("ours: jev.every-owed-requirement-passes does not hold"),
        "{verdict}"
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}
