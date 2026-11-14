//! JSON read and written where it lies: the member and element spans of a document already known to
//! parse, the characters a string spells, and a value re-spelled the way `serde_json::Value`
//! spells it (members in name order, the last of a repeated name, strings re-escaped, an exponent
//! as `e`, a sign and digits). No document tree is built.

use busbar_contract::spans::{scan, value_end};
use std::cell::RefCell;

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

fn past_ws(b: &[u8], mut at: usize) -> usize {
    while matches!(b.get(at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        at += 1;
    }
    at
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
    let mut count = 0;
    let mut sound = true;
    scan(object, 0, |m| match last_value(object, m.raw_key) {
        Some((at, _)) if at == m.value_start => count += 1,
        Some(_) => {}
        None => sound = false,
    })?;
    sound.then_some(count)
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
    let mut equal = true;
    let walked = scan(a, 0, |m| {
        if !equal {
            return;
        }
        match last_value(a, m.raw_key) {
            Some((at, end)) if at == m.value_start => match last_value(b, m.raw_key) {
                Some((other, other_end)) => equal = same(&a[at..end], &b[other..other_end]),
                None => equal = false,
            },
            Some(_) => {}
            None => equal = false,
        }
    });
    let (names_a, names_b) = (distinct_keys(a), distinct_keys(b));
    walked.is_some() && equal && names_a.is_some() && names_a == names_b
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

/// One member of an object being re-spelled: where its name and its value lie.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    key: (usize, usize),
    value: (usize, usize),
}

fn key_bytes<'o>(object: &'o [u8], entry: &Entry) -> &'o [u8] {
    &object[entry.key.0..entry.key.1]
}

/// The members of `object` pushed on `entries` in name order, a repeated name's members in the
/// order written; where they lie in `entries`.
fn sort_run(object: &[u8], entries: &mut Vec<Entry>) -> Option<(usize, usize)> {
    let base = entries.len();
    let walked = scan(object, 0, |m| {
        let new = Entry {
            key: (m.key_start, m.key_start + m.raw_key.len()),
            value: (m.value_start, m.value_end),
        };
        // Ordered at insert by unescaped name; a repeated name goes after its earlier members,
        // so those stay in the order written.
        let at = base
            + entries[base..].partition_point(|e| {
                Unescaped::of(key_bytes(object, e)).cmp(Unescaped::of(key_bytes(object, &new)))
                    != std::cmp::Ordering::Greater
            });
        entries.insert(at, new);
    });
    if walked.is_none() {
        entries.truncate(base);
        return None;
    }
    Some((base, entries.len()))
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
    let Some((base, end)) = sort_run(object, entries) else {
        return false;
    };
    out.push(b'{');
    let mut first = true;
    let mut at = base;
    while at < end {
        let entry = entries[at];
        at += 1;
        if at < end && key_is(key_bytes(object, &entry), key_bytes(object, &entries[at])) {
            continue;
        }
        if !first {
            out.push(b',');
        }
        first = false;
        push_string(out, Unescaped::of(key_bytes(object, &entry)));
        out.push(b':');
        if !respell(&object[entry.value.0..entry.value.1], out, entries) {
            entries.truncate(base);
            return false;
        }
    }
    out.push(b'}');
    entries.truncate(base);
    true
}

/// Each member of the object `document` that `serde_json` would hold (the last of a name), in name
/// order, as `(name as written, value)`, to `each`, which says whether to go on. The members the
/// walk sorts live in `entries`.
pub(crate) fn each_sorted<'o>(
    document: &'o [u8],
    entries: &mut Vec<Entry>,
    mut each: impl FnMut(&'o [u8], &'o [u8], &mut Vec<Entry>) -> bool,
) -> bool {
    let Some((base, end)) = sort_run(document, entries) else {
        return false;
    };
    let mut at = base;
    let mut sound = true;
    while at < end {
        let entry = entries[at];
        at += 1;
        if at < end
            && key_is(
                key_bytes(document, &entry),
                key_bytes(document, &entries[at]),
            )
        {
            continue;
        }
        let (key, value) = (
            key_bytes(document, &entry),
            &document[entry.value.0..entry.value.1],
        );
        if !each(key, value, entries) {
            sound = false;
            break;
        }
    }
    entries.truncate(base);
    sound
}

/// Buffers a document is re-spelled in, kept between uses.
#[derive(Debug, Default)]
pub(crate) struct Scratch {
    /// What the last write built.
    pub(crate) out: Vec<u8>,
    entries: Vec<Entry>,
}

impl Scratch {
    /// Append `value` as [`respell`] spells it.
    #[cfg(test)]
    pub(crate) fn respell(&mut self, value: &[u8]) -> bool {
        respell(value, &mut self.out, &mut self.entries)
    }

    /// `out` and the entries it is built with, apart.
    pub(crate) fn parts(&mut self) -> (&mut Vec<u8>, &mut Vec<Entry>) {
        (&mut self.out, &mut self.entries)
    }
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = const {
        RefCell::new(Scratch {
            out: Vec::new(),
            entries: Vec::new(),
        })
    };
}

/// This thread's [`Scratch`], held until dropped.
pub(crate) struct Held(Scratch);

/// Take this thread's [`Scratch`]: its buffers come back to the thread when the hold ends.
pub(crate) fn hold() -> Held {
    Held(SCRATCH.with_borrow_mut(core::mem::take))
}

impl core::ops::Deref for Held {
    type Target = Scratch;

    fn deref(&self) -> &Scratch {
        &self.0
    }
}

impl core::ops::DerefMut for Held {
    fn deref_mut(&mut self) -> &mut Scratch {
        &mut self.0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let kept = core::mem::take(&mut self.0);
        SCRATCH.with_borrow_mut(|slot| *slot = kept);
    }
}
