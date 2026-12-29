//! Self-service 3-OS (`macos`, `linux`, `windows`) device installer & uninstaller
//! script generators for `teamd`.

use std::fmt::Write as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
    Macos,
    Linux,
    Windows,
}

impl TargetOs {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let norm = raw.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return Ok(Self::Macos);
        }
        match norm.as_str() {
            "macos" | "darwin" | "mac" => Ok(Self::Macos),
            "linux" => Ok(Self::Linux),
            "windows" | "win" => Ok(Self::Windows),
            _ => Err(format!(
                "Unsupported os '{raw}': must be one of macos, linux, windows."
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Linux => "linux",
            Self::Windows => "windows",
        }
    }

    pub fn installer_filename(self) -> &'static str {
        match self {
            Self::Macos => "install-peers-reporter-macos.sh",
            Self::Linux => "install-peers-reporter-linux.sh",
            Self::Windows => "install-peers-reporter-windows.ps1",
        }
    }

    pub fn uninstaller_filename(self) -> &'static str {
        match self {
            Self::Macos => "uninstall-peers-reporter-macos.sh",
            Self::Linux => "uninstall-peers-reporter-linux.sh",
            Self::Windows => "uninstall-peers-reporter-windows.ps1",
        }
    }
}

/// Percent-encode a string for URL query parameters (RFC 3986 unreserved set).
pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let is_unreserved =
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn strip_control_chars(s: &str) -> String {
    s.chars()
        .filter(|&c| !matches!(c, '\r' | '\n' | '\0'))
        .collect()
}

fn sh_single_quote(s: &str) -> String {
    let clean = strip_control_chars(s);
    let escaped = clean.replace('\'', "'\\''");
    format!("'{escaped}'")
}

fn ps_single_quote(s: &str) -> String {
    let clean = strip_control_chars(s);
    let escaped = clean.replace('\'', "''");
    format!("'{escaped}'")
}

fn normalize_repo_dir(raw: Option<&str>) -> String {
    let cleaned = raw
        .map(|s| strip_control_chars(s).trim().to_string())
        .unwrap_or_default();
    if cleaned.is_empty() {
        return String::new();
    }
    let bytes = cleaned.as_bytes();
    let is_win_drive_root = matches!(
        bytes,
        [d, b':'] | [d, b':', b'\\' | b'/'] if d.is_ascii_alphabetic()
    );
    if is_win_drive_root {
        return cleaned;
    }
    let trimmed = cleaned.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        if cleaned.starts_with('/') {
            return "/".to_string();
        }
        return String::new();
    }
    trimmed.to_string()
}

/// Generate a complete, self-contained, idempotent installer script for `os`.
pub fn render_installer(
    os: TargetOs,
    code: &str,
    teamd_url: &str,
    default_display_name: &str,
) -> (&'static str, String) {
    render_installer_with_repo(os, code, teamd_url, default_display_name, None)
}

/// Generate an installer script for `os` with an optional repository directory whose
/// `.herdr/verify` and `.herdr/task_map.json` paths are wired into the reporter runner.
pub fn render_installer_with_repo(
    os: TargetOs,
    code: &str,
    teamd_url: &str,
    default_display_name: &str,
    repo_dir: Option<&str>,
) -> (&'static str, String) {
    let repo_dir = normalize_repo_dir(repo_dir);
    let body = match os {
        TargetOs::Macos => {
            render_macos_installer(code, teamd_url, default_display_name, &repo_dir)
        }
        TargetOs::Linux => {
            render_linux_installer(code, teamd_url, default_display_name, &repo_dir)
        }
        TargetOs::Windows => {
            render_windows_installer(code, teamd_url, default_display_name, &repo_dir)
        }
    };
    (os.installer_filename(), body)
}

/// Generate a standalone uninstaller script for `os`.
pub fn render_uninstaller(
    os: TargetOs,
    host_id: &str,
    teamd_url: &str,
) -> (&'static str, String) {
    let body = match os {
        TargetOs::Macos => render_macos_uninstaller(host_id, teamd_url),
        TargetOs::Linux => render_linux_uninstaller(host_id, teamd_url),
        TargetOs::Windows => render_windows_uninstaller(host_id, teamd_url),
    };
    (os.uninstaller_filename(), body)
}

/// Where a machine without Rust gets the reporter: the checksum-verified release installer.
const RELEASE_INSTALLER: &str =
    "https://raw.githubusercontent.com/insightflo/peers-team/main/scripts/install";

/// Shell step that sets `BIN_PATH`, taking the reporter from a checkout, `PATH`, a source
/// build or the published release.
///
/// It has to run before enrollment. The enrollment code works only once, so a machine that
/// turned out to lack the program could not simply run the same command again.
fn unix_find_reporter() -> String {
    let version = teamd_core::VERSION;
    format!(
        r#"BIN_PATH=""
for candidate in \
  "$HOME/Projects/skills/peers_team/target/release/peers-reporter" \
  "$HOME/peers_team/target/release/peers-reporter" \
  "$(command -v peers-reporter 2>/dev/null || true)" \
  "$HOME/.local/bin/peers-reporter"; do
  if [ -n "$candidate" ] && [ -x "$candidate" ]; then
    BIN_PATH="$candidate"
    break
  fi
done

if [ -z "$BIN_PATH" ]; then
  if command -v cargo >/dev/null 2>&1 && command -v git >/dev/null 2>&1; then
    echo "[peers-team] Building peers-reporter from source ..."
    if [ ! -d "$HOME/peers_team/.git" ]; then
      git clone https://github.com/insightflo/peers-team.git "$HOME/peers_team"
    fi
    (cd "$HOME/peers_team" && cargo build --release -p peers-reporter)
    BIN_PATH="$HOME/peers_team/target/release/peers-reporter"
  else
    echo "[peers-team] Installing the released peers-reporter ..."
    INSTALLER="$(curl -fsSL "{RELEASE_INSTALLER}.sh")" || INSTALLER=""
    if [ -n "$INSTALLER" ] && printf '%s\n' "$INSTALLER" | sh -s -- --version "v{version}" --prefix "$HOME/.local/bin"; then
      BIN_PATH="$HOME/.local/bin/peers-reporter"
    fi
  fi
fi
if [ -z "$BIN_PATH" ] || [ ! -x "$BIN_PATH" ]; then
  echo "[peers-team] ERROR: could not get the peers-reporter program for this machine." >&2
  echo "[peers-team] Nothing was registered. Fix the problem above, then run the same command again." >&2
  exit 1
fi
"#
    )
}

/// Shell step that resolves optional `VERIFY_DIR` and `TASK_MAP` from `PEERS_TEAM_REPO_DIR`,
/// `DEFAULT_REPO_DIR`, or an existing `.herdr` checkout.
const UNIX_DETECT_VERIFY_PATHS: &str = r#"REPO_DIR="${PEERS_TEAM_REPO_DIR:-$DEFAULT_REPO_DIR}"
if [ -z "$REPO_DIR" ]; then
  for candidate in \
    "$PWD" \
    "$HOME/Projects/skills/peers_team" \
    "$HOME/peers_team"; do
    if [ -n "$candidate" ] && { [ -d "$candidate/.herdr/verify" ] || [ -f "$candidate/.herdr/task_map.json" ]; }; then
      REPO_DIR="$candidate"
      break
    fi
  done
fi
VERIFY_DIR=""
TASK_MAP=""
if [ -n "$REPO_DIR" ]; then
  while [ "${#REPO_DIR}" -gt 1 ] && [ "${REPO_DIR%/}" != "$REPO_DIR" ]; do
    REPO_DIR="${REPO_DIR%/}"
  done
  if [ "$REPO_DIR" = "/" ]; then
    VERIFY_DIR="/.herdr/verify"
    TASK_MAP="/.herdr/task_map.json"
  else
    VERIFY_DIR="$REPO_DIR/.herdr/verify"
    TASK_MAP="$REPO_DIR/.herdr/task_map.json"
  fi
fi
"#;

/// Shell step that asks the hub whether it accepts this device, instead of assuming so.
const UNIX_CHECK_CONNECTION: &str = r#"(
  set -a
  . "$ENV_FILE"
  set +a
  CHECK_TOKEN=""
  if [ -n "${TOKEN_FILE:-}" ] && [ -f "$TOKEN_FILE" ]; then
    CHECK_TOKEN="$(tr -d '\r\n' < "$TOKEN_FILE")"
  fi
  if [ -z "$CHECK_TOKEN" ]; then
    echo "[peers-team] WARNING: could not read device token from ${TOKEN_FILE:-<unset>} to check the hub connection." >&2
  else
    ESCAPED_TOKEN="$(printf '%s' "$CHECK_TOKEN" | sed 's/\\/\\\\/g; s/"/\\"/g')"
    HTTP_CODE="$(printf 'header = "Authorization: Bearer %s"\n' "$ESCAPED_TOKEN" | curl -sS -o /dev/null -w '%{http_code}' -K - -X POST "$TEAMD_URL/heartbeat" \
      -H "Content-Type: application/json" \
      -d "{\"peer_id\":\"$PEER_ID\",\"phase\":\"online\"}" 2>/dev/null || true)"
    unset CHECK_TOKEN ESCAPED_TOKEN
    case "$HTTP_CODE" in
      2??|400|404) ;;
      *) echo "[peers-team] WARNING: the hub at $TEAMD_URL did not accept this device (HTTP ${HTTP_CODE:-000})." >&2 ;;
    esac
  fi
)
"#;

/// Shell step that explains missing `--verify-dir` / `--task-map` configuration after install.
///
/// Matches the runner's `--help` probe: hot-reload `peers-reporter` builds already receive
/// `--task-map` and pick up the file without restart, while older builds omit it when absent
/// and require a service restart after creating the file.
fn unix_verify_config_notice(restart_cmd: &str) -> String {
    format!(
        r#"if [ -z "$VERIFY_DIR" ]; then
  echo "[peers-team] NOTICE: heartbeats are active, but .herdr/verify and .herdr/task_map.json were not detected automatically (--verify-dir/--task-map not configured)."
  echo "[peers-team] Option A (edit config): add these lines to $ENV_FILE, then run: {restart_cmd}"
  echo "VERIFY_DIR='<project_dir>/.herdr/verify'"
  echo "TASK_MAP='<project_dir>/.herdr/task_map.json'"
  echo '[peers-team]   Example task_map.json: {{"<fork_id>":{{"task_id":"<task_id>","assignee_model":"<model>"}}}}'
  echo "[peers-team] Option B (re-enroll): unregister this device in the console, get a new install command (codes are single-use), cd <project_dir>, and run the new command there."
elif [ -z "$TASK_MAP" ] || [ ! -f "$TASK_MAP" ]; then
  TASK_MAP_HOT_RELOAD=0
  if [ -n "$TASK_MAP" ]; then
    HELP_OUT="$("$BIN_PATH" --help 2>&1 || true)"
    while IFS= read -r help_line; do
      case "$help_line" in
        *"--task-map"*"(hot-reloaded)"*)
          TASK_MAP_HOT_RELOAD=1
          break
          ;;
      esac
    done <<< "$HELP_OUT"
  fi
  if [ "$TASK_MAP_HOT_RELOAD" -eq 1 ]; then
    echo "[peers-team] NOTICE: heartbeats and --verify-dir are active ($VERIFY_DIR), and --task-map ($TASK_MAP) is already wired; .herdr/task_map.json was not found yet."
    echo "[peers-team] Create $TASK_MAP — this peers-reporter supports hot-reload and will pick it up automatically without restart."
  else
    echo "[peers-team] NOTICE: heartbeats and --verify-dir are active ($VERIFY_DIR), but .herdr/task_map.json was not found (${{TASK_MAP:-unset}}); --task-map was omitted for compatibility with older reporters."
    echo "[peers-team] Create ${{TASK_MAP:-<project_dir>/.herdr/task_map.json}} (or add TASK_MAP='<project_dir>/.herdr/task_map.json' to $ENV_FILE), then run: {restart_cmd}"
  fi
  echo '[peers-team]   Example task_map.json: {{"<fork_id>":{{"task_id":"<task_id>","assignee_model":"<model>"}}}}'
  echo "[peers-team] Or unregister this device in the console, get a new install command (codes are single-use), cd <project_dir>, and run the new command there."
fi
"#
    )
}

/// Shell step that posts enrollment and turns HTTP 409 into an actionable message.
const UNIX_ENROLL_REQUEST: &str = r#"ENROLL_BODY_FILE="$(mktemp)"
ENROLL_HTTP_CODE="$(curl -sSL -o "$ENROLL_BODY_FILE" -w '%{http_code}' -X POST "$TEAMD_URL/api/devices/enroll" \
  -H "Content-Type: application/json" \
  -d "$ENROLL_PAYLOAD")" || {
  CURL_RC=$?
  rm -f "$ENROLL_BODY_FILE"
  echo "[peers-team] ERROR: failed to reach $TEAMD_URL/api/devices/enroll (curl exit $CURL_RC)." >&2
  exit "$CURL_RC"
}
ENROLL_RESP="$(cat "$ENROLL_BODY_FILE")"
rm -f "$ENROLL_BODY_FILE"
if [ "$ENROLL_HTTP_CODE" = "409" ]; then
  echo "[peers-team] ERROR: enrollment failed (HTTP 409 Conflict)." >&2
  IS_OTHER_DEVICE=0
  case "$ENROLL_RESP" in
    *host_id_in_use_by_other_device*) IS_OTHER_DEVICE=1 ;;
  esac
  if [ "$IS_OTHER_DEVICE" -eq 1 ]; then
    SUGGESTED_HOST=""
    if command -v python3 >/dev/null 2>&1; then
      SUGGESTED_HOST="$(printf '%s' "$ENROLL_RESP" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("suggested_host_id","") or "")' 2>/dev/null || true)"
    else
      SUGGESTED_HOST="$(printf '%s' "$ENROLL_RESP" | sed -nE 's/.*"suggested_host_id"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/p')"
    fi
    echo "[peers-team] Another computer is already registered as '$HOST_ID'." >&2
    if [ -n "$SUGGESTED_HOST" ]; then
      echo "[peers-team] Do not unregister the existing device. Get a new install command and retry with allow_suffix=true or a distinct host_id such as '$SUGGESTED_HOST' (registration codes are single-use)." >&2
    else
      echo "[peers-team] Do not unregister the existing device. Get a new install command and retry with allow_suffix=true or a distinct host_id (registration codes are single-use)." >&2
    fi
  else
    echo "[peers-team] Device '$HOST_ID' is already registered (or this enrollment code was already used)." >&2
    echo "[peers-team] Unregister the existing device in the peers-team console, then get a new install command from the console and run it (registration codes are single-use)." >&2
  fi
  if [ -n "$ENROLL_RESP" ]; then
    echo "[peers-team] Server response: $ENROLL_RESP" >&2
  fi
  exit 1
fi
case "$ENROLL_HTTP_CODE" in
  2??) ;;
  *)
    echo "[peers-team] ERROR: enrollment failed (HTTP ${ENROLL_HTTP_CODE:-000})." >&2
    if [ -n "$ENROLL_RESP" ]; then
      echo "[peers-team] Server response: $ENROLL_RESP" >&2
    fi
    exit 1
    ;;
esac
"#;

/// Shell step that parses enrollment JSON response and adopts any server-assigned host_id/peer_id.
const UNIX_ENROLL_PARSE_RESPONSE: &str = r#"REQUESTED_HOST_ID="$HOST_ID"
ASSIGNED_HOST_ID=""
ASSIGNED_PEER_ID=""
SUFFIXED_FLAG=""
if command -v python3 >/dev/null 2>&1; then
  DEVICE_TOKEN="$(printf '%s' "$ENROLL_RESP" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("token",""))')"
  ASSIGNED_HOST_ID="$(printf '%s' "$ENROLL_RESP" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("host_id","") or "")')"
  ASSIGNED_PEER_ID="$(printf '%s' "$ENROLL_RESP" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("peer_id","") or "")')"
  SUFFIXED_FLAG="$(printf '%s' "$ENROLL_RESP" | python3 -c 'import json,sys; d=json.load(sys.stdin); print("1" if d.get("suffixed") else "")')"
