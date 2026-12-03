#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

TEAMD_HOST="${TEAMD_HOST:-127.0.0.1}"
TEAMD_PORT="${TEAMD_PORT:-8787}"
TEAMD_DB="${TEAMD_DB:-${REPO_ROOT}/teamd.db}"
TEAMD_EVIDENCE_DIR="${TEAMD_EVIDENCE_DIR:-${REPO_ROOT}/.teamd-evidence}"
TEAMD_SEED="${TEAMD_SEED:-1}"
TEAMD_WATCHDOG_SEC="${TEAMD_WATCHDOG_SEC:-15}"
TEAMD_WEB_DIR="${TEAMD_WEB_DIR:-}"
TEAMD_BIN="${TEAMD_BIN:-${REPO_ROOT}/target/release/teamd}"

if [[ ! -x "${TEAMD_BIN}" ]]; then
  echo "[run-teamd] Building release binary: ${TEAMD_BIN}"
  cargo build --release --manifest-path "${REPO_ROOT}/Cargo.toml" -p teamd
fi

ARGS=(
  --host "${TEAMD_HOST}"
  --port "${TEAMD_PORT}"
  --db "${TEAMD_DB}"
  --evidence-dir "${TEAMD_EVIDENCE_DIR}"
  --watchdog-sec "${TEAMD_WATCHDOG_SEC}"
)

case "${TEAMD_SEED}" in
  1|true|TRUE|yes|YES)
    ARGS+=(--seed)
    ;;
esac

if [[ -n "${TEAMD_WEB_DIR}" ]]; then
  ARGS+=(--web-dir "${TEAMD_WEB_DIR}")
fi

echo "========================================"
echo " peers-team teamd (Rust)"
echo " URL:          http://${TEAMD_HOST}:${TEAMD_PORT}/"
echo " Health:       http://${TEAMD_HOST}:${TEAMD_PORT}/health"
echo " DB:           ${TEAMD_DB}"
echo " Evidence Dir: ${TEAMD_EVIDENCE_DIR}"
echo " Seed:         ${TEAMD_SEED}"
if [[ -n "${TEAMD_WEB_DIR}" ]]; then
  echo " Web Dir:      ${TEAMD_WEB_DIR}"
fi
echo "========================================"

exec "${TEAMD_BIN}" "${ARGS[@]}" "$@"
