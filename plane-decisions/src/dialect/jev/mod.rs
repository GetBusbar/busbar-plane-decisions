//! The `jev` dialect: TypeSafe System One's typed-question wire (the legacy keyed ingress and its
//! members). Its writer renders the classify contract as a System One request ([`write`]); its
//! reader reads a System One answer into the contract ([`read`]); its decision call's
//! `multipart/form-data` request is read for its JSON request part ([`form`]). It imports only the
//! IR.

pub(crate) mod form;
pub(crate) mod read;
pub(crate) mod write;

/// `POST /v1/systemone` — the decision call. Priced on the request it carries and metered on the
/// usage the success response reports (billable on success only). Its op class is a durable
/// string.
pub(crate) const OP: &str = "systemone";

/// The path jev's decision call is mounted on.
pub(crate) const PATH: &str = "/v1/systemone";

use crate::codec::{PTR_USAGE_INPUT_TOKENS, PTR_USAGE_OUTPUT_TOKENS, PTR_USAGE_UNITS};
use crate::ir::usage::Usage;

/// Where a System One answer states what it bills: `/usage/units` and its tokens. TypeSafe's published
/// `Usage` declares only `input_tokens` and `output_tokens`: an answer that states both and no
/// `/usage/units` is a far end declaring no decision count (it bills no decision and states no gap);
/// one that states neither is stated usage-unread, never billed.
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
