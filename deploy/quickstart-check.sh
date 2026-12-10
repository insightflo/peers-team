#!/usr/bin/env bash
# quickstart-check.sh — Read-only post-deploy smoke verifier for peers-team.
#
# Checks:
#   1. GET /health          (HTTP 200 + JSON ok:true)
#   2. GET /                (HTTP 200 + HTML console document)
#   3. GET /api/team/stream (SSE Content-Type: text/event-stream, or 401 when auth is enabled)
#   4. POST /mcp            (Streamable HTTP JSON-RPC `initialize` reachability, zero DB writes)
#   5. Optional GET /healthz on Blind E2EE peers-relay when --relay-url is supplied
#
# Never mutates DB state, never writes files, and never echoes secrets.

set -euo pipefail

TEAMD_URL="${TEAMD_URL:-http://127.0.0.1:8787}"
RELAY_URL=""
MCP_TOKEN_ENV=""
TIMEOUT_SEC=5

usage() {
  cat <<'EOF'
Usage:
  deploy/quickstart-check.sh [OPTIONS]

Read-only post-deploy smoke verifier for teamd and optional peers-relay.

Options:
  --url <TEAMD_URL>         teamd base URL (default: $TEAMD_URL or http://127.0.0.1:8787)
  --relay-url <RELAY_URL>   Optional peers-relay URL (ws://, wss://, http://, https://)
  --mcp-token-env <VAR>     Optional env var name holding a Bearer token for POST /mcp
  --timeout <SECS>          Per-request timeout in seconds (default: 5)
  -h, --help                Show this help message and exit 0

Examples:
  bash deploy/quickstart-check.sh --url http://127.0.0.1:8787
  bash deploy/quickstart-check.sh --url https://team.example.com --relay-url wss://relay.example.com
  PEERS_MCP_TOKEN="..." bash deploy/quickstart-check.sh --url https://team.example.com --mcp-token-env PEERS_MCP_TOKEN
EOF
}

parse_args() {
  while [[ $# -gt 0 ]]; do
    local arg="$1"
    local val=""
    if [[ "$arg" == --*=* ]]; then
      val="${arg#*=}"
      arg="${arg%%=*}"
    fi

    case "$arg" in
      -h|--help)
        usage
        exit 0
        ;;
      --url)
        if [[ -z "$val" ]]; then
          [[ $# -ge 2 ]] || { echo "[quickstart-check] ERROR: Missing value for --url" >&2; exit 2; }
          val="$2"
          shift
        fi
        TEAMD_URL="$val"
        ;;
      --relay-url)
        if [[ -z "$val" ]]; then
          [[ $# -ge 2 ]] || { echo "[quickstart-check] ERROR: Missing value for --relay-url" >&2; exit 2; }
          val="$2"
          shift
        fi
        RELAY_URL="$val"
        ;;
      --mcp-token-env)
        if [[ -z "$val" ]]; then
          [[ $# -ge 2 ]] || { echo "[quickstart-check] ERROR: Missing value for --mcp-token-env" >&2; exit 2; }
          val="$2"
          shift
        fi
        MCP_TOKEN_ENV="$val"
        ;;
      --timeout)
        if [[ -z "$val" ]]; then
          [[ $# -ge 2 ]] || { echo "[quickstart-check] ERROR: Missing value for --timeout" >&2; exit 2; }
          val="$2"
          shift
        fi
        TIMEOUT_SEC="$val"
        ;;
      *)
        echo "[quickstart-check] ERROR: Unknown argument: $1 (run with --help)" >&2
        exit 2
        ;;
    esac
    shift
  done
}

parse_args "$@"

if ! command -v curl >/dev/null 2>&1; then
  echo "[quickstart-check] ERROR: curl is required." >&2
  exit 2
fi

TEAMD_URL="${TEAMD_URL%/}"
PASS_COUNT=0
FAIL_COUNT=0

ok() {
  PASS_COUNT=$((PASS_COUNT + 1))
  printf '[PASS] %s\n' "$*"
}

fail() {
  FAIL_COUNT=$((FAIL_COUNT + 1))
  printf '[FAIL] %s\n' "$*" >&2
}

printf 'peers-team post-deploy smoke check (read-only)\n'
printf 'Target: %s\n' "$TEAMD_URL"
printf '============================================================\n'

# ---------------------------------------------------------------------------
# 1. GET /health
# ---------------------------------------------------------------------------
HEALTH_OUT="$(curl -sS -w '\n%{http_code}' --max-time "$TIMEOUT_SEC" \
  -H 'User-Agent: peers-quickstart-check/0.2.0' \
  "${TEAMD_URL}/health" 2>/dev/null || printf '\n000')"
HEALTH_CODE="${HEALTH_OUT##*$'\n'}"
HEALTH_BODY="${HEALTH_OUT%$'\n'*}"

if [[ "$HEALTH_CODE" == "200" ]] && printf '%s' "$HEALTH_BODY" | grep -q '"ok"[[:space:]]*:[[:space:]]*true'; then
  ok "GET /health -> HTTP 200 (ok:true)"
else
  fail "GET /health -> HTTP ${HEALTH_CODE} (expected 200 with \"ok\":true)"
fi

# ---------------------------------------------------------------------------
# 2. GET / (embedded web console HTML)
# ---------------------------------------------------------------------------
ROOT_OUT="$(curl -sS -w '\n%{http_code}' --max-time "$TIMEOUT_SEC" \
  -H 'User-Agent: peers-quickstart-check/0.2.0' \
  "${TEAMD_URL}/" 2>/dev/null || printf '\n000')"
ROOT_CODE="${ROOT_OUT##*$'\n'}"
ROOT_BODY="${ROOT_OUT%$'\n'*}"

if [[ "$ROOT_CODE" == "200" ]] && printf '%s' "$ROOT_BODY" | grep -qiE '<!doctype html|<html'; then
  ok "GET / -> HTTP 200 (HTML console served)"
else
  fail "GET / -> HTTP ${ROOT_CODE} (expected 200 HTML console)"
fi

# ---------------------------------------------------------------------------
# 3. GET /api/team/stream (SSE Content-Type header check)
# ---------------------------------------------------------------------------
# SSE streams stay open indefinitely; cap total time at 2s and inspect headers only.
SSE_HEADERS="$(curl -sS -D - -o /dev/null --connect-timeout "$TIMEOUT_SEC" --max-time 2 \
  -H 'Accept: text/event-stream' \
  -H 'User-Agent: peers-quickstart-check/0.2.0' \
  "${TEAMD_URL}/api/team/stream" 2>/dev/null || true)"
SSE_STATUS="$(printf '%s\n' "$SSE_HEADERS" | awk 'toupper($1) ~ /^HTTP\// { code=$2 } END { print code }')"

if [[ "$SSE_STATUS" == "200" ]] && printf '%s\n' "$SSE_HEADERS" | grep -qi 'content-type:.*text/event-stream'; then
  ok "GET /api/team/stream -> HTTP 200 (Content-Type: text/event-stream)"
elif [[ "$SSE_STATUS" == "401" ]]; then
  ok "GET /api/team/stream -> HTTP 401 (console auth enabled; SSE endpoint reachable)"
else
  fail "GET /api/team/stream -> HTTP ${SSE_STATUS:-000} (expected 200 text/event-stream or 401 when auth is enabled; check proxy flush_interval -1)"
fi

# ---------------------------------------------------------------------------
# 4. POST /mcp JSON-RPC `initialize` reachability (read-only)
# ---------------------------------------------------------------------------
MCP_BODY='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"quickstart-check","version":"0.2.0"}}}'
MCP_AUTH_HEADER=()
MCP_WITH_TOKEN=0

if [[ -n "$MCP_TOKEN_ENV" ]]; then
  if [[ ! "$MCP_TOKEN_ENV" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]]; then
    fail "POST /mcp -> invalid env var name for --mcp-token-env: ${MCP_TOKEN_ENV}"
  else
    TOKEN_VAL="${!MCP_TOKEN_ENV:-}"
    if [[ -n "$TOKEN_VAL" ]]; then
      MCP_AUTH_HEADER=(-H "Authorization: Bearer ${TOKEN_VAL}")
      MCP_WITH_TOKEN=1
    else
      fail "POST /mcp -> env var ${MCP_TOKEN_ENV} is empty or unset"
    fi
    unset TOKEN_VAL
  fi
fi

MCP_OUT="$(curl -sS -w '\n%{http_code}' --max-time "$TIMEOUT_SEC" \
  -X POST "${TEAMD_URL}/mcp" \
  -H 'Content-Type: application/json' \
  -H 'User-Agent: peers-quickstart-check/0.2.0' \
  ${MCP_AUTH_HEADER[@]+"${MCP_AUTH_HEADER[@]}"} \
  --data "$MCP_BODY" 2>/dev/null || printf '\n000')"
MCP_AUTH_HEADER=()
MCP_CODE="${MCP_OUT##*$'\n'}"
MCP_RESP="${MCP_OUT%$'\n'*}"

if [[ "$MCP_CODE" == "200" ]] && printf '%s' "$MCP_RESP" | grep -q '"peers-team"'; then
  ok "POST /mcp (initialize) -> HTTP 200 (peers-team MCP server ready)"
elif [[ "$MCP_CODE" == "401" && "$MCP_WITH_TOKEN" -eq 0 ]] && printf '%s' "$MCP_RESP" | grep -q '"jsonrpc"'; then
  ok "POST /mcp (initialize) -> HTTP 401 JSON-RPC (endpoint reachable & enforcing Bearer auth)"
elif [[ "$MCP_CODE" == "302" || "$MCP_CODE" == "403" ]]; then
  fail "POST /mcp (initialize) -> HTTP ${MCP_CODE} (proxy/Cloudflare Access may be blocking /mcp; see deploy/cloudflare-access-guide.md)"
else
  fail "POST /mcp (initialize) -> HTTP ${MCP_CODE} (expected 200 peers-team JSON-RPC or 401 Bearer prompt)"
fi

# ---------------------------------------------------------------------------
# 5. Optional Blind E2EE Relay /healthz check
# ---------------------------------------------------------------------------
if [[ -n "$RELAY_URL" ]]; then
  RELAY_HTTP="${RELAY_URL%/}"
  case "$RELAY_HTTP" in
    wss://*) RELAY_HTTP="https://${RELAY_HTTP#wss://}" ;;
    ws://*)  RELAY_HTTP="http://${RELAY_HTTP#ws://}" ;;
    https://*|http://*) ;;
    *)
      fail "Relay URL must start with ws://, wss://, http://, or https:// (got: ${RELAY_URL})"
      RELAY_HTTP=""
      ;;
  esac

  if [[ -n "$RELAY_HTTP" ]]; then
    RELAY_OUT="$(curl -sS -w '\n%{http_code}' --max-time "$TIMEOUT_SEC" \
      -H 'User-Agent: peers-quickstart-check/0.2.0' \
      "${RELAY_HTTP}/healthz" 2>/dev/null || printf '\n000')"
    RELAY_CODE="${RELAY_OUT##*$'\n'}"
    RELAY_RESP="${RELAY_OUT%$'\n'*}"

    if [[ "$RELAY_CODE" == "200" ]] && printf '%s' "$RELAY_RESP" | grep -q '"peers-relay"'; then
      ok "GET ${RELAY_HTTP}/healthz -> HTTP 200 (peers-relay healthy)"
    else
      fail "GET ${RELAY_HTTP}/healthz -> HTTP ${RELAY_CODE} (expected 200 with \"peers-relay\")"
    fi
  fi
fi

printf '============================================================\n'
printf 'Summary: %d passed, %d failed\n' "$PASS_COUNT" "$FAIL_COUNT"

if [[ "$FAIL_COUNT" -gt 0 ]]; then
  exit 1
fi
exit 0
