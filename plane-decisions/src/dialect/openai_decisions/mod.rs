//! The `openai-decisions` dialect: the typed-question `/v1/decisions` request. Its reader states
//! the caller's request as the decision IR ([`read`]); a same-dialect hop relays the caller's
//! bytes as they are, its facts read through the IR. Its writer renders the classify contract as
//! an OpenAI Decisions request and its reader reads the answer into it. It imports only the IR.

pub(crate) mod read;
pub(crate) mod write;
