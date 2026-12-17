#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Suite decisions-openai-sdk: Busbar's own check (ours), built from the official OpenAI SDK's own test of the Decisions API and run AS ITS
# AUTHORS PROVIDE IT from the CI job's staged openai-python bundle (busbar-release ci/instruments.tsv). Third-party suites are exempt
# from the no-Python rule only there; this launcher is never run on a developer's Mac.
#
# Judge: openai/openai-python v3.56.0 (de5720ee96e6b8da24a4b6116e92bb24adda70fd, Apache-2.0; Stainless), the SAME pin
#   plane-llm's llm-openai-sdk stages (testing/external-compatibility/roster.json `openai_python` here; judges.json there):
#   no second copy of the SDK. Its own
#     ./scripts/test tests/api_resources/test_decisions.py -rA
# exactly as upstream defines it: its two sessions (Pydantic v2, then scripts/test-pydantic-v1) are both read and counted,
# with TEST_API_BASE_URL at the address under test. The file (sha256
# 1a8f859704d9399c4f94da8fd48f5007ee3224f286a7f6688ad125ac4e566970, the same bytes at v3.56.0 and v3.57.0) holds 20 cases:
# 4 calls (create, create with all params, raw response, streaming response) in 2 sync and 3 async client modes. It was
# generated from the spec and asks predicate questions only: it checks that the answer parses as `Decision` in the SDK's
# loose and strict response-validation modes. It has no choice, score, refusal or error case. The create-with-all-params
# case sends prompt_cache_key, prompt_cache_options and safety_identifier, so it proves the relay passes them.
# The file is selected by argument, never by an edit. Its upstream is the SDK's own mock server: Steady at the revision
# scripts/steady/manifest.json pins (installed by the SDK's ./scripts/steady/install, which verifies it), serving the
# SDK's api_reference/openapi.transformed.yml after the hash check scripts/mock makes, so Steady also validates the
# request the engine sends upstream. The SDK sends a fixed `Authorization: Bearer My API Key` (tests/conftest.py), so the
# credential goes in through a harness proxy (the pinned nginx image) that rewrites Authorization to a caller key minted
# at run time (never printed or logged), granted exactly the decisions model the tests send (`allowed_decisions`).
# Three legs: CONTROL (the judge against its own Steady), NEGATIVE CONTROL (a peer answering 404 to every call, which must
# grade red), SUBJECT (the judge through the proxy to the engine, whose one provider, protocol openai-decisions, is that
# Steady behind a provider-side path map, below).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/third-party-lib.sh"
BUSBAR_BIN="${BUSBAR_BIN:-${BUSBAR_CHECKOUT:?the assembled host checkout}/target/release/busbar}"
tp_setup "${CONFORMANCE_SUITE:-decisions-openai-sdk}"

SDK="$TP_HOME/src/openai-python"
SDK=$(tp_source openai-python "$SDK" https://github.com/openai/openai-python de5720ee96e6b8da24a4b6116e92bb24adda70fd)
tp_uv openai-python
# the judge pins its interpreter in .python-version; that exact version is installed and no other is fetched
( cd "$SDK" && uv python install "$(cat .python-version)" ) > "$CONFORMANCE_OUT/interpreter-install.log" 2>&1
export UV_PYTHON_DOWNLOADS=never
# Steady: in the CI job's bundle it is staged with the SDK (busbar-release ci/instruments/steady-stage.sh runs the SDK's own
# ./scripts/steady/install at the pins of its scripts/steady/manifest.json, outside the forge's git rules, which refuse the
# clone the install makes), and the SDK's ./scripts/run-steady verifies it (source sha256, Deno archive and binary) before
# every start; nothing is fetched at run time. A bundle without it is refused; the conformance machine's clone installs it.
case $SDK in
  "${TP_INSTRUMENTS:-/opt/busbar-conformance}/openai-python/src")
    [ -d "$SDK/scripts/steady/.cache" ] || tp_die "Steady is not staged in the openai-python bundle (busbar-release ci/instruments/steady-stage.sh)";;
  *) ( cd "$SDK" && ./scripts/steady/install ) > "$CONFORMANCE_OUT/steady-install.log" 2>&1 || tp_die "the SDK's Steady did not install (log $CONFORMANCE_OUT/steady-install.log)";;
