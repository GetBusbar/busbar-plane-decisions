// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The door's harness, the half only the tests drive: the lifecycle beyond `open` and `close`
//! (`validate`, a refused `open`, `refresh`, `retire`, `cancel`) and `on_piece` answers kept
//! whole. The half the bench drives too is `door_harness`.

use busbar_contract::abi::mechanism::call::{Blob, OutHead, Outcome, Span};
use busbar_contract::abi::mechanism::lifecycle::{
    slot as life, CancelIn, CancelOut, GenIn, OpenIn, OpenOut, RefreshIn, ValidateIn,
};
use busbar_contract::abi::mechanism::ticket::Ticket;
use busbar_contract::abi::plane::{
    slot, OnPieceIn, OnPieceOut, PlaneCancelIn, PlaneCancelOut, PlaneOpenIn, PlaneOpenOut,
    PlaneRefreshOut, ProviderFacts, RecordWrite, EMIT_DONE, EMIT_TO_FAR_END,
};

use crate::door_harness::{
    claims_of, head, lifecycle, octets, ops, out_head, read, str_of, ticket_of, z, Bufs, Door,
    Given, TABLES,
};

/// `(verb, target)` pairs, as [`claims_of`] reads a snapshot's claims.
pub fn claims(c: &[(&str, &str)]) -> Vec<(String, String)> {
    c.iter()
        .map(|(v, t)| ((*v).to_string(), (*t).to_string()))
        .collect()
}

/// An `open` over `settings` the door will not open: its outcome, whether it handed back an
/// instance, and its reason as the host reads it (the lent reason buffer up to `err_len` when that
/// holds any bytes, else `head.error`).
pub fn open_refused(settings: &str, providers: &[(&str, &str)]) -> (Outcome, bool, String) {
    let facts: Vec<ProviderFacts> = providers
        .iter()
        .map(|(name, protocol)| ProviderFacts {
            name: str_of(name.as_bytes()),
            protocol: str_of(protocol.as_bytes()),
            error_map: Blob::ABSENT,
        })
        .collect();
    let mut err = [0_u8; 1024];
    let mut i: PlaneOpenIn = z();
    i.open = OpenIn {
        head: head::<PlaneOpenIn>(life::OPEN, Ticket::NONE),
        host: &TABLES.0,
        settings: octets(settings.as_bytes()),
        generation: 1,
        err_buf: err.as_mut_ptr(),
        err_cap: err.len(),
        ..z()
    };
    (i.providers, i.providers_len) = (facts.as_ptr(), facts.len());
    let mut o: PlaneOpenOut = z();
    o.open = OpenOut {
        head: out_head::<PlaneOpenOut>(),
        ..z()
    };
    let f = lifecycle().open.expect("the door opens");
    // SAFETY: the slot is the door's own, called with an in and an out of the types it declares.
    let ret = unsafe {
        f(
            std::ptr::null_mut(),
            std::ptr::from_ref(&i).cast(),
            std::ptr::from_mut(&mut o).cast(),
        )
    };
    let len = o.open.err_len;
    assert!(len <= err.len(), "the reason fits the buffer the host lent");
    let reason = if len > 0 {
        String::from_utf8_lossy(&err[..len]).into_owned()
    } else {
        read(o.open.head.error)
    };
    (ret.outcome(), !o.open.instance.is_null(), reason)
}

/// `validate` of the dealt blob `{decisions: <settings>}`: the outcome and its words.
pub fn validate(settings: &str) -> (Outcome, String) {
    let dealt = format!("{{\"decisions\":{settings}}}");
    let mut err = [0_u8; 1024];
    let mut i: ValidateIn = z();
    i.head = head::<ValidateIn>(life::VALIDATE, Ticket::NONE);
    i.settings = octets(dealt.as_bytes());
    (i.err_buf, i.err_cap) = (err.as_mut_ptr(), err.len());
    let mut o: OutHead = out_head::<OutHead>();
    let f = lifecycle().validate.expect("validate");
    // SAFETY: the slot is the door's own, called with an in and an out of the types it declares.
    let ret = unsafe {
        f(
            std::ptr::null_mut(),
            std::ptr::from_ref(&i).cast(),
            std::ptr::from_mut(&mut o).cast(),
        )
    };
    (ret.outcome(), read(o.error))
}

