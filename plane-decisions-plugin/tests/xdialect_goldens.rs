// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! BYTE GOLDENS OF THE SERVED PAIRS (card DECISIONS-IR; review 21 Nov: "CI-recorded byte goldens of
//! the served cells before any move"). Every served row of `xdialect/cells.tsv` is driven through the
//! safe test host as the engine's runner drives it on the real binary: the caller's request, the
//! attempt at a member of the row's upstream dialect, the scripted far-end answer. What the far end
//! is sent (method, path, headers, body) and what the caller is answered (status, headers, body,
//! billed usage) is held byte for byte in `xdialect/goldens.tsv`, so moving the plane onto its IR
//! (core <> IR <> dialects) is proven to change no byte on any served pair.
//!
//! The goldens were recorded by CI on the code before the move: when the file is missing or differs,
//! the test writes what it saw to `$CARGO_TARGET_TMPDIR/xdialect-goldens.tsv` and prints it whole,
//! one cell a line (see `one_cell_a_line`), between `--- goldens` markers. A change that is meant to move bytes (a card that changes a
//! served pair) records the new lines and says why in its notes.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use busbar_plugin_sdk::json::{JsonContainerTrait, JsonValueMutTrait, JsonValueTrait, Value};
use busbar_plugin_sdk::{
    plane as p,
    records::{tag, Reply, U32Rec, Writer},
    types::{Bytes, Pair, Str},
};
use busbar_plugin_test::spec::{Case, Expect, Table};
use busbar_plugin_test::suites::{harness::Harness, PlaneIn};
use busbar_plugin_test::{FakeNeeds, PlaneOut, TargetIn};

/// The plane's caller routes, as the table names them (the same rows as `xdialect_table.rs`).
const CALLERS: &[(&str, u32, &str, &str)] = &[
    ("jev", 1, "/v1/systemone", "decide"),
    ("nanojev", 2, "/api/evaluate", "decide"),
    ("classify", 3, "/busbar/decisions/v1/classify", "classify"),
    ("openai-decisions", 4, "/v1/decisions", "decide"),
];

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vendor_spec/xdialect")
}

/// The upstream model deploy.yaml maps each dialect's member to (the attempt's `Target.member`).
fn member_model(dialect: &str) -> String {
    if dialect == "gemini-decisions" {
        "gemini-decision-1".to_owned()
    } else {
        format!("m-{dialect}")
    }
}

/// A spelling with the cell's dialects written in for `{upstream}` and `{caller}`.
fn expanded(value: &Value, caller: &str, upstream: &str) -> Value {
    let text = busbar_plugin_sdk::json::to_string(value).expect("a spelling serializes");
    let text = text
        .replace("{upstream}", upstream)
        .replace("{caller}", caller);
    busbar_plugin_sdk::json::parse_str(&text).expect("an expanded spelling is JSON")
}

/// Bytes as one TSV-safe field: printable ASCII as it is, everything else escaped.
fn field(bytes: &[u8]) -> String {
    bytes.escape_ascii().to_string()
}