elif command -v jq >/dev/null 2>&1; then
  DEVICE_TOKEN="$(printf '%s' "$ENROLL_RESP" | jq -r '.token // empty')"
  ASSIGNED_HOST_ID="$(printf '%s' "$ENROLL_RESP" | jq -r '.host_id // empty')"
  ASSIGNED_PEER_ID="$(printf '%s' "$ENROLL_RESP" | jq -r '.peer_id // empty')"
  SUFFIXED_FLAG="$(printf '%s' "$ENROLL_RESP" | jq -r 'if .suffixed then "1" else "" end')"
else
  DEVICE_TOKEN="$(printf '%s' "$ENROLL_RESP" | sed -nE 's/.*"token"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/p')"
  ASSIGNED_HOST_ID="$(printf '%s' "$ENROLL_RESP" | sed -nE 's/.*"host_id"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/p')"
  ASSIGNED_PEER_ID="$(printf '%s' "$ENROLL_RESP" | sed -nE 's/.*"peer_id"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/p')"
  case "$ENROLL_RESP" in
    *'"suffixed":true'*|*'"suffixed": true'*) SUFFIXED_FLAG="1" ;;
  esac
fi
if [ -n "$ASSIGNED_HOST_ID" ]; then
  HOST_ID="$ASSIGNED_HOST_ID"
fi
if [ -n "$ASSIGNED_PEER_ID" ]; then
  PEER_ID="$ASSIGNED_PEER_ID"
elif [ "$HOST_ID" != "$REQUESTED_HOST_ID" ]; then
  PEER_ID="${HOST_ID}-reporter"
fi
if [ -n "$SUFFIXED_FLAG" ] || [ "$HOST_ID" != "$REQUESTED_HOST_ID" ]; then
  echo "[peers-team] NOTICE: hostname '$REQUESTED_HOST_ID' is already registered by another computer; registered this device as '$HOST_ID' (existing device unchanged)."
fi
"#;

/// Shell step that resolves `ALLOW_SUFFIX_JSON` (default `true`, opt out via `PEERS_TEAM_ALLOW_SUFFIX=0`).
const UNIX_ALLOW_SUFFIX_FLAG: &str = r#"ALLOW_SUFFIX_JSON="true"
case "$(printf '%s' "${PEERS_TEAM_ALLOW_SUFFIX:-1}" | tr '[:upper:]' '[:lower:]')" in
  0|false|no) ALLOW_SUFFIX_JSON="false" ;;
esac
"#;

/// Shell step that computes a stable local machine identifier for collision disambiguation.
const UNIX_MACHINE_ID_FALLBACK: &str = r#"if [ -z "$MACHINE_ID" ]; then
  CONF_DIR="$HOME/.config/peers-team"
  mkdir -p "$CONF_DIR"
  chmod 700 "$CONF_DIR"
  MACHINE_ID_FILE="$CONF_DIR/machine.id"
  if [ -f "$MACHINE_ID_FILE" ]; then
    MACHINE_ID="$(tr -d '\r\n' < "$MACHINE_ID_FILE")"
  else
    if command -v uuidgen >/dev/null 2>&1; then
      MACHINE_ID="$(uuidgen | tr '[:upper:]' '[:lower:]')"
    elif command -v python3 >/dev/null 2>&1; then
      MACHINE_ID="$(python3 -c 'import uuid; print(uuid.uuid4())')"
    elif command -v od >/dev/null 2>&1 && [ -r /dev/urandom ]; then
      MACHINE_ID="$(od -An -tx1 -N16 /dev/urandom 2>/dev/null | tr -d ' \n' || true)"
    fi
    if [ -n "$MACHINE_ID" ]; then
      (
        umask 077
        printf '%s\n' "$MACHINE_ID" > "$MACHINE_ID_FILE"
      )
      chmod 600 "$MACHINE_ID_FILE"
    fi
  fi
fi
MACHINE_ID="$(printf '%s' "$MACHINE_ID" | tr -cd 'A-Za-z0-9._:-')"
MACHINE_ID="${MACHINE_ID:0:128}"
"#;

/// Shell step that checks the revoke HTTP response and reports failure explicitly.
const UNIX_REVOKE_DEVICE: &str = r#"REVOKE_FAILED=0
if [ -n "$TEAMD_URL" ] && [ -n "$HOST_ID" ]; then
  REVOKE_BODY_FILE="$(mktemp)"
  REVOKE_HTTP_CODE="$(curl -sSL -o "$REVOKE_BODY_FILE" -w '%{http_code}' -X DELETE "$TEAMD_URL/api/devices/$HOST_ID?purge=1")" || {
    REVOKE_RC=$?
    rm -f "$REVOKE_BODY_FILE"
    echo "[peers-team] ERROR: failed to revoke device '$HOST_ID' at $TEAMD_URL (curl exit $REVOKE_RC)." >&2
    REVOKE_FAILED=1
    REVOKE_HTTP_CODE=""
  }
  if [ "$REVOKE_FAILED" -eq 0 ]; then
    REVOKE_BODY="$(cat "$REVOKE_BODY_FILE")"
    rm -f "$REVOKE_BODY_FILE"
    case "$REVOKE_HTTP_CODE" in
      2??|404) ;;
      *)
        echo "[peers-team] ERROR: failed to revoke device '$HOST_ID' at $TEAMD_URL (HTTP ${REVOKE_HTTP_CODE:-000})." >&2
        if [ -n "$REVOKE_BODY" ]; then
          echo "[peers-team] Server response: $REVOKE_BODY" >&2
        fi
        REVOKE_FAILED=1
        ;;
    esac
  fi
fi
if [ "$REVOKE_FAILED" -ne 0 ]; then
  echo "[peers-team] Local reporter files were removed, but server-side revoke FAILED for '$HOST_ID'. Remove it manually in the peers-team console." >&2
  exit 1
fi
"#;

/// Runner script body for Unix (`macos`, `linux`) that passes the token via `--token-file`
/// or `PEERS_DEVICE_TOKEN` when supported, and falls back with a warning for older binaries.
const UNIX_RUNNER_BODY: &str = r#"ARGS=(--teamd-url "$TEAMD_URL" --peer-id "$PEER_ID")
HELP_OUT="$("$BIN_PATH" --help 2>&1 || true)"
if [ -n "${DGATE_DB:-}" ] && [ -f "$DGATE_DB" ]; then
  ARGS+=(--dgate-db "$DGATE_DB")
fi
if [ -n "${VERIFY_DIR:-}" ]; then
  ARGS+=(--verify-dir "$VERIFY_DIR")
fi
if [ -n "${TASK_MAP:-}" ]; then
  if [ -f "$TASK_MAP" ]; then
    ARGS+=(--task-map "$TASK_MAP")
  else
    while IFS= read -r help_line; do
      case "$help_line" in
        *"--task-map"*"(hot-reloaded)"*)
          ARGS+=(--task-map "$TASK_MAP")
          break
          ;;
      esac
    done <<< "$HELP_OUT"
  fi
fi
case "$HELP_OUT" in
  *--token-file*)
    if [ -n "${TOKEN_FILE:-}" ] && [ -f "$TOKEN_FILE" ]; then
      ARGS+=(--token-file "$TOKEN_FILE")
      unset DEVICE_TOKEN
    elif [ -n "${DEVICE_TOKEN:-}" ]; then
      export PEERS_DEVICE_TOKEN="$DEVICE_TOKEN"
      unset DEVICE_TOKEN
    else
      echo "[peers-team] ERROR: device token file is missing (${TOKEN_FILE:-<unset>})." >&2
      exit 1
    fi
    ;;
  *)
    echo "[peers-team] WARNING: $BIN_PATH does not support --token-file; falling back to legacy --token flag. Upgrade peers-reporter to avoid passing the token in argv." >&2
    LEGACY_TOKEN=""
    if [ -n "${TOKEN_FILE:-}" ] && [ -f "$TOKEN_FILE" ]; then
      LEGACY_TOKEN="$(tr -d '\r\n' < "$TOKEN_FILE")"
    elif [ -n "${DEVICE_TOKEN:-}" ]; then
      LEGACY_TOKEN="$DEVICE_TOKEN"
    fi
    if [ -z "$LEGACY_TOKEN" ]; then
      echo "[peers-team] ERROR: device token file is missing (${TOKEN_FILE:-<unset>})." >&2
      exit 1
    fi
    ARGS+=(--token "$LEGACY_TOKEN")
    unset DEVICE_TOKEN
    ;;
esac
exec "$BIN_PATH" "${ARGS[@]}"
"#;

fn render_macos_installer(
    code: &str,
    teamd_url: &str,
    default_display_name: &str,
    default_repo_dir: &str,
) -> String {
    let q_url = sh_single_quote(teamd_url.trim_end_matches('/'));
    let q_code = sh_single_quote(code);
    let q_name = sh_single_quote(default_display_name);
    let q_repo = sh_single_quote(default_repo_dir);
    let find_reporter = unix_find_reporter();
    let verify_notice =
        unix_verify_config_notice(r#"launchctl kickstart -k gui/\$(id -u)/si.insightflo.peers-team-reporter"#);

    format!(
        r#"#!/usr/bin/env bash
set -euo pipefail

TEAMD_URL={q_url}
ENROLL_CODE={q_code}
DEFAULT_DISPLAY_NAME={q_name}
DEFAULT_REPO_DIR={q_repo}

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

RAW_HOST="$(scutil --get LocalHostName 2>/dev/null || hostname -s 2>/dev/null || hostname)"
HOST_ID="$(printf '%s' "$RAW_HOST" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9._-]+/-/g; s/^-+//; s/-+$//')"
if [ -z "$HOST_ID" ]; then
  HOST_ID="mac-device"
fi
TS_IP="$(tailscale ip -4 2>/dev/null | head -n1 || true)"
DISPLAY_NAME="${{DEFAULT_DISPLAY_NAME:-$RAW_HOST}}"
PEER_ID="${{HOST_ID}}-reporter"

DGATE_DB=""
if [ -f "$HOME/.local/state/dgate/decision.db" ]; then
  DGATE_DB="$HOME/.local/state/dgate/decision.db"
fi

{UNIX_DETECT_VERIFY_PATHS}
{find_reporter}
MACHINE_ID="$(ioreg -rd1 -c IOPlatformExpertDevice 2>/dev/null | awk -F'"' '/IOPlatformUUID/{{print $4; exit}}' || true)"
{UNIX_MACHINE_ID_FALLBACK}
{UNIX_ALLOW_SUFFIX_FLAG}
echo "[peers-team] Enrolling device '$HOST_ID' with $TEAMD_URL ..."

if command -v python3 >/dev/null 2>&1; then
  ENROLL_PAYLOAD="$(python3 - "$ENROLL_CODE" "$HOST_ID" "$DISPLAY_NAME" "$TS_IP" "$PEER_ID" "$MACHINE_ID" "$ALLOW_SUFFIX_JSON" <<'PY'
import json, sys
print(json.dumps({{
    "code": sys.argv[1],
    "host_id": sys.argv[2],
    "display_name": sys.argv[3],
    "tailscale_ip": sys.argv[4],
    "peer_id": sys.argv[5],
    "role": "reporter",
    "machine_id": sys.argv[6],
    "allow_suffix": sys.argv[7] == "true",
}}))
PY
)"
else
  ENROLL_PAYLOAD="{{\"code\":\"$ENROLL_CODE\",\"host_id\":\"$HOST_ID\",\"display_name\":\"$DISPLAY_NAME\",\"tailscale_ip\":\"$TS_IP\",\"peer_id\":\"$PEER_ID\",\"role\":\"reporter\",\"machine_id\":\"$MACHINE_ID\",\"allow_suffix\":$ALLOW_SUFFIX_JSON}}"
fi

{UNIX_ENROLL_REQUEST}

{UNIX_ENROLL_PARSE_RESPONSE}

if [ -z "$DEVICE_TOKEN" ]; then
  echo "[peers-team] ERROR: enrollment did not return a device token." >&2
  exit 1
fi

CONF_DIR="$HOME/.config/peers-team"
mkdir -p "$CONF_DIR"
chmod 700 "$CONF_DIR"

TOKEN_FILE="$CONF_DIR/device.token"
(
  umask 077
  printf '%s\n' "$DEVICE_TOKEN" > "$TOKEN_FILE"
)
chmod 600 "$TOKEN_FILE"

ENV_FILE="$CONF_DIR/reporter.env"
(
  umask 077
  {{
    printf "TEAMD_URL='%s'\n" "$TEAMD_URL"
    printf "HOST_ID='%s'\n" "$HOST_ID"
    printf "PEER_ID='%s'\n" "$PEER_ID"
    printf "TOKEN_FILE='"
    printf '%s' "$TOKEN_FILE" | sed "s/'/'\\\\''/g"
    printf "'\n"
    printf "DGATE_DB='%s'\n" "$DGATE_DB"
    if [ -n "$VERIFY_DIR" ]; then
      printf "VERIFY_DIR='"
      printf '%s' "$VERIFY_DIR" | sed "s/'/'\\\\''/g"
      printf "'\n"
    fi
    if [ -n "$TASK_MAP" ]; then
      printf "TASK_MAP='"
      printf '%s' "$TASK_MAP" | sed "s/'/'\\\\''/g"
      printf "'\n"
    fi
  }} > "$ENV_FILE"
)
chmod 600 "$ENV_FILE"
unset DEVICE_TOKEN ENROLL_RESP

RUN_SCRIPT="$CONF_DIR/run-reporter.sh"
(
  printf '#!/usr/bin/env bash\n'
  printf 'set -euo pipefail\n'
  printf 'set -a\n'
  printf ". '%s'\n" "$(printf '%s' "$ENV_FILE" | sed "s/'/'\\\\''/g")"
  printf 'set +a\n'
  printf "BIN_PATH='"
  printf '%s' "$BIN_PATH" | sed "s/'/'\\\\''/g"
  printf "'\n"
  cat <<'EOF'
{UNIX_RUNNER_BODY}EOF
) > "$RUN_SCRIPT"
chmod 700 "$RUN_SCRIPT"

PLIST_DIR="$HOME/Library/LaunchAgents"
PLIST_PATH="$PLIST_DIR/si.insightflo.peers-team-reporter.plist"
mkdir -p "$PLIST_DIR"

cat > "$PLIST_PATH" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>si.insightflo.peers-team-reporter</string>
  <key>ProgramArguments</key>
  <array>
    <string>$RUN_SCRIPT</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>StandardOutPath</key>
  <string>$CONF_DIR/reporter.out.log</string>
  <key>StandardErrorPath</key>
  <string>$CONF_DIR/reporter.err.log</string>
</dict>
</plist>
EOF

UNINSTALL_SCRIPT="$CONF_DIR/uninstall.sh"
(
  printf '#!/usr/bin/env bash\n'
  printf 'set -euo pipefail\n'
  printf "HOST_ID='%s'\n" "$HOST_ID"
  printf "TEAMD_URL='"
  printf '%s' "$TEAMD_URL" | sed "s/'/'\\\\''/g"
  printf "'\n"
  cat <<'EOF'
PLIST_PATH="$HOME/Library/LaunchAgents/si.insightflo.peers-team-reporter.plist"
CONF_DIR="$HOME/.config/peers-team"
launchctl bootout "gui/$(id -u)/si.insightflo.peers-team-reporter" >/dev/null 2>&1 || launchctl unload "$PLIST_PATH" >/dev/null 2>&1 || true
rm -f "$PLIST_PATH" "$CONF_DIR/reporter.env" "$CONF_DIR/device.token" "$CONF_DIR/run-reporter.sh" "$CONF_DIR/uninstall.sh"
{UNIX_REVOKE_DEVICE}echo "[peers-team] Uninstalled reporter for $HOST_ID."
EOF
) > "$UNINSTALL_SCRIPT"
chmod 700 "$UNINSTALL_SCRIPT"

launchctl bootout "gui/$(id -u)/si.insightflo.peers-team-reporter" >/dev/null 2>&1 || launchctl unload "$PLIST_PATH" >/dev/null 2>&1 || true
launchctl bootstrap "gui/$(id -u)" "$PLIST_PATH" >/dev/null 2>&1 || launchctl load -w "$PLIST_PATH"

{UNIX_CHECK_CONNECTION}
echo "[peers-team] Installed and started peers-reporter for host_id='$HOST_ID'."
{verify_notice}echo "[peers-team] Uninstall anytime via: $UNINSTALL_SCRIPT"
"#
    )
}

