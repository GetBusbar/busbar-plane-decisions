// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Ensures production plugin sources reference no raw `busbar_plugin_sdk` wire modules or tags.

use std::collections::BTreeSet;

const ROOT: &str = "busbar_plugin_sdk";

const MODULES: &[&str] = &[
    "__wire", "records", "ffi", "types", "call", "wire", "bridge", "kinds",
];

const PAIRS: &[(&str, &str)] = &[
    ("need", "need"),
    ("need", "ChainBytes"),
    ("host", "Host"),
    ("host", "HostFns"),
    ("secret", "tag"),
    ("auth", "tag"),
    ("hook", "tag"),
    ("export", "tag"),
    ("store", "tag"),
    ("plane", "tag"),
    ("transport", "tag"),
];

const ITEMS: &[&str] = &["Call", "RawOut", "Status", "HostFns"];

#[derive(PartialEq)]
enum Tok {
    Word(String),
    Path,
    Open,
    Close,
    Comma,
    Other,
}

fn scan(src: &str) -> Vec<(usize, String)> {
    let toks = tokens(src);
    let names = sdk_names(&toks);
    let mut found = Vec::new();
    // The depth inside a group a path leads to, as in `a::{b, c}`: its members extend that path.
    let mut grouped = 0_usize;
    for (i, (_, tok)) in toks.iter().enumerate() {
        let extends = grouped > 0 || (i > 0 && toks[i - 1].1 == Tok::Path);
        match tok {
            Tok::Open if extends => grouped += 1,
            Tok::Close => grouped = grouped.saturating_sub(1),
            Tok::Word(word)
                if (word == ROOT || !extends)
                    && toks.get(i + 1).is_some_and(|t| t.1 == Tok::Path) =>
            {
                for (_, path) in names.iter().filter(|(name, _)| name == word) {
                    walk_tree(&toks, i + 2, &mut path.clone(), &mut found);
                }
            }
            _ => {}
        }
    }
    found
}

/// Each local name the `use` items bind to the SDK root or to a path one segment below it, with
/// that path. A deeper path is not kept: no banned path starts with one.
fn sdk_names(toks: &[(usize, Tok)]) -> BTreeSet<(String, Vec<String>)> {
    let mut imports = Vec::new();
    for (i, (_, tok)) in toks.iter().enumerate() {
        if matches!(tok, Tok::Word(word) if word == "use") {
            use_leaves(toks, i + 1, &mut Vec::new(), &mut imports);
        }
    }
    let mut names = BTreeSet::from([(ROOT.to_owned(), vec![ROOT.to_owned()])]);
    loop {
        let mut grown = names.clone();
        for (local, written) in &imports {
            for (name, path) in &names {
                // The written path's first segment is replaced by the path it names.
                if written.first() == Some(name) && path.len() + written.len() <= 3 {
                    let resolved = [path.as_slice(), &written[1..]].concat();
                    grown.insert((local.clone(), resolved));
                }
            }
        }
        if grown.len() == names.len() {
            return names;
        }
        names = grown;
    }
}

/// Collect each name the use tree at `at` binds, with its path as written; returns the index
/// after the tree. A grouped `self` binds the segment before the group.
fn use_leaves(
    toks: &[(usize, Tok)],
    at: usize,
    path: &mut Vec<String>,
    leaves: &mut Vec<(String, Vec<String>)>,
) -> usize {
    match toks.get(at).map(|t| &t.1) {
        Some(Tok::Word(seg)) => {
            let grouped_self = seg == "self" && !path.is_empty();
            if !grouped_self {
                path.push(seg.clone());
            }
            let end = match toks.get(at + 1).map(|t| &t.1) {
                Some(Tok::Path) => use_leaves(toks, at + 2, path, leaves),
                Some(Tok::Word(word)) if word == "as" => {
                    if let Some((_, Tok::Word(alias))) = toks.get(at + 2) {
                        leaves.push((alias.clone(), path.clone()));
                    }
                    at + 3
                }
                _ => {
                    if let Some(name) = path.last() {
                        leaves.push((name.clone(), path.clone()));
                    }
                    at + 1
                }
            };
            if !grouped_self {
                path.pop();
            }
            end
        }
        // A leading `::`.
        Some(Tok::Path) => use_leaves(toks, at + 1, path, leaves),
        Some(Tok::Open) => {
            let mut i = at + 1;
            while let Some((_, tok)) = toks.get(i) {
                if *tok == Tok::Close {
                    return i + 1;
                }
                i = use_leaves(toks, i, path, leaves).max(i + 1);
            }
            i
        }
        _ => at,
    }
}

