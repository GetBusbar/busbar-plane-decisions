//! Zero-DOM JSON span lookup, streaming string unescaping, exact decimal comparison, and
//! `serde_json`-compatible canonical re-spelling.

use crate::spans::{past_ws, scan, scan_with, string_end, value_end, RawMember};
use core::cmp::Ordering;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) type Put<'p> = &'p mut dyn FnMut(&[u8]);

const HEX: &[u8; 16] = b"0123456789abcdef";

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

pub(crate) fn put_string(text: &str, put: Put<'_>) {
    put(b"\"");
    put_escaped(text.as_bytes(), &mut *put);
    put(b"\"");
}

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

pub(crate) fn put_string_bytes(
    content: impl Iterator<Item = u8>,
    put: &mut (impl FnMut(&[u8]) + ?Sized),
) {
    put(b"\"");
    let mut buf = [0u8; 6];
    for byte in content {
        match escape(byte, &mut buf) {
            Some(n) => put(&buf[..n]),
            None => put(&[byte]),
        }
    }
    put(b"\"");
}

/// Streaming UTF-8 byte iterator decoding escapes of a quoted JSON string in place.
pub(crate) struct Unescaped<'a> {
    raw: &'a [u8],
    at: usize,
    queue: [u8; 4],
    next: usize,
    len: usize,
}

impl<'a> Unescaped<'a> {
    pub(crate) fn of(quoted: &'a [u8]) -> Self {
        Self::within(inner(quoted))
    }

    /// Decodes `raw`, the rest of a string's inner text from any character boundary.
    fn within(raw: &'a [u8]) -> Self {
        Self {
            raw,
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
        #[cfg(test)]
        crate::counts::bump(&crate::counts::UNESCAPED_STEPS);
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

pub(crate) fn text(raw: &[u8]) -> Option<Cow<'_, str>> {
    let [b'"', content @ .., b'"'] = raw else {
        return None;
    };
    if content.contains(&b'\\') {
        busbar_plugin_sdk::json::parse::<String>(raw)
            .ok()
            .map(Cow::Owned)
    } else {
        core::str::from_utf8(content).ok().map(Cow::Borrowed)
    }
}

pub(crate) fn names(raw: Option<&[u8]>, want: &str) -> bool {
    raw.is_some_and(|raw| raw.first() == Some(&b'"') && Unescaped::of(raw).eq(want.bytes()))
}

/// The text between the quotes of a quoted JSON string, its escapes undecoded.
fn inner(quoted: &[u8]) -> &[u8] {
    quoted
        .get(1..quoted.len().saturating_sub(1))
        .unwrap_or_default()
}

/// Orders two quoted JSON strings by their decoded bytes, reading neither past their first
/// difference: a long member name is not read again for every other name it is compared with.
fn order(a: &[u8], b: &[u8]) -> Ordering {
    let (a, b) = (inner(a), inner(b));
    let at = a
        .iter()
        .zip(b)
        .position(|(a, b)| a != b || *a == b'\\')
        .unwrap_or_else(|| a.len().min(b.len()));
    #[cfg(test)]
    crate::counts::add(&crate::counts::KEY_BYTES, at + 1);
    match (a.get(at), b.get(at)) {
        (Some(b'\\'), _) | (_, Some(b'\\')) => {
            Unescaped::within(&a[at..]).cmp(Unescaped::within(&b[at..]))
        }
        (a, b) => a.cmp(&b),
    }
}

fn key_is(a: &[u8], b: &[u8]) -> bool {
    a == b || order(a, b).is_eq()
}

pub(crate) fn trimmed(b: &[u8]) -> Option<&[u8]> {
    let start = past_ws(b, 0);
    b.get(start..value_end(b, start)?)
}

pub(crate) fn member<'a>(object: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let mut found = None;
    scan(object, 0, |m| {
        if m.is(key) {
            found = object.get(m.value_start..m.value_end);
        }
    })?;
    found
}

pub(crate) fn last_value(object: &[u8], raw_key: &[u8]) -> Option<(usize, usize)> {
    let mut found = None;
    scan(object, 0, |m| {
        if key_is(m.raw_key, raw_key) {
            found = Some((m.value_start, m.value_end));
        }
    })?;
    found
}

pub(crate) fn member_raw<'a>(object: &'a [u8], raw_key: &[u8]) -> Option<&'a [u8]> {
    let (start, end) = last_value(object, raw_key)?;
    object.get(start..end)
}

