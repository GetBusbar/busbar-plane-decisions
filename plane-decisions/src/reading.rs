// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The far end's answer, read as it is relayed: what it bills (the decision count, the tokens it
//! reports, the request fee) and whether it is a success. One streaming pass over the pieces, in any
//! split, keeping nothing of the document ([`FarEndReading`]).

use crate::codec::gemini::{self, USAGE_INPUT_TOKENS, USAGE_OUTPUT_TOKENS, USAGE_TOTAL_TOKENS};
use crate::codec::{
    PTR_EXECUTION_STATES, PTR_USAGE_INPUT_TOKENS, PTR_USAGE_OUTPUT_TOKENS, PTR_USAGE_UNITS,
};
use crate::driven::tail;

/// A non-negative decimal count, held exactly as micro-units (millionths of a unit).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Count(u64);

impl Count {
    /// One whole unit.
    pub const ONE: Count = Count(MICROS_PER_UNIT);

    /// The count in micro-units.
    const fn micros(self) -> u64 {
        self.0
    }
}

/// The largest count held: it must fit a signed 64-bit store column in micro-units.
const COUNT_MAX_MICROS: u128 = i64::MAX as u128;
const MICRO_UNIT_SCALE: u32 = 6;
const MICROS_PER_UNIT: u64 = 10u64.pow(MICRO_UNIT_SCALE);
/// Every decimal mantissa with this many digits fits in `u128`.
const MAX_MANTISSA_DIGITS: usize = 38;
const PTR_USAGE_TOTAL_TOKENS: &str = "/usage/total_tokens";

/// Where a count the plane reports comes from: the far end's own counts are kept apart from the
/// plane's floor; both bill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The far end's answer states it (`UNITS_REPORTED`); the request fee is reported so too, as
    /// the contract reports a fee unit incurred (0 or 1 on its class).
    Reported,
    /// The far end reports a fractional count; `amount` carries exact micro-units.
    ReportedMicros,
    /// The plane's own floor for a success whose answer states no count (`UNITS_FLOOR`): one
    /// decision.
    Floor,
}

/// One unit count, as the plane reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Units {
    /// Index into [`tail::BILLABLE_CLASSES`].
    pub class: u32,
    /// Where the count comes from.
    pub source: Source,
    /// The cumulative count: whole units except for [`Source::ReportedMicros`].
    pub amount: u64,
}

/// A usage member the far end's success answer carries but that is not an exact representable
/// count (or a required count it does not carry): located, never a silent 0.
/// Present unreadable counts are refused; readable siblings still bill.
/// Names the member's pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnreadableUsage(pub &'static str);

/// What one answer bills: the decision count, the input and output tokens, and the request fee,
/// each [`Units`] naming its own [`tail::BILLABLE_CLASSES`] class. `None` = nothing in that class.
pub type Counts = [Option<Units>; 4];

/// A usage member as the answer states it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Member {
    /// The answer has no such member.
    #[default]
    Absent,
    /// An exact non-negative count within the declared store range.
    Exact(Count),
    /// A provider's exact integer count, without a micro-unit range restriction.
    Integer(u64),
    /// Present, and not a representable count.
    Unreadable,
}

/// What a member of the answer is to the reading: `/error`, the dialect's usage parent (`/usage`
/// for `jev`, `/execution` for `nanojev`), one of the three usage
/// counts (by its index in its dialect's [`Usage::counted`]), or none of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Slot {
    #[default]
    Other,
    Error,
    Usage,
    Count(usize),
}

/// Where a dialect's answer states its counts: the top-level member holding them, and the members
/// under it, `(name, pointer)`, in [`Counts`]' order (decision, input tokens, output tokens).
struct Usage {
    parent: &'static [u8],
    counted: &'static [(&'static [u8], &'static str)],
    /// The decision count is required: a success with none bills the plane's floor and raises
    /// 5029 ([`UnreadableUsage`]).
    required: bool,
    /// The native-token rule ([`integer_tokens`]): only the input and output tokens bill, each only
    /// as an exact non-negative integer; no decision count, no request fee and no floor.
    native: bool,
}

