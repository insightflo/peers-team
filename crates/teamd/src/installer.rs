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

/// Generate a complete, self-contained, idempotent installer script for `os`.
pub fn render_installer(
    os: TargetOs,
    code: &str,
    teamd_url: &str,
    default_display_name: &str,
) -> (&'static str, String) {
    let body = match os {
        TargetOs::Macos => render_macos_installer(code, teamd_url, default_display_name),
        TargetOs::Linux => render_linux_installer(code, teamd_url, default_display_name),
        TargetOs::Windows => render_windows_installer(code, teamd_url, default_display_name),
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

/// Shell step that asks the hub whether it accepts this device, instead of assuming so.
const UNIX_CHECK_CONNECTION: &str = r#"(
  set -a
  . "$ENV_FILE"
  set +a
  HTTP_CODE="$(curl -sS -o /dev/null -w '%{http_code}' -X POST "$TEAMD_URL/heartbeat" \
    -H "Authorization: Bearer $DEVICE_TOKEN" \
    -H "Content-Type: application/json" \
    -d "{\"peer_id\":\"$PEER_ID\",\"phase\":\"online\"}" 2>/dev/null || true)"
  case "$HTTP_CODE" in
    2??|400|404) ;;
    *) echo "[peers-team] WARNING: the hub at $TEAMD_URL did not accept this device (HTTP ${HTTP_CODE:-000})." >&2 ;;
  esac
)
"#;

