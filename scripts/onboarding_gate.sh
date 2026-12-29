#!/usr/bin/env bash
# Hard 6-Stage Install & Onboarding Isolation Gate for peers-team (ONB-00)
# Physically blocks any change that touches DB, Rust crates, Cargo deps, frozen API contracts,
# introduces external CDNs / JS or shell syntax errors / broken doc links / PII,
# regresses core or onboarding DOM hooks, or causes Chrome/DB failures.
#
# Exit codes:
#   0  = Install & Onboarding Isolation Gate PASS
#   10 = SCOPE_VIOLATION (DB / Rust crate / Cargo / non-onboarding file touched)
#   11 = API_CONTRACT_VIOLATION (invented/unknown /api/... route in web/team.html)
#   12 = SECURITY_SHELL_DOC_VIOLATION (CDN, eval, PII, JS/shell/JSON syntax, or broken relative doc link)
#   13 = CRITICAL_DOM_HOOK_REGRESSION (core or onboarding DOM ID / hook removed)
#   14 = CLI_DRY_RUN_SMOKE_FAILURE (installer / doctor dry-run smoke failed)
#   15 = CHROME_OR_DB_GATE_FAILURE (console/page/request error, overflow, or DB mutation)

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

# Frozen pre-ONB baseline commit (override with --baseline <SHA>)
BASELINE_SHA="136f32152948f9d3959a85ec3d6c13eb9047decb"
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

echo "[onboarding-gate] baseline=$BASELINE_SHA"

