//! The `openai-decisions` dialect: the typed-question `/v1/decisions` request. Its reader states
//! the caller's request as the decision IR ([`read`]); a same-dialect hop relays the caller's
//! bytes as they are, its facts read through the IR. Its writer renders the classify contract as
//! an OpenAI Decisions request and its reader reads the answer into it. It imports only the IR.

pub(crate) mod read;
pub(crate) mod write;

use crate::codec::{PTR_USAGE_INPUT_TOKENS, PTR_USAGE_OUTPUT_TOKENS};
use crate::ir::usage::Usage;

/// Where an OpenAI Decisions answer states what it bills: native tokens; its total bills nothing
/// and is not judged, its output tokens settle as reported.
pub(crate) const USAGE: Usage = Usage {
    parent: b"usage",
    counted: &[
        (b"total_tokens", "/usage/total_tokens"),
        (b"input_tokens", PTR_USAGE_INPUT_TOKENS),
        (b"output_tokens", PTR_USAGE_OUTPUT_TOKENS),
    ],
    required: false,
    native: true,
    input_only: false,
};
