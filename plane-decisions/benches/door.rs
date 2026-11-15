// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! What one decisions unit costs the door, driven over its own ABI as the kernel's plane driver
//! drives it (the tests' `door_harness`): allocations, bytes allocated and wall time per op, p50
//! and p99, for the hot ops (`arrive`, the ATTEMPT and caller pieces, the far end's answer relayed
//! whole and piece by piece) and the cooler ones (`refusal`, `project`).
//!
//! `cargo bench -p busbar-plane-decisions --bench door`; `BUSBAR_BENCH_ITERS` (default 20000)
//! sets the runs per case, `BUSBAR_BENCH_ONLY=<substring>` keeps the matching cases (a profiler
//! run of one path). The harness's own buffers are counted too, identically before and after a
//! change: compare builds, not absolute counts.

#[path = "../tests/door_harness/mod.rs"]
mod door_harness;

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use door_harness::{open, Bufs, Door, Given};

static ALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

/// The system allocator, counting every allocation and reallocation and the bytes each asks.
struct Counting;

// SAFETY: every operation forwards its arguments to `System` unchanged; the counters are atomics
// that never touch the memory.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        BYTES.fetch_add(layout.size() as u64, Relaxed);
        // SAFETY: the caller's layout, as `GlobalAlloc::alloc` requires.
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        BYTES.fetch_add(layout.size() as u64, Relaxed);
        // SAFETY: as `alloc`.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from this allocator with `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        BYTES.fetch_add(size as u64, Relaxed);
        // SAFETY: `ptr` came from this allocator with `layout`; `size` is the caller's.
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// One case's measurements: wall time per run, and the allocations and bytes over every run.
struct Meter {
    ns: Vec<u64>,
    allocs: u64,
    bytes: u64,
}

impl Meter {
    fn new(runs: usize) -> Self {
        Self {
            ns: Vec::with_capacity(runs),
            allocs: 0,
            bytes: 0,
        }
    }

    /// Run `f` once under the meter.
    fn run<R>(&mut self, f: impl FnOnce() -> R) -> R {
        let (allocs, bytes) = (ALLOCS.load(Relaxed), BYTES.load(Relaxed));
        let start = Instant::now();
        let r = black_box(f());
        let ns = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.allocs += ALLOCS.load(Relaxed) - allocs;
        self.bytes += BYTES.load(Relaxed) - bytes;
        self.ns.push(ns);
        r
    }

    fn report(mut self, case: &str) {
        let runs = self.ns.len().max(1) as u64;
        self.ns.sort();
        let at = |q: f64| self.ns[((self.ns.len() - 1) as f64 * q) as usize];
        println!(
            "{case:<44} {:>8.1} allocs {:>10.1} B {:>9} ns p50 {:>9} ns p99",
            self.allocs as f64 / runs as f64,
            self.bytes as f64 / runs as f64,
            at(0.50),
            at(0.99),
        );
    }
}

