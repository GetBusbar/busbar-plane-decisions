// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Ensures the version bans in `deny.toml` admit every version the workspace manifest pins exactly.

#![forbid(unsafe_code)]

type Version = (u64, u64, u64);

fn read(relative: &str) -> String {
    let path = format!("{}/../{relative}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

fn version(text: &str) -> Option<Version> {
    let mut parts = text.split('.');
    let parsed: Version = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(parsed)
}

/// The numeric version of the manifest row `name = ...` when it is pinned as `"=X.Y.Z"`.
fn exact_pin(manifest: &str, name: &str) -> Option<Version> {
    manifest.lines().find_map(|line| {
        let row = line.strip_prefix(name)?.strip_prefix(" = ")?;
        let (_, pin) = row.split_once("\"=")?;
        let (pin, _) = pin.split_once('"')?;
        version(pin)
    })
}

/// Whether the ban `<A.B.C` or `>=A.B.C` covers `pin`; `None` for any other range.
fn bans(range: &str, pin: Version) -> Option<bool> {
    if let Some(bound) = range.strip_prefix(">=") {
        version(bound).map(|bound| pin >= bound)
    } else {
        version(range.strip_prefix('<')?).map(|bound| pin < bound)
    }
}

#[test]
fn no_version_ban_rejects_an_exact_workspace_pin() {
    let manifest = read("Cargo.toml");
    let deny = read("deny.toml");
    let mut checked = Vec::new();
    let mut faults = Vec::new();
    for line in deny.lines() {
        let Some((spec, _)) = line
            .trim()
            .strip_prefix("{ crate = \"")
            .and_then(|row| row.split_once('"'))
        else {
            continue;
        };
        let Some((name, range)) = spec.split_once(':') else {
            continue;
        };
        let Some(pin) = exact_pin(&manifest, name) else {
            continue;
        };
        let banned = bans(range, pin).unwrap_or_else(|| panic!("cannot read ban `{spec}`"));
        if banned {
            faults.push(format!(
                "deny.toml bans `{spec}`, but Cargo.toml pins {name} to {pin:?}"
            ));
        }
        checked.push(name);
    }
    assert!(
        checked.contains(&"dimpl"),
        "no dimpl ban was compared with its pin (checked {checked:?})"
    );
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}
