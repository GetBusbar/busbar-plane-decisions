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

/// Collect each binding in a use tree together with its source path. A grouped `self`
/// binds the last path component, as in `use crate::dialect::{self as registry}`.
fn use_bindings(
    tokens: &[TokenTree],
    path: &mut Vec<String>,
    bindings: &mut Vec<(String, Vec<String>)>,
) {
    match tokens {
        [TokenTree::Group(group)] if group.delimiter() == Delimiter::Brace => {
            let branches: Vec<_> = group.stream().into_iter().collect();
            for branch in use_branches(&branches) {
                use_bindings(branch, path, bindings);
            }
        }
        [TokenTree::Punct(star)] if star.as_char() == '*' => {
            bindings.push(("*".to_owned(), path.clone()));
        }
        [TokenTree::Ident(ident), tail @ ..] => {
            let ident = ident.to_string();
            let name = ident.strip_prefix("r#").unwrap_or(&ident);
            let grouped_self = name == "self" && !path.is_empty();
            if !grouped_self {
                path.push(name.to_owned());
            }
            if let Some(rest) = path_tail(tail) {
                use_bindings(rest, path, bindings);
            } else {
                let binding = match tail {
                    [TokenTree::Ident(keyword), TokenTree::Ident(alias)] if keyword == "as" => {
                        let alias = alias.to_string();
                        Some(alias.strip_prefix("r#").unwrap_or(&alias).to_owned())
                    }
                    [] => path.last().cloned(),
                    _ => None,
                };
                if let Some(binding) = binding {
                    bindings.push((binding, path.clone()));
                }
            }
            if !grouped_self {
                path.pop();
            }
        }
        _ => {}
    }
}

#[derive(Default, Clone)]
struct Scope {
    aliases: BTreeSet<String>,
    driven_glob: bool,
    ancestor_aliases: Vec<BTreeSet<String>>,
}

impl Scope {
    fn child(&self, module_names: BTreeSet<String>) -> Self {
        let mut ancestors = self.ancestor_aliases.clone();
        ancestors.push(module_names);
        Self {
            ancestor_aliases: ancestors,
            ..Self::default()
        }
    }

    fn ancestor_alias(&self, parents: usize, name: &str) -> bool {
        self.ancestor_aliases
            .iter()
            .rev()
            .nth(parents - 1)
            .is_some_and(|aliases| aliases.contains(name))
    }

    fn refers_to_module(
        &self,
        path: &[String],
        module: &str,
        module_names: Option<&BTreeSet<String>>,
    ) -> bool {
        let depth = self.ancestor_aliases.len();
        let parents = path.iter().take_while(|name| *name == "super").count();
        if parents > 0 {
            return match &path[parents..] {
                [] => module == "dialect" && parents + 1 == depth,
                [name] => {
                    (parents == depth && name == module) || self.ancestor_alias(parents, name)
                }
                _ => false,
            };
        }
        match path {
            [root, name] if root == "crate" => {
                name == module
                    || self
                        .ancestor_aliases
                        .first()
                        .unwrap_or(module_names.unwrap_or(&self.aliases))
                        .contains(name)
            }
            [root, name] if root == "self" => {
                (depth == 0 && name == module)
                    || module_names.unwrap_or(&self.aliases).contains(name)
            }
            [name] => (depth == 0 && name == module) || self.aliases.contains(name),
            _ => false,
        }
    }
}

struct UseItem {
    end: usize,
    bindings: Vec<(String, Vec<String>)>,
}

fn use_items(tokens: &[TokenTree]) -> BTreeMap<usize, UseItem> {
    let mut items = BTreeMap::new();
    for (i, token) in tokens.iter().enumerate() {
        if matches!(token, TokenTree::Ident(ident) if ident == "use") {
            let rest = &tokens[i + 1..];
            if let Some(end) = rest.iter().position(
                |token| matches!(token, TokenTree::Punct(punct) if punct.as_char() == ';'),
            ) {
                let mut bindings = Vec::new();
                use_bindings(&rest[..end], &mut Vec::new(), &mut bindings);
                if !bindings.is_empty() {
                    items.insert(
                        i,
                        UseItem {
                            end: i + end + 1,
                            bindings,
                        },
                    );
                }
            }
        }
    }
    items
}