/// What one `on_piece` answered, re-called while it said `more`.
#[derive(Debug, Clone, Default)]
pub struct Answered {
    pub outcome: Option<Outcome>,
    /// The plane's explicit terminal verdict.
    pub verdict: u32,
    /// Usage-reader fault reported only after output buffers settle.
    pub tap_fault: u8,
    /// The bytes emitted, over every re-call.
    pub bytes: Vec<u8>,
    /// The bytes were bound for the far end.
    pub far: bool,
    /// The answer said done.
    pub done: bool,
    /// The reply status.
    pub status: u32,
    /// The request line of an ATTEMPT, `"<verb> <target>"`.
    pub request: String,
    /// The head fields written, `(name, value)`.
    pub fields: Vec<(String, String)>,
    /// The units written, `(class, source, amount)`.
    pub units: Vec<(u32, u32, u64)>,
    /// Short-answer needs, when the answer was short.
    pub short: bool,
    /// The log records the calls' envelopes carried (the plane's `tracing` lines, captured by the
    /// door's trampoline), as text.
    pub logs: Vec<String>,
    /// The text of every diagnostic the calls' envelopes carried, whatever its id (the log lines
    /// above are the `DIAG_LOG` ones among them).
    pub diags: Vec<String>,
    /// The record writes, `"<key> <value>"` as text.
    pub records: Vec<String>,
}

impl Bufs {
    /// Change the unit buffer's capacity, as a host does for a short answer's re-call.
    pub fn set_units_cap(&mut self, units: usize) {
        self.units.resize(units, z());
    }
}

impl Door {
    /// `refresh` onto `generation` over `settings`: the new generation's claims.
    pub fn refresh(&self, settings: &str, generation: u64) -> Vec<(String, String)> {
        let (outcome, words, claims) = self.try_refresh(settings, generation);
        assert_eq!(outcome, Outcome::Ready, "the door refreshes: {words}");
        claims
    }

    /// `refresh` onto `generation` over `settings`: its outcome, its refusal's words and the new
    /// generation's claims (none unless it is ready).
    pub fn try_refresh(
        &self,
        settings: &str,
        generation: u64,
    ) -> (Outcome, String, Vec<(String, String)>) {
        let mut i: RefreshIn = z();
        i.head = head::<RefreshIn>(life::REFRESH, Ticket::NONE);
        i.generation = generation;
        i.settings = octets(settings.as_bytes());
        let mut o: PlaneRefreshOut = z();
        o.head = out_head::<PlaneRefreshOut>();
        let f = lifecycle().refresh.expect("refresh");
        // SAFETY: the slot is the door's own, called with an in and an out of the types it declares.
        let ret = unsafe {
            f(
                self.instance,
                std::ptr::from_ref(&i).cast(),
                std::ptr::from_mut(&mut o).cast(),
            )
        };
        if ret.outcome() != Outcome::Ready {
            return (ret.outcome(), read(o.head.error), Vec::new());
        }
        (ret.outcome(), String::new(), claims_of(o.snapshot))
    }

    /// `retire` of `generation`, as the host retires a generation it no longer serves (or one it
    /// refused after the plane's `refresh`).
    pub fn retire(&self, generation: u64) -> Outcome {
        let i = GenIn {
            head: head::<GenIn>(life::RETIRE, Ticket::NONE),
            generation,
        };
        let mut o: OutHead = out_head::<OutHead>();
        let f = lifecycle().retire.expect("retire");
        // SAFETY: this live fixture owns the instance; RETIRE takes exactly GenIn/OutHead,
        // and both stack frames remain valid for the synchronous crossing.
        unsafe {
            f(
                self.instance,
                std::ptr::from_ref(&i).cast(),
                std::ptr::from_mut(&mut o).cast(),
            )
        }
        .outcome()
    }

