#!/usr/bin/env bash
# peers-doctor.sh — Read-only, zero-DB-mutation diagnostic CLI for peers-team.
#
# Checks binaries/tools, teamd /health, Blind E2EE relay /healthz, auth & file
# permission hygiene, ports & OS services, reporter outbox backlog, optional
# live read-only MCP initialize handshake, GitHub CLI auth, and .peers-team/areas.json.
#
# Exit codes:
#   0 = all checks passed (zero failures, zero warnings)
#   1 = warnings or actionable setup tips detected
#   2 = critical prerequisite missing (or invalid CLI arguments)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

TEAMD_URL="${TEAMD_URL:-http://127.0.0.1:8787}"
RELAY_URL="${PEERS_RELAY_URL:-${TEAMD_RELAY_URL:-}}"
MCP_TOKEN_ENV=""
JSON_MODE=0
VERBOSE=0

usage() {
  cat <<'EOF'
Usage:
  scripts/peers-doctor.sh [OPTIONS]

Read-only, zero-DB-mutation health & onboarding diagnostic for peers-team.

Options:
  --json                    Emit machine-readable JSON report (redacted)
  --url <TEAMD_URL>         teamd base URL (default: $TEAMD_URL or http://127.0.0.1:8787)
  --relay-url <RELAY_URL>   Blind E2EE peers-relay URL (ws://, wss://, http://, https://)
  --mcp-token-env <VAR>     Env var name holding a Bearer token for read-only POST /mcp initialize
  --verbose, -v             Include extra per-check details in human-readable output
  -h, --help                Show this help message and exit 0

Exit codes:
  0  All checks passed
  1  Warnings or actionable tips present (no critical prerequisites missing)
  2  Critical prerequisite missing (e.g. curl or python3) or invalid arguments

Examples:
  bash scripts/peers-doctor.sh
  bash scripts/peers-doctor.sh --json
  bash scripts/peers-doctor.sh --url https://team.example.com --relay-url wss://relay.example.com
  PEERS_MCP_TOKEN="..." bash scripts/peers-doctor.sh --mcp-token-env PEERS_MCP_TOKEN --verbose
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
      --json)
        JSON_MODE=1
        ;;
      --verbose|-v)
        VERBOSE=1
        ;;
      --url)
        if [[ -z "$val" ]]; then
          [[ $# -ge 2 ]] || { echo "[peers-doctor] ERROR: Missing value for --url" >&2; exit 2; }
          val="$2"
          shift
        fi
        TEAMD_URL="$val"
        ;;
      --relay-url)
        if [[ -z "$val" ]]; then
          [[ $# -ge 2 ]] || { echo "[peers-doctor] ERROR: Missing value for --relay-url" >&2; exit 2; }
          val="$2"
          shift
        fi
        RELAY_URL="$val"
        ;;
      --mcp-token-env)
        if [[ -z "$val" ]]; then
          [[ $# -ge 2 ]] || { echo "[peers-doctor] ERROR: Missing value for --mcp-token-env" >&2; exit 2; }
          val="$2"
          shift
        fi
        MCP_TOKEN_ENV="$val"
        ;;
      *)
        echo "[peers-doctor] ERROR: Unknown argument: $1 (run with --help)" >&2
        exit 2
        ;;
    esac
    shift
  done
}

parse_args "$@"

# Normalize trailing slash on TEAMD_URL
TEAMD_URL="${TEAMD_URL%/}"

# Fast fallback if python3 is unavailable (critical prerequisite -> exit 2).
if ! command -v python3 >/dev/null 2>&1; then
  if [[ "$JSON_MODE" -eq 1 ]]; then
    printf '{"ok":false,"exit_code":2,"summary":{"total":1,"pass":0,"warn":0,"fail":1,"skip":0},"checks":[{"id":"prereq.python3","category":"binaries","status":"fail","message":"python3 is missing from PATH","hint":"Install Python 3 (macOS: brew install python3; Debian/Ubuntu: sudo apt install python3)","details":{}}]}\n'
  else
    printf '[FAIL] prereq.python3 — python3 is missing from PATH\n'
    printf '       Hint: Install Python 3 (macOS: brew install python3; Debian/Ubuntu: sudo apt install python3)\n'
  fi
  exit 2
fi

# Run all read-only diagnostics in Python for deterministic JSON, strict secret/PII
# redaction, accurate latency measurement, and zero temporary files.
exec python3 - "$REPO_ROOT" "$TEAMD_URL" "$RELAY_URL" "$MCP_TOKEN_ENV" "$JSON_MODE" "$VERBOSE" <<'PY'
import json
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

repo_root, teamd_url, relay_url_arg, mcp_token_env, json_mode_s, verbose_s = sys.argv[1:7]
json_mode = json_mode_s == "1"
verbose = verbose_s == "1"
home_dir = os.path.expanduser("~")
os_name = platform.system()

# ---------------------------------------------------------------------------
# Strict PII & secret redactor
# ---------------------------------------------------------------------------
SECRET_PATTERNS = [
    (re.compile(r"(Bearer\s+)[A-Za-z0-9._~+/=-]{6,}", re.I), r"\1[REDACTED]"),
    (re.compile(r"\b(pt_[A-Za-z0-9_-]{8,}|ghp_[A-Za-z0-9]{10,}|gho_[A-Za-z0-9]{10,}|github_pat_[A-Za-z0-9_]{10,})\b"), "[REDACTED]"),
    (re.compile(r"pbkdf2\$[^\s\"']+"), "[REDACTED_HASH]"),
    (re.compile(r"((?:PASSWORD|SECRET|TOKEN|HASH|KEY)\s*=\s*)([^\s\"']+)", re.I), r"\1[REDACTED]"),
]


def redact_text(value):
    if not isinstance(value, str):
        return value
    s = value
    if home_dir and home_dir != "/":
        s = s.replace(home_dir, "~")
    s = re.sub(r"/Users/[^/\s\"']+", "~", s)
    s = re.sub(r"/home/[^/\s\"']+", "~", s)
    for pat, repl in SECRET_PATTERNS:
        s = pat.sub(repl, s)
    return s


def redact_obj(obj):
    if isinstance(obj, str):
        return redact_text(obj)
    if isinstance(obj, list):
        return [redact_obj(x) for x in obj]
    if isinstance(obj, dict):
        return {k: redact_obj(v) for k, v in obj.items()}
    return obj


checks = []


def add_check(cid, category, status, message, hint="", details=None):
    checks.append({
        "id": cid,
        "category": category,
        "status": status,  # pass | warn | fail | skip
        "message": redact_text(message),
        "hint": redact_text(hint) if hint else "",
        "details": redact_obj(details or {}),
    })


def run_cmd(cmd, timeout=3.0):
    try:
        proc = subprocess.run(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            timeout=timeout,
            check=False,
        )
        return proc.returncode, proc.stdout.strip(), proc.stderr.strip()
    except FileNotFoundError:
        return 127, "", "not found"
    except subprocess.TimeoutExpired:
        return 124, "", "timeout"
    except Exception as exc:
        return 1, "", str(exc)


def http_request(url, method="GET", headers=None, body=None, timeout=3.5):
    t0 = time.monotonic()
    req_headers = {"User-Agent": "peers-doctor/0.2.10"}
    if headers:
        req_headers.update(headers)
    req = urllib.request.Request(url, data=body, headers=req_headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read(65536).decode("utf-8", errors="replace")
            ms = int((time.monotonic() - t0) * 1000)
            return resp.status, dict(resp.headers.items()), raw, ms, None
    except urllib.error.HTTPError as err:
        raw = ""
        try:
            raw = err.read(65536).decode("utf-8", errors="replace")
        except Exception:
            pass
        ms = int((time.monotonic() - t0) * 1000)
        return err.code, dict(err.headers.items()) if err.headers else {}, raw, ms, None
    except Exception as exc:
        ms = int((time.monotonic() - t0) * 1000)
        return 0, {}, "", ms, str(exc)


def find_binary(name):
    # 1. Check PATH
    found = shutil.which(name)
    if found and os.access(found, os.X_OK):
        return found, "PATH"
    # 2. Check ./target/release/<name> (repo or cwd)
    for base in (os.getcwd(), repo_root):
        cand = os.path.join(base, "target", "release", name)
        if os.path.isfile(cand) and os.access(cand, os.X_OK):
            return cand, "target/release"
        if name == "pt":
            pt_cand = os.path.join(base, "scripts", "pt")
            if os.path.isfile(pt_cand) and os.access(pt_cand, os.X_OK):
                return pt_cand, "scripts/pt"
    return None, None


# ---------------------------------------------------------------------------
# 1. Binary & tool version check
# ---------------------------------------------------------------------------
TOOLS_SPEC = [
    ("curl", "critical", ["--version"], "Install curl (macOS: included; Debian/Ubuntu: sudo apt install curl)"),
    ("python3", "critical", ["--version"], "Install Python 3 (macOS: brew install python3; Linux: sudo apt install python3)"),
    ("teamd", "core", ["--help"], "Install binaries: bash scripts/install.sh  (or cargo build --release -p teamd)"),
    ("peers-reporter", "core", ["--help"], "Install binaries: bash scripts/install.sh  (or cargo build --release -p peers-reporter)"),
    ("peers-relay", "core", ["--version"], "Install binaries: bash scripts/install.sh  (or cargo build --release -p peers-relay)"),
    ("pt", "core", ["--help"], "Add scripts/pt to PATH or run ./scripts/pt directly"),
    ("cloudflared", "optional", ["--version"], "Optional for Zero-Trust tunnel: brew install cloudflared"),
    ("docker", "optional", ["--version"], "Optional for Compose deploy: install Docker Desktop or docker-ce"),
    ("gh", "optional", ["--version"], "Optional for GitHub sync: brew install gh && gh auth login"),
]

detected_tools = {}
missing_critical = []
missing_core = []
missing_optional = []

for tool, tier, flag, fix_hint in TOOLS_SPEC:
    path, source = find_binary(tool)
    if not path:
        detected_tools[tool] = {"present": False, "tier": tier, "hint": fix_hint}
        if tier == "critical":
            missing_critical.append((tool, fix_hint))
        elif tier == "core":
            missing_core.append((tool, fix_hint))
        else:
            missing_optional.append((tool, fix_hint))
        continue

    ver = "installed"
    rc, out, err = run_cmd([path] + flag, timeout=2.5)
    first_line = (out or err).splitlines()[0].strip() if (out or err) else ""
    if flag == ["--version"] and rc == 0 and first_line:
        ver = first_line[:96].strip()
    elif flag == ["--help"] and rc == 0:
        ver = "executable (version via /health)"
    detected_tools[tool] = {
        "present": True,
        "tier": tier,
        "source": source,
        "path": redact_text(path),
        "version": ver,
    }

present_count = sum(1 for v in detected_tools.values() if v.get("present"))
if missing_critical:
    add_check(
        "binaries.prerequisites",
        "binaries",
        "fail",
        f"Missing critical prerequisite(s): {', '.join(t for t, _ in missing_critical)}",
        "; ".join(f"{t}: {h}" for t, h in missing_critical),
        {"tools": detected_tools},
    )
elif missing_core:
    add_check(
        "binaries.tools",
        "binaries",
        "warn",
        f"Detected {present_count}/{len(TOOLS_SPEC)} tools; missing peers-team binary(ies): {', '.join(t for t, _ in missing_core)}",
        "Run `bash scripts/install.sh` (prebuilt release) or `cargo build --release` (from source)",
        {"tools": detected_tools},
    )
elif missing_optional:
    add_check(
        "binaries.tools",
        "binaries",
        "pass",
        f"All critical & peers-team binaries ready ({present_count}/{len(TOOLS_SPEC)} tools; optional absent: {', '.join(t for t, _ in missing_optional)})",
        "",
        {"tools": detected_tools},
    )
else:
    add_check(
        "binaries.tools",
        "binaries",
        "pass",
        f"All {len(TOOLS_SPEC)} binaries & tools detected",
        "",
        {"tools": detected_tools},
    )

# ---------------------------------------------------------------------------
# 2. Local/remote teamd /health probe
# ---------------------------------------------------------------------------
teamd_online = False
discovered_relay_url = relay_url_arg.strip()
health_url = f"{teamd_url}/health"
status_code, _, body, latency_ms, net_err = http_request(health_url, timeout=3.5)

if net_err or status_code == 0:
    add_check(
        "teamd.health",
        "health",
        "warn",
        f"teamd unreachable at {health_url} ({latency_ms}ms)",
        "Start locally with `bash scripts/run-teamd.sh` or `docker compose -f deploy/docker-compose.quickstart.yml up -d`",
        {"url": health_url, "reachable": False, "latency_ms": latency_ms, "error": net_err or "connection failed"},
    )
elif status_code != 200:
    add_check(
        "teamd.health",
        "health",
        "warn",
        f"teamd /health returned HTTP {status_code} ({latency_ms}ms)",
        "Verify --url points to teamd (default http://127.0.0.1:8787) and check service logs",
        {"url": health_url, "http_status": status_code, "latency_ms": latency_ms},
    )
else:
    try:
        hdata = json.loads(body)
    except Exception:
        hdata = {}
    if isinstance(hdata, dict) and hdata.get("ok") is True:
        teamd_online = True
        engine = hdata.get("engine", "unknown")
        version = hdata.get("version", "unknown")
        relay_obj = hdata.get("relay") if isinstance(hdata.get("relay"), dict) else None
        relay_enabled = relay_obj is not None
        relay_connected = bool(relay_obj.get("connected")) if relay_obj else False
        host_id = relay_obj.get("host_id") if relay_obj else None
        summary_msg = f"teamd healthy ({engine} v{version}, {latency_ms}ms"
        if relay_enabled:
            summary_msg += f", relay={'connected' if relay_connected else 'disconnected'}"
            if host_id:
                summary_msg += f", host_id={host_id}"
        else:
            summary_msg += ", relay=disabled"
        summary_msg += ")"
        add_check(
            "teamd.health",
            "health",
            "pass",
            summary_msg,
            "" if (not relay_enabled or relay_connected) else "Relay uplink configured but disconnected; verify --relay-url and peers-relay /healthz",
            {
                "url": health_url,
                "ok": True,
                "engine": engine,
                "version": version,
                "relay_enabled": relay_enabled,
                "relay_connected": relay_connected,
                "host_id": host_id,
                "latency_ms": latency_ms,
            },
        )
    else:
        add_check(
            "teamd.health",
            "health",
            "warn",
            f"Endpoint {health_url} returned HTTP 200 but unexpected JSON payload ({latency_ms}ms)",
            "Check whether another service is listening on this port",
            {"url": health_url, "http_status": status_code, "latency_ms": latency_ms},
        )

# ---------------------------------------------------------------------------
# 3. Blind E2EE Relay /healthz reachability check
# ---------------------------------------------------------------------------
def read_env_key_only(filepath, target_keys):
    """Read ONLY allowlisted non-secret config keys (URL/mode) from an env file."""
    found = {}
    if not os.path.isfile(filepath) or not os.access(filepath, os.R_OK):
        return found
    try:
        with open(filepath, "r", encoding="utf-8", errors="ignore") as fh:
            for line in fh:
                s = line.strip()
                if not s or s.startswith("#") or "=" not in s:
                    continue
                k, v = s.split("=", 1)
                k = k.strip()
                if k in target_keys:
                    v = v.strip().strip('"').strip("'")
                    if v:
                        found[k] = v
    except Exception:
        pass
    return found


config_dir = os.path.join(home_dir, ".config", "peers-team")
if not discovered_relay_url:
    env_vals = read_env_key_only(os.path.join(config_dir, "teamd.env"), {"TEAMD_RELAY_URL"})
    if not env_vals:
        env_vals = read_env_key_only("/etc/peers-team/relay.env", {"PEERS_RELAY_PUBLIC_ORIGIN"})
    discovered_relay_url = env_vals.get("TEAMD_RELAY_URL") or env_vals.get("PEERS_RELAY_PUBLIC_ORIGIN") or ""

if not discovered_relay_url:
    add_check(
        "relay.healthz",
        "relay",
        "skip",
        "No Blind E2EE relay URL configured or supplied",
        "Pass --relay-url wss://relay.example.com (or set PEERS_RELAY_URL) to probe /healthz",
        {"configured": False},
    )
else:
    parsed = urllib.parse.urlparse(discovered_relay_url)
    scheme = parsed.scheme.lower()
    if scheme == "wss":
        http_scheme = "https"
    elif scheme == "ws":
        http_scheme = "http"
    elif scheme in ("http", "https"):
        http_scheme = scheme
    else:
        http_scheme = ""

    if not http_scheme or not parsed.netloc:
        add_check(
            "relay.healthz",
            "relay",
            "warn",
            f"Invalid relay URL syntax: {discovered_relay_url}",
            "Use ws://host:7788 or wss://relay.example.com",
            {"relay_url": discovered_relay_url},
        )
    else:
        healthz_url = f"{http_scheme}://{parsed.netloc}/healthz"
        r_code, _, r_body, r_ms, r_err = http_request(healthz_url, timeout=3.5)
        if r_err or r_code != 200:
            add_check(
                "relay.healthz",
                "relay",
                "warn",
                f"Relay /healthz unreachable at {healthz_url} (HTTP {r_code}, {r_ms}ms)",
                "Start relay (`bash scripts/run-relay.sh`) or check reverse proxy / Cloudflare Tunnel",
                {"url": healthz_url, "http_status": r_code, "latency_ms": r_ms, "error": r_err or ""},
            )
        else:
            try:
                rdata = json.loads(r_body)
            except Exception:
                rdata = {}
            contract = rdata.get("contract", "unknown") if isinstance(rdata, dict) else "unknown"
            rver = rdata.get("version", "unknown") if isinstance(rdata, dict) else "unknown"
            rname = rdata.get("relay", "unknown") if isinstance(rdata, dict) else "unknown"
            if isinstance(rdata, dict) and rdata.get("ok") is True and rname == "peers-relay":
                add_check(
                    "relay.healthz",
                    "relay",
                    "pass",
                    f"peers-relay healthy at {healthz_url} (v{rver}, contract={contract}, {r_ms}ms)",
                    "",
                    {"url": healthz_url, "version": rver, "contract": contract, "relay": rname, "latency_ms": r_ms},
                )
            else:
                add_check(
                    "relay.healthz",
                    "relay",
                    "warn",
                    f"Endpoint {healthz_url} returned HTTP 200 but did not identify as peers-relay ({r_ms}ms)",
                    "Verify proxy routes /healthz to peers-relay (default port 7788)",
                    {"url": healthz_url, "http_status": r_code, "latency_ms": r_ms},
                )

# ---------------------------------------------------------------------------
# 4. Auth mode & credential hygiene audit (NEVER prints secret values!)
# ---------------------------------------------------------------------------
perm_issues = []
inspected_files = []
detected_auth_mode = None

CREDENTIAL_FILE_RE = re.compile(r"(\.env$|\.json$|\.key$|\.pem$|cred|token|secret)", re.I)

if os.path.isdir(config_dir):
    try:
        for entry in sorted(os.listdir(config_dir)):
            fp = os.path.join(config_dir, entry)
            if not os.path.isfile(fp):
                continue
            if not CREDENTIAL_FILE_RE.search(entry):
                continue
            st = os.stat(fp)
            mode_oct = stat.S_IMODE(st.st_mode)
            mode_str = f"{mode_oct:04o}"
            ok_perm = mode_oct in (0o600, 0o640, 0o400)
            inspected_files.append({"file": redact_text(fp), "mode": mode_str, "secure": ok_perm})
            if not ok_perm:
                perm_issues.append((fp, mode_str))
            if entry == "teamd.env":
                mode_map = read_env_key_only(fp, {"TEAMD_AUTH_MODE"})
                if mode_map.get("TEAMD_AUTH_MODE"):
                    detected_auth_mode = mode_map["TEAMD_AUTH_MODE"]
    except PermissionError:
        pass

live_auth_mode = None
if teamd_online:
    acode, _, abody, _, aerr = http_request(f"{teamd_url}/api/auth/me", timeout=2.5)
    if not aerr and acode == 200:
        try:
            adata = json.loads(abody)
            if isinstance(adata, dict) and "auth_mode" in adata:
                live_auth_mode = str(adata["auth_mode"])
        except Exception:
            pass

parsed_teamd = urllib.parse.urlparse(teamd_url)
is_loopback = (parsed_teamd.hostname or "") in ("127.0.0.1", "localhost", "::1")
effective_auth = live_auth_mode or detected_auth_mode or "unknown"

if perm_issues:
    fix_cmds = "; ".join(f"chmod 600 {redact_text(p)}" for p, _ in perm_issues)
    add_check(
        "auth.hygiene",
        "security",
        "warn",
        f"Loose permissions on {len(perm_issues)} file(s) in ~/.config/peers-team (auth_mode={effective_auth})",
        f"Tighten file permissions: {fix_cmds}",
        {"auth_mode": effective_auth, "files": inspected_files},
    )
elif effective_auth == "none" and not is_loopback:
    add_check(
        "auth.hygiene",
        "security",
        "warn",
        f"Non-loopback teamd ({teamd_url}) is running with auth_mode=none",
        "Enable authentication with `bash scripts/set-auth.sh password admin` or Cloudflare Access",
        {"auth_mode": effective_auth, "is_loopback": False, "files": inspected_files},
    )
else:
    if inspected_files:
        msg = f"Credential permissions clean ({len(inspected_files)} file(s) at 0600/0640; auth_mode={effective_auth})"
    else:
        msg = f"No loose credential files in ~/.config/peers-team (auth_mode={effective_auth})"
    add_check(
        "auth.hygiene",
        "security",
        "pass",
        msg,
        "" if effective_auth != "none" else "For remote exposure, run `bash scripts/set-auth.sh password admin`",
        {"auth_mode": effective_auth, "is_loopback": is_loopback, "files": inspected_files},
    )

# ---------------------------------------------------------------------------
# 5. Port (:8787 / :7788) & OS service status check
# ---------------------------------------------------------------------------
def check_port_listener(port):
    if shutil.which("lsof"):
        rc, out, _ = run_cmd(["lsof", "-nP", f"-iTCP:{port}", "-sTCP:LISTEN"], timeout=2.0)
        if rc == 0 and out:
            lines = out.splitlines()
            if len(lines) > 1:
                proc_name = lines[1].split()[0]
                return True, proc_name
        return False, None
    if shutil.which("ss"):
        rc, out, _ = run_cmd(["ss", "-ltn"], timeout=2.0)
        if rc == 0 and re.search(rf":{port}\b", out):
            return True, "listening"
        return False, None
    return False, None


p8787_up, p8787_proc = check_port_listener(8787)
p7788_up, p7788_proc = check_port_listener(7788)
services_info = {}

if os_name == "Darwin" and shutil.which("launchctl"):
    uid = os.getuid()
    for label in ("si.insightflo.peers-team-teamd", "si.insightflo.peers-team-reporter"):
        rc, _, _ = run_cmd(["launchctl", "print", f"gui/{uid}/{label}"], timeout=2.0)
        services_info[label] = "loaded" if rc == 0 else "not_loaded"
    service_hint = f"launchctl kickstart -k gui/{uid}/si.insightflo.peers-team-teamd  (or bash scripts/run-teamd.sh)"
elif os_name == "Linux" and shutil.which("systemctl"):
    for unit in ("peers-teamd.service", "peers-relay.service", "peers-relay-tunnel.service"):
        rc, out, _ = run_cmd(["systemctl", "is-active", unit], timeout=2.0)
        services_info[unit] = out if out else ("active" if rc == 0 else "inactive")
    rc, out, _ = run_cmd(["systemctl", "--user", "is-active", "peers-team-reporter.service"], timeout=2.0)
    services_info["peers-team-reporter.service (user)"] = out if out else ("active" if rc == 0 else "inactive")
    service_hint = "sudo systemctl restart peers-teamd.service  (or bash scripts/run-teamd.sh)"
else:
    service_hint = "Start locally with `bash scripts/run-teamd.sh`"

ports_summary = (
    f":8787={'listening(' + p8787_proc + ')' if p8787_up else 'closed'}, "
    f":7788={'listening(' + p7788_proc + ')' if p7788_up else 'closed'}"
)
active_svc = [k for k, v in services_info.items() if v in ("loaded", "active")]
if p8787_up or p7788_up or active_svc:
    add_check(
        "runtime.ports_services",
        "runtime",
        "pass",
        f"Ports {ports_summary}; active services: {', '.join(active_svc) if active_svc else 'none (foreground/external)'}",
        service_hint if verbose else "",
        {"ports": {"8787": p8787_up, "7788": p7788_up}, "services": services_info},
    )
else:
    add_check(
        "runtime.ports_services",
        "runtime",
        "warn",
        f"No local listeners on :8787/:7788 and no loaded OS services",
        service_hint,
        {"ports": {"8787": False, "7788": False}, "services": services_info},
    )

# ---------------------------------------------------------------------------
# 6. Reporter outbox backlog check (strictly read-only)
# ---------------------------------------------------------------------------
outbox_dir = os.environ.get("PEERS_OUTBOX") or os.path.join(home_dir, ".peers-team", "outbox")
if not os.path.isdir(outbox_dir):
    add_check(
        "reporter.outbox",
        "reporter",
        "pass",
        f"Reporter outbox {redact_text(outbox_dir)} not created yet (0 pending files)",
        "",
        {"path": redact_text(outbox_dir), "exists": False, "pending_files": 0, "oldest_age_sec": 0},
    )
else:
    pending_files = []
    now_ts = time.time()
    oldest_age = 0
    try:
        for entry in os.listdir(outbox_dir):
            if entry.startswith("."):
                continue
            fp = os.path.join(outbox_dir, entry)
            if os.path.isfile(fp):
                age = max(0, int(now_ts - os.path.getmtime(fp)))
                pending_files.append((entry, age))
                if age > oldest_age:
                    oldest_age = age
    except PermissionError:
        pass
    cnt = len(pending_files)
    if cnt > 50 or (cnt > 0 and oldest_age > 300):
        add_check(
            "reporter.outbox",
            "reporter",
            "warn",
            f"Reporter outbox backlog: {cnt} pending file(s), oldest {oldest_age}s in {redact_text(outbox_dir)}",
            "Check peers-reporter logs or run `peers-reporter --flush-once` to drain queued heartbeats",
            {"path": redact_text(outbox_dir), "exists": True, "pending_files": cnt, "oldest_age_sec": oldest_age},
        )
    else:
        add_check(
            "reporter.outbox",
            "reporter",
            "pass",
            f"Reporter outbox healthy ({cnt} pending file(s), oldest {oldest_age}s)",
            "",
            {"path": redact_text(outbox_dir), "exists": True, "pending_files": cnt, "oldest_age_sec": oldest_age},
        )

# ---------------------------------------------------------------------------
# 7. Optional MCP live handshake dry-check (read-only JSON-RPC initialize)
# ---------------------------------------------------------------------------
if not mcp_token_env:
    add_check(
        "mcp.initialize",
        "mcp",
        "skip",
        "Live MCP handshake skipped (no --mcp-token-env specified)",
        "Export a device token and pass `--mcp-token-env PEERS_MCP_TOKEN` to test POST /mcp initialize",
        {"tested": False},
    )
elif not re.match(r"^[A-Za-z_][A-Za-z0-9_]*$", mcp_token_env):
    add_check(
        "mcp.initialize",
        "mcp",
        "fail",
        f"Invalid environment variable name for --mcp-token-env: {mcp_token_env}",
        "Pass an environment variable NAME (e.g. PEERS_MCP_TOKEN), never the raw token value",
        {"tested": False},
    )
else:
    token_val = os.environ.get(mcp_token_env, "")
    if not token_val:
        add_check(
            "mcp.initialize",
            "mcp",
            "warn",
            f"Environment variable {mcp_token_env} is unset or empty",
            f"Run `export {mcp_token_env}=<DEVICE_TOKEN>` and retry",
            {"tested": False, "env_var": mcp_token_env},
        )
    else:
        mcp_url = f"{teamd_url}/mcp"
        payload = json.dumps({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "peers-doctor", "version": "0.2.10"},
            },
        }).encode("utf-8")
        m_code, _, m_body, m_ms, m_err = http_request(
            mcp_url,
            method="POST",
            headers={
                "Content-Type": "application/json",
                "Authorization": f"Bearer {token_val}",
            },
            body=payload,
            timeout=3.5,
        )
        # Drop secret reference immediately
        token_val = ""
        if m_err or m_code == 0:
            add_check(
                "mcp.initialize",
                "mcp",
                "warn",
                f"MCP endpoint unreachable at {mcp_url} ({m_ms}ms)",
                "Verify teamd is running and reachable at --url",
                {"url": mcp_url, "latency_ms": m_ms, "error": m_err or ""},
            )
        elif m_code == 401:
            add_check(
                "mcp.initialize",
                "mcp",
                "warn",
                f"MCP initialize rejected (HTTP 401 Unauthorized, {m_ms}ms)",
                "Issue or rotate a fresh device token in Console -> Connect -> MCP tab",
                {"url": mcp_url, "http_status": 401, "latency_ms": m_ms},
            )
        elif m_code == 200:
            try:
                mdata = json.loads(m_body)
            except Exception:
                mdata = {}
            result = mdata.get("result") if isinstance(mdata, dict) else None
            srv = result.get("serverInfo") if isinstance(result, dict) else None
            if isinstance(srv, dict) and srv.get("name") == "peers-team":
                proto = result.get("protocolVersion", "unknown")
                sver = srv.get("version", "unknown")
                add_check(
                    "mcp.initialize",
                    "mcp",
                    "pass",
                    f"MCP initialize OK (server=peers-team v{sver}, protocol={proto}, {m_ms}ms)",
                    "",
                    {"url": mcp_url, "server": "peers-team", "version": sver, "protocol": proto, "latency_ms": m_ms},
                )
            else:
                add_check(
                    "mcp.initialize",
                    "mcp",
                    "warn",
                    f"MCP endpoint returned HTTP 200 without expected peers-team initialize result ({m_ms}ms)",
                    "Verify reverse proxy forwards POST /mcp directly to teamd",
                    {"url": mcp_url, "http_status": 200, "latency_ms": m_ms},
                )
        else:
            add_check(
                "mcp.initialize",
                "mcp",
                "warn",
                f"MCP initialize returned HTTP {m_code} ({m_ms}ms)",
                "Check reverse proxy / Cloudflare Access bypass rule for /mcp",
                {"url": mcp_url, "http_status": m_code, "latency_ms": m_ms},
            )

# ---------------------------------------------------------------------------
# 8. GitHub CLI `gh` auth status
# ---------------------------------------------------------------------------
gh_bin = shutil.which("gh")
if not gh_bin:
    add_check(
        "github.gh_auth",
        "integrations",
        "skip",
        "GitHub CLI (gh) not installed (optional for GitHub PR/Issue sync)",
        "Install with `brew install gh` or set GITHUB_TOKEN if using GitHub sync",
        {"installed": False},
    )
else:
    rc, out, err = run_cmd([gh_bin, "auth", "status"], timeout=3.0)
    if rc == 0:
        add_check(
            "github.gh_auth",
            "integrations",
            "pass",
            "GitHub CLI (gh) is authenticated",
            "",
            {"installed": True, "authenticated": True},
        )
    else:
        add_check(
            "github.gh_auth",
            "integrations",
            "warn",
            "GitHub CLI (gh) is installed but not authenticated",
            "Run `gh auth login` (or set GITHUB_TOKEN for server-side GitHub sync)",
            {"installed": True, "authenticated": False},
        )

# ---------------------------------------------------------------------------
# 9. .peers-team/areas.json syntax & schema sanity check (if present in cwd)
# ---------------------------------------------------------------------------
areas_path = os.path.join(os.getcwd(), ".peers-team", "areas.json")
if not os.path.isfile(areas_path):
    add_check(
        "repo.areas_json",
        "config",
        "skip",
        "No .peers-team/areas.json in current working directory",
        "Copy deploy/examples/areas.minimal.json to .peers-team/areas.json to define project ownership areas",
        {"present": False},
    )
else:
    try:
        with open(areas_path, "r", encoding="utf-8") as fh:
            adata = json.load(fh)
        schema_errors = []
        if not isinstance(adata, dict):
            schema_errors.append("root must be a JSON object")
        else:
            if not isinstance(adata.get("schema"), int) or adata.get("schema") < 1:
                schema_errors.append("missing integer 'schema' >= 1")
            if not isinstance(adata.get("project"), str) or not adata.get("project").strip():
                schema_errors.append("missing non-empty string 'project'")
            areas_obj = adata.get("areas")
            if not isinstance(areas_obj, dict) or not areas_obj:
                schema_errors.append("missing non-empty object 'areas'")
            else:
                for aname, acfg in areas_obj.items():
                    if not isinstance(acfg, dict):
                        schema_errors.append(f"area '{aname}' must be an object")
                        continue
                    if not isinstance(acfg.get("branch"), str) or not acfg.get("branch").strip():
                        schema_errors.append(f"area '{aname}' missing 'branch'")
                    globs = acfg.get("scope_globs")
                    if not isinstance(globs, list) or not all(isinstance(g, str) for g in globs):
                        schema_errors.append(f"area '{aname}' missing string array 'scope_globs'")
        if schema_errors:
            add_check(
                "repo.areas_json",
                "config",
                "warn",
                f".peers-team/areas.json schema issue: {'; '.join(schema_errors[:3])}",
                "Compare against deploy/examples/areas.minimal.json",
                {"present": True, "valid": False, "errors": schema_errors},
            )
        else:
            area_names = sorted(adata["areas"].keys())
            add_check(
                "repo.areas_json",
                "config",
                "pass",
                f".peers-team/areas.json valid (schema={adata['schema']}, project={adata['project']}, {len(area_names)} areas)",
                "",
                {"present": True, "valid": True, "schema": adata["schema"], "project": adata["project"], "area_count": len(area_names)},
            )
    except json.JSONDecodeError as exc:
        add_check(
            "repo.areas_json",
            "config",
            "warn",
            f".peers-team/areas.json invalid JSON: {exc.msg} (line {exc.lineno})",
            "Validate with `python3 -m json.tool .peers-team/areas.json`",
            {"present": True, "valid": False},
        )
    except Exception as exc:
        add_check(
            "repo.areas_json",
            "config",
            "warn",
            f"Unable to read .peers-team/areas.json: {exc}",
            "Check file permissions on .peers-team/areas.json",
            {"present": True, "valid": False},
        )

# ---------------------------------------------------------------------------
# Summary & deterministic exit code contract
# ---------------------------------------------------------------------------
counts = {"total": len(checks), "pass": 0, "warn": 0, "fail": 0, "skip": 0}
for c in checks:
    st = c["status"]
    if st in counts:
        counts[st] += 1

if counts["fail"] > 0:
    exit_code = 2
elif counts["warn"] > 0:
    exit_code = 1
else:
    exit_code = 0

report = {
    "ok": exit_code == 0,
    "exit_code": exit_code,
    "summary": counts,
    "checks": checks,
}

if json_mode:
    print(json.dumps(report, indent=2, ensure_ascii=False))
else:
    print("peers-team doctor (read-only, zero DB writes)")
    print("=" * 60)
    tag_map = {"pass": "PASS", "warn": "WARN", "fail": "FAIL", "skip": "SKIP"}
    for c in checks:
        tag = tag_map.get(c["status"], c["status"].upper())
        print(f"[{tag:4s}] {c['id']:24s} {c['message']}")
        if c["hint"]:
            print(f"       -> {c['hint']}")
        if verbose and c["details"]:
            detail_line = json.dumps(c["details"], ensure_ascii=False)
            if len(detail_line) > 220:
                detail_line = detail_line[:217] + "..."
            print(f"       details: {detail_line}")
    print("=" * 60)
    print(
        f"Summary: {counts['pass']} pass, {counts['warn']} warn, "
        f"{counts['fail']} fail, {counts['skip']} skip (exit={exit_code})"
    )

sys.exit(exit_code)
PY
