// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! `$CONFORMANCE_OUT/report.json` (busbar.conformance.report/1) for the `jev` and `decisions-openai-sdk` rows.
//! Every count is the judge's OWN output, never a harness tally:
//!
//!   jev                   the `--json` results file jevcompat wrote for the subject leg: one row per
//!                         requirement (`pass`, `fail`, `skip`). A skip of a requirement id that
//!                         jevcompat's own profile declares not applicable (the pin table's `conditional`
//!                         cell, carried by the product tool's verdict as `cases.not_applicable`) is outside
//!                         the total; every other skip is a skip and every failure a failure. Nothing is
//!                         dropped or set aside here (NO-SUITE-HIDE).
//!   decisions-openai-sdk  the SDK's pytest summary line of every session (`=== 3 failed, 17 passed in 9.1s ===`).
//!
//! The controls are read, not decided: jev's from the product tool's verdict, the SDK's from its control and
//! negative legs. Neither judge has a baseline, so `controls.baseline` is null.

use std::collections::BTreeSet;

use busbar_plugin_sdk::json::{JsonContainerTrait, JsonValueTrait, Value};

pub const SCHEMA: &str = "busbar.conformance.report/1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub passed: u64,
    pub total: u64,
    pub failed: u64,
    pub skipped: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Controls {
    /// `pass` | `fail` | `not-run`.
    pub control: &'static str,
    /// `graded-red` | `not-red` | `not-run`.
    pub negative_control: &'static str,
}

pub struct Suite<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub commit: &'a str,
}

fn jstr(value: &str) -> String {
    busbar_plugin_sdk::json::to_string(value).unwrap_or_else(|_| String::from("\"\""))
}

/// The report document with `extra` fields (each starting with a comma) before the closing brace.
pub fn render_with(suite: &Suite, counts: Counts, controls: Controls, extra: &str) -> String {
    format!(
        "{{\"schema\":{},\"suite\":{{\"name\":{},\"version\":{},\"commit\":{}}},\"passed\":{},\"total\":{},\
         \"failed\":{},\"skipped\":{},\"controls\":{{\"control\":{},\"negative_control\":{},\"baseline\":null}}{}}}\n",
        jstr(SCHEMA),
        jstr(suite.name),
        jstr(suite.version),
        jstr(suite.commit),
        counts.passed,
        counts.total,
        counts.failed,
        counts.skipped,
        jstr(controls.control),
        jstr(controls.negative_control),
        extra,
    )
}

/// A level's counts as the kit states them (`summary.MUST` / `summary.SHOULD`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct KitLevel {
    pub passed: u64,
    pub failed: u64,
    pub skipped: u64,
    pub tested: u64,
}

/// The kit's own summary, carried verbatim as the third-party result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kit {
    /// `summary.verdict`: conformant, not conformant, incomplete or not tested.
    pub verdict: String,
    pub must: KitLevel,
    pub should: KitLevel,
}

fn kit_level(summary: &Value, level: &str) -> Result<KitLevel, String> {
    let node = summary
        .get(level)
        .ok_or_else(|| format!("the results summary has no {level}"))?;
    let n = |key: &str| {
        node.get(key)
            .and_then(JsonValueTrait::as_u64)
            .ok_or_else(|| format!("summary.{level}.{key} is not a count"))
    };
    Ok(KitLevel {
        passed: n("passed")?,
        failed: n("failed")?,
        skipped: n("skipped")?,
        tested: n("tested")?,
    })
}

