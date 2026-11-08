// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Priced operation names and mount paths for the decisions plane.

/// `POST /api/evaluate`: decision call for the `nanojev` dialect.
pub const OP_EVALUATE: &str = "evaluate";

/// `POST /v1/decisions`: bounded typed-question compatibility operation.
pub const OP_DECISIONS: &str = "decisions";

/// Versioned plugin-level text classification operation.
pub const OP_CLASSIFY: &str = "classify_v1";

/// Mount path for `nanojev` decision calls.
pub const PATH_EVALUATE: &str = "/api/evaluate";

/// Mount path for typed-question compatibility ingress.
pub const PATH_DECISIONS: &str = "/v1/decisions";
