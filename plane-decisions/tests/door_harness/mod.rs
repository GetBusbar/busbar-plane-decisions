// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE DOOR, DRIVEN OVER ITS OWN ABI as the kernel's plane driver drives it: `open`, `arrive`,
//! `on_piece`, `project`, `refusal` and `close`, each a frame of plain C data crossing the door's
//! table. This is the half the bench (`benches/door.rs`) drives too; the half only the tests drive
//! (the rest of the lifecycle, and `on_piece` answers kept whole) is `tests/door/checks.rs`.

use std::os::raw::c_void;

use busbar_contract::abi::hook::MessageView;
use busbar_contract::abi::mechanism::call::{
    AbiStr, Blob, Field, InHead, OutHead, Outcome, Span, BLOB_OCTETS,
};
use busbar_contract::abi::mechanism::lifecycle::{slot as life, OpenIn, OpenOut, OpsHead};
use busbar_contract::abi::mechanism::ticket::{HostCtx, HostTables, Ticket};
use busbar_contract::abi::plane::{
    slot, ArriveIn, ArriveOut, OnPieceIn, OnPieceOut, Ops, OutField, PlaneOpenIn, PlaneOpenOut,
    PlaneSnapshot, ProjectIn, ProjectOut, ProviderFacts, RecordWrite, RefusalIn, RefusalOut,
    UnitCount, FROM_CALLER, FROM_FAR_END, FROM_KERNEL, PIECE_HAS_STATUS, PIECE_LAST,
    REFUSAL_ARRIVE, REFUSAL_KERNEL, SPAN_ABSENT,
};
use busbar_plane_decisions::door;

pub fn z<T>() -> T {
    // SAFETY: every `in`/`out` here is plain C data; all-zero is a valid value of each.
    unsafe { std::mem::zeroed() }
}

pub(crate) fn str_of(s: &[u8]) -> AbiStr {
    // SAFETY: the test's own bytes, which outlive the call each `in` is built for.
    unsafe { AbiStr::from_raw_parts(s.as_ptr(), s.len()) }
}

pub(crate) fn octets(b: &[u8]) -> Blob {
    // SAFETY: the test's own bytes, which outlive the call each `in` is built for.
    unsafe { Blob::from_raw_parts(b.as_ptr(), b.len(), BLOB_OCTETS, 0) }
}

pub(crate) fn read(s: AbiStr) -> String {
    if s.is_absent() || s.is_empty() {
        return String::new();
    }
    // SAFETY: the door's memory, valid until the instance's next call.
    String::from_utf8_lossy(unsafe { s.bytes() }).into_owned()
}

pub(crate) fn head<T>(op: u32, ticket: Ticket) -> InHead {
    InHead {
        size: std::mem::size_of::<T>() as u32,
        op,
        ticket,
        ..z()
    }
}

pub(crate) fn out_head<T>() -> OutHead {
    OutHead {
        size: std::mem::size_of::<T>() as u32,
        ..z()
    }
}

pub(crate) fn ops() -> &'static Ops {
    // SAFETY: the door is a `'static` table whose ops are the plane kind's.
    unsafe { &*(*door()).ops().cast::<Ops>() }
}

pub(crate) fn lifecycle() -> &'static OpsHead {
    &ops().head
}

pub(crate) struct Tables(pub(crate) HostTables);
// SAFETY: the tables name no function and no memory.
unsafe impl Sync for Tables {}

pub(crate) static TABLES: Tables = Tables(HostTables {
    size: std::mem::size_of::<HostTables>() as u32,
    _reserved: 0,
    ctx: HostCtx::NONE,
    wake: None,
    conns: std::ptr::null(),
    io: std::ptr::null(),
    services: std::ptr::null(),
});