fn render_macos_installer(code: &str, teamd_url: &str, default_display_name: &str) -> String {
    let q_url = sh_single_quote(teamd_url.trim_end_matches('/'));
    let q_code = sh_single_quote(code);
    let q_name = sh_single_quote(default_display_name);
    let find_reporter = unix_find_reporter();

    format!(
        r#"#!/usr/bin/env bash
set -euo pipefail

TEAMD_URL={q_url}
ENROLL_CODE={q_code}
DEFAULT_DISPLAY_NAME={q_name}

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

{find_reporter}
echo "[peers-team] Enrolling device '$HOST_ID' with $TEAMD_URL ..."

if command -v python3 >/dev/null 2>&1; then
  ENROLL_PAYLOAD="$(python3 - "$ENROLL_CODE" "$HOST_ID" "$DISPLAY_NAME" "$TS_IP" "$PEER_ID" <<'PY'
import json, sys
print(json.dumps({{
    "code": sys.argv[1],
    "host_id": sys.argv[2],
    "display_name": sys.argv[3],
    "tailscale_ip": sys.argv[4],
    "peer_id": sys.argv[5],
    "role": "reporter",
}}))
PY
)"
else
  ENROLL_PAYLOAD="{{\"code\":\"$ENROLL_CODE\",\"host_id\":\"$HOST_ID\",\"display_name\":\"$DISPLAY_NAME\",\"tailscale_ip\":\"$TS_IP\",\"peer_id\":\"$PEER_ID\",\"role\":\"reporter\"}}"
fi

ENROLL_RESP="$(curl -fsSL -X POST "$TEAMD_URL/api/devices/enroll" \
  -H "Content-Type: application/json" \
  -d "$ENROLL_PAYLOAD")"

if command -v python3 >/dev/null 2>&1; then
  DEVICE_TOKEN="$(printf '%s' "$ENROLL_RESP" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("token",""))')"
elif command -v jq >/dev/null 2>&1; then
  DEVICE_TOKEN="$(printf '%s' "$ENROLL_RESP" | jq -r '.token // empty')"
else
  DEVICE_TOKEN="$(printf '%s' "$ENROLL_RESP" | sed -nE 's/.*"token"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/p')"
fi

if [ -z "$DEVICE_TOKEN" ]; then
  echo "[peers-team] ERROR: enrollment did not return a device token." >&2
  exit 1
fi

CONF_DIR="$HOME/.config/peers-team"
mkdir -p "$CONF_DIR"
chmod 700 "$CONF_DIR"

ENV_FILE="$CONF_DIR/reporter.env"
(
  umask 077
  cat > "$ENV_FILE" <<EOF
TEAMD_URL='$TEAMD_URL'
HOST_ID='$HOST_ID'
PEER_ID='$PEER_ID'
DEVICE_TOKEN='$DEVICE_TOKEN'
DGATE_DB='$DGATE_DB'
EOF
)
chmod 600 "$ENV_FILE"
unset DEVICE_TOKEN ENROLL_RESP

RUN_SCRIPT="$CONF_DIR/run-reporter.sh"
cat > "$RUN_SCRIPT" <<EOF
#!/usr/bin/env bash
set -euo pipefail
set -a
. "$ENV_FILE"
set +a
ARGS=(--teamd-url "\$TEAMD_URL" --token "\$DEVICE_TOKEN" --peer-id "\$PEER_ID")
if [ -n "\${{DGATE_DB:-}}" ] && [ -f "\$DGATE_DB" ]; then
  ARGS+=(--dgate-db "\$DGATE_DB")
fi
exec "$BIN_PATH" "\${{ARGS[@]}}"
EOF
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
cat > "$UNINSTALL_SCRIPT" <<EOF
#!/usr/bin/env bash
set -euo pipefail
PLIST_PATH="\$HOME/Library/LaunchAgents/si.insightflo.peers-team-reporter.plist"
CONF_DIR="\$HOME/.config/peers-team"
launchctl bootout "gui/\$(id -u)/si.insightflo.peers-team-reporter" >/dev/null 2>&1 || launchctl unload "\$PLIST_PATH" >/dev/null 2>&1 || true
rm -f "\$PLIST_PATH" "\$CONF_DIR/reporter.env" "\$CONF_DIR/run-reporter.sh" "\$CONF_DIR/uninstall.sh"
curl -fsSL -X DELETE "$TEAMD_URL/api/devices/$HOST_ID?purge=1" >/dev/null 2>&1 || true
echo "[peers-team] Uninstalled reporter for $HOST_ID."
EOF
chmod 700 "$UNINSTALL_SCRIPT"

launchctl bootout "gui/$(id -u)/si.insightflo.peers-team-reporter" >/dev/null 2>&1 || launchctl unload "$PLIST_PATH" >/dev/null 2>&1 || true
launchctl bootstrap "gui/$(id -u)" "$PLIST_PATH" >/dev/null 2>&1 || launchctl load -w "$PLIST_PATH"

{UNIX_CHECK_CONNECTION}
echo "[peers-team] Installed and started peers-reporter for host_id='$HOST_ID'."
echo "[peers-team] Uninstall anytime via: $UNINSTALL_SCRIPT"
"#
    )
}

