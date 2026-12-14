#!/usr/bin/env bash
# Hard 6-Stage Mobile UI/UX Isolation Gate for peers-team (MOB-00)
# Physically blocks any change that touches DB, Rust crates, Cargo deps, frozen API contracts,
# introduces external CDNs / eval / PII / JS or shell syntax errors / broken doc links,
# regresses core/onboarding/mobile DOM hooks, violates mobile viewport/a11y static contracts,
# or causes Headless Chrome / SQLite DB integrity failures.
#
# Exit codes:
#   0  = Mobile UI/UX Isolation Gate PASS
#   10 = SCOPE_VIOLATION (DB / Rust crate / Cargo / non-mobile-UI file touched)
#   11 = API_CONTRACT_VIOLATION (invented/unknown /api/... route in web/team.html)
#   12 = SECURITY_SYNTAX_DOC_VIOLATION (CDN, eval, PII, JS/shell syntax, or broken relative doc link)
#   13 = CRITICAL_DOM_HOOK_REGRESSION (core / onboarding DOM ID or functional hook removed)
#   14 = MOBILE_STATIC_CONTRACT_VIOLATION (user-scalable=no zoom ban or invalid mobile contract)
#   15 = CHROME_OR_DB_GATE_FAILURE (console/page/request error, overflow, assertion failure, or DB mutation)

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

# Frozen pre-MOB baseline commit (override with --baseline <SHA>)
BASELINE_SHA="4846ef10d684ea1110e74ff77ee7b8aa880067a8"
SKIP_CHROME=0
STRICT_MOBILE=0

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
    --strict-mobile)
      STRICT_MOBILE=1
      shift
      ;;
    *)
      echo "Usage: $0 [--baseline <SHA>] [--skip-chrome] [--strict-mobile]" >&2
      exit 2
      ;;
  esac
done

echo "[mobile-ux-gate] baseline=$BASELINE_SHA strict_mobile=$STRICT_MOBILE"

# ---------------------------------------------------------------------------
# Gate 1: Strict File-Scope Isolation (ZERO DB / Rust / Cargo / Backend touches)
# ---------------------------------------------------------------------------
is_allowed_mob_path() {
  local p="$1"
  case "$p" in
    web/team.html|\
    TODO.md|\
    docs/mobile-ux-rounds.md|\
    scripts/mobile_ux_gate.sh|\
    scripts/mobile_ux_chrome_probe.mjs|\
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
  if ! is_allowed_mob_path "$f"; then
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
  echo "[mobile-ux-gate] BLOCKED (exit 10 — SCOPE_VIOLATION): DB/Rust/backend/disallowed files touched:" >&2
  printf '  - %s\n' "${VIOLATIONS[@]}" >&2
  exit 10
fi
echo "[mobile-ux-gate] Gate 1/6 PASS: strict zero-DB/zero-backend mobile UI scope"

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
    r"^/api/threads/[^/?]+(/(comments|resolve))?(\?.*|\$\{.*\})?$",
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
    print("[mobile-ux-gate] BLOCKED (exit 11 — API_CONTRACT_VIOLATION): unknown API routes:", file=sys.stderr)
    for b in bad:
        print(f"  - {b}", file=sys.stderr)
    sys.exit(11)
print(f"[mobile-ux-gate] Gate 2/6 PASS: all {len(raw_paths)} API references match frozen teamd contract")
PY

# ---------------------------------------------------------------------------
# Gate 3: Security, Zero-CDN, Zero-Eval, PII Hygiene, JS/Shell Syntax & Doc Links
# ---------------------------------------------------------------------------
python3 - <<'PY'
import glob, os, re, subprocess, sys, tempfile

html = open("web/team.html", encoding="utf-8").read()
if re.search(r"<script[^>]+src\s*=\s*['\"]?https?://", html, re.I) or re.search(r"<link[^>]+href\s*=\s*['\"]?https?://", html, re.I):
    print("[mobile-ux-gate] BLOCKED (exit 12): external CDN script/stylesheet in web/team.html", file=sys.stderr)
    sys.exit(12)
if re.search(r"\beval\s*\(|\bnew\s+Function\s*\(", html):
    print("[mobile-ux-gate] BLOCKED (exit 12): eval/new Function in web/team.html", file=sys.stderr)
    sys.exit(12)

scripts = re.findall(r"<script[^>]*>([\s\S]*?)</script>", html, re.I)
if not scripts:
    print("[mobile-ux-gate] BLOCKED (exit 12): missing <script> in web/team.html", file=sys.stderr)
    sys.exit(12)
with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False, encoding="utf-8") as tf:
    tf.write("\n;\n".join(scripts))
    js_path = tf.name