esac
DATA=$TP_PORT_BASE; ADMIN=$((TP_PORT_BASE + 1)); PROXY=$((TP_PORT_BASE + 10)); PEER=$((TP_PORT_BASE + 11)); MOCK=$((TP_PORT_BASE + 12))

# the judge file must be the audited bytes
R=tests/api_resources
JUDGE="$R/test_decisions.py"
have=$(sha256sum "$SDK/$JUDGE" | cut -d' ' -f1)
[ "$have" = 1a8f859704d9399c4f94da8fd48f5007ee3224f286a7f6688ad125ac4e566970 ] || tp_die "$JUDGE is not the audited file ($have)"

# scripts/mock's own steps on our port (it hard-codes 4010): the spec must match its generation metadata
SPEC="$SDK/api_reference/openapi.transformed.yml"
want=$(awk '$1 == "openapi_transformed_spec_hash:" { print $2; exit }' "$SDK/.castiron.stats.yml")
have=$(md5sum "$SPEC" | cut -d' ' -f1)
[ -n "$want" ] && [ "$want" = "$have" ] || tp_die "the SDK's spec does not match its generation metadata"
( cd "$SDK" && exec ./scripts/run-steady --host 127.0.0.1 -p "$MOCK" --validator-query-array-format=brackets \
  --validator-form-array-format=brackets --validator-query-object-format=brackets --validator-form-object-format=brackets \
  "$SPEC" ) > "$CONFORMANCE_OUT/steady.log" 2>&1 &
TP_PIDS="$TP_PIDS $!"
tp_wait_http "http://127.0.0.1:$MOCK/_x-steady/health" 120 || tp_die "the SDK's mock server did not come up (log $CONFORMANCE_OUT/steady.log)"

# Each failed pytest case must carry the marker emitted only by our 404 peer.
NEGATIVE_MARKER=decisions-sdk-negative-404
NEGATIVE_REPORT="$(cd "$TP_W" && pwd)/negative.xml"
PATH_MAP_NOTE='subject provider-side path map /v1->/ for the SDK mock'
leg() { # leg <name> <base url>: the judge's own command, one run
  local P F S T E rc=0 report_args=()
  if [ "$1" = negative ]; then
    rm -f -- "$NEGATIVE_REPORT"
    report_args=(--junitxml="$NEGATIVE_REPORT")
  fi
  ( cd "$SDK" && TEST_API_BASE_URL="$2" ./scripts/test "$JUDGE" -rA "${report_args[@]}" ) > "$CONFORMANCE_OUT/$1.log" 2>&1 || rc=$?
  read -r P F S T E N <<< "$(tp_pytest_count "$CONFORMANCE_OUT/$1.log")"
  tp_result "$1" "$P" "$((F + E))" "$T" "$CONFORMANCE_OUT/$1.log" "$PATH_MAP_NOTE"
  eval "$1_P=$P $1_F=$F $1_S=$S $1_T=$T $1_E=$E $1_N=$N $1_RC=$rc"
}

leg control "http://127.0.0.1:$MOCK"
tp_nginx_404 "$PEER" "$NEGATIVE_MARKER"
leg negative "http://127.0.0.1:$PEER/v1"

negative_404=0
if python3 -I - "$NEGATIVE_REPORT" "$NEGATIVE_MARKER" <<'PY_NEGATIVE'
import sys
import xml.etree.ElementTree as ET

try:
    cases = list(ET.parse(sys.argv[1]).iter("testcase"))
