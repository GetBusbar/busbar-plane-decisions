#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
scratch="$(mktemp -d "${TMPDIR:-/tmp}/external-jev-selftest.XXXXXX")"
trap 'rm -rf -- "$scratch"' EXIT
export CONFORMANCE_OUT="$scratch/out" BUSBAR_CHECKOUT="$scratch" BUSBAR_PIN=test-pin
export BUSBAR_BIN="$scratch/product" P="$scratch" BUSBAR_CONFORMANCE_BIN="$scratch/product"
# The report writer is built and tested by plane-decisions-plugin/tests/third_party_reports.rs.
export CONFORMANCE_REPORT_BIN=true
unset PRODUCT_DIR_LINK PLUGIN_VERDICT_LINK PRODUCT_VERDICT_SIZE

cat > "$BUSBAR_CONFORMANCE_BIN" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[[ "$1 $2 $3" == "product suite decisions-jev" ]]
shift 3
while [ "$1" != --out ]; do shift 2; done
if [ -n "${PRODUCT_DIR_LINK:-}" ]; then
  ln -s -- "$PRODUCT_DIR_LINK" "$2/decisions-jev"
elif [ -n "$PRODUCT_VERDICT" ]; then
  mkdir -p -- "$2/decisions-jev"
  printf '%s\n' "$PRODUCT_VERDICT" > "$2/decisions-jev/verdict.json"
  if [ -n "${PRODUCT_VERDICT_SIZE:-}" ]; then
    python3 -I - "$2/decisions-jev/verdict.json" "$PRODUCT_VERDICT_SIZE" <<'PY_SIZE'
import sys
from pathlib import Path
path = Path(sys.argv[1])
with path.open("ab") as stream:
    stream.write(b" " * (int(sys.argv[2]) - stream.tell()))
PY_SIZE
  fi
fi
if [ -n "${PLUGIN_VERDICT_LINK:-}" ]; then
  ln -s -- "$PLUGIN_VERDICT_LINK" "$2/verdict.json"
fi
exit "$PRODUCT_EXIT"
SH
chmod +x "$BUSBAR_CONFORMANCE_BIN"

check() {
  local payload="$1" product_exit="$2" expected_exit="$3" status="$4" reason="$5" actual_exit=0
  PRODUCT_VERDICT="$payload" PRODUCT_EXIT="$product_exit" \
    bash "$here/external-jev.sh" || actual_exit=$?
  if [ "$actual_exit" -ne "$expected_exit" ]; then
    printf 'expected exit %s, got %s for %s\n' "$expected_exit" "$actual_exit" "$payload" >&2
    return 1
  fi
  python3 -I - "$CONFORMANCE_OUT" "$status" "$reason" "$payload" <<'PY'
import json
import os
import sys
from pathlib import Path

out, status, reason, payload = sys.argv[1:]
root = Path(out)
verdict = json.loads((root / "verdict.json").read_text(encoding="utf-8"))
assert verdict.pop("schema") == "busbar.conformance.verdict/1", verdict
assert verdict.pop("suite") == "jev", verdict
assert verdict.pop("status") == status, verdict
assert verdict.pop("armed") is (status != "not-run"), verdict
assert reason in verdict.pop("reason"), verdict
assert not verdict, verdict
product = root / "decisions-jev" / "verdict.json"
if payload and "PRODUCT_VERDICT_SIZE" in os.environ:
    assert product.stat().st_size == int(os.environ["PRODUCT_VERDICT_SIZE"])
elif payload:
    assert product.read_text(encoding="utf-8") == payload + "\n"
else:
    assert not product.exists(), product
PY
}

