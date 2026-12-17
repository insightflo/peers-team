#!/usr/bin/env bash
# Hard 6-Stage UX & Intuitiveness (6 Pain Points) Full-Stack Isolation Gate (UXI-00)
#
# Exit codes:
#   0  = UXI Gate PASS
#   10 = SCOPE_VIOLATION (frozen formal-invariant / relay / reporter / CI / disallowed path touched)
#   11 = RUST_OR_MIGRATION_TEST_FAILURE (cargo test --workspace failed)
#   12 = SECURITY_SYNTAX_DOC_VIOLATION (CDN, eval, PII, JS/Bash syntax, broken doc links,
#        web/team.html ↔ web/src/ assembly sync)
#   13 = CRITICAL_DOM_HOOK_REGRESSION (core / onboarding / mobile / BB hooks removed)
#   14 = LIVE_API_CONTRACT_FAILURE (new/enriched API contract smoke failed)
#   15 = CHROME_UXI_PROBE_OR_LEAK_FAILURE (errors, overflow, 6-pain-point UI failure, or Chrome clone leak)

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

BASELINE_SHA="b25498ab89eacaec4f556d5868f9fdd4c358eda0"
SKIP_CHROME=0
SKIP_CARGO=0
STRICT_UXI=0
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
    --skip-cargo)
      SKIP_CARGO=1
      shift
      ;;
    --strict-uxi)
      STRICT_UXI=1
      shift
      ;;
    --screenshots-dir)
      SHOTS_DIR="$2"
      shift 2
      ;;
    *)
      echo "Usage: $0 [--baseline <SHA>] [--skip-chrome] [--skip-cargo] [--strict-uxi] [--screenshots-dir <DIR>]" >&2
      exit 2
      ;;
  esac
done

echo "[uxi-gate] baseline=$BASELINE_SHA strict_uxi=$STRICT_UXI"