/// One served row, driven whole: the lines of its golden.
fn drive(caller: &str, upstream: &str, case: &Case) -> Vec<String> {
    let &(_, route, expected_path, _) = CALLERS
        .iter()
        .find(|(c, ..)| *c == caller)
        .expect("every row's caller is a route (xdialect_table.rs)");
    let spelling = expanded(&case.caller[caller], caller, upstream);
    let whole = &spelling["whole"];
    let path = whole
        .get("path")
        .and_then(JsonValueTrait::as_str)
        .expect("the fixture spells a caller path");
    assert_eq!(path, expected_path, "{}: {caller} caller path", case.id);
    let body = whole
        .get("body")
        .map(|b| busbar_plugin_sdk::json::to_vec(b).expect("a body serializes"))
        .unwrap_or_default();
    let mut names: Vec<(String, String)> = Vec::new();
    if let Some(content_type) = whole.get("content_type").and_then(JsonValueTrait::as_str) {
        names.push(("content-type".to_owned(), content_type.to_owned()));
    }
    if let Some(headers) = whole.get("headers").and_then(|headers| headers.as_object()) {
        for (name, value) in headers.iter() {
            let value = value.as_str().expect("a caller header is a string");
            names.push((name.to_owned(), value.to_owned()));
        }
    }
    let headers: Vec<Pair<'_>> = names
        .iter()
        .map(|(name, value)| Pair {
            name: Str::new(name),
            value: Bytes::new(value.as_bytes()),
        })
        .collect();
    let answer = expanded(
        &case.upstream[upstream]["whole"]["answer"],
        caller,
        upstream,
    );
    // The pair-table runner defaults a missing or unreadable status to 200.
    let status = answer
        .get("status")
        .and_then(JsonValueTrait::as_u64)
        .and_then(|s| u16::try_from(s).ok())
        .unwrap_or(200);
    let answer_body = answer
        .get("body")
        .map(|b| busbar_plugin_sdk::json::to_vec(b).expect("an answer serializes"))
        .unwrap_or_default();

    let mut lines = vec![format!("cell\t{caller}\t{upstream}\t{}", case.id)];
    // One host per row, as the runner gives each row its own unit.
    let harness = Harness::admit(&busbar_plane_decisions::PLUGIN, FakeNeeds::new())
        .expect("the plane admits");
    let port = harness
        .open_plane("xdialect-goldens", b"{}")
        .expect("the plane opens");
    let request = PlaneIn {
        route,
        flags: 0,
        auth: 1,
        method: "POST",
        path,
        query: "",
        headers: &headers,
        identity: &[],
        request_id: 1,
        carrier: 0,
        work: "",
        ticket_record: &[],
    };
    let mut down = Vec::new();
    let mut session = port
        .request(&request, &body, &mut |out| take(&mut down, out))
        .expect("the request is taken");
    let model = member_model(upstream);
    let target = TargetIn {
        attempt: 1,
        flags: 0,
        protocol: upstream,
        member: &model,
        base_path: "",
        upstream: "http://127.0.0.1:9",
        provider: "xdialect-goldens",
        params: &[],
        admission: &[],
    };
    let mut up_body = Vec::new();
    port.upstream(&mut session, &target, &mut |out| match out {
        PlaneOut::UpMethod(value) => lines.push(format!("up\tmethod\t{value}")),
        PlaneOut::UpPath(value) => lines.push(format!("up\tpath\t{value}")),
        PlaneOut::UpBody(value) => up_body.extend_from_slice(value),
        PlaneOut::Header(name, value) => {
            lines.push(format!("up\theader\t{name}\t{}", field(value)));
        }
        PlaneOut::Attempt { verdict, .. } => lines.push(format!("up\tverdict\t{verdict}")),
        _ => {}
    })
    .expect("the attempt is written");
    lines.push(format!("up\tbody\t{}", field(&up_body)));
    let mut head = Reply::new();
    head.put_pod(
        tag::H_STATUS,
        &U32Rec {
            value: u32::from(status),
            _r: 0,
        },
    )
    .expect("a status");
    head.put_pair(tag::PAIR, "content-type", b"application/json")
        .expect("a document type");
    let none: &[u8] = &[];
    let pieces = [
        (p::P_HEAD, head.as_bytes()),
        (p::P_BODY, answer_body.as_slice()),
        (p::P_END, none),
    ];
    for (flags, bytes) in pieces {
        port.piece(
            &mut session,
            p::FROM_UPSTREAM,
            0,
            flags,
            bytes,
            &mut |out| {
                take(&mut down, out);
            },
        )
        .expect("the far end's answer is read");
    }
    port.end(session, &mut |out| take(&mut down, out))
        .expect("the request ends");
    lines.extend(down);
    lines
}

/// What the caller is answered, the unit bills and the plane audits, one line each; the body whole
/// on one line.
fn take(down: &mut Vec<String>, out: PlaneOut<'_>) {
    match out {
        PlaneOut::Respond { status } => down.push(format!("down\tstatus\t{status}")),
        PlaneOut::Header(name, value) => {
            down.push(format!("down\theader\t{name}\t{}", field(value)));
        }
        PlaneOut::Body(piece) => match down.last_mut() {
            Some(last) if last.starts_with("down\tbody\t") => {
                last.push_str(&field(piece));
            }
            _ => down.push(format!("down\tbody\t{}", field(piece))),
        },
        PlaneOut::Ledger {
            thing,
            total_micros,
        } => down.push(format!("down\tledger\t{thing}\t{total_micros}")),
        PlaneOut::Audit {
            verdict,
            action,
            resource,
        } => down.push(format!(
            "down\taudit\t{verdict}\t{action}\t{}",
            field(resource.as_bytes())
        )),
        _ => {}
    }
}