/// Local use items shadow inherited imports throughout the block. Start with the
/// unshadowed names, then follow local renames until no further alias resolves.
/// `self::` always starts at the enclosing module, including inside a function.
fn scope_for(
    tokens: &[TokenTree],
    rule: PathRule<'_>,
    inherited: &Scope,
    module_names: Option<&BTreeSet<String>>,
    uses: &BTreeMap<usize, UseItem>,
) -> Scope {
    let bindings = || uses.values().flat_map(|item| &item.bindings);
    let mut scope = inherited.clone();
    for pair in tokens.windows(2) {
        if let [TokenTree::Ident(keyword), TokenTree::Ident(name)] = pair {
            if keyword == "mod" {
                let name = name.to_string();
                scope
                    .aliases
                    .remove(name.strip_prefix("r#").unwrap_or(&name));
            }
        }
    }
    for (binding, _) in bindings() {
        scope.aliases.remove(binding);
    }
    loop {
        let previous = scope.aliases.len();
        for (binding, path) in bindings() {
            if binding != "*" && scope.refers_to_module(path, rule.module(), module_names) {
                scope.aliases.insert(binding.clone());
            }
        }
        if scope.aliases.len() == previous {
            break;
        }
    }
    if matches!(rule, PathRule::Governance) {
        scope.driven_glob |= bindings().any(|(binding, path)| {
            binding == "*" && scope.refers_to_module(path, rule.module(), module_names)
        });
        // Explicit imports and locally declared functions take precedence over a glob.
        if bindings().any(|(binding, _)| binding == "chars_of")
            || tokens.windows(2).any(|pair| {
                matches!(pair,
                    [TokenTree::Ident(keyword), TokenTree::Ident(name)]
                        if keyword == "fn" && (name == "chars_of" || name == "r#chars_of")
                )
            })
        {
            scope.driven_glob = false;
        }
    }
    scope
}

#[derive(Clone, Copy)]
enum PathRule<'a> {
    Dialect(&'a str),
    Governance,
}

impl PathRule<'_> {
    fn module(self) -> &'static str {
        match self {
            Self::Dialect(_) => "dialect",
            Self::Governance => "driven",
        }
    }

    fn prohibits(self, name: &str) -> bool {
        match self {
            Self::Dialect(own) => name != own && DIALECT_MODULES.contains(&name),
            Self::Governance => matches!(name, "chars_of" | "read_model"),
        }
    }

    fn prohibited_path(
        self,
        path: &[String],
        glob: bool,
        scope: &Scope,
        module_names: &BTreeSet<String>,
    ) -> Option<String> {
        let refers =
            |prefix: &[String]| scope.refers_to_module(prefix, self.module(), Some(module_names));
        if glob && matches!(self, Self::Dialect(_)) && refers(path) {
            return Some("dialect::*".to_owned());
        }
        (1..path.len())
            .find(|&i| self.prohibits(&path[i]) && refers(&path[..i]))
            .map(|i| format!("{}::{}", path[i - 1], path[i]))
    }

    fn scan_file(self, root: &Path, relative: &str) -> Result<Vec<String>, LexError> {
        let read = |name: &str| {
            let path = root.join(name);
            match std::fs::read_to_string(&path) {
                Ok(source) => Some(source),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => panic!("{}: {e}", path.display()),
            }
        };
        let source = read(relative).unwrap_or_else(|| panic!("missing {relative}"));
        self.scan_with_sources(relative, &source, read)
    }

    fn scan(self, relative: &str, source: &str) -> Result<Vec<String>, LexError> {
        self.scan_with_sources(relative, source, |_| None)
    }

    fn scan_with_sources(
        self,
        relative: &str,
        source: &str,
        read: impl Fn(&str) -> Option<String>,
    ) -> Result<Vec<String>, LexError> {
        let mut found = Vec::new();
        // foo/mod.rs and foo.rs share a parent. Seed the same scope chain as inline modules.
        let module_path = relative.strip_suffix("/mod.rs").unwrap_or(relative);
        let mut scope = Scope::default();
        let mut parent_tokens = Vec::new();
        for end in std::iter::once(0).chain(module_path.match_indices('/').map(|(i, _)| i)) {
            let parent = &module_path[..end];
            let name = parent.rsplit('/').next().unwrap_or_default();
            let inline = parent_tokens.windows(3).find_map(|window| match window {
                [TokenTree::Ident(keyword), TokenTree::Ident(ident), TokenTree::Group(body)]
                    if keyword == "mod"
                        && ident.to_string().trim_start_matches("r#") == name
                        && body.delimiter() == Delimiter::Brace =>
                {
                    Some(body.stream())
                }
                _ => None,
            });
            let stream = if let Some(body) = inline {
                body
            } else {
                let source = if parent.is_empty() {
                    read("lib.rs")
                } else {
                    read(&format!("{parent}.rs")).or_else(|| read(&format!("{parent}/mod.rs")))
                };
                source
                    .map(|s| s.parse::<TokenStream>())
                    .transpose()?
                    .unwrap_or_default()
            };
            parent_tokens = stream.into_iter().collect();
            let aliases = scope_for(
                &parent_tokens,
                self,
                &scope,
                None,
                &use_items(&parent_tokens),
            )
            .aliases;
            scope = scope.child(aliases);
        }
        find_paths(source.parse()?, self, &scope, None, &mut found);
        Ok(found)
    }
}