/// The claims a snapshot publishes, `(verb, target)`.
pub(crate) fn claims_of(snapshot: *const PlaneSnapshot) -> Vec<(String, String)> {
    if snapshot.is_null() {
        return Vec::new();
    }
    // SAFETY: the door's snapshot, valid until its generation retires.
    let s = unsafe { &*snapshot };
    if s.claims.is_null() {
        return Vec::new();
    }
    // SAFETY: as above, `claims_len` claims.
    unsafe { std::slice::from_raw_parts(s.claims, s.claims_len) }
        .iter()
        .map(|c| (read(c.verb), read(c.target)))
        .collect()
}

/// The ticket a unit's pieces are pushed on: one per unit.
pub fn ticket_of(unit: u64) -> Ticket {
    Ticket {
        slot: u32::try_from(unit).expect("a small unit"),
        generation: 1,
    }
}

/// One opened instance of the door.
pub struct Door {
    pub(crate) instance: *mut c_void,
    /// The first generation's claims.
    pub claims: Vec<(String, String)>,
}

/// Open the door over `settings` (the `decisions:` section, as written), the host stating provider
/// `typesafe`'s protocol `jev` as it states every provider the section references
/// (`busbar_contract::plane_calls::dialect_facts`).
pub fn open(settings: &str) -> Door {
    open_with(settings, &[("typesafe", "jev")])
}

/// Open the door over `settings`, the host stating each referenced provider's `(name, protocol)`.
pub fn open_with(settings: &str, providers: &[(&str, &str)]) -> Door {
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
    assert_eq!(
        ret.outcome(),
        Outcome::Ready,
        "the door opens over {settings}"
    );
    Door {
        instance: o.open.instance,
        claims: claims_of(o.snapshot),
    }
}

/// What `arrive` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrived {
    pub outcome: Outcome,
    /// The plane's own refusal code, `0` unless refused.
    pub refusal: u32,
    /// The status a refusal wears.
    pub status: u32,
    /// The refusal's words (`head.error`).
    pub text: String,
    /// The route class and the entry it names.
    pub route: u8,
    pub entry: String,
    /// Where the entry's name lives: the address of the copy the instance keeps for the answer.
    pub entry_at: usize,
    /// The expected units written (the admission estimate), `(class, source, amount)`.
    pub expected: Vec<(u32, u32, u64)>,
    /// The principal need the door answered.
    pub principal_need: u32,
    /// The dialect the arrival answered (`ArriveOut.dialect`).
    pub dialect: u32,
    /// Every diagnostic and log line the reply's envelope carried, as text.
    pub stated: Vec<String>,
}

/// What one `project` answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Projected {
    pub outcome: Option<Outcome>,
    /// The view's pool and dialect.
    pub pool: String,
    pub dialect: String,
    /// The view's turn count and characters.
    pub message_count: u64,
    pub total_chars: u64,
    /// The prompt's turns, `(role, text)`.
    pub turns: Vec<(String, String)>,
    /// The projected body; `None` when absent.
    pub body: Option<Vec<u8>>,
    /// The rewritten body the kernel keeps; `None` when no rewrite was applied.
    pub rewritten: Option<Vec<u8>>,
    /// Whether the answer is the plane's own FAULT over an unparseable body (the kernel's
    /// `project_fault_unparseable` judgement).
    pub fault_unparseable: bool,
    /// The log records the call's envelope carried (the plane's `tracing` lines), as text.
    pub logs: Vec<String>,
}

/// One piece as the kernel pushes it.
#[derive(Debug, Clone, Copy)]
pub struct Given<'a> {
    pub from: u32,
    pub flags: u32,
    pub status: u32,
    pub attempt: u32,
    pub bytes: &'a [u8],
    /// The dialect `arrive` answered, carried on every piece.
    pub dialect: u32,
}

impl<'a> Given<'a> {
    /// The ATTEMPT piece of attempt `n`.
    pub const fn attempt(n: u32) -> Self {
        Self {
            from: FROM_KERNEL,
            flags: 0,
            status: 0,
            attempt: n,
            bytes: b"",
            dialect: 0,
        }
    }

    /// The caller's whole body.
    pub const fn caller(bytes: &'a [u8]) -> Self {
        Self {
            from: FROM_CALLER,
            flags: PIECE_LAST,
            status: 0,
            attempt: 0,
            bytes,
            dialect: 0,
        }
    }

