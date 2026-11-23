// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE PLANE'S LAYERS (card DECISIONS-IR; owner rule 21 Nov: plane core <> IR <> dialects). The
//! decisions plane is three layers:
//!
//! 1. the core (config, routing, governance calls, registration), which never names a dialect;
//! 2. the IR (`src/ir/`: the plane-owned decision request and answer, the translate rule, the
//!    degradation record; Busbar's own classify contract lives here), which names no dialect either;
//! 3. one module per dialect under `src/dialect/` (`jev`, `nanojev`, `openai_decisions`,
//!    `gemini_decisions`: parse into the IR, render from it, its protocol word, its fixtures), which
//!    imports only the IR and never another dialect. `src/dialect/mod.rs` is the one registry, the
//!    only file outside a dialect that may name one.
//!
//! The rule is read on code, never on comments: an identifier or a string literal that spells a
//! dialect word (below) outside `src/dialect/` and outside test code is a violation. Today's
//! violations are listed in `tests/layering.tsv`, one row per file with its exact count. The list
//! only shrinks: a file above its count, or a file not listed that names a dialect, fails; a file
//! below its count (or gone) fails too until its row is lowered or removed (the plane-llm
//! `red.tsv` rule), so a move that empties a file must also empty its row.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use proc_macro2::{Delimiter, LexError, Spacing, TokenStream, TokenTree};

/// The words that name a dialect of this plane, lower case: the jev and nanojev legacy wires (and
/// their vendor and route words), OpenAI Decisions and Gemini Decisions. A word is found inside a
/// longer identifier too (`DIALECT_NANOJEV`, `GeminiReply`, `"openai-decisions"`).
const DIALECT_WORDS: &[&str] = &["jev", "openai", "gemini", "systemone", "typesafe"];

/// The dialect modules under `src/dialect/`, by file or directory stem.
const DIALECT_MODULES: &[&str] = &["jev", "nanojev", "openai_decisions", "gemini_decisions"];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../plane-decisions/src")
}

fn known_list() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/layering.tsv")
}

/// Every `.rs` file under `dir`, as a path relative to `root` with `/` separators.
fn files(root: &Path, dir: &Path, into: &mut Vec<(String, PathBuf)>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            files(root, &path, into);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let relative = path
                .strip_prefix(root)
                .expect("under the root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            into.push((relative, path));
        }
    }
}