/// Each dialect's [`Usage`], in [`tail::DIALECTS`]' order: `jev` reads `/usage/units` (one decision
/// when absent) and its tokens; `nanojev` reads the upstream's own billing unit,
/// `/execution/states`, and a success with no count bills the plane's floor and raises 5029.
/// `gemini-decisions` and `openai-decisions` bill native tokens; the first count of each (its
/// total) bills nothing.
const USAGE: [Usage; 4] = [
    Usage {
        parent: b"usage",
        counted: &[
            (b"units", PTR_USAGE_UNITS),
            (b"input_tokens", PTR_USAGE_INPUT_TOKENS),
            (b"output_tokens", PTR_USAGE_OUTPUT_TOKENS),
        ],
        required: false,
        native: false,
    },
    Usage {
        parent: b"execution",
        counted: &[(b"states", PTR_EXECUTION_STATES)],
        required: true,
        native: false,
    },
    Usage {
        parent: b"usage",
        counted: &[
            (USAGE_TOTAL_TOKENS.as_bytes(), PTR_USAGE_TOTAL_TOKENS),
            (USAGE_INPUT_TOKENS.as_bytes(), "/usage/total_input_tokens"),
            (USAGE_OUTPUT_TOKENS.as_bytes(), "/usage/total_output_tokens"),
        ],
        required: true,
        native: true,
    },
    Usage {
        parent: b"usage",
        counted: &[
            (USAGE_TOTAL_TOKENS.as_bytes(), PTR_USAGE_TOTAL_TOKENS),
            (b"input_tokens", PTR_USAGE_INPUT_TOKENS),
            (b"output_tokens", PTR_USAGE_OUTPUT_TOKENS),
        ],
        required: false,
        native: true,
    },
];

// Every dialect has its usage row: a dialect added without one fails to build.
const _: () = assert!(USAGE.len() == tail::DIALECTS.len());

/// The longest member name compared ("output_tokens"), with room.
const KEY_CAP: usize = 24;
/// What a member name's escape that names no ASCII character decodes to in the name read: a byte
/// no UTF-8 text holds, so no name compared matches it.
const NOT_ASCII: u8 = 0xFF;
/// Bounded decimal spelling, including fractions and exponent notation: a count spelled in fewer
/// bytes is read; one that fills the buffer (32 bytes or more, kept truncated) is unreadable.
const SCALAR_CAP: usize = 32;

/// The far end's answer, read as it is relayed.
///
/// Every piece is relayed to the caller unchanged, as it arrives, and read as it passes: a scan of
/// the JSON structure that keeps only what the money rule reads (whether `/error` is there and not
/// `null`, and the dialect's counts: `/usage/*`, or `/execution/states`), in fixed space. No byte of the answer is kept, so an
/// answer of any size is read in the same few bytes, with no allocation and no blocking on the hot
/// path, and the pieces may split the answer anywhere.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FarEndReading {
    /// The nesting depth: `1` inside the top-level value.
    depth: u32,
    /// Whether the container at depth 1 and at depth 2 is an object.
    object: [bool; 3],
    /// In an object at depth 1 or 2: the next string is a member name.
    want_key: bool,
    /// Inside a string; the string is a member name; the last byte was its escape.
    in_str: bool,
    str_key: bool,
    escaped: bool,
    /// The member name being read, its escapes decoded (cut at [`KEY_CAP`]: a longer one is none
    /// compared).
    key: [u8; KEY_CAP],
    key_len: usize,
    /// In a member name: the hex digits of a `\u` escape still to read, and their value so far.
    hex_left: u8,
    hex: u32,
    /// The member a value at depth 1, and at depth 2, belongs to.
    at: [Slot; 3],
    /// The scalar being read for `scalar_of` (cut at [`SCALAR_CAP`]: a longer one is no count).
    scalar: [u8; SCALAR_CAP],
    scalar_len: usize,
    scalar_of: Option<Slot>,
    /// `/error`: absent (`None`), `null` (`Some(false)`), or there (`Some(true)`).
    pub(crate) error: Option<bool>,
    /// The counts, in the dialect's [`Usage::counted`] order.
    pub(crate) members: [Member; 3],
    /// The dialect the answer is in ([`USAGE`]'s index).
    dialect: u32,
    /// The answer's first significant byte was read, and it opened an object: an answer whose
    /// top-level value is no object states no usage a reading can find.
    rooted: bool,
    root_object: bool,
}