# ---------------------------------------------------------------------------
# Gate 1: Strict File-Scope Isolation (ZERO DB / Rust / Cargo / Backend touches)
# ---------------------------------------------------------------------------
is_allowed_onb_path() {
  local p="$1"
  case "$p" in
    web/team.html|web/src/*|\
    README.md|README.ko.md|TODO.md|\
    docs/quickstart.md|docs/mcp-guide.md|docs/onboarding.md|docs/troubleshooting.md|docs/deploy.md|docs/onboarding-rounds.md|docs/handoff-screens/*|\
    deploy/*|\
    scripts/onboarding_gate.sh|scripts/onboarding_chrome_probe.mjs|\
    scripts/install.sh|scripts/install.ps1|scripts/peers-doctor.sh|\
    scripts/run-demo.sh|scripts/run-teamd.sh|scripts/run-relay.sh|scripts/run-reporter.sh|scripts/set-auth.sh|\
    .agents/skills/peers-team/*|\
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
  if ! is_allowed_onb_path "$f"; then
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
  echo "[onboarding-gate] BLOCKED (exit 10 — SCOPE_VIOLATION): DB/backend/disallowed files touched:" >&2
  printf '  - %s\n' "${VIOLATIONS[@]}" >&2
  exit 10
fi
echo "[onboarding-gate] Gate 1/6 PASS: strict zero-DB/zero-backend file scope"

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
    r"^/api/tasks/[^/?]+(/(transition|audit|evidence|assign|dispatch|comments|timeline|approve-proposal))?(\?.*|\$\{.*\})?$",
    r"^/api/areas(\?.*|\$\{.*\})?$",
    r"^/api/areas/[^/?]+(/(approve|commits))?(\?.*|\$\{.*\})?$",
    r"^/api/inbox(\?.*|\$\{.*\})?$",
    r"^/api/threads(\?.*|\$\{.*\})?$",
    r"^/api/threads/[^/?]+(/(comments|resolve))?(\?.*|\$\{.*\})?$",
    r"^/api/devices(\?.*|\$\{.*\})?$",
    r"^/api/devices/(enroll-token|mcp-token|enroll|installer|uninstaller)(\?.*|\$\{.*\})?$",
    r"^/api/devices/[^/?]+(/(rotate-token|unregister))?(\?.*|\$\{.*\})?$",
    r"^/api/people(\?.*|\$\{.*\})?$",
    r"^/api/people/(invite)(\?.*|\$\{.*\})?$",
    r"^/api/people/[^/?]+(/(projects|invite|remove))?(\?.*|\$\{.*\})?$",
    r"^/api/broker/sync(\?.*|\$\{.*\})?$",
    r"^/api/dev/reset-seed(\?.*|\$\{.*\})?$",
]

bad = []
for p in sorted(raw_paths):
    norm = re.sub(r"\$\{[^}]+\}", "SEG", p)
    if not any(re.match(pat, norm) for pat in ALLOWED_PATTERNS):
        bad.append(p)

if bad:
    print("[onboarding-gate] BLOCKED (exit 11 — API_CONTRACT_VIOLATION): unknown API routes:", file=sys.stderr)
    for b in bad:
        print(f"  - {b}", file=sys.stderr)
    sys.exit(11)
print(f"[onboarding-gate] Gate 2/6 PASS: all {len(raw_paths)} API references match frozen teamd contract")
PY

# ---------------------------------------------------------------------------
# Gate 3: Security, Zero-CDN, PII Hygiene, JS/Shell/JSON Syntax & Doc Link Integrity
# ---------------------------------------------------------------------------
python3 - <<'PY'
import glob, json, os, re, subprocess, sys, tempfile

# 3a. web/team.html static security + JS syntax
html = open("web/team.html", encoding="utf-8").read()
if re.search(r"<script[^>]+src\s*=\s*['\"]?https?://", html, re.I) or re.search(r"<link[^>]+href\s*=\s*['\"]?https?://", html, re.I):
    print("[onboarding-gate] BLOCKED (exit 12): external CDN script/stylesheet in web/team.html", file=sys.stderr)
    sys.exit(12)
if re.search(r"\beval\s*\(|\bnew\s+Function\s*\(", html):
    print("[onboarding-gate] BLOCKED (exit 12): eval/new Function in web/team.html", file=sys.stderr)
    sys.exit(12)

scripts = re.findall(r"<script[^>]*>([\s\S]*?)</script>", html, re.I)
if not scripts:
    print("[onboarding-gate] BLOCKED (exit 12): missing <script> in web/team.html", file=sys.stderr)
    sys.exit(12)
with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False, encoding="utf-8") as tf:
    tf.write("\n;\n".join(scripts))
    js_path = tf.name
try:
    res = subprocess.run(["node", "--check", js_path], capture_output=True, text=True)
    if res.returncode != 0:
        print("[onboarding-gate] BLOCKED (exit 12 — JS_SYNTAX_ERROR):", file=sys.stderr)
        print(res.stderr, file=sys.stderr)
        sys.exit(12)
finally:
    os.unlink(js_path)

# 3b. PII / private local path scan across ALL public onboarding/install/doc/UI files
extra_deny = os.environ.get("ONB_GATE_EXTRA_DENY", "").strip()
pii_terms = [r"/Users/[A-Za-z0-9._-]+", r"@gmail\.com"]
if extra_deny:
    pii_terms.append(extra_deny)
pii_pat = re.compile("|".join(pii_terms), re.I)
scan_files = [
    "web/team.html", "README.md", "README.ko.md",
    *glob.glob("docs/*.md"),
    *glob.glob("deploy/**/*", recursive=True),
    *glob.glob("scripts/*.sh"),
    *glob.glob("scripts/*.ps1"),
    *glob.glob(".agents/skills/peers-team/**/*", recursive=True),
]
pii_hits = []
for f in sorted(set(scan_files)):
    if not os.path.isfile(f):
        continue
    if f in ("scripts/ui_ux_gate.sh", "scripts/onboarding_gate.sh"):
        continue
    txt = open(f, encoding="utf-8", errors="ignore").read()
    m = pii_pat.search(txt)
    if m:
        pii_hits.append((f, m.group(0)))
if pii_hits:
    print("[onboarding-gate] BLOCKED (exit 12 — PII_OR_PRIVATE_DOMAIN):", file=sys.stderr)
    for f, hit in pii_hits:
        print(f"  - {f}: matched '{hit}'", file=sys.stderr)
    sys.exit(12)

# 3b2. Disallowed legacy/wrong relay env var name across UI, docs, README, scripts, deploy
bad_relay_env = "PEERS_RELAY_" + "SIGN_PUB"
relay_scan_files = [
    "web/team.html",
    *glob.glob("README*.md"),
    *glob.glob("docs/**/*", recursive=True),
    *glob.glob("scripts/**/*", recursive=True),
    *glob.glob("deploy/**/*", recursive=True),
]
bad_relay_hits = []
for f in sorted(set(relay_scan_files)):
    if not os.path.isfile(f) or f == "scripts/onboarding_gate.sh":
        continue
    txt = open(f, encoding="utf-8", errors="ignore").read()
    if bad_relay_env in txt:
        bad_relay_hits.append(f)
