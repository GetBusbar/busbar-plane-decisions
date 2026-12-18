// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The `jev` and `decisions-openai-sdk` rows' `$CONFORMANCE_OUT/report.json` (busbar.conformance.report/1).
//! Every count is the judge's OWN output, never a harness tally:
//!
//!   jev                   jevcompat's own `--json` results file of the subject leg, plus the product tool's
//!                         verdict (controls, and the cases jevcompat's own profile declares not applicable).
//!   decisions-openai-sdk  the SDK's pytest summary line of each leg.
//!
//! The fixtures are shaped as those tools write them. The driver's code is included here as it is.

#[path = "../examples/conformance_report/report.rs"]
mod report;

use busbar_plugin_sdk::json::{JsonContainerTrait, JsonValueTrait, Value};
use report::{Controls, Counts, Leg, Suite};

const PIN: &str = "9f861a856ba4a2ae5e792178f649d356c783bc29";

/// The product tool's verdict/2 for decisions-jev (the members the driver reads).
const JEV_VERDICT: &str = r#"{
  "schema": "busbar.conformance.verdict/2",
  "suite": "decisions-jev",
  "plane": "decisions",
  "spec": { "name": "mandu5/jevcompat", "revision": "9f861a856ba4a2ae5e792178f649d356c783bc29", "licence": "MIT", "source": "https://github.com/mandu5/jevcompat", "profile": "x" },
  "status": "partial",
  "counts": { "passed": 5, "failed": 1, "skipped": 1, "warned": 0, "not_applicable": 2, "total": 7 },
  "cases": {
    "passed": [],
    "failed": [],
    "skipped": [],
    "warned": [],
    "not_applicable": [
      { "id": "auth.bearer", "why": "the profile under test carries no bearer rule" },
      { "id": "auth.ignored-when-off", "why": "auth is on" }
    ]
  },
  "controls": { "control": "pass", "negative_control": "graded-red" },
  "evidence": [],
  "job_url": "",
  "recorded_at": "2026-11-26T00:00:00Z",
  "reason": "one case failed"
}"#;

/// jevcompat's own `--json` report of a run: results rows with id, status and reason.
const JEV_SUBJECT: &str = r#"{
  "results": [
    { "id": "models.list", "status": "pass", "reason": "" },
    { "id": "decision.choice", "status": "pass", "reason": "" },
    { "id": "decision.score", "status": "pass", "reason": "" },
    { "id": "decision.refusal", "status": "pass", "reason": "" },
    { "id": "sdk.typesafe", "status": "pass", "reason": "" },
    { "id": "error.shape", "status": "fail", "reason": "the error body has no code" },
    { "id": "stream.sse", "status": "skip", "reason": "the server does not stream" },
    { "id": "auth.bearer", "status": "skip", "reason": "not applicable to this profile" },
    { "id": "auth.ignored-when-off", "status": "skip", "reason": "auth is on" }
  ],
  "summary": { "conformant": false }
}"#;

fn verdict_value(text: &str) -> Value {
    busbar_plugin_sdk::json::parse_str(text).expect("the fixture is JSON")
}

#[test]
fn jev_counts_are_jevcompats_own_rows_with_its_declared_profile_left_out() {
    let verdict = report::jev_verdict(JEV_VERDICT).expect("verdict");
    assert_eq!(verdict.name, "mandu5/jevcompat");
    assert_eq!(verdict.revision, PIN);
    assert_eq!(
        verdict.not_applicable,
        ["auth.bearer", "auth.ignored-when-off"]
    );
    assert_eq!(
        verdict.controls,
        Controls {
            control: "pass",
            negative_control: "graded-red"
        }
    );
    let counts = report::jev_counts(JEV_SUBJECT, &verdict.not_applicable).expect("counts");
    assert_eq!(
        counts,
        Counts {
            passed: 5,
            total: 7,
            failed: 1,
            skipped: 1
        }
    );
}

#[test]
fn jev_skip_outside_the_declared_profile_stays_a_skip() {
    let counts = report::jev_counts(JEV_SUBJECT, &[]).expect("counts");
    assert_eq!(
        (counts.passed, counts.failed, counts.skipped, counts.total),
        (5, 1, 3, 9)
    );
}