/// The code of a Rust source with every comment removed; string and character literals are kept
/// (a dialect's protocol word in a literal is a dialect word too).
fn code(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest.starts_with(b"//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if rest.starts_with(b"/*") {
            let mut depth = 0usize;
            while i < bytes.len() {
                if bytes[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if bytes[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            out.push(' ');
        } else if let Some(len) = raw_string(rest) {
            out.push_str(&source[i..i + len]);
            i += len;
        } else if rest[0] == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(bytes.len());
            out.push_str(&source[start..i]);
        } else if rest[0] == b'\'' {
            // A character literal ('x', '\n', '"'), or a lifetime, which is kept as it is.
            let len = if rest.get(1) == Some(&b'\\') {
                // '\x' plus the rest of a longer escape ('\u{…}'), then the closing quote.
                rest.iter().skip(3).position(|&b| b == b'\'').map(|p| p + 4)
            } else {
                std::str::from_utf8(&rest[1..])
                    .ok()
                    .and_then(|s| s.chars().next())
                    .map(char::len_utf8)
                    .filter(|&n| rest.get(1 + n) == Some(&b'\''))
                    .map(|n| n + 2)
            };
            let len = len.unwrap_or(1);
            out.push_str(&source[i..i + len]);
            i += len;
        } else {
            let len = source[i..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&source[i..i + len]);
            i += len;
        }
    }
    out
}

/// The length of a raw string literal (`r"…"`, `r#"…"#`, `br"…"`) at the start of `rest`.
fn raw_string(rest: &[u8]) -> Option<usize> {
    let after_b = usize::from(rest.first() == Some(&b'b'));
    if rest.get(after_b) != Some(&b'r') {
        return None;
    }
    let hashes = rest[after_b + 1..]
        .iter()
        .take_while(|&&b| b == b'#')
        .count();
    let open = after_b + 1 + hashes;
    if rest.get(open) != Some(&b'"') {
        return None;
    }
    let mut close = vec![b'"'];
    close.extend(std::iter::repeat_n(b'#', hashes));
    rest[open + 1..]
        .windows(close.len())
        .position(|w| w == close.as_slice())
        .map(|p| open + 1 + p + close.len())
}

/// The identifier-like runs of `code` (`[A-Za-z0-9_]+`), in order.
fn runs(code: &str) -> impl Iterator<Item = &str> {
    code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|run| !run.is_empty())
}

/// How many runs of `code` spell a dialect word.
fn dialect_words(code: &str) -> usize {
    runs(code)
        .filter(|run| {
            let lower = run.to_ascii_lowercase();
            DIALECT_WORDS.iter().any(|word| lower.contains(word))
        })
        .count()
}

/// The dialect module a file under `src/dialect/` belongs to (`None`: the registry, `mod.rs`).
fn dialect_of(relative: &str) -> Option<&'static str> {
    let rest = relative.strip_prefix("dialect/")?;
    let stem = rest.split('/').next().map(|s| s.trim_end_matches(".rs"))?;
    DIALECT_MODULES.iter().copied().find(|m| *m == stem)
}

/// The other dialect modules a dialect's code reaches by path, including through registry aliases.
fn foreign_imports(source: &str, own: &str) -> Result<Vec<String>, LexError> {
    let mut found = Vec::new();
    find_foreign_paths(source.parse()?, own, &BTreeSet::new(), &mut found);
    Ok(found)
}

fn path_tail(tokens: &[TokenTree]) -> Option<&[TokenTree]> {
    match tokens {
        [TokenTree::Punct(first), TokenTree::Punct(second), tail @ ..]
            if first.as_char() == ':'
                && first.spacing() == Spacing::Joint
                && second.as_char() == ':' =>
        {
            Some(tail)
        }
        _ => None,
    }
}

fn use_branches(tokens: &[TokenTree]) -> impl Iterator<Item = &[TokenTree]> {
    tokens.split(|token| matches!(token, TokenTree::Punct(punct) if punct.as_char() == ','))
}

#[derive(Clone, Copy)]
enum UsePrefix {
    Root,
    Crate,
    Registry,
    Other,
}

/// Track bindings of `crate::dialect`, including `crate::{dialect as name}` and
/// `crate::dialect::{self as name}`. Ordinary use bindings can shadow inherited aliases.
fn registry_bindings(tokens: &[TokenTree], prefix: UsePrefix, aliases: &mut BTreeSet<String>) {
    use UsePrefix::*;

    match tokens {
        [TokenTree::Group(group)] if group.delimiter() == Delimiter::Brace => {
            let branches: Vec<_> = group.stream().into_iter().collect();
            for branch in use_branches(&branches) {
                registry_bindings(branch, prefix, aliases);
            }
        }
        [TokenTree::Ident(ident), tail @ ..] => {
            let ident = ident.to_string();
            let name = ident.strip_prefix("r#").unwrap_or(&ident);
            let path = match (prefix, name) {
                (Root, "crate") => Crate,
                (Crate, "dialect") | (Registry, "self") => Registry,
                _ => Other,
            };
            if let Some(rest) = path_tail(tail) {
                registry_bindings(rest, path, aliases);
                return;
            }
            let binding = match tail {
                [TokenTree::Ident(keyword), TokenTree::Ident(alias)] if keyword == "as" => {
                    alias.to_string()
                }
                [] if name != "self" => name.to_owned(),
                _ => return,
            };
            let binding = binding.strip_prefix("r#").unwrap_or(&binding);
            if matches!(path, Registry) {
                aliases.insert(binding.to_owned());
            } else {
                aliases.remove(binding);
            }
        }
        _ => {}
    }
}

fn find_foreign_paths(
    stream: TokenStream,
    own: &str,
    inherited: &BTreeSet<String>,
    found: &mut Vec<String>,
) {
    let tokens: Vec<_> = stream.into_iter().collect();
    let mut aliases = inherited.clone();
    // Use items are visible throughout their block, including before the declaration.
    for (i, token) in tokens.iter().enumerate() {
        if matches!(token, TokenTree::Ident(ident) if ident == "use") {
            let rest = &tokens[i + 1..];
            if let Some(end) = rest.iter().position(
                |token| matches!(token, TokenTree::Punct(punct) if punct.as_char() == ';'),
            ) {
                registry_bindings(&rest[..end], UsePrefix::Root, &mut aliases);
            }
        }
    }

    for (i, token) in tokens.iter().enumerate() {
        let qualified = i >= 2 && path_tail(&tokens[i - 2..i]).is_some();
        let qualifier = match token {
            TokenTree::Group(group) => {
                let nested_module = matches!(
                    &tokens[..i],
                    [.., TokenTree::Ident(keyword), TokenTree::Ident(_)] if keyword == "mod"
                );
                // Branches below `foo::{...}` are relative to `foo`; inline modules have their
                // own scope. Neither sees bare aliases from this token stream.
                let empty = BTreeSet::new();
                let inherited = if qualified || nested_module {
                    &empty
                } else {
                    &aliases
                };
                find_foreign_paths(group.stream(), own, inherited, found);
                continue;
            }
            TokenTree::Ident(ident) => ident.to_string(),
            _ => continue,
        };
        let qualifier = qualifier.strip_prefix("r#").unwrap_or(&qualifier);
        if matches!(qualifier, "super" | "dialect") || (!qualified && aliases.contains(qualifier)) {
            if let Some([branch, ..]) = path_tail(&tokens[i + 1..]) {
                find_foreign_branches(qualifier, branch, own, found);
            }
        }
    }
}

fn find_foreign_branches(qualifier: &str, branch: &TokenTree, own: &str, found: &mut Vec<String>) {
    match branch {
        TokenTree::Ident(ident) => {
            let name = ident.to_string();
            let name = name.strip_prefix("r#").unwrap_or(&name);
            if name != own && DIALECT_MODULES.contains(&name) {
                found.push(format!("{qualifier}::{name}"));
            }
        }
        TokenTree::Group(group) if group.delimiter() == Delimiter::Brace => {
            // Each entry of a grouped use starts a branch with the same qualifier.
            let entries: Vec<_> = group.stream().into_iter().collect();
            for entry in use_branches(&entries).filter_map(|entry| entry.first()) {
                find_foreign_branches(qualifier, entry, own, found);
            }
        }
        _ => {}
    }
}

/// Whether a file is test code: the crate's `src/tests/` and the test-only modules it names.
fn is_test(relative: &str) -> bool {
    relative.starts_with("tests/") || relative.ends_with("_tests.rs")
}

/// `tests/layering.tsv`: `file<TAB>count` rows, `#` comments.
fn known() -> BTreeMap<String, usize> {
    let text = std::fs::read_to_string(known_list())
        .unwrap_or_else(|e| panic!("{}: {e}", known_list().display()));
    let mut rows = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (file, count) = line
            .split_once('\t')
            .unwrap_or_else(|| panic!("layering.tsv:{}: file<TAB>count", n + 1));
        let count = count
            .trim()
            .parse()
            .unwrap_or_else(|e| panic!("layering.tsv:{}: {e}", n + 1));
        assert!(
            rows.insert(file.to_owned(), count).is_none(),
            "layering.tsv:{}: {file} is listed twice",
            n + 1
        );
    }
    rows
}

#[test]
fn the_core_and_the_ir_name_no_dialect_beyond_the_shrinking_list() {
    let root = src();
    let mut all = Vec::new();
    files(&root, &root, &mut all);
    let mut known = known();
    let mut faults = Vec::new();
    for (relative, path) in &all {
        if is_test(relative) || relative.starts_with("dialect/") {
            continue;
        }
        let source = std::fs::read_to_string(path).expect("a source file reads");
        let found = dialect_words(&code(&source));
        let listed = known.remove(relative.as_str()).unwrap_or(0);
        if found > listed {
            faults.push(format!(
                "{relative}: names a dialect {found} times, the list allows {listed}: reach the \
                 dialect through src/dialect/mod.rs (the registry) or the IR"
            ));
        } else if found < listed {
            faults.push(format!(
                "{relative}: names a dialect {found} times, the list says {listed}: lower its row \
                 in tests/layering.tsv (the list only shrinks)"
            ));
        }
    }
    for (relative, listed) in known {
        faults.push(format!(
            "{relative}: listed with {listed} but no such source file: remove its row"
        ));
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
fn request_governance_reads_facts_through_the_ir_registry() {
    let source = std::fs::read_to_string(src().join("plane.rs")).unwrap();
    let source = code(&source);
    for bypass in ["driven::read_model(", "driven::chars_of("] {
        assert!(
            !source.contains(bypass),
            "plane.rs bypasses the request IR with {bypass}"
        );
    }
}

#[test]
fn no_dialect_imports_another_dialect() {
    let root = src();
    let mut all = Vec::new();
    files(&root, &root, &mut all);
    let mut faults = Vec::new();
    for (relative, path) in &all {
        let Some(own) = dialect_of(relative) else {
            continue;
        };
        let source = std::fs::read_to_string(path).expect("a source file reads");
        let imports = foreign_imports(&source, own).unwrap_or_else(|e| panic!("{relative}: {e}"));
        for import in imports {
            faults.push(format!(
                "{relative}: dialect {own} reaches {import}; a dialect imports only the IR"
            ));
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// The scanner reads code, not comments, and finds a dialect word inside a longer name.
#[test]
fn the_scanner_reads_identifiers_and_literals_not_comments() {
    let sample =
        "// gemini in a comment\n/* openai /* nested jev */ */\nlet a = DIALECT_NANOJEV;\n\
                  let b = \"openai-decisions\"; let c = '\"'; let d = r#\"GeminiReply\"#;\n\
                  fn f<'a>(x: &'a str) {} // systemone\n";
    assert_eq!(dialect_words(&code(sample)), 3);
}

#[test]
fn foreign_imports_follow_plain_and_grouped_paths() {
    let sample = r"
        use crate::{dialect::nanojev, ir};
        use super::{helpers::jev, {r#jev as legacy}, openai_decisions::{self, write}};
        fn render() {
            crate::dialect::gemini_decisions::write();
            super::nanojev::read();
        }
    ";
    assert_eq!(
        foreign_imports(sample, "nanojev").unwrap(),
        [
            "super::jev",
            "super::openai_decisions",
            "dialect::gemini_decisions"
        ]
    );
}

#[test]
fn foreign_imports_follow_scoped_registry_aliases() {
    let sample = r"
        use registry::jev as legacy;
        use crate::dialect as registry;
        use crate::{dialect as grouped};
        use crate::dialect::{self as renamed};
        use {grouped::nanojev, renamed::{r#openai_decisions as openai}};

        fn render() {
            local::gemini_decisions::write();
            use crate::dialect as local;
            crate::other::registry::jev::write();
            use crate::other::{registry::jev};
            {
                use crate::other as registry;
                registry::jev::write();
            }
        }
        fn unrelated() {
            use crate::other::{dialect as local};
            local::jev::write();
        }
        fn outside() { local::jev::write(); }
        mod nested { fn f() { registry::jev::write(); } }
    ";
    assert_eq!(
        foreign_imports(sample, "nanojev").unwrap(),
        [
            "registry::jev",
            "renamed::openai_decisions",
            "local::gemini_decisions"
        ]
    );
}

#[test]
fn foreign_imports_ignore_prose_and_unrelated_identifiers() {
    let sample = r##"
        // super::jev
        /* use super::{helpers, jev}; */
        fn f() {
            let _ = "dialect::openai_decisions";
            let _ = r#"use super::{helpers, gemini_decisions};"#;
            let _ = (dialect, jev);
        }
    "##;
    assert!(foreign_imports(sample, "nanojev").unwrap().is_empty());
}
