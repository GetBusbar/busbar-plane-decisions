//! OpenAI Decisions (`openai-decisions`) dialect (`/v1/decisions`).

pub(crate) mod read;
pub(crate) mod write;

pub(crate) const ANSWER: Answer = Answer {
    rendered: false,
    relays_wait: true,
};

use crate::codec::{PTR_USAGE_INPUT_TOKENS, PTR_USAGE_OUTPUT_TOKENS};
use crate::ir::answer::Answer;
use crate::ir::usage::Usage;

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
    tokens_suffice: false,
};