#[test]
fn jev_report_is_readable_by_the_gate() {
    let verdict = report::jev_verdict(JEV_VERDICT).expect("verdict");
    let counts = report::jev_counts(JEV_SUBJECT, &verdict.not_applicable).expect("counts");
    let suite = Suite {
        name: &verdict.name,
        version: &verdict.revision,
        commit: &verdict.revision,
    };
    let text = report::render_with(&suite, counts, verdict.controls, "");
    let v = verdict_value(&text);
    assert_eq!(v["schema"].as_str(), Some("busbar.conformance.report/1"));
    assert_eq!(v["suite"]["name"].as_str(), Some("mandu5/jevcompat"));
    assert_eq!(v["suite"]["version"].as_str(), Some(PIN));
    assert_eq!(v["suite"]["commit"].as_str(), Some(PIN));
    assert_eq!(v["passed"].as_u64(), Some(5));
    assert_eq!(v["total"].as_u64(), Some(7));
    assert_eq!(v["failed"].as_u64(), Some(1));
    assert_eq!(v["skipped"].as_u64(), Some(1));
    assert_eq!(v["controls"]["control"].as_str(), Some("pass"));
    assert_eq!(
        v["controls"]["negative_control"].as_str(),
        Some("graded-red")
    );
    assert!(v["controls"]["baseline"].is_null());
}