except (OSError, ET.ParseError) as error:
    print(f"negative control: could not read the judge report: {error}", file=sys.stderr)
    sys.exit(1)
# Async modes may put a wrapping exception in the summary and the SDK error in the traceback.
marker = sys.argv[2]
observed = 0
for case in cases:
    failures = case.findall("failure")
    if len(failures) == 1:
        failure = failures[0]
        if marker in failure.get("message", "") or marker in (failure.text or ""):
            observed += 1
if len(cases) != 20 or observed != 20:
    print(f"negative control: {observed} of {len(cases)} cases reported the 404 peer", file=sys.stderr)
    sys.exit(1)
PY_NEGATIVE
then
  negative_404=1
fi

# The model the tests send (the model= literal of the judge file, read from the pinned source: `model`).
MODELS=$(cd "$SDK" && grep -ohE 'model="[^"]+"' "$JUDGE" | sed -E 's/^model="([^"]+)"$/\1/' | sort -u)
[ "$(printf '%s\n' "$MODELS" | wc -l)" -eq 1 ] || tp_die "the judge file's model was not read as one name"
M=$MODELS
# PROVIDER-SIDE PATH MAP (as plane-llm's llm-openai-sdk, CF8-LLM-BASEURL-V1): the plane sends /v1/decisions under any
# base_url while the SDK's Steady serves its spec at the root, so the pinned nginx maps /v1/<path> to /<path> between
# the engine and Steady. Bodies, headers and answers pass unchanged; the client-facing subject is untouched. Disclosed
# with every result: "provider-side path map /v1->/ for the SDK mock".
MAPPED=$((TP_PORT_BASE + 13))
mconf="$TP_W/nginx-pathmap.conf"
cat > "$mconf" << EOF
worker_processes 1;
pid /tmp/nginx-decisions-sdk-map-$MAPPED.pid;
events { worker_connections 256; }
http {
  access_log off;
  client_max_body_size 64m;
  server {
    listen 127.0.0.1:$MAPPED;
    location /v1/ {
      proxy_pass http://127.0.0.1:$MOCK/;
      proxy_http_version 1.1;
      proxy_set_header Connection "";
      proxy_buffering off;
      proxy_request_buffering off;
      proxy_read_timeout 120s;
    }
    location / { return 404; }
  }
}
EOF
tp_nginx pathmap "$mconf"
tp_wait_http "http://127.0.0.1:$MAPPED/" 30 || tp_die "the provider-side path map did not come up"
tp_engine decisions "$DATA" "$ADMIN" \
  "openai-decisions:
  protocol: openai-decisions
  base_url: \"http://127.0.0.1:$MAPPED\"" \
  "providers:
  openai-decisions:
    api_key: none