/// Counts all member occurrences (including duplicates; valid as a key count after duplicate checks).
pub(crate) fn member_count(object: &[u8]) -> Option<usize> {
    let mut count = 0;
    scan(object, 0, |_| count += 1)?;
    Some(count)
}

#[cfg(test)]
pub(crate) fn distinct_keys(object: &[u8]) -> Option<usize> {
    Some(ObjectIndex::new(object)?.len())
}

pub(crate) struct Elems<'a> {
    b: &'a [u8],
    at: usize,
    done: bool,
}

impl<'a> Elems<'a> {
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

/// Zero-allocation iterator over validated JSON object members `(raw_key, raw_value)` in order.
pub(crate) struct Members<'a> {
    b: &'a [u8],
    at: usize,
    done: bool,
}

impl<'a> Members<'a> {
    pub(crate) fn new(b: &'a [u8]) -> Option<Self> {
        let open = past_ws(b, 0);
        (b.get(open) == Some(&b'{')).then_some(Self {
            b,
            at: open + 1,
            done: false,
        })
    }
}

impl<'a> Iterator for Members<'a> {
    type Item = (&'a [u8], &'a [u8]);

    fn next(&mut self) -> Option<(&'a [u8], &'a [u8])> {
        if self.done {
            return None;
        }
        let key_start = past_ws(self.b, self.at);
        if self.b.get(key_start) == Some(&b'}') {
            self.done = true;
            return None;
        }
        let Some(key_end) = string_end(self.b, key_start) else {
            self.done = true;
            return None;
        };
        let colon = past_ws(self.b, key_end);
        if self.b.get(colon) != Some(&b':') {
            self.done = true;
            return None;
        }
        let val_start = past_ws(self.b, colon + 1);
        let Some(val_end) = value_end(self.b, val_start) else {
            self.done = true;
            return None;
        };
        let after = past_ws(self.b, val_end);
        match self.b.get(after) {
            Some(b',') => self.at = after + 1,
            Some(b'}') => self.at = after,
            _ => self.done = true,
        }
        Some((
            self.b.get(key_start..key_end)?,
            self.b.get(val_start..val_end)?,
        ))
    }
}

fn is_number(first: u8) -> bool {
    first == b'-' || first.is_ascii_digit()
}

type Exponent<'n> = Option<(bool, &'n [u8])>;
type NumberParts<'n> = (&'n [u8], Exponent<'n>);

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

#[derive(Clone, Copy)]
pub(crate) struct Decimal<'n> {
    sign: Ordering,
    significant: &'n [u8],
    point: i128,
    exponent: Exponent<'n>,
}

impl<'n> Decimal<'n> {
    pub(crate) fn from_json(value: &'n [u8]) -> Option<Self> {
        if !value.first().copied().is_some_and(is_number) {
            return None;
        }
        let (mantissa, exponent) = number_parts(value);
        let negative = mantissa.first() == Some(&b'-');
        let nonzero = |b: &u8| matches!(b, b'1'..=b'9');
        let Some(first) = mantissa.iter().position(nonzero) else {
            return Some(Self {
                sign: Ordering::Equal,
                significant: b"",
                point: 0,
                exponent: None,
            });
        };
        let last = mantissa.iter().rposition(nonzero).unwrap_or(first);
        let dot = mantissa
            .iter()
            .position(|&b| b == b'.')
            .unwrap_or(mantissa.len());
        // Count places from the first significant digit to the point, skipping the dot itself.
        let point = dot as i128 - first as i128 + i128::from(dot < first);
        Some(Self {
            sign: if negative {
                Ordering::Less
            } else {
                Ordering::Greater
            },
            significant: &mantissa[first..=last],
            point,
            exponent: exponent.map(|(negative, digits)| {
                let zeros = digits.iter().take_while(|&&digit| digit == b'0').count();
                (negative, &digits[zeros..])
            }),
        })
    }

