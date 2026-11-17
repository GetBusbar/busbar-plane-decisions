// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The **decisions plane** (`module: decisions`, kind `plane`) on the MIN-3 plugin interface: a request
//! routed by its model to a decision provider: legacy `jev`/`nanojev` relays and the opt-in
//! `gemini-decisions` inline compatibility adapter.
//!
//! The plane maps the protocol and nothing else. It declares its routes, dialects, credential presentation
//! and billable classes; `request` reads the body for its model and answers FORWARD with that model as a
//! want (core picks the provider, prices, retries and relays the credential); `upstream` encodes the one
//! decision call at the member's path with the model spliced to the member's `upstream_model`; `piece` relays
//! the far end's answer (or normalizes Gemini's bounded typed result) and states factual USAGE. One `plugin!` line; the thin
//! `busbar-plane-decisions-plugin` cdylib carries the `export!` line.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

// busbar:request-path
#[cfg_attr(
    not(test),
    deny(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::redundant_clone,
        clippy::format_push_string,
        clippy::needless_collect,
        clippy::or_fun_call,
        clippy::needless_pass_by_value,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason
    )
)]
mod classification;
// busbar:request-path
#[cfg_attr(
    not(test),
    deny(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::redundant_clone,
        clippy::format_push_string,
        clippy::needless_collect,
        clippy::or_fun_call,
        clippy::needless_pass_by_value,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason
    )
)]
mod codec;
// busbar:request-path
#[cfg_attr(
    not(test),
    deny(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::redundant_clone,
        clippy::format_push_string,
        clippy::needless_collect,
        clippy::or_fun_call,
        clippy::needless_pass_by_value,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason
    )
)]
mod doc;
// busbar:request-path
#[cfg_attr(
    not(test),
    deny(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::redundant_clone,
        clippy::format_push_string,
        clippy::needless_collect,
        clippy::or_fun_call,
        clippy::needless_pass_by_value,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason
    )
)]
mod driven;
// busbar:request-path
#[cfg_attr(
    not(test),
    deny(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::redundant_clone,
        clippy::format_push_string,
        clippy::needless_collect,
        clippy::or_fun_call,
        clippy::needless_pass_by_value,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason
    )
)]
mod ops;
// busbar:request-path
#[cfg_attr(
    not(test),
    deny(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::redundant_clone,
        clippy::format_push_string,
        clippy::needless_collect,
        clippy::or_fun_call,
        clippy::needless_pass_by_value,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason
    )
)]
mod plane;
// busbar:request-path
#[cfg_attr(
    not(test),
    deny(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::redundant_clone,
        clippy::format_push_string,
        clippy::needless_collect,
        clippy::or_fun_call,
        clippy::needless_pass_by_value,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason
    )
)]
mod reading;
// Settings: read once per check or open, never on a request.
mod settings;
// The span walks the document code reads with (TODO(cold): not request-path marked until it is audited).
mod spans;

/// The plane's one public item: the instance type `plugin!` opens.
pub use plane::Decisions;

busbar_plugin_abi::plugin!(Plane, Decisions, former_names: "decisions");

/// The crate's tests that reach past [`PLUGIN`].
#[cfg(test)]
#[path = "tests/durable_strings.rs"]
mod durable_strings;

/// Test-only occurrence counters: how many times a per-request derivation ran, per test thread.
#[cfg(test)]
mod counts;