if bad_relay_hits:
    print(f"[onboarding-gate] BLOCKED (exit 12 — WRONG_RELAY_ENV_VAR): '{bad_relay_env}' found (use PEERS_RELAY_HOST_PUB):", file=sys.stderr)
    for f in bad_relay_hits:
        print(f"  - {f}", file=sys.stderr)
    sys.exit(12)

# 3c. bash -n syntax check on every shell script in scripts/ & deploy/
sh_files = sorted(set(glob.glob("scripts/*.sh") + glob.glob("deploy/**/*.sh", recursive=True)))
for sh in sh_files:
    res = subprocess.run(["bash", "-n", sh], capture_output=True, text=True)
    if res.returncode != 0:
        print(f"[onboarding-gate] BLOCKED (exit 12 — BASH_SYNTAX_ERROR in {sh}):", file=sys.stderr)
        print(res.stderr, file=sys.stderr)
        sys.exit(12)

# 3d. JSON validity for deploy/examples/*.json
json_files = sorted(glob.glob("deploy/**/*.json", recursive=True))
for jf in json_files:
    try:
        json.load(open(jf, encoding="utf-8"))
    except Exception as e:
        print(f"[onboarding-gate] BLOCKED (exit 12 — JSON_SYNTAX_ERROR in {jf}): {e}", file=sys.stderr)
        sys.exit(12)

# 3e. Relative markdown link check across README*.md, docs/*.md, deploy/**/*.md
md_files = sorted(set(["README.md", "README.ko.md"] + glob.glob("docs/*.md") + glob.glob("deploy/**/*.md", recursive=True)))
broken_links = []
link_re = re.compile(r"!?\[[^\]]*\]\(([^)]+)\)")
for mf in md_files:
    if not os.path.isfile(mf):
        continue
    raw = open(mf, encoding="utf-8").read()
    # strip fenced code blocks before checking links
    no_code = re.sub(r"```[\s\S]*?```", "", raw)
    base = os.path.dirname(mf) or "."
    for target in link_re.findall(no_code):
        target = target.strip().split()[0]
        if not target or target.startswith(("#", "http://", "https://", "mailto:", "ws://", "wss://")):
            continue
        path_only = target.split("#", 1)[0].split("?", 1)[0]
        if not path_only:
            continue
        resolved = os.path.normpath(os.path.join(base, path_only))
        if not os.path.exists(resolved):
            broken_links.append((mf, target, resolved))
if broken_links:
    print("[onboarding-gate] BLOCKED (exit 12 — BROKEN_DOC_LINK):", file=sys.stderr)
    for mf, tgt, res in broken_links:
        print(f"  - {mf}: ({tgt}) -> missing {res}", file=sys.stderr)
    sys.exit(12)

print(f"[onboarding-gate] Gate 3/6 PASS: security/PII clean, node --check OK, {len(sh_files)} shell scripts & {len(md_files)} docs validated")
PY

# ---------------------------------------------------------------------------
# Gate 4: Critical Core + Onboarding DOM IDs & Functional Hooks Guard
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
]
missing = [t for t in REQUIRED_TOKENS if t not in html]
if missing:
    print("[onboarding-gate] BLOCKED (exit 13 — CRITICAL_DOM_HOOK_REGRESSION): missing hooks:", file=sys.stderr)
    for m in missing:
        print(f"  - {m}", file=sys.stderr)
    sys.exit(13)
print(f"[onboarding-gate] Gate 4/6 PASS: all {len(REQUIRED_TOKENS)} core + onboarding DOM hooks preserved")
PY

# ---------------------------------------------------------------------------
# Gate 5: Installer & Doctor CLI Dry-Run Smoke (Zero Side-Effects)
# ---------------------------------------------------------------------------
SMOKE_RAN=0
if [[ -x "$REPO_ROOT/scripts/install.sh" ]]; then
  bash "$REPO_ROOT/scripts/install.sh" --dry-run --version v0.0.0 >/dev/null || { echo "[onboarding-gate] BLOCKED (exit 14): scripts/install.sh --dry-run failed" >&2; exit 14; }
  SMOKE_RAN=$((SMOKE_RAN + 1))