    pub(crate) fn is_between(self, min: &[u8], max: &[u8]) -> bool {
        Decimal::from_json(min).is_some_and(|min| self.cmp(min).is_ge())
            && Decimal::from_json(max).is_some_and(|max| self.cmp(max).is_le())
    }

    pub(crate) fn cmp(self, other: Decimal<'_>) -> Ordering {
        let signs = self.sign.cmp(&other.sign);
        if signs != Ordering::Equal || self.sign == Ordering::Equal {
            return signs;
        }
        let magnitude = compare_points(self.exponent, other.exponent, other.point - self.point)
            .then_with(|| {
                // Trailing zeroes were removed, so any extra digits make a tied prefix bigger.
                self.significant
                    .iter()
                    .filter(|&&b| b != b'.')
                    .cmp(other.significant.iter().filter(|&&b| b != b'.'))
            });
        if self.sign.is_lt() {
            magnitude.reverse()
        } else {
            magnitude
        }
    }
}

fn compare_points(a: Exponent<'_>, b: Exponent<'_>, offset: i128) -> Ordering {
    let (a_negative, a) = a.unwrap_or((false, b""));
    let (b_negative, b) = b.unwrap_or((false, b""));
    let a_sign = if a_negative { -1 } else { 1 };
    let b_sign = if b_negative { -1 } else { 1 };
    let width = a.len().max(b.len());
    let a = core::iter::repeat_n(b'0', width - a.len()).chain(a.iter().copied());
    let b = core::iter::repeat_n(b'0', width - b.len()).chain(b.iter().copied());
    let limit = offset.abs().max(2);
    let mut difference = 0;
    for (a, b) in a.zip(b) {
        difference =
            difference * 10 + a_sign * i128::from(a - b'0') - b_sign * i128::from(b - b'0');
        // A digit pair can shift `difference` by at most 18; stopping once past `limit`
        // prevents overflow even on arbitrarily large exponents.
        if difference.abs() > limit {
            break;
        }
    }
    difference.cmp(&offset)
}

/// Checks `serde_json::Value` equality (last-key-wins objects, decoded strings, raw number parts).
pub(crate) fn same(a: &[u8], b: &[u8], work: &mut Work) -> bool {
    if a == b || !(is_container(a) && is_container(b)) {
        return same_scalars(a, b);
    }
    let Work {
        containers, open, ..
    } = work;
    containers.clear();
    if outline(a, containers, open).is_none() {
        return false;
    }
    let split = containers.len();
    if outline(b, containers, open).is_none() {
        return false;
    }
    let (left, right) = containers.split_at(split);
    let a = Outline {
        bytes: a,
        containers: left,
    };
    let b = Outline {
        bytes: b,
        containers: right,
    };
    a.same(0, &b, 0)
}

/// [`same`] where at least one of the two is no container.
pub(crate) fn same_scalars(a: &[u8], b: &[u8]) -> bool {
    a == b
        || match (a.first(), b.first()) {
            (Some(b'"'), Some(b'"')) => Unescaped::of(a).eq(Unescaped::of(b)),
            (Some(&x), Some(&y)) if is_number(x) && is_number(y) => {
                number_parts(a) == number_parts(b)
            }
            _ => false,
        }
}

fn is_container(value: &[u8]) -> bool {
    matches!(value.first(), Some(b'{' | b'['))
}

pub(crate) fn put_number(number: &[u8], put: Put<'_>) {
    let (mantissa, exponent) = number_parts(number);
    put(mantissa);
    if let Some((negative, digits)) = exponent {
        put(if negative { b"e-" } else { b"e+" });
        put(digits);
    }
}

pub(crate) fn push_number(out: &mut Vec<u8>, number: &[u8]) {
    put_number(number, &mut |piece| out.extend_from_slice(piece));
}

