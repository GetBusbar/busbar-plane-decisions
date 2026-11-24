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
# The binary needs a newer libc than the machine's: it runs in the ubuntu image, on the host network.
# Secrets (admin token, signing key, caller key) are made here, kept in mode-600 files, never printed.
set -euo pipefail

TP_HOME="${TP_HOME:-/srv/eb/conformance/judges}"
TP_PORT_BASE="${TP_PORT_BASE:-18480}"
TP_ENGINE_IMAGE="${TP_ENGINE_IMAGE:-ubuntu:24.04}"
TP_NGINX_IMAGE="${TP_NGINX_IMAGE:-nginx:stable}"

tp_die() { echo "third-party: $*" >&2; exit 1; }

tp_setup() { # tp_setup <suite id>
  TP_SUITE=$1
  : "${CONFORMANCE_OUT:?the evidence directory}" "${BUSBAR_BIN:?the busbar binary under test}"
  [ -x "$BUSBAR_BIN" ] || tp_die "$BUSBAR_BIN is not an executable file"
  mkdir -p "$CONFORMANCE_OUT"; mkdir -p "$TP_HOME/src" 2> /dev/null || true  # absent off the conformance machine: tp_source then reads the staged bundle
  TP_W="$CONFORMANCE_OUT/work"; mkdir -p "$TP_W"
  TP_CONTAINERS=""; TP_PIDS=""
  trap tp_cleanup EXIT
}

tp_cleanup() {
  local c p
  for c in $TP_CONTAINERS; do docker rm -f "$c" > /dev/null 2>&1 || true; done
  for p in $TP_PIDS; do kill "$p" 2> /dev/null || true; done
  rm -f "$TP_W"/engine-*/signing.key "$TP_W"/engine-*/operator-token "$TP_W"/nginx-*.conf
}

tp_stage_git() { # tp_stage_git <dir> <url> <commit>: the pinned revision, unmodified
  local d=$1 u=$2 s=$3
  [ -d "$d/.git" ] || git clone -q "$u" "$d"
  [ "$(git -C "$d" rev-parse HEAD)" = "$s" ] || { git -C "$d" fetch -q origin "$s" || true; git -C "$d" checkout -q "$s"; }
  [ "$(git -C "$d" rev-parse HEAD)" = "$s" ] || tp_die "$d is not at $s"
  git -C "$d" diff --quiet || tp_die "$d has edits to tracked files: a third-party suite is not ours to edit"
}

tp_source() { # tp_source <bundle> <dir> <url> <commit>: the pinned source dir on stdout. The CI job's staged bundle
  # (busbar-release ci/instruments.tsv row of the suite: $TP_INSTRUMENTS/<bundle>/{src,revision}, fetched by commit
  # outside the forge's git rules) when it is at <commit>; else the conformance machine's clone (tp_stage_git).
  local s="${TP_INSTRUMENTS:-/opt/busbar-conformance}/$1"
  if [ -d "$s/src" ] && [ "$(cat "$s/revision" 2> /dev/null)" = "$4" ]; then printf '%s\n' "$s/src"; return 0; fi
  tp_stage_git "$2" "$3" "$4" >&2 && printf '%s\n' "$2"
}

tp_wait_http() { # tp_wait_http <url> <seconds>: any HTTP status counts as up
  local i
  for i in $(seq 1 "$2"); do
    [ "$(curl -s -o /dev/null -w '%{http_code}' "$1" || true)" != 000 ] && return 0
    sleep 1
  done
  return 1
}

