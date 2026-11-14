//! The decisions plane: a request routed by its model to a decision provider, in either of the two
//! dialects it speaks, `jev` and `nanojev`.

// No unsafe code ships: a test build only relaxes this to `deny`, so the in-crate door tests can
// drive the door over its own ABI ([`door_harness`]) and read the crate-local counters.
#![cfg_attr(not(test), forbid(unsafe_code))]
#![cfg_attr(test, deny(unsafe_code))]
#![deny(missing_docs)]

mod claims;
mod classification;
mod codec;
mod config;
mod driven;
mod meta;
mod ops;
mod plane_door;

/// The door: this plugin's one public item.
pub use plane_door::door;

/// The crate's tests that reach past [`door`]: in-crate because the crate's only public item is the
/// door.
#[cfg(test)]
#[path = "tests/durable_strings.rs"]
mod durable_strings;

/// Test-only occurrence counters: how many times a per-unit derivation ran, per test thread.
#[cfg(test)]
mod counts;

// The integration tests' door harness names this crate by its package name.
#[cfg(test)]
extern crate self as busbar_plane_decisions;
/// The integration tests' door harness, in-crate so a test can read [`counts`] around door calls.
#[cfg(test)]
#[allow(unsafe_code)]
#[path = "../tests/door_harness/mod.rs"]
mod door_harness;
