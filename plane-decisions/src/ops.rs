// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The operation vocabulary: the priced operations this plane serves and the paths they are mounted on.

/// `POST /v1/systemone` — the decision call. Priced on the request it carries and metered on the
/// usage the success response reports (billable on success only).
pub const OP_SYSTEMONE: &str = "systemone";

/// `POST /api/evaluate` — the decision call of the second dialect, `nanojev`.
pub const OP_EVALUATE: &str = "evaluate";

/// `POST /v1/decisions` — the bounded typed-question compatibility operation.
pub const OP_DECISIONS: &str = "decisions";

/// Versioned plugin-level text classification.
pub const OP_CLASSIFY: &str = "classify_v1";

/// The path jev's decision call is mounted on.
pub const PATH_SYSTEMONE: &str = "/v1/systemone";

/// The path the `nanojev` dialect's decision call is mounted on.
pub const PATH_EVALUATE: &str = "/api/evaluate";

/// The typed-question compatibility ingress, separate from a provider's target.
pub const PATH_DECISIONS: &str = "/v1/decisions";
