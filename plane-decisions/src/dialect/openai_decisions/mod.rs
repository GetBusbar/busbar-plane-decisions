//! The `openai-decisions` dialect: the typed-question `/v1/decisions` request. Its reader states
//! the caller's request as the decision IR ([`read`]); its writer renders the IR's answer for
//! the caller ([`write`]). A same-dialect hop relays the caller's bytes as they are. It imports
//! only the IR.

pub(crate) mod read;
pub(crate) mod write;