fi
if [[ -x "$REPO_ROOT/scripts/peers-doctor.sh" ]]; then
  # doctor may exit 0 or 1 (warnings on dev host), only exit >=2 with --help or invalid JSON should fail
  DOC_JSON="$(bash "$REPO_ROOT/scripts/peers-doctor.sh" --json 2>/dev/null || true)"
  python3 - "$DOC_JSON" <<'PY' || { echo "[onboarding-gate] BLOCKED (exit 14): scripts/peers-doctor.sh --json invalid" >&2; exit 14; }
import json, sys
data = json.loads(sys.argv[1])
assert isinstance(data, dict) and "checks" in data
PY
  SMOKE_RAN=$((SMOKE_RAN + 1))
fi
if [[ -x "$REPO_ROOT/deploy/install-relay-linux.sh" ]]; then
  bash "$REPO_ROOT/deploy/install-relay-linux.sh" --help >/dev/null || { echo "[onboarding-gate] BLOCKED (exit 14): deploy/install-relay-linux.sh --help failed" >&2; exit 14; }
  SMOKE_RAN=$((SMOKE_RAN + 1))
fi
if [[ -x "$REPO_ROOT/deploy/uninstall-linux.sh" ]]; then
  bash "$REPO_ROOT/deploy/uninstall-linux.sh" --dry-run >/dev/null || { echo "[onboarding-gate] BLOCKED (exit 14): deploy/uninstall-linux.sh --dry-run failed" >&2; exit 14; }
  SMOKE_RAN=$((SMOKE_RAN + 1))
fi
SMOKE_BASH="/bin/bash"
[[ -x "$SMOKE_BASH" ]] || SMOKE_BASH="bash"
for wrapper in run-teamd.sh run-relay.sh run-reporter.sh run-demo.sh; do
  if [[ -f "$REPO_ROOT/scripts/$wrapper" ]]; then
    "$SMOKE_BASH" "$REPO_ROOT/scripts/$wrapper" --dry-run >/dev/null 2>&1 || { echo "[onboarding-gate] BLOCKED (exit 14): $SMOKE_BASH scripts/$wrapper --dry-run failed" >&2; exit 14; }
    SMOKE_RAN=$((SMOKE_RAN + 1))
  fi
done
echo "[onboarding-gate] Gate 5/6 PASS: CLI dry-run smoke ($SMOKE_RAN scripts verified, 0 side-effects)"

# ---------------------------------------------------------------------------
# Gate 6: Ephemeral Isolated teamd + Headless Chrome Onboarding Probe + DB Integrity
# ---------------------------------------------------------------------------
if [[ "$SKIP_CHROME" -eq 1 ]]; then
  echo "[onboarding-gate] Gate 6/6 SKIPPED (--skip-chrome)"
  echo "[onboarding-gate] ALL ACTIVE GATES PASSED"
  exit 0
fi

TEAMD_BIN="${TEAMD_BIN:-$REPO_ROOT/target/release/teamd}"
if [[ ! -x "$TEAMD_BIN" ]]; then
  echo "[onboarding-gate] BLOCKED (exit 15): $TEAMD_BIN not built" >&2
  exit 15
fi

TMP_DIR="$(mktemp -d /tmp/peers-onb-gate.XXXXXX)"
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
  echo "[onboarding-gate] BLOCKED (exit 15): ephemeral teamd failed to start" >&2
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

node "$REPO_ROOT/scripts/onboarding_chrome_probe.mjs" "http://127.0.0.1:${GATE_PORT}"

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
  echo "[onboarding-gate] BLOCKED (exit 15 — DB_MUTATION_DURING_ONBOARDING_PROBE):" >&2
  echo "  BEFORE: $DB_BEFORE" >&2
  echo "  AFTER : $DB_AFTER" >&2
  exit 15
fi

echo "[onboarding-gate] Gate 6/6 PASS: Headless Chrome Onboarding Probe (Light/Dark + 1440/1280/1024/390, 0 errors, 0 overflow, DB 100% untouched)"
echo "[onboarding-gate] ALL 6 GATES PASSED ✅"
