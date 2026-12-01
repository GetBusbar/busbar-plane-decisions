// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Enforces three-layer isolation (core -> IR -> dialects): production code outside `src/dialect/`
//! may not spell dialect identifiers or literals except for exact counts pinned in `tests/layering.tsv`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use proc_macro2::{Delimiter, Spacing, TokenStream, TokenTree};
use syn::parse::{discouraged::Speculative, ParseStream, Parser};
use syn::visit::{self, Visit};

const DIALECT_WORDS: &[&str] = &["jev", "openai", "gemini", "systemone", "typesafe"];

const DIALECT_MODULES: &[&str] = &["jev", "nanojev", "openai_decisions", "gemini_decisions"];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../plane-decisions/src")
}

fn known_list() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/layering.tsv")
}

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

/// Find the end of a test-only statement or item, including its stacked outer attributes.
fn test_node_len(tokens: &[TokenTree]) -> Option<usize> {
    let mut item = tokens;
    let mut test_only = false;
    while let [TokenTree::Punct(hash), TokenTree::Group(attr), rest @ ..] = item {
        if hash.as_char() != '#' || attr.delimiter() != Delimiter::Bracket {
            break;
        }
        let attr: Vec<_> = attr.stream().into_iter().collect();
        test_only |= match attr.as_slice() {
            [TokenTree::Ident(name)] => name == "test",
            [TokenTree::Ident(cfg), TokenTree::Group(arg)] => {
                cfg == "cfg"
                    && arg.delimiter() == Delimiter::Parenthesis
                    && arg.stream().to_string() == "test"
            }
            _ => false,
        };
        item = rest;
    }
    if !test_only {
        return None;
    }
    // Use Rust statement boundaries even for macro calls, initializers, and braced expressions
    // without semicolons. A tail expression may finish the enclosing block.
    let consume = |input: ParseStream<'_>| {
        let fork = input.fork();
        if fork.parse::<syn::Stmt>().is_ok() {
            input.advance_to(&fork);
        } else {
            input.parse::<syn::Expr>()?;
        }
        let rest: TokenStream = input.parse()?;
        Ok(tokens.len() - rest.into_iter().count())
    };
    consume.parse2(item.iter().cloned().collect()).ok()
}

