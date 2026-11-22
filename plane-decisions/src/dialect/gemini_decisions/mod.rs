//! The `gemini-decisions` dialect: Gemini's native Decisions API. Its writer renders the decision
//! IR as the native request ([`write`]); its reader judges the native answer against the IR and
//! renders the plane's decision answer ([`read`]). It imports only the IR.

pub(crate) mod read;
pub(crate) mod write;

/// The one native model this dialect's requests are encoded for ([`write::encode`] refuses any
/// other, and [`read::normalize`] names it in the answer).
pub(crate) const MODEL: &str = "gemini-decision-1";