fn walk_tree(
    toks: &[(usize, Tok)],
    at: usize,
    prefix: &mut Vec<String>,
    found: &mut Vec<(usize, String)>,
) -> usize {
    match toks.get(at) {
        Some((line, Tok::Word(seg))) => {
            prefix.push(seg.clone());
            if banned(&prefix[1..]) {
                found.push((*line, prefix.join("::")));
            }
            let end = if toks.get(at + 1).is_some_and(|t| t.1 == Tok::Path) {
                walk_tree(toks, at + 2, prefix, found)
            } else {
                at + 1
            };
            prefix.pop();
            end
        }
        Some((_, Tok::Open)) => {
            let mut i = at + 1;
            while let Some((_, t)) = toks.get(i) {
                match t {
                    Tok::Close => return i + 1,
                    Tok::Comma => i += 1,
                    _ => {
                        let next = walk_tree(toks, i, prefix, found);
                        i = next.max(i + 1);
                    }
                }
            }
            i
        }
        _ => at,
    }
}

fn banned(path: &[String]) -> bool {
    match path {
        [first] => MODULES.contains(&first.as_str()) || ITEMS.contains(&first.as_str()),
        [first, second] => PAIRS.contains(&(first.as_str(), second.as_str())),
        _ => false,
    }
}

