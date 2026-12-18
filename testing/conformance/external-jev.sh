#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Third-party Jev assessment: mandu5/jevcompat (staged by busbar-release ci/instruments/jevcompat-stage.sh), run as its
# authors provide it by `busbar-conformance product suite decisions-jev`. The evidence-directory lock, the kit's
# report and the registered verdict.json are written by the Rust tool `conformance_report jev-run`, not here.
# run.sh hands CONFORMANCE_OUT, BUSBAR_CHECKOUT, BUSBAR_PIN; nothing is defaulted around a missing path.
set -euo pipefail
die() { echo "external-jev: $*" >&2; exit 2; }
: "${CONFORMANCE_OUT:?the evidence directory}" "${BUSBAR_CHECKOUT:?the assembled host checkout}" "${BUSBAR_PIN:?the assembled host sha}"
bin="${BUSBAR_CONFORMANCE_SUBJECT:-${BUSBAR_BIN:-$BUSBAR_CHECKOUT/target/release/busbar}}"; P="${P:-$(dirname "$BUSBAR_CHECKOUT")/busbar-release}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
[ -x "$bin" ] || die "the busbar binary under test is absent or not executable: $bin"; [ -d "$P" ] || die "the busbar-release checkout is absent: $P"
tool="${BUSBAR_CONFORMANCE_BIN:-$(command -v busbar-conformance || true)}"; tool="${tool:-${CARGO_HOME:-$HOME/.cargo}/bin/busbar-conformance}"
[ -x "$tool" ] || die "busbar-conformance is on neither PATH nor \$CARGO_HOME/bin"
run=("${CONFORMANCE_REPORT_BIN:-}"); [ -n "${run[0]}" ] || run=("${BUSBAR_CARGO:-cargo}" run --locked -q -p busbar-plane-decisions-plugin --example conformance_report --)
cd "$here" && exec "${run[@]}" jev-run "$CONFORMANCE_OUT" -- "$tool" product suite decisions-jev --policy "$P" --bin "$bin" \
  --label "${BUSBAR_LABEL:-$BUSBAR_PIN}" --out "$CONFORMANCE_OUT" --plane "$here" --port-base "${CONFORMANCE_PORT_BASE:-18460}" \
  --tools "${BUSBAR_CONFORMANCE_TOOLS:-/opt/busbar-conformance}"