    /// The far end's whole answer, its status on it.
    pub const fn whole(status: u32, bytes: &'a [u8]) -> Self {
        Self {
            from: FROM_FAR_END,
            flags: PIECE_HAS_STATUS | PIECE_LAST,
            status,
            attempt: 0,
            bytes,
            dialect: 0,
        }
    }

    /// One piece of the far end's answer: the first carries `status`, the last says so.
    pub const fn far(first: Option<u32>, last: bool, bytes: &'a [u8]) -> Self {
        let mut flags = 0;
        let mut status = 0;
        if let Some(s) = first {
            flags |= PIECE_HAS_STATUS;
            status = s;
        }
        if last {
            flags |= PIECE_LAST;
        }
        Self {
            from: FROM_FAR_END,
            flags,
            status,
            attempt: 0,
            bytes,
            dialect: 0,
        }
    }
}

/// The host buffers one `on_piece` is lent, reused across calls so a measured call allocates only
/// what the door does.
pub struct Bufs {
    pub(crate) reply: Vec<u8>,
    pub(crate) fields: Vec<OutField>,
    pub(crate) arena: Vec<u8>,
    pub(crate) records: Vec<RecordWrite>,
    pub(crate) units: Vec<UnitCount>,
}

impl Bufs {
    pub fn new(reply_cap: usize) -> Self {
        Self {
            reply: vec![0; reply_cap],
            fields: vec![z(); 16],
            arena: vec![0; 1 << 14],
            records: vec![z(); 4],
            units: vec![z(); 8],
        }
    }
}

impl Door {
    /// `arrive` of `unit` on `POST /v1/systemone` with `body`.
    pub fn arrive(&self, unit: u64, body: &[u8]) -> Arrived {
        self.arrive_on(unit, "POST", "/v1/systemone", body, &[])
    }

    /// `arrive` of `unit` on `verb target` with `body` and the caller's `fields`.
    pub fn arrive_on(
        &self,
        unit: u64,
        verb: &str,
        target: &str,
        body: &[u8],
        fields: &[(&str, &str)],
    ) -> Arrived {
        let fields: Vec<Field> = fields
            .iter()
            .map(|(n, v)| Field {
                name: str_of(n.as_bytes()),
                value: str_of(v.as_bytes()),
            })
            .collect();
        let mut i: ArriveIn = z();
        i.head = head::<ArriveIn>(slot::ARRIVE, Ticket::NONE);
        i.unit = unit;
        i.target = str_of(target.as_bytes());
        i.method = str_of(verb.as_bytes());
        i.body = octets(body);
        (i.fields, i.fields_len) = (fields.as_ptr(), fields.len());
        let mut units = [z::<UnitCount>(); 4];
        (i.units_buf, i.units_cap) = (units.as_mut_ptr(), units.len());
        let mut o: ArriveOut = z();
        o.head = out_head::<ArriveOut>();
        let f = ops().arrive.expect("arrive");
        // SAFETY: the slot is the door's own, called with an in and an out of the types it declares.
        let ret = unsafe {
            f(
                self.instance,
                std::ptr::from_ref(&i).cast(),
                std::ptr::from_mut(&mut o).cast(),
            )
        };
        let envelope = &o.head.envelope;
        let stated = if envelope.diags.is_null() {
            Vec::new()
        } else {
            // SAFETY: the reply's envelope names `diags_len` entries the door's trampoline sealed,
            // live until the next call on this thread.
            let diags = unsafe { std::slice::from_raw_parts(envelope.diags, envelope.diags_len) };
            diags.iter().map(|d| read(d.text)).collect()
        };
        Arrived {
            stated,
            outcome: ret.outcome(),
            refusal: o.refusal,
            status: o.refusal_status,
            text: read(o.head.error),
            route: o.route,
            entry: read(o.pool),
            entry_at: o.pool.ptr as usize,
            expected: {
                let w = o.units_written as usize;
                assert!(
                    w <= units.len(),
                    "units_written ({w}) exceeds units buffer ({})",
                    units.len()
                );
                units[..w]
                    .iter()
                    .map(|u| (u.class, u.source, u.amount))
                    .collect()
            },
            principal_need: o.principal_need,
            dialect: o.dialect,
        }
    }

