//! NanoJev (`nanojev`) dialect.

pub(crate) mod read;
pub(crate) mod write;

use crate::codec::PTR_EXECUTION_STATES;
use crate::ir::usage::Usage;

pub(crate) const USAGE: Usage = Usage {
    parent: b"execution",
    counted: &[(b"states", PTR_EXECUTION_STATES)],
    required: true,
    native: false,
    input_only: false,
    tokens_suffice: false,
};