/// Count identifier-like runs in production identifiers and literals using their original spelling.
fn dialect_words(source: &str) -> usize {
    fn count(stream: TokenStream, source: &str) -> usize {
        let tokens: Vec<_> = stream.into_iter().collect();
        let mut remaining = tokens.as_slice();
        let mut found = 0;
        while let Some((token, rest)) = remaining.split_first() {
            if matches!(token, TokenTree::Punct(p) if p.as_char() == '#') {
                if let Some(len) = test_node_len(remaining) {
                    remaining = &remaining[len..];
                    continue;
                }
            }
            match token {
                // Rust tokenization represents doc comments as synthesized #[doc] groups.
                TokenTree::Group(g)
                    if g.delimiter() != Delimiter::Bracket
                        || source[g.span().byte_range()].starts_with('[') =>
                {
                    found += count(g.stream(), source);
                }
                TokenTree::Ident(_) | TokenTree::Literal(_) => {
                    found += source[token.span().byte_range()]
                        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                        .filter(|run| {
                            let lower = run.to_ascii_lowercase();
                            DIALECT_WORDS.iter().any(|word| lower.contains(word))
                        })
                        .count();
                }
                _ => {}
            }
            remaining = rest;
        }
        found
    }
    count(source.parse().expect("valid Rust tokens"), source)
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

#[derive(PartialEq, Eq)]
enum UseKind {
    Name,
    Glob,
    GroupedSelf,
}

struct UseBinding {
    name: String,
    path: Vec<String>,
    kind: UseKind,
}

/// Collect each binding in a use tree together with its source path. A grouped `self`
/// binds the last path component, as in `use crate::dialect::{self as registry}`.
fn use_bindings(tokens: &[TokenTree], path: &mut Vec<String>, bindings: &mut Vec<UseBinding>) {
    match tokens {
        [TokenTree::Group(group)] if group.delimiter() == Delimiter::Brace => {
            let branches: Vec<_> = group.stream().into_iter().collect();
            for branch in use_branches(&branches) {
                use_bindings(branch, path, bindings);
            }
        }
        [TokenTree::Punct(star)] if star.as_char() == '*' => {
            bindings.push(UseBinding {
                name: "*".to_owned(),
                path: path.clone(),
                kind: UseKind::Glob,
            });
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
                    bindings.push(UseBinding {
                        name: binding,
                        path: path.clone(),
                        kind: if grouped_self {
                            UseKind::GroupedSelf
                        } else {
                            UseKind::Name
                        },
                    });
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
struct Names {
    aliases: BTreeSet<String>,
    glob_readers: BTreeSet<&'static str>,
}

#[derive(Default, Clone)]
struct Scope {
    names: Names,
    // Each parent and the name of the child entered from it. A block-local module
    // is reachable through self/super but has no name in its parent module.
    ancestors: Vec<(Option<String>, Names)>,
}

impl Scope {
    fn child(&self, child_name: Option<String>, module_names: Names) -> Self {
        let mut ancestors = self.ancestors.clone();
        ancestors.push((child_name, module_names));
        Self {
            ancestors,
            ..Self::default()
        }
    }

    fn ancestor_alias(&self, parents: usize, name: &str) -> bool {
        self.ancestors
            .iter()
            .rev()
            .nth(parents - 1)
            .is_some_and(|(_, names)| names.aliases.contains(name))
    }

    /// The names of the ancestor module a glob of `super`, `super::super`, ... imports.
    fn glob_ancestor(&self, path: &[String]) -> Option<&Names> {
        if path.is_empty() || !path.iter().all(|part| part == "super") {
            return None;
        }
        self.ancestors
            .iter()
            .rev()
            .nth(path.len() - 1)
            .map(|(_, names)| names)
    }

    fn qualified_glob_reader(&self, path: &[String], module: &Names) -> Option<String> {
        let (name, prefix) = path.split_last()?;
        let depth = self.ancestors.len();
        let (start, suffix) = match prefix {
            [root, rest @ ..] if root == "crate" => (0, rest),
            [root, rest @ ..] if root == "self" => (depth, rest),
            [root, ..] if root == "super" => {
                let levels = prefix.iter().take_while(|part| *part == "super").count();
                (depth.checked_sub(levels)?, &prefix[levels..])
            }
            _ => return None,
        };
        let target = start + suffix.len();
        let steps = self.ancestors.get(start..target)?;
        if !steps
            .iter()
            .zip(suffix)
            .all(|((child, _), part)| child.as_ref() == Some(part))
        {
            return None;
        }
        let names = self
            .ancestors
            .get(target)
            .map_or(module, |(_, names)| names);
        names
            .glob_readers
            .contains(name.as_str())
            .then(|| path.join("::"))
    }

    fn refers_to_module(
        &self,
        path: &[String],
        module: &str,
        module_names: Option<&Names>,
    ) -> bool {
        let depth = self.ancestors.len();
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
                        .ancestors
                        .first()
                        .map_or(module_names.unwrap_or(&self.names), |(_, names)| names)
                        .aliases
                        .contains(name)
            }
            [root, name] if root == "self" => {
                (depth == 0 && name == module)
                    || module_names.unwrap_or(&self.names).aliases.contains(name)
            }
            [name] => (depth == 0 && name == module) || self.names.aliases.contains(name),
            _ => false,
        }
    }
}

struct UseItem {
    end: usize,
    bindings: Vec<UseBinding>,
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
    module_names: Option<&Names>,
    uses: &BTreeMap<usize, UseItem>,
) -> Scope {
    let bindings = || uses.values().flat_map(|item| &item.bindings);
    let mut scope = inherited.clone();
    // A glob of an ancestor imports its private names too. The removals below let explicit
    // local imports and declarations shadow them.
    for binding in bindings().filter(|binding| binding.kind == UseKind::Glob) {
        if let Some(names) = inherited.glob_ancestor(&binding.path) {
            scope.names.aliases.extend(names.aliases.iter().cloned());
            scope
                .names
                .glob_readers
                .extend(names.glob_readers.iter().copied());
        }
    }
    for pair in tokens.windows(2) {
        if let [TokenTree::Ident(keyword), TokenTree::Ident(name)] = pair {
            if keyword == "mod" {
                let name = name.to_string();
                scope
                    .names
                    .aliases
                    .remove(name.strip_prefix("r#").unwrap_or(&name));
            }
        }
    }
    for binding in bindings() {
        scope.names.aliases.remove(&binding.name);
    }
    loop {
        let previous = scope.names.aliases.len();
        for binding in bindings() {
            if binding.kind != UseKind::Glob
                && scope.refers_to_module(&binding.path, rule.module(), module_names)
            {
                scope.names.aliases.insert(binding.name.clone());
            }
        }
        if scope.names.aliases.len() == previous {
            break;
        }
    }
    if matches!(rule, PathRule::Governance) {
        if bindings().any(|binding| {
            binding.kind == UseKind::Glob
                && scope.refers_to_module(&binding.path, rule.module(), module_names)
        }) {
            scope
                .names
                .glob_readers
                .extend(DRIVEN_READERS.iter().copied());
        }
        // A grouped self import binds only the type namespace.
        for binding in bindings().filter(|binding| binding.kind == UseKind::Name) {
            scope.names.glob_readers.remove(binding.name.as_str());
        }
    }
    scope
}

const DRIVEN_READERS: &[&str] = &["chars_of", "read_model"];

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
            Self::Governance => DRIVEN_READERS.contains(&name),
        }
    }

    fn prohibited_path(
        self,
        path: &[String],
        glob: bool,
        scope: &Scope,
        module_names: &Names,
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

    fn scan_file(self, root: &Path, relative: &str) -> syn::Result<Vec<String>> {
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

    fn scan(self, relative: &str, source: &str) -> syn::Result<Vec<String>> {
        self.scan_with_sources(relative, source, |_| None)
    }

    fn scan_with_sources(
        self,
        relative: &str,
        source: &str,
        read: impl Fn(&str) -> Option<String>,
    ) -> syn::Result<Vec<String>> {
        let mut found = Vec::new();
        // foo/mod.rs and foo.rs share a parent. Seed the same scope chain as inline modules.
        let module_path = relative
            .strip_suffix("/mod.rs")
            .or_else(|| relative.strip_suffix(".rs"))
            .unwrap_or(relative);
        let mut scope = Scope::default();
        let mut parent_tokens = Vec::new();
        let mut parent = String::new();
        for child in module_path.split('/').filter(|_| relative != "lib.rs") {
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
            let mut names = scope_for(
                &parent_tokens,
                self,
                &scope,
                None,
                &use_items(&parent_tokens),
            )
            .names;
            if !names.glob_readers.is_empty() {
                let parent = syn::parse2::<syn::File>(parent_tokens.iter().cloned().collect())?;
                for ident in parent.items.iter().filter_map(value_declaration) {
                    names
                        .glob_readers
                        .remove(ident.to_string().trim_start_matches("r#"));
                }
            }
            scope = scope.child(Some(child.to_owned()), names);
            if !parent.is_empty() {
                parent.push('/');
            }
            parent.push_str(child);
        }
        let stream: TokenStream = source.parse()?;
        let mut readers = ReaderSyntax::default();
        if matches!(self, Self::Governance) {
            readers.visit_file(&syn::parse2(stream.clone())?);
        }
        find_paths(stream, self, &scope, None, &readers, &mut found);
        Ok(found)
    }
}

fn value_declaration(item: &syn::Item) -> Option<&proc_macro2::Ident> {
    match item {
        syn::Item::Fn(f) => Some(&f.sig.ident),
        syn::Item::Const(c) => Some(&c.ident),
        syn::Item::Static(s) => Some(&s.ident),
        syn::Item::Struct(s) if !matches!(s.fields, syn::Fields::Named(_)) => Some(&s.ident),
        _ => None,
    }
}

/// Record reader path expressions and free value declarations. Associated item names do
/// not bind a bare name in sibling methods. Parameter and local patterns bind values in the body.
#[derive(Default)]
struct ReaderSyntax {
    paths: BTreeSet<usize>,
    declarations: BTreeSet<usize>,
    bound: BTreeSet<String>,
}

struct BindPattern<'a>(&'a mut BTreeSet<String>);

