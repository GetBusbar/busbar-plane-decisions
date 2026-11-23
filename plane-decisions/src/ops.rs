// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The operation vocabulary: the priced operations this plane serves and the paths they are mounted
//! on. A dialect's own decision call is named in its module under `src/dialect/`.

/// `POST /api/evaluate` — the decision call of the second dialect, `nanojev`.
pub const OP_EVALUATE: &str = "evaluate";

/// `POST /v1/decisions` — the bounded typed-question compatibility operation.
pub const OP_DECISIONS: &str = "decisions";

/// Versioned plugin-level text classification.
pub const OP_CLASSIFY: &str = "classify_v1";

/// The path the `nanojev` dialect's decision call is mounted on.
pub const PATH_EVALUATE: &str = "/api/evaluate";

/// The typed-question compatibility ingress, separate from a provider's target.
pub const PATH_DECISIONS: &str = "/v1/decisions";
