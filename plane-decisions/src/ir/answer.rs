//! Dialect-neutral response delivery mode (direct relay vs. full-body translation).

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Answer {
    /// Buffer up to [`crate::ir::decision::REPLY_LIMIT`] and translate; refuse unreadable counts
    /// instead of falling back to a floor.
    pub(crate) rendered: bool,
    /// Forward the upstream `Retry-After` header on relayed responses.
    pub(crate) relays_wait: bool,
}

impl Answer {
    pub(crate) const RELAYED: Self = Self {
        rendered: false,
        relays_wait: false,
    };
}