impl FarEndReading {
    /// A reading of an answer in `dialect` ([`tail::DIALECTS`]' index), nothing received.
    #[must_use]
    pub fn for_dialect(dialect: u32) -> Self {
        Self {
            dialect,
            ..Self::default()
        }
    }

    /// The dialect's [`Usage`].
    fn usage(&self) -> &'static Usage {
        USAGE.get(self.dialect as usize).unwrap_or(&USAGE[0])
    }

    /// Read one far-end piece (relayed to the caller as it is, by the door), as far as the reading
    /// depends on: inside a string that is no member name read, only its closing quote or an
    /// escape changes the reading, so the scan jumps to the next of either (an answer is mostly
    /// such string bytes); and once the root object is read whole, nothing after it is read.
    pub fn piece(&mut self, bytes: &[u8]) {
        let mut i = 0;
        while i < bytes.len() {
            if self.rooted && self.root_object && self.depth == 0 {
                return;
            }
            if self.in_str && !self.str_key && !self.escaped {
                match memchr::memchr2(b'"', b'\\', &bytes[i..]) {
                    Some(skipped) => i += skipped,
                    None => return,
                }
            }
            self.byte(bytes[i]);
            i += 1;
        }
    }

    /// The member at the current depth a value starting now belongs to.
    fn slot(&self) -> Slot {
        match self.depth {
            1 if self.object[1] => self.at[1],
            2 if self.object[2] && self.at[1] == Slot::Usage => self.at[2],
            _ => Slot::Other,
        }
    }

    /// Whether the container the reading is in is an object it reads member names of.
    fn reads_keys(&self) -> bool {
        match self.depth {
            1 => self.object[1],
            2 => self.object[2] && self.at[1] == Slot::Usage,
            _ => false,
        }
    }

    /// A value starts: `scalar` = it is a bare scalar (a number, `true`, `false`, `null`).
    fn value(&mut self, scalar: Option<u8>) {
        let slot = self.slot();
        match (slot, scalar) {
            (Slot::Usage, _) => self.members = [Member::Absent; 3],
            (Slot::Error, None) => self.error = Some(true),
            (Slot::Count(i), None) => self.members[i] = Member::Unreadable,
            (Slot::Error | Slot::Count(_), Some(b)) => {
                self.scalar[0] = b;
                self.scalar_len = 1;
                self.scalar_of = Some(slot);
            }
            _ => {}
        }
    }

    /// The scalar being read, ended.
    pub(crate) fn end_scalar(&mut self) {
        let Some(slot) = self.scalar_of.take() else {
            return;
        };
        (self.error, self.members) = self.with_scalar(slot);
    }

    /// `/error` and the counts as they stand once the scalar being read for `slot` ends.
    fn with_scalar(&self, slot: Slot) -> (Option<bool>, [Member; 3]) {
        let (mut error, mut members) = (self.error, self.members);
        let raw = &self.scalar[..self.scalar_len];
        match slot {
            Slot::Error => error = Some(raw != b"null"),
            Slot::Count(i) => {
                members[i] = if self.usage().native {
                    gemini::token(raw).map_or(Member::Unreadable, Member::Integer)
                } else if raw == b"null" {
                    Member::Absent
                } else if self.scalar_len > SCALAR_CAP - 1 {
                    Member::Unreadable
                } else {
                    count(raw).map_or(Member::Unreadable, Member::Exact)
                };
            }
            _ => {}
        }
        (error, members)
    }

    /// A member name, read whole.
    fn end_key(&mut self) {
        let key = &self.key[..self.key_len.min(KEY_CAP)];
        let named = if self.key_len > KEY_CAP {
            Slot::Other
        } else if self.depth == 1 {
            match key {
                b"error" => Slot::Error,
                k if k == self.usage().parent => Slot::Usage,
                _ => Slot::Other,
            }
        } else {
            self.usage()
                .counted
                .iter()
                .position(|(name, _)| *name == key)
                .map_or(Slot::Other, Slot::Count)
        };
        // A repeated usage parent, or a repeated count inside it, supersedes what was read before
        // it from the key on: an answer cut before the new value is read whole bills none of it.
        match (self.depth, named) {
            (1, Slot::Usage) => self.members = [Member::Absent; 3],
            (2, Slot::Count(i)) if self.object[2] && self.at[1] == Slot::Usage => {
                self.members[i] = Member::Absent;
            }
            _ => {}
        }
        if let 1 | 2 = self.depth {
            self.at[self.depth as usize] = named;
        }
    }

    /// One decoded byte of the member name being read.
    fn key_byte(&mut self, b: u8) {
        if self.key_len < KEY_CAP {
            self.key[self.key_len] = b;
        }
        self.key_len = self.key_len.saturating_add(1);
    }

    /// One byte of a member name, read as JSON reads it (RFC 8259 section 7): an escape decoded,
    /// `\u0075` and `u` being one name.
    fn key_char(&mut self, b: u8, escaped: bool) {
        if escaped {
            match b {
                b'u' => (self.hex_left, self.hex) = (4, 0),
                b'b' => self.key_byte(0x08),
                b'f' => self.key_byte(0x0c),
                b'n' => self.key_byte(b'\n'),
                b'r' => self.key_byte(b'\r'),
                b't' => self.key_byte(b'\t'),
                other => self.key_byte(other),
            }
        } else if self.hex_left > 0 {
            let digit = char::from(b).to_digit(16).unwrap_or(0x1_0000);
            self.hex = self.hex.saturating_mul(16).saturating_add(digit);
            self.hex_left -= 1;
            if self.hex_left == 0 {
                let decoded = u8::try_from(self.hex).ok().filter(u8::is_ascii);
                self.key_byte(decoded.unwrap_or(NOT_ASCII));
            }
        } else {
            self.key_byte(b);
        }
    }

    /// One byte of the answer.
    pub(crate) fn byte(&mut self, b: u8) {
        if self.rooted && self.root_object && self.depth == 0 {
            return;
        }
        if self.in_str {
            if self.escaped {
                self.escaped = false;
                if self.str_key {
                    self.key_char(b, true);
                }
                return;
            }
            if self.str_key && self.hex_left > 0 && matches!(b, b'"' | b'\\') {
                self.hex_left = 0;
                self.key_byte(NOT_ASCII);
            }
            if b == b'"' {
                self.in_str = false;
                if self.str_key {
                    self.end_key();
                }
            } else if b == b'\\' {
                self.escaped = true;
            } else if self.str_key {
                self.key_char(b, false);
            }
            return;
        }
        if self.scalar_of.is_some() {
            if !matches!(
                b,
                b' ' | b'\t' | b'\n' | b'\r' | b',' | b'}' | b']' | b':' | b'"' | b'{' | b'['
            ) {
                if self.scalar_len < SCALAR_CAP {
                    self.scalar[self.scalar_len] = b;
                    self.scalar_len += 1;
                }
                return;
            }
            self.end_scalar();
        }

        if !self.rooted && !matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0xEF | 0xBB | 0xBF) {
            self.rooted = true;
            self.root_object = b == b'{';
        }
        match b {
            b' ' | b'\t' | b'\n' | b'\r' | b':' => {}
            b'"' => {
                self.in_str = true;
                self.escaped = false;
                self.str_key = self.reads_keys() && self.want_key;
                if self.str_key {
                    self.key_len = 0;
                    self.want_key = false;
                } else {
                    self.value(None);
                }
            }
            b'{' | b'[' => {
                self.value(None);
                self.depth = self.depth.saturating_add(1);
                if let 1 | 2 = self.depth {
                    self.object[self.depth as usize] = b == b'{';
                    self.at[self.depth as usize] = Slot::Other;
                }
                self.want_key = b == b'{';
            }
            b'}' | b']' => {
                self.depth = self.depth.saturating_sub(1);
                self.want_key = false;
            }
            b',' => self.want_key = self.reads_keys(),
            _ => self.value(Some(b)),
        }
    }

    /// The reading as the answer stands: a scalar the answer ended in is read as it is.
    pub(crate) fn settled(&self) -> (Option<bool>, [Member; 3]) {
        // Only the scalar's ending is applied, to copies of the two fields it touches: the whole
        // reading is not cloned for each of the last piece's several asks.
        match self.scalar_of {
            Some(slot) => self.with_scalar(slot),
            None => (self.error, self.members),
        }
    }

    /// Whether the answer, with the far end's `status`, is a SUCCESS: a `2xx` status and no
    /// `/error` member (a `null` one is none).
    #[must_use]
    pub fn success(&self, status: Option<u32>) -> bool {
        status.is_some_and(|s| (200..300).contains(&s))
            && match self.scalar_of {
                Some(Slot::Error) => &self.scalar[..self.scalar_len] == b"null",
                _ => self.error != Some(true),
            }
    }

    /// Whether a completed provider measurement was explicitly refused.
    #[must_use]
    pub fn refused_count(&self) -> bool {
        self.settled()
            .1
            .iter()
            .any(|member| matches!(member, Member::Unreadable))
    }

    /// Whether the answer's dialect bills under the native-token rule: no floor ever stands in.
    #[must_use]
    pub fn native(&self) -> bool {
        self.usage().native
    }

    /// What the answer bills, read at the last piece: a non-success bills nothing; a success bills one `decision` (the plane's floor,
    /// [`Source::Floor`]), or the whole count its
    /// `/usage/units` reports (the hosted provider's count), its `/usage/input_tokens`
    /// and `/usage/output_tokens` where it reports them, and the request fee (`1` of
    /// [`tail::CLASS_REQUEST`]: a refused or failed unit owes none).
    pub fn counts(&self, status: Option<u32>) -> Result<Counts, UnreadableUsage> {
        if !self.success(status) {
            return Ok([None; 4]);
        }
        let (_, members) = self.settled();
        let usage = self.usage();
        if usage.native {
            // Google's total is judged with its tokens; OpenAI's total bills nothing and is not.
            let gemini = self.dialect == tail::DIALECT_GEMINI;
            for (index, value) in members.iter().enumerate().skip(usize::from(!gemini)) {
                if !matches!(value, Member::Integer(_)) {
                    return Err(UnreadableUsage(usage.counted[index].1));
                }
            }
            if gemini && !matches!(members[2], Member::Integer(0)) {
                return Err(UnreadableUsage(usage.counted[2].1));
            }
            if gemini && members[0] != members[1] {
                return Err(UnreadableUsage(usage.counted[0].1));
            }
            return Ok(integer_tokens(members, self.dialect));
        }
        if !self.root_object {
            return Err(UnreadableUsage(usage.counted[0].1));
        }
        let mut whole = [None; 3];
        for (i, (_, pointer)) in usage.counted.iter().enumerate() {
            whole[i] = match members[i] {
                Member::Absent if i == 0 && usage.required => return Err(UnreadableUsage(pointer)),
                Member::Absent => None,
                Member::Exact(n) => Some(n),
                Member::Unreadable | Member::Integer(_) => return Err(UnreadableUsage(pointer)),
            };
        }
        Ok(Self::billed(whole))
    }

    /// Readable sibling counts after [`Self::counts`] reports [`UnreadableUsage`].
    /// A present unreadable decision count is refused, never replaced by a floor.
    /// Only an absent count retains the plane's one-decision floor.
    #[must_use]
    pub fn floored(&self, status: Option<u32>) -> Counts {
        if !self.success(status) {
            return [None; 4];
        }
        let (_, members) = self.settled();
        if self.usage().native {
            return integer_tokens(members, self.dialect);
        }
        let mut whole = [None; 3];
        for (i, _) in self.usage().counted.iter().enumerate() {
            whole[i] = match members[i] {
                Member::Exact(n) => Some(n),
                Member::Absent | Member::Unreadable | Member::Integer(_) => None,
            };
        }
        let mut billed = Self::billed(whole);
        if matches!(members[0], Member::Unreadable) {
            billed[0] = None;
        }
        billed
    }

    /// What an answer the far end did not finish bills (its last piece flagged `PIECE_CUT`: its
    /// connection failed, or the send's deadline passed, after its head): only each count the far
    /// end reported whole before the cut and did not supersede by repeating its member or its
    /// usage parent, and nothing for a non-success.
    #[must_use]
    pub fn cut(&self, status: Option<u32>) -> Counts {
        if !self.success(status) {
            return [None; 4];
        }

        if self.usage().native {
            return integer_tokens(self.members, self.dialect);
        }
        let reported = |class: u32, member: Member| match member {
            Member::Exact(amount) => Some(reported(class, amount)),
            Member::Absent | Member::Unreadable | Member::Integer(_) => None,
        };
        [
            reported(tail::CLASS_DECISION_INDEX, self.members[0]),
            reported(tail::CLASS_INPUT_TOKENS_INDEX, self.members[1]),
            reported(tail::CLASS_OUTPUT_TOKENS_INDEX, self.members[2]),
            None,
        ]
    }

    /// The counts of a success whose whole counts are `whole` (decision, input and output tokens).
    fn billed(whole: [Option<Count>; 3]) -> Counts {
        let decisions = whole[0].map_or(
            Units {
                class: tail::CLASS_DECISION_INDEX,
                source: Source::Floor,
                amount: 1,
            },
            |n| reported(tail::CLASS_DECISION_INDEX, n),
        );
        [
            Some(decisions),
            whole[1].map(|n| reported(tail::CLASS_INPUT_TOKENS_INDEX, n)),
            whole[2].map(|n| reported(tail::CLASS_OUTPUT_TOKENS_INDEX, n)),
            Some(reported(tail::CLASS_FEE_INDEX, Count::ONE)),
        ]
    }
}