fn render_linux_installer(
    code: &str,
    teamd_url: &str,
    default_display_name: &str,
    default_repo_dir: &str,
) -> String {
    let q_url = sh_single_quote(teamd_url.trim_end_matches('/'));
    let q_code = sh_single_quote(code);
    let q_name = sh_single_quote(default_display_name);
    let q_repo = sh_single_quote(default_repo_dir);
    let find_reporter = unix_find_reporter();
    let verify_notice =
        unix_verify_config_notice("systemctl --user restart peers-team-reporter.service");

    format!(
        r#"#!/usr/bin/env bash
set -euo pipefail

TEAMD_URL={q_url}
ENROLL_CODE={q_code}
DEFAULT_DISPLAY_NAME={q_name}
DEFAULT_REPO_DIR={q_repo}

export PATH="$HOME/.cargo/bin:/usr/local/bin:$PATH"

if ! systemctl --user show-environment >/dev/null 2>&1; then
  echo "[peers-team] ERROR: no systemd user session is available for $(id -un), so the reporter could not keep running." >&2
  echo "[peers-team] On a server, run 'sudo loginctl enable-linger $(id -un)', log in again and run the same command again." >&2
  exit 1
fi

RAW_HOST="$(hostname -s 2>/dev/null || hostname)"
HOST_ID="$(printf '%s' "$RAW_HOST" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9._-]+/-/g; s/^-+//; s/-+$//')"
if [ -z "$HOST_ID" ]; then
  HOST_ID="linux-device"
fi
TS_IP="$(tailscale ip -4 2>/dev/null | head -n1 || hostname -I 2>/dev/null | awk '{{print $1}}' || true)"
DISPLAY_NAME="${{DEFAULT_DISPLAY_NAME:-$RAW_HOST}}"
PEER_ID="${{HOST_ID}}-reporter"

DGATE_DB=""
if [ -f "$HOME/.local/state/dgate/decision.db" ]; then
  DGATE_DB="$HOME/.local/state/dgate/decision.db"
fi

{UNIX_DETECT_VERIFY_PATHS}
{find_reporter}
MACHINE_ID=""
if [ -r /etc/machine-id ]; then
  MACHINE_ID="$(tr -d '\r\n' < /etc/machine-id || true)"
elif [ -r /var/lib/dbus/machine-id ]; then
  MACHINE_ID="$(tr -d '\r\n' < /var/lib/dbus/machine-id || true)"
fi
{UNIX_MACHINE_ID_FALLBACK}
{UNIX_ALLOW_SUFFIX_FLAG}
echo "[peers-team] Enrolling device '$HOST_ID' with $TEAMD_URL ..."

if command -v python3 >/dev/null 2>&1; then
  ENROLL_PAYLOAD="$(python3 - "$ENROLL_CODE" "$HOST_ID" "$DISPLAY_NAME" "$TS_IP" "$PEER_ID" "$MACHINE_ID" "$ALLOW_SUFFIX_JSON" <<'PY'
import json, sys
print(json.dumps({{
    "code": sys.argv[1],
    "host_id": sys.argv[2],
    "display_name": sys.argv[3],
    "tailscale_ip": sys.argv[4],
    "peer_id": sys.argv[5],
    "role": "reporter",
    "machine_id": sys.argv[6],
    "allow_suffix": sys.argv[7] == "true",
}}))
PY
)"
else
  ENROLL_PAYLOAD="{{\"code\":\"$ENROLL_CODE\",\"host_id\":\"$HOST_ID\",\"display_name\":\"$DISPLAY_NAME\",\"tailscale_ip\":\"$TS_IP\",\"peer_id\":\"$PEER_ID\",\"role\":\"reporter\",\"machine_id\":\"$MACHINE_ID\",\"allow_suffix\":$ALLOW_SUFFIX_JSON}}"
fi

{UNIX_ENROLL_REQUEST}

{UNIX_ENROLL_PARSE_RESPONSE}

if [ -z "$DEVICE_TOKEN" ]; then
  echo "[peers-team] ERROR: enrollment did not return a device token." >&2
  exit 1
fi

CONF_DIR="$HOME/.config/peers-team"
mkdir -p "$CONF_DIR"
chmod 700 "$CONF_DIR"

TOKEN_FILE="$CONF_DIR/device.token"
(
  umask 077
  printf '%s\n' "$DEVICE_TOKEN" > "$TOKEN_FILE"
)
chmod 600 "$TOKEN_FILE"

ENV_FILE="$CONF_DIR/reporter.env"
(
  umask 077
  {{
    printf "TEAMD_URL='%s'\n" "$TEAMD_URL"
    printf "HOST_ID='%s'\n" "$HOST_ID"
    printf "PEER_ID='%s'\n" "$PEER_ID"
    printf "TOKEN_FILE='"
    printf '%s' "$TOKEN_FILE" | sed "s/'/'\\\\''/g"
    printf "'\n"
    printf "DGATE_DB='%s'\n" "$DGATE_DB"
    if [ -n "$VERIFY_DIR" ]; then
      printf "VERIFY_DIR='"
      printf '%s' "$VERIFY_DIR" | sed "s/'/'\\\\''/g"
      printf "'\n"
    fi
    if [ -n "$TASK_MAP" ]; then
      printf "TASK_MAP='"
      printf '%s' "$TASK_MAP" | sed "s/'/'\\\\''/g"
      printf "'\n"
    fi
  }} > "$ENV_FILE"
)
chmod 600 "$ENV_FILE"
unset DEVICE_TOKEN ENROLL_RESP

RUN_SCRIPT="$CONF_DIR/run-reporter.sh"
(
  printf '#!/usr/bin/env bash\n'
  printf 'set -euo pipefail\n'
  printf 'set -a\n'
  printf ". '%s'\n" "$(printf '%s' "$ENV_FILE" | sed "s/'/'\\\\''/g")"
  printf 'set +a\n'
  printf "BIN_PATH='"
  printf '%s' "$BIN_PATH" | sed "s/'/'\\\\''/g"
  printf "'\n"
  cat <<'EOF'
{UNIX_RUNNER_BODY}EOF
) > "$RUN_SCRIPT"
chmod 700 "$RUN_SCRIPT"

UNIT_DIR="$HOME/.config/systemd/user"
UNIT_PATH="$UNIT_DIR/peers-team-reporter.service"
mkdir -p "$UNIT_DIR"

cat > "$UNIT_PATH" <<EOF
[Unit]
Description=peers-team device reporter
After=network-online.target

[Service]
Type=simple
ExecStart=$RUN_SCRIPT
Restart=always
RestartSec=5

[Install]
WantedBy=default.target
EOF

UNINSTALL_SCRIPT="$CONF_DIR/uninstall.sh"
(
  printf '#!/usr/bin/env bash\n'
  printf 'set -euo pipefail\n'
  printf "HOST_ID='%s'\n" "$HOST_ID"
  printf "TEAMD_URL='"
  printf '%s' "$TEAMD_URL" | sed "s/'/'\\\\''/g"
  printf "'\n"
  cat <<'EOF'
UNIT_PATH="$HOME/.config/systemd/user/peers-team-reporter.service"
CONF_DIR="$HOME/.config/peers-team"
systemctl --user disable --now peers-team-reporter.service >/dev/null 2>&1 || true
rm -f "$UNIT_PATH" "$CONF_DIR/reporter.env" "$CONF_DIR/device.token" "$CONF_DIR/run-reporter.sh" "$CONF_DIR/uninstall.sh"
systemctl --user daemon-reload >/dev/null 2>&1 || true
{UNIX_REVOKE_DEVICE}echo "[peers-team] Uninstalled reporter for $HOST_ID."
EOF
) > "$UNINSTALL_SCRIPT"
chmod 700 "$UNINSTALL_SCRIPT"

systemctl --user daemon-reload
systemctl --user enable peers-team-reporter.service
systemctl --user restart peers-team-reporter.service

{UNIX_CHECK_CONNECTION}
echo "[peers-team] Installed and started peers-reporter for host_id='$HOST_ID'."
if [ "$(loginctl show-user "$(id -un)" -p Linger --value 2>/dev/null || true)" = "no" ]; then
  echo "[peers-team] It stops when you log out. To keep it running: sudo loginctl enable-linger $(id -un)"
fi
{verify_notice}echo "[peers-team] Uninstall anytime via: $UNINSTALL_SCRIPT"
"#
    )
}

