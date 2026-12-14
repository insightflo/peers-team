#!/usr/bin/env bash
# Hard 6-Stage Mobile UI/UX v3 Isolation Gate (MOB3-00)
# Menu Simplification · Data Area Readability · User Flow Optimization
#
# Exit codes:
#   0  = Mobile UX v3 Isolation Gate PASS
#   10 = SCOPE_VIOLATION (DB / Rust / Cargo / backend / disallowed file touched)
#   11 = API_CONTRACT_VIOLATION (invented/unknown /api/... route)
#   12 = SECURITY_SYNTAX_DOC_VIOLATION (CDN, eval, PII, JS/shell syntax, broken link)
#   13 = CRITICAL_DOM_HOOK_REGRESSION (core / onboarding / mobile DOM hook removed)
#   14 = MOBILE_V3_STATIC_CONTRACT_VIOLATION (zoom ban or missing v3 static guard)
#   15 = CHROME_FLOW_DATA_OR_DB_GATE_FAILURE (errors, overflow, data-area/flow regression, DB mutation, or Chrome clone leak)

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

BASELINE_SHA="b00355261fad8031d62da53c15b44b05525bfc75"
SKIP_CHROME=0
STRICT_V3=0
SHOTS_DIR=""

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
    --strict-v3)
      STRICT_V3=1
      shift
      ;;
    --screenshots-dir)
      SHOTS_DIR="$2"
      shift 2
      ;;
    *)
      echo "Usage: $0 [--baseline <SHA>] [--skip-chrome] [--strict-v3] [--screenshots-dir <DIR>]" >&2
      exit 2
      ;;
  esac
done

echo "[mobile-ux-v3-gate] baseline=$BASELINE_SHA strict_v3=$STRICT_V3"

