// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! LR-185 abi-names (busbar-release LINT-RULES): the plugin's source names no ABI type. The SDK's typed trait and its
//! adapter own the wire, so an ABI swap changes no line here. The scan is lexical and SDK-rooted: every path that
//! starts at `busbar_plugin_sdk` (a `use` tree included) may not pass through a wire module or name a wire item, and no
//! path names the record `tag` table. Comments and string literals are left out; `tests` directories and `*tests.rs`
//! files are skipped. The plugin's own modules keep their names.

const MODULES: &[&str] = &[
    "records",
    "ffi",
    "types",
    "call",
    "wire",
    "__wire",
    "bridge",
    "tag",
    "host_side",
];
const ITEMS: &[&str] = &[
    "Call",
    "RawOut",
    "Status",
    "HostFns",
    "Host",
    "ChainBytes",
    "Reply",
];

/// One token of the source: an identifier, `::`, or one punctuation character.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Tok {
    Word(String),
    Path,
    Punct(char),
}

/// The tokens of `src` with their line, comments and literals left out.
fn tokens(src: &str) -> Vec<(usize, Tok)> {
    let (mut out, mut line, mut chars) = (Vec::new(), 1, src.chars().peekable());
    while let Some(c) = chars.next() {
        let mut look = chars.clone();
        match (c, look.next(), look.next()) {
            ('\n', _, _) => line += 1,
            ('/', Some('/'), _) => while chars.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*'), _) => {
                chars.next();
                let mut prev = ' ';
                for c in chars.by_ref() {
                    if c == '\n' {
                        line += 1;
                    }
                    if prev == '*' && c == '/' {
                        break;
                    }
                    prev = c;
                }
            }
            ('"', _, _) => skip_string(&mut chars, &mut line, 0),
            ('\'', Some('\\'), _) => while chars.next().is_some_and(|c| c != '\'') {},
            ('\'', Some(_), Some('\'')) => {
                chars.nth(1);
            }
            (':', Some(':'), _) => {
                chars.next();
                out.push((line, Tok::Path));
            }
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
                    chars.next();
                    skip_string(&mut chars, &mut line, hashes);
                    continue;
                }
                out.push((line, Tok::Word(word)));
            }
            (c, _, _) if !c.is_whitespace() => out.push((line, Tok::Punct(c))),
            _ => {}
        }
    }
    out
}

fn skip_string(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    line: &mut usize,
    hashes: usize,
) {
    while let Some(c) = chars.next() {
        match c {
            '\\' if hashes == 0 => {
                chars.next();
            }
            '\n' => *line += 1,
            '"' if (0..hashes).all(|_| chars.next_if_eq(&'#').is_some()) => return,
            _ => {}
        }
    }
}

/// The segments of the path (or `use` tree) that starts after `toks[at]`'s `::`, each with its line. Returns the
/// index after the tree.
fn tree(toks: &[(usize, Tok)], mut at: usize, found: &mut Vec<(usize, String)>) -> usize {
    loop {
        match toks.get(at) {
            Some((line, Tok::Word(w))) => {
                found.push((*line, w.clone()));
                at += 1;
                if toks.get(at).map(|t| &t.1) == Some(&Tok::Word("as".to_owned())) {
                    at += 2;
                }
                if toks.get(at).map(|t| &t.1) == Some(&Tok::Path) {
                    at += 1;
                    continue;
                }
                return at;
            }
            Some((_, Tok::Punct('{'))) => {
                at += 1;
                loop {
                    at = tree(toks, at, found);
                    match toks.get(at).map(|t| &t.1) {
                        Some(Tok::Punct(',')) => at += 1,
                        Some(Tok::Punct('}')) => return at + 1,
                        _ => return at,
                    }
                    if toks.get(at).map(|t| &t.1) == Some(&Tok::Punct('}')) {
                        return at + 1;
                    }
                }
            }
            Some((_, Tok::Punct('*'))) => return at + 1,
            _ => return at,
        }
    }
}

fn scan(dir: &std::path::Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("src is readable") {
        let path = entry.expect("an entry").path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        if path.is_dir() {
            if name != "tests" {
                scan(&path, found);
            }
            continue;
        }
        if !name.ends_with(".rs") || name.ends_with("tests.rs") {
            continue;
        }
        let toks = tokens(&std::fs::read_to_string(&path).expect("a source file"));
        for (i, (line, tok)) in toks.iter().enumerate() {
            let Tok::Word(word) = tok else { continue };
            let path_next = toks.get(i + 1).map(|t| &t.1) == Some(&Tok::Path);
            if word == "tag" && path_next {
                found.push(format!("{}:{line}: names `tag`", path.display()));
            }
            if word != "busbar_plugin_sdk" || !path_next {
                continue;
            }
            let mut segments = Vec::new();
            tree(&toks, i + 2, &mut segments);
            for (line, segment) in segments {
                if MODULES.contains(&segment.as_str()) || ITEMS.contains(&segment.as_str()) {
                    found.push(format!("{}:{line}: names `{segment}`", path.display()));
                }
            }
        }
    }
}

#[test]
fn the_source_names_no_abi_type() {
    let mut found = Vec::new();
    for krate in [
        env!("CARGO_MANIFEST_DIR"),
        concat!(env!("CARGO_MANIFEST_DIR"), "-plugin"),
    ] {
        scan(&std::path::Path::new(krate).join("src"), &mut found);
    }
    assert!(
        found.is_empty(),
        "the typed interface hides the wire:\n{}",
        found.join("\n")
    );
}
