//! Where a dialect's answer states what it bills: the IR's usage fact. Each dialect states its own
//! [`Usage`] (its parent member, its counts and the billing rule they follow); the plane's reading
//! of an answer ([`crate::reading`]) reads it through the registry, naming no dialect.

/// Where a dialect's answer states its counts: the top-level member holding them, and the members
/// under it, `(name, pointer)`, in the reading's order (decision, input tokens, output tokens).
pub(crate) struct Usage {
    pub(crate) parent: &'static [u8],
    pub(crate) counted: &'static [(&'static [u8], &'static str)],
    /// For legacy usage, this flag makes a missing decision count raise a usage diagnostic.
    /// A success without a count still bills the one-decision floor.
    pub(crate) required: bool,
    /// The native-token rule: only the input and output tokens bill, each only as an exact
    /// non-negative integer; no decision count, no request fee and no floor. The first count (the
    /// total) bills nothing.
    pub(crate) native: bool,
    /// Under the native-token rule, the far end bills input tokens alone: its total is judged with
    /// its tokens (an exact integer equal to the input tokens), and its output tokens settle only
    /// as a stated zero.
    pub(crate) input_only: bool,
}
