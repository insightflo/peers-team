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
DRY_RUN=0
PASS_ARGS=()

usage() {
  cat <<'EOF'
Usage:
  scripts/run-teamd.sh [--dry-run] [-- teamd flags...]

Environment:
  TEAMD_HOST          Listen host (default: 127.0.0.1)
  TEAMD_PORT          Listen port (default: 8787)
  TEAMD_DB            SQLite path (default: ./teamd.db)
  TEAMD_EVIDENCE_DIR  Evidence directory (default: ./.teamd-evidence)
  TEAMD_SEED          1/true/yes enables demo seed data (default: 1)
  TEAMD_WATCHDOG_SEC  Watchdog seconds, 0 disables (default: 15)
  TEAMD_WEB_DIR       Optional web directory override
  TEAMD_BIN           teamd binary path (default: ./target/release/teamd)

Wrapper options:
  --dry-run           Print the exact launch command without building or starting
  -h, --help          Show this help message

Examples:
  scripts/run-teamd.sh
  TEAMD_PORT=8788 scripts/run-teamd.sh --watchdog-sec 0
  scripts/run-teamd.sh --dry-run --port 8790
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
EFFECTIVE_PORT="${cli_port:-${TEAMD_PORT}}"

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

if [[ ! -x "${TEAMD_BIN}" ]]; then
  echo "[run-teamd] teamd binary missing: ${TEAMD_BIN}" >&2
  echo "[run-teamd] Build it with:   cargo build --release -p teamd" >&2
  echo "[run-teamd] Or install with: bash scripts/install.sh --yes" >&2
  if [[ "${DRY_RUN}" == "0" ]]; then
    if command -v cargo >/dev/null 2>&1 && [[ -f "${REPO_ROOT}/Cargo.toml" ]]; then
      echo "[run-teamd] Building release binary now (first build can take several minutes)..."
      cargo build --release --manifest-path "${REPO_ROOT}/Cargo.toml" -p teamd
    else
      echo "[run-teamd] cargo is unavailable here; run one of the exact commands above." >&2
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
  echo "[run-teamd] Port ${EFFECTIVE_PORT} is already in use${owner_text}." >&2
  echo "[run-teamd] Override with: TEAMD_PORT=$((EFFECTIVE_PORT + 1)) scripts/run-teamd.sh" >&2
  echo "[run-teamd] Or pass:       scripts/run-teamd.sh --port $((EFFECTIVE_PORT + 1))" >&2
  if [[ "${DRY_RUN}" == "0" ]]; then
    exit 1
  fi
fi

ARGS=(
  --host "${TEAMD_HOST}"
  --port "${EFFECTIVE_PORT}"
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
echo " URL:          http://${TEAMD_HOST}:${EFFECTIVE_PORT}/"
echo " Health:       http://${TEAMD_HOST}:${EFFECTIVE_PORT}/health"
echo " DB:           ${TEAMD_DB}"
echo " Evidence Dir: ${TEAMD_EVIDENCE_DIR}"
echo " Seed:         ${TEAMD_SEED}"
if [[ -n "${TEAMD_WEB_DIR}" ]]; then
  echo " Web Dir:      ${TEAMD_WEB_DIR}"
fi
echo "========================================"

if [[ "${DRY_RUN}" == "1" ]]; then
  printf '[run-teamd] DRY-RUN command:'
  printf ' %q' "${TEAMD_BIN}" ${ARGS[@]+"${ARGS[@]}"} ${PASS_ARGS[@]+"${PASS_ARGS[@]}"}
  printf '\n[run-teamd] Zero build/start actions performed.\n'
  exit 0
fi

exec "${TEAMD_BIN}" ${ARGS[@]+"${ARGS[@]}"} ${PASS_ARGS[@]+"${PASS_ARGS[@]}"}
