// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Verifies `x-rests-on` provenance citations in `tests/vendor_spec/xdialect/*.schema.json`.

use std::fs;
use std::path::{Path, PathBuf};

use busbar_plugin_sdk::json::{JsonContainerTrait, JsonValueTrait, Value};

fn json_val<V: JsonContainerTrait + JsonValueTrait>(v: &V) -> &V {
    v
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the plugin crate sits in the workspace")
        .to_path_buf()
}

fn schemas() -> Vec<(String, Value)> {
    let dir = root().join("plane-decisions-plugin/tests/vendor_spec/xdialect");
    let mut found = Vec::new();
    for entry in fs::read_dir(&dir).expect("the xdialect directory is readable") {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.ends_with(".schema.json") {
            let text = fs::read(&path).unwrap();
            let value: Value = busbar_plugin_sdk::json::parse(&text)
                .unwrap_or_else(|e| panic!("{name} is no JSON: {e}"));
            let _ = json_val(&value);
            found.push((name, value));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(
        !found.is_empty(),
        "no transcription found in {}",
        dir.display()
    );
    found
}

#[test]
fn every_transcription_rests_on_pinned_lines_that_exist() {
    let mut faults = Vec::new();
    for (name, schema) in schemas() {
        let Some(rests) = schema.get("x-rests-on").and_then(|r| r.as_array()) else {
            faults.push(format!("{name} names no pinned line it rests on"));
            continue;
        };
        for rest in rests.iter() {
            let (Some(document), Some(says)) = (
                rest.get("document").and_then(|d| d.as_str()),
                rest.get("says").and_then(|s| s.as_str()),
            ) else {
                faults.push(format!(
                    "{name}: a rests-on entry names no document and words"
                ));
                continue;
            };
            match fs::read_to_string(root().join(document)) {
                Ok(text) if text.contains(says) => {}
                Ok(_) => faults.push(format!("{name}: {document} does not say {says:?}")),
                Err(e) => faults.push(format!("{name}: {document} is not in this checkout ({e})")),
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// Each `up body` golden row holds the body as the inside of a JSON string; unescaped, it is the
/// JSON document the far end receives.
#[test]
fn every_golden_upstream_body_is_json() {
    let path = root().join("plane-decisions-plugin/tests/vendor_spec/xdialect/goldens.tsv");
    let text = fs::read_to_string(&path).expect("the goldens are readable");
    let mut checked = 0;
    let mut faults = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let Some(raw) = line.strip_prefix("up\tbody\t") else {
            continue;
        };
        let at = n + 1;
        let body: String = busbar_plugin_sdk::json::parse(format!("\"{raw}\"").as_bytes())
            .unwrap_or_else(|e| panic!("goldens.tsv:{at}: the body does not unescape: {e}"));
        if let Err(e) = busbar_plugin_sdk::json::parse::<Value>(body.as_bytes()) {
            faults.push(format!(
                "goldens.tsv:{at}: the upstream body is no JSON: {e}"
            ));
        }
        checked += 1;
    }
    assert!(checked > 0, "no upstream body found in {}", path.display());
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
fn the_classify_label_bound_is_stated_in_utf8_bytes() {
    let (_, schema) = schemas()
        .into_iter()
        .find(|(name, _)| name == "busbar-decisions.schema.json")
        .expect("Busbar's own contract is transcribed");
    let label = [
        "$defs",
        "ClassifyRequest",
        "properties",
        "tiers",
        "items",
        "properties",
        "label",
    ]
    .into_iter()
    .try_fold(&schema, |at, key| at.get(key))
    .expect("the classify request states a tier label");
    let bytes = label
        .get("x-max-utf8-bytes")
        .and_then(|v| v.as_u64())
        .expect("UTF-8 byte limit");
    assert_eq!(bytes, 128);
    assert_eq!(label.get("maxLength").and_then(|v| v.as_u64()), Some(128));

    // Apply the extension to decoded labels in the contract cases. JSON Schema's
    // character limit alone accepts both of these boundary examples.
    let fits = |text: &str| text.len() as u64 <= bytes;
    assert!(fits(&"é".repeat(64)));
    assert!(!fits(&"é".repeat(65)));
    let cases = root().join("plane-decisions-plugin/tests/vendor_spec/xdialect/cases");
    let mut checked = 0;
    for entry in fs::read_dir(cases).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let case: Value = busbar_plugin_sdk::json::parse(&fs::read(&path).unwrap()).unwrap();
        let Some(caller) = case["caller"].get("classify") else {
            continue;
        };
        for tier in caller["whole"]["body"]["tiers"]
            .as_array()
            .expect("classify tiers")
            .iter()
        {
            let text = tier["label"].as_str().expect("tier label");
            assert!(
                fits(text),
                "{}: label exceeds {bytes} UTF-8 bytes",
                path.display()
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no classify tier labels checked");
}
