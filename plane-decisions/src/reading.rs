// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The far end's answer, read as it is relayed: what it bills (the decision count, the tokens it
//! reports, the request fee) and whether it is a success. One streaming pass over the pieces, in any
//! split, keeping nothing of the document ([`FarEndReading`]).

use crate::driven::tail;
use crate::ir::usage::Usage;

/// A non-negative decimal count, held exactly as micro-units (millionths of a unit).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Count(u64);

impl Count {
    /// One whole unit.
    pub const ONE: Count = Count(1_000_000);

    /// The count in micro-units.
    const fn micros(self) -> u64 {
        self.0
    }
}

/// The largest count held: it must fit a signed 64-bit store column in micro-units.
const COUNT_MAX_MICROS: u128 = i64::MAX as u128;

/// Where a count the plane reports comes from: the far end's own counts are kept apart from a count
/// it did not state. Only the far end's counts bill: an absent row is never billed, the plane states
/// LEDGER_UNREAD for it instead (INTERFACE-MOVE rows 11 and 20, d2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The far end's answer states it (`UNITS_REPORTED`); the request fee is reported so too, as
    /// the contract reports a fee unit incurred (0 or 1 on its class).
    Reported,
    /// The far end reports a fractional count; `amount` carries exact micro-units.
    ReportedMicros,
    /// A success whose answer states no decision count where its far end declares one (or states
    /// no usage at all): it carries no amount (its `amount` is 0 and nothing reads it), is stated
    /// as LEDGER_UNREAD on the wire and is never billed. A far end that declares none
    /// (`Usage::tokens_suffice`) and states its tokens whole has no such row.
    Absent,
}

/// One unit count, as the plane reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Units {
    /// Index into [`tail::BILLABLE_CLASSES`].
    pub class: u32,
    /// Where the count comes from.
    pub source: Source,
    /// The cumulative count: whole units except for [`Source::ReportedMicros`]; 0 (none) for
    /// [`Source::Absent`].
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
    /// A provider's exact integer count whose micro-unit total fits the ledger column.
    Integer(u64),
    /// Present, and not a representable count.
    Unreadable,
}

/// What a member of the answer is to the reading: `/error`, the dialect's usage parent (`/usage`
/// for `jev`, `/execution` for `nanojev`), one of the three usage
/// counts (by its index in its dialect's [`Usage::counted`]), or none of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Other,
    Error,
    Usage,
    Count(usize),
}

/// The next part of an object member at the current depth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Field {
    #[default]
    Other,
    Key,
    Colon(Slot),
    Value(Slot),
    AfterCount(usize),
}

/// The longest member name compared ("output_tokens"), with room.
const KEY_CAP: usize = 24;
/// What a member name's escape that names no ASCII character decodes to in the name read: a byte
/// no UTF-8 text holds, so no name compared matches it.
const NOT_ASCII: u8 = 0xFF;
/// Bounded decimal spelling, including fractions and exponent notation: a count spelled in fewer
/// bytes is read; one that fills the buffer (32 bytes or more, kept truncated) is unreadable.
const SCALAR_CAP: usize = 32;

/// Reads the provider body incrementally before it is relayed or buffered for translation.
///
/// This scanner tracks the JSON structure, the error indicator and each dialect's billing
/// counters in fixed space. Body pieces may split the document anywhere.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FarEndReading {
    /// The nesting depth: `1` inside the top-level value.
    depth: u32,
    /// Whether the container at depth 2 is the usage object.
    usage_object: bool,
    field: Field,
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
    /// The scalar being read for `scalar_of` (cut at [`SCALAR_CAP`]: a longer one is no count).
    scalar: [u8; SCALAR_CAP],
    scalar_len: usize,
    scalar_of: Option<Slot>,
    /// `/error`: absent (`None`), `null` (`Some(false)`), or there (`Some(true)`).
    pub(crate) error: Option<bool>,
    /// The counts, in the dialect's [`Usage::counted`] order.
    pub(crate) members: [Member; 3],
    /// The dialect the answer is in: its [`Usage`] is read through the registry
    /// ([`crate::dialect::usage`]).
    dialect: u32,
    /// The answer's first significant byte was read, and it opened an object: an answer whose
    /// top-level value is no object states no usage a reading can find.
    rooted: bool,
    /// Bytes consumed from the optional UTF-8 BOM at the start of the stream.
    bom_bytes: u8,
    root_object: bool,
}