    /// `project` of `unit`'s request on `target` with `body`, and a request-stage hook's
    /// `rewrite` when one is given, over host buffers of the kernel's sizes.
    pub fn project(
        &self,
        unit: u64,
        target: &str,
        body: &[u8],
        rewrite: Option<&[u8]>,
    ) -> Projected {
        let mut arena = vec![0_u8; 1 << 16];
        let mut turns = [z::<MessageView>(); 64];
        let mut i: ProjectIn = z();
        i.head = head::<ProjectIn>(slot::PROJECT, Ticket::NONE);
        i.unit = unit;
        i.target = str_of(target.as_bytes());
        i.body = octets(body);
        if let Some(rewrite) = rewrite {
            i.rewrite = octets(rewrite);
        }
        (i.arena_buf, i.arena_cap) = (arena.as_mut_ptr(), arena.len());
        (i.messages_buf, i.messages_cap) = (turns.as_mut_ptr(), turns.len());
        let mut o: ProjectOut = z();
        o.head = out_head::<ProjectOut>();
        let f = ops().project.expect("project");
        // SAFETY: PROJECT takes ProjectIn/ProjectOut. The caller's body/rewrite and this
        // method's exclusive arena/turn buffers outlive the call and the copied reply below.
        let ret = unsafe {
            f(
                self.instance,
                std::ptr::from_ref(&i).cast(),
                std::ptr::from_mut(&mut o).cast(),
            )
        };
        let mut got = Projected {
            outcome: Some(ret.outcome()),
            fault_unparseable: busbar_contract::abi::plane::project_fault_unparseable(
                ret.outcome(),
                &o,
            ),
            ..Projected::default()
        };
        let envelope = &o.head.envelope;
        if !envelope.diags.is_null() {
            // SAFETY: the reply's envelope names `diags_len` entries the door's trampoline
            // sealed, live until the next call on this thread.
            let diags = unsafe { std::slice::from_raw_parts(envelope.diags, envelope.diags_len) };
            got.logs.extend(
                diags
                    .iter()
                    .filter(|d| d.id_idx == busbar_contract::abi::mechanism::call::DIAG_LOG)
                    .map(|d| read(d.text)),
            );
        }
        if ret.outcome() != Outcome::Ready {
            return got;
        }
        let span = |s: Span| {
            (s.offset != SPAN_ABSENT).then(|| {
                let from = s.offset as usize;
                arena[from..from + s.len as usize].to_vec()
            })
        };
        got.pool = read(o.view.pool);
        got.dialect = read(o.view.ingress_dialect);
        got.message_count = o.view.message_count;
        got.total_chars = o.view.total_chars;
        got.turns = turns[..o.prompt.messages_len]
            .iter()
            .map(|m| (read(m.role), read(m.text)))
            .collect();
        got.body = span(o.body);
        got.rewritten = span(o.rewritten);
        got
    }

    /// One crossing of `unit`'s piece that keeps nothing of the answer (so it allocates nothing
    /// of its own): the bytes emitted.
    pub fn piece_bytes(&self, unit: u64, given: Given<'_>, bufs: &mut Bufs) -> usize {
        let mut i: OnPieceIn = z();
        i.head = head::<OnPieceIn>(slot::ON_PIECE, ticket_of(unit));
        i.unit = unit;
        i.from = given.from;
        i.dialect = given.dialect;
        i.flags = given.flags;
        i.bytes = octets(given.bytes);
        i.status_code = given.status;
        i.attempt_no = given.attempt;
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
        assert!(ret.outcome() == Outcome::Ready && o.more == 0);
        usize::try_from(o.emitted).unwrap()
    }