/// A `jev` request of about `size` bytes naming `model`.
fn request(model: &str, size: usize) -> Vec<u8> {
    let mut body =
        format!(r#"{{"model":"{model}","state":{{"customer":{{"id":7,"tier":"gold","notes":""#)
            .into_bytes();
    while body.len() + 64 < size {
        body.extend_from_slice(b"lorem ipsum dolor sit amet \\\"quoted\\\" ");
    }
    body.extend_from_slice(
        br#""},"flags":[true,false,null,1.50,-0,1e3]},"questions":{"q":{"type":"choice"}}}"#,
    );
    body
}

/// A success answer of about `size` bytes with its usage after the answers.
fn answer(size: usize) -> Vec<u8> {
    let mut body = br#"{"answers":{"q":{"type":"choice","choice":"yes","blob":""#.to_vec();
    while body.len() + 96 < size {
        body.extend_from_slice(b"0123456789abcdef");
    }
    body.extend_from_slice(br#""}},"usage":{"units":4,"input_tokens":1200,"output_tokens":7}}"#);
    body
}

const SECTION: &str = r#"{"models":{"jev":{"provider":"typesafe"}}}"#;
const SECTION_UPSTREAM: &str =
    r#"{"models":{"jev":{"provider":"typesafe","upstream_model":"jev-1.13.0"}}}"#;

/// The door opened over `section`, which claims the route every case drives (else the bench would
/// measure refusals).
fn serving(section: &str) -> Door {
    let door = open(section);
    assert!(
        door.claims
            .iter()
            .any(|(verb, target)| verb == "POST" && target == "/v1/systemone"),
        "the door claims POST /v1/systemone over {section}: {:?}",
        door.claims
    );
    door
}

/// One whole unit: arrive, ATTEMPT, the caller's body, the far end's answer in one piece.
fn unit(door: &Door, body: &[u8], answer: &[u8], bufs: &mut Bufs) -> usize {
    door.arrive(1, body);
    door.piece_bytes(1, Given::attempt(1), bufs)
        + door.piece_bytes(1, Given::caller(body), bufs)
        + door.piece_bytes(1, Given::whole(200, answer), bufs)
}

fn main() {
    let runs: usize = std::env::var("BUSBAR_BENCH_ITERS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(20_000);
    let only = std::env::var("BUSBAR_BENCH_ONLY").unwrap_or_default();
    let wanted = |case: &str| only.is_empty() || case.contains(&only);
    let mut bufs = Bufs::new(1 << 16);

    for (case, section, size) in [
        ("arrive 1 KiB", SECTION, 1 << 10),
        ("arrive 16 KiB", SECTION, 16 << 10),
        (
            "arrive 16 KiB, upstream_model differs",
            SECTION_UPSTREAM,
            16 << 10,
        ),
    ] {
        if !wanted(case) {
            continue;
        }
        let door = serving(section);
        let body = request("jev", size);
        let mut meter = Meter::new(runs);
        for _ in 0..runs {
            meter.run(|| door.arrive(1, &body).outcome);
            door.refusal(1, 429, "x", true);
        }
        meter.report(case);
    }

    for (case, section, size, answered) in [
        ("unit 1 KiB / 2 KiB answer", SECTION, 1 << 10, 2 << 10),
        (
            "unit 1 KiB / 2 KiB answer, spliced",
            SECTION_UPSTREAM,
            1 << 10,
            2 << 10,
        ),
        ("unit 16 KiB / 16 KiB answer", SECTION, 16 << 10, 16 << 10),
        (
            "unit 16 KiB / 16 KiB answer, spliced",
            SECTION_UPSTREAM,
            16 << 10,
            16 << 10,
        ),
    ] {
        if !wanted(case) {
            continue;
        }
        let door = serving(section);
        let (body, answered) = (request("jev", size), answer(answered));
        let mut meter = Meter::new(runs);
        for _ in 0..runs {
            meter.run(|| unit(&door, &body, &answered, &mut bufs));
        }
        meter.report(case);
    }

    for (case, piece) in [
        ("relay 4 KiB string piece", 4 << 10),
        ("relay 32 KiB string piece", 32 << 10),
    ] {
        if !wanted(case) {
            continue;
        }
        let door = serving(SECTION);
        let body = request("jev", 256);
        door.arrive(1, &body);
        door.piece_bytes(1, Given::attempt(1), &mut bufs);
        door.piece_bytes(1, Given::caller(&body), &mut bufs);
        door.piece_bytes(
            1,
            Given::far(Some(200), false, br#"{"answers":{"blob":""#),
            &mut bufs,
        );
        let filler = vec![b'x'; piece];
        let mut meter = Meter::new(runs);
        for _ in 0..runs {
            meter.run(|| door.piece_bytes(1, Given::far(None, false, &filler), &mut bufs));
        }
        door.piece_bytes(
            1,
            Given::far(None, true, br#""},"usage":{"units":4}}"#),
            &mut bufs,
        );
        meter.report(case);
    }

    if wanted("refusal 429 with a wait") {
        let door = serving(SECTION);
        let mut meter = Meter::new(runs);
        for _ in 0..runs {
            meter.run(|| {
                door.refusal_waiting(0, 429, "slow down \"now\"", false, 30)
                    .0
            });
        }
        meter.report("refusal 429 with a wait");
    }

    for (case, size) in [("project 1 KiB", 1 << 10), ("project 16 KiB", 16 << 10)] {
        if !wanted(case) {
            continue;
        }
        let door = serving(SECTION);
        let body = request("jev", size);
        let mut meter = Meter::new(runs);
        for _ in 0..runs {
            meter.run(|| door.project(0, "/v1/systemone", &body, None).outcome);
        }
        meter.report(case);
    }
}
