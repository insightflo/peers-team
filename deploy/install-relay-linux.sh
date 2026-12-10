#!/usr/bin/env bash
# Idempotent Linux bare-metal installer and zero-downtime upgrader for peers-relay.
#
# Installs immutable binaries under /opt/peers-team/releases/<version>/peers-relay,
# atomically switches /opt/peers-team/current, writes a hardened systemd unit, verifies
# GET /healthz, and automatically rolls back to the previous release if healthcheck fails.

set -euo pipefail

SERVICE_NAME="peers-relay.service"
SERVICE_USER="peers-relay"
SERVICE_GROUP="peers-relay"
BASE_DIR="/opt/peers-team"
RELEASES_DIR="${BASE_DIR}/releases"
CURRENT_LINK="${BASE_DIR}/current"
CONFIG_DIR="/etc/peers-team"
ENV_FILE="${CONFIG_DIR}/relay.env"
UNIT_FILE="/etc/systemd/system/${SERVICE_NAME}"

BINARY_PATH=""
VERSION=""
PUBLIC_ORIGIN=""
RELAY_HOST="127.0.0.1"
RELAY_PORT="7788"
TRUST_PROXY_HEADERS="0"
FORCE_ENV="0"
KEEP_RELEASES="5"
DRY_RUN="0"
CHECK_ONLY="0"

STAGE_DIR=""
ENV_BACKUP=""
UNIT_BACKUP=""

log() {
  printf '[install-relay] %s\n' "$*"
}

warn() {
  printf '[install-relay] WARNING: %s\n' "$*" >&2
}

die() {
  printf '[install-relay] ERROR: %s\n' "$*" >&2
  exit 1
}

cleanup() {
  if [[ -n "${STAGE_DIR}" && -d "${STAGE_DIR}" ]]; then
    rm -rf "${STAGE_DIR}"
  fi
  if [[ -n "${ENV_BACKUP}" && -f "${ENV_BACKUP}" ]]; then
    rm -f "${ENV_BACKUP}"
  fi
  if [[ -n "${UNIT_BACKUP}" && -f "${UNIT_BACKUP}" ]]; then
    rm -f "${UNIT_BACKUP}"
  fi
}
trap cleanup EXIT