fn find_paths(
    stream: TokenStream,
    rule: PathRule<'_>,
    inherited: &Scope,
    module_names: Option<&BTreeSet<String>>,
    found: &mut Vec<String>,
) {
    let tokens: Vec<_> = stream.into_iter().collect();
    let uses = use_items(&tokens);
    let scope = scope_for(&tokens, rule, inherited, module_names, &uses);
    let module_names = module_names.unwrap_or(&scope.aliases);

    let mut next_code = 0;
    for (i, token) in tokens.iter().enumerate() {
        if i < next_code {
            continue;
        }
        if let Some(item) = uses.get(&i) {
            let mut reported = BTreeSet::new();
            for (binding, path) in &item.bindings {
                if let Some(hit) = rule.prohibited_path(path, binding == "*", &scope, module_names)
                {
                    if reported.insert(hit.clone()) {
                        found.push(hit);
                    }
                }
            }
            next_code = item.end + 1;
            continue;
        }
        let qualified = i >= 2 && path_tail(&tokens[i - 2..i]).is_some();
        let qualifier = match token {
            TokenTree::Group(group) => {
                let nested_module = matches!(
                    &tokens[..i],
                    [.., TokenTree::Ident(keyword), TokenTree::Ident(_)] if keyword == "mod"
                );
                if nested_module {
                    let nested = scope.child(module_names.clone());
                    find_paths(group.stream(), rule, &nested, None, found);
                } else {
                    find_paths(group.stream(), rule, &scope, Some(module_names), found);
                }
                continue;
            }
            TokenTree::Ident(ident) => ident.to_string(),
            _ => continue,
        };
        let qualifier = qualifier.strip_prefix("r#").unwrap_or(&qualifier);
        // A driven glob can bring the function into scope without a path at the call site.
        if scope.driven_glob
            && !qualified
            && !matches!(&tokens[..i], [.., TokenTree::Punct(dot)] if dot.as_char() == '.')
            && qualifier == "chars_of"
            && matches!(tokens.get(i + 1), Some(TokenTree::Group(group)) if group.delimiter() == Delimiter::Parenthesis)
        {
            found.push(qualifier.to_owned());
        }
        if !qualified && path_tail(&tokens[i + 1..]).is_some() {
            let mut path = vec![qualifier.to_owned()];
            let mut tail = &tokens[i + 1..];
            while let Some([TokenTree::Ident(name), rest @ ..]) = path_tail(tail) {
                let name = name.to_string();
                path.push(name.strip_prefix("r#").unwrap_or(&name).to_owned());
                tail = rest;
            }
            if let Some(hit) = rule.prohibited_path(&path, false, &scope, module_names) {
                found.push(hit);
            }
        }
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
        if is_test(relative) || relative == "dialect/mod.rs" || dialect_of(relative).is_some() {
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
    let root = src();
    let mut all = Vec::new();
    files(&root, &root, &mut all);
    for (relative, _) in all {
        if (relative == "plane.rs" || relative.starts_with("plane/")) && !is_test(&relative) {
            let bypasses = PathRule::Governance.scan_file(&root, &relative).unwrap();
            assert!(
                bypasses.is_empty(),
                "{relative} bypasses the request IR with {}",
                bypasses.join(", ")
            );
        }
    }
}

#[test]
fn no_dialect_imports_another_dialect() {
    let root = src();
    let mut all = Vec::new();
    files(&root, &root, &mut all);
    let mut faults = Vec::new();
    for (relative, _) in &all {
        let Some(own) = dialect_of(relative) else {
            continue;
        };
        let imports = PathRule::Dialect(own)
            .scan_file(&root, relative)
            .unwrap_or_else(|e| panic!("{relative}: {e}"));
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
        PathRule::Dialect("nanojev")
            .scan("dialect/nanojev/mod.rs", sample)
            .unwrap(),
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
        PathRule::Dialect("nanojev")
            .scan("dialect/nanojev/mod.rs", sample)
            .unwrap(),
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
    assert!(PathRule::Dialect("nanojev")
        .scan("dialect/nanojev/mod.rs", sample)
        .unwrap()
        .is_empty());
}

#[test]
fn registry_alias_chains_respect_use_scope_and_declaration_order() {
    let sample = r"
        use self::grouped as wires;
        use registry::{self as grouped};
        use crate::dialect as registry;
        fn render() {
            use wires as local;
            local::jev::read();
            {
                use local as shadow;
                use crate::other as local;
                shadow::jev::read();
                use crate::other as grouped;
                use self::grouped as module_wires;
                module_wires::openai_decisions::write();
            }
            local::gemini_decisions::write();
        }
    ";
    assert_eq!(
        PathRule::Dialect("nanojev")
            .scan("dialect/nanojev/mod.rs", sample)
            .unwrap(),
        [
            "local::jev",
            "module_wires::openai_decisions",
            "local::gemini_decisions"
        ]
    );
}

#[test]
fn governance_guard_finds_driven_readers_and_allows_ir_readers() {
    let sample = r#"
        use crate::driven::{self, chars_of as count};
        use crate::ir::request::read_model;
        struct Local;
        impl Local { fn chars_of(&self) {} }
        fn examine(body: &[u8]) {
            driven::chars_of (body);
            count(body);
            read_model(body);
            crate::ir::request::read_model(body);
            let _ = "driven::chars_of(body)";
            // driven::read_model(body)
            {
                use crate::driven::*;
                Local.chars_of();
                chars_of (body);
            }
            {
                use crate::driven::*;
                fn chars_of(_: &[u8]) {}
                chars_of(body);
            }
        }
    "#;
    assert_eq!(
        PathRule::Governance.scan("plane.rs", sample).unwrap(),
        ["driven::chars_of", "driven::chars_of", "chars_of"]
    );
}

#[test]
fn dialect_globs_only_flag_the_registry() {
    let sample = r"
        use crate::dialect as registry;
        fn direct() { use crate::dialect::*; }
        fn aliased() { use registry::*; }
        fn own() { use crate::dialect::nanojev::*; }
        fn shadowed() { use crate::other as registry; use registry::*; }
        mod tests { use super::*; }
    ";
    assert_eq!(
        PathRule::Dialect("nanojev")
            .scan("dialect/nanojev/mod.rs", sample)
            .unwrap(),
        ["dialect::*", "dialect::*"]
    );
}

#[test]
fn governance_resolves_super_relative_to_plane() {
    let sample = r"
        use super::driven as facts;
        mod driven { pub(super) fn chars_of(_: &[u8]) {} }
        fn examine(body: &[u8]) {
            facts::chars_of(body);
            { use crate::other as facts; facts::chars_of(body); }
            { use super::driven as local; local::chars_of(body); }
        }
        mod nested {
            use super::driven as local;
            fn examine(body: &[u8]) {
                local::chars_of(body);
                super::driven::chars_of(body);
            }
        }
    ";
    assert_eq!(
        PathRule::Governance.scan("plane.rs", sample).unwrap(),
        ["facts::chars_of", "local::chars_of"]
    );
    assert_eq!(
        PathRule::Governance
            .scan(
                "plane.rs",
                "mod nested { fn read(b: &[u8]) { super::super::driven::chars_of(b); } }"
            )
            .unwrap(),
        ["driven::chars_of"]
    );
}

#[test]
fn relative_registry_globs_follow_the_module_depth() {
    let rule = PathRule::Dialect("nanojev");
    for root in ["dialect/nanojev/mod.rs", "dialect/nanojev.rs"] {
        assert_eq!(rule.scan(root, "use super::*;").unwrap(), ["dialect::*"]);
        assert!(rule
            .scan(root, "mod tests { use super::*; }")
            .unwrap()
            .is_empty());
        assert_eq!(
            rule.scan(root, "mod tests { fn f() { use super::super::*; } }")
                .unwrap(),
            ["dialect::*"]
        );
    }
    for child in ["dialect/nanojev/read.rs", "dialect/nanojev/read/mod.rs"] {
        assert!(rule.scan(child, "use super::*;").unwrap().is_empty());
        assert_eq!(
            rule.scan(child, "use super::super::*;").unwrap(),
            ["dialect::*"]
        );
    }
}

#[test]
fn registry_aliases_are_qualified_across_modules() {
    let sample = r"
        use crate::dialect as registry;
        mod inner {
            use super::registry::*;
            use super::{registry::{jev as legacy}};
            use crate::other as registry;
            mod deep {
                use super::registry::*;
                use super::{registry::jev};
                fn render() { super::super::registry::jev::read(); }
            }
        }
        use crate::other as block_only;
        fn block() {
            use crate::dialect as block_only;
            use crate::other as registry;
            mod local {
                use super::block_only::*;
                fn import() { use super::registry::*; }
            }
        }
        mod unrelated { use registry::*; }
    ";
    assert_eq!(
        PathRule::Dialect("nanojev")
            .scan("dialect/nanojev/mod.rs", sample)
            .unwrap(),
        ["dialect::*", "registry::jev", "registry::jev", "dialect::*"]
    );
}

#[test]
fn driven_aliases_are_qualified_across_modules() {
    let sample = r"
        use super::driven as facts;
        mod inner {
            use super::facts as local;
            use super::{facts::chars_of};
            use crate::other as facts;
            fn examine(b: &[u8]) { local::chars_of(b); }
            mod deep {
                use super::facts as shadow;
                use super::{facts::chars_of};
                fn examine(b: &[u8]) {
                    shadow::chars_of(b);
                    local::chars_of(b);
                    super::super::facts::chars_of(b);
                }
            }
        }
    ";
    assert_eq!(
        PathRule::Governance.scan("plane.rs", sample).unwrap(),
        ["facts::chars_of", "local::chars_of", "facts::chars_of"]
    );
}

#[test]
fn file_backed_child_imports_use_the_parent_module_aliases() {
    let child = "dialect/nanojev/read.rs";
    let sample = "use super::registry::*; use super::{registry::jev, unrelated::gemini_decisions};";
    for parent in ["dialect/nanojev.rs", "dialect/nanojev/mod.rs"] {
        let read = |path: &str| match path {
            "dialect/mod.rs" => Some("use crate::dialect as wires;".to_owned()),
            name if name == parent => {
                Some("use super::wires as registry; use crate::other as unrelated;".to_owned())
            }
            _ => None,
        };
        assert_eq!(
            PathRule::Dialect("nanojev")
                .scan_with_sources(child, sample, read)
                .unwrap(),
            ["dialect::*", "registry::jev"]
        );
    }
}

#[test]
fn external_children_resolve_inline_parents_and_crate_aliases() {
    let read = |path: &str| match path {
        "lib.rs" => Some(
            "mod dialect; mod other; use crate::dialect as wires; use crate::other as unrelated;"
                .to_owned(),
        ),
        "dialect/mod.rs" => Some("mod nanojev;".to_owned()),
        "dialect/nanojev.rs" => Some(
            r"
            mod inner {
                use crate::wires as parent_wires;
                use crate::other as wires;
                mod leaf;
            }
            mod sibling { use crate::dialect as sibling_only; }
        "
            .to_owned(),
        ),
        _ => None,
    };
    let sample = r"
        use crate::{wires::jev, unrelated::jev as other};
        use super::{parent_wires::openai_decisions, wires::jev as local};
        fn read() {
            super::parent_wires::gemini_decisions::read();
            crate::wires::jev::read();
            super::wires::jev::read();
            super::sibling_only::jev::read();
            crate::unrelated::jev::read();
        }
    ";
    assert_eq!(
        PathRule::Dialect("nanojev")
            .scan_with_sources("dialect/nanojev/inner/leaf.rs", sample, read)
            .unwrap(),
        [
            "wires::jev",
            "parent_wires::openai_decisions",
            "parent_wires::gemini_decisions",
            "wires::jev"
        ]
    );
}

#[test]
fn a_block_local_module_shadows_an_inherited_module_alias() {
    let dialect = r"
        use crate::dialect as registry;
        fn f() {
            mod registry { pub mod jev { pub fn read() {} } }
            use registry::jev;
            registry::jev::read();
        }
    ";
    assert!(PathRule::Dialect("nanojev")
        .scan("dialect/nanojev/mod.rs", dialect)
        .unwrap()
        .is_empty());
    let governance = r#"
        use crate::driven as facts;
        fn f() {
            mod facts { pub fn chars_of(_: &[u8]) {} }
            use facts::chars_of;
            facts::chars_of(b"");
        }
    "#;
    assert!(PathRule::Governance
        .scan("plane.rs", governance)
        .unwrap()
        .is_empty());
}