impl Visit<'_> for BindPattern<'_> {
    fn visit_pat_ident(&mut self, pat: &syn::PatIdent) {
        let name = pat.ident.to_string();
        let name = name.trim_start_matches("r#");
        if DRIVEN_READERS.contains(&name) {
            self.0.insert(name.to_owned());
        }
        visit::visit_pat_ident(self, pat);
    }
}

impl ReaderSyntax {
    fn record_path(&mut self, ident: &proc_macro2::Ident, qualified: bool) {
        let name = ident.to_string();
        let name = name.trim_start_matches("r#");
        if DRIVEN_READERS.contains(&name) && (qualified || !self.bound.contains(name)) {
            self.paths.insert(ident.span().byte_range().start);
        }
    }

    // A successful let condition binds its pattern in later parts of an && chain and in
    // the body. The initializer is evaluated with the preceding bindings.
    fn condition(&mut self, expr: &syn::Expr) {
        match expr {
            syn::Expr::Let(binding) => {
                self.visit_expr(&binding.expr);
                BindPattern(&mut self.bound).visit_pat(&binding.pat);
            }
            syn::Expr::Binary(binary) if matches!(binary.op, syn::BinOp::And(_)) => {
                self.condition(&binary.left);
                self.condition(&binary.right);
            }
            _ => self.visit_expr(expr),
        }
    }