/// jevcompat's own `summary` of its results file, unrecomputed. An absent or malformed summary is an error.
pub fn jev_kit(text: &str) -> Result<Kit, String> {
    let v: Value = busbar_plugin_sdk::json::parse_str(text)
        .map_err(|e| format!("the results are not JSON: {e}"))?;
    let summary = v.get("summary").ok_or("the results file has no summary")?;
    let verdict = summary
        .get("verdict")
        .and_then(JsonValueTrait::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("the results summary has no verdict")?;
    Ok(Kit {
        verdict: String::from(verdict),
        must: kit_level(summary, "MUST")?,
        should: kit_level(summary, "SHOULD")?,
    })
}

/// Our own assertion on the same rows, never the kit's: every owed requirement, MUST and SHOULD, passes
/// (no failure and no skip outside the kit's declared profile), and the rows are the whole inventory.
pub fn ours_all_owed_pass(counts: Counts, complete: bool) -> bool {
    complete
        && counts.total > 0
        && counts.failed == 0
        && counts.skipped == 0
        && counts.passed == counts.total
}

/// The frozen requirement inventory the subject owes (`testing/external-compatibility/roster.json`).
pub const ROSTER: &str = include_str!("../../../testing/external-compatibility/roster.json");

/// Check the full native inventory against the frozen levels before applying profile
/// exclusions to our assertion. The native summary includes skips, even conditional ones.
pub fn jev_inventory(text: &str, not_applicable: &[String], kit: &Kit) -> Result<(), String> {
    let roster: Value = busbar_plugin_sdk::json::parse_str(ROSTER)
        .map_err(|e| format!("the roster is not JSON: {e}"))?;
    let requirements = roster
        .get("requirements")
        .ok_or("the roster has no requirements")?;
    if not_applicable.len() > 1
        || not_applicable
            .iter()
            .any(|id| !matches!(id.as_str(), "auth.bearer" | "auth.ignored-when-off"))
    {
        return Err(String::from("invalid conditional requirement exclusion"));
    }
    let results: Value = busbar_plugin_sdk::json::parse_str(text)
        .map_err(|e| format!("the results are not JSON: {e}"))?;
    let rows = results
        .get("results")
        .and_then(|r| r.as_array())
        .ok_or("the results file has no results list")?;
    let mut seen = BTreeSet::new();
    let (mut must, mut should) = (KitLevel::default(), KitLevel::default());
    for row in rows.iter() {
        let id = row
            .get("id")
            .and_then(JsonValueTrait::as_str)
            .ok_or("a result has no id")?;
        if !seen.insert(id) {
            return Err(format!("requirement id {id:?} is repeated"));
        }
        let level = match requirements
            .get(id)
            .and_then(|r| r.get("level"))
            .and_then(JsonValueTrait::as_str)
        {
            Some("MUST") => &mut must,
            Some("SHOULD") => &mut should,
            _ => return Err(format!("requirement {id:?} has no level in the roster")),
        };
        match row.get("status").and_then(JsonValueTrait::as_str) {
            Some("pass") => level.passed += 1,
            Some("fail") => level.failed += 1,
            Some("skip") => level.skipped += 1,
            other => return Err(format!("{id}: unknown status {other:?}")),
        }
    }
    for (id, _) in requirements.as_object().ok_or("invalid roster")?.iter() {
        if !seen.contains(id) && !not_applicable.iter().any(|n| n == id) {
            return Err(format!("the results omit {id}"));
        }
    }
    must.tested = must.passed + must.failed;
    should.tested = should.passed + should.failed;
    if must != kit.must || should != kit.should {
        return Err(String::from(
            "the requirement rows disagree with the native summary",
        ));
    }
    Ok(())
}

/// The jev row's extra fields: its origin, the kit's verdict verbatim as the third-party result, and our
/// stricter assertion labelled OURS (it fails the job; the kit's verdict is not rewritten).
pub fn jev_extra(kit: &Kit, counts: Counts, complete: bool) -> String {
    let level = |l: &KitLevel| {
        format!(
            "{{\"passed\":{},\"failed\":{},\"skipped\":{},\"tested\":{}}}",
            l.passed, l.failed, l.skipped, l.tested
        )
    };
    format!(
        ",\"origin\":\"third-party\",\"kit\":{{\"verdict\":{},\"MUST\":{},\"SHOULD\":{}}},\
         \"ours\":[{{\"id\":\"jev.every-owed-requirement-passes\",\"origin\":\"ours\",\"passed\":{},\
         \"text\":\"every owed requirement, MUST and SHOULD, passes\"}}]",
        jstr(&kit.verdict),
        level(&kit.must),
        level(&kit.should),
        ours_all_owed_pass(counts, complete),
    )
}

// ---------------------------------------------------------------------------------------------
// jev

/// What the report takes from the product tool's verdict/2 of decisions-jev.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JevVerdict {
    pub name: String,
    pub revision: String,
    pub controls: Controls,
    /// Requirement ids jevcompat's own profile declares not applicable.
    pub not_applicable: Vec<String>,
}

fn control_word(value: Option<&str>) -> Result<&'static str, String> {
    match value {
        Some("pass") => Ok("pass"),
        Some("fail") => Ok("fail"),
        Some("not-run") => Ok("not-run"),
        other => Err(format!("controls.control is {other:?}")),
    }
}

fn negative_word(value: Option<&str>) -> Result<&'static str, String> {
    match value {
        Some("graded-red") => Ok("graded-red"),
        Some("not-red") => Ok("not-red"),
        Some("not-run") => Ok("not-run"),
        other => Err(format!("controls.negative_control is {other:?}")),
    }
}

