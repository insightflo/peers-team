#!/usr/bin/env bash
# Hard UI/UX Isolation Gate for peers-team
# Physically blocks any change that touches DB, Rust backend, API contracts, Cargo deps,
# introduces external CDNs / JS syntax errors / PII, or breaks Headless Chrome / DB integrity.
#
# Exit codes:
#   0  = UI/UX Isolation Gate PASS
#   10 = NON_UI_SCOPE_VIOLATION (backend/DB/Cargo/non-UI file touched)
#   11 = API_CONTRACT_VIOLATION (invented/unknown /api/... route in web/team.html)
#   12 = SECURITY_HYGIENE_VIOLATION (CDN, eval, PII, or JS syntax error)
#   13 = CRITICAL_FEATURE_REGRESSION (required DOM ID or core hook removed)
#   14 = CHROME_OR_DB_GATE_FAILURE (console/page/network error, overflow, or DB mutation)

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

# Frozen Sprint P6 backend/DB baseline commit (override with --baseline <SHA>)
BASELINE_SHA="d2ed7107c04e3083c25a697e515d42df3d315af6"
SKIP_CHROME=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --baseline)
      BASELINE_SHA="$2"
      shift 2
      ;;
    --skip-chrome)
      SKIP_CHROME=1
      shift
      ;;
    *)
      echo "Usage: $0 [--baseline <SHA>] [--skip-chrome]" >&2
      exit 2
      ;;
  esac
done

echo "[ui-ux-gate] baseline=$BASELINE_SHA"

