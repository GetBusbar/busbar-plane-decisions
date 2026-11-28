// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The generic ledger record (SDK rc.2, owner final): each `LEDGER` row is this request's total so far for one
//! thing, in millionths (1 token, 1 request = 1_000_000). Core keeps the latest row per (request, thing) and
//! bills the last one, so a correction is a lower total and stating a total twice changes nothing. The words
//! are the engine's (`busbar_plugin_sdk::records::{tag, ledger}`, `Writer::put_ledger`, `Describe::ledger`);
//! the tests read rows back with the engine's layout here.

pub(crate) use busbar_plugin_sdk::records::ledger::{LU_TRUNCATED, LU_UNREADABLE, MICROS};

#[cfg(test)]
pub(crate) use busbar_plugin_sdk::records::ledger::{valid_thing, LD_PRICE_OPTIONAL};
#[cfg(test)]
pub(crate) use busbar_plugin_sdk::records::tag::{D_LEDGER, D_LEDGER_SUM, LEDGER, LEDGER_UNREAD};

/// A `LEDGER` row body read back as (thing, total_micros); `None` when it is not one.
#[cfg(test)]
pub(crate) fn row(body: &[u8]) -> Option<(&str, u64)> {
    let total = u64::from_le_bytes(body.get(..8)?.try_into().ok()?);
    let thing = core::str::from_utf8(&body[8..]).ok()?;
    valid_thing(thing).then_some((thing, total))
}

/// A `D_LEDGER` body read back as (thing, flags).
#[cfg(test)]
pub(crate) fn decl(body: &[u8]) -> Option<(&str, u32)> {
    let flags = u32::from_le_bytes(body.get(..4)?.try_into().ok()?);
    if body.get(4..8)? != [0u8; 4] {
        return None;
    }
    let thing = core::str::from_utf8(&body[8..]).ok()?;
    valid_thing(thing).then_some((thing, flags))
}
