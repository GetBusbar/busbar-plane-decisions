// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Regression guards for decisions plane request-path performance invariants (P21):
//! - Stack-backed `SmallMap` in `ir/decision.rs::array_slots` (no per-call `BTreeMap::new()`).
//! - Cross-dialect `upstream()` skips redundant full-body `decision::document` validation when
//!   already validated on arrival/rewrite or an earlier failover candidate.
//! - Request-path lint markers across all hot modules and zero `serde_json::Value` DOM usage.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

fn src(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join(relative)
}

fn read_src(relative: &str) -> String {
    std::fs::read_to_string(src(relative)).expect("source file")
}

/// Extract the brace-balanced body of the function whose signature starts with `needle`.
fn fn_body<'a>(source: &'a str, needle: &str) -> &'a str {
    let start = source
        .find(needle)
        .unwrap_or_else(|| panic!("missing function `{needle}`"));
    let bytes = source.as_bytes();
    let mut i = start;
    while i < bytes.len() && bytes[i] != b'{' {
        i += 1;
    }
    assert!(i < bytes.len(), "missing body for `{needle}`");
    let body_start = i;
    let mut depth = 0usize;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if bytes[i] == b'\'' {
            if bytes.get(i + 1) == Some(&b'\\') {
                i = (i + 3).min(bytes.len());
                if bytes.get(i) == Some(&b'\'') {
                    i += 1;
                }
                continue;
            } else if bytes.get(i + 2) == Some(&b'\'') {
                i += 3;
                continue;
            }
        }
        match bytes[i] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[body_start..=i];
                }
            }
            _ => {}
        }
        i += 1;
    }
    panic!("unterminated body for `{needle}`");
}

#[test]
fn array_slots_uses_stack_backed_small_map() {
    let decision = read_src("ir/decision.rs");
    let body = fn_body(&decision, "pub(crate) fn array_slots");
    assert!(
        !body.contains("BTreeMap::new()"),
        "array_slots must not allocate a BTreeMap per choice response; use doc::SmallMap"
    );
    assert!(
        body.contains("SmallMap::new()"),
        "array_slots must use stack-backed doc::SmallMap::new()"
    );
}

#[test]
fn upstream_reuses_validated_document_state() {
    let plane = read_src("plane.rs");
    let upstream = fn_body(&plane, "fn upstream(");
    assert!(
        upstream.contains("Self::prepare_upstream("),
        "upstream must delegate preparation to Decisions::prepare_upstream"
    );
    let body = fn_body(&plane, "fn prepare_upstream(");
    assert!(
        body.contains("write_request_with(") && body.contains("document_validated"),
        "prepare_upstream must pass session.document_validated to write_request_with to avoid redundant full-body validation"
    );
}

#[test]
fn hot_modules_keep_request_path_markers_and_zero_serde_json_value_dom() {
    let lib = read_src("lib.rs");
    for module in [
        "mod codec;",
        "mod dialect;",
        "mod doc;",
        "mod driven;",
        "mod ir;",
        "mod ops;",
        "mod plane;",
        "mod listing;",
        "mod reading;",
        "mod spans;",
    ] {
        let pos = lib
            .find(module)
            .unwrap_or_else(|| panic!("missing `{module}` in lib.rs"));
        let window_start = pos.saturating_sub(500);
        let preamble = &lib[window_start..pos];
        assert!(
            preamble.contains("// busbar:request-path"),
            "`{module}` in lib.rs is missing `// busbar:request-path` marker"
        );
    }

    let doc = read_src("doc.rs");
    let prod_doc = doc.split("#[cfg(test)]\nmod tests").next().unwrap_or(&doc);
    for line in prod_doc.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        assert!(
            !trimmed.contains("serde_json::Value"),
            "doc.rs production code must not use serde_json::Value: {trimmed}"
        );
    }
}
