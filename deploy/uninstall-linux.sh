#!/usr/bin/env bash
# uninstall-linux.sh — Safe Linux systemd uninstaller for peers-team services.
#
# Removes systemd units and immutable binaries under /opt/peers-team while
# PRESERVING persistent data (/var/lib/peers-team/) and configs (/etc/peers-team/)
# by default (--keep-data).
#
# Destructive purge of SQLite DB, evidence, relay host keys, and env files
# requires BOTH --purge-data AND --confirm-purge.
#
# --help and --dry-run execute BEFORE any root or systemctl checks.

set -euo pipefail

DRY_RUN=0
PURGE_DATA=0
CONFIRM_PURGE=0
ONLY_SCOPE="all"

BASE_DIR="/opt/peers-team"
DATA_DIR="/var/lib/peers-team"
CONFIG_DIR="/etc/peers-team"
SYSTEMD_DIR="/etc/systemd/system"

usage() {
  cat <<'EOF'
Usage:
  deploy/uninstall-linux.sh --dry-run [OPTIONS]
  sudo deploy/uninstall-linux.sh [--keep-data] [--only <all|relay|teamd|tunnel>]
  sudo deploy/uninstall-linux.sh --purge-data --confirm-purge [--only <all|relay|teamd|tunnel>]

Safe Linux systemd uninstaller for peers-relay, peers-relay-tunnel, and peers-teamd.

Options:
  --dry-run             Preview every planned action; requires no root and makes zero changes
  --keep-data           (DEFAULT) Preserve /var/lib/peers-team/ and /etc/peers-team/
  --purge-data          Delete /var/lib/peers-team/, /etc/peers-team/, and service users
                        (MUST be paired with --confirm-purge)
  --confirm-purge       Explicit safety acknowledgement required when --purge-data is set
  --only <SCOPE>        Limit unit removal to: all (default), relay, teamd, or tunnel
  -h, --help            Show this help message and exit 0

Examples:
  # Preview uninstall safely without root:
  bash deploy/uninstall-linux.sh --dry-run

  # Uninstall binaries & systemd units while preserving DB, host key, and env files:
  sudo bash deploy/uninstall-linux.sh --keep-data

  # Full destructive teardown (removes DB, evidence, host key, and /etc/peers-team):
  sudo bash deploy/uninstall-linux.sh --purge-data --confirm-purge
EOF
}

log() {
  printf '[uninstall-linux] %s\n' "$*"
}

die() {
  printf '[uninstall-linux] ERROR: %s\n' "$*" >&2
  exit 1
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
      --dry-run)
        DRY_RUN=1
        ;;
      --keep-data)
        PURGE_DATA=0
        ;;
      --purge-data)
        PURGE_DATA=1
        ;;
      --confirm-purge)
        CONFIRM_PURGE=1
        ;;
      --only)
        if [[ -z "$val" ]]; then
          [[ $# -ge 2 ]] || { echo "[uninstall-linux] ERROR: Missing value for --only" >&2; exit 2; }
          val="$2"
          shift
        fi
        ONLY_SCOPE="$val"
        ;;
      *)
        echo "[uninstall-linux] ERROR: Unknown argument: $1 (run with --help)" >&2
        exit 2
        ;;
    esac
    shift
  done
}

parse_args "$@"

case "$ONLY_SCOPE" in
  all|relay|teamd|tunnel) ;;
  *)
    echo "[uninstall-linux] ERROR: Invalid --only value '${ONLY_SCOPE}' (expected: all, relay, teamd, tunnel)" >&2
    exit 2
    ;;
esac

if [[ "$PURGE_DATA" -eq 1 && "$CONFIRM_PURGE" -ne 1 ]]; then
  cat >&2 <<'EOF'
[uninstall-linux] REFUSED: --purge-data permanently deletes:
  - /var/lib/peers-team/  (SQLite DB, verification evidence, Ed25519 relay host key)
  - /etc/peers-team/      (relay.env, teamd.env, tunnel.env)
Re-run with BOTH --purge-data AND --confirm-purge (or use --keep-data to preserve data).
EOF
  exit 2
fi

UNITS=()
case "$ONLY_SCOPE" in
  all)    UNITS=("peers-relay-tunnel.service" "peers-relay.service" "peers-teamd.service") ;;
  relay)  UNITS=("peers-relay.service") ;;
  teamd)  UNITS=("peers-teamd.service") ;;
  tunnel) UNITS=("peers-relay-tunnel.service") ;;
