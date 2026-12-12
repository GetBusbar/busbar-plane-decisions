// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Deterministic wire-golden transcript recorder driving a linked plane plugin through its FFI entry points.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

use busbar_plugin_sdk::ffi::header::OPEN_DRY_RUN;
use busbar_plugin_sdk::ffi::host::{Instance, OpenAnswer, OutLease, Session};
use busbar_plugin_sdk::ffi::image::Admitted;
use busbar_plugin_sdk::ffi::LinkedPlugin;
use busbar_plugin_sdk::host::{Ctx, Host, HostFns};
use busbar_plugin_sdk::host_side::host_vt::{
    host, CryptoOut, HostCrypto, Req as CryptoReq, StreamDigest,
};
use busbar_plugin_sdk::plane::{self as wire, PlaneReq, RefusalRec, Target};
use busbar_plugin_sdk::records::{tag, Reply, U32Rec, Writer};
use busbar_plugin_sdk::types::{Bytes, Pair, Slice, Status, Str};

const WALL_NS: u64 = 1_767_225_600_000_000_000;
const MONO_NS: u64 = 1_000_000_000_000;

fn lane(seed: u64, parts: &[&[u8]], lane: usize) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64 ^ seed ^ lane as u64;
    for byte in parts.iter().copied().flatten() {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn mix(seed: u64, parts: &[&[u8]], len: usize) -> Vec<u8> {
    let mut out = vec![0_u8; len];
    for (n, chunk) in out.chunks_mut(8).enumerate() {
        chunk.copy_from_slice(&lane(seed, parts, n).to_le_bytes()[..chunk.len()]);
    }
    out
}

fn out_len(n: u32) -> usize {
    use busbar_plugin_sdk::host::alg;
    match n {
        alg::SHA1 | alg::HMAC_SHA1 => 20,
        alg::MD5 => 16,
        alg::SHA384 | alg::HMAC_SHA384 => 48,
        alg::SHA512 | alg::HMAC_SHA512 => 64,
        _ => 32,
    }
}

struct GoldenCrypto;

struct GoldenStream {
    alg: u32,
    bytes: Vec<u8>,
}

impl StreamDigest for GoldenStream {
    fn update(&mut self, data: &[u8]) {
        self.bytes.extend_from_slice(data);
    }
    fn finish(self: Box<Self>) -> CryptoOut {
        let out = mix(u64::from(self.alg), &[&self.bytes], out_len(self.alg));
        CryptoOut::written(out.len(), |dst| {
            dst.copy_from_slice(&out);
            Ok(())
        })
    }
}

impl HostCrypto for GoldenCrypto {
    fn crypto(r: &CryptoReq<'_>) -> CryptoOut {
        let out = mix(
            u64::from(r.alg),
            &[r.key, r.data, r.aux, r.aad],
            out_len(r.alg),
        );
        CryptoOut::written(out.len(), |dst| {
            dst.copy_from_slice(&out);
            Ok(())
        })
    }
    fn random(out: &mut [u8]) -> Result<(), u32> {
        static CALLS: AtomicU64 = AtomicU64::new(1);
        let call = CALLS.fetch_add(1, Relaxed);
        out.copy_from_slice(&mix(0x5eed, &[&call.to_le_bytes()], out.len()));
        Ok(())
    }
    fn hmac_sha256_parts(key: &[u8], parts: &[&[u8]]) -> Result<[u8; 32], u32> {
        let joined = parts.concat();
        let mut out = [0_u8; 32];
        out.copy_from_slice(&mix(0x4d4143, &[key, &joined], 32));
        Ok(out)
    }
    fn digest_stream(alg: u32) -> Result<Box<dyn StreamDigest>, u32> {
        Ok(Box::new(GoldenStream {
            alg,
            bytes: Vec::new(),
        }))
    }
}

extern "C" fn fixed_now(_: Ctx<'_>) -> u64 {
    WALL_NS
}

extern "C" fn fixed_mono(_: Ctx<'_>) -> u64 {
    MONO_NS
}

const BASE: Host = host::<GoldenCrypto>();
static HOST: Host = Host::new(
    0,
    HostFns {
        now: Some(fixed_now),
        mono: Some(fixed_mono),
        ..*BASE.fns()
    },
);

const MAX_OUT: usize = 16 << 20;

fn cross(log: &mut String, label: &str, f: impl FnOnce(&mut OutLease) -> Status) -> bool {
    let mut lease = OutLease::new(vec![0; MAX_OUT], MAX_OUT).expect("an out lease");
    let status = f(&mut lease);
    let _ = write!(log, "{label} {} ", status.0);
    let mut finish_closed = false;
    lease.with_answer(|bytes| {
        finish_closed = answer_has_tag(bytes, wire::tag::FINISH_CLOSED);
        for b in &recorded(label, bytes) {
            let _ = write!(log, "{b:02x}");
        }
    });
    log.push('\n');
    finish_closed
}

fn answer_has_tag(bytes: &[u8], target: u16) -> bool {
    let mut at = 0;
    while let Some((rec_tag, len)) = record_head(bytes, at) {
        if rec_tag == target {
            return true;
        }
        at = at + 8 + len.next_multiple_of(8);
    }
    false
}

// Zero out the per-run heap pointer inside `open` INSTANCE records so transcripts stay deterministic.
fn recorded(label: &str, answer: &[u8]) -> Vec<u8> {
    let mut bytes = answer.to_vec();
    if label != "open" && !label.starts_with("open.") {
        return bytes;
    }
    let mut at = 0;
    while let Some((rec_tag, len)) = record_head(&bytes, at) {
        let body = at + 8;
        if rec_tag == busbar_plugin_sdk::records::tag::INSTANCE && len == 8 {
            if let Some(inst) = bytes.get_mut(body..body + 8) {
                inst.fill(0);
            }
        }
        at = body + len.next_multiple_of(8);
    }
    bytes
}

fn record_head(bytes: &[u8], at: usize) -> Option<(u16, usize)> {
    let rec_tag = u16::from_ne_bytes(bytes.get(at..at + 2)?.try_into().ok()?);
    let len = u32::from_ne_bytes(bytes.get(at + 4..at + 8)?.try_into().ok()?);
    Some((rec_tag, usize::try_from(len).ok()?))
}

#[derive(Clone, Copy)]
pub struct Req<'a> {
    pub route: u32,
    pub flags: u32,
    pub auth: u32,
    pub method: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub identity: &'a [u8],
    pub request_id: u64,
    pub carrier: u64,
    pub work: &'a str,
    pub ticket_record: &'a [u8],
    pub body: &'a [u8],
}

