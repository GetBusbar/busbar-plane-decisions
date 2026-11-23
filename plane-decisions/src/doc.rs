//! JSON read and written where it lies: the member and element spans of a document already known to
//! parse, the characters a string spells, and a value re-spelled the way `serde_json::Value`
//! spells it (members in name order, the last of a repeated name, strings re-escaped, an exponent
//! as `e`, a sign and digits). No document tree is built.

use crate::spans::{past_ws, scan, value_end, RawMember};
use std::collections::BTreeMap;

/// Where a writer sends its bytes, a piece at a time.
pub(crate) type Put<'p> = &'p mut dyn FnMut(&[u8]);

const HEX: &[u8; 16] = b"0123456789abcdef";

/// The escape `serde_json` writes for `byte` inside a string, in `buf`: its length, or `None` for
/// a byte written as it is.
pub(crate) fn escape(byte: u8, buf: &mut [u8; 6]) -> Option<usize> {
    let short = match byte {
        b'"' => b'"',
        b'\\' => b'\\',
        0x08 => b'b',
        0x0c => b'f',
        b'\n' => b'n',
        b'\r' => b'r',
        b'\t' => b't',
        0..=0x1f => {
            *buf = [
                b'\\',
                b'u',
                b'0',
                b'0',
                HEX[usize::from(byte >> 4)],
                HEX[usize::from(byte & 0x0f)],
            ];
            return Some(6);
        }
        _ => return None,
    };
    buf[0] = b'\\';
    buf[1] = short;
    Some(2)
}

/// `content` as the inside of a JSON string, handed to `put` in runs.
pub(crate) fn put_escaped(content: &[u8], put: Put<'_>) {
    let mut buf = [0u8; 6];
    let mut from = 0;
    for (at, &byte) in content.iter().enumerate() {
        if let Some(n) = escape(byte, &mut buf) {
            put(&content[from..at]);
            put(&buf[..n]);
            from = at + 1;
        }
    }
    put(&content[from..]);
}

/// `text` as a JSON string, quotes included.
pub(crate) fn put_string(text: &str, put: Put<'_>) {
    put(b"\"");
    put_escaped(text.as_bytes(), &mut *put);
    put(b"\"");
}

/// `content` as a JSON string, quotes included, appended to `out`.
pub(crate) fn push_string(out: &mut Vec<u8>, content: impl Iterator<Item = u8>) {
    out.push(b'"');
    let mut buf = [0u8; 6];
    for byte in content {
        match escape(byte, &mut buf) {
            Some(n) => out.extend_from_slice(&buf[..n]),
            None => out.push(byte),
        }
    }
    out.push(b'"');
}

/// The bytes of a JSON string, its escapes decoded, read where it is written.
pub(crate) struct Unescaped<'a> {
    raw: &'a [u8],
    at: usize,
    queue: [u8; 4],
    next: usize,
    len: usize,
}

impl<'a> Unescaped<'a> {
    /// The string `quoted` writes, quotes included.
    pub(crate) fn of(quoted: &'a [u8]) -> Self {
        Self {
            raw: quoted
                .get(1..quoted.len().saturating_sub(1))
                .unwrap_or_default(),
            at: 0,
            queue: [0; 4],
            next: 0,
            len: 0,
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let digits = self.raw.get(self.at..self.at + 4)?;
        let mut value = 0;
        for &digit in digits {
            value = value * 16 + char::from(digit).to_digit(16)?;
        }
        self.at += 4;
        Some(value)
    }

    /// The first byte of the character a `\u` escape names (its digits next), the rest queued.
    fn unicode(&mut self) -> Option<u8> {
        let mut scalar = self.hex4()?;
        if (0xD800..0xDC00).contains(&scalar)
            && self.raw.get(self.at..self.at + 2) == Some(b"\\u".as_slice())
        {
            let resume = self.at;
            self.at += 2;
            match self.hex4() {
                Some(low) if (0xDC00..0xE000).contains(&low) => {
                    scalar = 0x1_0000 + ((scalar - 0xD800) << 10) + (low - 0xDC00);
                }
                _ => self.at = resume,
            }
        }
        let n = char::from_u32(scalar)
            .unwrap_or('\u{FFFD}')
            .encode_utf8(&mut self.queue)
            .len();
        self.len = n;
        self.next = 1;
        Some(self.queue[0])
    }
}

impl Iterator for Unescaped<'_> {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        if self.next < self.len {
            let byte = self.queue[self.next];
            self.next += 1;
            return Some(byte);
        }
        let byte = *self.raw.get(self.at)?;
        self.at += 1;
        if byte != b'\\' {
            return Some(byte);
        }
        let escaped = *self.raw.get(self.at)?;
        self.at += 1;
        Some(match escaped {
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'u' => return self.unicode(),
            other => other,
        })
    }
}