decisions:
  insecure_transport: { accept: plaintext, reason: \"loopback conformance upstream\" }
  models:
    \"$M\":
      provider: openai-decisions"
KEY=$(tp_mint "$ADMIN" "{\"name\":\"conformance\",\"group\":\"conformance\",\"allowed_decisions\":[\"$M\"]}")
[ -n "$KEY" ] || tp_die "the admin API minted no caller key"
nconf="$TP_W/nginx-subject.conf"
( umask 077
  cat > "$nconf" << EOF
worker_processes 1;
pid /tmp/nginx-decisions-sdk-$PROXY.pid;
events { worker_connections 256; }
http {
  access_log off;
  client_max_body_size 64m;
  server {
    listen 127.0.0.1:$PROXY;
    location / {
      proxy_pass http://127.0.0.1:$DATA;
      proxy_http_version 1.1;
      proxy_set_header Host \$http_host;
      proxy_set_header Authorization "Bearer $KEY";
      proxy_set_header Connection "";
      proxy_buffering off;
      proxy_request_buffering off;
      proxy_read_timeout 120s;
    }
  }
}
EOF
)
tp_nginx subject "$nconf"
tp_wait_http "http://127.0.0.1:$PROXY/" 30 || tp_die "the harness proxy did not come up"
leg subject "http://127.0.0.1:$PROXY/v1"
docker logs "tp-engine-decisions-$DATA" > "$CONFORMANCE_OUT/engine.log" 2>&1 || true
if printf '%s\n' "$KEY" | grep -rqF -f - "$CONFORMANCE_OUT"/*.log 2> /dev/null; then
  rm -f "$CONFORMANCE_OUT"/*.log
  tp_die "the caller key appears in a log"
fi

# The gate's report: the subject's counts and both controls, from the SDK's own pytest summary lines.
tp_report pytest "$CONFORMANCE_OUT" openai/openai-python v3.56.0 de5720ee96e6b8da24a4b6116e92bb24adda70fd 20 \
  "$CONFORMANCE_OUT/control.log" "$control_RC" "$CONFORMANCE_OUT/negative.log" "$negative_RC" "$negative_404" \
  "$CONFORMANCE_OUT/subject.log"

# Published as run: 20 cases in every session the judge's script printed (Pydantic v2, then Pydantic v1; it stops at its
# first red session): control all passed, negative all failed, subject passed/failed/total over the same sessions as
# the control. A red is a NEEDS row for DD-1. The report is the evidence and judges the controls per session (the
# Rust report's own rule): no report, no pass; and the subject must have run as many sessions as the control.
report="$CONFORMANCE_OUT/report.json"
if [ ! -s "$report" ]; then
  tp_verdict fail true "no report.json written, so no evidence for a verdict; $PATH_MAP_NOTE"
elif [ "$control_RC" -ne 0 ] || [ "$control_N" -lt 1 ] || [ "$control_P" -ne $((20 * control_N)) ] || [ "$control_T" -ne $((20 * control_N)) ] \
  || [ "$control_F" -ne 0 ] || [ "$control_S" -ne 0 ] || [ "$control_E" -ne 0 ] \
  || ! grep -qF '"controls":{"control":"pass",' "$report"; then
  tp_verdict fail true "control: $control_P of $control_T passed ($control_F failed, $control_S skipped, $control_E errors), judge exit $control_RC, report control per session as judged; $PATH_MAP_NOTE"
# Pytest exits 1 when tests ran and some failed.
elif [ "$negative_RC" -ne 1 ] || [ "$negative_N" -lt 1 ] || [ "$negative_F" -ne $((20 * negative_N)) ] || [ "$negative_T" -ne $((20 * negative_N)) ] \
  || [ "$negative_P" -ne 0 ] || [ "$negative_S" -ne 0 ] || [ "$negative_E" -ne 0 ] || [ "$negative_404" -ne 1 ] \
  || ! grep -qF '"negative_control":"graded-red",' "$report"; then
  tp_verdict fail true "negative control: $negative_F of $negative_T failed ($negative_P passed, $negative_S skipped, $negative_E errors), all cases saw the 404 peer=$negative_404, judge exit $negative_RC, report negative control per session as judged; $PATH_MAP_NOTE"
elif [ "$subject_RC" -ne 0 ] || [ "$subject_P" -ne "$control_T" ] || [ "$subject_T" -ne "$control_T" ] \
  || [ "$subject_F" -ne 0 ] || [ "$subject_S" -ne 0 ] || [ "$subject_E" -ne 0 ] || [ "$subject_N" -ne "$control_N" ]; then
  tp_verdict fail true "subject: $subject_P of $subject_T passed in $subject_N of $control_N sessions ($subject_F failed, $subject_S skipped, $subject_E errors), judge exit $subject_RC; $PATH_MAP_NOTE"
else
  tp_verdict pass true "subject $subject_P of $subject_T passed; $PATH_MAP_NOTE"
fi
echo "JUDGE-DONE $TP_SUITE subject=$subject_P/$subject_T control=$control_P/$control_T log=$CONFORMANCE_OUT/subject.log note=$PATH_MAP_NOTE"