impl Default for Req<'_> {
    fn default() -> Self {
        Req {
            route: 0,
            flags: 0,
            auth: 1,
            method: "POST",
            path: "/",
            query: "",
            headers: &[],
            identity: &[],
            request_id: 7,
            carrier: 0,
            work: "",
            ticket_record: &[],
            body: &[],
        }
    }
}

impl Req<'_> {
    fn with<R>(&self, f: impl FnOnce(&PlaneReq<'_>) -> R) -> R {
        let pairs: Vec<Pair<'_>> = self
            .headers
            .iter()
            .map(|(name, value)| Pair {
                name: Str::new(name),
                value: Bytes::new(value.as_bytes()),
            })
            .collect();
        let req = PlaneReq {
            route: self.route,
            flags: self.flags,
            auth: self.auth,
            _r: 0,
            method: Str::new(self.method),
            path: Str::new(self.path),
            query: Str::new(self.query),
            headers: Slice::new(&pairs),
            identity: Bytes::new(self.identity),
            request_id: self.request_id,
            carrier: self.carrier,
            work: Str::new(self.work),
            ticket_record: Bytes::new(self.ticket_record),
        };
        f(&req)
    }
}

#[derive(Clone, Copy)]
pub struct Tgt<'a> {
    pub attempt: u32,
    pub flags: u32,
    pub protocol: &'a str,
    pub member: &'a str,
    pub base_path: &'a str,
    pub upstream: &'a str,
    pub provider: &'a str,
    pub params: &'a [(&'a str, &'a str)],
    pub admission: &'a [u8],
}