#[test]
fn jev_refuses_what_it_cannot_read_instead_of_guessing() {
    assert!(report::jev_counts("not json", &[]).is_err());
    assert!(report::jev_counts(r#"{"summary":{}}"#, &[]).is_err());
    let odd = r#"{"results":[{"id":"a","status":"maybe","reason":""}]}"#;
    assert!(report::jev_counts(odd, &[]).is_err());
    let twice = r#"{"results":[{"id":"a","status":"pass"},{"id":"a","status":"pass"}]}"#;
    assert!(report::jev_counts(twice, &[]).is_err());
    let bad = JEV_VERDICT.replace("graded-red", "sort-of-red");
    assert!(report::jev_verdict(&bad).is_err());
    assert!(report::jev_verdict("{}").is_err());
}

const SDK_SUBJECT_OK: &str = "\
\u{1b}[1m============================= test session starts ==============================\u{1b}[0m
collected 20 items

tests/api_resources/test_decisions.py ....................                [100%]

==================================== PASSES ====================================
=========================== short test summary info ============================
PASSED tests/api_resources/test_decisions.py::TestDecisions::test_method_create
\u{1b}[32m============================== \u{1b}[32m\u{1b}[1m20 passed\u{1b}[0m\u{1b}[32m in 3.41s\u{1b}[0m\u{1b}[32m ==============================\u{1b}[0m
";

const SDK_SUBJECT_MIXED: &str = "\
=========================== short test summary info ============================
FAILED tests/api_resources/test_decisions.py::TestDecisions::test_method_create
ERROR tests/api_resources/test_decisions.py::TestAsyncDecisions::test_raw_response_create
==== 1 failed, 15 passed, 2 skipped, 2 errors in 9.10s ====
";

const SDK_NEGATIVE: &str = "\
=========================== short test summary info ============================
======================== 20 failed in 4.02s ========================
";

#[test]
fn pytest_counts_are_the_summary_lines_own() {
    let c = report::pytest_counts(SDK_SUBJECT_OK).expect("counts");
    assert_eq!(
        c,
        Counts {
            passed: 20,
            total: 20,
            failed: 0,
            skipped: 0
        }
    );
    let m = report::pytest_counts(SDK_SUBJECT_MIXED).expect("counts");
    assert_eq!(
        m,
        Counts {
            passed: 15,
            total: 20,
            failed: 3,
            skipped: 2
        }
    );
    assert!(report::pytest_counts("collected 0 items\n").is_err());
}

#[test]
fn pytest_controls_hold_only_when_the_control_passes_every_case_and_the_peer_grades_red() {
    let both = SDK_SUBJECT_OK.repeat(2);
    let ok = Leg {
        log: &both,
        exit: 0,
    };
    let red = Leg {
        log: SDK_NEGATIVE,
        exit: 1,
    };
    assert_eq!(
        report::pytest_controls(20, &ok, &red, true),
        Controls {
            control: "pass",
            negative_control: "graded-red"
        }
    );
    assert!(report::pytest_passes(20, &ok));
    for log in [
        SDK_SUBJECT_OK,
        "=== 19 passed in 1s ===\n=== 21 passed in 2s ===",
        &SDK_SUBJECT_OK.repeat(3),
    ] {
        let partial = Leg { log, exit: 0 };
        assert!(!report::pytest_passes(20, &partial));
        assert_eq!(
            report::pytest_controls(20, &partial, &red, true).control,
            "fail"
        );
    }
    let repeated = Leg {
        log: &SDK_NEGATIVE.repeat(2),
        exit: 1,
    };
    assert_eq!(
        report::pytest_controls(20, &ok, &repeated, true).negative_control,
        "not-red"
    );
    // The peer failed every case but not one saw the 404 marker: the failures are not the peer's.
    assert_eq!(
        report::pytest_controls(20, &ok, &red, false).negative_control,
        "not-red"
    );
    // Exit 1 with the peer's marker seen, but only some cases failed: not graded red.
    let some = Leg {
        log: "==== 3 failed, 17 passed in 4.02s ====\n",
        exit: 1,
    };
    assert_eq!(
        report::pytest_controls(20, &ok, &some, true).negative_control,
        "not-red"
    );
    // Every case failed and the marker was seen, but the judge's exit was not 1.
    for exit in [2, 0] {
        let wrong_exit = Leg {
            log: SDK_NEGATIVE,
            exit,
        };
        assert_eq!(
            report::pytest_controls(20, &ok, &wrong_exit, true).negative_control,
            "not-red",
            "exit {exit}"
        );
    }
    // A negative control that passes grades nothing red.
    assert_eq!(
        report::pytest_controls(20, &ok, &ok, true).negative_control,
        "not-red"
    );
    // A control that did not pass all 20, or whose judge exited non-zero, does not hold.
    let mixed = Leg {
        log: SDK_SUBJECT_MIXED,
        exit: 1,
    };
    assert_eq!(
        report::pytest_controls(20, &mixed, &red, true).control,
        "fail"
    );
    let crashed = Leg {
        log: &both,
        exit: 2,
    };
    assert_eq!(
        report::pytest_controls(20, &crashed, &red, true).control,
        "fail"
    );
}

#[test]
fn sdk_report_carries_the_subjects_counts() {
    let suite = Suite {
        name: "openai/openai-python",
        version: "v3.56.0",
        commit: "de5720ee96e6b8da24a4b6116e92bb24adda70fd",
    };
    let counts = report::pytest_counts(SDK_SUBJECT_MIXED).expect("counts");
    let controls = Controls {
        control: "pass",
        negative_control: "graded-red",
    };
    let v = verdict_value(&report::render_with(&suite, counts, controls, ""));
    assert_eq!(v["suite"]["version"].as_str(), Some("v3.56.0"));
    assert_eq!(v["passed"].as_u64(), Some(15));
    assert_eq!(v["total"].as_u64(), Some(20));
    assert_eq!(v["failed"].as_u64(), Some(3));
    assert_eq!(v["skipped"].as_u64(), Some(2));
    assert!(v["controls"]["baseline"].is_null());
}

/// The SDK's own `./scripts/test` runs two sessions: `==> Running tests` (Pydantic v2), then
/// `==> Running Pydantic v1 tests` (scripts/test-pydantic-v1). Both are the judge's; both are read.
const SDK_TWO_SESSIONS_V1_RED: &str = "\
==> Running tests
=========================== short test summary info ============================
============================== 20 passed in 3.41s ==============================
==> Running Pydantic v1 tests
=========================== short test summary info ============================
==== 3 failed, 17 passed in 4.10s ====
";

const SDK_TWO_SESSIONS_V2_RED: &str = "\
==> Running tests
=========================== short test summary info ============================
==== 1 failed, 19 passed in 3.41s ====
==> Running Pydantic v1 tests
=========================== short test summary info ============================
============================== 20 passed in 4.10s ==============================
";

#[test]
fn every_session_the_sdk_script_prints_is_counted() {
    let c = report::pytest_counts(SDK_TWO_SESSIONS_V1_RED).expect("counts");
    assert_eq!(
        c,
        Counts {
            passed: 37,
            total: 40,
            failed: 3,
            skipped: 0
        }
    );
    let c = report::pytest_counts(SDK_TWO_SESSIONS_V2_RED).expect("counts");
    assert_eq!((c.passed, c.failed, c.total), (39, 1, 40));
}

#[test]
fn a_control_holds_only_when_every_session_passed_every_case() {
    let red = Leg {
        log: SDK_NEGATIVE,
        exit: 1,
    };
    for log in [SDK_TWO_SESSIONS_V1_RED, SDK_TWO_SESSIONS_V2_RED] {
        assert_eq!(
            report::pytest_controls(20, &Leg { log, exit: 0 }, &red, true).control,
            "fail",
            "a red session of the control is not hidden by another session"
        );
    }
}

const JEV_KIT_SUMMARY: &str = r#"{
  "results": [],
  "summary": {
    "verdict": "conformant", "conformant": true, "untested_musts": [],
    "MUST": { "passed": 33, "failed": 0, "skipped": 1, "tested": 33 },
    "SHOULD": { "passed": 13, "failed": 2, "skipped": 0, "tested": 15 }
  }
}"#;

#[test]
fn jev_report_carries_the_kits_verdict_verbatim_and_our_stricter_rule_as_ours() {
    let kit = report::jev_kit(JEV_KIT_SUMMARY).expect("kit");
    // A failed SHOULD leaves the kit's own verdict "conformant"; it is not rewritten.
    assert_eq!(kit.verdict, "conformant");
    assert_eq!((kit.should.passed, kit.should.failed), (13, 2));
    let counts = Counts {
        passed: 46,
        total: 48,
        failed: 2,
        skipped: 0,
    };
    assert!(!report::ours_all_owed_pass(counts, true));
    let verdict = report::jev_verdict(JEV_VERDICT).expect("verdict");
    let suite = Suite {
        name: &verdict.name,
        version: &verdict.revision,
        commit: &verdict.revision,
    };
    let text = report::render_with(
        &suite,
        counts,
        verdict.controls,
        &report::jev_extra(&kit, counts, true),
    );
    let v = verdict_value(&text);
    assert_eq!(v["origin"].as_str(), Some("third-party"));
    assert_eq!(v["kit"]["verdict"].as_str(), Some("conformant"));
    assert_eq!(v["kit"]["SHOULD"]["failed"].as_u64(), Some(2));
    assert_eq!(v["ours"][0]["origin"].as_str(), Some("ours"));
    assert_eq!(v["ours"][0]["passed"].as_bool(), Some(false));
}

#[test]
fn jev_refuses_a_results_file_without_the_kits_summary() {
    assert!(report::jev_kit(r#"{"results":[]}"#).is_err());
    assert!(report::jev_kit(r#"{"summary":{"conformant":false}}"#).is_err());
}

const V2: &str = r#""schema":"busbar.conformance.verdict/2","suite":"decisions-jev""#;

#[test]
fn the_product_verdict_translates_as_the_registered_suites_judge_reads_it() {
    let t = report::translate_verdict;
    let pass = format!(r#"{{{V2},"status":"pass","reason":"","counts":{{"total":24}}}}"#);
    assert_eq!(t(&pass, 0), Ok(("pass", String::new())));
    assert!(t(&pass, 7).unwrap_err().contains("exited 7"));
    let partial = format!(r#"{{{V2},"status":"partial","reason":"first: http.models"}}"#);
    assert_eq!(t(&partial, 1), Ok(("fail", "first: http.models".into())));
    let failed = format!(r#"{{{V2},"status":"failed","reason":"the control leg failed"}}"#);
    assert_eq!(t(&failed, 0).map(|r| r.0), Ok("fail"));
    let not_run = format!(r#"{{{V2},"status":"not-run","reason":"suite disabled"}}"#);
    assert_eq!(t(&not_run, 0), Ok(("not-run", "suite disabled".into())));
    let blank = format!(r#"{{{V2},"status":"not-run","reason":" "}}"#);
    assert!(t(&blank, 1)
        .unwrap_err()
        .contains("expected a reason for not-run"));
    let unknown = format!(r#"{{{V2},"status":"unknown","reason":""}}"#);
    assert!(t(&unknown, 0).unwrap_err().contains("expected status"));
    assert!(t(&pass.replace("decisions-jev", "wrong-suite"), 0)
        .unwrap_err()
        .contains("expected suite decisions-jev"));
    assert!(t(&pass.replace("verdict/2", "verdict/1"), 0)
        .unwrap_err()
        .contains("expected busbar.conformance.verdict/2"));
    assert!(t("{", 0).is_err());
    let big = format!("{pass}{}", " ".repeat(report::MAX_VERDICT_BYTES));
    assert!(t(&big, 0)
        .unwrap_err()
        .contains("exceeds the 1048576-byte limit"));
}

/// The product tool (busbar-conformance) now writes `busbar.conformance.verdict/3` for decisions-jev (conformance-linux
/// job 340848: 47 of 47 passed, judged "expected busbar.conformance.verdict/2"). Its suite, status and reason members
/// are verdict/2's, so it translates the same way.
#[test]
fn the_product_verdict_3_translates_as_verdict_2_does() {
    let t = report::translate_verdict;
    let v3 = r#""schema":"busbar.conformance.verdict/3","suite":"decisions-jev""#;
    let pass = format!(r#"{{{v3},"status":"pass","reason":"","counts":{{"total":47}}}}"#);
    assert_eq!(t(&pass, 0), Ok(("pass", String::new())));
    let partial = format!(r#"{{{v3},"status":"partial","reason":"first: http.models"}}"#);
    assert_eq!(t(&partial, 1), Ok(("fail", "first: http.models".into())));
}

#[test]
fn the_registered_verdict_is_armed_unless_not_run() {
    let v = verdict_value(&report::registered_verdict("fail", "why"));
    assert_eq!(v["suite"].as_str(), Some("jev"));
    assert_eq!(v["armed"].as_bool(), Some(true));
    let v = verdict_value(&report::registered_verdict("not-run", "why"));
    assert_eq!(v["armed"].as_bool(), Some(false));
}

/// Our assertion holds only over the whole frozen inventory: an empty or partial results list, or a
/// requirement the roster does not name, never asserts that every owed requirement passes.
#[test]
fn every_owed_requirement_passes_only_over_the_whole_roster() {
    let roster: Value = busbar_plugin_sdk::json::parse_str(report::ROSTER).expect("roster");
    let ids: Vec<&str> = roster["requirements"]
        .as_object()
        .expect("requirements")
        .iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids.len(), 48, "the README's frozen inventory");
    let results = |ids: &[&str]| {
        let rows: Vec<String> = ids
            .iter()
            .map(|id| format!(r#"{{"id":"{id}","status":"pass"}}"#))
            .collect();
        format!(r#"{{"results":[{}]}}"#, rows.join(","))
    };
    let whole = results(&ids);
    let mut kit = report::jev_kit(JEV_KIT_SUMMARY).unwrap();
    kit.must.skipped = 0;
    kit.should.passed = 15;
    kit.should.failed = 0;
    assert_eq!(report::jev_inventory(&whole, &[], &kit), Ok(()));
    assert!(report::jev_inventory(&results(&[]), &[], &kit).is_err());
    assert!(report::jev_inventory(&results(&ids[1..]), &[], &kit).is_err());
    let mut unknown = ids.clone();
    unknown.push("not.a.requirement");
    assert!(report::jev_inventory(&results(&unknown), &[], &kit).is_err());

    let contradictory = report::jev_kit(JEV_KIT_SUMMARY).unwrap();
    assert!(report::jev_inventory(&whole, &[], &contradictory).is_err());
    kit.should.tested -= 1;
    assert!(report::jev_inventory(&whole, &[], &kit).is_err());
    kit.should.tested += 1;

    let excluded = [String::from("auth.ignored-when-off")];
    let owed: Vec<_> = ids
        .iter()
        .copied()
        .filter(|id| *id != excluded[0])
        .collect();
    kit.must.passed -= 1;
    kit.must.tested -= 1;
    assert_eq!(
        report::jev_inventory(&results(&owed), &excluded, &kit),
        Ok(())
    );
    let skipped = whole.replace(
        r#""auth.ignored-when-off","status":"pass""#,
        r#""auth.ignored-when-off","status":"skip""#,
    );
    assert!(report::jev_inventory(&skipped, &excluded, &kit).is_err());
    kit.must.skipped = 1;
    assert_eq!(report::jev_inventory(&skipped, &excluded, &kit), Ok(()));

    let empty = Counts {
        passed: 0,
        total: 0,
        failed: 0,
        skipped: 0,
    };
    assert!(!report::ours_all_owed_pass(empty, true));
    let all = Counts {
        passed: 48,
        total: 48,
        failed: 0,
        skipped: 0,
    };
    assert!(report::ours_all_owed_pass(all, true));
    assert!(!report::ours_all_owed_pass(all, false));
}