    /// One piece of `unit` on its ticket, re-called while the door says `more`.
    pub fn piece(&self, unit: u64, given: Given<'_>, bufs: &mut Bufs) -> Answered {
        let ticket = ticket_of(unit);
        let mut got = Answered::default();
        let mut first = true;
        let mut finished = false;
        for _ in 0..1024 {
            let mut i: OnPieceIn = z();
            i.head = head::<OnPieceIn>(slot::ON_PIECE, ticket);
            i.unit = unit;
            i.from = given.from;
            i.dialect = given.dialect;
            if first {
                i.flags = given.flags;
                i.bytes = octets(given.bytes);
                i.status_code = given.status;
                i.attempt_no = given.attempt;
            } else {
                i.bytes = octets(b"");
            }
            (i.reply_buf, i.reply_cap) = (bufs.reply.as_mut_ptr(), bufs.reply.len());
            (i.fields_buf, i.fields_cap) = (bufs.fields.as_mut_ptr(), bufs.fields.len());
            (i.arena_buf, i.arena_cap) = (bufs.arena.as_mut_ptr(), bufs.arena.len());
            (i.records_buf, i.records_cap) = (bufs.records.as_mut_ptr(), bufs.records.len());
            (i.units_buf, i.units_cap) = (bufs.units.as_mut_ptr(), bufs.units.len());
            let mut o: OnPieceOut = z();
            o.head = out_head::<OnPieceOut>();
            let f = ops().on_piece.expect("on_piece");
            // SAFETY: the slot is the door's own, called with an in and an out of the types it declares.
            let ret = unsafe {
                f(
                    self.instance,
                    std::ptr::from_ref(&i).cast(),
                    std::ptr::from_mut(&mut o).cast(),
                )
            };
            first = false;
            got.outcome = Some(ret.outcome());
            if o.verdict != 0 {
                got.verdict = o.verdict;
            }
            if o.tap_fault != 0 {
                got.tap_fault = o.tap_fault;
            }
            let envelope = &o.head.envelope;
            if !envelope.diags.is_null() {
                // SAFETY: the reply's envelope names `diags_len` entries the door's trampoline
                // sealed, live until the next call on this thread.
                let diags =
                    unsafe { std::slice::from_raw_parts(envelope.diags, envelope.diags_len) };
                got.logs.extend(
                    diags
                        .iter()
                        .filter(|d| d.id_idx == busbar_contract::abi::mechanism::call::DIAG_LOG)
                        .map(|d| read(d.text)),
                );
                got.diags.extend(diags.iter().map(|d| read(d.text)));
            }
            got.short |= o.units_needed != 0 || o.fields_needed != 0 || o.arena_needed != 0;
            if o.reply_status != 0 {
                got.status = o.reply_status;
            }
            let arena = &bufs.arena;
            let at = |s: Span| {
                let from = s.offset as usize;
                String::from_utf8_lossy(&arena[from..from + s.len as usize]).into_owned()
            };
            if ret.outcome() == Outcome::Ready {
                got.fields.extend(
                    bufs.fields[..o.fields_written as usize]
                        .iter()
                        .map(|f| (at(f.name), at(f.value))),
                );
                got.units.extend(
                    bufs.units[..o.units_written as usize]
                        .iter()
                        .map(|u| (u.class, u.source, u.amount)),
                );
                got.records.extend(
                    bufs.records[..o.records_written as usize]
                        .iter()
                        .map(|r| format!("{} {}", at(r.key), at(r.value))),
                );
                if o.verb.len != 0 {
                    got.request = format!("{} {}", at(o.verb), at(o.target));
                }
            }
            got.far |= o.flags & EMIT_TO_FAR_END != 0;
            got.done |= o.flags & EMIT_DONE != 0;
            got.bytes
                .extend_from_slice(&bufs.reply[..usize::try_from(o.emitted).unwrap()]);
            if ret.outcome() != Outcome::Ready || o.more == 0 {
                finished = true;
                break;
            }
        }
        assert!(
            finished,
            "the door still says more after 1024 re-calls: {got:?}"
        );
        got
    }

    /// One piece of `unit` re-called while the door says `more`, keeping nothing of the answer
    /// (so it allocates nothing of its own): the bytes emitted over every call.
    pub fn piece_owed(&self, unit: u64, given: Given<'_>, bufs: &mut Bufs) -> usize {
        self.piece_owed_with_flags(unit, given, bufs, 0)
    }