fn render_windows_installer(
    code: &str,
    teamd_url: &str,
    default_display_name: &str,
    default_repo_dir: &str,
) -> String {
    let q_url = ps_single_quote(teamd_url.trim_end_matches('/'));
    let q_code = ps_single_quote(code);
    let q_name = ps_single_quote(default_display_name);
    let q_repo = ps_single_quote(default_repo_dir);

    format!(
        r#"$ErrorActionPreference = 'Stop'

$TeamdUrl = {q_url}
$EnrollCode = {q_code}
$DefaultDisplayName = {q_name}
$DefaultRepoDir = {q_repo}

$RawHost = $env:COMPUTERNAME
$HostId = ($RawHost.ToLower() -replace '[^a-z0-9._-]+', '-').Trim('-')
if ([string]::IsNullOrWhiteSpace($HostId)) {{ $HostId = 'win-device' }}
$TsIp = ''
try {{
  $TsIp = ((& tailscale ip -4 2>$null) | Select-Object -First 1).Trim()
}} catch {{
  $TsIp = ''
}}
$DisplayName = if ([string]::IsNullOrWhiteSpace($DefaultDisplayName)) {{ $RawHost }} else {{ $DefaultDisplayName }}
$PeerId = "$HostId-reporter"

$TargetRepoDir = if (-not [string]::IsNullOrWhiteSpace($env:PEERS_TEAM_REPO_DIR)) {{ $env:PEERS_TEAM_REPO_DIR.Trim() }} else {{ $DefaultRepoDir }}
if ([string]::IsNullOrWhiteSpace($TargetRepoDir)) {{
  $RepoCandidates = @(
    $PWD.Path,
    (Join-Path $env:USERPROFILE 'Projects\peers_team'),
    (Join-Path $env:USERPROFILE 'peers_team')
  )
  foreach ($rc in $RepoCandidates) {{
    if (-not [string]::IsNullOrWhiteSpace($rc)) {{
      if ((Test-Path (Join-Path $rc '.herdr\verify') -PathType Container) -or (Test-Path (Join-Path $rc '.herdr\task_map.json') -PathType Leaf)) {{
        $TargetRepoDir = $rc
        break
      }}
    }}
  }}
}}
$VerifyDir = ''
$TaskMap = ''
if (-not [string]::IsNullOrWhiteSpace($TargetRepoDir)) {{
  $VerifyDir = Join-Path $TargetRepoDir '.herdr\verify'
  $TaskMap = Join-Path $TargetRepoDir '.herdr\task_map.json'
}}

$BinPath = $null
$Candidates = @(
  (Join-Path $env:USERPROFILE 'Projects\peers_team\target\release\peers-reporter.exe'),
  (Join-Path $env:USERPROFILE 'peers_team\target\release\peers-reporter.exe')
)
foreach ($c in $Candidates) {{
  if (Test-Path $c) {{ $BinPath = $c; break }}
}}
if (-not $BinPath) {{
  $cmd = Get-Command 'peers-reporter.exe' -ErrorAction SilentlyContinue
  if ($cmd) {{ $BinPath = $cmd.Source }}
}}
$ReleaseBin = Join-Path $env:LOCALAPPDATA 'peers-team\bin\peers-reporter.exe'
if (-not $BinPath -and (Test-Path $ReleaseBin)) {{ $BinPath = $ReleaseBin }}
if (-not $BinPath) {{
  $hasGit = Get-Command 'git' -ErrorAction SilentlyContinue
  $hasCargo = Get-Command 'cargo' -ErrorAction SilentlyContinue
  if ($hasGit -and $hasCargo) {{
    Write-Host '[peers-team] Building peers-reporter from source ...'
    $RepoDir = Join-Path $env:USERPROFILE 'peers_team'
    if (-not (Test-Path (Join-Path $RepoDir '.git'))) {{
      & git clone https://github.com/insightflo/peers-team.git $RepoDir
    }}
    Push-Location $RepoDir
    try {{
      & cargo build --release -p peers-reporter
    }} finally {{
      Pop-Location
    }}
    $BinPath = Join-Path $RepoDir 'target\release\peers-reporter.exe'
  }} else {{
    Write-Host '[peers-team] Installing the released peers-reporter ...'
    & {{ Invoke-RestMethod '{RELEASE_INSTALLER}.ps1' | Invoke-Expression }}
    $BinPath = $ReleaseBin
  }}
}}
if (-not (Test-Path $BinPath)) {{
  throw '[peers-team] Could not get peers-reporter.exe. Nothing was registered; run the same command again after fixing the problem.'
}}

if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {{
  throw '[peers-team] LOCALAPPDATA is not set.'
}}
$BaseDir = Join-Path $env:LOCALAPPDATA 'peers-team'
New-Item -ItemType Directory -Force -Path $BaseDir | Out-Null

$MachineId = ''
try {{
  $MachineId = [string](Get-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Cryptography' -Name 'MachineGuid' -ErrorAction Stop).MachineGuid
}} catch {{
  $MachineId = ''
}}
if ([string]::IsNullOrWhiteSpace($MachineId)) {{
  $MachineIdFile = Join-Path $BaseDir 'machine.id'
  if (Test-Path $MachineIdFile -PathType Leaf) {{
    $MachineId = (Get-Content -Path $MachineIdFile -Raw -ErrorAction SilentlyContinue).Trim()
  }} else {{
    $MachineId = [guid]::NewGuid().ToString()
    Set-Content -Path $MachineIdFile -Value $MachineId -Encoding ASCII -NoNewline
  }}
}}
$MachineId = ($MachineId -replace '[^A-Za-z0-9._:-]', '')
if ($MachineId.Length -gt 128) {{ $MachineId = $MachineId.Substring(0, 128) }}
$AllowSuffix = $true
if ($env:PEERS_TEAM_ALLOW_SUFFIX -match '^(0|false|no)$') {{ $AllowSuffix = $false }}

Write-Host "[peers-team] Enrolling device '$HostId' with $TeamdUrl ..."

$EnrollBody = @{{
  code = $EnrollCode
  host_id = $HostId
  display_name = $DisplayName
  tailscale_ip = $TsIp
  peer_id = $PeerId
  role = 'reporter'
  machine_id = $MachineId
  allow_suffix = $AllowSuffix
}} | ConvertTo-Json -Compress

try {{
  $EnrollResp = Invoke-RestMethod -Method Post -Uri "$TeamdUrl/api/devices/enroll" -ContentType 'application/json' -Body $EnrollBody
}} catch {{
  $StatusCode = $null
  $ErrBody = ''
  if ($_.Exception.Response -and $_.Exception.Response.StatusCode) {{
    $StatusCode = [int]$_.Exception.Response.StatusCode
  }}
  if ($_.ErrorDetails -and $_.ErrorDetails.Message) {{
    $ErrBody = [string]$_.ErrorDetails.Message
  }}
  $IsOtherDevice = ($ErrBody -like '*host_id_in_use_by_other_device*')
  if ($StatusCode -eq 409 -and $IsOtherDevice) {{
    throw "[peers-team] ERROR: enrollment failed (HTTP 409 Conflict). Another computer is already registered as '$HostId'. Do not unregister the existing device; get a new install command and retry with allow_suffix=true or a distinct host_id (registration codes are single-use). Server response: $ErrBody"
  }}
  if ($StatusCode -eq 409) {{
    throw "[peers-team] ERROR: enrollment failed (HTTP 409 Conflict). Device '$HostId' is already registered (or this enrollment code was already used). Unregister the existing device in the peers-team console, then get a new install command from the console and run it (registration codes are single-use)."
  }}
  throw
}}
$RequestedHostId = $HostId
if ($EnrollResp.host_id -and -not [string]::IsNullOrWhiteSpace([string]$EnrollResp.host_id)) {{
  $HostId = [string]$EnrollResp.host_id
}}
if ($EnrollResp.peer_id -and -not [string]::IsNullOrWhiteSpace([string]$EnrollResp.peer_id)) {{
  $PeerId = [string]$EnrollResp.peer_id
}} elseif ($HostId -ne $RequestedHostId) {{
  $PeerId = "$HostId-reporter"
}}
if (($EnrollResp.suffixed -eq $true) -or ($HostId -ne $RequestedHostId)) {{
  Write-Host "[peers-team] NOTICE: hostname '$RequestedHostId' is already registered by another computer; registered this device as '$HostId' (existing device unchanged)."
}}
$DeviceToken = [string]$EnrollResp.token
if ([string]::IsNullOrWhiteSpace($DeviceToken)) {{
  throw '[peers-team] Enrollment did not return a device token.'
}}

$TokenFile = Join-Path $BaseDir 'device.token'
Set-Content -Path $TokenFile -Value $DeviceToken -Encoding ASCII -NoNewline
& icacls $TokenFile /inheritance:r /grant:r "$($env:USERNAME):(R,W)" | Out-Null

$EnvFile = Join-Path $BaseDir 'reporter.env'
$EnvLines = @(
  "TEAMD_URL=$TeamdUrl"
  "HOST_ID=$HostId"
  "PEER_ID=$PeerId"
  "TOKEN_FILE=$TokenFile"
)
if ($BinPath -ine $ReleaseBin) {{
  $EnvLines += "BIN_PATH=$BinPath"
}}
if (-not [string]::IsNullOrWhiteSpace($VerifyDir)) {{
  $EnvLines += "VERIFY_DIR=$VerifyDir"
}}
if (-not [string]::IsNullOrWhiteSpace($TaskMap)) {{
  $EnvLines += "TASK_MAP=$TaskMap"
}}
[System.IO.File]::WriteAllLines($EnvFile, [string[]]$EnvLines, (New-Object System.Text.UTF8Encoding($false)))
& icacls $EnvFile /inheritance:r /grant:r "$($env:USERNAME):(R,W)" | Out-Null

$RunCmd = Join-Path $BaseDir 'run-reporter-windows.cmd'
$RunCmdBody = @'
@echo off
chcp 65001 >nul
setlocal
set "ENV_FILE=%~dp0reporter.env"
if exist "%ENV_FILE%" goto :load_env
echo [peers-team] ERROR: config file is missing at "%ENV_FILE%". 1>&2
exit /b 1
:load_env
set "BIN_PATH="
for /f "usebackq tokens=1,* delims==" %%A in ("%ENV_FILE%") do set "%%A=%%B"
if not defined BIN_PATH set "BIN_PATH=%LOCALAPPDATA%\peers-team\bin\peers-reporter.exe"
if not defined TOKEN_FILE if exist "%~dp0device.token" set "TOKEN_FILE=%~dp0device.token"
if exist "%BIN_PATH%" goto :have_bin
echo [peers-team] ERROR: peers-reporter binary not found at "%BIN_PATH%". 1>&2
exit /b 1
:have_bin
set "TOKEN_ARGS="
"%BIN_PATH%" --help 2>&1 | findstr /C:"--token-file" >nul 2>&1
if not errorlevel 1 goto :use_token_file
echo [peers-team] WARNING: "%BIN_PATH%" does not support --token-file; falling back to legacy --token flag. Upgrade peers-reporter to avoid passing the token in argv. 1>&2
set "LEGACY_TOKEN="
if defined TOKEN_FILE if exist "%TOKEN_FILE%" set /p LEGACY_TOKEN=<"%TOKEN_FILE%"
if not defined LEGACY_TOKEN if defined DEVICE_TOKEN set "LEGACY_TOKEN=%DEVICE_TOKEN%"
if not defined LEGACY_TOKEN (
  echo [peers-team] ERROR: device token file is missing at "%TOKEN_FILE%". 1>&2
  exit /b 1
)
set "TOKEN_ARGS=--token "%LEGACY_TOKEN%""
set "LEGACY_TOKEN="
set "DEVICE_TOKEN="
goto :dispatch
:use_token_file
if defined TOKEN_FILE if exist "%TOKEN_FILE%" goto :use_token_file_flag
if defined DEVICE_TOKEN (
  set "PEERS_DEVICE_TOKEN=%DEVICE_TOKEN%"
  set "DEVICE_TOKEN="
  goto :dispatch
)
echo [peers-team] ERROR: device token file is missing at "%TOKEN_FILE%". 1>&2
exit /b 1
:use_token_file_flag
set "TOKEN_ARGS=--token-file "%TOKEN_FILE%""
set "DEVICE_TOKEN="
:dispatch
if not defined VERIFY_DIR goto :run_base
if not defined TASK_MAP goto :run_verify
if exist "%TASK_MAP%" goto :run_verify_and_map
"%BIN_PATH%" --help 2>&1 | findstr /C:"--task-map" | findstr /C:"(hot-reloaded)" >nul 2>&1
if not errorlevel 1 goto :run_verify_and_map
goto :run_verify
:run_verify_and_map
"%BIN_PATH%" --teamd-url "%TEAMD_URL%" %TOKEN_ARGS% --peer-id "%PEER_ID%" --verify-dir "%VERIFY_DIR%" --task-map "%TASK_MAP%"
exit /b %ERRORLEVEL%
:run_verify
"%BIN_PATH%" --teamd-url "%TEAMD_URL%" %TOKEN_ARGS% --peer-id "%PEER_ID%" --verify-dir "%VERIFY_DIR%"
exit /b %ERRORLEVEL%
:run_base
"%BIN_PATH%" --teamd-url "%TEAMD_URL%" %TOKEN_ARGS% --peer-id "%PEER_ID%"
'@
$RunCmdText = ($RunCmdBody -replace "`r?`n", "`r`n") + "`r`n"
[System.IO.File]::WriteAllText($RunCmd, $RunCmdText, (New-Object System.Text.ASCIIEncoding))

$EscHostId = $HostId.Replace("'", "''")
$EscTeamdUrl = $TeamdUrl.Replace("'", "''")
$UninstallPs1 = Join-Path $BaseDir 'uninstall-windows.ps1'
$UninstallBody = @"
`$ErrorActionPreference = 'SilentlyContinue'
& cmd.exe /d /c "chcp 65001 >nul" | Out-Null
`$HostId = '$EscHostId'
`$TeamdUrl = '$EscTeamdUrl'
`$BaseDir = if (-not [string]::IsNullOrWhiteSpace(`$PSScriptRoot)) {{ `$PSScriptRoot }} else {{ Join-Path `$env:LOCALAPPDATA 'peers-team' }}
`$EnvFile = Join-Path `$BaseDir 'reporter.env'
`$TokenFile = Join-Path `$BaseDir 'device.token'
`$RunCmd = Join-Path `$BaseDir 'run-reporter-windows.cmd'
`$UninstallPs1 = Join-Path `$BaseDir 'uninstall-windows.ps1'
& schtasks /end /tn PeersTeamReporter | Out-Null
& schtasks /delete /f /tn PeersTeamReporter | Out-Null
Remove-Item -Force -LiteralPath `$EnvFile, `$TokenFile, `$RunCmd, `$UninstallPs1 -ErrorAction SilentlyContinue
if (-not [string]::IsNullOrWhiteSpace(`$env:USERPROFILE)) {{
  `$LegacyDir = Join-Path `$env:USERPROFILE '.peers-team'
  if (`$LegacyDir -ine `$BaseDir) {{
    Remove-Item -Force -LiteralPath (Join-Path `$LegacyDir 'reporter.env'), (Join-Path `$LegacyDir 'device.token'), (Join-Path `$LegacyDir 'run-reporter-windows.cmd'), (Join-Path `$LegacyDir 'uninstall-windows.ps1') -ErrorAction SilentlyContinue
  }}
}}
`$RevokeFailed = `$false
try {{
  Invoke-RestMethod -Method Delete -Uri "`$TeamdUrl/api/devices/`${{HostId}}?purge=1" -ErrorAction Stop | Out-Null
}} catch {{
  `$StatusCode = `$null
  if (`$_.Exception.Response -and `$_.Exception.Response.StatusCode) {{
    `$StatusCode = [int]`$_.Exception.Response.StatusCode
  }}
  if (`$StatusCode -eq 404) {{
    # Device is already absent/revoked on the server.
  }} elseif (`$StatusCode) {{
    [Console]::Error.WriteLine("[peers-team] ERROR: failed to revoke device '`$HostId' at '`$TeamdUrl' (HTTP `$StatusCode).")
    `$RevokeFailed = `$true
  }} else {{
    [Console]::Error.WriteLine("[peers-team] ERROR: failed to revoke device '`$HostId' at '`$TeamdUrl' (`$(`$_.Exception.Message)).")
    `$RevokeFailed = `$true
  }}
}}
if (`$RevokeFailed) {{
  [Console]::Error.WriteLine("[peers-team] Local reporter files were removed, but server-side revoke FAILED for '`$HostId'. Remove it manually in the peers-team console.")
  exit 1
}}
Write-Host "[peers-team] Uninstalled reporter for `$HostId."
"@
[System.IO.File]::WriteAllText($UninstallPs1, $UninstallBody, (New-Object System.Text.UTF8Encoding($false)))

$TaskArgs = '/d /c "chcp 65001 >nul && call "%LOCALAPPDATA%\peers-team\run-reporter-windows.cmd""'
if (Get-Command 'Register-ScheduledTask' -ErrorAction SilentlyContinue) {{
  $TaskAction = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument $TaskArgs
  $TaskTrigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
  Register-ScheduledTask -TaskName 'PeersTeamReporter' -Action $TaskAction -Trigger $TaskTrigger -Force | Out-Null
}} else {{
  $SchtasksTr = 'cmd.exe /d /c \"chcp 65001 >nul && call \"%LOCALAPPDATA%\peers-team\run-reporter-windows.cmd\"\"'
  & schtasks /create /f /tn PeersTeamReporter /tr $SchtasksTr /sc onlogon | Out-Null
}}
& schtasks /run /tn PeersTeamReporter | Out-Null

try {{
  $HbBody = @{{ peer_id = $PeerId; phase = 'online' }} | ConvertTo-Json -Compress
  $Headers = @{{ Authorization = "Bearer $DeviceToken" }}
  Invoke-RestMethod -Method Post -Uri "$TeamdUrl/heartbeat" -Headers $Headers -ContentType 'application/json' -Body $HbBody | Out-Null
}} catch {{}}

$DeviceToken = $null
Write-Host "[peers-team] Installed and started PeersTeamReporter for host_id='$HostId'."
if ([string]::IsNullOrWhiteSpace($VerifyDir)) {{
  Write-Host '[peers-team] NOTICE: heartbeats are active, but .herdr\verify and .herdr\task_map.json were not detected automatically (--verify-dir/--task-map not configured).'
  Write-Host "[peers-team] Option A (edit config): add these lines to $EnvFile, then run: schtasks /end /tn PeersTeamReporter; schtasks /run /tn PeersTeamReporter"
  Write-Host 'VERIFY_DIR=<project_dir>\.herdr\verify'
  Write-Host 'TASK_MAP=<project_dir>\.herdr\task_map.json'
  Write-Host '[peers-team]   Example task_map.json: {{"<fork_id>":{{"task_id":"<task_id>","assignee_model":"<model>"}}}}'
  Write-Host "[peers-team] Option B (re-enroll): unregister this device in the console, get a new install command (codes are single-use), run `$env:PEERS_TEAM_REPO_DIR='<project_dir>', then run the new command."
}} elseif ([string]::IsNullOrWhiteSpace($TaskMap) -or -not (Test-Path $TaskMap -PathType Leaf)) {{
  $TaskMapHotReload = $false
  if (-not [string]::IsNullOrWhiteSpace($TaskMap)) {{
    $PrevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {{
      $HelpOut = (& $BinPath --help 2>&1 | Out-String)
    }} catch {{
      $HelpOut = ''
    }} finally {{
      $ErrorActionPreference = $PrevEap
    }}
    foreach ($HelpLine in ($HelpOut -split "`r?`n")) {{
      if ($HelpLine -like '*--task-map*(hot-reloaded)*') {{
        $TaskMapHotReload = $true
        break
      }}
    }}
  }}
  if ($TaskMapHotReload) {{
    Write-Host "[peers-team] NOTICE: heartbeats and --verify-dir are active ($VerifyDir), and --task-map ($TaskMap) is already wired; .herdr\task_map.json was not found yet."
    Write-Host "[peers-team] Create $TaskMap - this peers-reporter supports hot-reload and will pick it up automatically without restart."
  }} else {{
    $TaskMapDisplay = if ([string]::IsNullOrWhiteSpace($TaskMap)) {{ 'unset' }} else {{ $TaskMap }}
    Write-Host "[peers-team] NOTICE: heartbeats and --verify-dir are active ($VerifyDir), but .herdr\task_map.json was not found ($TaskMapDisplay); --task-map was omitted for compatibility with older reporters."
    Write-Host "[peers-team] Create $TaskMapDisplay (or add TASK_MAP=<project_dir>\.herdr\task_map.json to $EnvFile), then run: schtasks /end /tn PeersTeamReporter; schtasks /run /tn PeersTeamReporter"
  }}
  Write-Host '[peers-team]   Example task_map.json: {{"<fork_id>":{{"task_id":"<task_id>","assignee_model":"<model>"}}}}'
  Write-Host "[peers-team] Or unregister this device in the console, get a new install command (codes are single-use), run `$env:PEERS_TEAM_REPO_DIR='<project_dir>', then run the new command."
}}
Write-Host "[peers-team] Uninstall anytime via: powershell -ExecutionPolicy Bypass -File `"$UninstallPs1`""
"#
    )
}

fn render_macos_uninstaller(host_id: &str, teamd_url: &str) -> String {
    let q_host = sh_single_quote(host_id);
    let q_url = sh_single_quote(teamd_url.trim_end_matches('/'));
    format!(
        r#"#!/usr/bin/env bash
set -euo pipefail

HOST_ID={q_host}
TEAMD_URL={q_url}
CONF_DIR="$HOME/.config/peers-team"
PLIST_PATH="$HOME/Library/LaunchAgents/si.insightflo.peers-team-reporter.plist"

if [ -z "$HOST_ID" ] && [ -f "$CONF_DIR/reporter.env" ]; then
  HOST_ID="$(sed -nE "s/^HOST_ID='?([^']*)'?$/\1/p" "$CONF_DIR/reporter.env" | head -n1 || true)"
fi
if [ -z "$HOST_ID" ]; then
  HOST_ID="$(scutil --get LocalHostName 2>/dev/null || hostname -s 2>/dev/null || hostname | tr '[:upper:]' '[:lower:]')"
fi

launchctl bootout "gui/$(id -u)/si.insightflo.peers-team-reporter" >/dev/null 2>&1 || launchctl unload "$PLIST_PATH" >/dev/null 2>&1 || true
rm -f "$PLIST_PATH" "$CONF_DIR/reporter.env" "$CONF_DIR/device.token" "$CONF_DIR/run-reporter.sh" "$CONF_DIR/uninstall.sh"

{UNIX_REVOKE_DEVICE}
echo "[peers-team] Uninstalled macOS reporter for '$HOST_ID'."
"#
    )
}

fn render_linux_uninstaller(host_id: &str, teamd_url: &str) -> String {
    let q_host = sh_single_quote(host_id);
    let q_url = sh_single_quote(teamd_url.trim_end_matches('/'));
    format!(
        r#"#!/usr/bin/env bash
set -euo pipefail

HOST_ID={q_host}
TEAMD_URL={q_url}
CONF_DIR="$HOME/.config/peers-team"
UNIT_PATH="$HOME/.config/systemd/user/peers-team-reporter.service"

if [ -z "$HOST_ID" ] && [ -f "$CONF_DIR/reporter.env" ]; then
  HOST_ID="$(sed -nE "s/^HOST_ID='?([^']*)'?$/\1/p" "$CONF_DIR/reporter.env" | head -n1 || true)"
fi
if [ -z "$HOST_ID" ]; then
  HOST_ID="$(hostname -s 2>/dev/null || hostname | tr '[:upper:]' '[:lower:]')"
fi

systemctl --user disable --now peers-team-reporter.service >/dev/null 2>&1 || true
rm -f "$UNIT_PATH" "$CONF_DIR/reporter.env" "$CONF_DIR/device.token" "$CONF_DIR/run-reporter.sh" "$CONF_DIR/uninstall.sh"
systemctl --user daemon-reload >/dev/null 2>&1 || true

{UNIX_REVOKE_DEVICE}
echo "[peers-team] Uninstalled Linux reporter for '$HOST_ID'."
"#
    )
}

fn render_windows_uninstaller(host_id: &str, teamd_url: &str) -> String {
    let q_host = ps_single_quote(host_id);
    let q_url = ps_single_quote(teamd_url.trim_end_matches('/'));
    format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
& cmd.exe /d /c "chcp 65001 >nul" | Out-Null

$HostId = {q_host}
$TeamdUrl = {q_url}
$BaseDir = if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {{
  Join-Path $env:LOCALAPPDATA 'peers-team'
}} else {{
  Join-Path $env:USERPROFILE '.peers-team'
}}
$ScriptDir = if (-not [string]::IsNullOrWhiteSpace($PSScriptRoot)) {{ $PSScriptRoot }} else {{ $BaseDir }}
$EnvFile = Join-Path $ScriptDir 'reporter.env'
$TokenFile = Join-Path $ScriptDir 'device.token'
$RunCmd = Join-Path $ScriptDir 'run-reporter-windows.cmd'
$UninstallPs1 = Join-Path $ScriptDir 'uninstall-windows.ps1'

if ([string]::IsNullOrWhiteSpace($HostId)) {{
  $HostId = ($env:COMPUTERNAME.ToLower() -replace '[^a-z0-9._-]+', '-').Trim('-')
}}

& schtasks /end /tn PeersTeamReporter | Out-Null
& schtasks /delete /f /tn PeersTeamReporter | Out-Null
Remove-Item -Force -LiteralPath $EnvFile, $TokenFile, $RunCmd, $UninstallPs1 -ErrorAction SilentlyContinue
if (-not [string]::IsNullOrWhiteSpace($env:USERPROFILE)) {{
  $LegacyDir = Join-Path $env:USERPROFILE '.peers-team'
  if ($LegacyDir -ine $ScriptDir) {{
    Remove-Item -Force -LiteralPath (Join-Path $LegacyDir 'reporter.env'), (Join-Path $LegacyDir 'device.token'), (Join-Path $LegacyDir 'run-reporter-windows.cmd'), (Join-Path $LegacyDir 'uninstall-windows.ps1') -ErrorAction SilentlyContinue
  }}
}}

$RevokeFailed = $false
if (-not [string]::IsNullOrWhiteSpace($TeamdUrl) -and -not [string]::IsNullOrWhiteSpace($HostId)) {{
  try {{
    Invoke-RestMethod -Method Delete -Uri "$TeamdUrl/api/devices/${{HostId}}?purge=1" -ErrorAction Stop | Out-Null
  }} catch {{
    $StatusCode = $null
    if ($_.Exception.Response -and $_.Exception.Response.StatusCode) {{
      $StatusCode = [int]$_.Exception.Response.StatusCode
    }}
    if ($StatusCode -eq 404) {{
      # Device is already absent/revoked on the server.
    }} elseif ($StatusCode) {{
      [Console]::Error.WriteLine("[peers-team] ERROR: failed to revoke device '$HostId' at $TeamdUrl (HTTP $StatusCode).")
      $RevokeFailed = $true
    }} else {{
      [Console]::Error.WriteLine("[peers-team] ERROR: failed to revoke device '$HostId' at $TeamdUrl ($($_.Exception.Message)).")
      $RevokeFailed = $true
    }}
  }}
}}

if ($RevokeFailed) {{
  [Console]::Error.WriteLine("[peers-team] Local reporter files were removed, but server-side revoke FAILED for '$HostId'. Remove it manually in the peers-team console.")
  exit 1
}}

Write-Host "[peers-team] Uninstalled Windows reporter for '$HostId'."
"#
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    /// A throwaway machine: an empty home and a PATH that holds only what a test puts there.
    struct Machine {
        root: PathBuf,
    }

    impl Machine {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("teamd_installer_{name}_{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("bin")).unwrap();
            fs::create_dir_all(root.join("home")).unwrap();
            let machine = Self { root };
            for tool in [
                "bash", "sh", "sed", "tr", "hostname", "head", "cat", "chmod", "mkdir", "id",
                "mktemp", "rm",
            ] {
                let path = Command::new("sh").args(["-c", &format!("command -v {tool}")]).output();
                let path = String::from_utf8(path.unwrap().stdout).unwrap();
                if Path::new(path.trim()).is_absolute() {
                    std::os::unix::fs::symlink(path.trim(), machine.root.join("bin").join(tool))
                        .unwrap();
                }
            }
            // Answers enrollment, revoke, and heartbeat while honoring `-o`, `-w`, and `-K -`.
            machine.add_program(
                "curl",
                r#"echo "$*" >> "$HOME/curl.log"
OUT=""
WRITE_OUT=""
URL=""
READ_STDIN_CFG=0
while [ $# -gt 0 ]; do
  case "$1" in
    -o) OUT="$2"; shift 2 ;;
    -w) WRITE_OUT="$2"; shift 2 ;;
    -K)
      if [ "$2" = "-" ]; then READ_STDIN_CFG=1; fi
      shift 2
      ;;
    http://*|https://*) URL="$1"; shift ;;
    *) shift ;;
  esac
done
if [ "$READ_STDIN_CFG" -eq 1 ]; then
  cat >> "$HOME/curl_stdin.log"
fi
STATUS="404"
BODY=""
case "$URL" in
  */api/devices/enroll*)
    STATUS="${MOCK_ENROLL_STATUS:-200}"
    if [ "$STATUS" = "200" ] || [ "$STATUS" = "201" ]; then
      BODY='{"token":"dev-token"}'
    else
      BODY='{"error":"conflict"}'
    fi
    ;;
  */api/devices/*)
    STATUS="${MOCK_REVOKE_STATUS:-200}"
    BODY='{"ok":true}'
    if [ "$STATUS" != "200" ] && [ "$STATUS" != "404" ]; then
      BODY='{"error":"revoke failed"}'
    elif [ "$STATUS" = "404" ]; then
      BODY='{"error":"not found"}'
    fi
    ;;
  */heartbeat*)
    STATUS="200"
    BODY=""
    ;;
  *)
    exit 22
    ;;
esac
if [ -n "$OUT" ]; then
  printf '%s' "$BODY" > "$OUT"
else
  printf '%s' "$BODY"
fi
if [ -n "$WRITE_OUT" ]; then
  printf '%s' "$STATUS"
fi
exit 0"#,
            );
            machine.add_program("systemctl", "exit 0");
            machine.add_program("loginctl", "echo no");
            machine
        }

        fn add_program(&self, name: &str, body: &str) {
            let path = self.root.join("bin").join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn install(&self) -> Output {
            let (_, script) =
                render_installer(TargetOs::Linux, "enr_once", "http://hub.test:8787/", "box one");
            self.install_script(script, &[])
        }

        fn install_script(&self, script: String, extra_env: &[(&str, &str)]) -> Output {
            // The script adds /usr/local/bin itself; keep a developer's own tools out.
            let script = script.replace("/usr/local/bin:", "");
            let file = self.root.join("install.sh");
            fs::write(&file, script).unwrap();
            let mut cmd = Command::new(self.root.join("bin/bash"));
            cmd.arg(&file)
                .current_dir(&self.root)
                .env_clear()
                .env("HOME", self.root.join("home"))
                .env("PATH", self.root.join("bin"));
            for (k, v) in extra_env {
                cmd.env(k, v);
            }
            cmd.output().unwrap()
        }

        fn run_reporter(&self) -> Vec<String> {
            self.run_reporter_output().0
        }

        fn run_reporter_output(&self) -> (Vec<String>, String) {
            let log = self.root.join("home/args.log");
            let _ = fs::remove_file(&log);
            let runner = self.root.join("home/.config/peers-team/run-reporter.sh");
            let out = Command::new(self.root.join("bin/bash"))
                .arg(&runner)
                .env_clear()
                .env("HOME", self.root.join("home"))
                .env("PATH", self.root.join("bin"))
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "run-reporter.sh failed: {}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let args = fs::read_to_string(&log)
                .unwrap_or_default()
                .lines()
                .map(|s| s.to_string())
                .collect();
            (args, String::from_utf8_lossy(&out.stderr).to_string())
        }

        fn run_shell_script(&self, script: &str, extra_env: &[(&str, &str)]) -> Output {
            let file = self.root.join("tmp_script.sh");
            fs::write(&file, script).unwrap();
            let mut cmd = Command::new(self.root.join("bin/bash"));
            cmd.arg(&file)
                .current_dir(&self.root)
                .env_clear()
                .env("HOME", self.root.join("home"))
                .env("PATH", self.root.join("bin"));
            for (k, v) in extra_env {
                cmd.env(k, v);
            }
            cmd.output().unwrap()
        }

        fn enrolled(&self) -> bool {
            fs::read_to_string(self.root.join("home/curl.log"))
                .unwrap_or_default()
                .contains("/api/devices/enroll")
        }
    }

    impl Drop for Machine {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_machine_that_is_not_ready_keeps_its_enrollment_code() {
        // Neither the program nor a way to build it, and the download fails.
        let bare = Machine::new("bare");
        let out = bare.install();
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(!out.status.success());
        assert!(err.contains("Nothing was registered"), "{err}");
        assert!(!bare.enrolled(), "the one-time code must still be usable");

        // A server where nobody is logged in has no systemd user session.
        let headless = Machine::new("headless");
        headless.add_program("peers-reporter", "exit 0");
        headless.add_program("systemctl", "exit 1");
        let out = headless.install();
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(!out.status.success());
        assert!(err.contains("loginctl enable-linger"), "{err}");
        assert!(!headless.enrolled(), "the one-time code must still be usable");
    }

    #[test]
    fn a_ready_machine_is_enrolled_and_told_what_to_expect() {
        let ready = Machine::new("ready");
        ready.add_program("peers-reporter", "exit 0");
        let out = ready.install();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(out.status.success(), "{text}{}", String::from_utf8_lossy(&out.stderr));
        assert!(text.contains("Installed and started peers-reporter"), "{text}");
        assert!(text.contains("stops when you log out"), "{text}");
        assert!(ready.enrolled());
        let token_file = ready.root.join("home/.config/peers-team/device.token");
        assert_eq!(fs::read_to_string(&token_file).unwrap().trim(), "dev-token");
        assert_eq!(fs::metadata(&token_file).unwrap().permissions().mode() & 0o777, 0o600);
        let env_file = ready.root.join("home/.config/peers-team/reporter.env");
        let env_text = fs::read_to_string(&env_file).unwrap();
        assert!(!env_text.contains("DEVICE_TOKEN"), "{env_text}");
        assert!(!env_text.contains("dev-token"), "{env_text}");
        assert!(env_text.contains("TOKEN_FILE="), "{env_text}");
        assert_eq!(fs::metadata(&env_file).unwrap().permissions().mode() & 0o777, 0o600);
        let curl_argv = fs::read_to_string(ready.root.join("home/curl.log")).unwrap();
        assert!(!curl_argv.contains("dev-token"), "token leaked into curl argv: {curl_argv}");
        assert!(
            !curl_argv.contains("Authorization: Bearer"),
            "Authorization header leaked into curl argv: {curl_argv}"
        );
        let curl_stdin = fs::read_to_string(ready.root.join("home/curl_stdin.log")).unwrap();
        assert!(
            curl_stdin.contains(r#"header = "Authorization: Bearer dev-token""#),
            "expected bearer header via stdin config, got: {curl_stdin}"
        );
    }

    #[test]
    fn every_installer_gets_the_program_before_it_uses_the_code() {
        for os in [TargetOs::Macos, TargetOs::Linux, TargetOs::Windows] {
            let (_, script) = render_installer(os, "enr_once", "http://hub.test:8787", "box");
            let ready = script.find("Nothing was registered").expect("explains a failed start");
            let enroll = script.find("/api/devices/enroll").unwrap();
            assert!(ready < enroll, "{os:?} spends the code before it knows it can go on");
        }
    }

    #[test]
    fn normalize_repo_dir_handles_edge_cases() {
        assert_eq!(normalize_repo_dir(None), "");
        assert_eq!(normalize_repo_dir(Some("   \r\n")), "");
        assert_eq!(normalize_repo_dir(Some("/Users/dev/repo///")), "/Users/dev/repo");
        assert_eq!(normalize_repo_dir(Some("/")), "/");
        assert_eq!(normalize_repo_dir(Some("///")), "/");
        assert_eq!(normalize_repo_dir(Some(r"C:\work\repo\\")), r"C:\work\repo");
        assert_eq!(normalize_repo_dir(Some(r"C:\")), r"C:\");
        assert_eq!(normalize_repo_dir(Some("/tmp/a\nb")), "/tmp/ab");
    }

    #[test]
    fn scripts_support_optional_repo_dir_across_all_oses() {
        for os in [TargetOs::Macos, TargetOs::Linux] {
            let (_, without) = render_installer(os, "enr_once", "http://hub.test:8787", "box");
            assert!(without.contains("DEFAULT_REPO_DIR=''"));
            assert!(without.contains("PEERS_TEAM_REPO_DIR"));
            assert!(without.contains(".herdr/verify"));
            assert!(without.contains(".herdr/task_map.json"));
            assert!(without.contains("--verify-dir"));
            assert!(without.contains("--task-map"));

            let (_, with_repo) = render_installer_with_repo(
                os,
                "enr_once",
                "http://hub.test:8787",
                "box",
                Some("/opt/my repo's/peers_team/"),
            );
            assert!(with_repo.contains("DEFAULT_REPO_DIR='/opt/my repo'\\''s/peers_team'"));
            let check = Command::new("bash")
                .args(["-n"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .and_then(|mut child| {
                    use std::io::Write;
                    child.stdin.take().unwrap().write_all(with_repo.as_bytes())?;
                    child.wait_with_output()
                })
                .unwrap();
            assert!(
                check.status.success(),
                "{os:?} bash -n failed: {}",
                String::from_utf8_lossy(&check.stderr)
            );
        }

        let (_, win_without) =
            render_installer(TargetOs::Windows, "enr_once", "http://hub.test:8787", "box");
        assert!(win_without.contains("$DefaultRepoDir = ''"));
        assert!(win_without.contains("PEERS_TEAM_REPO_DIR"));
        assert!(win_without.contains(r".herdr\verify"));
        assert!(win_without.contains(r".herdr\task_map.json"));
        assert!(win_without.contains("--verify-dir"));
        assert!(win_without.contains("--task-map"));
        assert!(win_without.contains("if not defined VERIFY_DIR goto :run_base"));
        assert!(win_without.contains(r#"if exist "%TASK_MAP%" goto :run_verify_and_map"#));
        assert!(win_without.contains(
            r#"findstr /C:"--task-map" | findstr /C:"(hot-reloaded)""#
        ));
        assert!(win_without.contains(":run_verify_and_map"));

        let (_, win_with) = render_installer_with_repo(
            TargetOs::Windows,
            "enr_once",
            "http://hub.test:8787",
            "box",
            Some(r"C:\Users\o'brien\peers_team\"),
        );
        assert!(win_with.contains(r"$DefaultRepoDir = 'C:\Users\o''brien\peers_team'"));
        assert!(win_with.contains("$TargetRepoDir"));
        assert!(win_with.contains("VERIFY_DIR=$VerifyDir"));
        assert!(win_with.contains("TASK_MAP=$TaskMap"));
    }

    #[test]
    fn unix_runner_omits_verify_flags_when_repo_dir_is_unset_and_undetected() {
        let machine = Machine::new("no_repo");
        machine.add_program("peers-reporter", r#"printf '%s\n' "$@" > "$HOME/args.log""#);
        let out = machine.install();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

        let env_text =
            fs::read_to_string(machine.root.join("home/.config/peers-team/reporter.env")).unwrap();
        assert!(!env_text.contains("VERIFY_DIR="), "{env_text}");
        assert!(!env_text.contains("TASK_MAP="), "{env_text}");

        let args = machine.run_reporter();
        assert!(!args.iter().any(|a| a == "--verify-dir"), "{args:?}");
        assert!(!args.iter().any(|a| a == "--task-map"), "{args:?}");
        assert!(args.iter().any(|a| a == "--teamd-url"), "{args:?}");
    }

    #[test]
    fn unix_runner_populates_verify_flags_for_explicit_repo_dir_with_special_chars() {
        let machine = Machine::new("explicit_repo");
        machine.add_program("peers-reporter", r#"printf '%s\n' "$@" > "$HOME/args.log""#);
        let repo = machine.root.join("my repo's checkout");
        let verify_dir = repo.join(".herdr/verify");
        let task_map = repo.join(".herdr/task_map.json");
        fs::create_dir_all(&verify_dir).unwrap();

        let (_, script) = render_installer_with_repo(
            TargetOs::Linux,
            "enr_once",
            "http://hub.test:8787",
            "box",
            Some(repo.to_str().unwrap()),
        );
        let out = machine.install_script(script, &[]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

        // Before task_map.json exists: --verify-dir is passed, --task-map is skipped.
        let args = machine.run_reporter();
        let v_idx = args.iter().position(|a| a == "--verify-dir").expect("--verify-dir present");
        assert_eq!(args[v_idx + 1], verify_dir.to_str().unwrap());
        assert!(!args.iter().any(|a| a == "--task-map"), "{args:?}");

        // Once task_map.json exists: both flags are passed with exact unmangled paths.
        fs::write(&task_map, "{}").unwrap();
        let args = machine.run_reporter();
        let v_idx = args.iter().position(|a| a == "--verify-dir").expect("--verify-dir present");
        assert_eq!(args[v_idx + 1], verify_dir.to_str().unwrap());
        let m_idx = args.iter().position(|a| a == "--task-map").expect("--task-map present");
        assert_eq!(args[m_idx + 1], task_map.to_str().unwrap());
    }

    #[test]
    fn unix_runner_passes_missing_task_map_for_hot_reload_reporter_only() {
        let new_machine = Machine::new("task_map_hot_reload");
        new_machine.add_program(
            "peers-reporter",
            r#"if [ "${1:-}" = "--help" ]; then
  echo "    --task-map <PATH>          Optional JSON file mapping fork_id -> task_id (hot-reloaded)" >&2
  exit 0
fi
printf '%s\n' "$@" > "$HOME/args.log""#,
        );
        let repo = new_machine.root.join("repo-new");
        let verify_dir = repo.join(".herdr/verify");
        let task_map = repo.join(".herdr/task_map.json");
        fs::create_dir_all(&verify_dir).unwrap();
        let (_, script) = render_installer_with_repo(
            TargetOs::Linux,
            "enr_once",
            "http://hub.test:8787",
            "box",
            Some(repo.to_str().unwrap()),
        );
        let out = new_machine.install_script(script, &[]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        // File does not exist yet, but hot-reload reporter still receives --task-map.
        assert!(!task_map.exists());
        let args = new_machine.run_reporter();
        let v_idx = args.iter().position(|a| a == "--verify-dir").expect("--verify-dir present");
        assert_eq!(args[v_idx + 1], verify_dir.to_str().unwrap());
        let m_idx = args.iter().position(|a| a == "--task-map").expect("--task-map present");
        assert_eq!(args[m_idx + 1], task_map.to_str().unwrap());

        // Old reporter (without hot-reloaded marker): omits --task-map when absent, passes when present.
        let old_machine = Machine::new("task_map_legacy");
        old_machine.add_program(
            "peers-reporter",
            r#"if [ "${1:-}" = "--help" ]; then
  echo "    --task-map <PATH>          Optional JSON file mapping fork_id -> task_id" >&2
  exit 0
fi
printf '%s\n' "$@" > "$HOME/args.log""#,
        );
        let old_repo = old_machine.root.join("repo-old");
        let old_verify = old_repo.join(".herdr/verify");
        let old_map = old_repo.join(".herdr/task_map.json");
        fs::create_dir_all(&old_verify).unwrap();
        let (_, script) = render_installer_with_repo(
            TargetOs::Linux,
            "enr_once",
            "http://hub.test:8787",
            "box",
            Some(old_repo.to_str().unwrap()),
        );
        let out = old_machine.install_script(script, &[]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let args = old_machine.run_reporter();
        assert!(args.iter().any(|a| a == "--verify-dir"), "{args:?}");
        assert!(!args.iter().any(|a| a == "--task-map"), "{args:?}");
        fs::write(&old_map, "{}").unwrap();
        let args = old_machine.run_reporter();
        let m_idx = args.iter().position(|a| a == "--task-map").expect("--task-map present");
        assert_eq!(args[m_idx + 1], old_map.to_str().unwrap());

        // Marker on a separate line from --task-map must not trigger hot-reload detection.
        let split_machine = Machine::new("task_map_split_line");
        split_machine.add_program(
            "peers-reporter",
            r#"if [ "${1:-}" = "--help" ]; then
  echo "    --task-map <PATH>          Optional JSON file mapping fork_id -> task_id" >&2
  echo "    --other <X>                (hot-reloaded)" >&2
  exit 0
fi
printf '%s\n' "$@" > "$HOME/args.log""#,
        );
        let split_repo = split_machine.root.join("repo-split");
        fs::create_dir_all(split_repo.join(".herdr/verify")).unwrap();
        let (_, script) = render_installer_with_repo(
            TargetOs::Linux,
            "enr_once",
            "http://hub.test:8787",
            "box",
            Some(split_repo.to_str().unwrap()),
        );
        let out = split_machine.install_script(script, &[]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let args = split_machine.run_reporter();
        assert!(!args.iter().any(|a| a == "--task-map"), "{args:?}");
    }

    #[test]
    fn unix_runner_supports_env_override_and_checkout_autodetect() {
        let env_machine = Machine::new("env_override");
        env_machine.add_program("peers-reporter", r#"printf '%s\n' "$@" > "$HOME/args.log""#);
        let repo = env_machine.root.join("env-repo");
        fs::create_dir_all(repo.join(".herdr/verify")).unwrap();
        fs::write(repo.join(".herdr/task_map.json"), "{}").unwrap();
        let (_, script) =
            render_installer(TargetOs::Linux, "enr_once", "http://hub.test:8787", "box");
        let out = env_machine.install_script(script, &[("PEERS_TEAM_REPO_DIR", repo.to_str().unwrap())]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let args = env_machine.run_reporter();
        assert!(args.contains(&repo.join(".herdr/verify").to_str().unwrap().to_string()), "{args:?}");
        assert!(
            args.contains(&repo.join(".herdr/task_map.json").to_str().unwrap().to_string()),
            "{args:?}"
        );

        let auto_machine = Machine::new("autodetect");
        auto_machine.add_program("peers-reporter", r#"printf '%s\n' "$@" > "$HOME/args.log""#);
        let auto_repo = auto_machine.root.join("home/peers_team");
        fs::create_dir_all(auto_repo.join(".herdr/verify")).unwrap();
        fs::write(auto_repo.join(".herdr/task_map.json"), "{}").unwrap();
        let out = auto_machine.install();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let args = auto_machine.run_reporter();
        assert!(
            args.contains(&auto_repo.join(".herdr/verify").to_str().unwrap().to_string()),
            "{args:?}"
        );
        assert!(
            args.contains(&auto_repo.join(".herdr/task_map.json").to_str().unwrap().to_string()),
            "{args:?}"
        );
    }

    fn assert_bash_syntax_ok(label: &str, script: &str) {
        let check = Command::new("bash")
            .args(["-n"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                use std::io::Write;
                child.stdin.take().unwrap().write_all(script.as_bytes())?;
                child.wait_with_output()
            })
            .unwrap();
        assert!(
            check.status.success(),
            "{label} bash -n failed: {}",
            String::from_utf8_lossy(&check.stderr)
        );
    }

    #[test]
    fn all_three_os_scripts_pass_syntax_and_contain_token_file_and_409_guidance() {
        for os in [TargetOs::Macos, TargetOs::Linux] {
            let (_, inst) = render_installer(os, "enr_once", "http://hub.test:8787", "box");
            assert_bash_syntax_ok(&format!("{os:?} installer"), &inst);
            assert!(inst.contains("--token-file"), "{os:?} missing --token-file probe");
            assert!(inst.contains("PEERS_DEVICE_TOKEN"), "{os:?} missing env fallback");
            assert!(inst.contains("device.token"), "{os:?} missing device.token");
            assert!(inst.contains("HTTP 409 Conflict"), "{os:?} missing 409 message");
            assert!(
                inst.contains("Unregister the existing device in the peers-team console"),
                "{os:?} missing unregister guidance"
            );
            let conflict_start =
                inst.find(r#"if [ "$ENROLL_HTTP_CODE" = "409" ]; then"#).expect("unix 409 branch");
            let conflict_end = conflict_start + inst[conflict_start..].find("\nfi\n").unwrap();
            let conflict_block = &inst[conflict_start..conflict_end];
            assert!(
                conflict_block.contains("get a new install command from the console"),
                "{os:?} 409 branch missing new install command guidance: {conflict_block}"
            );
            assert!(
                conflict_block.contains("registration codes are single-use"),
                "{os:?} 409 branch missing single-use code note: {conflict_block}"
            );
            assert!(
                !conflict_block.contains("re-run this same command")
                    && !conflict_block.contains("same command"),
                "{os:?} 409 branch must not advise re-running the same command: {conflict_block}"
            );
            assert!(
                !inst.contains("re-run this same command"),
                "{os:?} installer must not advise re-running this same command"
            );
            assert!(
                inst.contains("server-side revoke FAILED"),
                "{os:?} embedded uninstaller missing revoke failure message"
            );
            assert!(
                !inst.contains(r#"-H "Authorization: Bearer"#),
                "{os:?} passes Authorization header on curl argv"
            );
            assert!(inst.contains("-K -"), "{os:?} connection check should use curl -K -");
            assert!(
                !inst.contains(r#"printf "DEVICE_TOKEN="#),
                "{os:?} must not duplicate DEVICE_TOKEN in reporter.env"
            );
            assert!(inst.contains("2??|404)"), "{os:?} uninstaller must treat 404 as success");

            let (_, uninst) = render_uninstaller(os, "box-1", "http://hub.test:8787");
            assert_bash_syntax_ok(&format!("{os:?} uninstaller"), &uninst);
            assert!(
                uninst.contains("server-side revoke FAILED"),
                "{os:?} standalone uninstaller missing revoke failure message"
            );
            assert!(uninst.contains("device.token"), "{os:?} uninstaller misses device.token");
            assert!(uninst.contains("2??|404)"), "{os:?} uninstaller must treat 404 as success");
        }

        let (_, win_inst) =
            render_installer(TargetOs::Windows, "enr_once", "http://hub.test:8787", "box");
        assert!(win_inst.contains("--token-file"), "windows missing --token-file probe");
        assert!(win_inst.contains("PEERS_DEVICE_TOKEN"), "windows missing env fallback");
        assert!(win_inst.contains("device.token"), "windows missing device.token");
        assert!(
            !win_inst.contains(r#""DEVICE_TOKEN=$DeviceToken""#),
            "windows must not duplicate DEVICE_TOKEN in reporter.env"
        );
        assert!(
            win_inst.contains(
                r#""%BIN_PATH%" --teamd-url "%TEAMD_URL%" %TOKEN_ARGS% --peer-id "%PEER_ID%""#
            ),
            "windows launch line should not embed --token directly"
        );
        assert!(win_inst.contains("HTTP 409 Conflict"), "windows missing 409 message");
        assert!(
            win_inst.contains("Unregister the existing device in the peers-team console"),
            "windows missing unregister guidance"
        );
        let conflict_start = win_inst.find("if ($StatusCode -eq 409)").expect("windows 409 branch");
        let conflict_end = conflict_start + win_inst[conflict_start..].find('}').unwrap();
        let conflict_block = &win_inst[conflict_start..conflict_end];
        assert!(conflict_block.contains("throw "), "windows 409 branch must use throw: {conflict_block}");
        assert!(
            !conflict_block.contains("exit 1"),
            "windows 409 branch must not exit 1: {conflict_block}"
        );
        assert!(
            conflict_block.contains("get a new install command from the console"),
            "windows 409 branch missing new install command guidance: {conflict_block}"
        );
        assert!(
            conflict_block.contains("registration codes are single-use"),
            "windows 409 branch missing single-use code note: {conflict_block}"
        );
        assert!(
            !conflict_block.contains("re-run this same command")
                && !conflict_block.contains("same command"),
            "windows 409 branch must not advise re-running the same command: {conflict_block}"
        );
        assert!(
            !win_inst.contains("re-run this same command"),
            "windows installer must not advise re-running this same command"
        );
        assert!(
            win_inst.contains("server-side revoke FAILED"),
            "windows embedded uninstaller missing revoke failure message"
        );
        assert!(
            win_inst.contains("-ErrorAction Stop"),
            "windows embedded uninstaller needs -ErrorAction Stop"
        );
        assert!(
            win_inst.contains("${HostId}?purge=1"),
            "windows embedded uninstaller must brace HostId before ?purge=1"
        );
        assert!(
            !win_inst.contains("$HostId?purge"),
            "windows embedded uninstaller must not use unbraced $HostId?purge"
        );
        assert!(
            win_inst.contains("$StatusCode -eq 404"),
            "windows embedded uninstaller must treat 404 as success"
        );

        let (_, win_uninst) =
            render_uninstaller(TargetOs::Windows, "win-box", "http://hub.test:8787");
        assert!(
            win_uninst.contains("server-side revoke FAILED"),
            "windows standalone uninstaller missing revoke failure message"
        );
        assert!(
            win_uninst.contains("-ErrorAction Stop"),
            "windows standalone uninstaller needs -ErrorAction Stop"
        );
        assert!(win_uninst.contains("device.token"), "windows uninstaller misses device.token");
        assert!(
            win_uninst.contains("${HostId}?purge=1"),
            "windows standalone uninstaller must brace HostId before ?purge=1"
        );
        assert!(
            !win_uninst.contains("$HostId?purge"),
            "windows standalone uninstaller must not use unbraced $HostId?purge"
        );
        assert!(
            win_uninst.contains("$StatusCode -eq 404"),
            "windows standalone uninstaller must treat 404 as success"
        );
    }

    fn extract_windows_run_cmd_body(win_installer: &str) -> &str {
        let marker = "$RunCmdBody = @'\n";
        let start = win_installer
            .find(marker)
            .expect("windows installer should define single-quoted $RunCmdBody")
            + marker.len();
        let rest = &win_installer[start..];
        let end = rest
            .find("\n'@")
            .expect("windows installer should terminate $RunCmdBody here-string");
        &rest[..end]
    }

    fn extract_windows_uninstall_body(win_installer: &str) -> &str {
        let marker = "$UninstallBody = @\"\n";
        let start = win_installer
            .find(marker)
            .expect("windows installer should define $UninstallBody")
            + marker.len();
        let rest = &win_installer[start..];
        let end = rest
            .find("\n\"@")
            .expect("windows installer should terminate $UninstallBody here-string");
        &rest[..end]
    }

    #[test]
    fn windows_hangul_and_space_path_safety() {
        let (_, win_inst) = render_installer_with_repo(
            TargetOs::Windows,
            "enr_once",
            "http://hub.test:8787",
            "box",
            Some(r"C:\Users\홍길동 테스트\peers_team"),
        );

        // 1. run-reporter-windows.cmd: pure ASCII, no expanded user path, chcp 65001 before parsing, %~dp0 & %LOCALAPPDATA%, quoted args.
        let cmd_body = extract_windows_run_cmd_body(&win_inst);
        assert!(
            cmd_body.is_ascii(),
            "run-reporter-windows.cmd must contain only ASCII characters:\n{cmd_body}"
        );
        for forbidden in ["C:\\Users\\", "홍길동", "$EnvFile", "$BinPath", "$TokenFile", "$BaseDir", "$RunCmd"] {
            assert!(
                !cmd_body.contains(forbidden),
                "run-reporter-windows.cmd must not contain '{forbidden}':\n{cmd_body}"
            );
        }
        let chcp_pos = cmd_body.find("chcp 65001 >nul").expect("chcp 65001 >nul missing");
        let for_pos = cmd_body.find("for /f ").expect("for /f env loader missing");
        let bin_pos = cmd_body.find("\"%BIN_PATH%\"").expect("quoted %BIN_PATH% missing");
        assert!(chcp_pos < for_pos, "chcp 65001 must run before reading reporter.env");
        assert!(chcp_pos < bin_pos, "chcp 65001 must run before invoking %BIN_PATH%");
        assert!(cmd_body.contains("%~dp0reporter.env"), "must use %~dp0 for reporter.env");
        assert!(cmd_body.contains("%~dp0device.token"), "must use %~dp0 for device.token fallback");
        assert!(
            cmd_body.contains(r"%LOCALAPPDATA%\peers-team\bin\peers-reporter.exe"),
            "must use %LOCALAPPDATA% for default peers-reporter.exe path"
        );
        for quoted in [
            "\"%ENV_FILE%\"",
            "\"%BIN_PATH%\"",
            "\"%TOKEN_FILE%\"",
            "\"%VERIFY_DIR%\"",
            "\"%TASK_MAP%\"",
            "\"%TEAMD_URL%\"",
            "\"%PEER_ID%\"",
        ] {
            assert!(
                cmd_body.contains(quoted),
                "run-reporter-windows.cmd must double-quote {quoted}:\n{cmd_body}"
            );
        }
        assert!(
            win_inst.contains("[System.IO.File]::WriteAllText($RunCmd, $RunCmdText, (New-Object System.Text.ASCIIEncoding))"),
            "run-reporter-windows.cmd must be written as BOM-free ASCII"
        );
        assert!(
            win_inst.contains("($RunCmdBody -replace \"`r?`n\", \"`r`n\")"),
            "run-reporter-windows.cmd must normalize CRLF line endings for cmd.exe"
        );
        assert!(
            win_inst.contains("if ($BinPath -ine $ReleaseBin)"),
            "BIN_PATH should only be written to reporter.env when different from $ReleaseBin"
        );

        // 2. Embedded uninstall-windows.ps1: pure ASCII, no expanded user path, chcp 65001, $PSScriptRoot & $env:LOCALAPPDATA, UTF-8 no BOM.
        let uninst_body = extract_windows_uninstall_body(&win_inst);
        assert!(
            uninst_body.is_ascii(),
            "embedded uninstall-windows.ps1 must contain only ASCII characters:\n{uninst_body}"
        );
        for forbidden in ["C:\\Users\\", "홍길동", "'$EnvFile'", "'$TokenFile'", "'$RunCmd'", "'$UninstallPs1'"] {
            assert!(
                !uninst_body.contains(forbidden),
                "embedded uninstall-windows.ps1 must not contain '{forbidden}':\n{uninst_body}"
            );
        }
        let u_chcp = uninst_body.find("chcp 65001 >nul").expect("embedded uninstaller missing chcp 65001");
        let u_rm = uninst_body.find("Remove-Item").expect("embedded uninstaller missing Remove-Item");
        assert!(u_chcp < u_rm, "embedded uninstaller must run chcp 65001 before file cleanup");
        assert!(uninst_body.contains("$PSScriptRoot"), "embedded uninstaller must use $PSScriptRoot");
        assert!(uninst_body.contains("$env:LOCALAPPDATA"), "embedded uninstaller must use $env:LOCALAPPDATA");
        assert!(uninst_body.contains("-LiteralPath"), "embedded uninstaller must use -LiteralPath");
        assert!(uninst_body.contains("${HostId}?purge=1"), "embedded uninstaller must brace HostId before ?purge=1");
        assert!(uninst_body.contains("$StatusCode -eq 404"), "embedded uninstaller must treat 404 as success");
        assert!(
            win_inst.contains("[System.IO.File]::WriteAllText($UninstallPs1, $UninstallBody, (New-Object System.Text.UTF8Encoding($false)))"),
            "embedded uninstall-windows.ps1 must be written as BOM-free UTF-8"
        );

        // 3. Standalone uninstaller: pure ASCII, no C:\Users\, chcp 65001, $PSScriptRoot & $env:LOCALAPPDATA, -LiteralPath.
        let (_, win_uninst) = render_uninstaller(TargetOs::Windows, "win-box", "http://hub.test:8787");
        assert!(win_uninst.is_ascii(), "standalone windows uninstaller must be pure ASCII");
        assert!(!win_uninst.contains("C:\\Users\\"), "standalone uninstaller must not hardcode C:\\Users\\");
        assert!(win_uninst.contains("chcp 65001 >nul"), "standalone uninstaller must run chcp 65001");
        assert!(win_uninst.contains("$PSScriptRoot"), "standalone uninstaller must use $PSScriptRoot");
        assert!(win_uninst.contains("$env:LOCALAPPDATA"), "standalone uninstaller must use $env:LOCALAPPDATA");
        assert!(win_uninst.contains("-LiteralPath"), "standalone uninstaller must use -LiteralPath");

        // 4. Scheduled task registration uses chcp 65001 and %LOCALAPPDATA% with no literal user path.
        assert!(
            win_inst.contains("New-ScheduledTaskAction -Execute 'cmd.exe' -Argument $TaskArgs"),
            "installer must register scheduled task via New-ScheduledTaskAction"
        );
        assert!(
            win_inst.contains(r#"$TaskArgs = '/d /c "chcp 65001 >nul && call "%LOCALAPPDATA%\peers-team\run-reporter-windows.cmd""'"#),
            "scheduled task args must invoke chcp 65001 and quoted %LOCALAPPDATA% path"
        );
        assert!(
            win_inst.contains(r#"schtasks /create /f /tn PeersTeamReporter /tr $SchtasksTr /sc onlogon"#),
            "schtasks fallback must use quoted %LOCALAPPDATA% /TR"
        );
        assert!(
            win_inst.contains(r#"chcp 65001 >nul && call \"%LOCALAPPDATA%\peers-team\run-reporter-windows.cmd\"\"'"#),
            "schtasks fallback must invoke chcp 65001 and escaped quoted %LOCALAPPDATA% path"
        );
        assert!(
            !win_inst.contains(r#"/tr "`"$RunCmd`"""#),
            "installer must not embed expanded $RunCmd directly in schtasks /tr"
        );
        let (_, win_inst_default) =
            render_installer(TargetOs::Windows, "enr_once", "http://hub.test:8787", "box");
        assert!(
            !win_inst_default.contains("C:\\Users\\"),
            "windows installer template must not hardcode C:\\Users\\"
        );
    }

    fn has_unescaped_paren(line: &str) -> bool {
        let mut caret_run = 0usize;
        for ch in line.chars() {
            if ch == '^' {
                caret_run += 1;
                continue;
            }
            if (ch == '(' || ch == ')') && caret_run % 2 == 0 {
                return true;
            }
            caret_run = 0;
        }
        false
    }

    fn find_unescaped_parens_in_if_blocks(cmd_body: &str) -> (usize, Vec<(usize, String)>) {
        let mut depth = 0usize;
        let mut blocks_seen = 0usize;
        let mut offenders = Vec::new();
        for (idx, raw_line) in cmd_body.lines().enumerate() {
            let trimmed = raw_line.trim();
            let lower = trimmed.to_ascii_lowercase();
            if depth == 0 {
                if lower.starts_with("if ") && trimmed.ends_with('(') {
                    depth = 1;
                    blocks_seen += 1;
                }
                continue;
            }
            if trimmed == ")" {
                depth -= 1;
                continue;
            }
            if lower.starts_with(")") && lower.ends_with('(') {
                blocks_seen += 1;
                continue;
            }
            if lower.starts_with("if ") && trimmed.ends_with('(') {
                depth += 1;
                blocks_seen += 1;
                continue;
            }
            if has_unescaped_paren(trimmed) {
                offenders.push((idx + 1, raw_line.to_string()));
            }
        }
        assert_eq!(depth, 0, "unclosed if (...) block in run-reporter-windows.cmd:\n{cmd_body}");
        (blocks_seen, offenders)
    }

    #[test]
    fn windows_run_cmd_if_blocks_have_no_unescaped_parens() {
        let (_, win_inst) =
            render_installer(TargetOs::Windows, "enr_once", "http://hub.test:8787", "box");
        let cmd_body = extract_windows_run_cmd_body(&win_inst);
        assert!(
            cmd_body.contains("if not defined LEGACY_TOKEN ("),
            "expected LEGACY_TOKEN block:\n{cmd_body}"
        );
        assert!(
            cmd_body.contains("if defined DEVICE_TOKEN ("),
            "expected DEVICE_TOKEN block:\n{cmd_body}"
        );
        assert!(
            !cmd_body.contains("(%TOKEN_FILE%)"),
            "run-reporter-windows.cmd must not wrap %TOKEN_FILE% in parens:\n{cmd_body}"
        );

        let (blocks_seen, offenders) = find_unescaped_parens_in_if_blocks(cmd_body);
        assert!(
            blocks_seen >= 2,
            "expected to inspect at least 2 if (...) blocks, got {blocks_seen}"
        );
        assert!(
            offenders.is_empty(),
            "found unescaped parentheses inside cmd if (...) blocks: {offenders:?}"
        );

        // Sanity-check that the scanner catches unescaped parens and accepts escaped ones.
        let bad = "if not defined LEGACY_TOKEN (\n  echo ERROR (%TOKEN_FILE%). 1>&2\n  exit /b 1\n)";
        let (bad_blocks, bad_offenders) = find_unescaped_parens_in_if_blocks(bad);
        assert_eq!(bad_blocks, 1);
        assert_eq!(bad_offenders.len(), 1);

        let escaped =
            "if not defined LEGACY_TOKEN (\n  echo ERROR ^(%TOKEN_FILE%^). 1>&2\n  exit /b 1\n)";
        let (esc_blocks, esc_offenders) = find_unescaped_parens_in_if_blocks(escaped);
        assert_eq!(esc_blocks, 1);
        assert!(esc_offenders.is_empty());
    }

    #[test]
    fn unix_runner_uses_token_file_or_env_when_supported_and_omits_argv_token() {
        let machine = Machine::new("token_file_supported");
        machine.add_program(
            "peers-reporter",
            r#"if [ "${1:-}" = "--help" ]; then
  echo "  --token-file <PATH>  Read device Bearer token from file"
  exit 0
fi
printf '%s\n' "$@" > "$HOME/args.log"
printf 'PEERS_DEVICE_TOKEN=%s\nDEVICE_TOKEN=%s\n' "${PEERS_DEVICE_TOKEN:-}" "${DEVICE_TOKEN:-}" > "$HOME/env.log""#,
        );
        let out = machine.install();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

        let token_file = machine.root.join("home/.config/peers-team/device.token");
        assert_eq!(fs::read_to_string(&token_file).unwrap().trim(), "dev-token");
        assert_eq!(fs::metadata(&token_file).unwrap().permissions().mode() & 0o777, 0o600);

        let runner_text =
            fs::read_to_string(machine.root.join("home/.config/peers-team/run-reporter.sh"))
                .unwrap();
        assert_bash_syntax_ok("generated run-reporter.sh", &runner_text);
        let uninstall_text =
            fs::read_to_string(machine.root.join("home/.config/peers-team/uninstall.sh")).unwrap();
        assert_bash_syntax_ok("generated uninstall.sh", &uninstall_text);

        let env_text =
            fs::read_to_string(machine.root.join("home/.config/peers-team/reporter.env")).unwrap();
        assert!(!env_text.contains("DEVICE_TOKEN"), "{env_text}");
        assert!(!env_text.contains("dev-token"), "{env_text}");

        // With device.token present: uses --token-file, omits --token, unsets DEVICE_TOKEN.
        let (args, stderr) = machine.run_reporter_output();
        assert!(!args.iter().any(|a| a == "--token"), "unexpected --token in argv: {args:?}");
        let idx = args.iter().position(|a| a == "--token-file").expect("--token-file present");
        assert_eq!(args[idx + 1], token_file.to_str().unwrap());
        let env_log = fs::read_to_string(machine.root.join("home/env.log")).unwrap();
        assert!(env_log.contains("DEVICE_TOKEN=\n"), "{env_log}");
        assert!(!stderr.contains("WARNING"), "{stderr}");

        // Without device.token and without legacy env var: fails clearly.
        fs::remove_file(&token_file).unwrap();
        let runner = machine.root.join("home/.config/peers-team/run-reporter.sh");
        let missing = Command::new(machine.root.join("bin/bash"))
            .arg(&runner)
            .env_clear()
            .env("HOME", machine.root.join("home"))
            .env("PATH", machine.root.join("bin"))
            .output()
            .unwrap();
        assert!(!missing.status.success());
        assert!(
            String::from_utf8_lossy(&missing.stderr).contains("device token file is missing"),
            "{}",
            String::from_utf8_lossy(&missing.stderr)
        );

        // Without device.token but with legacy DEVICE_TOKEN in env: exports PEERS_DEVICE_TOKEN.
        let legacy_env_out = Command::new(machine.root.join("bin/bash"))
            .arg(&runner)
            .env_clear()
            .env("HOME", machine.root.join("home"))
            .env("PATH", machine.root.join("bin"))
            .env("DEVICE_TOKEN", "legacy-env-tok")
            .output()
            .unwrap();
        assert!(
            legacy_env_out.status.success(),
            "{}",
            String::from_utf8_lossy(&legacy_env_out.stderr)
        );
        let args: Vec<String> = fs::read_to_string(machine.root.join("home/args.log"))
            .unwrap_or_default()
            .lines()
            .map(|s| s.to_string())
            .collect();
        assert!(!args.iter().any(|a| a == "--token"), "unexpected --token in argv: {args:?}");
        assert!(!args.iter().any(|a| a == "--token-file"), "{args:?}");
        let env_log = fs::read_to_string(machine.root.join("home/env.log")).unwrap();
        assert!(env_log.contains("PEERS_DEVICE_TOKEN=legacy-env-tok\n"), "{env_log}");
        assert!(env_log.contains("DEVICE_TOKEN=\n"), "{env_log}");
    }

    #[test]
    fn unix_runner_falls_back_cleanly_for_older_reporter_without_token_file() {
        let machine = Machine::new("legacy_reporter");
        machine.add_program(
            "peers-reporter",
            r#"if [ "${1:-}" = "--help" ]; then
  echo "  --token <TOKEN>  Device Bearer token"
  exit 0
fi
printf '%s\n' "$@" > "$HOME/args.log""#,
        );
        let out = machine.install();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

        let (args, stderr) = machine.run_reporter_output();
        let idx = args.iter().position(|a| a == "--token").expect("legacy --token fallback");
        assert_eq!(args[idx + 1], "dev-token");
        assert!(!args.iter().any(|a| a == "--token-file"), "{args:?}");
        assert!(stderr.contains("does not support --token-file"), "{stderr}");
        assert!(stderr.contains("falling back to legacy --token"), "{stderr}");
    }

    #[test]
    fn linux_installer_reports_actionable_409_message_on_conflict() {
        let machine = Machine::new("enroll_409");
        machine.add_program("peers-reporter", "exit 0");
        let (_, script) =
            render_installer(TargetOs::Linux, "enr_once", "http://hub.test:8787/", "box");
        let out = machine.install_script(script, &[("MOCK_ENROLL_STATUS", "409")]);
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("HTTP 409 Conflict"), "{err}");
        assert!(
            err.contains("Unregister the existing device in the peers-team console"),
            "{err}"
        );
        assert!(err.contains("get a new install command from the console"), "{err}");
        assert!(err.contains("registration codes are single-use"), "{err}");
        assert!(!err.contains("re-run this same command") && !err.contains("same command"), "{err}");
        assert!(!err.contains("curl: (22)"), "{err}");
    }

    #[test]
    fn installers_handle_suffixed_host_id_and_other_device_409_without_unregister_advice() {
        // 1. Suffixed 201 updates HOST_ID and PEER_ID in env/uninstaller and reports clearly.
        let suffixed = Machine::new("enroll_suffixed");
        suffixed.add_program("peers-reporter", "exit 0");
        suffixed.add_program(
            "curl",
            r#"OUT=""
WRITE_OUT=""
URL=""
while [ $# -gt 0 ]; do
  case "$1" in
    -o) OUT="$2"; shift 2 ;;
    -w) WRITE_OUT="$2"; shift 2 ;;
    -d) printf '%s\n' "$2" >> "$HOME/payload.log"; shift 2 ;;
    -K) if [ "$2" = "-" ]; then cat >/dev/null; fi; shift 2 ;;
    http://*|https://*) URL="$1"; shift ;;
    *) shift ;;
  esac
