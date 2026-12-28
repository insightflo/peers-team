#!/usr/bin/env bash
set -euo pipefail

# Non-destructive populated demo playground. The database lives in a temporary
# per-user directory that is removed on EXIT/INT/TERM.
REPO_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${TEAMD_BIN:-${REPO_DIR}/target/release/teamd}"
BASE_PORT="${PEERS_TEAM_DEMO_PORT:-8788}"
RUN_DIR="${TMPDIR:-/tmp}/peers-team-demo-$(id -u)"
DEMO_DB="${RUN_DIR}/demo-playground.db"
LOG_FILE="${RUN_DIR}/demo-playground.log"
PID_FILE="${RUN_DIR}/demo-playground.pid"
DRY_RUN=0
COMMAND="start"

usage() {
  cat <<'EOF'
Usage:
  scripts/run-demo.sh [start|stop|reset] [--dry-run]
  scripts/run-demo.sh -h|--help

Starts a seeded throwaway teamd demo. If the default port 8788 is busy, the
wrapper scans up to ten higher ports (8789..8798) and picks the first free one.
The demo runs in the foreground; press Ctrl-C to stop it and delete the temp DB.

Environment:
  PEERS_TEAM_DEMO_PORT  First port to try (default: 8788)
  TEAMD_BIN             teamd binary path (default: ./target/release/teamd)

Commands:
  start (default)     Start demo in the foreground
  stop                Stop a demo previously started from this user account
  reset               Stop and remove the temporary demo directory
  --dry-run           Print the selected port and exact launch command only
EOF
}

for arg in "$@"; do
  case "$arg" in
    -h|--help)
      usage
      exit 0
      ;;
    --dry-run)
      DRY_RUN=1
      ;;
    start|stop|reset)
      COMMAND="$arg"
      ;;
    *)
      echo "[run-demo] Unknown argument: $arg" >&2
      usage >&2
      exit 2
      ;;
  esac
done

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
  (exec 3<>"/dev/tcp/127.0.0.1/${port}") 2>/dev/null
}

find_free_port() {
  local base="$1"
  local limit=$((base + 10))
  local port
  for ((port = base; port <= limit; port++)); do
    if ! port_is_busy "${port}"; then
      printf '%s' "${port}"
      return 0
    fi
  done
  return 1
}

stop_existing() {
  if [[ -f "${PID_FILE}" ]]; then
    local pid
    pid="$(cat "${PID_FILE}" 2>/dev/null || true)"
    if [[ -n "${pid}" ]] && kill -0 "${pid}" 2>/dev/null; then
      kill "${pid}" 2>/dev/null || true
      wait "${pid}" 2>/dev/null || true
    fi
  fi
}

case "${COMMAND}" in
  stop)
    stop_existing
    rm -rf "${RUN_DIR}"
    echo "Stopped demo playground and removed ${RUN_DIR}."
    exit 0
    ;;
  reset)
    stop_existing
    rm -rf "${RUN_DIR}"
    echo "Demo playground reset (temporary database removed)."
    exit 0
    ;;
esac

if ! [[ "${BASE_PORT}" =~ ^[0-9]+$ ]] || (( BASE_PORT < 1 || BASE_PORT > 65525 )); then
  echo "[run-demo] Invalid PEERS_TEAM_DEMO_PORT: ${BASE_PORT} (expected 1..65525)" >&2
  exit 1
fi

if ! PORT="$(find_free_port "${BASE_PORT}")"; then
  echo "[run-demo] No free port found in ${BASE_PORT}..$((BASE_PORT + 10))." >&2
  echo "[run-demo] Set PEERS_TEAM_DEMO_PORT to another starting port and retry." >&2
  exit 1
fi

if [[ "${PORT}" != "${BASE_PORT}" ]]; then
  echo "[run-demo] Port ${BASE_PORT} is busy; using next free port ${PORT}."
fi

if [[ ! -x "${BIN}" ]]; then
  echo "[run-demo] teamd binary missing: ${BIN}" >&2
  echo "[run-demo] Build it with:   cargo build --release -p teamd" >&2
  echo "[run-demo] Or install with: bash scripts/install.sh --yes" >&2
  if [[ "${DRY_RUN}" == "0" ]]; then
    if command -v cargo >/dev/null 2>&1 && [[ -f "${REPO_DIR}/Cargo.toml" ]]; then
      echo "[run-demo] Building release binary now (first build can take several minutes)..."
      (cd "${REPO_DIR}" && cargo build --release -p teamd)
    else
      echo "[run-demo] cargo is unavailable here; run one of the exact commands above." >&2
      exit 1
    fi
  fi
fi

LAUNCH_ARGS=(
  --host 127.0.0.1
  --port "${PORT}"
  --db "${DEMO_DB}"
  --seed
  --watchdog-sec 0
)

if [[ "${DRY_RUN}" == "1" ]]; then
  printf '[run-demo] DRY-RUN command:'
  printf ' %q' "${BIN}" "${LAUNCH_ARGS[@]}"
  printf '\n[run-demo] URL would be: http://127.0.0.1:%s/\n' "${PORT}"
  printf '[run-demo] Zero build/start/write actions performed.\n'
  exit 0
fi

mkdir -p "${RUN_DIR}"
rm -f "${DEMO_DB}" "${DEMO_DB}-shm" "${DEMO_DB}-wal" "${LOG_FILE}" "${PID_FILE}"

CHILD_PID=""
cleanup() {
  if [[ -n "${CHILD_PID}" ]] && kill -0 "${CHILD_PID}" 2>/dev/null; then
    kill "${CHILD_PID}" 2>/dev/null || true
    wait "${CHILD_PID}" 2>/dev/null || true
  fi
  rm -rf "${RUN_DIR}"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# Sample data must not change because a GITHUB_TOKEN happens to be set.
TEAMD_GITHUB_SYNC_SEC=0 "${BIN}" "${LAUNCH_ARGS[@]}" >"${LOG_FILE}" 2>&1 &
CHILD_PID=$!
printf '%s' "${CHILD_PID}" >"${PID_FILE}"

ready=0
for _ in $(seq 1 40); do
  if curl -fsS "http://127.0.0.1:${PORT}/health" >/dev/null 2>&1; then
    ready=1
    break
  fi
  if ! kill -0 "${CHILD_PID}" 2>/dev/null; then
    break
  fi
  sleep 0.2
done

if [[ "${ready}" != "1" ]]; then
  echo "[run-demo] Failed to start demo playground. Recent log:" >&2
  tail -n 30 "${LOG_FILE}" >&2 2>/dev/null || true
  exit 1
fi

cat <<EOF
============================================================
 peers-team demo playground is ready
 Console:   http://127.0.0.1:${PORT}/
 Health:    http://127.0.0.1:${PORT}/health
 Temp DB:   ${DEMO_DB} (deleted automatically on exit)

 Quick demo tips:
   1. Open the Console URL above (most terminals make it clickable).
   2. Open ⑥ 팀원·장치 -> + 새 장치 연결 to try device/MCP onboarding.
   3. Press Ctrl-C here when done; the temporary database is removed.
============================================================
EOF

wait "${CHILD_PID}"
