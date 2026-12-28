#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

TEAMD_URL_INPUT="${TEAMD_URL:-}"
PEERS_RELAY_URL="${PEERS_RELAY_URL:-}"
PEERS_RELAY_HOST_ID="${PEERS_RELAY_HOST_ID:-}"
PEERS_RELAY_HOST_PUB="${PEERS_RELAY_HOST_PUB:-}"
PEERS_HOST_ID="${PEERS_HOST_ID:-$(hostname -s 2>/dev/null || hostname)}"
PEERS_DEVICE_TOKEN="${PEERS_DEVICE_TOKEN:-}"
PEERS_DEVICE_TOKEN_FILE="${PEERS_DEVICE_TOKEN_FILE:-}"
PEERS_OUTBOX="${PEERS_OUTBOX:-}"
PEERS_VERIFY_DIR="${PEERS_VERIFY_DIR:-}"
PEERS_TASK_MAP="${PEERS_TASK_MAP:-}"
PEERS_DGATE_DB="${PEERS_DGATE_DB:-}"
PEERS_INTERVAL_SEC="${PEERS_INTERVAL_SEC:-5.0}"
REPORTER_BIN="${REPORTER_BIN:-${REPO_ROOT}/target/release/peers-reporter}"
DRY_RUN=0
PASS_ARGS=()

