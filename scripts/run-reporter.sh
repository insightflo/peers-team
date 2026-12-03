#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

TEAMD_URL="${TEAMD_URL:-http://127.0.0.1:8787}"
PEERS_HOST_ID="${PEERS_HOST_ID:-$(hostname -s 2>/dev/null || hostname)}"
PEERS_DEVICE_TOKEN="${PEERS_DEVICE_TOKEN:-}"
PEERS_OUTBOX="${PEERS_OUTBOX:-}"
PEERS_VERIFY_DIR="${PEERS_VERIFY_DIR:-}"
PEERS_TASK_MAP="${PEERS_TASK_MAP:-}"
PEERS_DGATE_DB="${PEERS_DGATE_DB:-}"
PEERS_INTERVAL_SEC="${PEERS_INTERVAL_SEC:-5.0}"
REPORTER_BIN="${REPORTER_BIN:-${REPO_ROOT}/target/release/peers-reporter}"

if [[ ! -x "${REPORTER_BIN}" ]]; then
  echo "[run-reporter] Building release binary: ${REPORTER_BIN}"
  cargo build --release --manifest-path "${REPO_ROOT}/Cargo.toml" -p peers-reporter
fi

HAS_HELP=0
HAS_TOKEN_ARG=0
for arg in "$@"; do
  case "${arg}" in
    -h|--help)
      HAS_HELP=1
      ;;
    --token|--token=*)
      HAS_TOKEN_ARG=1
      ;;
  esac
done

if [[ "${HAS_HELP}" -eq 0 && -z "${PEERS_DEVICE_TOKEN}" && "${HAS_TOKEN_ARG}" -eq 0 ]]; then
  echo "error: PEERS_DEVICE_TOKEN is required (or pass --token <TOKEN>)." >&2
  echo "Register a device first, e.g.:" >&2
  echo "  curl -s -X POST ${TEAMD_URL}/api/devices -H 'Content-Type: application/json' \\" >&2
  echo "    -d '{\"host_id\":\"${PEERS_HOST_ID}\",\"display_name\":\"${PEERS_HOST_ID}\"}'" >&2
  exit 1
fi

ARGS=(
  --teamd-url "${TEAMD_URL}"
  --peer-id "${PEERS_HOST_ID}"
  --interval-sec "${PEERS_INTERVAL_SEC}"
)

if [[ -n "${PEERS_DEVICE_TOKEN}" ]]; then
  ARGS+=(--token "${PEERS_DEVICE_TOKEN}")
fi
if [[ -n "${PEERS_OUTBOX}" ]]; then
  ARGS+=(--outbox "${PEERS_OUTBOX}")
fi
if [[ -n "${PEERS_VERIFY_DIR}" ]]; then
  ARGS+=(--verify-dir "${PEERS_VERIFY_DIR}")
fi
if [[ -n "${PEERS_TASK_MAP}" ]]; then
  ARGS+=(--task-map "${PEERS_TASK_MAP}")
fi
if [[ -n "${PEERS_DGATE_DB}" ]]; then
  ARGS+=(--dgate-db "${PEERS_DGATE_DB}")
fi

TOKEN_MASK="(via --token)"
if [[ -n "${PEERS_DEVICE_TOKEN}" ]]; then
  TOKEN_MASK="${PEERS_DEVICE_TOKEN:0:6}..."
fi

echo "========================================"
echo " peers-reporter (Rust)"
echo " teamd URL:  ${TEAMD_URL}"
echo " Peer ID:    ${PEERS_HOST_ID}"
echo " Token:      ${TOKEN_MASK}"
if [[ -n "${PEERS_VERIFY_DIR}" ]]; then
  echo " Verify Dir: ${PEERS_VERIFY_DIR}"
fi
if [[ -n "${PEERS_DGATE_DB}" ]]; then
  echo " dgate DB:   ${PEERS_DGATE_DB}"
fi
echo "========================================"

exec "${REPORTER_BIN}" "${ARGS[@]}" "$@"
