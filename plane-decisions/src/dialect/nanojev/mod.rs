//! The `nanojev` dialect: NanoJev's `states` envelope. Its writer renders the classify contract as
//! a NanoJev request ([`write`]); its reader reads a NanoJev answer into the contract ([`read`]).
//! It imports only the IR.

pub(crate) mod read;
pub(crate) mod write;