usage() {
  cat <<'EOF'
Usage:
  scripts/run-reporter.sh [--dry-run] [-- peers-reporter flags...]

Direct local/remote teamd mode (recommended: token file):
  PEERS_DEVICE_TOKEN_FILE=/path/to/token TEAMD_URL=http://127.0.0.1:8787 scripts/run-reporter.sh

Direct local/remote teamd mode (env):
  PEERS_DEVICE_TOKEN=<TOKEN> TEAMD_URL=http://127.0.0.1:8787 scripts/run-reporter.sh

Blind E2EE relay mode:
  PEERS_DEVICE_TOKEN_FILE=/path/to/token \
  PEERS_RELAY_URL=wss://relay.example.com \
  PEERS_RELAY_HOST_ID=<TEAMD_HOST_ID> \
  PEERS_RELAY_HOST_PUB=<TEAMD_SIGN_PUB> \
  scripts/run-reporter.sh

Environment:
  PEERS_DEVICE_TOKEN_FILE  Path to file containing device Bearer token (recommended)
  PEERS_DEVICE_TOKEN       Device Bearer token (never printed; passed via env when supported)
  TEAMD_URL            Direct teamd URL (default: http://127.0.0.1:8787 when relay is unset)
  PEERS_RELAY_URL      Blind E2EE relay WebSocket URL
  PEERS_RELAY_HOST_ID  Target teamd relay host_id (not the same as PEERS_HOST_ID)
  PEERS_RELAY_HOST_PUB Target teamd pinned Ed25519 sign_pub
  PEERS_HOST_ID        Local reporter peer identity passed as --peer-id
  PEERS_OUTBOX         Outbox directory (default: reporter built-in default)
  REPORTER_BIN         peers-reporter binary path

Wrapper options:
  --dry-run            Print the exact launch command without building or starting
  -h, --help           Show this help message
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
    --)
      shift
      while [[ $# -gt 0 ]]; do
        PASS_ARGS+=("$1")
        shift
      done
      ;;
    *)
      PASS_ARGS+=("$1")
      shift
      ;;
  esac
done

has_flag() {
  local wanted="$1"
  local arg
  if (( ${#PASS_ARGS[@]} )); then
    for arg in "${PASS_ARGS[@]}"; do
      [[ "${arg}" == "${wanted}" || "${arg}" == "${wanted}="* ]] && return 0
    done
  fi
  return 1
}

get_flag_value() {
  local wanted="$1"
  local i=0
  local count="${#PASS_ARGS[@]}"
  while (( i < count )); do
    local arg="${PASS_ARGS[$i]}"
    if [[ "${arg}" == "${wanted}" ]]; then
      if (( i + 1 < count )); then
        printf '%s' "${PASS_ARGS[$((i + 1))]}"
        return 0
      fi
      return 1
    elif [[ "${arg}" == "${wanted}="* ]]; then
      printf '%s' "${arg#*=}"
      return 0
    fi
    (( i += 1 ))
  done
  return 1
}

strip_flag_with_value() {
  local wanted="$1"
  local filtered=()
  local skip_next=0
  local arg
  if (( ${#PASS_ARGS[@]} )); then
    for arg in "${PASS_ARGS[@]}"; do
      if [[ "${skip_next}" == "1" ]]; then
        skip_next=0
        continue
      fi
      if [[ "${arg}" == "${wanted}" ]]; then
        skip_next=1
        continue
      fi
      if [[ "${arg}" == "${wanted}="* ]]; then
        continue
      fi
      filtered+=("${arg}")
    done
  fi
  PASS_ARGS=()
  if (( ${#filtered[@]} )); then
    PASS_ARGS=("${filtered[@]}")
  fi
}

normalize_flag_eq() {
  local wanted="$1"
  local normalized=()
  local arg
  if (( ${#PASS_ARGS[@]} )); then
    for arg in "${PASS_ARGS[@]}"; do
      if [[ "${arg}" == "${wanted}="* ]]; then
        normalized+=("${wanted}" "${arg#*=}")
      else
        normalized+=("${arg}")
      fi
    done
  fi
  PASS_ARGS=()
  if (( ${#normalized[@]} )); then
    PASS_ARGS=("${normalized[@]}")
  fi
}

read_token_file_value() {
  local path="$1"
  if [[ ! -f "${path}" || ! -r "${path}" ]]; then
    echo "[run-reporter] Token file is missing or unreadable: ${path}" >&2
    return 1
  fi
  local raw trimmed
  raw="$(<"${path}")"
  trimmed="${raw#"${raw%%[![:space:]]*}"}"
  trimmed="${trimmed%"${trimmed##*[![:space:]]}"}"
  if [[ -z "${trimmed}" ]]; then
    echo "[run-reporter] Token file is empty: ${path}" >&2
    return 1
  fi
  printf '%s' "${trimmed}"
}

first_run_guidance() {
  local console_url="${TEAMD_URL_INPUT:-http://127.0.0.1:8787}"
  cat >&2 <<EOF
[run-reporter] First-run setup is incomplete.
[run-reporter] Open the Console: ${console_url} -> ⑥ 팀원·장치 -> + 새 장치 연결
[run-reporter] Copy the issued device token into a chmod 600 file (recommended) or env var, then run:

  Direct teamd:
    PEERS_DEVICE_TOKEN_FILE='/path/to/token' TEAMD_URL='http://127.0.0.1:8787' scripts/run-reporter.sh

  Blind E2EE relay:
    PEERS_DEVICE_TOKEN_FILE='/path/to/token' PEERS_RELAY_URL='wss://relay.example.com' PEERS_RELAY_HOST_ID='<TEAMD_HOST_ID>' PEERS_RELAY_HOST_PUB='<TEAMD_SIGN_PUB>' scripts/run-reporter.sh
EOF
}

missing=()
if ! has_flag --token && ! has_flag --token-file && [[ -z "${PEERS_DEVICE_TOKEN}" && -z "${PEERS_DEVICE_TOKEN_FILE}" ]]; then
  missing+=("PEERS_DEVICE_TOKEN_FILE or PEERS_DEVICE_TOKEN")
fi
if ! has_flag --teamd-url && ! has_flag --relay-url && [[ -z "${TEAMD_URL_INPUT}" && -z "${PEERS_RELAY_URL}" ]]; then
  # The local default is convenient, but a first-time remote worker should make an explicit choice.
  missing+=("TEAMD_URL or PEERS_RELAY_URL")
fi

if [[ "${#missing[@]}" -gt 0 ]]; then
  printf '[run-reporter] Missing required setting(s): %s\n' "${missing[*]}" >&2
  first_run_guidance
  if [[ "${DRY_RUN}" == "0" ]]; then
    exit 1
  fi
fi

if [[ -n "${PEERS_RELAY_URL}" || "$(has_flag --relay-url && echo 1 || echo 0)" == "1" ]]; then
  if [[ -z "${PEERS_RELAY_HOST_ID}" && "$(has_flag --relay-host-id && echo 1 || echo 0)" == "0" ]] || [[ -z "${PEERS_RELAY_HOST_PUB}" && "$(has_flag --relay-host-pub && echo 1 || echo 0)" == "0" ]]; then
    echo "[run-reporter] Relay mode requires PEERS_RELAY_HOST_ID and PEERS_RELAY_HOST_PUB (or matching --relay-host-id/--relay-host-pub flags)." >&2
    first_run_guidance
    if [[ "${DRY_RUN}" == "0" ]]; then
      exit 1
    fi
  fi
fi

if [[ ! -x "${REPORTER_BIN}" ]]; then
  echo "[run-reporter] peers-reporter binary missing: ${REPORTER_BIN}" >&2
  echo "[run-reporter] Build it with:   cargo build --release -p peers-reporter" >&2
  echo "[run-reporter] Or install with: bash scripts/install.sh --yes" >&2
  if [[ "${DRY_RUN}" == "0" ]]; then
    if command -v cargo >/dev/null 2>&1 && [[ -f "${REPO_ROOT}/Cargo.toml" ]]; then
      echo "[run-reporter] Building release binary now (first build can take several minutes)..."
      cargo build --release --manifest-path "${REPO_ROOT}/Cargo.toml" -p peers-reporter
    else
      echo "[run-reporter] cargo is unavailable here; run one of the exact commands above." >&2
      exit 1
    fi
  fi
fi

ARGS=(
  --peer-id "${PEERS_HOST_ID}"
  --interval-sec "${PEERS_INTERVAL_SEC}"
)

if [[ -n "${PEERS_RELAY_URL}" || "$(has_flag --relay-url && echo 1 || echo 0)" == "1" ]]; then
  if [[ -n "${TEAMD_URL_INPUT}" ]] && ! has_flag --teamd-url; then
    ARGS+=(--teamd-url "${TEAMD_URL_INPUT}")
  fi
  if [[ -n "${PEERS_RELAY_URL}" ]] && ! has_flag --relay-url; then
    ARGS+=(--relay-url "${PEERS_RELAY_URL}")
  fi
  if [[ -n "${PEERS_RELAY_HOST_ID}" ]] && ! has_flag --relay-host-id; then
    ARGS+=(--relay-host-id "${PEERS_RELAY_HOST_ID}")
  fi
  if [[ -n "${PEERS_RELAY_HOST_PUB}" ]] && ! has_flag --relay-host-pub; then
    ARGS+=(--relay-host-pub "${PEERS_RELAY_HOST_PUB}")
  fi
else
  TEAMD_URL="${TEAMD_URL_INPUT:-http://127.0.0.1:8787}"
  if ! has_flag --teamd-url; then
    ARGS+=(--teamd-url "${TEAMD_URL}")
  fi
fi

SUPPORTS_TOKEN_FILE=0
if [[ -x "${REPORTER_BIN}" ]]; then
  HELP_OUT="$("${REPORTER_BIN}" --help 2>&1 || true)"
  if grep -q -- '--token-file' <<<"${HELP_OUT}"; then
    SUPPORTS_TOKEN_FILE=1
  fi
elif [[ "${DRY_RUN}" == "1" ]]; then
  SUPPORTS_TOKEN_FILE=1
fi

if [[ "${SUPPORTS_TOKEN_FILE}" == "1" ]]; then
  if has_flag --token; then
    echo "[run-reporter] WARNING: --token exposes credentials in argv; prefer --token-file or PEERS_DEVICE_TOKEN." >&2
  elif has_flag --token-file; then
    normalize_flag_eq --token-file
    unset PEERS_TEAM_TOKEN PEERS_DEVICE_TOKEN
  elif [[ -n "${PEERS_DEVICE_TOKEN_FILE}" ]]; then
    ARGS+=(--token-file "${PEERS_DEVICE_TOKEN_FILE}")
    unset PEERS_TEAM_TOKEN PEERS_DEVICE_TOKEN
  elif [[ -n "${PEERS_DEVICE_TOKEN}" ]]; then
    unset PEERS_TEAM_TOKEN
    export PEERS_DEVICE_TOKEN
  fi
else
  echo "[run-reporter] WARNING: ${REPORTER_BIN} does not support --token-file; using legacy --token argv fallback. Upgrade peers-reporter to avoid exposing credentials in argv." >&2
  if ! has_flag --token; then
    TOKEN_FILE_SRC=""
    TOKEN_FILE_SPECIFIED=0
    if has_flag --token-file; then
      TOKEN_FILE_SPECIFIED=1
      TOKEN_FILE_SRC="$(get_flag_value --token-file || true)"
      strip_flag_with_value --token-file
    elif [[ -n "${PEERS_DEVICE_TOKEN_FILE}" ]]; then
      TOKEN_FILE_SPECIFIED=1
      TOKEN_FILE_SRC="${PEERS_DEVICE_TOKEN_FILE}"
    fi

    if [[ "${TOKEN_FILE_SPECIFIED}" == "1" ]]; then
      unset PEERS_TEAM_TOKEN PEERS_DEVICE_TOKEN
      if [[ -z "${TOKEN_FILE_SRC}" ]]; then
        echo "[run-reporter] Missing path for --token-file." >&2
        if [[ "${DRY_RUN}" == "0" ]]; then
          exit 1
        fi
      elif TOKEN_VAL="$(read_token_file_value "${TOKEN_FILE_SRC}")"; then
        ARGS+=(--token "${TOKEN_VAL}")
      elif [[ "${DRY_RUN}" == "0" ]]; then
        exit 1
      fi
    elif [[ -n "${PEERS_DEVICE_TOKEN}" ]]; then
      unset PEERS_TEAM_TOKEN
      ARGS+=(--token "${PEERS_DEVICE_TOKEN}")
    fi
  fi
fi
if [[ -n "${PEERS_OUTBOX}" ]] && ! has_flag --outbox; then
  ARGS+=(--outbox "${PEERS_OUTBOX}")
fi
if [[ -n "${PEERS_VERIFY_DIR}" ]] && ! has_flag --verify-dir; then
  ARGS+=(--verify-dir "${PEERS_VERIFY_DIR}")
fi
if [[ -n "${PEERS_TASK_MAP}" ]] && ! has_flag --task-map; then
  ARGS+=(--task-map "${PEERS_TASK_MAP}")
fi
if [[ -n "${PEERS_DGATE_DB}" ]] && ! has_flag --dgate-db; then
  ARGS+=(--dgate-db "${PEERS_DGATE_DB}")
fi

echo "========================================"
echo " peers-reporter (Rust)"
if [[ -n "${PEERS_RELAY_URL}" || "$(has_flag --relay-url && echo 1 || echo 0)" == "1" ]]; then
  echo " Mode:       Blind E2EE relay"
  echo " Relay URL:  ${PEERS_RELAY_URL:-(via --relay-url)}"
else
  echo " Mode:       Direct teamd"
  echo " teamd URL:  ${TEAMD_URL_INPUT:-http://127.0.0.1:8787}"
fi
echo " Peer ID:    ${PEERS_HOST_ID}"
echo " Token:      (hidden)"
if [[ -n "${PEERS_VERIFY_DIR}" ]]; then
  echo " Verify Dir: ${PEERS_VERIFY_DIR}"
fi
if [[ -n "${PEERS_DGATE_DB}" ]]; then
  echo " dgate DB:   ${PEERS_DGATE_DB}"
fi
echo "========================================"

if [[ "${DRY_RUN}" == "1" ]]; then
  DISPLAY_ARGS=()
  hide_next=0
  for arg in ${ARGS[@]+"${ARGS[@]}"} ${PASS_ARGS[@]+"${PASS_ARGS[@]}"}; do
    if [[ "${hide_next}" == "1" ]]; then
      DISPLAY_ARGS+=("<hidden>")
      hide_next=0
      continue
    fi
    case "${arg}" in
      --token)
        DISPLAY_ARGS+=("${arg}")
        hide_next=1
        ;;
      --token=*)
        DISPLAY_ARGS+=("--token=<hidden>")
        ;;
      *)
        DISPLAY_ARGS+=("${arg}")
        ;;
    esac
  done
  printf '[run-reporter] DRY-RUN command:'
  printf ' %q' "${REPORTER_BIN}" ${DISPLAY_ARGS[@]+"${DISPLAY_ARGS[@]}"}
  printf '\n[run-reporter] Zero build/start actions performed; secrets are redacted.\n'
  exit 0
fi

exec "${REPORTER_BIN}" ${ARGS[@]+"${ARGS[@]}"} ${PASS_ARGS[@]+"${PASS_ARGS[@]}"}