/// Borrowed raw JSON string ordered by its unescaped UTF-8 bytes.
#[derive(Clone, Copy)]
pub(crate) struct Spelled<'a>(pub(crate) &'a [u8]);

impl Ord for Spelled<'_> {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        order(self.0, other.0)
    }
}

const INLINE_KEYS: usize = 16;

/// Stack-backed uniqueness set for up to 16 items, spilling to a `BTreeSet` on the 17th.
pub(crate) enum SmallSet<T> {
    Inline {
        items: [Option<T>; INLINE_KEYS],
        len: usize,
    },
    Spilled(BTreeSet<T>),
}

impl<T: Ord> SmallSet<T> {
    pub(crate) const fn new() -> Self {
        Self::Inline {
            items: [const { None }; INLINE_KEYS],
            len: 0,
        }
    }

    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Inline { len, .. } => *len,
            Self::Spilled(set) => set.len(),
        }
    }

    pub(crate) fn insert(&mut self, value: T) -> bool {
        match self {
            Self::Inline { items, len } => {
                for existing in items[..*len].iter().flatten() {
                    if *existing == value {
                        return false;
                    }
                }
                if *len < INLINE_KEYS {
                    items[*len] = Some(value);
                    *len += 1;
                    return true;
                }
                let mut set = BTreeSet::new();
                for slot in items.iter_mut() {
                    if let Some(existing) = slot.take() {
                        set.insert(existing);
                    }
                }
                let fresh = set.insert(value);
                *self = Self::Spilled(set);
                fresh
            }
            Self::Spilled(set) => set.insert(value),
        }
    }
}

/// Stack-backed map for up to 16 entries, spilling to a `BTreeMap` on the 17th.
pub(crate) enum SmallMap<K, V> {
    Inline {
        entries: [Option<(K, V)>; INLINE_KEYS],
        len: usize,
    },
    Spilled(BTreeMap<K, V>),
}

impl<K: Ord, V> SmallMap<K, V> {
    pub(crate) const fn new() -> Self {
        Self::Inline {
            entries: [const { None }; INLINE_KEYS],
            len: 0,
        }
    }

    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<V> {
        match self {
            Self::Inline { entries, len } => {
                for (existing_key, existing_val) in entries[..*len].iter_mut().flatten() {
                    if *existing_key == key {
                        return Some(core::mem::replace(existing_val, value));
                    }
                }
                if *len < INLINE_KEYS {
                    entries[*len] = Some((key, value));
                    *len += 1;
                    return None;
                }
                let mut map = BTreeMap::new();
                for slot in entries.iter_mut() {
                    if let Some((existing_key, existing_val)) = slot.take() {
                        map.insert(existing_key, existing_val);
                    }
                }
                let prev = map.insert(key, value);
                *self = Self::Spilled(map);
                prev
            }
            Self::Spilled(map) => map.insert(key, value),
        }
    }

    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        match self {
            Self::Inline { entries, len } => entries[..*len]
                .iter()
                .flatten()
                .find(|(existing_key, _)| existing_key == key)
                .map(|(_, value)| value),
            Self::Spilled(map) => map.get(key),
        }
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

/// Last-occurrence index of an object's decoded member names without copying bytes.
pub(crate) struct ObjectIndex<'o> {
    object: &'o [u8],
    members: BTreeMap<Spelled<'o>, Entry>,
    unique: bool,
}

impl<'o> ObjectIndex<'o> {
    pub(crate) fn new(object: &'o [u8]) -> Option<Self> {
        Self::scan(object, 0, value_end, |_| {})
    }

    pub(crate) fn with_source(object: &'o [u8], source: &mut Vec<Entry>) -> Option<Self> {
        let base = source.len();
        let indexed = Self::scan(object, 0, value_end, |entry| source.push(entry));
        if indexed.is_none() {
            source.truncate(base);
        }
        indexed
    }

