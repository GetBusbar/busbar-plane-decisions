//! How the core carries a member's answer to the caller, as the member's dialect states it
//! ([`crate::dialect::answer`]). It names no dialect.

/// What a member's dialect asks of the core for its answer: relayed as it came, or read whole
/// and rendered for the caller.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Answer {
    /// The answer is read whole (at most [`crate::ir::decision::REPLY_LIMIT`] bytes) and the
    /// caller's answer is rendered from it ([`crate::dialect::read_answer`]): its head is not
    /// relayed, its wait (`Retry-After`) is kept for the rendered answer, and a present
    /// unreadable count in it is refused, never replaced by a floor.
    pub(crate) rendered: bool,
    /// A relayed head carries the far end's wait (`Retry-After`) to the caller.
    pub(crate) relays_wait: bool,
}

impl Answer {
    /// The answer relayed as it came, its head without the far end's wait.
    pub(crate) const RELAYED: Self = Self {
        rendered: false,
        relays_wait: false,
    };
}