/// Factual native token counts: no decision floor or provider request fee. Google bills no output
/// tokens, so only its stated zero settles; OpenAI's output tokens settle as reported.
fn integer_tokens(members: [Member; 3], dialect: u32) -> Counts {
    let input = match members[1] {
        Member::Integer(amount) => Some(Units {
            class: tail::CLASS_INPUT_TOKENS_INDEX,
            source: Source::Reported,
            amount,
        }),
        _ => None,
    };
    let output = match members[2] {
        Member::Integer(amount) if amount == 0 || dialect != tail::DIALECT_GEMINI => Some(Units {
            class: tail::CLASS_OUTPUT_TOKENS_INDEX,
            source: Source::Reported,
            amount,
        }),
        _ => None,
    };
    [None, input, output, None]
}

/// Read a reported decimal exactly, refusing negative, inexact, or out-of-store-range counts.
#[must_use]
pub fn count(raw: &[u8]) -> Option<Count> {
    parse_micros(raw).map(Count)
}

/// A JSON number's exact value in micro-units: refused when negative, inexact below a micro-unit, or
/// past [`COUNT_MAX_MICROS`]. The lexeme is read digit by digit; nothing is converted through a float.
fn parse_micros(raw: &[u8]) -> Option<u64> {
    let text = core::str::from_utf8(raw).ok()?;
    if text.is_empty() || text.starts_with('-') || text.starts_with('+') {
        return None;
    }
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i32>().ok()?),
        None => (text, 0),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((whole, fraction)) if !fraction.is_empty() => (whole, fraction),
        Some(_) => return None,
        None => (mantissa, ""),
    };
    if whole.is_empty() || (whole.len() > 1 && whole.starts_with('0')) {
        return None;
    }
    if whole.len() + fraction.len() > MAX_MANTISSA_DIGITS {
        return None;
    }
    let mut value: u128 = 0;
    for b in whole.bytes().chain(fraction.bytes()) {
        if !b.is_ascii_digit() {
            return None;
        }
        value = value * 10 + u128::from(b - b'0');
    }
    if value == 0 {
        return Some(0);
    }
    let scale = exponent
        .checked_add(MICRO_UNIT_SCALE as i32)?
        .checked_sub(i32::try_from(fraction.len()).ok()?)?;
    let factor = 10u128.checked_pow(scale.unsigned_abs())?;
    let micros = if scale >= 0 {
        value.checked_mul(factor)?
    } else {
        if !value.is_multiple_of(factor) {
            return None;
        }
        value / factor
    };
    if micros <= COUNT_MAX_MICROS {
        u64::try_from(micros).ok()
    } else {
        None
    }
}

