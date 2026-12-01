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

use busbar_plugin_sdk::typed::plane::Items;
use busbar_plugin_sdk::typed::Describe;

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

    /// State this admission as `route`'s D_ROUTE_ADMISSION item.
    pub(crate) fn state(&self, d: &mut Describe<'_>, route: u32) {
        d.route_admission(route, SCOPE_WALK, self.money, CALLERS_SHARED, self.kind);
    }
}
