#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The `jev` conformance suite (busbar conformance/registry.toml `jev`): one command, four judged legs,
# one verdict. Ported from busbar's retired Rust rig (xtask/src/conformance_record/jev.rs, deleted
# with the gate machinery in busbar dd677873c4); its checks and bytes are that rig's, judged by
# testing/jev-conformance/judge.py.
#
#   judge-regressions the judge's own regression tests (testing/jev-conformance/test_judge.py).
#   battery           this plane's own tests (`cargo test -p busbar-plane-decisions`): the codec, the
#                     PII witness and the door. A battery that passes zero tests is red.
#   control           the jev reference relay (testing/jev-conformance/reference_relay.py): every
#                     wire check must pass against a relay that keeps the plane's rules.
#   negative control  the reference relay with one deliberate deviation at a time: every deviation
#                     must turn the wire check it breaks red.
#
# The served subject (`judge.py subject <out> <busbar>`: core's busbar with this plane packed and
# dropped into plugins.dir, booted on loopback three times; every wire check plus the ledger, audit
# and Teller-step gating checks) is NOT run here; it is a qa.yml case, for two reasons:
#   - this pipeline can load the plane only unsigned (plugins.trust.allow_unsigned), so core treats it
#     as third-party and refuses it the first-party provider-egress grant every relay needs (SSB r3
#     OQ5: core does not relax that grant for planes), and no boot admits the plane;
#   - its gating checks judge core's ledger, audit, key scope (allowed_pools), group limits and
#     routing cooldown, which are core's (owner Q2: core-owned cells go to qa.yml).
# judge.py keeps the subject mode, unchanged, for qa.yml to run against a first-party-signed plane.
#
# Run by the conformance job with CONFORMANCE_OUT set. `pass` only when every leg passed.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$here" || exit 2
: "${CONFORMANCE_OUT:?}"
out="$CONFORMANCE_OUT"; mkdir -p "$out"
target="${CARGO_TARGET_DIR:-$here/target}"
judge="$here/testing/jev-conformance/judge.py"

say() { printf 'jev: %s\n' "$*" >&2; }
# The negative controls the verdict's plan counts: reference_relay.BREAKS, read where it is defined.
breaks="$(python3 -I -B -c 'import sys; sys.path.insert(0, sys.argv[1]); import reference_relay; print(len(reference_relay.BREAKS))' "$here/testing/jev-conformance" 2>/dev/null || echo "?")"
failed=""

verdict() { # <status> <reason>
  python3 -I - "$out/verdict.json" "$1" "$2" "$breaks" <<'PY'
import json, sys
path, status, reason, breaks = sys.argv[1:5]
json.dump({"suite": "jev", "status": status, "armed": True, "standard": "jev decision plane",
           "plan": f"judge regressions + plane battery + reference-relay control + {breaks} broken-relay negative controls "
                   "(the served subject on busbar, with the ledger, audit and Teller-step gating checks, is a qa.yml case)",
           "reason": reason}, open(path, "w"))
PY
}

leg() { # <name> <command...>: run, tee to $out/<name>.log, record failure
  local name="$1"; shift
  say "== $name"
  if "$@" >"$out/$name.log" 2>&1; then say "$name: pass"; tail -1 "$out/$name.log" >&2; else
    say "$name: FAIL (tail of $name.log follows)"; tail -40 "$out/$name.log" >&2; failed="$failed $name"; fi
}

battery() {
  cargo test --locked -p busbar-plane-decisions --target-dir "$target" 2>&1 | tee "$out/battery.out"
  local rc="${PIPESTATUS[0]}"
  [ "$rc" -eq 0 ] || return "$rc"
  local n
  n="$(sed -nE 's/^test result: ok\. ([0-9]+) passed.*/\1/p' "$out/battery.out" | awk '{s+=$1} END {print s+0}')"
  echo "battery: $n test(s) passed"
  [ "$n" -gt 0 ] || { echo "battery: cargo test passed 0 tests; a battery that selects nothing proves nothing"; return 1; }
}

leg judge-regressions python3 -I -B "$here/testing/jev-conformance/test_judge.py"
leg battery battery
leg control python3 -I "$judge" control "$out/control"
leg negative-control python3 -I "$judge" negative "$out/negative"

if [ -z "$failed" ]; then
  # A pass whose verdict was not written is no pass: the harness would read none, or a stale one.
  verdict pass "every leg passed (judge regressions, battery, control, negative control)" || exit 1
  exit 0
fi
verdict fail "legs failed:$failed (logs in the check output)"; exit 1