    // A DSL need not parse as Rust. Retain the direct-call check in its token groups.
    fn macro_calls(&mut self, stream: TokenStream) {
        let tokens: Vec<_> = stream.into_iter().collect();
        for (i, token) in tokens.iter().enumerate() {
            match token {
                TokenTree::Group(group) => self.macro_calls(group.stream()),
                TokenTree::Ident(ident)
                    if matches!(tokens.get(i + 1), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis)
                        && !matches!(&tokens[..i], [.., TokenTree::Punct(p)] if matches!(p.as_char(), '.' | '$')) =>
                {
                    self.record_path(ident, i >= 2 && path_tail(&tokens[i - 2..i]).is_some());
                }
                _ => {}
            }
        }
    }
}

impl Visit<'_> for ReaderSyntax {
    fn visit_item(&mut self, item: &syn::Item) {
        if let Some(ident) = value_declaration(item) {
            self.declarations.insert(ident.span().byte_range().start);
        }
        // A nested item cannot capture its enclosing function's local values.
        let outer = std::mem::take(&mut self.bound);
        visit::visit_item(self, item);
        self.bound = outer;
    }

    fn visit_signature(&mut self, sig: &syn::Signature) {
        for arg in &sig.inputs {
            if let syn::FnArg::Typed(arg) = arg {
                BindPattern(&mut self.bound).visit_pat(&arg.pat);
            }
        }
    }

    fn visit_impl_item_fn(&mut self, item: &syn::ImplItemFn) {
        let outer = std::mem::take(&mut self.bound);
        visit::visit_impl_item_fn(self, item);
        self.bound = outer;
    }

    fn visit_trait_item_fn(&mut self, item: &syn::TraitItemFn) {
        let outer = std::mem::take(&mut self.bound);
        visit::visit_trait_item_fn(self, item);
        self.bound = outer;
    }

    fn visit_block(&mut self, block: &syn::Block) {
        let outer = self.bound.clone();
        visit::visit_block(self, block);
        self.bound = outer;
    }

    fn visit_local(&mut self, local: &syn::Local) {
        visit::visit_local(self, local);
        BindPattern(&mut self.bound).visit_pat(&local.pat);
    }

    fn visit_expr_closure(&mut self, closure: &syn::ExprClosure) {
        let outer = self.bound.clone();
        for pat in &closure.inputs {
            BindPattern(&mut self.bound).visit_pat(pat);
        }
        self.visit_expr(&closure.body);
        self.bound = outer;
    }

    fn visit_arm(&mut self, arm: &syn::Arm) {
        let outer = self.bound.clone();
        BindPattern(&mut self.bound).visit_pat(&arm.pat);
        if let Some((_, guard)) = &arm.guard {
            self.condition(guard);
        }
        self.visit_expr(&arm.body);
        self.bound = outer;
    }

    fn visit_expr_if(&mut self, branch: &syn::ExprIf) {
        let outer = self.bound.clone();
        self.condition(&branch.cond);
        self.visit_block(&branch.then_branch);
        self.bound = outer;
        if let Some((_, other)) = &branch.else_branch {
            self.visit_expr(other);
        }
    }

    fn visit_expr_while(&mut self, loop_expr: &syn::ExprWhile) {
        let outer = self.bound.clone();
        self.condition(&loop_expr.cond);
        self.visit_block(&loop_expr.body);
        self.bound = outer;
    }

    fn visit_expr_for_loop(&mut self, loop_expr: &syn::ExprForLoop) {
        self.visit_expr(&loop_expr.expr);
        let outer = self.bound.clone();
        BindPattern(&mut self.bound).visit_pat(&loop_expr.pat);
        self.visit_block(&loop_expr.body);
        self.bound = outer;
    }

    fn visit_expr_path(&mut self, expr: &syn::ExprPath) {
        if expr.qself.is_none() && expr.path.leading_colon.is_none() {
            if let Some(last) = expr.path.segments.last() {
                self.record_path(&last.ident, expr.path.segments.len() > 1);
            }
        }
        visit::visit_expr_path(self, expr);
    }

    fn visit_macro(&mut self, mac: &syn::Macro) {
        // Ordinary expression arguments retain their lexical scope inside a macro invocation.
        let args = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        if let Ok(args) = mac.parse_body_with(args) {
            for expr in args {
                self.visit_expr(&expr);
            }
        } else if let Ok(statements) = mac.parse_body_with(syn::Block::parse_within) {
            let outer = self.bound.clone();
            for statement in &statements {
                self.visit_stmt(statement);
            }
            self.bound = outer;
        } else {
            self.macro_calls(mac.tokens.clone());
        }
    }
}

