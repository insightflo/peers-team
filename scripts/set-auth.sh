#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${REPO_DIR}/target/release/teamd"
ENV_FILE="${HOME}/.config/peers-team/teamd.env"
DRY_RUN=0
POSITIONAL=()

usage() {
  cat <<'EOF'
Usage:
  scripts/set-auth.sh [--dry-run] none
  scripts/set-auth.sh [--dry-run] password [admin_user]
  scripts/set-auth.sh [--dry-run] cloudflare [allowed_emails_csv] [cf_team_domain] [cf_aud]
  scripts/set-auth.sh [--dry-run] both [admin_user] [allowed_emails_csv] [cf_team_domain] [cf_aud]

Safely hashes passwords via `teamd --hash-password-stdin`, updates chmod 600
~/.config/peers-team/teamd.env (preserving GITHUB_TOKEN / PEERS_BROKER_*),
and prints the exact restart command. Passwords and hashes are never echoed.

Options:
  --dry-run   Print planned mode/file/restart actions without prompting or writing
  -h, --help  Show this help message
EOF
}

for arg in "$@"; do
  case "$arg" in
    --dry-run)
      DRY_RUN=1
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      POSITIONAL+=("$arg")
      ;;
  esac
done

MODE="${POSITIONAL[0]:-}"
case "$MODE" in
  none|password|cloudflare|both) ;;
  ""|-h|--help) usage; exit 0 ;;
  *) echo "Unknown mode: $MODE" >&2; usage; exit 2 ;;
esac

restart_command() {
  if [[ "$(uname -s)" == "Darwin" ]]; then
    printf 'launchctl kickstart -k gui/%s/si.insightflo.peers-team-teamd' "$(id -u)"
  else
    printf 'sudo systemctl restart peers-teamd.service'
  fi
}

if [[ "${DRY_RUN}" == "1" ]]; then
  cat <<EOF
[set-auth] DRY-RUN — zero prompts, zero writes, zero service restarts.
  Mode:           ${MODE}
  Env file:       ${ENV_FILE} (would be enforced to chmod 600)
  Password hash:  $(if [[ "${MODE}" == "password" || "${MODE}" == "both" ]]; then printf 'would prompt and use teamd --hash-password-stdin (never printed)'; else printf 'not needed'; fi)
  Restart hint:   $(restart_command)
EOF
  exit 0
fi

if [[ ! -x "$BIN" ]]; then
  echo "[set-auth] teamd binary missing: ${BIN}" >&2
  echo "[set-auth] Build it with:   cargo build --release -p teamd" >&2
  echo "[set-auth] Or install with: bash scripts/install.sh --yes" >&2
  if command -v cargo >/dev/null 2>&1 && [[ -f "${REPO_DIR}/Cargo.toml" ]]; then
    echo "[set-auth] Building release teamd binary..."
    (cd "$REPO_DIR" && cargo build --release -p teamd)
  else
    exit 1
  fi
fi

ADMIN_USER=""
PW_HASH=""
CF_EMAILS=""
CF_DOMAIN=""
CF_AUD=""
SESSION_SECRET="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"