/// Whether `raw`, a value, is the string `want`.
pub(crate) fn names(raw: Option<&[u8]>, want: &str) -> bool {
    raw.is_some_and(|raw| raw.first() == Some(&b'"') && Unescaped::of(raw).eq(want.bytes()))
}

/// Whether two member names, as written, are one name.
fn key_is(a: &[u8], b: &[u8]) -> bool {
    a == b || Unescaped::of(a).eq(Unescaped::of(b))
}

/// The value `b` holds, from its first byte to its last.
pub(crate) fn trimmed(b: &[u8]) -> Option<&[u8]> {
    let start = past_ws(b, 0);
    b.get(start..value_end(b, start)?)
}

/// The value of the last member of `object` named `key`; `None` for a name it has not, or a value
/// that is no object.
pub(crate) fn member<'a>(object: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let mut found = None;
    scan(object, 0, |m| {
        if m.is(key) {
            found = object.get(m.value_start..m.value_end);
        }
    })?;
    found
}

/// Where the last member of `object` named as `raw_key` (as written) has its value.
pub(crate) fn last_value(object: &[u8], raw_key: &[u8]) -> Option<(usize, usize)> {
    let mut found = None;
    scan(object, 0, |m| {
        if key_is(m.raw_key, raw_key) {
            found = Some((m.value_start, m.value_end));
        }
    })?;
    found
}

/// The value of the last member of `object` named as `raw_key` (as written).
pub(crate) fn member_raw<'a>(object: &'a [u8], raw_key: &[u8]) -> Option<&'a [u8]> {
    let (start, end) = last_value(object, raw_key)?;
    object.get(start..end)
}

/// How many names `object` holds, a repeated one counted once.
pub(crate) fn distinct_keys(object: &[u8]) -> Option<usize> {
    Some(ObjectIndex::new(object)?.len())
}

/// The elements of the array `b`, in order.
pub(crate) struct Elems<'a> {
    b: &'a [u8],
    at: usize,
    done: bool,
}

impl<'a> Elems<'a> {
    /// The elements of `b`; `None` when it is no array.
    pub(crate) fn new(b: &'a [u8]) -> Option<Self> {
        let open = past_ws(b, 0);
        (b.get(open) == Some(&b'[')).then_some(Self {
            b,
            at: open + 1,
            done: false,
        })
    }
}

impl<'a> Iterator for Elems<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        if self.done {
            return None;
        }
        let start = past_ws(self.b, self.at);
        if self.b.get(start) == Some(&b']') {
            self.done = true;
            return None;
        }
        let Some(end) = value_end(self.b, start) else {
            self.done = true;
            return None;
        };
        let after = past_ws(self.b, end);
        match self.b.get(after) {
            Some(b',') => self.at = after + 1,
            Some(b']') => self.at = after,
            _ => self.done = true,
        }
        self.b.get(start..end)
    }
}

fn is_number(first: u8) -> bool {
    first == b'-' || first.is_ascii_digit()
}

/// A number's mantissa as written, and its exponent: whether it is negative, and its digits.
type NumberParts<'n> = (&'n [u8], Option<(bool, &'n [u8])>);

fn number_parts(number: &[u8]) -> NumberParts<'_> {
    match number.iter().position(|c| matches!(c, b'e' | b'E')) {
        None => (number, None),
        Some(at) => {
            let rest = &number[at + 1..];
            let (negative, digits) = match rest.first() {
                Some(b'-') => (true, &rest[1..]),
                Some(b'+') => (false, &rest[1..]),
                _ => (false, rest),
            };
            (&number[..at], Some((negative, digits)))
        }
    }
}