impl Default for Tgt<'_> {
    fn default() -> Self {
        Tgt {
            attempt: 0,
            flags: 0,
            protocol: "",
            member: "",
            base_path: "",
            upstream: "",
            provider: "{}",
            params: &[],
            admission: &[],
        }
    }
}

impl Tgt<'_> {
    fn with<R>(&self, f: impl FnOnce(&Target<'_>) -> R) -> R {
        let pairs: Vec<Pair<'_>> = self
            .params
            .iter()
            .map(|(name, value)| Pair {
                name: Str::new(name),
                value: Bytes::new(value.as_bytes()),
            })
            .collect();
        let target = Target {
            attempt: self.attempt,
            flags: self.flags,
            protocol: Str::new(self.protocol),
            member: Str::new(self.member),
            base_path: Str::new(self.base_path),
            upstream: Str::new(self.upstream),
            provider: Str::new(self.provider),
            params: Slice::new(&pairs),
            admission: Bytes::new(self.admission),
        };
        f(&target)
    }
}

pub enum Open<'a> {
    Request(Req<'a>),
}

pub enum Step<'a> {
    Upstream(Tgt<'a>),
    Piece {
        from: u32,
        exchange: u32,
        flags: u32,
        bytes: Vec<u8>,
    },
    Rewrite(&'a [u8]),
    End,
}

/// Sessions omitting `Step::End` are dropped after their final step to model cancellation.
pub struct Script<'a> {
    pub label: &'a str,
    pub open: Open<'a>,
    pub steps: Vec<Step<'a>>,
}

pub struct Render<'a> {
    pub label: &'a str,
    pub req: Req<'a>,
    pub what: u32,
    pub arg: Vec<u8>,
}

pub fn up(flags: u32, bytes: Vec<u8>) -> Step<'static> {
    Step::Piece {
        from: wire::FROM_UPSTREAM,
        exchange: 0,
        flags,
        bytes,
    }
}

pub fn core(flags: u32, bytes: Vec<u8>) -> Step<'static> {
    Step::Piece {
        from: wire::FROM_CORE,
        exchange: 0,
        flags,
        bytes,
    }
}

pub fn head(status: u32, headers: &[(&str, &str)]) -> Vec<u8> {
    let mut r = Reply::new();
    r.put_pod(
        tag::H_STATUS,
        &U32Rec {
            value: status,
            _r: 0,
        },
    )
    .expect("H_STATUS");
    for (name, value) in headers {
        r.put_pair(tag::PAIR, name, value.as_bytes()).expect("PAIR");
    }
    r.as_bytes().to_vec()
}

pub fn refusal(status: u32, code: u32, text: &str) -> Vec<u8> {
    let mut r = Reply::new();
    r.put_pod_tail(
        wire::tag::REFUSAL,
        &RefusalRec { status, code },
        text.as_bytes(),
    )
    .expect("REFUSAL");
    r.as_bytes().to_vec()
}

pub fn catalog(members: &[&str]) -> Vec<u8> {
    let mut r = Reply::new();
    for m in members {
        r.put_text(wire::tag::CAT_MEMBER, m).expect("CAT_MEMBER");
    }
    r.as_bytes().to_vec()
}

pub fn candidate_identity(target: &Tgt<'_>) -> Vec<u8> {
    let mut r = Reply::new();
    target.with(|t| wire::encode_candidate_target(&mut r, t).expect("CANDIDATE_TARGET"));
    r.as_bytes().to_vec()
}

