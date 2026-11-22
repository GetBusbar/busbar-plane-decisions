//! The `gemini-decisions` dialect: Gemini's native Decisions API. Its writer renders the decision
//! IR as the native request ([`write`]); its reader judges the native answer against the IR and
//! renders the plane's decision answer ([`read`]). It imports only the IR.

pub(crate) mod read;
pub(crate) mod write;

/// The one native model this dialect's requests are encoded for ([`write::encode`] refuses any
/// other, and [`read::normalize`] names it in the answer).
pub(crate) const MODEL: &str = "gemini-decision-1";

use crate::ir::usage::Usage;

/// Where a native Decisions answer states what it bills: native tokens. Google bills input tokens
/// alone: its total is judged with them, and its output tokens settle only as a stated zero.
pub(crate) const USAGE: Usage = Usage {
    parent: b"usage",
    counted: &[
        (b"total_tokens", "/usage/total_tokens"),
        (b"total_input_tokens", "/usage/total_input_tokens"),
        (b"total_output_tokens", "/usage/total_output_tokens"),
    ],
    required: true,
    native: true,
    input_only: true,
};