impl FarEndReading {
    /// A reading of an answer in `dialect` ([`crate::dialect::DIALECTS`]' index), nothing received.
    #[must_use]
    pub fn for_dialect(dialect: u32) -> Self {
        Self {
            dialect,
            ..Self::default()
        }
    }

    /// The dialect's [`Usage`].
    fn usage(&self) -> &'static Usage {
        crate::dialect::usage(self.dialect)
    }

    /// Read one provider body piece as far as the reading
    /// depends on: inside a string that is no member name read, only its closing quote or an
    /// escape changes the reading, so the scan jumps to the next of either (an answer is mostly
    /// such string bytes); and the scan stops when the root cannot contain any further tracked fields.
    pub fn piece(&mut self, bytes: &[u8]) {
        let mut i = 0;
        while i < bytes.len() {
            if self.rooted && (!self.root_object || self.depth == 0) {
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

    /// Whether the container the reading is in is an object it reads member names of.
    fn in_object(&self) -> bool {
        (self.depth == 1 && self.root_object) || (self.depth == 2 && self.usage_object)
    }

    /// A value starts: `scalar` = it is a bare scalar (a number, `true`, `false`, `null`).
    fn value(&mut self, slot: Slot, scalar: Option<u8>) {
        match (slot, scalar) {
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
        (self.error, self.members) = self.settled();
        self.scalar_of = None;
    }

    /// `/error` and the counts as they stand once the scalar being read for `slot` ends.
    fn with_scalar(&self, slot: Slot) -> (Option<bool>, [Member; 3]) {
        let (mut error, mut members) = (self.error, self.members);
        let raw = &self.scalar[..self.scalar_len];
        match slot {
            Slot::Error => error = Some(raw != b"null"),
            Slot::Count(i) => {
                members[i] = if self.usage().native {
                    // A count whose micro-unit total overflows the ledger column is refused here,
                    // so it is audited by pointer like any other unreadable count.
                    crate::ir::decision::token(raw)
                        .filter(|n| {
                            u128::from(*n) * u128::from(Count::ONE.micros()) <= COUNT_MAX_MICROS
                        })
                        .map_or(Member::Unreadable, Member::Integer)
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
        match named {
            Slot::Usage => self.members = [Member::Absent; 3],
            Slot::Count(i) => self.members[i] = Member::Absent,
            _ => {}
        }
        self.field = Field::Colon(named);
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
                b'"' | b'\\' | b'/' => self.key_byte(b),
                _ => self.key_byte(NOT_ASCII),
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
        if self.rooted && (!self.root_object || self.depth == 0) {
            return;
        }
        const BOM: &[u8; 3] = b"\xEF\xBB\xBF";
        if self.bom_bytes < 3 {
            if b == BOM[usize::from(self.bom_bytes)] {
                self.bom_bytes += 1;
                return;
            }
            let partial = self.bom_bytes != 0;
            self.bom_bytes = 3;
            if partial {
                self.rooted = true;
                return;
            }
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
        if let Some(slot) = self.scalar_of {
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
            if let Slot::Count(i) = slot {
                self.field = Field::AfterCount(i);
            }
        }

        if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
            return;
        }
        if !self.rooted {
            self.rooted = true;
            self.root_object = b == b'{';
        }

        // A field's slot is available only for its first value after a single colon.
        let field = core::mem::take(&mut self.field);
        let slot = match (field, b) {
            (Field::AfterCount(i), byte) if !matches!(byte, b',' | b'}') => {
                // A stopped scalar may bill on a cut after whitespace. Once more
                // input arrives, only a comma or the object end can follow it.
                self.members[i] = Member::Unreadable;
                Slot::Other
            }
            (Field::Colon(slot), b':') => {
                self.field = Field::Value(slot);
                return;
            }
            (Field::Value(slot), b) if !matches!(b, b':' | b',' | b'}' | b']') => slot,
            (Field::Colon(Slot::Count(i)) | Field::Value(Slot::Count(i)), _) => {
                self.members[i] = Member::Unreadable;
                Slot::Other
            }
            _ => Slot::Other,
        };

        match b {
            b'"' => {
                self.in_str = true;
                self.escaped = false;
                self.str_key = field == Field::Key;
                if self.str_key {
                    self.key_len = 0;
                } else {
                    self.value(slot, None);
                }
            }
            b'{' | b'[' => {
                self.value(slot, None);
                self.depth = self.depth.saturating_add(1);
                if self.depth == 2 {
                    self.usage_object = b == b'{' && slot == Slot::Usage;
                }
                if self.in_object() {
                    self.field = Field::Key;
                }
            }
            b'}' | b']' => {
                self.depth = self.depth.saturating_sub(1);
            }
            b',' if self.in_object() => self.field = Field::Key,
            b',' | b':' => {}
            _ => self.value(slot, Some(b)),
        }
    }

    /// The reading as the answer stands: a scalar the answer ended in is read as it is.
    pub(crate) fn settled(&self) -> (Option<bool>, [Member; 3]) {
        // Only the scalar's ending is applied, to copies of the two fields it touches: the whole
        // reading is not cloned for each of the last piece's several asks.
        match self.scalar_of {
            Some(slot) => self.with_scalar(slot),
            None => {
                let mut members = self.members;
                // A completed body cannot supply the missing value after a recognized key.
                if let Field::Colon(Slot::Count(i)) | Field::Value(Slot::Count(i)) = self.field {
                    members[i] = Member::Unreadable;
                }
                (self.error, members)
            }
        }
    }

    /// Whether the answer, with the far end's `status`, is a SUCCESS: a `2xx` status and no
    /// `/error` member (a `null` one is none).
    #[must_use]
    pub fn success(&self, status: Option<u32>) -> bool {
        status.is_some_and(|s| (200..300).contains(&s)) && self.settled().0 != Some(true)
    }

    /// Whether a completed provider measurement was explicitly refused.
    #[must_use]
    pub fn refused_count(&self) -> bool {
        self.refused_pointer(&self.settled().1).is_some()
    }

    /// Every refused measurement, each audited on its own ([`Self::refused_pointer`] finds the
    /// first); `cut` reads the members as the cut left them.
    #[must_use]
    pub fn refused_pointers(&self, cut: bool) -> [Option<&'static str>; 3] {
        let members = if cut { self.members } else { self.settled().1 };
        let mut refused = [None; 3];
        for (at, pointer) in self.refusals(&members) {
            refused[at] = Some(pointer);
        }
        refused
    }

    fn refused_pointer(&self, members: &[Member; 3]) -> Option<&'static str> {
        self.refusals(members).next().map(|(_, pointer)| pointer)
    }

    // Keep the first diagnostic in its original order: unreadable members, then nonzero
    // output, then a mismatched total. Each inconsistency is independent of the others.
    fn refusals<'a>(
        &self,
        members: &'a [Member; 3],
    ) -> impl Iterator<Item = (usize, &'static str)> + 'a {
        let usage = self.usage();
        let first = usize::from(usage.native && !usage.input_only);
        let bad_output = usage.input_only && matches!(members[2], Member::Integer(n) if n != 0);
        let bad_total = usage.input_only
            && matches!(members, [Member::Integer(total), Member::Integer(input), _] if total != input);
        members
            .iter()
            .take(usage.counted.len())
            .enumerate()
            .skip(first)
            .filter_map(|(at, member)| matches!(member, Member::Unreadable).then_some(at))
            .chain(bad_output.then_some(2))
            .chain(bad_total.then_some(0))
            .map(move |at| (at, usage.counted[at].1))
    }

    /// Whether the answer's dialect bills under the native-token rule: no floor ever stands in.
    #[must_use]
    pub fn native(&self) -> bool {
        self.usage().native
    }

    /// What the completed answer bills. Upstream failures bill nothing. Legacy successes bill a
    /// reported decision count, one [`tail::CLASS_REQUEST`] fee unit, and any reported tokens. An
    /// absent decision count is an [`Source::Absent`] row (never billed, stated unread) unless the
    /// far end declares none and the answer states every token count (`Usage::tokens_suffice`):
    /// that is its declared capability, and it states no decision row. Native-token successes bill
    /// only reported tokens.
    pub fn counts(&self, status: Option<u32>) -> Result<Counts, UnreadableUsage> {
        if !self.success(status) {
            return Ok([None; 4]);
        }
        let (_, members) = self.settled();
        let usage = self.usage();
        // A refusal audit must identify a measurement actually supplied by the
        // provider, even when an earlier required sibling is missing.
        if let Some(pointer) = self.refused_pointer(&members) {
            return Err(UnreadableUsage(pointer));
        }
        if usage.native {
            // A total is judged with its tokens where the far end bills input tokens alone; else
            // it bills nothing and is not.
            let input_only = usage.input_only;
            for (index, value) in members.iter().enumerate().skip(usize::from(!input_only)) {
                if !matches!(value, Member::Integer(_)) {
                    return Err(UnreadableUsage(usage.counted[index].1));
                }
            }
            return Ok(integer_tokens(members, usage));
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
        // A far end that declares no decision count states its usage whole in its tokens.
        let declared_whole = usage.tokens_suffice && whole[1].is_some() && whole[2].is_some();
        Ok(Self::billed(whole, !declared_whole))
    }

    /// Readable sibling counts after [`Self::counts`] reports [`UnreadableUsage`].
    /// A present unreadable decision count is refused, never replaced by a floor.
    /// Only an absent count is marked [`Source::Absent`], which the plane states as LEDGER_UNREAD and never bills.
    #[must_use]
    pub fn floored(&self, status: Option<u32>) -> Counts {
        if !self.success(status) {
            return [None; 4];
        }
        let (_, members) = self.settled();
        let usage = self.usage();
        if usage.native {
            return integer_tokens(members, usage);
        }
        let mut whole = [None; 3];
        for (i, _) in usage.counted.iter().enumerate() {
            whole[i] = match members[i] {
                Member::Exact(n) => Some(n),
                Member::Absent | Member::Unreadable | Member::Integer(_) => None,
            };
        }
        let mut billed = Self::billed(whole, true);
        if matches!(members[0], Member::Unreadable) {
            billed[0] = None;
        }
        billed
    }

    fn cut_success(&self, status: Option<u32>) -> bool {
        // An unfinished spelling of null leaves any earlier error in effect.
        let error = match self.scalar_of {
            Some(Slot::Error) => match &self.scalar[..self.scalar_len] {
                b"n" | b"nu" | b"nul" => self.error,
                raw => Some(raw != b"null"),
            },
            _ => self.error,
        };
        status.is_some_and(|s| (200..300).contains(&s)) && error != Some(true)
    }

    /// Report only a measurement already known to be refused before transport stopped.
    pub fn cut_refused(&self, status: Option<u32>) -> Option<&'static str> {
        self.cut_success(status)
            .then(|| self.refused_pointer(&self.members))
            .flatten()
    }

    /// Whether a cut answer hid a count it bills (INTERFACE-MOVE d1): a cut success whose billed count
    /// was not read whole (legacy: the decision count not exact, or a token member whose name was read
    /// and whose value was not finished at the cut (c1); native: a billed token member not an
    /// integer: the input tokens, and the output tokens unless the far end bills input tokens alone).
    /// A cut non-success bills nothing and hides nothing.
    #[must_use]
    pub fn cut_hid(&self, status: Option<u32>) -> bool {
        if !self.cut_success(status) {
            return false;
        }
        let usage = self.usage();
        if usage.native {
            let billed = if usage.input_only {
                &self.members[1..2]
            } else {
                &self.members[1..3]
            };
            return billed.iter().any(|m| !matches!(m, Member::Integer(_)));
        }
        // c1: a token member begun and not finished is hidden too: its scalar in progress at the cut,
        // or its name read and its value not yet started.
        let token_begun = matches!(self.scalar_of, Some(Slot::Count(1 | 2)))
            || matches!(
                self.field,
                Field::Colon(Slot::Count(1 | 2)) | Field::Value(Slot::Count(1 | 2))
            );
        token_begun || !matches!(self.members[0], Member::Exact(_))
    }

    /// What an answer the far end did not finish bills (its last piece flagged `PIECE_CUT`: its
    /// connection failed, or the send's deadline passed, after its head): only each count the far
    /// end reported whole before the cut and did not supersede by repeating its member or its
    /// usage parent, and nothing for a non-success.
    #[must_use]
    pub fn cut(&self, status: Option<u32>) -> Counts {
        if !self.cut_success(status) {
            return [None; 4];
        }
        if self.usage().native {
            return integer_tokens(self.members, self.usage());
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
    /// An absent decision count is an [`Source::Absent`] row where `absent_is_gap`, else no row.
    fn billed(whole: [Option<Count>; 3], absent_is_gap: bool) -> Counts {
        let decisions = match whole[0] {
            Some(n) => Some(reported(tail::CLASS_DECISION_INDEX, n)),
            None => absent_is_gap.then_some(Units {
                class: tail::CLASS_DECISION_INDEX,
                source: Source::Absent,
                amount: 0,
            }),
        };
        [
            decisions,
            whole[1].map(|n| reported(tail::CLASS_INPUT_TOKENS_INDEX, n)),
            whole[2].map(|n| reported(tail::CLASS_OUTPUT_TOKENS_INDEX, n)),
            Some(reported(tail::CLASS_FEE_INDEX, Count::ONE)),
        ]
    }
}

/// Factual native token counts: no decision floor or provider request fee. A far end that bills
/// input tokens alone ([`Usage::input_only`]) bills no output tokens, so only its stated zero
/// settles; any other far end's output tokens settle as reported.
fn integer_tokens(members: [Member; 3], usage: &Usage) -> Counts {
    let input = match members[1] {
        Member::Integer(amount) => Some(Units {
            class: tail::CLASS_INPUT_TOKENS_INDEX,
            source: Source::Reported,
            amount,
        }),
        _ => None,
    };
    let output = match members[2] {
        Member::Integer(amount) if amount == 0 || !usage.input_only => Some(Units {
            class: tail::CLASS_OUTPUT_TOKENS_INDEX,
            source: Source::Reported,
            amount,
        }),
        _ => None,
    };
    [None, input, output, None]
}

/// Read a reported JSON number exactly, refusing negative, inexact, or out-of-store-range counts.
#[must_use]
pub fn count(raw: &[u8]) -> Option<Count> {
    parse_micros(raw).map(Count)
}

/// A JSON number's exact value in micro-units: refused when negative, inexact below a micro-unit, or
/// past [`COUNT_MAX_MICROS`]. The lexeme is read digit by digit; nothing is converted through a float.
fn parse_micros(raw: &[u8]) -> Option<u64> {
    let text = core::str::from_utf8(raw).ok()?;
    let (negative, magnitude) = match text.strip_prefix('-') {
        Some(magnitude) => (true, magnitude),
        None => (false, text),
    };
    let (mantissa, exponent) = match magnitude.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => {
            let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (mantissa, Some(exponent))
        }
        None => (magnitude, None),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (mantissa, ""),
    };
    if whole.is_empty()
        || (whole.len() > 1 && whole.starts_with('0'))
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let digits = whole.trim_start_matches('0').len() + fraction.len();
    if digits > 38 {
        return None;
    }
    let mut value: u128 = 0;
    for b in whole.bytes().chain(fraction.bytes()) {
        value = value * 10 + u128::from(b - b'0');
    }
    if value == 0 {
        return Some(0);
    }
    if negative {
        return None;
    }
    let exponent = match exponent {
        Some(exponent) => exponent.parse::<i32>().ok()?,
        None => 0,
    };
    let scale = exponent
        .checked_add(6)?
        .checked_sub(i32::try_from(fraction.len()).ok()?)?;
    let micros = scale_micros(value, scale)?;
    if micros <= COUNT_MAX_MICROS {
        u64::try_from(micros).ok()
    } else {
        None
    }
}

/// Apply a decimal scale, requiring an exact integer result.
fn scale_micros(value: u128, scale: i32) -> Option<u128> {
    if scale >= 0 {
        value.checked_mul(10u128.checked_pow(u32::try_from(scale).ok()?)?)
    } else {
        let divisor = 10u128.checked_pow(scale.unsigned_abs())?;
        if !value.is_multiple_of(divisor) {
            return None;
        }
        Some(value / divisor)
    }
}

/// Preserve the whole-unit ABI for integral quantities; fractional ones declare micro-units.
pub(crate) fn reported(class: u32, count: Count) -> Units {
    let micros = count.micros();
    let (source, amount) = if micros.is_multiple_of(1_000_000) {
        (Source::Reported, micros / 1_000_000)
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
        assert_eq!(micros("1E+01"), Some(10_000_000));
        assert_eq!(micros("0.0"), Some(0));
        assert_eq!(micros("9223372036854.775807"), Some(i64::MAX as u64));
    }

    #[test]
    fn the_smallest_signed_scale_exceeds_the_divisor_range() {
        assert_eq!(scale_micros(1, i32::MIN), None);
    }

    #[test]
    fn count_requires_valid_json_decimal_spelling() {
        assert_eq!(micros("01"), None);
        assert_eq!(micros("1."), None);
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
            "1e+-2", "1e--2", "1e-+2", "1e2e3", "1.2.3",
        ] {
            assert_eq!(micros(text), None, "{text}");
        }
    }

    #[test]
    fn a_count_of_one_is_one_whole_unit() {
        assert_eq!(Count::ONE.micros(), 1_000_000);
    }
}
