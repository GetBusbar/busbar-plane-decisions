//! Where a dialect's answer states what it bills: the IR's usage fact. Each dialect states its own
//! [`Usage`] (its parent member, its counts and the billing rule they follow); the plane's reading
//! of an answer ([`crate::reading`]) reads it through the registry, naming no dialect.

/// The top-level usage object and its `(name, pointer)` members in settlement order.
/// The first slot is a legacy decision count or the native provider total. Where
/// present, the second and third slots are input and output token counts.
pub(crate) struct Usage {
    pub(crate) parent: &'static [u8],
    pub(crate) counted: &'static [(&'static [u8], &'static str)],
    /// For legacy usage, this flag makes a missing decision count raise a usage diagnostic.
    /// A success without a count bills no decision: the plane states it unread (LEDGER_UNREAD).
    pub(crate) required: bool,
    /// The native-token rule: only the input and output tokens bill, each only as an exact
    /// non-negative integer; no decision count, no request fee and no floor. The first count (the
    /// total) bills nothing.
    pub(crate) native: bool,
    /// Under the native-token rule, the far end bills input tokens alone: its total is judged with
    /// its tokens (an exact integer equal to the input tokens), and its output tokens settle only
    /// as a stated zero.
    pub(crate) input_only: bool,
    /// For legacy usage: the far end may declare no decision count, stating its usage as tokens
    /// alone (its published usage declares only the input and output token counts). A success
    /// that states every token count and no decision count is that declared capability: it bills
    /// its tokens and states no gap. A success that states neither read no usage source the far
    /// end declares: its decision is stated unread (LEDGER_UNREAD).
    pub(crate) tokens_suffice: bool,
}