tp_engine() { # tp_engine <name> <data port> <admin port> <providers.yaml text> <settings blocks text> [-e VAR=value ...]
  local name=$1 data=$2 admin=$3 providers=$4 blocks=$5; shift 5
  local w="$TP_W/engine-$name" asha envs=() cn="tp-engine-$name-$data"
  mkdir -p "$w"
  while [ $# -gt 0 ]; do envs+=(-e "$2"); shift 2; done
  ( umask 077
    : > "$w/signing.key"
    chmod 600 "$w/signing.key"
    docker run --rm -u "$(id -u):$(id -g)" -v "$BUSBAR_BIN:/busbar:ro" "$TP_ENGINE_IMAGE" /busbar --generate-signing-key > "$w/signing.key" 2> /dev/null
  )
  [ -s "$w/signing.key" ] || tp_die "the binary generated no signing key"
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
store: { module: memory }
public_url: "http://127.0.0.1:$data"
identity-providers:
  admin-tokens: { module: admin-tokens, settings: { sha256: "$asha" } }
auth:
  chain: [keys]
  signing_key: { file: "/work/signing.key" }
  admin_auth: [admin-tokens]
groups:
  conformance:
    limits: [{ requests: 100000, per: day }]
$blocks
EOF
  local run=(docker run -u "$(id -u):$(id -g)" --network host -v "$BUSBAR_BIN:/busbar:ro" -v "$w:/work" -w /work
    -e BUSBAR_CONFIG=/work/config.yaml "${envs[@]}")
  "${run[@]}" --rm "$TP_ENGINE_IMAGE" /busbar --version > "$w/version.txt" 2>&1 || true
  # no --validate: it does not open the secret instances a provider key needs; a refused config shows at boot
  "${run[@]}" -d --name "$cn" "$TP_ENGINE_IMAGE" /busbar > /dev/null
  TP_CONTAINERS="$TP_CONTAINERS $cn"
  tp_wait_http "http://127.0.0.1:$data/livez" 60 || { docker logs "$cn" 2>&1 | tail -30 >&2; tp_die "the binary did not come up"; }
}

tp_mint() { # tp_mint <admin port> <json body>: the caller key on stdout
  curl -s -X POST -H "Authorization: Bearer $TP_ADMIN_TOKEN" -H 'content-type: application/json' -d "$2" \
    "http://127.0.0.1:$1/api/v1/admin/keys" | sed -n 's/.*"token"[ ]*:[ ]*"\([^"]*\)".*/\1/p'
}

tp_nginx() { # tp_nginx <name> <conf file>: the harness proxy (the pinned image, host network)
  local cn="tp-nginx-$1-$TP_PORT_BASE"
  docker run -d --rm --name "$cn" --network host -v "$2:/etc/nginx/nginx.conf:ro" "$TP_NGINX_IMAGE" > /dev/null
  TP_CONTAINERS="$TP_CONTAINERS $cn"
}

tp_nginx_404() { # tp_nginx_404 <port>: the negative-control peer, which answers 404 to every call
  local f="$TP_W/nginx-404-$1.conf"
  printf 'worker_processes 1;\npid /tmp/nginx-404-%s.pid;\nevents { worker_connections 64; }\nhttp { access_log off; server { listen 127.0.0.1:%s; location / { return 404; } } }\n' "$1" "$1" > "$f"
  tp_nginx "404-$1" "$f"
  tp_wait_http "http://127.0.0.1:$1/" 30 || tp_die "the 404 peer did not come up"
}

tp_verdict() { # tp_verdict <pass|fail|not-run> <armed true|false> <reason, no quotes>
  printf '{"suite":"%s","status":"%s","armed":%s,"reason":"%s"}\n' "$TP_SUITE" "$1" "$2" "$3" > "$CONFORMANCE_OUT/verdict.json"
}

tp_result() { # tp_result <leg> <passed> <failed> <total> <log>: one line per leg, to stdout and result.tsv
  printf 'JUDGE\t%s\t%s\tpassed=%s\tfailed=%s\ttotal=%s\tlog=%s\n' "$TP_SUITE" "$1" "$2" "$3" "$4" "$5" | tee -a "$CONFORMANCE_OUT/result.tsv"
}

tp_pytest_count() { # tp_pytest_count <log>: "<passed> <failed+errors> <skipped> <total>" of the first pytest summary line (deselected ids did not run: not in the total)
  local line p f s e x
  line=$(sed 's/\x1b\[[0-9;]*m//g' "$1" | grep -E '^=+ .* in [0-9.]+s' | head -1 || true)
  p=$(printf '%s' "$line" | grep -oE '[0-9]+ passed' | grep -oE '[0-9]+' || true)
  f=$(printf '%s' "$line" | grep -oE '[0-9]+ failed' | grep -oE '[0-9]+' || true)
  e=$(printf '%s' "$line" | grep -oE '[0-9]+ errors?' | grep -oE '[0-9]+' || true)
  s=$(printf '%s' "$line" | grep -oE '[0-9]+ skipped' | grep -oE '[0-9]+' || true)
  x=$(printf '%s' "$line" | grep -oE '[0-9]+ (xfailed|xpassed)' | grep -oE '[0-9]+' | paste -sd+ - || true)
  p=${p:-0}; f=$(( ${f:-0} + ${e:-0} )); s=${s:-0}
  echo "$p $f $s $(( p + f + s + ${x:-0} ))"
}

# This pinned SDK judge has exactly 20 cases. Accept only its complete expected
# outcome and pytest's corresponding normal exit status; collection errors are
# not negative-control test failures. Warnings do not change a test outcome.
tp_pytest_expect() { # tp_pytest_expect <log> <exit status> <expected failures: 0|20>
  local outcome expected_status
  case "$3" in
    0) outcome=passed; expected_status=0 ;;
    20) outcome=failed; expected_status=1 ;;
    *) return 1 ;;
  esac
  [ "$2" -eq "$expected_status" ] || return 1
  awk -v outcome="$outcome" '
    { gsub(/\033\[[0-9;]*m/, "") }
    /^=+ .* in [0-9.]+s/ {
      summaries++
      if ($0 ~ ("^=+ 20 " outcome "(, [0-9]+ warnings?)? in [0-9.]+s( [(][0-9]+:[0-9]+:[0-9]+[)])? =+$")) good++
    }
    END { exit !(summaries == 1 && good == 1) }
  ' "$1"
}