password_strength_warning() {
  local pw="$1"
  if [[ ${#pw} -lt 14 ]]; then
    echo "[set-auth] WARNING: password meets the 10-character minimum but is short; prefer 14+ characters." >&2
  fi
  if [[ "$pw" =~ ^[[:alpha:]]+$ || "$pw" =~ ^[[:digit:]]+$ ]]; then
    echo "[set-auth] WARNING: password uses only letters or only digits; add mixed character classes." >&2
  fi
}

if [[ "$MODE" == "password" || "$MODE" == "both" ]]; then
  ADMIN_USER="${POSITIONAL[1]:-admin}"
  read -r -s -p "Set password for '${ADMIN_USER}': " PW1
  echo ""
  read -r -s -p "Confirm password: " PW2
  echo ""
  if [[ -z "$PW1" || "$PW1" != "$PW2" ]]; then
    echo "Passwords empty or do not match." >&2
    exit 1
  fi
  if [[ ${#PW1} -lt 10 ]]; then
    echo "Password must be at least 10 characters long." >&2
    unset PW1 PW2
    exit 1
  fi
  password_strength_warning "$PW1"
  PW_HASH="$(printf '%s' "$PW1" | "$BIN" --hash-password-stdin)"
  unset PW1 PW2
fi

if [[ "$MODE" == "cloudflare" ]]; then
  CF_EMAILS="${POSITIONAL[1]:-}"
  CF_DOMAIN="${POSITIONAL[2]:-}"
  CF_AUD="${POSITIONAL[3]:-}"
elif [[ "$MODE" == "both" ]]; then
  CF_EMAILS="${POSITIONAL[2]:-}"
  CF_DOMAIN="${POSITIONAL[3]:-}"
  CF_AUD="${POSITIONAL[4]:-}"
fi

umask 077
mkdir -p "$(dirname "$ENV_FILE")"
touch "$ENV_FILE"
chmod 600 "$ENV_FILE"

python3 - <<'PY' "$ENV_FILE" "$MODE" "$ADMIN_USER" "$PW_HASH" "$SESSION_SECRET" "$CF_EMAILS" "$CF_DOMAIN" "$CF_AUD"
import shlex, sys
env_file, mode, user, pw_hash, secret, cf_emails, cf_domain, cf_aud = sys.argv[1:9]
drop = {
    "TEAMD_AUTH_MODE", "TEAMD_ADMIN_USER", "TEAMD_ADMIN_PASSWORD_HASH",
    "TEAMD_SESSION_SECRET", "TEAMD_CF_ALLOWED_EMAILS", "TEAMD_CF_TEAM_DOMAIN", "TEAMD_CF_AUD"
}
kept = []
with open(env_file, "r", encoding="utf-8") as f:
    for line in f:
        key = line.split("=", 1)[0].strip()
        if key in drop:
            continue
        kept.append(line.rstrip("\n"))

kept.append(f"TEAMD_AUTH_MODE={shlex.quote(mode)}")
if mode != "none":
    kept.append(f"TEAMD_SESSION_SECRET={shlex.quote(secret)}")
if user:
    kept.append(f"TEAMD_ADMIN_USER={shlex.quote(user)}")
if pw_hash:
    kept.append(f"TEAMD_ADMIN_PASSWORD_HASH={shlex.quote(pw_hash)}")
if cf_emails:
    kept.append(f"TEAMD_CF_ALLOWED_EMAILS={shlex.quote(cf_emails)}")
if cf_domain:
    kept.append(f"TEAMD_CF_TEAM_DOMAIN={shlex.quote(cf_domain)}")
if cf_aud:
    kept.append(f"TEAMD_CF_AUD={shlex.quote(cf_aud)}")

with open(env_file, "w", encoding="utf-8") as f:
    f.write("\n".join(kept) + "\n")
PY
chmod 600 "$ENV_FILE"

actual_mode="$(stat -f '%Lp' "$ENV_FILE" 2>/dev/null || stat -c '%a' "$ENV_FILE" 2>/dev/null || echo unknown)"
if [[ "$actual_mode" != "600" ]]; then
  echo "[set-auth] ERROR: ${ENV_FILE} permission is ${actual_mode}, expected 600." >&2
  exit 1
fi

restarted=0
if [[ "$(uname -s)" == "Darwin" ]]; then
  UID_NUM="$(id -u)"
  if launchctl print "gui/${UID_NUM}/si.insightflo.peers-team-teamd" >/dev/null 2>&1; then
    launchctl kickstart -k "gui/${UID_NUM}/si.insightflo.peers-team-teamd"
    restarted=1
  fi
fi

echo "[set-auth] Updated ${ENV_FILE} with TEAMD_AUTH_MODE=${MODE}; permission verified as 0600."
if [[ "$restarted" == "1" ]]; then
  echo "[set-auth] Restarted teamd with: $(restart_command)"
else
  echo "[set-auth] Next step — restart teamd with: $(restart_command)"
fi