# ---------------------------------------------------------------------------
# Gate 1: Strict Scope Isolation (Frozen Invariants, Relay, Reporter, CI untouched)
# ---------------------------------------------------------------------------
is_allowed_uxi_path() {
  local p="$1"
  case "$p" in
    crates/teamd-core/*|\
    crates/teamd/*|\
    web/team.html|\
    web/src/*|\
    scripts/build_team_html.py|\
    TODO.md|\
    docs/ux-intuitiveness-benchmark.md|\
    scripts/uxi_gate.sh|\
    scripts/uxi_chrome_probe.mjs|\
    scripts/mobile_ux_v3_gate.sh|\
    scripts/mobile_ux_v2_gate.sh|\
    scripts/mobile_ux_gate.sh|\
    scripts/ui_ux_gate.sh|\
    scripts/onboarding_gate.sh|\
    .herdr/*)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

if ! git cat-file -e "${BASELINE_SHA}^{commit}" 2>/dev/null; then
  echo "[uxi-gate] BLOCKED (exit 10 — INVALID_BASELINE_SHA): $BASELINE_SHA not found in git objects" >&2
  exit 10
fi

VIOLATIONS=()
while IFS= read -r f; do
  [[ -z "$f" ]] && continue
  if ! is_allowed_uxi_path "$f"; then
    VIOLATIONS+=("$f")
  fi
done < <(
  {
    git diff --name-only "$BASELINE_SHA" 2>/dev/null
    git diff --cached --name-only 2>/dev/null || true
    git ls-files --others --exclude-standard 2>/dev/null || true
  } | sort -u
)

if [[ ${#VIOLATIONS[@]} -gt 0 ]]; then
  echo "[uxi-gate] BLOCKED (exit 10 — SCOPE_VIOLATION): frozen/disallowed files touched:" >&2
  printf '  - %s\n' "${VIOLATIONS[@]}" >&2
  exit 10
fi
echo "[uxi-gate] Gate 1/6 PASS: strict UXI scope (frozen invariant/relay/reporter crates untouched)"

# ---------------------------------------------------------------------------
# Gate 2: Rust Workspace Tests (including legacy DB migration & new API tests)
# ---------------------------------------------------------------------------
if [[ "$SKIP_CARGO" -eq 1 ]]; then
  echo "[uxi-gate] Gate 2/6 SKIPPED (--skip-cargo)"
else
  if ! RUSTFLAGS="-D warnings" cargo test --workspace --quiet; then
    echo "[uxi-gate] BLOCKED (exit 11 — RUST_OR_MIGRATION_TEST_FAILURE)" >&2
    exit 11
  fi
  echo "[uxi-gate] Gate 2/6 PASS: RUSTFLAGS=-D warnings cargo test --workspace green"
fi

# ---------------------------------------------------------------------------
# Gate 3: Security, Zero-CDN, Zero-Eval, PII Hygiene, JS/Shell Syntax & Links
#         + web/team.html ↔ web/src/ byte-exact assembly sync (MOD-01)
# ---------------------------------------------------------------------------
if ! BUILD_TEAM_HTML_CHECK_OUT="$(python3 scripts/build_team_html.py --check 2>&1)"; then
  echo "$BUILD_TEAM_HTML_CHECK_OUT" >&2
  echo "[uxi-gate] BLOCKED (exit 12 — TEAM_HTML_OUT_OF_SYNC): web/team.html is out of sync with web/src/ parts. Run: python3 scripts/build_team_html.py" >&2
  exit 12
fi
echo "[uxi-gate] team.html ↔ web/src/ byte-exact assembly sync OK"

python3 - <<'PY'
import os, re, subprocess, sys, tempfile

html = open("web/team.html", encoding="utf-8").read()
if re.search(r"<script[^>]+src\s*=\s*['\"]?https?://", html, re.I) or re.search(r"<link[^>]+href\s*=\s*['\"]?https?://", html, re.I):
    print("[uxi-gate] BLOCKED (exit 12): external CDN in web/team.html", file=sys.stderr)
    sys.exit(12)
if re.search(r"\beval\s*\(|\bnew\s+Function\s*\(", html):
    print("[uxi-gate] BLOCKED (exit 12): eval/new Function in web/team.html", file=sys.stderr)
    sys.exit(12)

scripts = re.findall(r"<script[^>]*>([\s\S]*?)</script>", html, re.I)
if not scripts:
    print("[uxi-gate] BLOCKED (exit 12): missing <script>", file=sys.stderr)
    sys.exit(12)
with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False, encoding="utf-8") as tf:
    tf.write("\n;\n".join(scripts))
    js_path = tf.name
try:
    res = subprocess.run(["node", "--check", js_path], capture_output=True, text=True)
    if res.returncode != 0:
        print("[uxi-gate] BLOCKED (exit 12 — JS_SYNTAX_ERROR):", file=sys.stderr)
        print(res.stderr, file=sys.stderr)
        sys.exit(12)
finally:
    os.unlink(js_path)

pii_pat = re.compile(r"/Users/[A-Za-z0-9._-]+|@gmail\.com", re.I)
for f in ["web/team.html", "docs/ux-intuitiveness-benchmark.md", "scripts/uxi_chrome_probe.mjs"]:
    if not os.path.isfile(f):
        continue
    m = pii_pat.search(open(f, encoding="utf-8", errors="ignore").read())
    if m:
        print(f"[uxi-gate] BLOCKED (exit 12 — PII): {f} matched '{m.group(0)}'", file=sys.stderr)
        sys.exit(12)

for sh in ["scripts/uxi_gate.sh", "scripts/mobile_ux_v3_gate.sh"]:
    if os.path.isfile(sh):
        r = subprocess.run(["bash", "-n", sh], capture_output=True, text=True)
        if r.returncode != 0:
            print(f"[uxi-gate] BLOCKED (exit 12 — BASH_SYNTAX_ERROR in {sh}):", file=sys.stderr)
            print(r.stderr, file=sys.stderr)
            sys.exit(12)

if os.path.isfile("scripts/uxi_chrome_probe.mjs"):
    r = subprocess.run(["node", "--check", "scripts/uxi_chrome_probe.mjs"], capture_output=True, text=True)
    if r.returncode != 0:
        print("[uxi-gate] BLOCKED (exit 12 — PROBE_JS_SYNTAX_ERROR):", file=sys.stderr)
        print(r.stderr, file=sys.stderr)
        sys.exit(12)

if os.path.isfile("docs/ux-intuitiveness-benchmark.md"):
    raw = open("docs/ux-intuitiveness-benchmark.md", encoding="utf-8").read()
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
            print(f"[uxi-gate] BLOCKED (exit 12 — BROKEN_DOC_LINK): ({target}) -> {resolved}", file=sys.stderr)
            sys.exit(12)

print("[uxi-gate] Gate 3/6 PASS: security/PII/syntax/links clean")
PY

# ---------------------------------------------------------------------------
# Gate 4: Critical Core + Onboarding + Mobile v1/v2/v3 + UXI Static Contract
# ---------------------------------------------------------------------------
STRICT_UXI="$STRICT_UXI" python3 - <<'PY'
import os, sys

html = open("web/team.html", encoding="utf-8").read()
strict = os.environ.get("STRICT_UXI") == "1"

REQUIRED_TOKENS = [
    'id="authOverlay"', 'id="authLoginForm"', 'id="modalBackdrop"',
    'id="topApiChip"', 'id="topAlertChip"', 'id="inspBody"', 'id="inspQuickForm"',
    'id="bottomSseStatus"', 'id="tabOnbMcp"', 'id="tabOnbInstaller"',
    'id="btnOpenOnboarding"', 'id="btnOpenGuideModal"', 'id="layoutModeSwitch"',
    'id="mobBottomNav"', 'id="mobFab"', 'id="mobFabMenu"', 'id="mobMoreSheet"',
    'id="mobInboxSheet"', 'id="mobReturnPill"', 'mob-more-adv',
    'mob-room-meta-acc', 'mob-edit-disclosure',
]
missing = [t for t in REQUIRED_TOKENS if t not in html]
if missing:
    print("[uxi-gate] BLOCKED (exit 13 — CRITICAL_DOM_HOOK_REGRESSION):", file=sys.stderr)
    for m in missing:
        print(f"  - {m}", file=sys.stderr)
    sys.exit(13)

if strict:
    UXI_TOKENS = [
        'taskWorklogForm',
        'taskUnifiedTimeline',
        'thr-tldr-card',
        'uxi-proj-roster',
        'uxi-pr-brief',
        'uxi-branch-commits',
    ]
    missing_uxi = [t for t in UXI_TOKENS if t not in html]
    if missing_uxi:
        print("[uxi-gate] BLOCKED (exit 13 — MISSING_UXI_CONTRACT):", file=sys.stderr)
        for m in missing_uxi:
            print(f"  - {m}", file=sys.stderr)
        sys.exit(13)

print(f"[uxi-gate] Gate 4/6 PASS: core/mobile/v3 hooks preserved (strict={strict})")
PY

# ---------------------------------------------------------------------------
# Gates 5 & 6: Ephemeral teamd + Live API Contract Smoke + Headless Chrome 6-Pain-Point Probe
# ---------------------------------------------------------------------------
if [[ "$SKIP_CHROME" -eq 1 ]]; then
  echo "[uxi-gate] Gates 5-6/6 SKIPPED (--skip-chrome)"
  echo "[uxi-gate] ALL ACTIVE GATES PASSED"
  exit 0
fi

TEAMD_BIN="${TEAMD_BIN:-$REPO_ROOT/target/release/teamd}"
if [[ ! -x "$TEAMD_BIN" ]]; then
  echo "[uxi-gate] Building release teamd binary..."
  cargo build --release -p teamd --quiet
fi

TMP_DIR="$(mktemp -d /tmp/peers-uxi-gate.XXXXXX)"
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
  echo "[uxi-gate] BLOCKED (exit 14): ephemeral teamd failed to start" >&2
  cat "$TMP_DIR/teamd.log" >&2 || true
  exit 14
fi

# Gate 5: Live API Contract Smoke for 6 Pain Points
STRICT_UXI="$STRICT_UXI" BASE_URL="http://127.0.0.1:${GATE_PORT}" python3 - <<'PY'
import json, os, sys, urllib.request

base = os.environ["BASE_URL"]
strict = os.environ.get("STRICT_UXI") == "1"

def get_json(path):
    with urllib.request.urlopen(base + path, timeout=10) as r:
        return json.loads(r.read().decode("utf-8"))

def post_json(path, payload):
    req = urllib.request.Request(
        base + path,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=10) as r:
        return json.loads(r.read().decode("utf-8"))

projects = get_json("/api/projects").get("projects", [])
assert len(projects) >= 1, "seeded projects missing"
pid = projects[0]["project_id"]

tasks = get_json(f"/api/tasks?project_id={pid}").get("tasks", [])
areas = get_json(f"/api/areas?project_id={pid}").get("areas", [])
inflight = get_json(f"/api/inflight?project_id={pid}")
devices_scoped = get_json(f"/api/devices?project_id={pid}")

if strict:
    # 1 & 2: Task description, spec, issue, acceptance_criteria, worklog persistence
    assert any(t.get("description") for t in tasks), "strict: tasks must carry description"
    assert any(t.get("spec_path") or t.get("spec_url") for t in tasks), "strict: tasks must carry spec_path/spec_url"
    assert any(t.get("issue_number") or t.get("issue_url") for t in tasks), "strict: tasks must carry issue_number/issue_url"
    assert any(isinstance(t.get("acceptance_criteria"), list) and len(t["acceptance_criteria"]) > 0 for t in tasks), "strict: tasks must carry acceptance_criteria"
    # Test adding a worklog entry via API
    tid = tasks[0]["task_id"]
    res = post_json(f"/api/tasks/{tid}/comments", {"author": "uxi-gate", "body": "게이트 작업 이력 점검", "entry_kind": "worklog"})
    assert res.get("comment") or res.get("ok"), f"strict: worklog post failed: {res}"
    # 3: Area recent_commits
    assert any(isinstance(a.get("recent_commits"), list) and len(a["recent_commits"]) > 0 for a in areas), "strict: areas must carry recent_commits"
    # 4: Inflight PR summary, files, checks, and action-first ordering
    sections = inflight.get("sections", [])
    non_empty_keys = [s["key"] for s in sections if s.get("items")]
    assert non_empty_keys and non_empty_keys[0] in ("failing", "need_you", "review"), f"strict: inflight must sort failing/need_you first, got {non_empty_keys}"
    all_items = [it for s in sections for it in s.get("items", [])]
    assert any(it.get("pr_summary") for it in all_items), "strict: inflight items must carry pr_summary"
    assert any(isinstance(it.get("pr_files"), list) and len(it["pr_files"]) > 0 for it in all_items), "strict: inflight items must carry pr_files"
    assert any(isinstance(it.get("ci_checks"), list) and len(it["ci_checks"]) > 0 for it in all_items), "strict: inflight items must carry ci_checks"
    # 6: Project-scoped devices & participants
    parts = devices_scoped.get("project_participants", [])
    assert isinstance(parts, list) and len(parts) > 0, "strict: /api/devices?project_id= must return project_participants"
    assert any("owned_areas" in p and "active_tasks" in p for p in parts), "strict: project_participants must include owned_areas & active_tasks"
    pm = get_json(f"/api/projects/{pid}/members")
    assert "members" in pm, "strict: /api/projects/{id}/members endpoint missing"

print(f"[uxi-gate] Gate 5/6 PASS: live API contract smoke OK (strict={strict}, projects={len(projects)}, tasks={len(tasks)}, areas={len(areas)})")
PY

# Gate 6: Headless Chrome 6-Pain-Point Interactive Probe (Desktop + Mobile)
PROBE_ARGS=("http://127.0.0.1:${GATE_PORT}")
if [[ "$STRICT_UXI" -eq 1 ]]; then
  PROBE_ARGS+=("--strict-uxi")
fi
if [[ -n "$SHOTS_DIR" ]]; then
  PROBE_ARGS+=("--screenshots-dir" "$SHOTS_DIR")
fi
node "$REPO_ROOT/scripts/uxi_chrome_probe.mjs" "${PROBE_ARGS[@]}"

echo "[uxi-gate] Gate 6/6 PASS: Headless Chrome 6-Pain-Point Interactive Probe (0 errors, NEW_LEAKS=0)"
echo "[uxi-gate] ALL 6 GATES PASSED ✅"