fn render_linux_installer(code: &str, teamd_url: &str, default_display_name: &str) -> String {
    let q_url = sh_single_quote(teamd_url.trim_end_matches('/'));
    let q_code = sh_single_quote(code);
    let q_name = sh_single_quote(default_display_name);
    let find_reporter = unix_find_reporter();

    format!(
        r#"#!/usr/bin/env bash
set -euo pipefail

TEAMD_URL={q_url}
ENROLL_CODE={q_code}
DEFAULT_DISPLAY_NAME={q_name}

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

{find_reporter}
echo "[peers-team] Enrolling device '$HOST_ID' with $TEAMD_URL ..."

if command -v python3 >/dev/null 2>&1; then
  ENROLL_PAYLOAD="$(python3 - "$ENROLL_CODE" "$HOST_ID" "$DISPLAY_NAME" "$TS_IP" "$PEER_ID" <<'PY'
import json, sys
print(json.dumps({{
    "code": sys.argv[1],
    "host_id": sys.argv[2],
    "display_name": sys.argv[3],
    "tailscale_ip": sys.argv[4],
    "peer_id": sys.argv[5],
    "role": "reporter",
}}))
PY
)"
else
  ENROLL_PAYLOAD="{{\"code\":\"$ENROLL_CODE\",\"host_id\":\"$HOST_ID\",\"display_name\":\"$DISPLAY_NAME\",\"tailscale_ip\":\"$TS_IP\",\"peer_id\":\"$PEER_ID\",\"role\":\"reporter\"}}"
fi

ENROLL_RESP="$(curl -fsSL -X POST "$TEAMD_URL/api/devices/enroll" \
  -H "Content-Type: application/json" \
  -d "$ENROLL_PAYLOAD")"

if command -v python3 >/dev/null 2>&1; then
  DEVICE_TOKEN="$(printf '%s' "$ENROLL_RESP" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("token",""))')"
elif command -v jq >/dev/null 2>&1; then
  DEVICE_TOKEN="$(printf '%s' "$ENROLL_RESP" | jq -r '.token // empty')"
else
  DEVICE_TOKEN="$(printf '%s' "$ENROLL_RESP" | sed -nE 's/.*"token"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/p')"
fi

if [ -z "$DEVICE_TOKEN" ]; then
  echo "[peers-team] ERROR: enrollment did not return a device token." >&2
  exit 1
fi

CONF_DIR="$HOME/.config/peers-team"
mkdir -p "$CONF_DIR"
chmod 700 "$CONF_DIR"

ENV_FILE="$CONF_DIR/reporter.env"
(
  umask 077
  cat > "$ENV_FILE" <<EOF
TEAMD_URL='$TEAMD_URL'
HOST_ID='$HOST_ID'
PEER_ID='$PEER_ID'
DEVICE_TOKEN='$DEVICE_TOKEN'
DGATE_DB='$DGATE_DB'
EOF
)
chmod 600 "$ENV_FILE"
unset DEVICE_TOKEN ENROLL_RESP

RUN_SCRIPT="$CONF_DIR/run-reporter.sh"
cat > "$RUN_SCRIPT" <<EOF
#!/usr/bin/env bash
set -euo pipefail
set -a
. "$ENV_FILE"
set +a
ARGS=(--teamd-url "\$TEAMD_URL" --token "\$DEVICE_TOKEN" --peer-id "\$PEER_ID")
if [ -n "\${{DGATE_DB:-}}" ] && [ -f "\$DGATE_DB" ]; then
  ARGS+=(--dgate-db "\$DGATE_DB")
fi
exec "$BIN_PATH" "\${{ARGS[@]}}"
EOF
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
cat > "$UNINSTALL_SCRIPT" <<EOF
#!/usr/bin/env bash
set -euo pipefail
UNIT_PATH="\$HOME/.config/systemd/user/peers-team-reporter.service"
CONF_DIR="\$HOME/.config/peers-team"
systemctl --user disable --now peers-team-reporter.service >/dev/null 2>&1 || true
rm -f "\$UNIT_PATH" "\$CONF_DIR/reporter.env" "\$CONF_DIR/run-reporter.sh" "\$CONF_DIR/uninstall.sh"
systemctl --user daemon-reload >/dev/null 2>&1 || true
curl -fsSL -X DELETE "$TEAMD_URL/api/devices/$HOST_ID?purge=1" >/dev/null 2>&1 || true
echo "[peers-team] Uninstalled reporter for $HOST_ID."
EOF
chmod 700 "$UNINSTALL_SCRIPT"

systemctl --user daemon-reload
systemctl --user enable peers-team-reporter.service
systemctl --user restart peers-team-reporter.service

{UNIX_CHECK_CONNECTION}
echo "[peers-team] Installed and started peers-reporter for host_id='$HOST_ID'."
if [ "$(loginctl show-user "$(id -un)" -p Linger --value 2>/dev/null || true)" = "no" ]; then
  echo "[peers-team] It stops when you log out. To keep it running: sudo loginctl enable-linger $(id -un)"
fi
echo "[peers-team] Uninstall anytime via: $UNINSTALL_SCRIPT"
"#
    )
}

