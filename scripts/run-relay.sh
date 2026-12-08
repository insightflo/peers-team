#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

PEERS_RELAY_HOST="${PEERS_RELAY_HOST:-127.0.0.1}"
PEERS_RELAY_PORT="${PEERS_RELAY_PORT:-7788}"
PEERS_RELAY_PUBLIC_ORIGIN="${PEERS_RELAY_PUBLIC_ORIGIN:-}"
PEERS_RELAY_TRUST_PROXY_HEADERS="${PEERS_RELAY_TRUST_PROXY_HEADERS:-}"
PEERS_RELAY_BIN="${PEERS_RELAY_BIN:-${REPO_ROOT}/target/release/peers-relay}"

if [[ ! -x "${PEERS_RELAY_BIN}" ]]; then
  echo "[run-relay] Building release binary: ${PEERS_RELAY_BIN}"
  cargo build --release --manifest-path "${REPO_ROOT}/Cargo.toml" -p peers-relay
fi

ARGS=(
  --host "${PEERS_RELAY_HOST}"
  --port "${PEERS_RELAY_PORT}"
)

if [[ -n "${PEERS_RELAY_PUBLIC_ORIGIN}" ]]; then
  ARGS+=(--public-origin "${PEERS_RELAY_PUBLIC_ORIGIN}")
fi
if [[ "${PEERS_RELAY_TRUST_PROXY_HEADERS}" == "1" || "${PEERS_RELAY_TRUST_PROXY_HEADERS}" == "true" ]]; then
  ARGS+=(--trust-proxy-headers)
fi

echo "========================================"
echo " peers-relay (Blind E2EE Relay · Rust)"
echo " Listen:        http://${PEERS_RELAY_HOST}:${PEERS_RELAY_PORT}"
echo " Health:        http://${PEERS_RELAY_HOST}:${PEERS_RELAY_PORT}/healthz"
echo " Host WS:       ws://${PEERS_RELAY_HOST}:${PEERS_RELAY_PORT}/v1/host/<hostId>"
echo " Client WS:     ws://${PEERS_RELAY_HOST}:${PEERS_RELAY_PORT}/v1/client/<hostId>"
echo " Pair Lookup:   http://${PEERS_RELAY_HOST}:${PEERS_RELAY_PORT}/v1/pair/<slot>"
if [[ -n "${PEERS_RELAY_PUBLIC_ORIGIN}" ]]; then
  echo " Public Origin: ${PEERS_RELAY_PUBLIC_ORIGIN}"
fi
echo "========================================"

exec "${PEERS_RELAY_BIN}" "${ARGS[@]}" "$@"