esac

USERS=()
case "$ONLY_SCOPE" in
  all)    USERS=("peers-relay" "peers-teamd") ;;
  relay)  USERS=("peers-relay") ;;
  teamd)  USERS=("peers-teamd") ;;
  tunnel) USERS=() ;;
esac

print_plan() {
  local mode_label="KEEP-DATA (default — preserves DB, host key & /etc/peers-team)"
  if [[ "$PURGE_DATA" -eq 1 ]]; then
    mode_label="PURGE-DATA (DESTRUCTIVE — deletes /var/lib/peers-team & /etc/peers-team)"
  fi

  cat <<EOF
[uninstall-linux] Plan (dry_run=${DRY_RUN}, scope=${ONLY_SCOPE}, mode=${mode_label})
  1. Stop & disable systemd units:
$(for u in "${UNITS[@]}"; do printf '     - %s (remove %s/%s)\n' "$u" "$SYSTEMD_DIR" "$u"; done)
  2. Reload systemd daemon (systemctl daemon-reload)
EOF

  if [[ "$ONLY_SCOPE" == "all" ]]; then
    printf '  3. Remove immutable binaries & symlink: %s\n' "$BASE_DIR"
  else
    printf '  3. Preserve %s (partial --only=%s uninstall; remove manually if no other units remain)\n' "$BASE_DIR" "$ONLY_SCOPE"
  fi

  if [[ "$PURGE_DATA" -eq 1 ]]; then
    printf '  4. PURGE data directory:   %s\n' "$DATA_DIR"
    printf '  5. PURGE config directory: %s\n' "$CONFIG_DIR"
    if [[ ${#USERS[@]} -gt 0 ]]; then
      printf '  6. Remove system user(s):  %s\n' "${USERS[*]}"
    fi
  else
    printf '  4. PRESERVE data directory:   %s\n' "$DATA_DIR"
    printf '  5. PRESERVE config directory: %s\n' "$CONFIG_DIR"
    printf '  6. PRESERVE system users/groups\n'
  fi
}

print_plan

if [[ "$DRY_RUN" -eq 1 ]]; then
  log "DRY-RUN complete — zero files modified, zero services stopped."
  exit 0
fi

if [[ "$(uname -s)" != "Linux" ]]; then
  die "Live uninstall is Linux-only (detected: $(uname -s)). Use --dry-run to preview."
fi

if [[ "$(id -u)" -ne 0 ]]; then
  die "Must run as root (try: sudo bash deploy/uninstall-linux.sh ...)"
fi

if ! command -v systemctl >/dev/null 2>&1; then
  die "systemctl not found on this host."
fi

for u in "${UNITS[@]}"; do
  if systemctl list-unit-files "$u" >/dev/null 2>&1; then
    log "Stopping and disabling ${u}..."
    systemctl stop "$u" 2>/dev/null || true
    systemctl disable "$u" 2>/dev/null || true
  fi
  unit_path="${SYSTEMD_DIR}/${u}"
  if [[ -f "$unit_path" ]]; then
    log "Removing ${unit_path}"
    rm -f "$unit_path"
  fi
done

log "Reloading systemd daemon..."
systemctl daemon-reload
systemctl reset-failed 2>/dev/null || true

if [[ "$ONLY_SCOPE" == "all" ]]; then
  if [[ -d "$BASE_DIR" || -L "$BASE_DIR" ]]; then
    log "Removing ${BASE_DIR}"
    rm -rf "$BASE_DIR"
  fi
fi

if [[ "$PURGE_DATA" -eq 1 ]]; then
  if [[ -d "$DATA_DIR" ]]; then
    log "Purging ${DATA_DIR}"
    rm -rf "$DATA_DIR"
  fi
  if [[ -d "$CONFIG_DIR" ]]; then
    log "Purging ${CONFIG_DIR}"
    rm -rf "$CONFIG_DIR"
  fi
  for usr in ${USERS[@]+"${USERS[@]}"}; do
    if id "$usr" >/dev/null 2>&1; then
      log "Removing system user ${usr}"
      userdel "$usr" 2>/dev/null || true
    fi
    if getent group "$usr" >/dev/null 2>&1; then
      groupdel "$usr" 2>/dev/null || true
    fi
  done
  log "Uninstall complete (all data & configs purged)."
else
  log "Uninstall complete. Preserved ${DATA_DIR} and ${CONFIG_DIR}."
fi
