//! Dialect-neutral usage extraction descriptors consumed by [`crate::reading`].

/// Usage parent object and `(member_name, pointer)` slots in settlement order:
/// slot 0 is the decision count or provider total; slots 1..=2 are input/output tokens.
pub(crate) struct Usage {
    pub(crate) parent: &'static [u8],
    pub(crate) counted: &'static [(&'static [u8], &'static str)],
    /// Legacy rule: missing decision count logs a diagnostic and reports `LEDGER_UNREAD`.
    pub(crate) required: bool,
    /// Native-token rule: only exact non-negative input/output tokens bill; slot 0 bills nothing.
    pub(crate) native: bool,
    /// Native input-only rule: total must equal input tokens and output tokens must settle as zero.
    pub(crate) input_only: bool,
    /// Legacy rule: if all token counts are present without a decision count, bill tokens with no gap.
    pub(crate) tokens_suffice: bool,
}
