//! The `gemini-decisions` dialect: Gemini's native Decisions API. Its writer renders the decision
//! IR as the native request ([`write`]); its reader judges the native answer against the IR and
//! renders the plane's decision answer ([`read`]). It imports only the IR.

pub(crate) mod read;
pub(crate) mod write;

/// The one native model this dialect's requests are encoded for ([`write::encode`] refuses any
/// other, and [`read::normalize`] names it in the answer).
pub(crate) const MODEL: &str = "gemini-decision-1";

/// The header Gemini's decisions endpoint takes the key in; the other dialects take
/// `Authorization: Bearer` (no key header).
pub(crate) const KEY_HEADER: &str = "x-goog-api-key";

/// A native answer is read whole and the caller's decision answer rendered from it
/// ([`read::normalize`]); the far end's wait reaches the caller with it.
pub(crate) const ANSWER: Answer = Answer {
    rendered: true,
    relays_wait: false,
};

use crate::ir::answer::Answer;
use crate::ir::request::Rules;
use crate::ir::usage::Usage;

/// Where a native Decisions answer states what it bills: native tokens. Google bills input tokens
/// alone: its total is judged with them, and its output tokens settle only as a stated zero.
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
};

/// What a caller's request at the Gemini ingress (route 4) asks beyond the plane's read: its
/// document is judged to the decision IR's request bound (sound and within it, its keys distinct
/// and a model named, the hook's projection and any rewrite within it too), and it keeps no
/// preselection estimate: its input-token reservation remains host policy.
pub(crate) const REQUEST: Rules = Rules {
    bound: Some(crate::ir::decision::REQUEST_LIMIT),
    estimates: false,
    ..Rules::PLAIN
};
