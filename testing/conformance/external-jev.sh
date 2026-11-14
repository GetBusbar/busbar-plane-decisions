#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Separate external API assessment; not the internal engineering/admission suite.
set -euo pipefail
: "${CONFORMANCE_OUT:?}" "${BUSBAR_CHECKOUT:?}" "${BUSBAR_PIN:?}" "${CARGO_TARGET_DIR:?}" "${TMPDIR:?}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$here"
work="$(mktemp -d "$TMPDIR/external-jev.XXXXXX")"
target="$CARGO_TARGET_DIR/$(basename "$work")"
cleanup() {
  python3 -I - "$work" "$target" <<'PY'
from pathlib import Path
import shutil, sys
for name in sys.argv[1:]:
    path = Path(name)
    if path.exists():
        shutil.rmtree(path)
PY
}
trap 'cleanup || exit 1' EXIT
python3 -I -B "$here/testing/external-compatibility/jevcompat.py" \
  --checkout "$BUSBAR_CHECKOUT" --host-pin "$BUSBAR_PIN" --out "$CONFORMANCE_OUT" \
  --work "$work" --target "$target"
