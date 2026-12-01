// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Writes `$CONFORMANCE_OUT/report.json` (busbar.conformance.report/1) for a third-party row from the judge's
//! own output (see `report.rs`). Called by the row's launcher in `testing/conformance/`:
//!
//!   conformance_report jev <out dir> <product suite dir>
//!       <product suite dir> is what `busbar-conformance product suite decisions-jev` left: `verdict.json`
//!       and jevcompat's own `subject.json`.
//!   conformance_report pytest <out dir> <name> <version> <commit> <expected cases>
//!       <control log> <control exit> <negative log> <negative exit> <saw 404 peer: 0|1> <subject log>
//!
//! Exit 0 with the report written; exit 1 with the reason on stderr and NO report when the judge's output
//! cannot be read (the row is then not-run: a count is never guessed).

mod report;

use std::path::Path;
use std::process::ExitCode;

use report::{Controls, Counts, Leg, Suite};

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn write(out: &Path, text: &str) -> Result<(), String> {
    let path = out.join("report.json");
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn jev(args: &[String]) -> Result<(), String> {
    let [out, suite_dir] = args else {
        return Err(String::from(
            "usage: conformance_report jev <out dir> <product suite dir>",
        ));
    };
    let dir = Path::new(suite_dir);
    let verdict = report::jev_verdict(&read(&dir.join("verdict.json"))?)?;
    let counts = report::jev_counts(&read(&dir.join("subject.json"))?, &verdict.not_applicable)?;
    let suite = Suite {
        name: &verdict.name,
        version: &verdict.revision,
        commit: &verdict.revision,
    };
    write(
        Path::new(out),
        &report::render(&suite, counts, verdict.controls),
    )
}

fn pytest(args: &[String]) -> Result<(), String> {
    let [out, name, version, commit, expect, control_log, control_exit, negative_log, negative_exit, saw, subject_log] =
        args
    else {
        return Err(String::from("usage: conformance_report pytest <out dir> <name> <version> <commit> <expected cases> <control log> <control exit> <negative log> <negative exit> <saw 404 peer> <subject log>"));
    };
    let expect: u64 = expect
        .parse()
        .map_err(|_| format!("expected cases: {expect}"))?;
    let exit = |s: &String| s.parse::<i32>().map_err(|_| format!("exit status: {s}"));
    let control_text = read(Path::new(control_log))?;
    let negative_text = read(Path::new(negative_log))?;
    let subject: Counts = report::pytest_counts(&read(Path::new(subject_log))?)?;
    let controls: Controls = report::pytest_controls(
        expect,
        &Leg {
            log: &control_text,
            exit: exit(control_exit)?,
        },
        &Leg {
            log: &negative_text,
            exit: exit(negative_exit)?,
        },
        saw == "1",
    );
    let suite = Suite {
        name,
        version,
        commit,
    };
    write(Path::new(out), &report::render(&suite, subject, controls))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.split_first() {
        Some((kind, rest)) if kind == "jev" => jev(rest),
        Some((kind, rest)) if kind == "pytest" => pytest(rest),
        _ => Err(String::from("usage: conformance_report <jev|pytest> ...")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("conformance_report: {why}");
            ExitCode::FAILURE
        }
    }
}

/// Exercise the same file-to-report path without spawning a second compiler in tests.
#[cfg(test)]
pub(crate) fn test_jev(args: &[String]) -> Result<(), String> {
    jev(args)
}
