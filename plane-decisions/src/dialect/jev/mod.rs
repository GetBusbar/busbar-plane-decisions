//! The `jev` dialect: TypeSafe System One's typed-question wire (the legacy keyed ingress and its
//! members). Its writer renders the classify contract as a System One request ([`write`]); its
//! reader reads a System One answer into the contract ([`read`]). It imports only the IR.

pub(crate) mod read;
pub(crate) mod write;