usage() {
  cat <<'EOF'
Usage:
  sudo deploy/install-relay-linux.sh --binary <PATH> [OPTIONS]
  deploy/install-relay-linux.sh --dry-run --binary <PATH> [OPTIONS]
  deploy/install-relay-linux.sh --check-only [OPTIONS]

Options:
  --binary <PATH>          Path to compiled peers-relay Linux binary (required for install)
  --version <TAG>          Release tag under /opt/peers-team/releases/<TAG>
                           (default: auto-detected from binary --version + UTC timestamp)
  --origin <WSS_URL>       Public relay origin for PEERS_RELAY_PUBLIC_ORIGIN
                           (e.g. wss://relay.example.com)
  --host <ADDR>            Bind host for PEERS_RELAY_HOST (default: 127.0.0.1)
  --port <PORT>            Bind port for PEERS_RELAY_PORT (default: 7788)
  --trust-proxy-headers    Set PEERS_RELAY_TRUST_PROXY_HEADERS=1 in relay.env
  --force-env              Overwrite existing /etc/peers-team/relay.env
  --keep <N>               Number of immutable releases to retain (default: 5)
  --dry-run                Print the exact install plan; no root, network, or writes required
  --check-only             Read-only inspection of current release, service, env, and health
  -h, --help               Show this help message

Examples:
  # Preview a fresh install behind Caddy or a dedicated Cloudflare Tunnel:
  ./deploy/install-relay-linux.sh \
    --dry-run \
    --binary ./peers-relay \
    --version v0.2.0 \
    --origin wss://relay.example.com \
    --host 127.0.0.1 \
    --port 7788 \
    --trust-proxy-headers

  # Fresh install:
  sudo ./deploy/install-relay-linux.sh \
    --binary ./peers-relay \
    --version v0.2.0 \
    --origin wss://relay.example.com \
    --trust-proxy-headers

  # Zero-downtime upgrade (preserves existing /etc/peers-team/relay.env):
  sudo ./deploy/install-relay-linux.sh \
    --binary ./peers-relay \
    --version v0.2.1

  # Read-only post-install inspection:
  ./deploy/install-relay-linux.sh --check-only
EOF
}

parse_args() {
  while [[ $# -gt 0 ]]; do
    local arg="$1"
    local val=""
    if [[ "${arg}" == --*=* ]]; then
      val="${arg#*=}"
      arg="${arg%%=*}"
    fi

    case "${arg}" in
      -h|--help)
        usage
        exit 0
        ;;
      --dry-run)
        DRY_RUN="1"
        ;;
      --check-only)
        CHECK_ONLY="1"
        ;;
      --binary)
        if [[ -z "${val}" ]]; then
          [[ $# -ge 2 ]] || die "Missing value for --binary"
          val="$2"
          shift
        fi
        BINARY_PATH="${val}"
        ;;
      --version)
        if [[ -z "${val}" ]]; then
          [[ $# -ge 2 ]] || die "Missing value for --version"
          val="$2"
          shift
        fi
        VERSION="${val}"
        ;;
      --origin)
        if [[ -z "${val}" ]]; then
          [[ $# -ge 2 ]] || die "Missing value for --origin"
          val="$2"
          shift
        fi
        PUBLIC_ORIGIN="${val%/}"
        ;;
      --host)
        if [[ -z "${val}" ]]; then
          [[ $# -ge 2 ]] || die "Missing value for --host"
          val="$2"
          shift
        fi
        RELAY_HOST="${val}"
        ;;
      --port)
        if [[ -z "${val}" ]]; then
          [[ $# -ge 2 ]] || die "Missing value for --port"
          val="$2"
          shift
        fi
        RELAY_PORT="${val}"
        ;;
      --trust-proxy-headers)
        if [[ -n "${val}" && ( "${val}" == "0" || "${val}" == "false" || "${val}" == "no" ) ]]; then
          TRUST_PROXY_HEADERS="0"
        else
          TRUST_PROXY_HEADERS="1"
        fi
        ;;
      --force-env)
        FORCE_ENV="1"
        ;;
      --keep)
        if [[ -z "${val}" ]]; then
          [[ $# -ge 2 ]] || die "Missing value for --keep"
          val="$2"
          shift
        fi
        KEEP_RELEASES="${val}"
        ;;
      *)
        die "Unknown argument: ${arg} (run with --help)"
        ;;
    esac
    shift
  done
}

validate_common_inputs() {
  if ! [[ "${RELAY_PORT}" =~ ^[0-9]+$ ]] || (( RELAY_PORT < 1 || RELAY_PORT > 65535 )); then
    die "Invalid --port: ${RELAY_PORT} (expected 1..65535)"
  fi

  if ! [[ "${KEEP_RELEASES}" =~ ^[0-9]+$ ]] || (( KEEP_RELEASES < 1 )); then
    die "Invalid --keep: ${KEEP_RELEASES} (expected integer >= 1)"
  fi

  if [[ -n "${VERSION}" ]]; then
    if [[ "${VERSION}" == "." || "${VERSION}" == ".." ]] || ! [[ "${VERSION}" =~ ^[A-Za-z0-9._-]+$ ]]; then
      die "Invalid --version '${VERSION}' (allowed characters: A-Z a-z 0-9 . _ -)"
    fi
  fi

  if [[ "${CHECK_ONLY}" != "1" ]]; then
    [[ -n "${BINARY_PATH}" ]] || die "Missing required --binary <PATH> (run with --help)."
    if [[ ! -f "${BINARY_PATH}" ]]; then
      if [[ "${DRY_RUN}" == "1" ]]; then
        warn "Binary path is not present on this host (${BINARY_PATH}); accepted as a dry-run placeholder only."
      else
        die "Binary not found or not a regular file: ${BINARY_PATH}"
      fi
    fi
  elif [[ -n "${BINARY_PATH}" && ! -f "${BINARY_PATH}" ]]; then
    die "Binary not found or not a regular file: ${BINARY_PATH}"
  fi

  if [[ "${RELAY_HOST}" != "127.0.0.1" && "${RELAY_HOST}" != "::1" && "${RELAY_HOST}" != "localhost" ]]; then
    if [[ -z "${PUBLIC_ORIGIN}" && "${TRUST_PROXY_HEADERS}" != "1" ]]; then
      warn "Non-loopback --host (${RELAY_HOST}) without --origin or --trust-proxy-headers will be rejected by peers-relay."
    fi
  fi
}

print_dry_run_plan() {
  local shown_version="${VERSION:-<auto-detected during install>}"
  local release_dir="${RELEASES_DIR}/${shown_version}"
  printf '\n[install-relay] DRY-RUN — zero writes, zero service changes, zero network calls.\n'
  printf '  Binary:             %s\n' "${BINARY_PATH}"
  printf '  Version:            %s\n' "${shown_version}"
  printf '  Release dir:        %s\n' "${release_dir}"
  printf '  Current symlink:    %s -> %s\n' "${CURRENT_LINK}" "${release_dir}"
  printf '  Env file:           %s (mode 0640, root:%s)\n' "${ENV_FILE}" "${SERVICE_GROUP}"
  printf '  systemd unit:       %s\n' "${UNIT_FILE}"
  printf '  Listen:             %s:%s\n' "${RELAY_HOST}" "${RELAY_PORT}"
  printf '  Public origin:      %s\n' "${PUBLIC_ORIGIN:-<unset>}"
  printf '  Proxy headers:      %s\n' "${TRUST_PROXY_HEADERS}"
  printf '  Retain releases:    %s\n' "${KEEP_RELEASES}"
  printf '\nPlanned commands (not executed):\n'
  printf '  groupadd --system %s (if missing)\n' "${SERVICE_GROUP}"
  printf '  useradd --system --gid %s %s (if missing)\n' "${SERVICE_GROUP}" "${SERVICE_USER}"
  printf '  install -d %s %s %s\n' "${BASE_DIR}" "${RELEASES_DIR}" "${CONFIG_DIR}"
  printf '  install -m 0755 %s %s/peers-relay\n' "${BINARY_PATH}" "${release_dir}"
  printf '  systemctl daemon-reload && systemctl enable %s && systemctl restart %s\n' "${SERVICE_NAME}" "${SERVICE_NAME}"
  printf '  curl -fsS http://127.0.0.1:%s/healthz\n' "${RELAY_PORT}"
  printf '\nNo root privileges are required for --dry-run.\n'
}

read_env_value() {
  local file="$1"
  local key="$2"
  local val=""
  val="$(awk -F= -v k="${key}" '
    /^[[:space:]]*#/ || /^[[:space:]]*$/ { next }
    $1 == k {
      sub(/^[^=]*=/, "", $0)
      gsub(/^[[:space:]]+|[[:space:]]+$/, "", $0)
      gsub(/^["'\'']|["'\'']$/, "", $0)
      val = $0
    }
    END { print val }
  ' "${file}" 2>/dev/null || true)"
  printf '%s' "${val}"
}

resolve_health_url() {
  local env_path="$1"
  local active_host active_port health_host
  if [[ -f "${env_path}" ]]; then
    active_host="$(read_env_value "${env_path}" "PEERS_RELAY_HOST")"
    active_port="$(read_env_value "${env_path}" "PEERS_RELAY_PORT")"
  else
    active_host="${RELAY_HOST}"
    active_port="${RELAY_PORT}"
  fi
  active_host="${active_host:-127.0.0.1}"
  active_port="${active_port:-7788}"
  case "${active_host}" in
    0.0.0.0|"::"|"[::]"|"")
      health_host="127.0.0.1"
      ;;
    *)
      health_host="${active_host}"
      ;;
  esac
  printf 'http://%s:%s/healthz' "${health_host}" "${active_port}"
}

run_check_only() {
  local issues=0
  printf '[install-relay] CHECK-ONLY — read-only inspection; no writes.\n'

  if [[ -L "${CURRENT_LINK}" ]]; then
    printf '  PASS current symlink: %s -> %s\n' "${CURRENT_LINK}" "$(readlink -f "${CURRENT_LINK}" 2>/dev/null || echo '<unresolved>')"
  else
    printf '  WARN current symlink missing: %s\n' "${CURRENT_LINK}"
    issues=$((issues + 1))
  fi

  if [[ -f "${ENV_FILE}" ]]; then
    local mode
    mode="$(stat -c '%a' "${ENV_FILE}" 2>/dev/null || stat -f '%Lp' "${ENV_FILE}" 2>/dev/null || echo unknown)"
    if [[ "${mode}" == "640" || "${mode}" == "600" ]]; then
      printf '  PASS env file: %s (mode %s)\n' "${ENV_FILE}" "${mode}"
    else
      printf '  WARN env file: %s has mode %s (expected 0640 or 0600)\n' "${ENV_FILE}" "${mode}"
      issues=$((issues + 1))
    fi
  else
    printf '  WARN env file missing: %s\n' "${ENV_FILE}"
    issues=$((issues + 1))
  fi

  if command -v systemctl >/dev/null 2>&1; then
    if systemctl is-active --quiet "${SERVICE_NAME}"; then
      printf '  PASS systemd service active: %s\n' "${SERVICE_NAME}"
    else
      printf '  WARN systemd service not active: %s\n' "${SERVICE_NAME}"
      printf '       restart hint: sudo systemctl restart %s\n' "${SERVICE_NAME}"
      issues=$((issues + 1))
    fi
  else
    printf '  WARN systemctl not found; cannot inspect %s\n' "${SERVICE_NAME}"
    issues=$((issues + 1))
  fi

  local health_url
  health_url="$(resolve_health_url "${ENV_FILE}")"
  if command -v curl >/dev/null 2>&1; then
    local body
    body="$(curl -fsS --max-time 3 "${health_url}" 2>/dev/null || true)"
    if [[ "${body}" == *'"peers-relay"'* ]]; then
      printf '  PASS health: %s\n' "${health_url}"
    else
      printf '  WARN health check failed: %s\n' "${health_url}"
      printf '       restart hint: sudo systemctl restart %s\n' "${SERVICE_NAME}"
      issues=$((issues + 1))
    fi
  else
    printf '  WARN curl not found; cannot probe %s\n' "${health_url}"
    issues=$((issues + 1))
  fi

  if (( issues > 0 )); then
    printf '[install-relay] CHECK-ONLY result: %d warning(s).\n' "${issues}"
    return 1
  fi
  printf '[install-relay] CHECK-ONLY result: healthy.\n'
  return 0
}

validate_runtime_inputs() {
  [[ "$(id -u)" -eq 0 ]] || die "This script must be run as root (use sudo). --help, --dry-run, and --check-only do not require root."

  local cmd
  for cmd in systemctl curl install ln mv readlink groupadd useradd; do
    command -v "${cmd}" >/dev/null 2>&1 || die "Required command not found: ${cmd}"
  done
}

ensure_system_user() {
  local nologin_shell="/sbin/nologin"
  if [[ -x /usr/sbin/nologin ]]; then
    nologin_shell="/usr/sbin/nologin"
  elif [[ -x /sbin/nologin ]]; then
    nologin_shell="/sbin/nologin"
  else
    nologin_shell="/bin/false"
  fi

  if ! getent group "${SERVICE_GROUP}" >/dev/null 2>&1; then
    log "Creating system group '${SERVICE_GROUP}'"
    groupadd --system "${SERVICE_GROUP}"
  fi

  if ! id -u "${SERVICE_USER}" >/dev/null 2>&1; then
    log "Creating system user '${SERVICE_USER}' (shell: ${nologin_shell})"
    useradd \
      --system \
      --gid "${SERVICE_GROUP}" \
      --home-dir /nonexistent \
      --no-create-home \
      --shell "${nologin_shell}" \
      "${SERVICE_USER}"
  fi
}

write_env_file() {
  local tmp_env
  tmp_env="$(mktemp "${CONFIG_DIR}/.relay.env.tmp.XXXXXX")"
  {
    printf '# Managed by peers-team deploy/install-relay-linux.sh\n'
    printf 'PEERS_RELAY_HOST=%s\n' "${RELAY_HOST}"
    printf 'PEERS_RELAY_PORT=%s\n' "${RELAY_PORT}"
    if [[ -n "${PUBLIC_ORIGIN}" ]]; then
      printf 'PEERS_RELAY_PUBLIC_ORIGIN=%s\n' "${PUBLIC_ORIGIN}"
    else
      printf '# PEERS_RELAY_PUBLIC_ORIGIN=wss://relay.example.com\n'
    fi
    printf 'PEERS_RELAY_TRUST_PROXY_HEADERS=%s\n' "${TRUST_PROXY_HEADERS}"
  } > "${tmp_env}"

  chown root:"${SERVICE_GROUP}" "${tmp_env}"
  chmod 0640 "${tmp_env}"
  mv -f "${tmp_env}" "${ENV_FILE}"
}

write_systemd_unit() {
  local tmp_unit
  tmp_unit="$(mktemp "/etc/systemd/system/.${SERVICE_NAME}.tmp.XXXXXX")"
  cat > "${tmp_unit}" <<'EOF'
[Unit]
Description=peers-relay — Stateless Blind E2EE WebSocket Relay
Documentation=https://github.com/insightflo/peers-team/blob/main/docs/deploy.md
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=peers-relay
Group=peers-relay
EnvironmentFile=/etc/peers-team/relay.env
ExecStart=/opt/peers-team/current/peers-relay
Restart=always
RestartSec=3
TimeoutStopSec=15
LimitNOFILE=65536

# Security hardening (stateless network daemon; zero filesystem write access needed)
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=true
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
LockPersonality=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
RestrictNamespaces=yes
RestrictAddressFamilies=AF_INET AF_INET6
SystemCallArchitectures=native
CapabilityBoundingSet=
UMask=0077
MemoryMax=256M

StandardOutput=journal
StandardError=journal
SyslogIdentifier=peers-relay

[Install]
WantedBy=multi-user.target
EOF

  chown root:root "${tmp_unit}"
  chmod 0644 "${tmp_unit}"
  mv -f "${tmp_unit}" "${UNIT_FILE}"
}

atomic_switch_current() {
  local target_dir="$1"
  local tmp_link="${BASE_DIR}/.current.next.$$"
  ln -sfn "${target_dir}" "${tmp_link}"
  mv -Tf "${tmp_link}" "${CURRENT_LINK}"
}

wait_for_healthz() {
  local health_url="$1"
  local attempts=20
  local i body
  for (( i = 1; i <= attempts; i++ )); do
    if systemctl is-active --quiet "${SERVICE_NAME}"; then
      body="$(curl -fsS --max-time 2 "${health_url}" 2>/dev/null || true)"
      if [[ "${body}" == *'"peers-relay"'* ]]; then
        log "Healthcheck OK (${health_url}): ${body}"
        return 0
      fi
    fi
    sleep 0.5
  done
  return 1
}

prune_old_releases() {
  local active_target="$1"
  local kept=0
  local entry resolved

  while IFS= read -r entry; do
    [[ -n "${entry}" && -d "${entry}" ]] || continue
    [[ "$(basename "${entry}")" == .* ]] && continue
    resolved="$(readlink -f "${entry}" || true)"
    kept=$((kept + 1))
    if (( kept <= KEEP_RELEASES )); then
      continue
    fi
    if [[ -n "${active_target}" && "${resolved}" == "${active_target}" ]]; then
      continue
    fi
    if [[ "${entry}" == "${RELEASES_DIR}/"* ]]; then
      log "Pruning old release: ${entry}"
      rm -rf "${entry}"
    fi
  done < <(ls -1dt "${RELEASES_DIR}"/*/ 2>/dev/null | sed 's:/$::' || true)
}

rollback_command() {
  local previous="$1"
  if [[ -n "${previous}" && -d "${previous}" ]]; then
    printf "sudo sh -c 'ln -sfn %s /opt/peers-team/.current.next && mv -Tf /opt/peers-team/.current.next /opt/peers-team/current' && sudo systemctl restart %s" "${previous}" "${SERVICE_NAME}"
  else
    printf '# no previous release recorded; reinstall a known-good release tag with this script'
  fi
}

print_success_summary() {
  local active_now="$1"
  local health_url="$2"
  local previous="$3"
  printf '\n============================================================\n'
  printf ' peers-relay deployment complete\n'
  printf ' Active release:  %s\n' "${active_now}"
  printf ' Health URL:      %s\n' "${health_url}"
  printf ' Service status:  sudo systemctl status %s\n' "${SERVICE_NAME}"
  printf ' Logs:            sudo journalctl -u %s -f\n' "${SERVICE_NAME}"
  printf ' Rollback:        %s\n' "$(rollback_command "${previous}")"
  printf '============================================================\n'
}

main() {
  parse_args "$@"
  validate_common_inputs

  if [[ "${DRY_RUN}" == "1" ]]; then
    print_dry_run_plan
    exit 0
  fi

  if [[ "${CHECK_ONLY}" == "1" ]]; then
    run_check_only
    exit $?
  fi

  validate_runtime_inputs
  ensure_system_user

  install -d -o root -g root -m 0755 "${BASE_DIR}" "${RELEASES_DIR}"
  install -d -o root -g "${SERVICE_GROUP}" -m 0750 "${CONFIG_DIR}"

  STAGE_DIR="$(mktemp -d "${RELEASES_DIR}/.staging.XXXXXX")"
  install -o root -g root -m 0755 "${BINARY_PATH}" "${STAGE_DIR}/peers-relay"

  local detected_ver_line
  if ! detected_ver_line="$("${STAGE_DIR}/peers-relay" --version 2>&1)"; then
    die "Staged binary failed '--version' self-check (wrong CPU architecture?): ${detected_ver_line}"
  fi
  log "Verified staged binary: ${detected_ver_line}"

  if [[ -z "${VERSION}" ]]; then
    local parsed_semver
    parsed_semver="$(printf '%s' "${detected_ver_line}" | awk '{print $2}' | tr -cd 'A-Za-z0-9._-')"
    VERSION="${parsed_semver:-release}-$(date -u +%Y%m%d%H%M%S)"
    log "Auto-selected release tag: ${VERSION}"
  fi

  local prev_target=""
  if [[ -L "${CURRENT_LINK}" ]]; then
    prev_target="$(readlink -f "${CURRENT_LINK}" || true)"
  fi

  local release_dir="${RELEASES_DIR}/${VERSION}"
  if [[ -d "${release_dir}" ]]; then
    local resolved_release
    resolved_release="$(readlink -f "${release_dir}" || true)"
    if [[ -n "${prev_target}" && "${resolved_release}" == "${prev_target}" ]]; then
      if [[ -f "${release_dir}/peers-relay" ]] && cmp -s "${STAGE_DIR}/peers-relay" "${release_dir}/peers-relay"; then
        log "Release ${VERSION} is already active with identical binary; keeping immutable directory intact."
        rm -rf "${STAGE_DIR}"
        STAGE_DIR=""
      else
        release_dir="${RELEASES_DIR}/${VERSION}-$(date -u +%Y%m%d%H%M%S)"
        log "Tag '${VERSION}' is currently active with different binary; installing immutably to ${release_dir}"
        mv "${STAGE_DIR}" "${release_dir}"
        STAGE_DIR=""
      fi
    else
      log "Replacing inactive release directory ${release_dir}"
      rm -rf "${release_dir}"
      mv "${STAGE_DIR}" "${release_dir}"
      STAGE_DIR=""
    fi
  else
    mv "${STAGE_DIR}" "${release_dir}"
    STAGE_DIR=""
  fi
  chown -R root:root "${release_dir}"
  chmod 0755 "${release_dir}" "${release_dir}/peers-relay"

  if [[ ! -f "${ENV_FILE}" || "${FORCE_ENV}" == "1" ]]; then
    if [[ -f "${ENV_FILE}" ]]; then
      ENV_BACKUP="$(mktemp "${CONFIG_DIR}/.relay.env.bak.XXXXXX")"
      cp -p "${ENV_FILE}" "${ENV_BACKUP}"
      log "Overwriting ${ENV_FILE} (--force-env)"
    else
      log "Creating ${ENV_FILE} (0640 root:${SERVICE_GROUP})"
    fi
    write_env_file
  else
    log "Preserving existing ${ENV_FILE} (pass --force-env to overwrite)"
  fi

  local health_url
  health_url="$(resolve_health_url "${ENV_FILE}")"

  if [[ -f "${UNIT_FILE}" ]]; then
    UNIT_BACKUP="$(mktemp "/tmp/.peers-relay.service.bak.XXXXXX")"
    cp -p "${UNIT_FILE}" "${UNIT_BACKUP}"
  fi
  write_systemd_unit
  log "Installed hardened unit ${UNIT_FILE}"

  atomic_switch_current "${release_dir}"
  log "Switched ${CURRENT_LINK} -> ${release_dir}"

  systemctl daemon-reload
  systemctl enable "${SERVICE_NAME}" >/dev/null 2>&1 || systemctl enable "${SERVICE_NAME}"
  systemctl restart "${SERVICE_NAME}"

  if wait_for_healthz "${health_url}"; then
    local active_now
    active_now="$(readlink -f "${CURRENT_LINK}")"
    prune_old_releases "${active_now}"
    print_success_summary "${active_now}" "${health_url}" "${prev_target}"
    exit 0
  fi

  warn "Healthcheck failed for ${release_dir} at ${health_url}!"
  journalctl -u "${SERVICE_NAME}" -n 25 --no-pager >&2 || true

  if [[ -n "${prev_target}" && -d "${prev_target}" && "${prev_target}" != "${release_dir}" ]]; then
    warn "Rolling back ${CURRENT_LINK} -> ${prev_target}"
    atomic_switch_current "${prev_target}"
    if [[ -n "${ENV_BACKUP}" && -f "${ENV_BACKUP}" ]]; then
      cp -p "${ENV_BACKUP}" "${ENV_FILE}"
      chown root:"${SERVICE_GROUP}" "${ENV_FILE}"
      chmod 0640 "${ENV_FILE}"
    fi
    if [[ -n "${UNIT_BACKUP}" && -f "${UNIT_BACKUP}" ]]; then
      cp -p "${UNIT_BACKUP}" "${UNIT_FILE}"
      chown root:root "${UNIT_FILE}"
      chmod 0644 "${UNIT_FILE}"
    fi
    systemctl daemon-reload
    systemctl restart "${SERVICE_NAME}" || true
    local rollback_health_url
    rollback_health_url="$(resolve_health_url "${ENV_FILE}")"
    if wait_for_healthz "${rollback_health_url}"; then
      warn "Rollback succeeded; previous release $(basename "${prev_target}") is healthy."
    else
      warn "Rollback restart did not pass healthcheck; manual inspection required."
    fi
  else
    warn "No previous release available to roll back to."
  fi

  exit 1
}

main "$@"
