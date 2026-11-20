#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# The third-party Jev assessment: mandu5/jevcompat with the official TypeSafe SDK case, run as its
# authors provide it against an actual busbar binary. Restored on 18 Nov 2026 (it was removed on
# 16 Nov in e1e8c6c with our own judges; a third party's suite is not ours to rewrite).
# The run itself is `busbar-conformance product suite decisions-jev` (example-private/busbar-release,
# crates/busbar-release-conformance): control (upstream's reference server), negative control
# (upstream's `choice-second` fault), then the subject with a key minted by its own admin API.
# No filter, no --no-sdk, no assertion edit, no normalizing proxy.
set -euo pipefail
#
# run.sh (shared CI, not edited here) hands a suite CONFORMANCE_OUT, BUSBAR_CHECKOUT (the assembled
# host) and BUSBAR_PIN (its sha). This launcher derives the rest from them, and stops with one line
# when a path is absent; nothing is defaulted around a missing binary or checkout:
#   BUSBAR_BIN    = $BUSBAR_CHECKOUT/target/release/busbar (the host's own release build)
#   BUSBAR_LABEL  = $BUSBAR_PIN
#   P             = the busbar-release checkout beside the host checkout
die() { echo "external-jev: $*" >&2; exit 2; }
: "${CONFORMANCE_OUT:?the evidence directory}" "${BUSBAR_CHECKOUT:?the assembled host checkout}"
: "${BUSBAR_PIN:?the assembled host sha}"
BUSBAR_BIN="${BUSBAR_BIN:-$BUSBAR_CHECKOUT/target/release/busbar}"
BUSBAR_LABEL="${BUSBAR_LABEL:-$BUSBAR_PIN}"
P="${P:-$(dirname "$BUSBAR_CHECKOUT")/busbar-release}"
[ -f "$BUSBAR_BIN" ] && [ -x "$BUSBAR_BIN" ] || die "the busbar binary under test is absent or not executable: $BUSBAR_BIN"
[ -d "$P" ] || die "the busbar-release checkout is absent: $P"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tool="${BUSBAR_CONFORMANCE_BIN:-busbar-conformance}"
exec "$tool" product suite decisions-jev --policy "$P" --bin "$BUSBAR_BIN" --label "$BUSBAR_LABEL" \
  --out "$CONFORMANCE_OUT" --plane "$here" --port-base "${CONFORMANCE_PORT_BASE:-18460}" \
  --tools "${BUSBAR_CONFORMANCE_TOOLS:-/opt/busbar-conformance}"