v2='{"schema":"busbar.conformance.verdict/2","suite":"decisions-jev"'
pass="$v2,\"status\":\"pass\",\"reason\":\"\",\"counts\":{\"total\":24}}"
check "$pass" 0 0 pass ""
PRODUCT_VERDICT_SIZE=1048576 check "$pass" 0 0 pass ""
PRODUCT_VERDICT_SIZE=1048577 check "$pass" 0 1 fail "exceeds the 1048576-byte limit"
check "$pass" 7 7 fail "the product command exited 7"
check "$v2,\"status\":\"partial\",\"reason\":\"first: http.models\"}" 1 1 fail "first: http.models"
check "$v2,\"status\":\"failed\",\"reason\":\"the control leg failed\"}" 0 1 fail "the control leg failed"
check "$v2,\"status\":\"not-run\",\"reason\":\"suite disabled\"}" 0 1 not-run "suite disabled"
check "$v2,\"status\":\"not-run\",\"reason\":\" \"}" 1 1 fail "expected a reason for not-run"
check "$v2,\"status\":\"unknown\",\"reason\":\"\"}" 0 1 fail "expected status"
check "${pass/decisions-jev/wrong-suite}" 0 1 fail "expected suite decisions-jev"
check "${pass/verdict\/2/verdict\/1}" 0 1 fail "expected busbar.conformance.verdict/2"
check '{' 0 1 fail "decisions-jev/verdict.json"
check "$pass" 0 0 pass ""
check "" 0 1 fail "no verdict file"

# A reused directory may contain links to evidence outside the wrapper's output.
mkdir "$scratch/caller"
printf '%s\n' "$pass" > "$scratch/caller/verdict.json"
caller_verdict="$scratch/caller/verdict.json"
rm -- "$CONFORMANCE_OUT/verdict.json"
ln -s -- "$caller_verdict" "$CONFORMANCE_OUT/.jev.lock"
ln -s -- "$caller_verdict" "$CONFORMANCE_OUT/verdict.json"
check "$pass" 0 0 pass ""
[ "$(cat "$caller_verdict")" = "$pass" ]
[ ! -L "$CONFORMANCE_OUT/verdict.json" ]

expect_refusal() {
  local actual_exit=0
  PRODUCT_VERDICT="$pass" PRODUCT_EXIT=0 bash "$here/external-jev.sh" || actual_exit=$?
  [ "$actual_exit" -eq 2 ]
  [ "$(cat "$caller_verdict")" = "$pass" ]
}

untouched="$scratch/untouched"
mkdir -p "$untouched/decisions-jev"
printf '%s\n' "previous registered verdict" > "$untouched/verdict.json"
printf '%s\n' "previous product verdict" > "$untouched/decisions-jev/verdict.json"
# Another caller owns the evidence directory before the wrapper starts.
(
  exec 8<"$untouched"
  python3 -I -c 'import fcntl; fcntl.flock(8, fcntl.LOCK_EX | fcntl.LOCK_NB)'
  CONFORMANCE_OUT="$untouched" expect_refusal
)
[ "$(cat "$untouched/verdict.json")" = "previous registered verdict" ]
[ "$(cat "$untouched/decisions-jev/verdict.json")" = "previous product verdict" ]

ln -s -- "$untouched" "$scratch/linked-output"
CONFORMANCE_OUT="$scratch/linked-output/.//" expect_refusal
[ "$(cat "$untouched/verdict.json")" = "previous registered verdict" ]
[ "$(cat "$untouched/decisions-jev/verdict.json")" = "previous product verdict" ]

CONFORMANCE_OUT="$untouched" BUSBAR_BIN="$scratch/missing-busbar" expect_refusal
[ "$(cat "$untouched/verdict.json")" = "previous registered verdict" ]
[ "$(cat "$untouched/decisions-jev/verdict.json")" = "previous product verdict" ]

export CONFORMANCE_OUT="$scratch/linked-suite"
mkdir "$CONFORMANCE_OUT"
ln -s -- "$scratch/caller" "$CONFORMANCE_OUT/decisions-jev"
expect_refusal

export CONFORMANCE_OUT="$scratch/redirected-suite"
PRODUCT_DIR_LINK="$scratch/caller" check "$pass" 0 1 fail "decisions-jev/verdict.json"
[ "$(cat "$caller_verdict")" = "$pass" ]

export CONFORMANCE_OUT="$scratch/linked-plugin-verdict"
PLUGIN_VERDICT_LINK="$caller_verdict" expect_refusal
