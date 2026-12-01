//! The `nanojev` dialect: NanoJev's `states` envelope. Its writer renders the classify contract as
//! a NanoJev request ([`write`]); its reader reads a NanoJev answer into the contract ([`read`]).
//! It imports only the IR.

pub(crate) mod read;
pub(crate) mod write;

use crate::codec::PTR_EXECUTION_STATES;
use crate::ir::usage::Usage;

/// Where a NanoJev answer states what it bills: the upstream's own billing unit,
/// `/execution/states`. A success without a count bills no decision (it is stated usage-unread)
/// and logs a usage diagnostic.
pub(crate) const USAGE: Usage = Usage {
    parent: b"execution",
    counted: &[(b"states", PTR_EXECUTION_STATES)],
    required: true,
    native: false,
    input_only: false,
    tokens_suffice: false,
};
