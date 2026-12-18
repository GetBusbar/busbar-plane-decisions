#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Shared steps of the third-party judge launchers (a copy of the steps plane-llm uses; here third-party-openai-sdk.sh;
# plane-llm: third-party-anthropic.sh, third-party-cohere.sh, third-party-realtime.sh): they run on the conformance build machine (line `conf`, /srv/eb/conformance),
# where a third party's suite runs AS ITS AUTHORS PROVIDE IT. Nothing here edits a judge: a launcher
# stages the pinned source, boots the binary under test, and gives the judge an address and a key.
#
# Env (all launchers): CONFORMANCE_OUT  an empty directory for the evidence and verdict.json
#                      BUSBAR_BIN       the engine release binary under test (an absolute path)
#                      TP_HOME          staged judges (default /srv/eb/conformance/judges)
#                      TP_PORT_BASE     first of the loopback ports one launcher uses (default 18480)
# The mounted release binary runs on its release glibc base, on the host network.
# Secrets (admin token, caller key) are made here, kept in mode-600 files, never printed; the signing key goes to the engine through its environment only.
set -euo pipefail

TP_HOME="${TP_HOME:-/srv/eb/conformance/judges}"
TP_PORT_BASE="${TP_PORT_BASE:-18480}"
# The release Dockerfile pins this multi-architecture glibc base; the TLS suite pins nginx.
TP_ENGINE_IMAGE="${TP_ENGINE_IMAGE:-gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f}"
TP_NGINX_IMAGE="${TP_NGINX_IMAGE:-nginx@sha256:47928bf67eb62a1863cb08d9ecb52d3e704304ba614eaee17884204677702951}"

tp_die() { echo "third-party: $*" >&2; exit 1; }

tp_setup() { # tp_setup <suite id>
  TP_SUITE=$1
  : "${CONFORMANCE_OUT:?the evidence directory}" "${BUSBAR_BIN:?the busbar binary under test}"
  [ -x "$BUSBAR_BIN" ] || tp_die "$BUSBAR_BIN is not an executable file"
  mkdir -p "$CONFORMANCE_OUT"; mkdir -p "$TP_HOME/src" 2> /dev/null || true  # absent off the conformance machine: tp_source then reads the staged bundle
  TP_W="$CONFORMANCE_OUT/work"; mkdir -p "$TP_W"
  # Lock each host port, including overlaps between different bases. Keep the descriptors
  # open until exit. A checkout or job-specific TMPDIR must not split the lease.
  if [[ ! $TP_PORT_BASE =~ ^[1-9][0-9]{0,4}$ ]] || (( TP_PORT_BASE > 65535 - 13 )); then
    tp_die "invalid TP_PORT_BASE"
  fi
  local offset port lease
  for offset in 0 1 10 11 12 13; do
    port=$((TP_PORT_BASE + offset))
    exec {lease}>>"/tmp/busbar-third-party-port-$port.lock" || tp_die "could not open lease for port $port"
    flock -n "$lease" || tp_die "port $port is leased by another run; set TP_PORT_BASE"
  done
  TP_CONTAINERS=""; TP_PIDS=""; TP_CLEANED=0
  trap tp_cleanup EXIT
  trap 'tp_cleanup; exit 143' TERM
  trap 'tp_cleanup; exit 130' INT
  trap 'tp_cleanup; exit 129' HUP
}

tp_cleanup() {
  [ "${TP_CLEANED:-0}" = 1 ] && return 0
  TP_CLEANED=1
  rm -f "$TP_W"/engine-*/signing.key "$TP_W"/engine-*/.signing-key.??????.key \
    "$TP_W"/engine-*/operator-token "$TP_W"/nginx-*.conf
  local p
  for p in $TP_PIDS; do kill "$p" 2> /dev/null || true; done
  if [ -n "$TP_CONTAINERS" ]; then
    # shellcheck disable=SC2086
    docker rm -f $TP_CONTAINERS > /dev/null 2>&1 || true
  fi
}

