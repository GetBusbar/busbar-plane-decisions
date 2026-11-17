// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Explicit per-route admission records. Core rejects any route without an admission declaration;
//! decision routes open a billable unit, while catalog listings share the walk with no unit.

use busbar_plugin_sdk::typed::plane::Items;
use busbar_plugin_sdk::typed::Describe;

const SCOPE_WALK: u32 = 2;
const MONEY_NONE: u32 = 1;
const MONEY_UNIT: u32 = 2;
const CALLERS_SHARED: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Admission {
    kind: &'static str,
    money: u32,
}

impl Admission {
    pub(crate) const fn walk(kind: &'static str) -> Self {
        Self {
            kind,
            money: MONEY_UNIT,
        }
    }

    pub(crate) const fn listing(kind: &'static str) -> Self {
        Self {
            kind,
            money: MONEY_NONE,
        }
    }

    pub(crate) fn state(&self, d: &mut Describe<'_>, route: u32) {
        d.route_admission(route, SCOPE_WALK, self.money, CALLERS_SHARED, self.kind);
    }
}