pub fn jev_verdict(text: &str) -> Result<JevVerdict, String> {
    let v: Value = busbar_plugin_sdk::json::parse_str(text)
        .map_err(|e| format!("the verdict is not JSON: {e}"))?;
    let spec = |key: &str| {
        v.get("spec")
            .and_then(|s| s.get(key))
            .and_then(JsonValueTrait::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .ok_or_else(|| format!("the verdict has no spec.{key}"))
    };
    let controls = v.get("controls").ok_or("the verdict has no controls")?;
    let mut not_applicable = Vec::new();
    if let Some(rows) = v
        .get("cases")
        .and_then(|c| c.get("not_applicable"))
        .and_then(|n| n.as_array())
    {
        for row in rows.iter() {
            let id = row
                .get("id")
                .and_then(JsonValueTrait::as_str)
                .ok_or("a not_applicable case has no id")?;
            not_applicable.push(String::from(id));
        }
    }
    Ok(JevVerdict {
        name: spec("name")?,
        revision: spec("revision")?,
        controls: Controls {
            control: control_word(controls.get("control").and_then(JsonValueTrait::as_str))?,
            negative_control: negative_word(
                controls
                    .get("negative_control")
                    .and_then(JsonValueTrait::as_str),
            )?,
        },
        not_applicable,
    })
}

/// The counts of jevcompat's own results file. An unreadable file, a row with an unknown status, a missing
/// or repeated id is an error: a count is never guessed.
pub fn jev_counts(text: &str, not_applicable: &[String]) -> Result<Counts, String> {
    let v: Value = busbar_plugin_sdk::json::parse_str(text)
        .map_err(|e| format!("the results are not JSON: {e}"))?;
    let rows = v
        .get("results")
        .and_then(|r| r.as_array())
        .ok_or("the results file has no results list")?;
    let mut seen = BTreeSet::new();
    let mut c = Counts {
        passed: 0,
        total: 0,
        failed: 0,
        skipped: 0,
    };
    for row in rows.iter() {
        let id = row
            .get("id")
            .and_then(JsonValueTrait::as_str)
            .filter(|s| !s.is_empty())
            .ok_or("a result has no id")?;
        if !seen.insert(String::from(id)) {
            return Err(format!("requirement id {id:?} is repeated"));
        }
        match row.get("status").and_then(JsonValueTrait::as_str) {
            Some("pass") => c.passed += 1,
            Some("fail") => c.failed += 1,
            Some("skip") if not_applicable.iter().any(|n| n == id) => continue,
            Some("skip") => c.skipped += 1,
            other => return Err(format!("{id}: unknown status {other:?}")),
        }
        c.total += 1;
    }
    Ok(c)
}

// ---------------------------------------------------------------------------------------------
// pytest

/// `line` without ANSI colour sequences (`ESC [ ... m`).
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `(passed, failed, skipped, errors, other)` of EVERY pytest session in the log, in order: each session's final
/// `=== ... in 9.1s ===` line. The SDK's own `./scripts/test` prints two (Pydantic v2, then Pydantic v1), and every
/// one is the judge's. `other` is xfailed + xpassed: they ran, so they are in the total. Deselected cases did not
/// run and are not.
fn pytest_sessions(log: &str) -> Vec<(u64, u64, u64, u64, u64)> {
    let mut found = Vec::new();
    for raw in log.lines() {
        let line = plain(raw);
        let line = line.trim();
        if !line.starts_with('=') || !line.ends_with('=') {
            continue;
        }
        let inner = line.trim_matches('=').trim();
        let Some((counts, time)) = inner.rsplit_once(" in ") else {
            continue;
        };
        if !time.starts_with(|c: char| c.is_ascii_digit()) || !time.contains('s') {
            continue;
        }
        let (mut p, mut f, mut s, mut e, mut x) = (0, 0, 0, 0, 0);
        let mut ok = true;
        for part in counts.split(", ") {
            let Some((n, word)) = part.split_once(' ') else {
                ok = false;
                break;
            };
            let Ok(n) = n.parse::<u64>() else {
                ok = false;
                break;
            };
            match word {
                "passed" => p += n,
                "failed" => f += n,
                "skipped" => s += n,
                "error" | "errors" => e += n,
                "xfailed" | "xpassed" => x += n,
                _ => {}
            }
        }
        if ok {
            found.push((p, f, s, e, x));
        }
    }
    found
}

/// The counts of every pytest session of a leg, summed: failures and errors are failed, as the judge's own
/// summaries say.
pub fn pytest_counts(log: &str) -> Result<Counts, String> {
    let sessions = pytest_sessions(log);
    if sessions.is_empty() {
        return Err("the log has no pytest summary line".into());
    }
    let (p, f, s, e, x) = sessions.iter().fold((0, 0, 0, 0, 0), |a, b| {
        (a.0 + b.0, a.1 + b.1, a.2 + b.2, a.3 + b.3, a.4 + b.4)
    });
    Ok(Counts {
        passed: p,
        total: p + f + s + e + x,
        failed: f + e,
        skipped: s,
    })
}

/// One leg's pytest log and the judge's exit status.
pub struct Leg<'a> {
    pub log: &'a str,
    pub exit: i32,
}