# ---------------------------------------------------------------------------
# Gate 1: Strict File-Scope Isolation (ZERO DB / Rust / Cargo / Backend touches)
# ---------------------------------------------------------------------------
is_allowed_mob3_path() {
  local p="$1"
  case "$p" in
    web/team.html|\
    TODO.md|\
    docs/mobile-ux-v3-rounds.md|\
    scripts/mobile_ux_v3_gate.sh|\
    scripts/mobile_ux_v3_chrome_probe.mjs|\
    .herdr/*)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

VIOLATIONS=()
while IFS= read -r f; do
  [[ -z "$f" ]] && continue
  if ! is_allowed_mob3_path "$f"; then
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
  echo "[mobile-ux-v3-gate] BLOCKED (exit 10 — SCOPE_VIOLATION): disallowed files touched:" >&2
  printf '  - %s\n' "${VIOLATIONS[@]}" >&2
  exit 10
fi
echo "[mobile-ux-v3-gate] Gate 1/6 PASS: strict zero-DB/zero-backend mobile UX v3 scope"

# ---------------------------------------------------------------------------
# Gate 2: Frozen Backend API & MCP Contract Check
# ---------------------------------------------------------------------------
python3 - <<'PY'
import re, sys

html = open("web/team.html", encoding="utf-8").read()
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
    r"^/api/threads/[^/?]+(/(comments|resolve|interactions))?(\?.*|\$\{.*\})?$",
    r"^/api/devices(\?.*|\$\{.*\})?$",
    r"^/api/devices/(enroll-token|mcp-token|enroll|installer|uninstaller)(\?.*|\$\{.*\})?$",
    r"^/api/devices/[^/?]+(/(rotate-token|unregister))?(\?.*|\$\{.*\})?$",
    r"^/api/broker/sync(\?.*|\$\{.*\})?$",
    r"^/api/dev/reset-seed(\?.*|\$\{.*\})?$",
]

bad = []
for p in sorted(raw_paths):
    norm = re.sub(r"\$\{[^}]+\}", "SEG", p)
    if not any(re.match(pat, norm) for pat in ALLOWED_PATTERNS):
        bad.append(p)

if bad:
    print("[mobile-ux-v3-gate] BLOCKED (exit 11 — API_CONTRACT_VIOLATION):", file=sys.stderr)
    for b in bad:
        print(f"  - {b}", file=sys.stderr)
    sys.exit(11)
print(f"[mobile-ux-v3-gate] Gate 2/6 PASS: all {len(raw_paths)} API references match frozen teamd contract")
PY

# ---------------------------------------------------------------------------
# Gate 3: Security, Zero-CDN, Zero-Eval, PII Hygiene, JS/Shell Syntax & Links
# ---------------------------------------------------------------------------
python3 - <<'PY'
import os, re, subprocess, sys, tempfile

html = open("web/team.html", encoding="utf-8").read()
if re.search(r"<script[^>]+src\s*=\s*['\"]?https?://", html, re.I) or re.search(r"<link[^>]+href\s*=\s*['\"]?https?://", html, re.I):
    print("[mobile-ux-v3-gate] BLOCKED (exit 12): external CDN in web/team.html", file=sys.stderr)
    sys.exit(12)
if re.search(r"\beval\s*\(|\bnew\s+Function\s*\(", html):
    print("[mobile-ux-v3-gate] BLOCKED (exit 12): eval/new Function in web/team.html", file=sys.stderr)
    sys.exit(12)

scripts = re.findall(r"<script[^>]*>([\s\S]*?)</script>", html, re.I)
if not scripts:
    print("[mobile-ux-v3-gate] BLOCKED (exit 12): missing <script>", file=sys.stderr)
    sys.exit(12)
with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False, encoding="utf-8") as tf:
    tf.write("\n;\n".join(scripts))
    js_path = tf.name
try:
    res = subprocess.run(["node", "--check", js_path], capture_output=True, text=True)
    if res.returncode != 0:
        print("[mobile-ux-v3-gate] BLOCKED (exit 12 — JS_SYNTAX_ERROR):", file=sys.stderr)
        print(res.stderr, file=sys.stderr)
        sys.exit(12)
finally:
    os.unlink(js_path)

extra_deny = os.environ.get("MOB3_GATE_EXTRA_DENY", "").strip()
pii_terms = [r"/Users/[A-Za-z0-9._-]+", r"@gmail\.com"]
if extra_deny:
    pii_terms.append(extra_deny)
pii_pat = re.compile("|".join(pii_terms), re.I)

for f in ["web/team.html", "docs/mobile-ux-v3-rounds.md", "scripts/mobile_ux_v3_chrome_probe.mjs"]:
    if not os.path.isfile(f):
        continue
    m = pii_pat.search(open(f, encoding="utf-8", errors="ignore").read())
    if m:
        print(f"[mobile-ux-v3-gate] BLOCKED (exit 12 — PII): {f} matched '{m.group(0)}'", file=sys.stderr)
        sys.exit(12)

for sh in ["scripts/mobile_ux_v3_gate.sh", "scripts/mobile_ux_v2_gate.sh", "scripts/mobile_ux_gate.sh"]:
    if os.path.isfile(sh):
        r = subprocess.run(["bash", "-n", sh], capture_output=True, text=True)
        if r.returncode != 0:
            print(f"[mobile-ux-v3-gate] BLOCKED (exit 12 — BASH_SYNTAX_ERROR in {sh}):", file=sys.stderr)
            print(r.stderr, file=sys.stderr)
            sys.exit(12)

if os.path.isfile("scripts/mobile_ux_v3_chrome_probe.mjs"):
    r = subprocess.run(["node", "--check", "scripts/mobile_ux_v3_chrome_probe.mjs"], capture_output=True, text=True)
    if r.returncode != 0:
        print("[mobile-ux-v3-gate] BLOCKED (exit 12 — PROBE_JS_SYNTAX_ERROR):", file=sys.stderr)
        print(r.stderr, file=sys.stderr)
        sys.exit(12)

if os.path.isfile("docs/mobile-ux-v3-rounds.md"):
    raw = open("docs/mobile-ux-v3-rounds.md", encoding="utf-8").read()
    no_code = re.sub(r"```[\s\S]*?```", "", raw)
    for target in re.findall(r"!?\[[^\]]*\]\(([^)]+)\)", no_code):
        target = target.strip().split()[0]
        if not target or target.startswith(("#", "http://", "https://", "mailto:", "ws://", "wss://")):
            continue
        path_only = target.split("#", 1)[0].split("?", 1)[0]
        if not path_only:
            continue
        resolved = os.path.normpath(os.path.join("docs", path_only))
        if not os.path.exists(resolved):
            print(f"[mobile-ux-v3-gate] BLOCKED (exit 12 — BROKEN_DOC_LINK): ({target}) -> {resolved}", file=sys.stderr)
            sys.exit(12)

print("[mobile-ux-v3-gate] Gate 3/6 PASS: security/PII/syntax/links clean")
PY

# ---------------------------------------------------------------------------
# Gate 4: Critical Core + Onboarding + Mobile v1/v2 + BB DOM Hooks Guard
# ---------------------------------------------------------------------------
python3 - <<'PY'
import sys

html = open("web/team.html", encoding="utf-8").read()
REQUIRED_TOKENS = [
    'id="authOverlay"', 'id="authLoginForm"', 'id="modalBackdrop"',
    'id="topApiChip"', 'id="topAlertChip"', 'id="inspBody"', 'id="inspQuickForm"',
    'id="bottomSseStatus"', 'id="tabOnbMcp"', 'id="tabOnbInstaller"',
    'id="onbFragLink"', 'id="onbMcpSnippet"', 'id="btnOpenOnboarding"',
    'id="btnOpenGuideModal"', 'id="btnOpenOnboardingFooter"', 'id="layoutModeSwitch"',
    'id="mobBottomNav"', 'id="mobFab"', 'id="mobFabMenu"', 'id="mobMoreSheet"',
    'id="mobProjSheet"', 'id="btnMobMore"', 'id="btnMobSearch"', 'id="btnMobAlert"',
    'id="btnMobDrawer"', 'id="btnMobMoreAccess"',
    'function renderOnboardingHome(', 'function openAddDeviceModal(',
    'function openDeviceAccessModal(', 'function consumeEnrollFragment(',
    'function consumePairFragment(', 'async function applyPendingEnroll(',
    'function startWakeWatch(', 'function connectSse(', 'async function checkAuth(',
    'async function api(', 'async function refreshAll(', 'function mountSvgPanZoom(',
    'function resetAllUiPrefs(',
]
missing = [t for t in REQUIRED_TOKENS if t not in html]
if missing:
    print("[mobile-ux-v3-gate] BLOCKED (exit 13 — CRITICAL_DOM_HOOK_REGRESSION):", file=sys.stderr)
    for m in missing:
        print(f"  - {m}", file=sys.stderr)
    sys.exit(13)
print(f"[mobile-ux-v3-gate] Gate 4/6 PASS: all {len(REQUIRED_TOKENS)} core/onboarding/mobile/BB hooks preserved")
PY

# ---------------------------------------------------------------------------
# Gate 5: Mobile v3 Static Contract & WCAG Zoom Protection
# ---------------------------------------------------------------------------
STRICT_V3="$STRICT_V3" python3 - <<'PY'
import os, re, sys

html = open("web/team.html", encoding="utf-8").read()
strict = os.environ.get("STRICT_V3") == "1"

vp_m = re.search(r'<meta[^>]+name=["\']viewport["\'][^>]*content=["\']([^"\']+)["\']', html, re.I)
if not vp_m:
    print("[mobile-ux-v3-gate] BLOCKED (exit 14): missing viewport meta", file=sys.stderr)
    sys.exit(14)
vp = vp_m.group(1).lower()
if "user-scalable=no" in vp or "user-scalable=0" in vp or re.search(r"maximum-scale\s*=\s*1(\.0+)?\b", vp):
    print(f"[mobile-ux-v3-gate] BLOCKED (exit 14 — WCAG_ZOOM_BAN): {vp}", file=sys.stderr)
    sys.exit(14)

if strict:
    for tok in [
        'viewport-fit=cover', '100dvh', 'safe-area-inset-bottom', 'rel="manifest"',
        'prefers-reduced-motion', 'MOB_MEDIA_QUERY',
        'id="mobInboxSheet"', 'id="mobReturnPill"', 'mob-more-adv',
        'mob-room-meta-acc', 'mob-edit-disclosure',
    ]:
        if tok not in html:
            print(f"[mobile-ux-v3-gate] BLOCKED (exit 14 — MISSING_V3_CONTRACT): '{tok}'", file=sys.stderr)
            sys.exit(14)

print(f"[mobile-ux-v3-gate] Gate 5/6 PASS: WCAG-zoom & v3 static contract OK (strict={strict})")
PY

# ---------------------------------------------------------------------------
# Gate 6: Ephemeral teamd + Headless Chrome MOB3 Flow/Data Probe + DB Immutability
# ---------------------------------------------------------------------------
if [[ "$SKIP_CHROME" -eq 1 ]]; then
  echo "[mobile-ux-v3-gate] Gate 6/6 SKIPPED (--skip-chrome)"
  echo "[mobile-ux-v3-gate] ALL ACTIVE GATES PASSED"
  exit 0
fi

TEAMD_BIN="${TEAMD_BIN:-$REPO_ROOT/target/release/teamd}"
if [[ ! -x "$TEAMD_BIN" ]]; then
  echo "[mobile-ux-v3-gate] BLOCKED (exit 15): $TEAMD_BIN not built" >&2
  exit 15
fi

TMP_DIR="$(mktemp -d /tmp/peers-mob3-gate.XXXXXX)"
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

for _ in $(seq 1 40); do
  if curl -fsS "http://127.0.0.1:${GATE_PORT}/health" >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done
if ! curl -fsS "http://127.0.0.1:${GATE_PORT}/health" >/dev/null 2>&1; then
  echo "[mobile-ux-v3-gate] BLOCKED (exit 15): ephemeral teamd failed to start" >&2
  cat "$TMP_DIR/teamd.log" >&2 || true
  exit 15
fi

DB_BEFORE="$(python3 - "$TMP_DIR/gate.db" <<'PY'
import sqlite3, sys
con = sqlite3.connect(sys.argv[1])
schema = con.execute("SELECT name, sql FROM sqlite_master WHERE type='table' ORDER BY name").fetchall()
counts = {t: con.execute(f'SELECT count(*) FROM "{t}"').fetchone()[0] for t, _ in schema}
integrity = con.execute("PRAGMA integrity_check").fetchone()[0]
print(f"{integrity}|{len(schema)}|{counts}")
PY
)"

PROBE_ARGS=("http://127.0.0.1:${GATE_PORT}")
if [[ "$STRICT_V3" -eq 1 ]]; then
  PROBE_ARGS+=("--strict-v3")
fi
if [[ -n "$SHOTS_DIR" ]]; then
  PROBE_ARGS+=("--screenshots-dir" "$SHOTS_DIR")
fi
node "$REPO_ROOT/scripts/mobile_ux_v3_chrome_probe.mjs" "${PROBE_ARGS[@]}"

DB_AFTER="$(python3 - "$TMP_DIR/gate.db" <<'PY'
import sqlite3, sys
con = sqlite3.connect(sys.argv[1])
schema = con.execute("SELECT name, sql FROM sqlite_master WHERE type='table' ORDER BY name").fetchall()
counts = {t: con.execute(f'SELECT count(*) FROM "{t}"').fetchone()[0] for t, _ in schema}
integrity = con.execute("PRAGMA integrity_check").fetchone()[0]
print(f"{integrity}|{len(schema)}|{counts}")
PY
)"

if [[ "$DB_BEFORE" != "$DB_AFTER" ]]; then
  echo "[mobile-ux-v3-gate] BLOCKED (exit 15 — DB_MUTATION):" >&2
  echo "  BEFORE: $DB_BEFORE" >&2
  echo "  AFTER : $DB_AFTER" >&2
  exit 15
fi

echo "[mobile-ux-v3-gate] Gate 6/6 PASS: Mobile UX v3 Data-Area, Menu & Flow Chrome Probe (0 errors, DB untouched)"
echo "[mobile-ux-v3-gate] ALL 6 GATES PASSED ✅"
