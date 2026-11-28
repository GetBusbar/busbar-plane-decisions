// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The **decisions plane** (`module: decisions`, kind `plane`) on the MIN-3 plugin interface: a request
//! routed by its model to a decision provider. The plane relays `jev`, `nanojev` and
//! `openai-decisions` requests and translates `POST /v1/decisions` for the opt-in
//! `gemini-decisions` profile.
//!
//! The plane maps the protocol and nothing else. It declares its routes, dialects
//! and billable classes (no credential: it is the provider's `auth` binding in core); `request` reads the body for its model and answers FORWARD with that model as a
//! want (core picks the provider, prices, retries and relays the credential); `upstream` encodes the one
//! decision call at the member's path. Native relays splice the configured upstream model. Gemini translates
//! supported decisions, and the versioned classifier encodes its message window and tiers for the selected
//! dialect. `piece` relays a native response or renders the translated or classified result and reports usage. One `plugin!` line; the thin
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
// The words and records of rare events, out of line and not on a request's way.
mod cold;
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
mod dialect;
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
mod ir;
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
mod listing;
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
mod route_record;
// Configuration validation and opening. Catalog rendering also reads the retained settings.
mod settings;
// The span walks the document code reads with (TODO(cold): not request-path marked until it is audited).
mod spans;

/// The plane's one public item: the instance type `plugin!` opens.
pub use plane::Decisions;

busbar_plugin_sdk::plugin!(Plane, Decisions, former_names: "decisions");

/// Test-only occurrence counters: how many times a per-request derivation ran, per test thread.
#[cfg(test)]
mod counts;

/// The crate's tests that reach past [`PLUGIN`].
#[cfg(test)]
#[path = "tests/durable_strings.rs"]
mod durable_strings;
/// The head fields the plane reads are legal, unique and name no credential carrier.
#[cfg(test)]
#[path = "tests/head_read.rs"]
mod head_read;

/// The generic ledger words (the sdk's) and the test row readers.
mod ledger;

/// The classify contract: 2 to 32 tiers, the checked answer, the units a success bills.
#[cfg(test)]
#[path = "tests/classify_contract.rs"]
mod classify_contract;

/// The describe states no retired item (the 1.6 final ABI).
#[cfg(test)]
#[path = "tests/no_dialect_auth.rs"]
mod no_dialect_auth;

/// The plane states where its members sit in its block (ROOT-TERM-CUT G4).
#[cfg(test)]
#[path = "tests/member_path.rs"]
mod member_path;

/// The root term and the caller class of every route (D1, D6; PL-I-4).
#[cfg(test)]
#[path = "tests/root_term.rs"]
mod root_term;

/// The session ceiling is stated only from a vendor specification; these are silent, so none
/// (OPEN-3 row 4).
#[cfg(test)]
#[path = "tests/session_ceiling.rs"]
mod session_ceiling;

/// A model that names a provider states no protocol; the plane reads `Target.protocol` alone (PV-8).
#[cfg(test)]
#[path = "tests/model_protocol.rs"]
mod model_protocol;
