// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Writes `$CONFORMANCE_OUT/report.json` (busbar.conformance.report/1) for a row from the judge's
//! own output (see `report.rs`). Called by the row's launcher in `testing/conformance/`:
//!
//!   conformance_report jev <out dir> <product suite dir>
//!       <product suite dir> is what `busbar-conformance product suite decisions-jev` left: `verdict.json`
//!       and jevcompat's own `subject.json`.
//!   conformance_report jev-run <out dir> -- <busbar-conformance product suite decisions-jev ...>
//!       the evidence-directory lock, the product tool, this report and the registered `verdict.json`.
//!   conformance_report pytest <out dir> <name> <version> <commit> <expected cases>
//!       <control log> <control exit> <negative log> <negative exit> <saw 404 peer: 0|1> <subject log> <subject exit>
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

/// Writes the report; `Ok` says whether our own assertion (every owed requirement passes) holds.
fn jev(args: &[String]) -> Result<bool, String> {
    let [out, suite_dir] = args else {
        return Err(String::from(
            "usage: conformance_report jev <out dir> <product suite dir>",
        ));
    };
    let dir = Path::new(suite_dir);
    let verdict = report::jev_verdict(&read(&dir.join("verdict.json"))?)?;
    let subject = read(&dir.join("subject.json"))?;
    let counts = report::jev_counts(&subject, &verdict.not_applicable)?;
    let kit = report::jev_kit(&subject)?;
    // The assertion is ours only over the frozen roster: a partial or empty inventory never passes.
    let complete = match report::jev_inventory(&subject, &verdict.not_applicable, &kit) {
        Ok(()) => true,
        Err(why) => {
            eprintln!("conformance_report: jev inventory: {why}");
            false
        }
    };
    let suite = Suite {
        name: &verdict.name,
        version: &verdict.revision,
        commit: &verdict.revision,
    };
    write(
        Path::new(out),
        &report::render_with(
            &suite,
            counts,
            verdict.controls,
            &report::jev_extra(&kit, counts, complete),
        ),
    )?;
    Ok(report::ours_all_owed_pass(counts, complete))
}

fn pytest(args: &[String]) -> Result<(), String> {
    let [out, name, version, commit, expect, control_log, control_exit, negative_log, negative_exit, saw, subject_log, subject_exit] =
        args
    else {
        return Err(String::from(
            "usage: conformance_report pytest <out dir> <name> <version> <commit> <expected cases> <control log> <control exit> <negative log> <negative exit> <saw 404 peer> <subject log> <subject exit>",
        ));
    };
    let expect: u64 = expect
        .parse()
        .map_err(|_| format!("expected cases: {expect}"))?;
    let exit = |s: &String| s.parse::<i32>().map_err(|_| format!("exit status: {s}"));
    let control_text = read(Path::new(control_log))?;
    let negative_text = read(Path::new(negative_log))?;
    let subject_text = read(Path::new(subject_log))?;
    let subject: Counts = report::pytest_counts(&subject_text)?;
    let passed = report::pytest_passes(
        expect,
        &Leg {
            log: &subject_text,
            exit: exit(subject_exit)?,
        },
    );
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
    let extra = format!(
        r#","origin":"ours","ours":[{{"id":"sdk.both-sessions-pass","origin":"ours","passed":{passed},"text":"both SDK sessions pass every expected case"}}]"#
    );
    write(
        Path::new(out),
        &report::render_with(&suite, subject, controls, &extra),
    )?;
    // The launcher uses this assessment directly, after the evidence is written.
    let assessment = match (controls.control, controls.negative_control, passed) {
        ("pass", "graded-red", true) => "pass",
        ("pass", "graded-red", false) => "subject",
        ("pass", _, _) => "negative",
        _ => "control",
    };
    println!("{assessment}");
    Ok(())
}

