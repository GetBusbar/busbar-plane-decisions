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
: "${CONFORMANCE_OUT:?the evidence directory}"
out="$CONFORMANCE_OUT"
# Test the final entry itself, including when the caller appends a slash or /.
while [[ "$out" == ?*/ || "$out" == */. ]]; do
  out="${out%/*}"
  out="${out:-/}"
done
[ ! -L "$out" ] || die "the evidence directory is a symbolic link: $out"

: "${BUSBAR_CHECKOUT:?the assembled host checkout}"
: "${BUSBAR_PIN:?the assembled host sha}"
BUSBAR_BIN="${BUSBAR_BIN:-$BUSBAR_CHECKOUT/target/release/busbar}"
BUSBAR_LABEL="${BUSBAR_LABEL:-$BUSBAR_PIN}"
P="${P:-$(dirname "$BUSBAR_CHECKOUT")/busbar-release}"
[ -f "$BUSBAR_BIN" ] && [ -x "$BUSBAR_BIN" ] || die "the busbar binary under test is absent or not executable: $BUSBAR_BIN"
[ -d "$P" ] || die "the busbar-release checkout is absent: $P"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# busbar-conformance: the gate installs it in $CARGO_HOME/bin, which a suite's PATH need not carry.
tool="${BUSBAR_CONFORMANCE_BIN:-}"
[ -n "$tool" ] || tool="$(command -v busbar-conformance || true)"
if [ -z "$tool" ]; then
  for d in "${CARGO_HOME:-}" "${HOME:-}/.cargo"; do
    if [ -n "$d" ] && [ -x "$d/bin/busbar-conformance" ]; then tool="$d/bin/busbar-conformance"; break; fi
  done
fi
[ -n "$tool" ] || die "busbar-conformance is on neither PATH nor \$CARGO_HOME/bin"
rm -f -- "$out/report.json"

mkdir -p -- "$out" || die "could not create the evidence directory"
# Direct runs can reuse this directory. Own it until the verdict has been written.
exec 7<"$out"
python3 -I - "$out" <<'PY'
import fcntl
import os
import sys


def clear_verdict(directory):
    try:
        os.unlink("verdict.json", dir_fd=directory)
    except FileNotFoundError:
        pass


try:
    fcntl.flock(7, fcntl.LOCK_EX | fcntl.LOCK_NB)
    if not os.path.samestat(os.lstat(sys.argv[1]), os.fstat(7)):
        raise OSError("the evidence directory changed before cleanup")
    clear_verdict(7)
    try:
        suite = os.open("decisions-jev", os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=7)
    except FileNotFoundError:
        sys.exit(0)
    try:
        clear_verdict(suite)
    finally:
        os.close(suite)
except OSError as error:
    print(f"external-jev: could not prepare the evidence directory: {error}", file=sys.stderr)
    sys.exit(2)
PY

rc=0
"$tool" product suite decisions-jev --policy "$P" --bin "$BUSBAR_BIN" --label "$BUSBAR_LABEL" \
  --out "$out" --plane "$here" --port-base "${CONFORMANCE_PORT_BASE:-18460}" \
  --tools "${BUSBAR_CONFORMANCE_TOOLS:-/opt/busbar-conformance}" 7>&- || rc=$?

# $CONFORMANCE_OUT/report.json (busbar.conformance.report/1) for the gate: jevcompat's own subject results,
# the product tool's controls (plane-decisions-plugin/examples/conformance_report). When the judge's output
# cannot be read no report is written and the row is not-run.
if [ -n "${CONFORMANCE_REPORT_BIN:-}" ]; then
  "$CONFORMANCE_REPORT_BIN" jev "$out" "$out/decisions-jev" 7>&- || echo "external-jev: no report.json written" >&2
else
  (cd "$here" && "${BUSBAR_CARGO:-cargo}" run --locked -q -p busbar-plane-decisions-plugin --example conformance_report -- \
    jev "$out" "$out/decisions-jev") 7>&- || echo "external-jev: no report.json written" >&2
fi

# Read the product tool's result, leaving its evidence in the suite directory.
python3 -I - "$rc" <<'PY'
import json
import os
import stat
import sys

rc = int(sys.argv[1])
MAX_VERDICT_BYTES = 1024 * 1024


def read_product_verdict():
    suite = os.open("decisions-jev", os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=7)
    try:
        fd = os.open("verdict.json", os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=suite)
    finally:
        os.close(suite)
    with os.fdopen(fd, "rb") as stream:
        if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
            raise ValueError("expected a regular verdict file")
        payload = stream.read(MAX_VERDICT_BYTES + 1)
        if len(payload) > MAX_VERDICT_BYTES:
            raise ValueError(f"product verdict exceeds the {MAX_VERDICT_BYTES}-byte limit")
        return json.loads(payload.decode("utf-8"))


def translate(verdict, command_exit):
    if not isinstance(verdict, dict):
        raise ValueError("expected a JSON object")
    if verdict.get("schema") != "busbar.conformance.verdict/2":
        raise ValueError("expected busbar.conformance.verdict/2")
    if verdict.get("suite") != "decisions-jev":
        raise ValueError("expected suite decisions-jev")
    status, reason = verdict.get("status"), verdict.get("reason")
    if status not in ("pass", "partial", "failed", "not-run"):
        raise ValueError("expected status pass, partial, failed or not-run")
    if not isinstance(reason, str) or (status != "pass" and not reason.strip()):
        raise ValueError(f"expected a reason for {status}")
    if status == "pass":
        if command_exit:
            raise ValueError(f"the verdict says pass but the product command exited {command_exit}")
        return "pass", reason
    return ("not-run" if status == "not-run" else "fail"), reason


try:
    status, reason = translate(read_product_verdict(), rc)
except FileNotFoundError:
    status, reason = "fail", f"decisions-jev/verdict.json: no verdict file (product command exit {rc})"
except (OSError, ValueError, RecursionError) as error:
    status, reason = "fail", f"decisions-jev/verdict.json: {error}"

verdict = {
    "schema": "busbar.conformance.verdict/1",
    "suite": "jev",
    "status": status,
    "armed": status != "not-run",
    "reason": reason,
}
try:
    fd = os.open("verdict.json", os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o666, dir_fd=7)
    with os.fdopen(fd, "w", encoding="utf-8") as stream:
        stream.write(json.dumps(verdict) + "\n")
except OSError as error:
    print(f"external-jev: could not write verdict.json: {error}", file=sys.stderr)
    sys.exit(2)
sys.exit(rc or (0 if status == "pass" else 1))
PY
