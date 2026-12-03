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

fn render_macos_installer(code: &str, teamd_url: &str, default_display_name: &str) -> String {
    let q_url = sh_single_quote(teamd_url.trim_end_matches('/'));
    let q_code = sh_single_quote(code);
    let q_name = sh_single_quote(default_display_name);

    format!(
        r#"#!/usr/bin/env bash
set -euo pipefail

TEAMD_URL={q_url}
ENROLL_CODE={q_code}
DEFAULT_DISPLAY_NAME={q_name}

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

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
BIN_PATH=""
for candidate in \
  "$HOME/Projects/skills/peers_team/target/release/peers-reporter" \
  "$HOME/peers_team/target/release/peers-reporter" \
  "$(command -v peers-reporter 2>/dev/null || true)"; do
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
    echo "[peers-team] ERROR: peers-reporter binary not found and cargo/git unavailable." >&2
    exit 1
  fi
fi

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

(
  set -a
  . "$ENV_FILE"
  set +a
  curl -fsSL -X POST "$TEAMD_URL/heartbeat" \
    -H "Authorization: Bearer $DEVICE_TOKEN" \
    -H "Content-Type: application/json" \
    -d "{{\"task_id\":\"onboarding-check\",\"peer_id\":\"$PEER_ID\",\"phase\":\"online\"}}" >/dev/null 2>&1 || true
)

echo "[peers-team] Installed and started peers-reporter for host_id='$HOST_ID'."
echo "[peers-team] Uninstall anytime via: $UNINSTALL_SCRIPT"
"#
    )
}

fn render_linux_installer(code: &str, teamd_url: &str, default_display_name: &str) -> String {
    let q_url = sh_single_quote(teamd_url.trim_end_matches('/'));
    let q_code = sh_single_quote(code);
    let q_name = sh_single_quote(default_display_name);

    format!(
        r#"#!/usr/bin/env bash
set -euo pipefail

TEAMD_URL={q_url}
ENROLL_CODE={q_code}
DEFAULT_DISPLAY_NAME={q_name}

export PATH="$HOME/.cargo/bin:/usr/local/bin:$PATH"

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

BIN_PATH=""
for candidate in \
  "$HOME/peers_team/target/release/peers-reporter" \
  "$HOME/Projects/skills/peers_team/target/release/peers-reporter" \
  "$(command -v peers-reporter 2>/dev/null || true)"; do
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
    echo "[peers-team] ERROR: peers-reporter binary not found and cargo/git unavailable." >&2
    exit 1
  fi
fi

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
systemctl --user enable --now peers-team-reporter.service

(
  set -a
  . "$ENV_FILE"
  set +a
  curl -fsSL -X POST "$TEAMD_URL/heartbeat" \
    -H "Authorization: Bearer $DEVICE_TOKEN" \
    -H "Content-Type: application/json" \
    -d "{{\"task_id\":\"onboarding-check\",\"peer_id\":\"$PEER_ID\",\"phase\":\"online\"}}" >/dev/null 2>&1 || true
)

echo "[peers-team] Installed and started peers-reporter for host_id='$HOST_ID'."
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
    throw '[peers-team] peers-reporter.exe not found and git/cargo unavailable.'
  }}
}}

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
  $HbBody = @{{ task_id = 'onboarding-check'; peer_id = $PeerId; phase = 'online' }} | ConvertTo-Json -Compress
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