    /// Indexes the object at `at` in `object`; `ends` finds where a value ends.
    fn scan(
        object: &'o [u8],
        at: usize,
        ends: impl Fn(&[u8], usize) -> Option<usize>,
        mut record: impl FnMut(Entry),
    ) -> Option<Self> {
        let mut members = BTreeMap::new();
        let mut unique = true;
        scan_with(object, at, ends, |member| {
            let entry = Entry::of(member);
            // BTreeMap::insert retains the first key but updates the value span to the last occurrence.
            unique &= members.insert(Spelled(member.raw_key), entry).is_none();
            record(entry);
        })?;
        Some(Self {
            object,
            members,
            unique,
        })
    }

    pub(crate) fn len(&self) -> usize {
        self.members.len()
    }

    pub(crate) fn unique(&self) -> bool {
        self.unique
    }

    pub(crate) fn last(&self, key: &[u8]) -> Option<Entry> {
        self.members.get(&Spelled(key)).copied()
    }

    pub(crate) fn get(&self, key: &[u8]) -> Option<&'o [u8]> {
        self.last(key).map(|entry| self.member(entry).1)
    }

    pub(crate) fn sorted(&self) -> impl Iterator<Item = (&'o [u8], &'o [u8])> + '_ {
        self.members.values().map(move |&entry| self.member(entry))
    }

    pub(crate) fn member(&self, entry: Entry) -> (&'o [u8], &'o [u8]) {
        entry.in_object(self.object)
    }
}

/// One container with the end of every container inside it, found in one walk: a nested value is
/// passed over without being walked again for each level it sits under.
struct Outline<'a> {
    bytes: &'a [u8],
    /// The `(start, end)` of each container, in order of its start.
    containers: &'a [(usize, usize)],
}

/// Appends the `(start, end)` of the container `bytes` opens with and of each inside it, in order of
/// its start. `open` holds the ones not yet ended.
fn outline(
    bytes: &[u8],
    containers: &mut Vec<(usize, usize)>,
    open: &mut Vec<usize>,
) -> Option<()> {
    open.clear();
    let mut i = 0;
    loop {
        match bytes.get(i)? {
            b'"' => i = string_end(bytes, i)?,
            b'{' | b'[' => {
                open.push(containers.len());
                containers.push((i, i));
                i += 1;
            }
            b'}' | b']' => {
                i += 1;
                containers.get_mut(open.pop()?)?.1 = i;
                if open.is_empty() {
                    break;
                }
            }
            _ => i += 1,
        }
    }
    #[cfg(test)]
    crate::counts::add(&crate::counts::WALKED_BYTES, i);
    Some(())
}

impl<'a> Outline<'a> {
    fn value_end(&self, start: usize) -> Option<usize> {
        if !is_container(self.bytes.get(start..)?) {
            return value_end(self.bytes, start);
        }
        let at = self
            .containers
            .binary_search_by_key(&start, |&(start, _)| start)
            .ok()?;
        self.containers.get(at).map(|&(_, end)| end)
    }