tp_stage_git() { # tp_stage_git <dir> <url> <commit>: the pinned revision, unmodified
  local d=$1 u=$2 s=$3
  [ -d "$d/.git" ] || git clone -q "$u" "$d"
  [ "$(git -C "$d" rev-parse HEAD)" = "$s" ] || { git -C "$d" fetch -q origin "$s" || true; git -C "$d" checkout -q "$s"; }
  [ "$(git -C "$d" rev-parse HEAD)" = "$s" ] || tp_die "$d is not at $s"
  git -C "$d" diff --cached --quiet "$s" -- && git -C "$d" diff --quiet -- \
    || tp_die "$d has edits to tracked files: a third-party suite is not ours to edit"
}

tp_source() { # tp_source <bundle> <dir> <url> <commit>: the pinned source dir on stdout. The CI job's staged bundle
  # (busbar-release ci/instruments.tsv row of the suite: $TP_INSTRUMENTS/<bundle>/{src,revision}, fetched by commit
  # outside the forge's git rules) when it is at <commit>; else the conformance machine's clone (tp_stage_git).
  local s="${TP_INSTRUMENTS:-/opt/busbar-conformance}/$1"
  if [ -d "$s/src" ] && [ "$(cat "$s/revision" 2> /dev/null)" = "$4" ]; then printf '%s\n' "$s/src"; return 0; fi
  tp_stage_git "$2" "$3" "$4" >&2 && printf '%s\n' "$2"
}

tp_uv() { # tp_uv [<bundle>]: the pinned uv on PATH and its cache in the job's temporary directory (never the evidence directory, which is uploaded). The CI job's staged
  # bundle (busbar-release ci/instruments.tsv row of the suite: $TP_INSTRUMENTS/<bundle>/uv/bin, ci/instruments/uv-stage.sh)
  # is the one source; a uv already on PATH is used only when the suite names no bundle. Nothing is read from the machine.
  local u="${TP_INSTRUMENTS:-/opt/busbar-conformance}/${1:-}/uv/bin"
  if [ -n "${1:-}" ] && [ -x "$u/uv" ]; then PATH="$u:$PATH"
  elif [ -n "${1:-}" ] || ! command -v uv > /dev/null; then tp_die "uv is not staged (${1:-no bundle} $u): the instrument row of the suite stages it (busbar-release ci/instruments/uv-stage.sh)"; fi
  export PATH UV_CACHE_DIR="${UV_CACHE_DIR:-${TMPDIR:-/tmp}/busbar-third-party-uv-cache}"
}

tp_wait_http() { # tp_wait_http <url> <seconds>: any HTTP status counts as up
  local deadline=$((SECONDS + $2)) code
  while (( SECONDS < deadline )); do
    code=$(curl --max-time 1 -s -o /dev/null -w '%{http_code}' "$1") || true
    [[ $code =~ ^[1-5][0-9][0-9]$ ]] && return 0
    (( SECONDS < deadline )) && sleep 1
  done
  return 1
}

