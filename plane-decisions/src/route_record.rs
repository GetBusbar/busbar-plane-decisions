// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The record every route states (plane kind, route record): what the key is judged against,
//! whether money moves, whether the route keeps state per caller. Every field is stated for every
//! route; nothing is a default. Core refuses a plane whose route leaves one out, so a route cannot
//! be declared without its admission.
//!
//! Core judges both decision and catalog requests against the caller's grant. Decision
//! calls open a billable unit. Model listings use the same walk without opening a unit.
//! Neither admission stores state per caller.

/// `D_ROUTE_ADMISSION`: four little-endian words (route, scope, money, callers), then the walk
/// kind as text.
pub(crate) const D_ROUTE_ADMISSION: u16 = 0x019A;

const SCOPE_WALK: u32 = 2;
const MONEY_NONE: u32 = 1;
const MONEY_UNIT: u32 = 2;
const CALLERS_SHARED: u32 = 1;

/// One route's admission: judged under `kind` in core's walk, callers shared, with a unit or none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Admission {
    kind: &'static str,
    money: u32,
}

impl Admission {
    /// A principal's request that core's walk judges under `kind` and that opens a unit.
    pub(crate) const fn walk(kind: &'static str) -> Self {
        Self {
            kind,
            money: MONEY_UNIT,
        }
    }

    /// A listing core answers with `render` over the members the caller's grant reaches under
    /// `kind`: judged in core's walk, no unit and no money.
    pub(crate) const fn listing(kind: &'static str) -> Self {
        Self {
            kind,
            money: MONEY_NONE,
        }
    }

    /// The body of this route's `D_ROUTE_ADMISSION` item.
    pub(crate) fn item(&self, route: u32) -> Vec<u8> {
        let mut body = Vec::with_capacity(16 + self.kind.len());
        for word in [route, SCOPE_WALK, self.money, CALLERS_SHARED] {
            body.extend_from_slice(&word.to_le_bytes());
        }
        body.extend_from_slice(self.kind.as_bytes());
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_admission_item_is_four_words_and_the_walk_kind() {
        let body = Admission::walk("pool").item(7);
        assert_eq!(&body[..4], &7u32.to_le_bytes());
        assert_eq!(&body[4..8], &SCOPE_WALK.to_le_bytes());
        assert_eq!(&body[8..12], &MONEY_UNIT.to_le_bytes());
        assert_eq!(&body[12..16], &CALLERS_SHARED.to_le_bytes());
        assert_eq!(&body[16..], b"pool");
    }
}