    fn value(&self, start: usize) -> Option<&'a [u8]> {
        self.bytes.get(start..self.value_end(start)?)
    }

    fn members(&self, start: usize) -> Option<ObjectIndex<'a>> {
        ObjectIndex::scan(self.bytes, start, |_, at| self.value_end(at), |_| {})
    }

    /// Where the first element of the array at `array` starts, unless it is empty.
    fn first_element(&self, array: usize) -> Option<usize> {
        let first = past_ws(self.bytes, array + 1);
        (self.bytes.get(first) != Some(&b']')).then_some(first)
    }

    /// Where the element after the one at `element` starts, unless that is the last.
    fn element_after(&self, element: usize) -> Option<usize> {
        let after = past_ws(self.bytes, self.value_end(element)?);
        (self.bytes.get(after) == Some(&b',')).then(|| past_ws(self.bytes, after + 1))
    }

    /// Whether the value at `at` equals the value at `by` in `other`, as [`same`] judges it.
    fn same(&self, at: usize, other: &Outline<'_>, by: usize) -> bool {
        match (self.bytes.get(at), other.bytes.get(by)) {
            (Some(b'{'), Some(b'{')) => {
                let (Some(a), Some(b)) = (self.members(at), other.members(by)) else {
                    return false;
                };
                a.len() == b.len()
                    && a.members
                        .values()
                        .zip(b.members.values())
                        .all(|(&left, &right)| {
                            key_is(a.member(left).0, b.member(right).0)
                                && self.same(left.value.0, other, right.value.0)
                        })
            }
            (Some(b'['), Some(b'[')) => {
                let (mut a, mut b) = (self.first_element(at), other.first_element(by));
                loop {
                    match (a, b) {
                        (None, None) => return true,
                        (Some(at), Some(by)) if self.same(at, other, by) => {
                            (a, b) = (self.element_after(at), other.element_after(by));
                        }
                        _ => return false,
                    }
                }
            }
            _ => self
                .value(at)
                .zip(other.value(by))
                .is_some_and(|(a, b)| same_scalars(a, b)),
        }
    }

    /// Appends the value at `at` as [`respell`] does; `entries` is the stack its recursion shares.
    fn respell(&self, at: usize, out: &mut Vec<u8>, entries: &mut Vec<Entry>) -> bool {
        match self.bytes.get(at) {
            Some(b'{') => {
                let Some(index) = self.members(at) else {
                    return false;
                };
                let base = entries.len();
                entries.extend(index.members.into_values());
                let end = entries.len();
                let mut next = base;
                let mut sound = true;
                out.push(b'{');
                while sound && next < end {
                    if next != base {
                        out.push(b',');
                    }
                    let entry = entries[next];
                    next += 1;
                    push_string(out, Unescaped::of(entry.in_object(self.bytes).0));
                    out.push(b':');
                    sound = self.respell(entry.value.0, out, entries);
                }
                out.push(b'}');
                entries.truncate(base);
                sound
            }
            Some(b'[') => {
                out.push(b'[');
                let mut element = self.first_element(at);
                let mut first = true;
                while let Some(at) = element {
                    if !first {
                        out.push(b',');
                    }
                    first = false;
                    if !self.respell(at, out, entries) {
                        return false;
                    }
                    element = self.element_after(at);
                }
                out.push(b']');
                true
            }
            _ => self
                .value(at)
                .is_some_and(|value| respell_scalar(value, out)),
        }
    }
}

/// Appends `value` in canonical `serde_json::Value` form.
pub(crate) fn respell(value: &[u8], out: &mut Vec<u8>, work: &mut Work) -> bool {
    if !is_container(value) {
        return respell_scalar(value, out);
    }
    let Work {
        entries,
        containers,
        open,
    } = work;
    containers.clear();
    if outline(value, containers, open).is_none() {
        return false;
    }
    let outline = Outline {
        bytes: value,
        containers,
    };
    outline.respell(0, out, entries)
}

fn respell_scalar(value: &[u8], out: &mut Vec<u8>) -> bool {
    match value.first() {
        Some(b'"') => push_string(out, Unescaped::of(value)),
        Some(&first) if is_number(first) => push_number(out, value),
        Some(_) => out.extend_from_slice(value),
        None => return false,
    }
    true
}

#[derive(Debug, Default)]
pub(crate) struct Scratch {
    pub(crate) out: Vec<u8>,
    work: Work,
}

/// The buffers a rewrite's comparisons and respellings share.
#[derive(Debug, Default)]
pub(crate) struct Work {
    pub(crate) entries: Vec<Entry>,
    /// What the [`Outline`]s in use hold.
    containers: Vec<(usize, usize)>,
    /// The containers [`outline`] has not seen the end of.
    open: Vec<usize>,
}