/// Preserve the whole-unit ABI for integral quantities; fractional ones declare micro-units.
pub(crate) fn reported(class: u32, count: Count) -> Units {
    let micros = count.micros();
    let (source, amount) = if micros.is_multiple_of(MICROS_PER_UNIT) {
        (Source::Reported, micros / MICROS_PER_UNIT)
    } else {
        (Source::ReportedMicros, micros)
    };
    Units {
        class,
        source,
        amount,
    }
}

#[cfg(test)]
mod count_tests {
    use super::*;

    fn micros(text: &str) -> Option<u64> {
        count(text.as_bytes()).map(Count::micros)
    }

    #[test]
    fn whole_and_fractional_counts_are_exact_micro_units() {
        assert_eq!(micros("42"), Some(42_000_000));
        assert_eq!(micros("0"), Some(0));
        assert_eq!(micros("1.5"), Some(1_500_000));
        assert_eq!(micros("0.000001"), Some(1));
        assert_eq!(micros("2.50"), Some(2_500_000));
        assert_eq!(micros("1e3"), Some(1_000_000_000));
        assert_eq!(micros("25e-1"), Some(2_500_000));
    }

    #[test]
    fn an_inexact_negative_or_oversized_count_is_not_a_count() {
        assert_eq!(micros("0.0000001"), None);
        assert_eq!(micros("-1"), None);
        assert_eq!(micros("+1"), None);
        assert_eq!(micros(""), None);
        assert_eq!(micros("abc"), None);
        assert_eq!(micros("9223372036854775808"), None);
        assert_eq!(micros("1e30"), None);
    }

    #[test]
    fn decimal_lexemes_follow_json_number_grammar() {
        for (text, expected) in [
            ("0.0", 0),
            ("0e+2", 0),
            ("1E+2", 100_000_000),
            ("1e-2", 10_000),
            ("10.25e+1", 102_500_000),
        ] {
            assert_eq!(micros(text), Some(expected), "{text}");
        }
        for text in [
            "00", "01", "00.5", "01e2", "1.", "0.", "1.e2", ".5", "1e", "1e+", "1e-", "1e++2",
            "1e+-2", "1e--2", "1e-+2", "1e2e3", "1.2.3", "-0",
        ] {
            assert_eq!(micros(text), None, "{text}");
        }
    }

    #[test]
    fn a_count_of_one_is_one_whole_unit() {
        assert_eq!(Count::ONE.micros(), 1_000_000);
    }
}