try:
    res = subprocess.run(["node", "--check", js_path], capture_output=True, text=True)
    if res.returncode != 0:
        print("[mobile-ux-gate] BLOCKED (exit 12 — JS_SYNTAX_ERROR):", file=sys.stderr)
        print(res.stderr, file=sys.stderr)
        sys.exit(12)
finally:
    os.unlink(js_path)

# Generic PII / local absolute path hygiene scan (no private literals embedded)
extra_deny = os.environ.get("MOB_GATE_EXTRA_DENY", "").strip()
pii_terms = [r"/Users/[A-Za-z0-9._-]+", r"@gmail\.com"]
if extra_deny:
    pii_terms.append(extra_deny)
pii_pat = re.compile("|".join(pii_terms), re.I)

scan_files = [
    "web/team.html",
    "docs/mobile-ux-rounds.md",
    "scripts/mobile_ux_chrome_probe.mjs",
]
pii_hits = []
for f in scan_files:
    if not os.path.isfile(f):
        continue
    txt = open(f, encoding="utf-8", errors="ignore").read()
    m = pii_pat.search(txt)
    if m:
        pii_hits.append((f, m.group(0)))
if pii_hits:
    print("[mobile-ux-gate] BLOCKED (exit 12 — PII_OR_PRIVATE_PATH):", file=sys.stderr)
    for f, hit in pii_hits:
        print(f"  - {f}: matched '{hit}'", file=sys.stderr)
    sys.exit(12)

# Shell syntax check on mobile_ux_gate.sh and existing gates
for sh in ["scripts/mobile_ux_gate.sh", "scripts/ui_ux_gate.sh", "scripts/onboarding_gate.sh"]:
    if os.path.isfile(sh):
        r = subprocess.run(["bash", "-n", sh], capture_output=True, text=True)
        if r.returncode != 0:
            print(f"[mobile-ux-gate] BLOCKED (exit 12 — BASH_SYNTAX_ERROR in {sh}):", file=sys.stderr)
            print(r.stderr, file=sys.stderr)
            sys.exit(12)

# Node syntax check on probe script
if os.path.isfile("scripts/mobile_ux_chrome_probe.mjs"):
    r = subprocess.run(["node", "--check", "scripts/mobile_ux_chrome_probe.mjs"], capture_output=True, text=True)
    if r.returncode != 0:
        print("[mobile-ux-gate] BLOCKED (exit 12 — PROBE_JS_SYNTAX_ERROR):", file=sys.stderr)
        print(r.stderr, file=sys.stderr)
        sys.exit(12)

# Relative markdown link integrity on docs/mobile-ux-rounds.md
if os.path.isfile("docs/mobile-ux-rounds.md"):
    raw = open("docs/mobile-ux-rounds.md", encoding="utf-8").read()
    no_code = re.sub(r"```[\s\S]*?```", "", raw)
    broken = []
    for target in re.findall(r"!?\[[^\]]*\]\(([^)]+)\)", no_code):
        target = target.strip().split()[0]
        if not target or target.startswith(("#", "http://", "https://", "mailto:", "ws://", "wss://")):
            continue
        path_only = target.split("#", 1)[0].split("?", 1)[0]
        if not path_only:
            continue
        resolved = os.path.normpath(os.path.join("docs", path_only))
        if not os.path.exists(resolved):
            broken.append((target, resolved))
    if broken:
        print("[mobile-ux-gate] BLOCKED (exit 12 — BROKEN_DOC_LINK):", file=sys.stderr)
        for tgt, res in broken:
            print(f"  - docs/mobile-ux-rounds.md: ({tgt}) -> missing {res}", file=sys.stderr)
        sys.exit(12)

print("[mobile-ux-gate] Gate 3/6 PASS: zero CDN/eval/PII, node --check & bash -n & links OK")
PY

