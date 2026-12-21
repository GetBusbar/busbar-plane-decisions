//! Gemini native Decisions (`gemini-decisions`) dialect.

pub(crate) mod read;
pub(crate) mod write;

pub(crate) const MODEL: &str = "gemini-decision-1";

pub(crate) const KEY_HEADER: &str = "x-goog-api-key";

pub(crate) const ANSWER: Answer = Answer {
    rendered: true,
    relays_wait: false,
};

use crate::ir::answer::Answer;
use crate::ir::request::Rules;
use crate::ir::usage::Usage;

// Gemini bills input tokens only; total must equal input tokens and output must be 0.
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
    tokens_suffice: false,
};

pub(crate) const REQUEST: Rules = Rules {
    bound: Some(crate::ir::decision::REQUEST_LIMIT),
    ..Rules::PLAIN
};