fn render_windows_installer(code: &str, teamd_url: &str, default_display_name: &str) -> String {
    let q_url = ps_single_quote(teamd_url.trim_end_matches('/'));
    let q_code = ps_single_quote(code);
    let q_name = ps_single_quote(default_display_name);

    format!(
        r#"$ErrorActionPreference = 'Stop'

$TeamdUrl = {q_url}
$EnrollCode = {q_code}
$DefaultDisplayName = {q_name}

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

Write-Host "[peers-team] Enrolling device '$HostId' with $TeamdUrl ..."

$EnrollBody = @{{
  code = $EnrollCode
  host_id = $HostId
  display_name = $DisplayName
  tailscale_ip = $TsIp
  peer_id = $PeerId
  role = 'reporter'
}} | ConvertTo-Json -Compress

$EnrollResp = Invoke-RestMethod -Method Post -Uri "$TeamdUrl/api/devices/enroll" -ContentType 'application/json' -Body $EnrollBody
$DeviceToken = [string]$EnrollResp.token
if ([string]::IsNullOrWhiteSpace($DeviceToken)) {{
  throw '[peers-team] Enrollment did not return a device token.'
}}

$BaseDir = Join-Path $env:USERPROFILE '.peers-team'
New-Item -ItemType Directory -Force -Path $BaseDir | Out-Null

$EnvFile = Join-Path $BaseDir 'reporter.env'
$EnvLines = @(
  "TEAMD_URL=$TeamdUrl"
  "HOST_ID=$HostId"
  "PEER_ID=$PeerId"
  "DEVICE_TOKEN=$DeviceToken"
)
Set-Content -Path $EnvFile -Value $EnvLines -Encoding UTF8
& icacls $EnvFile /inheritance:r /grant:r "$($env:USERNAME):(R,W)" | Out-Null

$RunCmd = Join-Path $BaseDir 'run-reporter-windows.cmd'
$RunCmdBody = @"
@echo off
for /f "usebackq tokens=1,* delims==" %%A in ("$EnvFile") do set "%%A=%%B"
"$BinPath" --teamd-url "%TEAMD_URL%" --token "%DEVICE_TOKEN%" --peer-id "%PEER_ID%"
"@
Set-Content -Path $RunCmd -Value $RunCmdBody -Encoding ASCII

$UninstallPs1 = Join-Path $BaseDir 'uninstall-windows.ps1'
$UninstallBody = @"
`$ErrorActionPreference = 'SilentlyContinue'
& schtasks /end /tn PeersTeamReporter | Out-Null
& schtasks /delete /f /tn PeersTeamReporter | Out-Null
Remove-Item -Force -Path '$EnvFile', '$RunCmd', '$UninstallPs1'
try {{
  Invoke-RestMethod -Method Delete -Uri '$TeamdUrl/api/devices/$HostId?purge=1' | Out-Null
}} catch {{}}
Write-Host '[peers-team] Uninstalled reporter for $HostId.'
"@
Set-Content -Path $UninstallPs1 -Value $UninstallBody -Encoding UTF8

& schtasks /create /f /tn PeersTeamReporter /tr "`"$RunCmd`"" /sc onlogon | Out-Null
& schtasks /run /tn PeersTeamReporter | Out-Null

try {{
  $HbBody = @{{ peer_id = $PeerId; phase = 'online' }} | ConvertTo-Json -Compress
  $Headers = @{{ Authorization = "Bearer $DeviceToken" }}
  Invoke-RestMethod -Method Post -Uri "$TeamdUrl/heartbeat" -Headers $Headers -ContentType 'application/json' -Body $HbBody | Out-Null
}} catch {{}}

$DeviceToken = $null
Write-Host "[peers-team] Installed and started PeersTeamReporter for host_id='$HostId'."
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
rm -f "$PLIST_PATH" "$CONF_DIR/reporter.env" "$CONF_DIR/run-reporter.sh" "$CONF_DIR/uninstall.sh"

if [ -n "$TEAMD_URL" ] && [ -n "$HOST_ID" ]; then
  curl -fsSL -X DELETE "$TEAMD_URL/api/devices/$HOST_ID?purge=1" >/dev/null 2>&1 || true
fi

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
rm -f "$UNIT_PATH" "$CONF_DIR/reporter.env" "$CONF_DIR/run-reporter.sh" "$CONF_DIR/uninstall.sh"
systemctl --user daemon-reload >/dev/null 2>&1 || true

if [ -n "$TEAMD_URL" ] && [ -n "$HOST_ID" ]; then
  curl -fsSL -X DELETE "$TEAMD_URL/api/devices/$HOST_ID?purge=1" >/dev/null 2>&1 || true
fi

echo "[peers-team] Uninstalled Linux reporter for '$HOST_ID'."
"#
    )
}

