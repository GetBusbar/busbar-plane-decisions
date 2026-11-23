//! The `openai-decisions` dialect: the typed-question `/v1/decisions` request. Its reader states
//! the caller's request as the decision IR ([`read`]); its writer renders IR answers and classify
//! contract requests ([`write`]). A same-dialect hop relays the caller's bytes as they are, with
//! facts read through the IR. The reader also reads classify answers. It imports only the IR.

pub(crate) mod read;
pub(crate) mod write;