    /// `refusal` of `unit` (`0`: none arrived) at `status` with the kernel's `text`; `arrived`
    pub fn refusal(&self, unit: u64, status: u32, text: &str, arrived: bool) -> (Outcome, Vec<u8>) {
        let (outcome, body, _) = self.refusal_stated(unit, status, text, arrived);
        (outcome, body)
    }

    /// [`Door::refusal`], and also everything else the refusal states: each rendered head field as
    /// `"<name>: <value>"` and the text of every diagnostic it carried.
    pub fn refusal_stated(
        &self,
        unit: u64,
        status: u32,
        text: &str,
        arrived: bool,
    ) -> (Outcome, Vec<u8>, Vec<String>) {
        self.refusal_waiting(unit, status, text, arrived, 0)
    }

    /// [`Door::refusal_stated`] with the kernel's wait (`retry_after_s`) handed beside the refusal.
    pub fn refusal_waiting(
        &self,
        unit: u64,
        status: u32,
        text: &str,
        arrived: bool,
        retry_after_s: u32,
    ) -> (Outcome, Vec<u8>, Vec<String>) {
        let (mut reply, mut arena) = (vec![0_u8; 4096], vec![0_u8; 1024]);
        let mut fields = [z::<OutField>(); 4];
        let mut i: RefusalIn = z();
        i.head = head::<RefusalIn>(slot::REFUSAL, Ticket::NONE);
        i.cause = if arrived {
            REFUSAL_ARRIVE
        } else {
            REFUSAL_KERNEL
        };
        i.status = status;
        i.text = str_of(text.as_bytes());
        i.unit = unit;
        i.retry_after_s = retry_after_s;
        (i.reply_buf, i.reply_cap) = (reply.as_mut_ptr(), reply.len());
        (i.fields_buf, i.fields_cap) = (fields.as_mut_ptr(), fields.len());
        (i.arena_buf, i.arena_cap) = (arena.as_mut_ptr(), arena.len());
        let mut o: RefusalOut = z();
        o.head = out_head::<RefusalOut>();
        let f = ops().refusal.expect("refusal");
        // SAFETY: the slot is the door's own, called with an in and an out of the types it declares.
        let ret = unsafe {
            f(
                self.instance,
                std::ptr::from_ref(&i).cast(),
                std::ptr::from_mut(&mut o).cast(),
            )
        };
        let n = usize::try_from(o.reply_written).unwrap();
        assert!(
            n <= reply.len(),
            "reply_written ({n}) exceeds reply buffer ({})",
            reply.len()
        );
        let at = |s: Span| {
            let from = s.offset as usize;
            String::from_utf8_lossy(&arena[from..from + s.len as usize]).into_owned()
        };
        let mut stated: Vec<String> = Vec::new();
        if ret.outcome() == Outcome::Ready {
            let written = o.fields_written as usize;
            assert!(
                written <= fields.len(),
                "fields_written ({written}) exceeds fields buffer ({})",
                fields.len()
            );
            stated.extend(
                fields[..written]
                    .iter()
                    .map(|f| format!("{}: {}", at(f.name), at(f.value))),
            );
        }
        let envelope = &o.head.envelope;
        if !envelope.diags.is_null() {
            // SAFETY: the reply's envelope names `diags_len` entries the door's trampoline sealed,
            // live until the next call on this thread.
            let diags = unsafe { std::slice::from_raw_parts(envelope.diags, envelope.diags_len) };
            stated.extend(diags.iter().map(|d| read(d.text)));
        }
        (ret.outcome(), reply[..n].to_vec(), stated)
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        let input = head::<InHead>(life::CLOSE, Ticket::NONE);
        let mut output = out_head::<OutHead>();
        let close = lifecycle().close.expect("the door closes");
        // SAFETY: this fixture uniquely owns the opened instance, every call is synchronous,
        // and the SDK drops its state and snapshots when CLOSE answers READY.
        let result = unsafe {
            close(
                self.instance,
                std::ptr::from_ref(&input).cast(),
                std::ptr::from_mut(&mut output).cast(),
            )
        };
        assert_eq!(result.outcome(), Outcome::Ready, "the door closes");
    }
}
