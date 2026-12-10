#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

PEERS_RELAY_HOST="${PEERS_RELAY_HOST:-127.0.0.1}"
PEERS_RELAY_PORT="${PEERS_RELAY_PORT:-7788}"
PEERS_RELAY_PUBLIC_ORIGIN="${PEERS_RELAY_PUBLIC_ORIGIN:-}"
PEERS_RELAY_TRUST_PROXY_HEADERS="${PEERS_RELAY_TRUST_PROXY_HEADERS:-}"
PEERS_RELAY_BIN="${PEERS_RELAY_BIN:-${REPO_ROOT}/target/release/peers-relay}"
DRY_RUN=0
PASS_ARGS=()

usage() {
  cat <<'EOF'
Usage:
  scripts/run-relay.sh [--dry-run] [-- peers-relay flags...]

Environment:
  PEERS_RELAY_HOST                 Listen host (default: 127.0.0.1)
  PEERS_RELAY_PORT                 Listen port (default: 7788)
  PEERS_RELAY_PUBLIC_ORIGIN        Public wss:// origin for relay verification
  PEERS_RELAY_TRUST_PROXY_HEADERS  1/true enables proxy-header trust
  PEERS_RELAY_BIN                  peers-relay binary path

Wrapper options:
  --dry-run           Print the exact launch command without building or starting
  -h, --help          Show this help message

Examples:
  scripts/run-relay.sh
  PEERS_RELAY_PORT=7789 scripts/run-relay.sh
  scripts/run-relay.sh --dry-run --port 7790
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    -h|--help)
      usage
      exit 0
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    *)
      PASS_ARGS+=("$1")
      shift
      ;;
  esac
done

cli_port=""
for ((i = 0; i < ${#PASS_ARGS[@]}; i++)); do
  case "${PASS_ARGS[$i]}" in
    --port)
      if (( i + 1 < ${#PASS_ARGS[@]} )); then
        cli_port="${PASS_ARGS[$((i + 1))]}"
      fi
      ;;
    --port=*)
      cli_port="${PASS_ARGS[$i]#--port=}"
      ;;
  esac
done
EFFECTIVE_PORT="${cli_port:-${PEERS_RELAY_PORT}}"

port_owner_pid() {
  local port="$1"
  if command -v lsof >/dev/null 2>&1; then
    lsof -nP -iTCP:"${port}" -sTCP:LISTEN -t 2>/dev/null | head -n 1 || true
  fi
}

port_is_busy() {
  local port="$1"
  if command -v lsof >/dev/null 2>&1; then
    [[ -n "$(port_owner_pid "${port}")" ]]
    return
  fi
  if command -v nc >/dev/null 2>&1; then
    nc -z 127.0.0.1 "${port}" >/dev/null 2>&1
    return
  fi
  return 1
}

if [[ ! -x "${PEERS_RELAY_BIN}" ]]; then
  echo "[run-relay] peers-relay binary missing: ${PEERS_RELAY_BIN}" >&2
  echo "[run-relay] Build it with:   cargo build --release -p peers-relay" >&2
  echo "[run-relay] Or install with: bash scripts/install.sh --yes" >&2
  if [[ "${DRY_RUN}" == "0" ]]; then
    if command -v cargo >/dev/null 2>&1 && [[ -f "${REPO_ROOT}/Cargo.toml" ]]; then
      echo "[run-relay] Building release binary now (first build can take several minutes)..."
      cargo build --release --manifest-path "${REPO_ROOT}/Cargo.toml" -p peers-relay
    else
      echo "[run-relay] cargo is unavailable here; run one of the exact commands above." >&2
      exit 1
    fi
  fi
fi

if port_is_busy "${EFFECTIVE_PORT}"; then
  owner_pid="$(port_owner_pid "${EFFECTIVE_PORT}")"
  owner_text=""
  if [[ -n "${owner_pid}" ]]; then
    owner_text=" (owner pid ${owner_pid}; inspect with: ps -p ${owner_pid} -o pid,command)"
  fi
  echo "[run-relay] Port ${EFFECTIVE_PORT} is already in use${owner_text}." >&2
  echo "[run-relay] Override with: PEERS_RELAY_PORT=$((EFFECTIVE_PORT + 1)) scripts/run-relay.sh" >&2
  echo "[run-relay] Or pass:       scripts/run-relay.sh --port $((EFFECTIVE_PORT + 1))" >&2
  if [[ "${DRY_RUN}" == "0" ]]; then
    exit 1
  fi
fi

ARGS=(
  --host "${PEERS_RELAY_HOST}"
  --port "${EFFECTIVE_PORT}"
)

if [[ -n "${PEERS_RELAY_PUBLIC_ORIGIN}" ]]; then
  ARGS+=(--public-origin "${PEERS_RELAY_PUBLIC_ORIGIN}")
fi
if [[ "${PEERS_RELAY_TRUST_PROXY_HEADERS}" == "1" || "${PEERS_RELAY_TRUST_PROXY_HEADERS}" == "true" ]]; then
  ARGS+=(--trust-proxy-headers)
fi

echo "========================================"
echo " peers-relay (Blind E2EE Relay · Rust)"
echo " Listen:        http://${PEERS_RELAY_HOST}:${EFFECTIVE_PORT}"
echo " Health:        http://${PEERS_RELAY_HOST}:${EFFECTIVE_PORT}/healthz"
echo " Host WS:       ws://${PEERS_RELAY_HOST}:${EFFECTIVE_PORT}/v1/host/<hostId>"
echo " Client WS:     ws://${PEERS_RELAY_HOST}:${EFFECTIVE_PORT}/v1/client/<hostId>"
echo " Pair Lookup:   http://${PEERS_RELAY_HOST}:${EFFECTIVE_PORT}/v1/pair/<slot>"
if [[ -n "${PEERS_RELAY_PUBLIC_ORIGIN}" ]]; then
  echo " Public Origin: ${PEERS_RELAY_PUBLIC_ORIGIN}"
fi
echo "========================================"

if [[ "${DRY_RUN}" == "1" ]]; then
  printf '[run-relay] DRY-RUN command:'
  printf ' %q' "${PEERS_RELAY_BIN}" ${ARGS[@]+"${ARGS[@]}"} ${PASS_ARGS[@]+"${PASS_ARGS[@]}"}
  printf '\n[run-relay] Zero build/start actions performed.\n'
  exit 0
fi

exec "${PEERS_RELAY_BIN}" ${ARGS[@]+"${ARGS[@]}"} ${PASS_ARGS[@]+"${PASS_ARGS[@]}"}
