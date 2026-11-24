#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Run: bash testing/conformance/test-sdk-verdict.sh
# Pure log fixtures: no SDK, network, Docker, or engine execution.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/third-party-lib.sh"
check() {
  local want=$1 status=$2 failures=$3 summary=$4 got=fail
  if printf '%s\n' "$summary" | tp_pytest_expect /dev/stdin "$status" "$failures"; then got=pass; fi
  [ "$got" = "$want" ] || { printf 'expected %s, got %s: status=%s %s\n' "$want" "$got" "$status" "$summary" >&2; exit 1; }
}
check pass 0 0 '==================== 20 passed in 1.00s ===================='
check pass 0 0 '==================== 20 passed in 62.50s (0:01:02) ===================='
check pass 1 20 '==================== 20 failed in 1.00s ===================='
check pass 1 20 '==================== 20 failed, 2 warnings in 62.50s (0:01:02) ===================='
check fail 0 20 '==================== 20 failed in 1.00s ===================='
check fail 2 20 '==================== 20 errors in 1.00s ===================='
check fail 1 20 '==================== 19 failed, 1 error in 1.00s ===================='
check fail 1 20 '==================== 19 failed, 1 skipped in 1.00s ===================='
check fail 1 20 '==================== 1 passed, 19 failed in 1.00s ===================='
check fail 1 20 '==================== 19 failed in 1.00s ===================='
check fail 1 20 '==================== 21 failed in 1.00s ===================='
check fail 5 20 '==================== no tests ran in 1.00s ===================='
check fail 2 20 'ImportError while loading conftest'
check fail 2 0 '==================== 20 passed in 1.00s ===================='
check fail 0 0 '==================== 19 passed, 1 skipped in 1.00s ===================='
check fail 0 0 '==================== 20 passed, 1 error in 1.00s ===================='
check fail 0 0 '==================== 20 passed, 1 xfailed in 1.00s ===================='
check fail 0 0 '==================== 20 passed, 1 xpassed in 1.00s ===================='
check fail 0 0 ''
check fail 0 0 $'==================== 20 passed in 1.00s ====================\n==================== 1 error in 1.00s ===================='