tp_engine() { # tp_engine <name> <data port> <admin port> <providers.yaml text> <settings blocks text> [-e VAR=value ...]
  # Booted as busbar-release's product subject boots (crates/busbar-release-conformance/src/product/subject.rs,
  # SIGNING-KEY-ENV): BUSBAR_BIN is core alone, which links no store, no secret source and no admin-tokens, so the
  # packs the job hands over (BUSBAR_CONFORMANCE_SELF_PACK and each BUSBAR_CONFORMANCE_PACK_<REPO> of
  # testing/conformance/plugins) go into the engine's plugins dir, each pinned in plugins.fetch by its sha256. With the
  # harness build at hand (BUSBAR_TEST_HARNESS_BIN, its first-party key in the environment) the harness-signed packs are
  # admitted by it; without it they are unsigned (allow_unsigned). The signing key reaches the engine through its
  # environment only (BUSBAR_CONFORMANCE_SIGNING_KEY, `{ env: .. }`, served by busbar-secret-env), never a file.
  local name=$1 data=$2 admin=$3 providers=$4 blocks=$5; shift 5
  local w="$TP_W/engine-$name" asha envs=() cn="tp-engine-$name-$data" bin="$BUSBAR_BIN" plugins="" rows="" v p f id
  mkdir -p "$w"
  while [ $# -gt 0 ]; do envs+=(-e "$2"); shift 2; done
  for v in $(env | sed -n 's/^\(BUSBAR_CONFORMANCE_SELF_PACK\|BUSBAR_CONFORMANCE_PACK_[A-Z0-9_]*\)=.\+$/\1/p' | sort -u); do
    p=${!v}; f=$(basename "$p")
    mkdir -p "$w/plugins"; cp "$p" "$w/plugins/$f" || tp_die "the pack $p could not be copied"
    rows="$rows    - { url: \"http://127.0.0.1/$f\", sha256: \"$(sha256sum "$w/plugins/$f" | cut -d' ' -f1)\" }
"
  done
  if [ -n "$rows" ]; then
    plugins="plugins:
  enabled: true
  dir: \"/work/plugins\"
"
    if [ -n "${BUSBAR_TEST_HARNESS_BIN:-}" ]; then
      bin=$BUSBAR_TEST_HARNESS_BIN
      [ -z "${BUSBAR_TEST_HARNESS_FIRST_PARTY_KEY:-}" ] || envs+=(-e BUSBAR_TEST_HARNESS_FIRST_PARTY_KEY)
    else
      plugins="$plugins  trust:
    allow_unsigned: true
"
    fi
    plugins="$plugins  fetch:
$rows"
  fi
  echo "$bin" > "$w/subject-binary"
  BUSBAR_CONFORMANCE_SIGNING_KEY=$(docker run --rm --entrypoint /busbar -u "$(id -u):$(id -g)" -v "$bin:/busbar:ro" "$TP_ENGINE_IMAGE" --generate-signing-key 2> /dev/null | tr -d '\r\n') \
    || tp_die "the binary could not run to generate a signing key (docker run of $TP_ENGINE_IMAGE)"
  [ -n "$BUSBAR_CONFORMANCE_SIGNING_KEY" ] || tp_die "the binary generated no signing key"
  export BUSBAR_CONFORMANCE_SIGNING_KEY
  envs+=(-e BUSBAR_CONFORMANCE_SIGNING_KEY)
  TP_ADMIN_TOKEN=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
  ( umask 077; printf '%s' "$TP_ADMIN_TOKEN" > "$w/operator-token" )
  asha=$(printf '%s' "$TP_ADMIN_TOKEN" | sha256sum | cut -c1-64)
  printf '%s\n' "$providers" > "$w/providers.yaml"
  cat > "$w/config.yaml" << EOF
config_version: 1
providers_file: "/work/providers.yaml"
listen: "127.0.0.1:$data"
listen_insecure_transport: { accept: [plaintext], reason: "loopback conformance run" }
admin_listen: "127.0.0.1:$admin"
admin_listen_insecure_transport: { accept: [plaintext], reason: "loopback conformance run" }
${plugins}secrets:
  file: { module: file }
  env: { module: env }
store: { module: memory }
public_url: "http://127.0.0.1:$data"
identity-providers:
  admin-tokens: { module: admin-tokens, settings: { sha256: "$asha" } }
auth:
  chain: [keys]
  signing_key: { env: BUSBAR_CONFORMANCE_SIGNING_KEY }
  admin_auth: [admin-tokens]
groups:
  conformance:
    limits: [{ requests: 100000, per: day }]
$blocks
EOF
  local run=(docker run --entrypoint /busbar -u "$(id -u):$(id -g)" --network host -v "$bin:/busbar:ro" -v "$w:/work" -w /work
    -e BUSBAR_CONFIG=/work/config.yaml "${envs[@]}")
  "${run[@]}" --rm "$TP_ENGINE_IMAGE" --version > "$w/version.txt" 2>&1 || true
  # no --validate: it does not open the secret instances a provider key needs; a refused config shows at boot
  # Docker also reserves the name on the daemon. Fail on collision, never evict its owner.
  id=$("${run[@]}" -d --name "$cn" "$TP_ENGINE_IMAGE") || tp_die "the engine container did not start"
  TP_CONTAINERS="$TP_CONTAINERS $id"  # cleaned up by ID, never by a name another run could hold
  TP_ENGINE_ID=$id
  tp_wait_http "http://127.0.0.1:$data/livez" 60 || { docker logs "$TP_ENGINE_ID" 2>&1 | tail -30 >&2; tp_die "the binary did not come up"; }
}

tp_mint() { # tp_mint <admin port> <json body>: the caller key on stdout
  printf 'header = "Authorization: Bearer %s"\n' "$TP_ADMIN_TOKEN" \
    | curl -s -X POST -K - -H 'content-type: application/json' -d "$2" \
      "http://127.0.0.1:$1/api/v1/admin/keys" | sed -n 's/.*"token"[ ]*:[ ]*"\([^"]*\)".*/\1/p'
}

tp_nginx() { # tp_nginx <name> <conf file>: the harness proxy (the pinned image, host network)
  local cn="tp-nginx-$1-$TP_PORT_BASE" id
  id=$(docker run -d --rm --name "$cn" --network host -v "$2:/etc/nginx/nginx.conf:ro" "$TP_NGINX_IMAGE") || tp_die "the proxy container did not start"
  TP_CONTAINERS="$TP_CONTAINERS $id"  # cleaned up by ID, never by a name another run could hold
}

tp_nginx_404() { # tp_nginx_404 <port> <marker>: the negative-control peer returns the marker in each 404
  local f="$TP_W/nginx-404-$1.conf"
  cat > "$f" <<EOF
worker_processes 1;
pid /tmp/nginx-404-$1.pid;
events { worker_connections 64; }
http {
  access_log off;
  server {
    listen 127.0.0.1:$1;
    location / {
      default_type application/json;
      return 404 '{"error":{"message":"$2"}}';
    }
  }
}
EOF
  tp_nginx "404-$1" "$f"
  tp_wait_http "http://127.0.0.1:$1/" 30 || tp_die "the 404 peer did not come up"
}

tp_verdict() { # tp_verdict <pass|fail|not-run> <armed true|false> <reason, no quotes>
  printf '{"suite":"%s","status":"%s","armed":%s,"reason":"%s"}\n' "$TP_SUITE" "$1" "$2" "$3" > "$CONFORMANCE_OUT/verdict.json"
}

tp_result() { # tp_result <leg> <passed> <failed> <total> <log> [note]: one line per leg, to stdout and result.tsv
  local note=
  if [ -n "${6:-}" ]; then note=$'\t'"note=$6"; fi
  printf 'JUDGE\t%s\t%s\tpassed=%s\tfailed=%s\ttotal=%s\tlog=%s%s\n' "$TP_SUITE" "$1" "$2" "$3" "$4" "$5" "$note" | tee -a "$CONFORMANCE_OUT/result.tsv"
}

tp_pytest_count() { # tp_pytest_count <log>: "<passed> <failed> <skipped> <total> <errors> <sessions>", summed over EVERY pytest
  # session the judge's script printed (the SDK's ./scripts/test runs two: Pydantic v2, then Pydantic v1); each session's
  # final `=== ... in 9.1s ===` line is read. Deselected ids did not run: not in the total.
  local line p=0 f=0 s=0 e=0 x=0 n=0 c
  while IFS= read -r line; do
    n=$((n + 1))
    for c in $(printf '%s' "$line" | grep -oE '[0-9]+ passed' | grep -oE '[0-9]+' || true); do p=$((p + c)); done
    for c in $(printf '%s' "$line" | grep -oE '[0-9]+ failed' | grep -oE '[0-9]+' || true); do f=$((f + c)); done
    for c in $(printf '%s' "$line" | grep -oE '[0-9]+ errors?' | grep -oE '[0-9]+' || true); do e=$((e + c)); done
    for c in $(printf '%s' "$line" | grep -oE '[0-9]+ skipped' | grep -oE '[0-9]+' || true); do s=$((s + c)); done
    for c in $(printf '%s' "$line" | grep -oE '[0-9]+ (xfailed|xpassed)' | grep -oE '[0-9]+' || true); do x=$((x + c)); done
  done < <(sed 's/\x1b\[[0-9;]*m//g' "$1" | grep -E '^=+ .* in [0-9.]+s' || true)
  echo "$p $f $s $(( p + f + s + e + x )) $e $n"
}


tp_report() { # tp_report <conformance_report arguments>: $CONFORMANCE_OUT/report.json (busbar.conformance.report/1) for the gate,
  # from the judge's own output. Propagate the report command's status and assessment to the launcher.
  rm -f -- "$CONFORMANCE_OUT/report.json" || return 1
  if [ -n "${CONFORMANCE_REPORT_BIN:-}" ]; then "$CONFORMANCE_REPORT_BIN" "$@"
  else ( cd "$(dirname "${BASH_SOURCE[0]}")/../.." && "${BUSBAR_CARGO:-cargo}" run --locked -q -p busbar-plane-decisions-plugin --example conformance_report -- "$@" ); fi
}
