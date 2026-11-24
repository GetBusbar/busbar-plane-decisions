// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The closed JSON span walk this plane reads decision documents with: where a value's bytes begin and
//! end, member by member, without converting a number or re-spelling anything. The plugin SDK carries no
//! JSON parser, so the few walks the document code needs (core's `spans` module of the old contract, kept
//! at the same grammar) live here, on `sonic-rs` where a string has to be decoded.

/// `i` moved past the JSON whitespace (space, tab, line feed, carriage return) at it.
pub(crate) fn past_ws(b: &[u8], mut i: usize) -> usize {
    while matches!(b.get(i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        i += 1;
    }
    i
}

/// One past the closing quote of the JSON string whose opening quote is at `open_quote`, honouring
/// `\` escapes; `None` when it is not a string or never closes.
#[must_use]
pub(crate) fn string_end(b: &[u8], open_quote: usize) -> Option<usize> {
    if b.get(open_quote) != Some(&b'"') {
        return None;
    }
    let mut i = open_quote + 1;
    while let Some(c) = b.get(i) {
        match c {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// One past the JSON value that starts at `start` (whitespace before it allowed), respecting nested
/// strings, objects and arrays; a scalar ends at the first delimiter.
#[must_use]
pub(crate) fn value_end(b: &[u8], start: usize) -> Option<usize> {
    let mut i = past_ws(b, start);
    match b.get(i)? {
        b'"' => string_end(b, i),
        b'{' | b'[' => {
            let mut depth = 0usize;
            while let Some(c) = b.get(i) {
                match c {
                    b'"' => i = string_end(b, i)?,
                    b'{' | b'[' => {
                        depth += 1;
                        i += 1;
                    }
                    b'}' | b']' => {
                        depth = depth.checked_sub(1)?;
                        i += 1;
                        if depth == 0 {
                            return Some(i);
                        }
                    }
                    _ => i += 1,
                }
            }
            None
        }
        _ => {
            let first = i;
            while !matches!(
                b.get(i),
                None | Some(b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r')
            ) {
                i += 1;
            }
            (i > first).then_some(i)
        }
    }
}

/// One member as [`scan`] meets it: the raw key (quotes included, escapes as written) and the
/// member's positions.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RawMember<'a> {
    /// The key as written, quotes included.
    pub(crate) raw_key: &'a [u8],
    /// The key's opening quote.
    pub(crate) key_start: usize,
    /// The value's first byte.
    pub(crate) value_start: usize,
    /// One past the value's last byte.
    pub(crate) value_end: usize,
}

impl RawMember<'_> {
    /// Match an already validated JSON member name without allocating a decoded string.
    pub(crate) fn validated_is(&self, key: &str) -> bool {
        self.raw_key
            .get(1..self.raw_key.len().saturating_sub(1))
            .is_some_and(|inner| {
                if inner.contains(&b'\\') {
                    crate::doc::Unescaped::of(self.raw_key).eq(key.bytes())
                } else {
                    inner == key.as_bytes()
                }
            })
    }

    /// Compare a member from a structural scan that may include invalid escapes.
    #[must_use]
    pub(crate) fn is(&self, key: &str) -> bool {
        let inner = self
            .raw_key
            .get(1..self.raw_key.len().saturating_sub(1))
            .unwrap_or_default();
        if inner.contains(&b'\\') {
            self.validated_is(key)
                && sonic_rs::from_slice::<String>(self.raw_key).is_ok_and(|k| k == key)
        } else {
            inner == key.as_bytes()
        }
    }
}

/// Locate the object starting at the first significant byte at or after `at`, visiting
/// its member spans in order, including repeated names. A caller that needs valid JSON
/// must validate the input separately. The scan returns the brace offsets and stops at
/// the closing brace, or returns `None` if it cannot locate the member boundaries.
pub(crate) fn scan<'a>(
    b: &'a [u8],
    at: usize,
    mut each: impl FnMut(RawMember<'a>),
) -> Option<(usize, usize)> {
    let open = past_ws(b, at);
    if b.get(open) != Some(&b'{') {
        return None;
    }
    let mut i = past_ws(b, open + 1);
    if b.get(i) == Some(&b'}') {
        return Some((open, i));
    }
    loop {
        let key_start = i;
        let key_end = string_end(b, i)?;
        i = past_ws(b, key_end);
        if b.get(i) != Some(&b':') {
            return None;
        }
        let value_start = past_ws(b, i + 1);
        let value_end = value_end(b, value_start)?;
        i = past_ws(b, value_end);
        let comma = match b.get(i) {
            Some(b',') => Some(i),
            Some(b'}') => None,
            _ => return None,
        };
        each(RawMember {
            raw_key: b.get(key_start..key_end)?,
            key_start,
            value_start,
            value_end,
        });
        match comma {
            Some(c) => i = past_ws(b, c + 1),
            None => return Some((open, i)),
        }
    }
}

/// Whether `bytes` nest `{` or `[` deeper than `max`.
#[must_use]
pub(crate) fn exceeds_max_depth(bytes: &[u8], max: usize) -> bool {
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;
    for &b in bytes {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > max {
                    return true;
                }
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_meets_every_member_with_its_positions() {
        let body = br#" {"a": 1, "b" : [1,{"c":"x"}], "a":"y"} "#;
        let mut seen = Vec::new();
        let walked = scan(body, 0, |m| {
            seen.push((
                m.raw_key.to_vec(),
                body[m.value_start..m.value_end].to_vec(),
            ));
        });
        assert!(walked.is_some());
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[1].1, br#"[1,{"c":"x"}]"#);
        assert_eq!(seen[2].1, br#""y""#);
    }

    #[test]
    fn scan_refuses_what_is_not_one_object() {
        assert!(scan(b"[1]", 0, |_| {}).is_none());
        assert!(scan(br#"{"a":1"#, 0, |_| {}).is_none());
        assert!(scan(br#"{"a" 1}"#, 0, |_| {}).is_none());
    }

    #[test]
    fn a_key_is_compared_with_its_escapes_decoded() {
        let body = br#"{"mo\u0064el":1}"#;
        let mut hit = false;
        scan(body, 0, |m| hit = m.is("model"));
        assert!(hit);
    }

    #[test]
    fn depth_counts_only_structure_outside_strings() {
        assert!(!exceeds_max_depth(br#"{"a":"[[[[{{"}"#, 2));
        assert!(exceeds_max_depth(b"[[[1]]]", 2));
    }
}