fn find_paths(
    stream: TokenStream,
    rule: PathRule<'_>,
    inherited: &Scope,
    module_names: Option<&Names>,
    readers: &ReaderSyntax,
    found: &mut Vec<String>,
) {
    let tokens: Vec<_> = stream.into_iter().collect();
    let uses = use_items(&tokens);
    let mut scope = scope_for(&tokens, rule, inherited, module_names, &uses);
    if !scope.names.glob_readers.is_empty() {
        for token in &tokens {
            if let TokenTree::Ident(ident) = token {
                if readers
                    .declarations
                    .contains(&ident.span().byte_range().start)
                {
                    scope
                        .names
                        .glob_readers
                        .remove(ident.to_string().trim_start_matches("r#"));
                }
            }
        }
    }
    let at_module_level = module_names.is_none();
    let module_names = module_names.unwrap_or(&scope.names);
    let mut next_code = 0;
    for (i, token) in tokens.iter().enumerate() {
        if i < next_code {
            continue;
        }
        if let Some(item) = uses.get(&i) {
            let mut reported = BTreeSet::new();
            for binding in &item.bindings {
                let path = &binding.path;
                let direct =
                    rule.prohibited_path(path, binding.kind == UseKind::Glob, &scope, module_names);
                let hit = if direct.is_none() && binding.kind == UseKind::Name {
                    scope.qualified_glob_reader(path, module_names)
                } else {
                    direct
                };
                if let Some(hit) = hit {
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
                let nested_module = match &tokens[..i] {
                    [.., TokenTree::Ident(keyword), TokenTree::Ident(name)] if keyword == "mod" => {
                        Some(name)
                    }
                    _ => None,
                };
                if let Some(name) = nested_module {
                    let name = at_module_level
                        .then(|| name.to_string().trim_start_matches("r#").to_owned());
                    let nested = scope.child(name, module_names.clone());
                    find_paths(group.stream(), rule, &nested, None, readers, found);
                } else {
                    find_paths(
                        group.stream(),
                        rule,
                        &scope,
                        Some(module_names),
                        readers,
                        found,
                    );
                }
                continue;
            }
            TokenTree::Ident(ident) => ident.to_string(),
            _ => continue,
        };
        let qualifier = qualifier.strip_prefix("r#").unwrap_or(&qualifier);
        if !qualified
            && scope.names.glob_readers.contains(qualifier)
            && readers.paths.contains(&token.span().byte_range().start)
        {
            found.push(qualifier.to_owned());
        }
        if !qualified && path_tail(&tokens[i + 1..]).is_some() {
            let mut path = vec![qualifier.to_owned()];
            let mut tail = &tokens[i + 1..];
            let mut end = token.span();
            while let Some([TokenTree::Ident(name), rest @ ..]) = path_tail(tail) {
                end = name.span();
                let name = name.to_string();
                path.push(name.strip_prefix("r#").unwrap_or(&name).to_owned());
                tail = rest;
            }
            if let Some(hit) = rule.prohibited_path(&path, false, &scope, module_names) {
                found.push(hit);
            } else if readers.paths.contains(&end.byte_range().start) {
                if let Some(hit) = scope.qualified_glob_reader(&path, module_names) {
                    found.push(hit);
                }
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
        let found = dialect_words(&source);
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
    let mut scanned = Vec::new();
    for (relative, _) in all {
        if (relative == "plane.rs" || relative.starts_with("plane/")) && !is_test(&relative) {
            let bypasses = PathRule::Governance.scan_file(&root, &relative).unwrap();
            assert!(
                bypasses.is_empty(),
                "{relative} bypasses the request IR with {}",
                bypasses.join(", ")
            );
            scanned.push(relative);
        }
    }
    assert!(
        scanned.iter().any(|relative| relative == "plane.rs"),
        "plane.rs was not scanned (scanned {scanned:?}): the rule would pass vacuously"
    );
}

/// `DIALECT_MODULES` is every module under `src/dialect/` (by file or directory stem) but
/// `mod.rs`, so a new dialect cannot escape the layering rules.
#[test]
fn the_dialect_module_list_is_the_dialect_directory() {
    let dir = src().join("dialect");
    let mut found = BTreeSet::new();
    for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.expect("a directory entry").path();
        let name = path
            .file_name()
            .expect("a name")
            .to_string_lossy()
            .into_owned();
        if name == "mod.rs" {
            continue;
        }
        let stem = if path.is_dir() {
            name
        } else {
            name.strip_suffix(".rs").unwrap_or(&name).to_string()
        };
        found.insert(stem);
    }
    let listed: BTreeSet<String> = DIALECT_MODULES.iter().map(|m| m.to_string()).collect();
    assert_eq!(
        found, listed,
        "src/dialect/ and DIALECT_MODULES must name the same modules"
    );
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
    assert_eq!(dialect_words(sample), 3);
}

#[test]
fn dialect_words_skip_test_items_and_count_adjacent_production_code() {
    let sample = r##"
        //! Gemini docs
        #[doc(hidden)]
        #[cfg(test)]
        pub(crate) mod gemini_tests { const VENDOR: &str = "openai"; }
        #[cfg(not(test))]
        const WIRE: &str = r#"Jev/Gemini"#;
        mod inner {
            #[test] fn openai_examples() { assert_eq!("Gemini", "Jev"); }
            #[cfg(test)] const OPENAI: &str = { "Gemini" };
            #[doc = "typesafe"] fn r#gemini() {}
            fn metrics() {
                #[cfg(test)] crate::counts::record("Gemini");
                #[cfg(test)] count!("OpenAI");
                #[cfg(test)] { let _ = "Jev"; }
                #[cfg(test)] let gemini = { "OpenAI" };
                log("systemone");
            }
        }
    "##;
    assert_eq!(dialect_words(sample), 5);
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
fn governance_globs_track_each_reader_as_a_function_item() {
    let sample = r"
        use crate::driven::*;
        mod read_model { pub fn local() {} }
        fn examine() {
            let reader = chars_of;
            run(r#read_model);
            read_model::local();
            Local.read_model();
            {
                use crate::ir::request::read_model;
                run(read_model, chars_of);
            }
            {
                fn chars_of() {}
                run(chars_of, read_model);
            }
            {
                let chars_of = chars_of;
                run(chars_of, read_model);
            }
        }
        fn local(read_model: Reader) { run(read_model, chars_of); }
        mod nested { fn local() { run(chars_of, read_model); } }
    ";
    assert_eq!(
        PathRule::Governance.scan("plane.rs", sample).unwrap(),
        [
            "chars_of",
            "read_model",
            "chars_of",
            "read_model",
            "chars_of",
            "read_model",
            "chars_of"
        ]
    );
}

#[test]
fn governance_globs_resolve_qualified_readers_in_the_named_module() {
    let sample = r"
        use crate::driven::*;
        use crate::ir::request::read_model;
        fn examine(chars_of: Reader) {
            run(chars_of, self::chars_of, self::read_model);
            { fn chars_of() {} run(chars_of, self::r#chars_of); }
        }
        mod child {
            use crate::driven::*;
            fn chars_of() {}
            fn examine(read_model: Reader) {
                run(self::chars_of, super::chars_of, read_model, self::read_model);
                run(super::read_model, other::read_model);
            }
            mod leaf {
                fn examine() { run(super::chars_of, super::super::chars_of, super::read_model); }
            }
        }
        mod local {
            fn examine() {
                use crate::driven::*;
                run(chars_of, self::chars_of, super::read_model);
                mod inner { fn examine() { run(super::chars_of); } }
            }
        }
    ";
    assert_eq!(
        PathRule::Governance.scan("plane.rs", sample).unwrap(),
        [
            "self::chars_of",
            "self::chars_of",
            "super::chars_of",
            "self::read_model",
            "super::super::chars_of",
            "super::read_model",
            "chars_of",
        ]
    );
}

#[test]
fn governance_resolves_crate_paths_to_known_glob_bindings() {
    let sample = r"
        use crate::driven::*;
        fn examine() { run(crate::plane::chars_of, crate::other::chars_of); }
        mod child {
            use crate::driven::*;
            fn read_model() {}
            fn examine() {
                run(crate::plane::read_model, crate::plane::child::read_model);
                run(crate::plane::child::chars_of, super::child::chars_of);
            }
        }
        fn local() {
            mod child {
                use crate::driven::*;
                fn examine() { run(crate::plane::child::read_model, self::read_model); }
            }
        }
    ";
    for file in ["plane.rs", "plane/mod.rs"] {
        assert_eq!(
            PathRule::Governance.scan(file, sample).unwrap(),
            [
                "crate::plane::chars_of",
                "crate::plane::read_model",
                "crate::plane::child::chars_of",
                "super::child::chars_of",
                "self::read_model",
            ]
        );
    }
}

#[test]
fn governance_distinguishes_value_imports_from_type_only_imports() {
    let sample = r"
        use crate::driven::*;
        mod chars_of { pub struct Marker; }
        mod other { pub mod marker {} }
        use self::chars_of::*;
        use crate::plane::chars_of::{self as local};
        use self::other::marker::{self as read_model};
        use self::chars_of as both;
        fn examine() { run(chars_of, self::chars_of, read_model); }
    ";
    assert_eq!(
        PathRule::Governance.scan("plane.rs", sample).unwrap(),
        ["self::chars_of", "chars_of", "self::chars_of", "read_model"]
    );
}

#[test]
fn governance_globs_resolve_file_backed_ancestor_readers() {
    let read = |path: &str| match path {
        "plane.rs" => Some("use crate::driven::*; fn chars_of() {} mod child;".to_owned()),
        _ => None,
    };
    let sample = r"
        use super::read_model as read;
        fn examine() { run(self::read_model, super::read_model, super::chars_of); }
    ";
    assert_eq!(
        PathRule::Governance
            .scan_with_sources("plane/child.rs", sample, read)
            .unwrap(),
        ["super::read_model", "super::read_model"]
    );
}

#[test]
fn governance_globs_distinguish_method_names_and_parameter_patterns() {
    let sample = r"
        use crate::driven::*;
        struct Local;
        impl Local {
            fn chars_of() {}
            fn examine() { run(Self::chars_of, chars_of); }
        }
        fn generic<T>(chars_of: T) { run(chars_of, read_model); }
        fn callbacks() {
            run(|chars_of| chars_of, chars_of);
            run(|(read_model, _): (Reader, Reader)| { read_model }, read_model);
        }
    ";
    assert_eq!(
        PathRule::Governance.scan("plane.rs", sample).unwrap(),
        ["chars_of", "read_model", "chars_of", "read_model"]
    );
}

#[test]
fn governance_globs_find_calls_inside_macro_arguments() {
    let sample = r"
        use crate::driven::*;
        fn examine(body: &[u8], count: usize) {
            let _ = vec![chars_of(body); count];
            wire!(field => (read_model(body), Local.chars_of(body), Local::chars_of(body)));
            let chars_of = local;
            wire!(field => chars_of(body));
        }
    ";
    assert_eq!(
        PathRule::Governance.scan("plane.rs", sample).unwrap(),
        ["chars_of", "read_model"]
    );
}

#[test]
fn governance_globs_respect_pattern_binding_scopes() {
    let sample = r"
        use crate::driven::*;
        fn examine(body: &[u8]) {
            match maybe() {
                Some(chars_of) if check(chars_of) => call(chars_of),
                _ => call(chars_of),
            }
            if let Some(read_model) = lookup(read_model) {
                call(read_model);
            } else {
                call(read_model);
            }
            while let Some(chars_of) = next(chars_of) {
                call(chars_of);
            }
            for read_model in lookup(read_model) {
                call(read_model);
            }
            call(chars_of, read_model);
        }
    ";
    assert_eq!(
        PathRule::Governance.scan("plane.rs", sample).unwrap(),
        [
            "chars_of",
            "read_model",
            "read_model",
            "chars_of",
            "read_model",
            "chars_of",
            "read_model"
        ]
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

/// A child's `use super::*` sees its parent's private imports, so a renamed module and the readers
/// of a globbed one stay in reach there; an explicit import in the child still shadows them.
#[test]
fn parent_globs_carry_module_aliases_and_readers() {
    let dialect = r"
        use crate::dialect as registry;
        mod inner { use super::*; fn f() { registry::jev::read(); } }
    ";
    assert_eq!(
        PathRule::Dialect("nanojev")
            .scan("dialect/nanojev/mod.rs", dialect)
            .unwrap(),
        ["registry::jev"]
    );
    let renamed = r"
        use crate::driven as facts;
        mod inner { use super::*; fn f(b: &[u8]) { facts::chars_of(b); } }
    ";
    assert_eq!(
        PathRule::Governance.scan("plane.rs", renamed).unwrap(),
        ["facts::chars_of"]
    );
    let globbed = r"
        use crate::driven::*;
        mod inner { use super::*; fn f(b: &[u8]) { chars_of(b); } }
    ";
    assert_eq!(
        PathRule::Governance.scan("plane.rs", globbed).unwrap(),
        ["chars_of"]
    );
    let shadowed = r"
        use crate::dialect as registry;
        mod inner {
            use super::*;
            use crate::other as registry;
            fn f() { registry::jev::read(); }
        }
    ";
    assert!(PathRule::Dialect("nanojev")
        .scan("dialect/nanojev/mod.rs", shadowed)
        .unwrap()
        .is_empty());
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
