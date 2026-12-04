#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${REPO_DIR}/target/release/teamd"
ENV_FILE="${HOME}/.config/peers-team/teamd.env"

usage() {
  cat <<'EOF'
Usage:
  scripts/set-auth.sh none
  scripts/set-auth.sh password [admin_user]
  scripts/set-auth.sh cloudflare [allowed_emails_csv] [cf_team_domain] [cf_aud]
  scripts/set-auth.sh both [admin_user] [allowed_emails_csv] [cf_team_domain] [cf_aud]

Safely hashes passwords via `teamd --hash-password-stdin`, updates chmod 600
~/.config/peers-team/teamd.env (preserving GITHUB_TOKEN / PEERS_BROKER_*),
and restarts macOS launchd service `si.insightflo.peers-team-teamd` if loaded.
EOF
}

MODE="${1:-}"
case "$MODE" in
  none|password|cloudflare|both) ;;
  -h|--help|"") usage; exit 0 ;;
  *) echo "Unknown mode: $MODE" >&2; usage; exit 2 ;;
esac

if [[ ! -x "$BIN" ]]; then
  echo "Building release teamd binary..."
  (cd "$REPO_DIR" && cargo build --release -p teamd)
fi

ADMIN_USER=""
PW_HASH=""
CF_EMAILS=""
CF_DOMAIN=""
CF_AUD=""
SESSION_SECRET="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"

if [[ "$MODE" == "password" || "$MODE" == "both" ]]; then
  ADMIN_USER="${2:-admin}"
  read -r -s -p "Set password for '${ADMIN_USER}': " PW1
  echo ""
  read -r -s -p "Confirm password: " PW2
  echo ""
  if [[ -z "$PW1" || "$PW1" != "$PW2" ]]; then
    echo "Passwords empty or do not match." >&2
    exit 1
  fi
  PW_HASH="$(printf '%s' "$PW1" | "$BIN" --hash-password-stdin)"
  unset PW1 PW2
fi

if [[ "$MODE" == "cloudflare" ]]; then
  CF_EMAILS="${2:-}"
  CF_DOMAIN="${3:-}"
  CF_AUD="${4:-}"
elif [[ "$MODE" == "both" ]]; then
  CF_EMAILS="${3:-}"
  CF_DOMAIN="${4:-}"
  CF_AUD="${5:-}"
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

if [[ "$(uname -s)" == "Darwin" ]]; then
  UID_NUM="$(id -u)"
  if launchctl print "gui/${UID_NUM}/si.insightflo.peers-team-teamd" >/dev/null 2>&1; then
    launchctl kickstart -k "gui/${UID_NUM}/si.insightflo.peers-team-teamd"
    echo "[peers-team] Updated TEAMD_AUTH_MODE=${MODE} and restarted launchd teamd."
    exit 0
  fi
fi
echo "[peers-team] Updated ${ENV_FILE} with TEAMD_AUTH_MODE=${MODE}."