/// Whether the values `a` and `b` are the one `serde_json::Value`: a string by its characters, an
/// object by its names (the last of a repeat) and their values, an array by its elements, a number
/// by its mantissa and exponent.
pub(crate) fn same(a: &[u8], b: &[u8]) -> bool {
    if a == b {
        return true;
    }
    match (a.first(), b.first()) {
        (Some(b'"'), Some(b'"')) => Unescaped::of(a).eq(Unescaped::of(b)),
        (Some(b'{'), Some(b'{')) => same_objects(a, b),
        (Some(b'['), Some(b'[')) => same_arrays(a, b),
        (Some(&x), Some(&y)) if is_number(x) && is_number(y) => number_parts(a) == number_parts(b),
        _ => false,
    }
}

fn same_arrays(a: &[u8], b: &[u8]) -> bool {
    let (Some(mut x), Some(mut y)) = (Elems::new(a), Elems::new(b)) else {
        return false;
    };
    loop {
        match (x.next(), y.next()) {
            (None, None) => return true,
            (Some(p), Some(q)) if same(p, q) => {}
            _ => return false,
        }
    }
}

fn same_objects(a: &[u8], b: &[u8]) -> bool {
    let (Some(a), Some(b)) = (ObjectIndex::new(a), ObjectIndex::new(b)) else {
        return false;
    };
    a.len() == b.len()
        && a.sorted()
            .zip(b.sorted())
            .all(|((left_key, left), (right_key, right))| {
                key_is(left_key, right_key) && same(left, right)
            })
}

/// A number as `serde_json` keeps it: the mantissa as written, then `e`, a sign and the digits of an
/// exponent.
pub(crate) fn push_number(out: &mut Vec<u8>, number: &[u8]) {
    let (mantissa, exponent) = number_parts(number);
    out.extend_from_slice(mantissa);
    if let Some((negative, digits)) = exponent {
        out.push(b'e');
        out.push(if negative { b'-' } else { b'+' });
        out.extend_from_slice(digits);
    }
}

/// A borrowed member name, ordered by the UTF-8 bytes it spells after decoding its escapes.
pub(crate) struct Spelled<'a>(pub(crate) &'a [u8]);

impl Ord for Spelled<'_> {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        Unescaped::of(self.0).cmp(Unescaped::of(other.0))
    }
}

impl PartialOrd for Spelled<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Spelled<'_> {
    fn eq(&self, other: &Self) -> bool {
        key_is(self.0, other.0)
    }
}

impl Eq for Spelled<'_> {}

/// Where an object member's name and value lie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    key: (usize, usize),
    value: (usize, usize),
}

impl Entry {
    fn of(member: RawMember<'_>) -> Self {
        Self {
            key: (member.key_start, member.key_start + member.raw_key.len()),
            value: (member.value_start, member.value_end),
        }
    }

    fn in_object(self, object: &[u8]) -> (&[u8], &[u8]) {
        (
            &object[self.key.0..self.key.1],
            &object[self.value.0..self.value.1],
        )
    }
}

/// The last member of each decoded name in an object, indexed without copying names or values.
pub(crate) struct ObjectIndex<'o> {
    object: &'o [u8],
    members: BTreeMap<Spelled<'o>, Entry>,
    unique: bool,
}

impl<'o> ObjectIndex<'o> {
    /// Index an object with one span walk.
    pub(crate) fn new(object: &'o [u8]) -> Option<Self> {
        Self::scan(object, |_| {})
    }

    /// Index an object and append each member span in source order, including duplicates.
    pub(crate) fn with_source(object: &'o [u8], source: &mut Vec<Entry>) -> Option<Self> {
        let base = source.len();
        let indexed = Self::scan(object, |entry| source.push(entry));
        if indexed.is_none() {
            source.truncate(base);
        }
        indexed
    }

    fn scan(object: &'o [u8], mut record: impl FnMut(Entry)) -> Option<Self> {
        let mut members = BTreeMap::new();
        let mut unique = true;
        scan(object, 0, |member| {
            let entry = Entry::of(member);
            // On a repeated name the map keeps the original key and replaces its span.
            unique &= members.insert(Spelled(member.raw_key), entry).is_none();
            record(entry);
        })?;
        Some(Self {
            object,
            members,
            unique,
        })
    }

    /// The number of distinct decoded names.
    pub(crate) fn len(&self) -> usize {
        self.members.len()
    }

    /// Whether every name occurs once in this object. Values may contain their own objects.
    pub(crate) fn unique(&self) -> bool {
        self.unique
    }