/// `jev-run <out dir> -- <product command...>`: owns the evidence directory (an exclusive lock held for the
/// whole run, a symbolic link refused), clears the previous verdicts, runs the product tool, writes
/// `report.json` from its output (none when it cannot be read) and the registered suite's `verdict.json`.
/// Exit: 2 when the directory cannot be owned or the verdict written, else the product's exit, else 1 on a
/// verdict that is not a pass.
fn jev_run(args: &[String]) -> ExitCode {
    let die = |why: String| {
        eprintln!("external-jev: {why}");
        ExitCode::from(2)
    };
    let [out, dashes, command @ ..] = args else {
        return die(String::from(
            "usage: conformance_report jev-run <out dir> -- <command...>",
        ));
    };
    let Some((program, program_args)) = command.split_first().filter(|_| dashes == "--") else {
        return die(String::from(
            "usage: conformance_report jev-run <out dir> -- <command...>",
        ));
    };
    // The caller's own final entry, trailing slashes and `/.` aside.
    let mut entry = out.as_str();
    while entry.len() > 1 && (entry.ends_with('/') || entry.ends_with("/.")) {
        let cut = entry.rfind('/').unwrap_or(0);
        entry = if cut == 0 { "/" } else { &entry[..cut] };
    }
    let out_path = Path::new(entry);
    match std::fs::symlink_metadata(out_path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return die(format!(
                "the evidence directory is a symbolic link: {entry}"
            ));
        }
        _ => {}
    }
    if let Err(e) = std::fs::create_dir_all(out_path) {
        return die(format!("could not create the evidence directory: {e}"));
    }
    let lock = match std::fs::File::open(out_path) {
        Ok(f) => f,
        Err(e) => return die(format!("could not open the evidence directory: {e}")),
    };
    if let Err(e) = lock.try_lock() {
        return die(format!("could not prepare the evidence directory: {e}"));
    }
    let suite_dir = out_path.join("decisions-jev");
    if let Ok(meta) = std::fs::symlink_metadata(&suite_dir) {
        if !meta.is_dir() {
            return die(format!(
                "could not prepare the evidence directory: {} is not a directory",
                suite_dir.display()
            ));
        }
    }
    for stale in [
        out_path.join("report.json"),
        out_path.join("verdict.json"),
        suite_dir.join("verdict.json"),
        // The product writes a fresh subject; a previous run's must never be read for this one.
        suite_dir.join("subject.json"),
    ] {
        match std::fs::remove_file(&stale) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return die(format!("could not clear {}: {e}", stale.display())),
        }
    }
    let rc = match std::process::Command::new(program)
        .args(program_args)
        .status()
    {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            eprintln!("external-jev: {program}: {e}");
            127
        }
    };
    let ours = jev(&[out.clone(), suite_dir.display().to_string()]);
    if let Err(why) = &ours {
        eprintln!("external-jev: no report.json written ({why})");
    }
    let (status, reason) = match std::fs::read(suite_dir.join("verdict.json")) {
        Ok(bytes) => String::from_utf8(bytes)
            .map_err(|e| e.to_string())
            .and_then(|text| report::translate_verdict(&text, rc))
            .unwrap_or_else(|why| ("fail", format!("decisions-jev/verdict.json: {why}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
            "fail",
            format!("decisions-jev/verdict.json: no verdict file (product command exit {rc})"),
        ),
        Err(e) => ("fail", format!("decisions-jev/verdict.json: {e}")),
    };
    // A product pass stands only with its report and our own assertion; the product's verdict
    // stays in decisions-jev/ as the third-party result.
    let (status, reason) = match (status, &ours) {
        ("pass", Err(why)) => ("fail", format!("no report.json written: {why}")),
        ("pass", Ok(false)) => (
            "fail",
            String::from("ours: jev.every-owed-requirement-passes does not hold"),
        ),
        _ => (status, reason),
    };
    let text = report::registered_verdict(status, &reason);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out_path.join("verdict.json"))
        .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
    if let Err(e) = written {
        return die(format!("could not write verdict.json: {e}"));
    }
    drop(lock);
    match (rc, status) {
        (0, "pass") => ExitCode::SUCCESS,
        (0, _) => ExitCode::from(1),
        (rc, _) => ExitCode::from(u8::try_from(rc).unwrap_or(1)),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("jev-run") {
        return jev_run(&args[1..]);
    }
    let result = match args.split_first() {
        Some((kind, rest)) if kind == "jev" => jev(rest).map(|_| ()),
        Some((kind, rest)) if kind == "pytest" => pytest(rest),
        _ => Err(String::from(
            "usage: conformance_report <jev|jev-run|pytest> ...",
        )),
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
    jev(args).map(|_| ())
}

#[cfg(test)]
#[path = "../../tests/conformance_cli.rs"]
mod conformance_cli;