    /// Drain a caller debt without allocating a copy, proving every emitted piece goes upstream.
    pub fn piece_owed_to_far(&self, unit: u64, given: Given<'_>, bufs: &mut Bufs) -> usize {
        self.piece_owed_with_flags(unit, given, bufs, EMIT_TO_FAR_END)
    }

    fn piece_owed_with_flags(
        &self,
        unit: u64,
        given: Given<'_>,
        bufs: &mut Bufs,
        required_flags: u32,
    ) -> usize {
        let mut emitted = 0;
        let mut first = true;
        loop {
            let mut i: OnPieceIn = z();
            i.head = head::<OnPieceIn>(slot::ON_PIECE, ticket_of(unit));
            i.unit = unit;
            i.from = given.from;
            i.dialect = given.dialect;
            if first {
                i.flags = given.flags;
                i.bytes = octets(given.bytes);
                i.status_code = given.status;
                i.attempt_no = given.attempt;
            } else {
                i.bytes = octets(b"");
            }
            (i.reply_buf, i.reply_cap) = (bufs.reply.as_mut_ptr(), bufs.reply.len());
            (i.fields_buf, i.fields_cap) = (bufs.fields.as_mut_ptr(), bufs.fields.len());
            (i.arena_buf, i.arena_cap) = (bufs.arena.as_mut_ptr(), bufs.arena.len());
            (i.records_buf, i.records_cap) = (bufs.records.as_mut_ptr(), bufs.records.len());
            (i.units_buf, i.units_cap) = (bufs.units.as_mut_ptr(), bufs.units.len());
            let mut o: OnPieceOut = z();
            o.head = out_head::<OnPieceOut>();
            let f = ops().on_piece.expect("on_piece");
            // SAFETY: the slot is the door's own, called with an in and an out of the types it declares.
            let ret = unsafe {
                f(
                    self.instance,
                    std::ptr::from_ref(&i).cast(),
                    std::ptr::from_mut(&mut o).cast(),
                )
            };
            assert!(ret.outcome() == Outcome::Ready);
            assert_eq!(o.flags & required_flags, required_flags);
            emitted += usize::try_from(o.emitted).unwrap();
            first = false;
            if o.more == 0 {
                return emitted;
            }
        }
    }

    /// `cancel` of `unit` as the host cancels a unit it minted (`PlaneCancelIn::unit`), on no unit
    /// ticket: the outcome and the disposition.
    pub fn cancel_unit(&self, unit: u64) -> (Outcome, u32) {
        self.cancel_as(Ticket::NONE, unit)
    }

    /// `cancel` of the op on `ticket`: the outcome and the disposition.
    pub fn cancel(&self, ticket: Ticket) -> (Outcome, u32) {
        self.cancel_as(ticket, 0)
    }

    /// `cancel` on `ticket` naming `unit` (`0`: none).
    fn cancel_as(&self, ticket: Ticket, unit: u64) -> (Outcome, u32) {
        let mut records = [z::<RecordWrite>(); 4];
        let mut arena = [0_u8; 256];
        let mut i: PlaneCancelIn = z();
        i.cancel = CancelIn {
            head: head::<PlaneCancelIn>(life::CANCEL, ticket),
            ticket,
        };
        (i.records_buf, i.records_cap) = (records.as_mut_ptr(), records.len());
        (i.arena_buf, i.arena_cap) = (arena.as_mut_ptr(), arena.len());
        i.unit = unit;
        let mut o: PlaneCancelOut = z();
        o.cancel = CancelOut {
            head: out_head::<PlaneCancelOut>(),
            ..z()
        };
        let f = lifecycle().cancel.expect("cancel");
        // SAFETY: the slot is the door's own, called with an in and an out of the types it declares.
        let ret = unsafe {
            f(
                self.instance,
                std::ptr::from_ref(&i).cast(),
                std::ptr::from_mut(&mut o).cast(),
            )
        };
        (ret.outcome(), o.cancel.disposition)
    }
}