#[test]
fn goldens_default_missing_or_unreadable_status_to_200() {
    let table = Table::load(&dir()).unwrap_or_else(|why| panic!("the table is refused:\n{why}"));
    let dialect = "openai-decisions";
    let case = &table.cases["openai-predicate"];
    let explicit = drive(dialect, dialect, case);
    for status in [
        None,
        Some(busbar_plugin_sdk::json::json!("400")),
        Some(busbar_plugin_sdk::json::json!(65_536)),
    ] {
        let mut case = case.clone();
        let spelling = case
            .upstream
            .get_mut(dialect)
            .expect("the case scripts OpenAI");
        let answer = spelling["whole"]["answer"]
            .as_object_mut()
            .expect("the scripted answer is an object");
        if let Some(status) = status {
            answer.insert("status", status);
        } else {
            answer
                .remove(&"status")
                .expect("the pinned fixture spells HTTP 200");
        }
        assert_eq!(drive(dialect, dialect, &case), explicit);
    }
}

#[test]
fn every_served_pair_is_byte_for_byte_its_golden() {
    let table = Table::load(&dir()).unwrap_or_else(|why| panic!("the table is refused:\n{why}"));
    let mut seen = String::new();
    let mut served = 0usize;
    let served_cells = table
        .cells
        .iter()
        .filter(|cell| !matches!(cell.expect, Expect::Refused(_)));
    for cell in served_cells {
        served += 1;
        let case = &table.cases[&cell.case];
        for line in drive(&cell.caller, &cell.upstream, case) {
            writeln!(seen, "{line}").expect("a string takes a line");
        }
    }
    assert!(served > 0, "the table serves no pair");
    let golden_path = dir().join("goldens.tsv");
    let golden = std::fs::read_to_string(&golden_path).unwrap_or_default();
    if golden != seen {
        let recorded = Path::new(env!("CARGO_TARGET_TMPDIR")).join("xdialect-goldens.tsv");
        std::fs::write(&recorded, &seen).expect("the recording is written");
        let first = golden
            .lines()
            .zip(seen.lines())
            .enumerate()
            .find(|(_, (want, got))| want != got)
            .map_or_else(
                || "one side is longer".to_owned(),
                |(n, (want, got))| format!("line {}:\n  golden: {want}\n  seen:   {got}", n + 1),
            );
        panic!(
            "{} served rows differ from {} (or it is missing); first difference at {first}\n\
             recorded at {}\n--- goldens (one cell a line: {TAB} is a tab, {NEWLINE} ends a line) ---\n\
             {}--- end goldens ---",
            served,
            golden_path.display(),
            recorded.display(),
            one_cell_a_line(&seen)
        );
    }
}

/// What stands for a tab in the printed goldens. Every golden field is ASCII (`field` escapes
/// the bytes), so this sign never stands for itself.
const TAB: char = '\u{2409}';
/// What ends a golden line inside its cell's printed line.
const NEWLINE: char = '\u{2424}';

/// The goldens printed one cell a line, tabs and in-cell line ends as visible signs: the CI
/// report of a failed test keeps neither tabs nor more than a few hundred lines, so the whole
/// table is printed in a form that reaches the reader byte for byte once the signs are turned
/// back (`perl -CSD -ne 'chomp; s/\x{2424}/\n/g; s/\x{2409}/\t/g; print'`).
fn one_cell_a_line(seen: &str) -> String {
    let mut printed = String::with_capacity(seen.len());
    for line in seen.lines() {
        if line.starts_with("cell\t") && !printed.is_empty() {
            printed.push('\n');
        }
        for ch in line.chars() {
            printed.push(if ch == '\t' { TAB } else { ch });
        }
        printed.push(NEWLINE);
    }
    printed.push('\n');
    printed
}