    /// Where the last member of a name (as written) lies.
    pub(crate) fn last(&self, key: &[u8]) -> Option<Entry> {
        self.members.get(&Spelled(key)).copied()
    }

    /// The last value of a name (as written).
    pub(crate) fn get(&self, key: &[u8]) -> Option<&'o [u8]> {
        self.last(key).map(|entry| self.member(entry).1)
    }

    /// The last spelling of each name and its value, in decoded name order.
    pub(crate) fn sorted(&self) -> impl Iterator<Item = (&'o [u8], &'o [u8])> + '_ {
        self.members.values().map(move |&entry| self.member(entry))
    }

    /// A member's raw name and value from a span in this object.
    pub(crate) fn member(&self, entry: Entry) -> (&'o [u8], &'o [u8]) {
        entry.in_object(self.object)
    }
}

/// Append `value` spelled the way `serde_json::Value` spells it; whether it could be read.
pub(crate) fn respell(value: &[u8], out: &mut Vec<u8>, entries: &mut Vec<Entry>) -> bool {
    match value.first() {
        Some(b'{') => respell_object(value, out, entries),
        Some(b'[') => {
            let Some(elems) = Elems::new(value) else {
                return false;
            };
            out.push(b'[');
            let mut first = true;
            for elem in elems {
                if !first {
                    out.push(b',');
                }
                first = false;
                if !respell(elem, out, entries) {
                    return false;
                }
            }
            out.push(b']');
            true
        }
        Some(b'"') => {
            push_string(out, Unescaped::of(value));
            true
        }
        Some(&first) if is_number(first) => {
            push_number(out, value);
            true
        }
        Some(_) => {
            out.extend_from_slice(value);
            true
        }
        None => false,
    }
}

fn respell_object(object: &[u8], out: &mut Vec<u8>, entries: &mut Vec<Entry>) -> bool {
    let mut first = true;
    let sound = each_sorted(object, entries, |key, value, entries| {
        out.push(if first { b'{' } else { b',' });
        first = false;
        push_string(out, Unescaped::of(key));
        out.push(b':');
        respell(value, out, entries)
    });
    if sound {
        if first {
            out.push(b'{');
        }
        out.push(b'}');
    }
    sound
}

/// Each member of the object `document` that `serde_json` would hold (the last of a name), in name
/// order, as `(name as written, value)`, to `each`, which says whether to go on. The callback can
/// reuse `entries` for nested objects while the current object's spans stay at their original
/// offsets.
pub(crate) fn each_sorted<'o>(
    document: &'o [u8],
    entries: &mut Vec<Entry>,
    mut each: impl FnMut(&'o [u8], &'o [u8], &mut Vec<Entry>) -> bool,
) -> bool {
    let Some(index) = ObjectIndex::new(document) else {
        return false;
    };
    let base = entries.len();
    entries.extend(index.members.into_values());
    let end = entries.len();
    let mut at = base;
    let mut sound = true;
    while at < end {
        let (key, value) = entries[at].in_object(document);
        at += 1;
        if !each(key, value, entries) {
            sound = false;
            break;
        }
    }
    entries.truncate(base);
    sound
}

/// The buffers one rewrite is re-spelled in: made for it and released with it.
#[derive(Debug, Default)]
pub(crate) struct Scratch {
    /// What the last write built.
    pub(crate) out: Vec<u8>,
    entries: Vec<Entry>,
}

impl Scratch {
    /// `out` and the entries it is built with, apart.
    pub(crate) fn parts(&mut self) -> (&mut Vec<u8>, &mut Vec<Entry>) {
        (&mut self.out, &mut self.entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_index_keeps_last_spans_in_decoded_name_order() {
        let object = br#"{"a":1,"b":2,"\u0061":3,"\u0043":4}"#;
        let mut source = Vec::new();
        let index = ObjectIndex::with_source(object, &mut source).expect("an object");
        assert!(!index.unique());
        assert_eq!(index.len(), 3);
        assert_eq!(index.last(br#""a""#), Some(source[2]));
        assert_eq!(index.get(br#""\u0061""#), Some(&b"3"[..]));
        assert!(index.sorted().eq([
            (&br#""\u0043""#[..], &b"4"[..]),
            (&br#""\u0061""#[..], &b"3"[..]),
            (&br#""b""#[..], &b"2"[..]),
        ]));
    }
}
