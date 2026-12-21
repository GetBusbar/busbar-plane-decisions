//! TypeSafe System One (`jev`) dialect: classify read/write and multipart form parsing.

pub(crate) mod form;
pub(crate) mod read;
pub(crate) mod write;

/// `POST /v1/systemone`: durable op class metered on success usage only.
pub(crate) const OP: &str = "systemone";

pub(crate) const PATH: &str = "/v1/systemone";

use crate::codec::{PTR_USAGE_INPUT_TOKENS, PTR_USAGE_OUTPUT_TOKENS, PTR_USAGE_UNITS};
use crate::ir::usage::Usage;

/// TypeSafe's schema declares only `input_tokens`/`output_tokens`: having both without
/// `/usage/units` bills tokens with no gap; having neither reports usage unread.
pub(crate) const USAGE: Usage = Usage {
    parent: b"usage",
    counted: &[
        (b"units", PTR_USAGE_UNITS),
        (b"input_tokens", PTR_USAGE_INPUT_TOKENS),
        (b"output_tokens", PTR_USAGE_OUTPUT_TOKENS),
    ],
    required: false,
    native: false,
    input_only: false,
    tokens_suffice: true,
};