# ---------------------------------------------------------------------------
# Gate 4: Critical Core + Onboarding DOM IDs & Hooks Guard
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
    'id="btnOpenOnboarding"',
    'id="btnOpenGuideModal"',
    'id="btnOpenOnboardingFooter"',
    'id="layoutModeSwitch"',
    'function renderOnboardingHome(',
    'function openAddDeviceModal(',
    'function consumeEnrollFragment(',
    'async function applyPendingEnroll(',
    'function startWakeWatch(',
    'function connectSse(',
    'async function checkAuth(',
    'async function api(',
    'async function refreshAll(',
    'function mountSvgPanZoom(',
    'function resetAllUiPrefs(',
]
missing = [t for t in REQUIRED_TOKENS if t not in html]
if missing:
    print("[mobile-ux-gate] BLOCKED (exit 13 — CRITICAL_DOM_HOOK_REGRESSION): missing hooks:", file=sys.stderr)
    for m in missing:
        print(f"  - {m}", file=sys.stderr)
    sys.exit(13)
print(f"[mobile-ux-gate] Gate 4/6 PASS: all {len(REQUIRED_TOKENS)} core & onboarding DOM hooks preserved")
PY

# ---------------------------------------------------------------------------
# Gate 5: Mobile Accessibility & Static Viewport / Motion Contract
# ---------------------------------------------------------------------------
STRICT_MOBILE="$STRICT_MOBILE" python3 - <<'PY'
import os, re, sys

html = open("web/team.html", encoding="utf-8").read()
strict = os.environ.get("STRICT_MOBILE") == "1"

# WCAG 1.4.4: NEVER disable pinch-zoom (user-scalable=no or maximum-scale=1)
vp_m = re.search(r'<meta[^>]+name=["\']viewport["\'][^>]*content=["\']([^"\']+)["\']', html, re.I)
if not vp_m:
    print("[mobile-ux-gate] BLOCKED (exit 14): missing <meta name=\"viewport\">", file=sys.stderr)
    sys.exit(14)
vp = vp_m.group(1).lower()
if "user-scalable=no" in vp or "user-scalable=0" in vp or re.search(r"maximum-scale\s*=\s*1(\.0+)?\b", vp):
    print(f"[mobile-ux-gate] BLOCKED (exit 14 — WCAG_ZOOM_BAN): viewport disables zoom: {vp}", file=sys.stderr)
    sys.exit(14)

if strict:
    required_mobile_tokens = [
        'viewport-fit=cover',
        '100dvh',
        'safe-area-inset-bottom',
        'id="mobBottomNav"',
        'id="mobFab"',
        'rel="manifest"',
        'prefers-reduced-motion',
    ]
    missing = [t for t in required_mobile_tokens if t not in html]
    if missing:
        print("[mobile-ux-gate] BLOCKED (exit 14 — MOBILE_CONTRACT_MISSING):", file=sys.stderr)
        for m in missing:
            print(f"  - {m}", file=sys.stderr)
        sys.exit(14)

print(f"[mobile-ux-gate] Gate 5/6 PASS: viewport WCAG-zoom safe (strict={strict})")
PY

# ---------------------------------------------------------------------------
# Gate 6: Ephemeral Isolated teamd + Headless Chrome Mobile Probe + DB Integrity
# ---------------------------------------------------------------------------
if [[ "$SKIP_CHROME" -eq 1 ]]; then
  echo "[mobile-ux-gate] Gate 6/6 SKIPPED (--skip-chrome)"
  echo "[mobile-ux-gate] ALL ACTIVE GATES PASSED"
  exit 0
fi

TEAMD_BIN="${TEAMD_BIN:-$REPO_ROOT/target/release/teamd}"
if [[ ! -x "$TEAMD_BIN" ]]; then
  echo "[mobile-ux-gate] BLOCKED (exit 15): $TEAMD_BIN not built" >&2
  exit 15
fi

TMP_DIR="$(mktemp -d /tmp/peers-mob-gate.XXXXXX)"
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
  echo "[mobile-ux-gate] BLOCKED (exit 15): ephemeral teamd failed to start" >&2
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
if [[ "$STRICT_MOBILE" -eq 1 ]]; then
  PROBE_ARGS+=("--strict-mobile")
fi
node "$REPO_ROOT/scripts/mobile_ux_chrome_probe.mjs" "${PROBE_ARGS[@]}"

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
  echo "[mobile-ux-gate] BLOCKED (exit 15 — DB_MUTATION_DURING_MOBILE_PROBE):" >&2
  echo "  BEFORE: $DB_BEFORE" >&2
  echo "  AFTER : $DB_AFTER" >&2
  exit 15
fi

echo "[mobile-ux-gate] Gate 6/6 PASS: Headless Chrome Mobile Probe (0 errors, DB 100% untouched)"
echo "[mobile-ux-gate] ALL 6 GATES PASSED ✅"