fn render_windows_uninstaller(host_id: &str, teamd_url: &str) -> String {
    let q_host = ps_single_quote(host_id);
    let q_url = ps_single_quote(teamd_url.trim_end_matches('/'));
    format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'

$HostId = {q_host}
$TeamdUrl = {q_url}
$BaseDir = Join-Path $env:USERPROFILE '.peers-team'
$EnvFile = Join-Path $BaseDir 'reporter.env'
$RunCmd = Join-Path $BaseDir 'run-reporter-windows.cmd'
$UninstallPs1 = Join-Path $BaseDir 'uninstall-windows.ps1'

if ([string]::IsNullOrWhiteSpace($HostId)) {{
  $HostId = ($env:COMPUTERNAME.ToLower() -replace '[^a-z0-9._-]+', '-').Trim('-')
}}

& schtasks /end /tn PeersTeamReporter | Out-Null
& schtasks /delete /f /tn PeersTeamReporter | Out-Null
Remove-Item -Force -Path $EnvFile, $RunCmd, $UninstallPs1

if (-not [string]::IsNullOrWhiteSpace($TeamdUrl) -and -not [string]::IsNullOrWhiteSpace($HostId)) {{
  try {{
    Invoke-RestMethod -Method Delete -Uri "$TeamdUrl/api/devices/$HostId?purge=1" | Out-Null
  }} catch {{}}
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
            for tool in
                ["bash", "sh", "sed", "tr", "hostname", "head", "cat", "chmod", "mkdir", "id"]
            {
                let path = Command::new("sh").args(["-c", &format!("command -v {tool}")]).output();
                let path = String::from_utf8(path.unwrap().stdout).unwrap();
                if Path::new(path.trim()).is_absolute() {
                    std::os::unix::fs::symlink(path.trim(), machine.root.join("bin").join(tool))
                        .unwrap();
                }
            }
            // Answers enrollment, and logs every address that is asked for.
            machine.add_program(
                "curl",
                r#"echo "$*" >> "$HOME/curl.log"
                case "$*" in
                  */api/devices/enroll*) echo '{"token":"dev-token"}' ;;
                  */heartbeat*) printf 200 ;;
                  *) exit 22 ;;
                esac"#,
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
            // The script adds /usr/local/bin itself; keep a developer's own tools out.
            let script = script.replace("/usr/local/bin:", "");
            let file = self.root.join("install.sh");
            fs::write(&file, script).unwrap();
            Command::new(self.root.join("bin/bash"))
                .arg(&file)
                .env_clear()
                .env("HOME", self.root.join("home"))
                .env("PATH", self.root.join("bin"))
                .output()
                .unwrap()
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
        let env_file = ready.root.join("home/.config/peers-team/reporter.env");
        assert!(fs::read_to_string(&env_file).unwrap().contains("DEVICE_TOKEN='dev-token'"));
        assert_eq!(fs::metadata(&env_file).unwrap().permissions().mode() & 0o777, 0o600);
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
}