pub fn coalesced(head_bytes: &[u8], body: &[u8]) -> Vec<u8> {
    let mut framed = Vec::with_capacity(4 + head_bytes.len() + body.len());
    framed.extend_from_slice(
        &u32::try_from(head_bytes.len())
            .expect("head fits u32")
            .to_le_bytes(),
    );
    framed.extend_from_slice(head_bytes);
    framed.extend_from_slice(body);
    framed
}

pub fn plane(
    plugin: &'static LinkedPlugin,
    settings: &[u8],
    scripts: &[Script<'_>],
    renders: &[Render<'_>],
) -> String {
    let mut log = String::new();
    let image = Admitted::linked(plugin).expect("a linked image");
    cross(&mut log, "describe", |lease| image.describe(&HOST, lease));
    let open =
        |flags, lease: &mut OutLease, inst: &mut Option<Instance<wire::Marker>>| match image
            .open::<wire::Marker>(
            &HOST,
            settings.to_vec(),
            flags,
            lease,
        ) {
            OpenAnswer::Done(status, opened) => {
                *inst = opened;
                status
            }
            OpenAnswer::Chain(_) => Status::FAULT,
        };
    let mut inst = None;
    cross(&mut log, "check", |lease| {
        open(OPEN_DRY_RUN, lease, &mut None)
    });
    cross(&mut log, "open", |lease| open(0, lease, &mut inst));
    let Some(inst) = inst else { return log };
    let inst = Arc::new(inst);
    for script in scripts {
        let mut session: Option<Session<wire::Marker>> = None;
        let label = script.label;
        match &script.open {
            Open::Request(req) => {
                let _ = cross(&mut log, &format!("{label}.request"), |lease| {
                    req.with(|r| {
                        wire::pack::request(MONO_NS, r, Bytes::new(req.body), |call| {
                            let (status, opened) =
                                inst.open_session(wire::slot::request, call, lease);
                            session = opened;
                            status
                        })
                    })
                });
            }
        }
        for (n, step) in script.steps.iter().enumerate() {
            let Some(s) = session.as_mut() else { break };
            match step {
                Step::Upstream(tgt) => {
                    let _ = cross(&mut log, &format!("{label}.{n}.upstream"), |lease| {
                        tgt.with(|t| {
                            wire::pack::upstream(MONO_NS, t, |call| {
                                s.call(wire::slot::upstream, call, lease)
                            })
                        })
                    });
                }
                Step::Piece {
                    from,
                    exchange,
                    flags,
                    bytes,
                } => {
                    let closed = cross(&mut log, &format!("{label}.{n}.piece"), |lease| {
                        wire::pack::piece(
                            MONO_NS,
                            *from,
                            *exchange,
                            *flags,
                            Bytes::new(bytes),
                            |call| s.call(wire::slot::piece, call, lease),
                        )
                    });
                    if closed {
                        if let Some(mut retired) = session.take() {
                            retired.retire();
                        }
                    }
                }
                Step::Rewrite(conversation) => {
                    let _ = cross(&mut log, &format!("{label}.{n}.rewrite"), |lease| {
                        wire::pack::rewrite(MONO_NS, Bytes::new(conversation), |call| {
                            s.call(wire::slot::rewrite, call, lease)
                        })
                    });
                }
                Step::End => {
                    let s = session.take().expect("an open session");
                    let _ = cross(&mut log, &format!("{label}.{n}.end"), |lease| {
                        wire::pack::end(MONO_NS, |call| s.end(wire::slot::end, call, lease))
                    });
                }
            }
        }
        drop(session);
    }
    for render in renders {
        cross(&mut log, &format!("{}.render", render.label), |lease| {
            render.req.with(|r| {
                wire::pack::render(MONO_NS, r, render.what, Bytes::new(&render.arg), |call| {
                    inst.call(wire::slot::render, call, lease)
                })
            })
        });
    }
    log
}