done
case "$URL" in
  */api/devices/enroll*)
    BODY='{"token":"tok-suffixed","host_id":"box-a1b2c3","peer_id":"box-a1b2c3-reporter","requested_host_id":"box","suffixed":true}'
    STATUS="201"
    ;;
  */heartbeat*) BODY=""; STATUS="200" ;;
  *) BODY='{"ok":true}'; STATUS="200" ;;
esac
[ -n "$OUT" ] && printf '%s' "$BODY" > "$OUT" || printf '%s' "$BODY"
[ -n "$WRITE_OUT" ] && printf '%s' "$STATUS"
exit 0"#,
        );
        let (_, script) =
            render_installer(TargetOs::Linux, "enr_once", "http://hub.test:8787/", "box");
        let out = suffixed.install_script(script, &[]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{stdout}{stderr}");
        assert!(stdout.contains("box-a1b2c3"), "{stdout}");
        let payload = fs::read_to_string(suffixed.root.join("home/payload.log")).unwrap();
        assert!(payload.contains(r#""allow_suffix": true"#) || payload.contains(r#""allow_suffix":true"#), "{payload}");
        assert!(payload.contains(r#""machine_id""#), "{payload}");
        let env_text =
            fs::read_to_string(suffixed.root.join("home/.config/peers-team/reporter.env")).unwrap();
        assert!(env_text.contains("HOST_ID='box-a1b2c3'"), "{env_text}");
        assert!(env_text.contains("PEER_ID='box-a1b2c3-reporter'"), "{env_text}");
        let uninst_text =
            fs::read_to_string(suffixed.root.join("home/.config/peers-team/uninstall.sh")).unwrap();
        assert!(uninst_text.contains("HOST_ID='box-a1b2c3'"), "{uninst_text}");

        // 2. Other-device 409 does not tell operator to unregister existing device.
        let other = Machine::new("enroll_other_409");
        other.add_program("peers-reporter", "exit 0");
        other.add_program(
            "curl",
            r#"OUT=""
WRITE_OUT=""
while [ $# -gt 0 ]; do
  case "$1" in
    -o) OUT="$2"; shift 2 ;;
    -w) WRITE_OUT="$2"; shift 2 ;;
    -d) printf '%s\n' "$2" >> "$HOME/payload.log"; shift 2 ;;
    *) shift ;;
  esac
done
BODY='{"error":"conflict","reason":"host_id_in_use_by_other_device","same_device":false,"suggested_host_id":"box-d4e5f6"}'
[ -n "$OUT" ] && printf '%s' "$BODY" > "$OUT" || printf '%s' "$BODY"
[ -n "$WRITE_OUT" ] && printf '409'
exit 0"#,
        );
        let (_, script) =
            render_installer(TargetOs::Linux, "enr_once", "http://hub.test:8787/", "box");
        let out = other.install_script(script, &[("PEERS_TEAM_ALLOW_SUFFIX", "0")]);
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("box-d4e5f6"), "{err}");
        assert!(err.contains("Do not unregister the existing device"), "{err}");
        assert!(!err.contains("Unregister the existing device"), "{err}");
        let payload = fs::read_to_string(other.root.join("home/payload.log")).unwrap();
        assert!(payload.contains(r#""allow_suffix": false"#) || payload.contains(r#""allow_suffix":false"#), "{payload}");

        // 3. macOS and Windows rendered scripts include suffix/machine_id plumbing.
        let (_, mac) = render_installer(TargetOs::Macos, "enr_once", "http://hub.test:8787", "mac");
        assert!(mac.contains("IOPlatformUUID"));
        assert!(mac.contains("host_id_in_use_by_other_device"));
        assert!(mac.contains("allow_suffix"));
        let (_, win) =
            render_installer(TargetOs::Windows, "enr_once", "http://hub.test:8787", "win");
        assert!(win.contains("MachineGuid"));
        assert!(win.contains("host_id_in_use_by_other_device"));
        assert!(win.contains("allow_suffix"));
        assert!(win.contains("Do not unregister the existing device"));
    }

    #[test]
    fn unix_uninstallers_report_revoke_failure_explicitly_and_succeed_on_200_or_404() {
        let machine = Machine::new("uninst_revoke");
        machine.add_program("peers-reporter", "exit 0");
        machine.add_program("launchctl", "exit 0");

        // Standalone Linux and macOS uninstallers fail loudly on 500 and succeed on 200 or 404.
        for os in [TargetOs::Linux, TargetOs::Macos] {
            let (_, script) = render_uninstaller(os, "box-1", "http://hub.test:8787");
            let fail_out = machine.run_shell_script(&script, &[("MOCK_REVOKE_STATUS", "500")]);
            assert!(!fail_out.status.success(), "{os:?} should fail on HTTP 500");
            let stdout = String::from_utf8_lossy(&fail_out.stdout);
            let stderr = String::from_utf8_lossy(&fail_out.stderr);
            assert!(!stdout.contains("Uninstalled"), "{os:?} falsely reported success: {stdout}");
            assert!(stderr.contains("failed to revoke device"), "{os:?} stderr: {stderr}");
            assert!(stderr.contains("HTTP 500"), "{os:?} stderr: {stderr}");
            assert!(stderr.contains("server-side revoke FAILED"), "{os:?} stderr: {stderr}");

            for ok_status in ["200", "404"] {
                let ok_out =
                    machine.run_shell_script(&script, &[("MOCK_REVOKE_STATUS", ok_status)]);
                assert!(
                    ok_out.status.success(),
                    "{os:?} failed on HTTP {ok_status}: {}",
                    String::from_utf8_lossy(&ok_out.stderr)
                );
                assert!(
                    String::from_utf8_lossy(&ok_out.stdout).contains("Uninstalled"),
                    "{os:?} missing Uninstalled confirmation on HTTP {ok_status}"
                );
            }
        }

        // Embedded uninstall.sh treats 404 as success and fails loudly on 403.
        let out = machine.install();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let embedded_path = machine.root.join("home/.config/peers-team/uninstall.sh");
        let embedded_script = fs::read_to_string(&embedded_path).unwrap();
        let ok_404 =
            machine.run_shell_script(&embedded_script, &[("MOCK_REVOKE_STATUS", "404")]);
        assert!(
            ok_404.status.success(),
            "embedded uninstall.sh failed on HTTP 404: {}",
            String::from_utf8_lossy(&ok_404.stderr)
        );
        assert!(String::from_utf8_lossy(&ok_404.stdout).contains("Uninstalled"));
        assert!(!machine.root.join("home/.config/peers-team/device.token").exists());

        let fail_out =
            machine.run_shell_script(&embedded_script, &[("MOCK_REVOKE_STATUS", "403")]);
        assert!(!fail_out.status.success());
        assert!(!String::from_utf8_lossy(&fail_out.stdout).contains("Uninstalled"));
        let stderr = String::from_utf8_lossy(&fail_out.stderr);
        assert!(stderr.contains("HTTP 403"), "{stderr}");
        assert!(stderr.contains("server-side revoke FAILED"), "{stderr}");
    }

    #[test]
    fn all_three_os_installers_include_missing_verify_config_notice() {
        let expected_json = r#"{"<fork_id>":{"task_id":"<task_id>","assignee_model":"<model>"}}"#;
        for (os, restart_cmd) in [
            (
                TargetOs::Macos,
                r#"launchctl kickstart -k gui/\$(id -u)/si.insightflo.peers-team-reporter"#,
            ),
            (
                TargetOs::Linux,
                "systemctl --user restart peers-team-reporter.service",
            ),
        ] {
            let (_, script) = render_installer(os, "enr_once", "http://hub.test:8787", "box");
            assert_bash_syntax_ok(&format!("{os:?} installer notice"), &script);
            assert!(script.contains("NOTICE: heartbeats are active"), "{os:?}");
            assert!(script.contains(".herdr/verify and .herdr/task_map.json"), "{os:?}");
            assert!(script.contains("echo \"VERIFY_DIR='<project_dir>/.herdr/verify'\""), "{os:?}");
            assert!(script.contains("echo \"TASK_MAP='<project_dir>/.herdr/task_map.json'\""), "{os:?}");
            assert!(
                !script.lines().any(|l| {
                    let t = l.trim();
                    t.starts_with("echo \"[peers-team]")
                        && (t.contains("  VERIFY_DIR=") || t.contains("  TASK_MAP="))
                }),
                "{os:?} sample env lines must not carry [peers-team] prefix"
            );
            assert!(script.contains(restart_cmd), "{os:?} missing restart cmd");
            assert!(script.contains(expected_json), "{os:?} missing task_map.json format");
            assert!(script.contains("get a new install command (codes are single-use)"), "{os:?}");
            assert!(script.contains("cd <project_dir>, and run the new command there"), "{os:?}");
            assert!(script.contains("supports hot-reload and will pick it up automatically without restart"), "{os:?}");
            assert!(script.contains("--task-map was omitted for compatibility with older reporters"), "{os:?}");
            let notice_start = script
                .find("if [ -z \"$VERIFY_DIR\" ]; then")
                .expect("unix verify notice block");
            let notice_block = &script[notice_start..];
            assert!(
                !notice_block.contains("re-run with PEERS_TEAM_REPO_DIR"),
                "{os:?} must not advise passing PEERS_TEAM_REPO_DIR to curl | bash"
            );
            assert!(
                !notice_block.contains("re-run this same command"),
                "{os:?} notice must not advise re-running a single-use code"
            );
        }

        let (_, win) =
            render_installer(TargetOs::Windows, "enr_once", "http://hub.test:8787", "box");
        assert!(win.contains("if ([string]::IsNullOrWhiteSpace($VerifyDir))"), "windows missing branch");
        assert!(
            win.contains("elseif ([string]::IsNullOrWhiteSpace($TaskMap) -or -not (Test-Path $TaskMap -PathType Leaf))"),
            "windows task_map missing branch"
        );
        assert!(win.contains("NOTICE: heartbeats are active"));
        assert!(win.contains(r".herdr\verify and .herdr\task_map.json"));
        assert!(win.contains(r"Write-Host 'VERIFY_DIR=<project_dir>\.herdr\verify'"));
        assert!(win.contains(r"Write-Host 'TASK_MAP=<project_dir>\.herdr\task_map.json'"));
        assert!(
            !win.lines().any(|l| {
                let t = l.trim();
                t.starts_with("Write-Host '[peers-team]")
                    && (t.contains("  VERIFY_DIR=") || t.contains("  TASK_MAP="))
            }),
            "windows sample env lines must not carry [peers-team] prefix"
        );
        assert!(
            win.contains("[System.IO.File]::WriteAllLines($EnvFile, [string[]]$EnvLines, (New-Object System.Text.UTF8Encoding($false)))"),
            "windows reporter.env must be written with BOM-free UTF-8"
        );
        assert!(
            !win.contains("Set-Content -Path $EnvFile -Value $EnvLines -Encoding UTF8"),
            "windows reporter.env must not use Set-Content -Encoding UTF8 (writes BOM in PS 5.1)"
        );
        assert!(
            win.contains("Set-Content -Path $TokenFile -Value $DeviceToken -Encoding ASCII -NoNewline"),
            "windows device.token must remain BOM-free ASCII"
        );
        assert!(win.contains("schtasks /end /tn PeersTeamReporter; schtasks /run /tn PeersTeamReporter"));
        assert!(win.contains(expected_json), "windows missing task_map.json format");
        assert!(win.contains("get a new install command (codes are single-use)"));
        assert!(win.contains("`$env:PEERS_TEAM_REPO_DIR='<project_dir>'"));
        assert!(win.contains("supports hot-reload and will pick it up automatically without restart"));
        assert!(win.contains("--task-map was omitted for compatibility with older reporters"));
        assert!(win.contains("$ErrorActionPreference = 'Continue'"), "windows probe must guard PS 5.1 stderr");
        assert!(
            !win.contains("re-run with PEERS_TEAM_REPO_DIR"),
            "windows must advise PowerShell env syntax"
        );
        assert!(
            !win.contains("Set PEERS_TEAM_REPO_DIR=<project_dir> and re-run"),
            "windows must not advise bare re-run"
        );
    }

    #[test]
    fn unix_installer_prints_verify_notice_only_when_verify_or_task_map_missing() {
        let expected_json = r#"{"<fork_id>":{"task_id":"<task_id>","assignee_model":"<model>"}}"#;

        // 1. Neither verify_dir nor task_map configured/detected.
        let missing_both = Machine::new("notice_missing_both");
        missing_both.add_program("peers-reporter", "exit 0");
        let out = missing_both.install();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        assert!(stdout.contains("NOTICE: heartbeats are active"), "{stdout}");
        assert!(
            stdout.lines().any(|l| l == "VERIFY_DIR='<project_dir>/.herdr/verify'"),
            "expected bare copy-paste VERIFY_DIR= line:\n{stdout}"
        );
        assert!(
            stdout.lines().any(|l| l == "TASK_MAP='<project_dir>/.herdr/task_map.json'"),
            "expected bare copy-paste TASK_MAP= line:\n{stdout}"
        );
        assert!(stdout.contains("systemctl --user restart peers-team-reporter.service"), "{stdout}");
        assert!(stdout.contains(expected_json), "{stdout}");
        assert!(stdout.contains("get a new install command (codes are single-use)"), "{stdout}");
        assert!(stdout.contains("cd <project_dir>, and run the new command there"), "{stdout}");
        assert!(!stdout.contains("PEERS_TEAM_REPO_DIR"), "{stdout}");

        // 2a. verify_dir configured, task_map.json absent, OLD reporter -> omitted + restart required.
        let missing_map_old = Machine::new("notice_missing_map_old");
        missing_map_old.add_program(
            "peers-reporter",
            r#"if [ "${1:-}" = "--help" ]; then
  echo "    --task-map <PATH>          Optional JSON file mapping fork_id -> task_id" >&2
  exit 0
fi"#,
        );
        let repo = missing_map_old.root.join("repo-only-verify-old");
        fs::create_dir_all(repo.join(".herdr/verify")).unwrap();
        let (_, script) = render_installer_with_repo(
            TargetOs::Linux,
            "enr_once",
            "http://hub.test:8787",
            "box",
            Some(repo.to_str().unwrap()),
        );
        let out = missing_map_old.install_script(script, &[]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        assert!(stdout.contains("heartbeats and --verify-dir are active"), "{stdout}");
        assert!(stdout.contains("--task-map was omitted for compatibility with older reporters"), "{stdout}");
        assert!(stdout.contains("systemctl --user restart peers-team-reporter.service"), "{stdout}");
        assert!(stdout.contains(expected_json), "{stdout}");
        assert!(!stdout.contains("without restart"), "{stdout}");

        // 2b. verify_dir configured, task_map.json absent, NEW hot-reload reporter -> already wired, no restart.
        let missing_map_new = Machine::new("notice_missing_map_new");
        missing_map_new.add_program(
            "peers-reporter",
            r#"if [ "${1:-}" = "--help" ]; then
  echo "    --task-map <PATH>          Optional JSON file mapping fork_id -> task_id (hot-reloaded)" >&2
  exit 0
fi"#,
        );
        let repo = missing_map_new.root.join("repo-only-verify-new");
        fs::create_dir_all(repo.join(".herdr/verify")).unwrap();
        let (_, script) = render_installer_with_repo(
            TargetOs::Linux,
            "enr_once",
            "http://hub.test:8787",
            "box",
            Some(repo.to_str().unwrap()),
        );
        let out = missing_map_new.install_script(script, &[]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        assert!(stdout.contains("is already wired"), "{stdout}");
        assert!(stdout.contains("supports hot-reload and will pick it up automatically without restart"), "{stdout}");
        assert!(stdout.contains(expected_json), "{stdout}");
        assert!(!stdout.contains("--task-map was omitted"), "{stdout}");

        // 3. Both verify_dir and task_map.json present -> no missing-config NOTICE.
        let configured = Machine::new("notice_both_configured");
        configured.add_program("peers-reporter", "exit 0");
        let repo = configured.root.join("repo-full");
        fs::create_dir_all(repo.join(".herdr/verify")).unwrap();
        fs::write(repo.join(".herdr/task_map.json"), "{}").unwrap();
        let (_, script) = render_installer_with_repo(
            TargetOs::Linux,
            "enr_once",
            "http://hub.test:8787",
            "box",
            Some(repo.to_str().unwrap()),
        );
        let out = configured.install_script(script, &[]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        assert!(!stdout.contains("NOTICE:"), "unexpected notice when both configured: {stdout}");
        assert!(!stdout.contains("--task-map was omitted"), "{stdout}");

        // 4. Both auto-detected -> no missing-config NOTICE.
        let autodetect = Machine::new("notice_autodetect");
        autodetect.add_program("peers-reporter", "exit 0");
        let auto_repo = autodetect.root.join("home/peers_team");
        fs::create_dir_all(auto_repo.join(".herdr/verify")).unwrap();
        fs::write(auto_repo.join(".herdr/task_map.json"), "{}").unwrap();
        let out = autodetect.install();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        assert!(!stdout.contains("NOTICE:"), "unexpected notice when auto-detected: {stdout}");
    }
}