fn tokens(src: &str) -> Vec<(usize, Tok)> {
    let mut out = Vec::new();
    let (mut line, mut chars) = (1, src.chars().peekable());
    while let Some(c) = chars.next() {
        let mut look = chars.clone();
        match (c, look.next(), look.next()) {
            ('\n', _, _) => line += 1,
            ('/', Some('/'), _) => skip_to(&mut chars, &mut line, "\n"),
            ('/', Some('*'), _) => skip_to(&mut chars, &mut line, "*/"),
            ('"', _, _) => skip_string(&mut chars, &mut line, None),
            ('\'', Some('\\'), _) => skip_to(&mut chars, &mut line, "'"),
            ('\'', Some(_), Some('\'')) => {
                chars.nth(1);
            }
            (':', Some(':'), _) => {
                chars.next();
                out.push((line, Tok::Path));
            }
            ('{', _, _) => out.push((line, Tok::Open)),
            ('}', _, _) => out.push((line, Tok::Close)),
            (',', _, _) => out.push((line, Tok::Comma)),
            (c, _, _) if c.is_alphabetic() || c == '_' => {
                let mut word = String::from(c);
                while let Some(c) = chars.next_if(|c| c.is_alphanumeric() || *c == '_') {
                    word.push(c);
                }
                if matches!(word.as_str(), "r" | "br") && matches!(chars.peek(), Some('#' | '"')) {
                    let mut hashes = 0;
                    while chars.next_if_eq(&'#').is_some() {
                        hashes += 1;
                    }
                    // Without a quote this is a raw identifier, whose name is lexed next.
                    if chars.next_if_eq(&'"').is_some() {
                        skip_string(&mut chars, &mut line, Some(hashes));
                    }
                    continue;
                }
                out.push((line, Tok::Word(word)));
            }
            // Kept so that a path ends at `*`, `<` or `;` and never runs on into the next word.
            (c, _, _) if !c.is_whitespace() => out.push((line, Tok::Other)),
            _ => {}
        }
    }
    out
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

fn skip_to(chars: &mut Chars<'_>, line: &mut usize, end: &str) {
    let mut tail = String::new();
    for c in chars.by_ref() {
        if c == '\n' {
            *line += 1;
        }
        tail.push(c);
        if tail.ends_with(end) {
            return;
        }
    }
}

fn skip_string(chars: &mut Chars<'_>, line: &mut usize, raw: Option<usize>) {
    let hashes = raw.unwrap_or(0);
    while let Some(c) = chars.next() {
        match c {
            '\\' if raw.is_none() => {
                chars.next();
            }
            '\n' => *line += 1,
            '"' if (0..hashes).all(|_| chars.next_if_eq(&'#').is_some()) => return,
            _ => {}
        }
    }
}

fn scan_dir(dir: &std::path::Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("src is readable") {
        let path = entry.expect("an entry").path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        if path.is_dir() {
            if name != "tests" {
                scan_dir(&path, found);
            }
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
            for (line, sdk_path) in scan(&std::fs::read_to_string(&path).expect("a source file")) {
                found.push(format!("{}:{line}: names `{sdk_path}`", path.display()));
            }
        }
    }
}

#[test]
fn the_source_names_no_sdk_wire_path() {
    let mut found = Vec::new();
    for krate in [
        env!("CARGO_MANIFEST_DIR"),
        concat!(env!("CARGO_MANIFEST_DIR"), "-plugin"),
    ] {
        scan_dir(&std::path::Path::new(krate).join("src"), &mut found);
    }
    assert!(
        found.is_empty(),
        "the typed interface hides the wire:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_scanner_reports_code_paths_and_ignores_comments_and_strings() {
    let code = "use busbar_plugin_sdk::records::Reply;\n\
                use busbar_plugin_sdk::{plane::tag, ffi};\n";
    assert_eq!(
        scan(code),
        [
            (1, "busbar_plugin_sdk::records".to_owned()),
            (2, "busbar_plugin_sdk::plane::tag".to_owned()),
            (2, "busbar_plugin_sdk::ffi".to_owned()),
        ]
    );
    let quiet = "// use busbar_plugin_sdk::records::Reply;\n\
                 /* use busbar_plugin_sdk::{plane::tag, ffi}; */\n\
                 let a = \"busbar_plugin_sdk::records::Reply\";\n\
                 let b = \"use busbar_plugin_sdk::{plane::tag, ffi};\";\n";
    assert_eq!(scan(quiet), Vec::new());
    assert_eq!(scan("use busbar_plugin_sdk::json::Value;\n"), Vec::new());
}

/// A path through an imported SDK module or a renamed root names the same item as the path
/// spelled from the root; a module of this crate that shares the name does not.
#[test]
fn paths_through_imported_and_renamed_sdk_modules_are_reported() {
    let imported = "use busbar_plugin_sdk::plane;\nfn f() { plane::tag::X; }\n";
    assert_eq!(
        scan(imported),
        [(2, "busbar_plugin_sdk::plane::tag".to_owned())]
    );
    let renamed = "use busbar_plugin_sdk as sdk;\nuse sdk::records::Reply;\n";
    assert_eq!(
        scan(renamed),
        [(2, "busbar_plugin_sdk::records".to_owned())]
    );
    let allowed = "use busbar_plugin_sdk::plane;\nfn f() { plane::M_END; crate::plane::tag(); }\n";
    assert_eq!(scan(allowed), Vec::new());
}

#[test]
fn a_raw_identifier_does_not_hide_the_code_after_it() {
    let code = "let r#type = 1;\nuse busbar_plugin_sdk::records;\n";
    assert_eq!(scan(code), [(2, "busbar_plugin_sdk::records".to_owned())]);
}

#[test]
fn a_raw_string_ending_in_a_backslash_closes_at_its_quote() {
    let code = "let a = r\"data:\\\";\nuse busbar_plugin_sdk::records;\n";
    assert_eq!(scan(code), [(2, "busbar_plugin_sdk::records".to_owned())]);
}