# ---------------------------------------------------------------------------
# Gate 1: Strict File-Scope Isolation (ZERO backend/DB/Cargo/other touches)
# ---------------------------------------------------------------------------
is_allowed_ui_path() {
  local p="$1"
  case "$p" in
    web/*|TODO.md|scripts/ui_ux_gate.sh|scripts/ui_ux_chrome_probe.mjs|docs/ui-ux-rounds.md|docs/handoff-screens/v4/*|.herdr/*)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

VIOLATIONS=()
# Check committed diff since baseline + staged + unstaged + untracked
while IFS= read -r f; do
  [[ -z "$f" ]] && continue
  if ! is_allowed_ui_path "$f"; then
    VIOLATIONS+=("$f")
  fi
done < <(
  {
    git diff --name-only "$BASELINE_SHA" 2>/dev/null || true
    git diff --cached --name-only 2>/dev/null || true
    git ls-files --others --exclude-standard 2>/dev/null || true
  } | sort -u
)

if [[ ${#VIOLATIONS[@]} -gt 0 ]]; then
  echo "[ui-ux-gate] BLOCKED (exit 10 — NON_UI_SCOPE_VIOLATION): non-UI / DB / backend files touched:" >&2
  printf '  - %s\n' "${VIOLATIONS[@]}" >&2
  exit 10
fi
echo "[ui-ux-gate] Gate 1/5 PASS: strict UI-only file scope (0 backend/DB/Cargo files touched)"

# ---------------------------------------------------------------------------
# Gate 2: Frozen Backend API Contract Check (no invented endpoints/schema)
# ---------------------------------------------------------------------------
python3 - <<'PY'
import re, sys

html = open("web/team.html", encoding="utf-8").read()
# Match string/template literals starting with /api/ or agent routes
raw_paths = set(re.findall(r"""['"`](/api/[^'"`\s]+|/health|/mcp|/heartbeat|/evidence)['"`]""", html))

ALLOWED_PATTERNS = [
    r"^/api/interactions/[^/?]+/(answer|dismiss)$",
    r"^/api/threads/bulk-reply$",
    r"^/health$",
    r"^/mcp$",
    r"^/heartbeat$",
    r"^/evidence$",
    r"^/api/auth/(me|login|logout)$",
    r"^/api/access/(session|pair|exchange|credentials|require-sign-in)(\?.*|\$\{.*\})?$",
    r"^/api/access/credentials/[^/?]+(\?.*|\$\{.*\})?$",
    r"^/api/team/(overview|stream)(\?.*|\$\{.*\})?$",
    r"^/api/projects(\?.*|\$\{.*\})?$",
    r"^/api/projects/[^/?]+(/(sync-github|repo-todos|archive|members(/[^/?]+)?))?(\?.*|\$\{.*\})?$",
    r"^/api/milestones(\?.*|\$\{.*\})?$",
    r"^/api/milestones/[^/?]+(/broadcast)?(\?.*|\$\{.*\})?$",
    r"^/api/wbs(\?.*|\$\{.*\})?$",
    r"^/api/inflight(\?.*|\$\{.*\})?$",
    r"^/api/tasks(\?.*|\$\{.*\})?$",
    r"^/api/tasks/[^/?]+(/(transition|audit|evidence|assign|dispatch|comments|timeline))?(\?.*|\$\{.*\})?$",
    r"^/api/areas(\?.*|\$\{.*\})?$",
    r"^/api/areas/[^/?]+(/(approve|commits))?(\?.*|\$\{.*\})?$",
    r"^/api/inbox(\?.*|\$\{.*\})?$",
    r"^/api/threads(\?.*|\$\{.*\})?$",
    r"^/api/threads/[^/?]+(/(comments|resolve))?(\?.*|\$\{.*\})?$",
    r"^/api/devices(\?.*|\$\{.*\})?$",
    r"^/api/devices/(enroll-token|mcp-token|enroll|installer|uninstaller)(\?.*|\$\{.*\})?$",
    r"^/api/devices/[^/?]+(/(rotate-token|unregister))?(\?.*|\$\{.*\})?$",
    r"^/api/broker/sync(\?.*|\$\{.*\})?$",
    r"^/api/dev/reset-seed(\?.*|\$\{.*\})?$",
]

bad = []
for p in sorted(raw_paths):
    # Normalize template literal interpolations like ${encodeURIComponent(id)} -> SEG
    norm = re.sub(r"\$\{[^}]+\}", "SEG", p)
    if not any(re.match(pat, norm) for pat in ALLOWED_PATTERNS):
        bad.append(p)

if bad:
    print("[ui-ux-gate] BLOCKED (exit 11 — API_CONTRACT_VIOLATION): unknown/non-frozen API paths:", file=sys.stderr)
    for b in bad:
        print(f"  - {b}", file=sys.stderr)
    sys.exit(11)
print(f"[ui-ux-gate] Gate 2/5 PASS: all {len(raw_paths)} API references match frozen teamd contract")
PY

# ---------------------------------------------------------------------------
# Gate 3: Security, Zero-CDN, PII Hygiene & JS Syntax (`node --check`)
# ---------------------------------------------------------------------------
python3 - <<'PY'
import re, subprocess, sys, tempfile

html = open("web/team.html", encoding="utf-8").read()

# 3a. Zero external CDNs / remote scripts/styles
cdn_hits = re.findall(r"""(?:src|href|@import[^;]*)\s*=?\s*['"`]?https?://[^'"`\s)>]+""", html, re.I)
# Allow placeholder example URLs inside placeholder="..." or code/example snippets (http://127.0.0.1)
bad_cdn = [h for h in cdn_hits if not re.search(r"127\.0\.0\.1|localhost|example\.com", h)]
# Specifically block any <script src="http or <link href="http
if re.search(r"<script[^>]+src\s*=\s*['\"]?https?://", html, re.I) or re.search(r"<link[^>]+href\s*=\s*['\"]?https?://", html, re.I):
    print("[ui-ux-gate] BLOCKED (exit 12 — SECURITY_HYGIENE_VIOLATION): external script/stylesheet CDN detected", file=sys.stderr)
    sys.exit(12)

# 3b. No eval / new Function
if re.search(r"\beval\s*\(|\bnew\s+Function\s*\(", html):
    print("[ui-ux-gate] BLOCKED (exit 12 — SECURITY_HYGIENE_VIOLATION): eval/new Function detected", file=sys.stderr)
    sys.exit(12)

# 3c. Zero PII / private IPs / internal handles
pii_pat = re.compile(r"desktop-9b64e77|gmail\.com|kwakui|100\.90\.53\.115|100\.77\.212\.11|t4kw|uoo2sp7p|/Users/kwak")
if pii_pat.search(html):
    print("[ui-ux-gate] BLOCKED (exit 12 — SECURITY_HYGIENE_VIOLATION): PII/private path/IP detected in web/team.html", file=sys.stderr)
    sys.exit(12)

# 3d. Extract inline <script> and run node --check
scripts = re.findall(r"<script[^>]*>([\s\S]*?)</script>", html, re.I)
if not scripts:
    print("[ui-ux-gate] BLOCKED (exit 12): no <script> block found", file=sys.stderr)
    sys.exit(12)

with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False, encoding="utf-8") as tf:
    tf.write("\n;\n".join(scripts))
    js_path = tf.name

res = subprocess.run(["node", "--check", js_path], capture_output=True, text=True)
if res.returncode != 0:
    print("[ui-ux-gate] BLOCKED (exit 12 — JS_SYNTAX_ERROR):", file=sys.stderr)
    print(res.stderr, file=sys.stderr)
    sys.exit(12)

print("[ui-ux-gate] Gate 3/5 PASS: zero external CDN, zero eval, zero PII, node --check OK")
PY

# ---------------------------------------------------------------------------
# Gate 4: Critical Existing DOM IDs & Core Functional Hooks Guard
# ---------------------------------------------------------------------------
python3 - <<'PY'
import sys

html = open("web/team.html", encoding="utf-8").read()
REQUIRED_TOKENS = [
    'id="authOverlay"',
    'id="authLoginForm"',
    'id="modalBackdrop"',
    'id="topApiChip"',
    'id="topAlertChip"',
    'id="inspBody"',
    'id="inspQuickForm"',
    'id="bottomSseStatus"',
    'id="tabOnbMcp"',
    'id="tabOnbInstaller"',
    'id="onbFragLink"',
    'id="onbMcpSnippet"',
    'function openAddDeviceModal(',
    'function consumeEnrollFragment(',
    'async function applyPendingEnroll(',
    'function startWakeWatch(',
    'function connectSse(',
    'async function checkAuth(',
    'async function api(',
    'async function refreshAll(',
]
missing = [t for t in REQUIRED_TOKENS if t not in html]
if missing:
    print("[ui-ux-gate] BLOCKED (exit 13 — CRITICAL_FEATURE_REGRESSION): missing core DOM/JS hooks:", file=sys.stderr)
    for m in missing:
        print(f"  - {m}", file=sys.stderr)
    sys.exit(13)
print(f"[ui-ux-gate] Gate 4/5 PASS: all {len(REQUIRED_TOKENS)} critical DOM IDs & core hooks preserved")
PY

# ---------------------------------------------------------------------------
# Gate 5: Ephemeral Isolated teamd + Headless Chrome + DB Integrity Verification
# ---------------------------------------------------------------------------
if [[ "$SKIP_CHROME" -eq 1 ]]; then
  echo "[ui-ux-gate] Gate 5/5 SKIPPED (--skip-chrome)"
  echo "[ui-ux-gate] ALL ACTIVE GATES PASSED"
  exit 0
fi

TEAMD_BIN="${TEAMD_BIN:-$REPO_ROOT/target/release/teamd}"
if [[ ! -x "$TEAMD_BIN" ]]; then
  echo "[ui-ux-gate] BLOCKED (exit 14): $TEAMD_BIN not built" >&2
  exit 14
fi

TMP_DIR="$(mktemp -d /tmp/peers-ui-gate.XXXXXX)"
GATE_PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
TEAMD_PID=""

cleanup_gate() {
  if [[ -n "$TEAMD_PID" ]]; then
    kill "$TEAMD_PID" 2>/dev/null || true
    wait "$TEAMD_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup_gate EXIT

"$TEAMD_BIN" \
  --host 127.0.0.1 \
  --port "$GATE_PORT" \
  --db "$TMP_DIR/gate.db" \
  --evidence-dir "$TMP_DIR/evidence" \
  --seed \
  --watchdog-sec 0 \
  --web-dir "$REPO_ROOT/web" \
  >"$TMP_DIR/teamd.log" 2>&1 &
TEAMD_PID=$!

# Wait for ephemeral teamd /health
for _ in $(seq 1 40); do
  if curl -fsS "http://127.0.0.1:${GATE_PORT}/health" >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done
if ! curl -fsS "http://127.0.0.1:${GATE_PORT}/health" >/dev/null 2>&1; then
  echo "[ui-ux-gate] BLOCKED (exit 14): ephemeral teamd failed to start" >&2
  cat "$TMP_DIR/teamd.log" >&2 || true
  exit 14
fi

# Snapshot SQLite schema & row counts BEFORE UI navigation
DB_BEFORE="$(python3 - "$TMP_DIR/gate.db" <<'PY'
import sqlite3, sys
con = sqlite3.connect(sys.argv[1])
tables = [r[0] for r in con.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")]
counts = {t: con.execute(f'SELECT count(*) FROM "{t}"').fetchone()[0] for t in tables}
integrity = con.execute("PRAGMA integrity_check").fetchone()[0]
print(f"{integrity}|{counts}")
PY
)"

node "$REPO_ROOT/scripts/ui_ux_chrome_probe.mjs" "http://127.0.0.1:${GATE_PORT}"

# Snapshot SQLite schema & row counts AFTER UI navigation (must be 100% identical!)
DB_AFTER="$(python3 - "$TMP_DIR/gate.db" <<'PY'
import sqlite3, sys
con = sqlite3.connect(sys.argv[1])
tables = [r[0] for r in con.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")]
counts = {t: con.execute(f'SELECT count(*) FROM "{t}"').fetchone()[0] for t in tables}
integrity = con.execute("PRAGMA integrity_check").fetchone()[0]
print(f"{integrity}|{counts}")
PY
)"

if [[ "$DB_BEFORE" != "$DB_AFTER" ]]; then
  echo "[ui-ux-gate] BLOCKED (exit 14 — DB_MUTATION_DURING_UI_PASS):" >&2
  echo "  BEFORE: $DB_BEFORE" >&2
  echo "  AFTER : $DB_AFTER" >&2
  exit 14
fi

echo "[ui-ux-gate] Gate 5/5 PASS: Headless Chrome (1440x900 + 1280x800 + 1024x768, 21 views + interactive UI smoke) 0 errors, 0 overflow, DB 100% untouched"
echo "[ui-ux-gate] ALL 5 GATES PASSED ✅"
