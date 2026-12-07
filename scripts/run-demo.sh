#!/usr/bin/env bash
set -euo pipefail

# Non-destructive populated demo playground on :8788 (isolated from live :8787 DB)
REPO_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${REPO_DIR}/target/release/teamd"
DEMO_DB="${HOME}/.local/state/peers-team/demo-playground.db"
LOG_FILE="${HOME}/.local/state/peers-team/demo-playground.log"
PORT="${PEERS_TEAM_DEMO_PORT:-8788}"

mkdir -p "$(dirname "${DEMO_DB}")"

if [ ! -x "${BIN}" ]; then
  echo "Building release teamd..."
  (cd "${REPO_DIR}" && cargo build --release -p teamd)
fi

case "${1:-start}" in
  reset)
    pkill -f "demo-playground\.db" 2>/dev/null || true
    rm -f "${DEMO_DB}" "${DEMO_DB}-shm" "${DEMO_DB}-wal"
    ;;
  stop)
    pkill -f "demo-playground\.db" 2>/dev/null || true
    echo "Stopped demo playground."
    exit 0
    ;;
esac

if curl -sf "http://127.0.0.1:${PORT}/health" >/dev/null 2>&1; then
  echo "Demo playground already running at http://127.0.0.1:${PORT}/"
  exit 0
fi

nohup "${BIN}" \
  --host 127.0.0.1 \
  --port "${PORT}" \
  --db "${DEMO_DB}" \
  --seed \
  --watchdog-sec 0 \
  >"${LOG_FILE}" 2>&1 </dev/null &

for _ in $(seq 1 30); do
  if curl -sf "http://127.0.0.1:${PORT}/health" >/dev/null 2>&1; then
    echo "Demo playground ready at http://127.0.0.1:${PORT}/ (DB: ${DEMO_DB})"
    exit 0
  fi
  sleep 0.2
done

echo "Failed to start demo playground. Check ${LOG_FILE}" >&2
exit 1
