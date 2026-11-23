//! The `openai-decisions` dialect: its reader states requests and classification answers as IR.
//! Its writer renders decision answers and classification requests. Native requests relay their
//! original bytes, with governance facts read through the IR. It imports only the IR.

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