impl Scratch {
    pub(crate) fn parts(&mut self) -> (&mut Vec<u8>, &mut Work) {
        (&mut self.out, &mut self.work)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_order_respects_precision_and_equivalent_spellings() {
        for (left, right, expected) in [
            ("0.125000000000000001", "0.125", Ordering::Greater),
            ("0.125", "0.124999999999999999", Ordering::Greater),
            ("-2.3", "-2.30", Ordering::Equal),
            ("-2.31", "-2.3", Ordering::Less),
            ("1.250E-0001", "125e-3", Ordering::Equal),
            ("-0.000e+200", "0", Ordering::Equal),
            ("-1e-400", "-0", Ordering::Less),
            ("0", "1e-400", Ordering::Less),
            (
                "1e1000000000000000000000000000000000000000",
                "10e999999999999999999999999999999999999999",
                Ordering::Equal,
            ),
            (
                "1e-1000000000000000000000000000000000000000",
                "0.1e-999999999999999999999999999999999999999",
                Ordering::Equal,
            ),
            (
                "1e-1000000000000000000000000000000000000000",
                "1e-999999999999999999999999999999999999999",
                Ordering::Less,
            ),
            (
                "1e1000000000000000000000000000000000000000",
                "2e-1000000000000000000000000000000000000000",
                Ordering::Greater,
            ),
        ] {
            let a = Decimal::from_json(left.as_bytes()).unwrap();
            let b = Decimal::from_json(right.as_bytes()).unwrap();
            assert_eq!(a.cmp(b), expected, "{left} compared with {right}");
            assert_eq!(b.cmp(a), expected.reverse(), "{right} compared with {left}");
        }
    }

    #[test]
    fn decimal_range_includes_both_boundaries() {
        for (raw, within) in [
            ("0.010", true),
            ("99e-2", true),
            ("5e-1", true),
            ("0.009", false),
            ("1", false),
        ] {
            let number = Decimal::from_json(raw.as_bytes()).unwrap();
            assert_eq!(number.is_between(b"0.01", b"0.99"), within, "{raw}");
        }
        assert!(Decimal::from_json(br#""0.5""#).is_none());
    }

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

    #[test]
    fn small_map_inline_and_spilled_preserve_spelled_key_equality() {
        let raw_keys: Vec<Vec<u8>> = (0..24)
            .map(|i| format!(r#""k{i:02}""#).into_bytes())
            .collect();
        let mut map: SmallMap<Spelled<'_>, usize> = SmallMap::new();
        for (i, key) in raw_keys.iter().enumerate() {
            assert_eq!(map.insert(Spelled(key), i), None);
            assert!(matches!(map, SmallMap::Inline { .. }) == (i < INLINE_KEYS));
            assert_eq!(map.get(&Spelled(key)), Some(&i));
        }
        assert!(matches!(map, SmallMap::Spilled(_)));
        assert_eq!(map.get(&Spelled(br#""\u006b00""#)), Some(&0));
        assert_eq!(map.insert(Spelled(br#""\u006b00""#), 99), Some(0));
        assert_eq!(map.get(&Spelled(br#""k00""#)), Some(&99));

        let mut small: SmallMap<Spelled<'_>, usize> = SmallMap::new();
        assert_eq!(small.insert(Spelled(br#""alpha""#), 1), None);
        assert_eq!(small.get(&Spelled(br#""\u0061lpha""#)), Some(&1));
        assert_eq!(small.insert(Spelled(br#""\u0061lpha""#), 2), Some(1));
        assert_eq!(small.get(&Spelled(br#""alpha""#)), Some(&2));
        assert!(matches!(small, SmallMap::Inline { len: 1, .. }));
    }

    /// A number's exponent is read once, when the number is: its leading zeros, however many, are
    /// not compared again with every other number.
    #[test]
    fn a_decimal_holds_its_exponent_without_leading_zeros() {
        for (raw, digits) in [
            ("1e-0000", ""),
            ("1e-0007", "7"),
            ("1E+00400", "400"),
            ("1e10", "10"),
        ] {
            let number = Decimal::from_json(raw.as_bytes()).unwrap();
            assert_eq!(
                number.exponent.map(|(_, digits)| digits),
                Some(digits.as_bytes()),
                "{raw}"
            );
        }
        let padded = format!("5e-{}1", "0".repeat(1000));
        let (padded, plain) = (padded.as_bytes(), b"0.5");
        let padded = Decimal::from_json(padded).unwrap();
        assert!(padded.cmp(Decimal::from_json(plain).unwrap()).is_eq());
    }
}