/// A successful SDK run completes both Pydantic sessions. Judge each separately so
/// 19 and 21 passes cannot substitute for two sessions of 20.
pub fn pytest_passes(expect: u64, leg: &Leg) -> bool {
    leg.exit == 0 && pytest_sessions(leg.log) == [(expect, 0, 0, 0, 0); 2]
}

/// The negative leg stops at the first red session. Its JUnit evidence must attribute
/// every failure to the 404 peer.
pub fn pytest_controls(expect: u64, control: &Leg, negative: &Leg, saw_peer: bool) -> Controls {
    let control_holds = pytest_passes(expect, control);
    let negative_red =
        negative.exit == 1 && saw_peer && pytest_sessions(negative.log) == [(0, expect, 0, 0, 0)];
    Controls {
        control: if control_holds { "pass" } else { "fail" },
        negative_control: if negative_red {
            "graded-red"
        } else {
            "not-red"
        },
    }
}

// ---------------------------------------------------------------------------------------------
// the product tool's verdict, as the registered `jev` suite's judge reads it

/// The largest product verdict file that is read.
pub const MAX_VERDICT_BYTES: usize = 1024 * 1024;

/// `busbar.conformance.verdict/2` (or `/3`) of `decisions-jev` into the `(status, reason)` of the registered suite's
/// `busbar.conformance.verdict/1`: product `pass` is `pass` (only when the command exited 0), `not-run` stays
/// `not-run`, `partial` and `failed` become `fail` with the product's reason.
pub fn translate_verdict(text: &str, command_exit: i32) -> Result<(&'static str, String), String> {
    if text.len() > MAX_VERDICT_BYTES {
        return Err(format!(
            "product verdict exceeds the {MAX_VERDICT_BYTES}-byte limit"
        ));
    }
    let v: Value = busbar_plugin_sdk::json::parse_str(text).map_err(|e| format!("{e}"))?;
    // verdict/3 (busbar-conformance since conformance-linux job 340848) keeps verdict/2's suite, status and reason.
    if !matches!(
        v.get("schema").and_then(JsonValueTrait::as_str),
        Some("busbar.conformance.verdict/2" | "busbar.conformance.verdict/3")
    ) {
        return Err(String::from("expected busbar.conformance.verdict/2 or /3"));
    }
    if v.get("suite").and_then(JsonValueTrait::as_str) != Some("decisions-jev") {
        return Err(String::from("expected suite decisions-jev"));
    }
    let status = v.get("status").and_then(JsonValueTrait::as_str);
    let reason = v.get("reason").and_then(JsonValueTrait::as_str);
    let status = match status {
        Some("pass") => "pass",
        Some("partial") => "partial",
        Some("failed") => "failed",
        Some("not-run") => "not-run",
        _ => {
            return Err(String::from(
                "expected status pass, partial, failed or not-run",
            ));
        }
    };
    let reason = match reason {
        Some(r) if status == "pass" || !r.trim().is_empty() => r,
        _ => return Err(format!("expected a reason for {status}")),
    };
    match status {
        "pass" if command_exit != 0 => Err(format!(
            "the verdict says pass but the product command exited {command_exit}"
        )),
        "pass" => Ok(("pass", String::from(reason))),
        "not-run" => Ok(("not-run", String::from(reason))),
        _ => Ok(("fail", String::from(reason))),
    }
}

/// The registered suite's verdict document.
pub fn registered_verdict(status: &str, reason: &str) -> String {
    format!(
        "{{\"schema\":\"busbar.conformance.verdict/1\",\"suite\":\"jev\",\"status\":{},\"armed\":{},\"reason\":{}}}\n",
        jstr(status),
        status != "not-run",
        jstr(reason),
    )
}
