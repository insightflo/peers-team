# UX & Intuitiveness Benchmark Report (`UXI-00` ~ `UXI-R10`)

> **Baseline Commit**: `b25498a` · **Program**: `/ten-round-gate` Usability, Intuitiveness & Contextual Depth (10 Rounds × 10 Items = 100 Items)
> **Hard Gate**: [`scripts/uxi_gate.sh`](../scripts/uxi_gate.sh) · [`scripts/uxi_chrome_probe.mjs`](../scripts/uxi_chrome_probe.mjs) · **Roadmap**: [`TODO.md`](../TODO.md)

---

## 1. Executive Diagnosis — Why Clean Layouts Still Felt Unintuitive

Previous rounds (`MOB-R01..R10`, `MOB2-R01..R11`, `MOB3-R01..R10`) solved **layout cleanliness, touch ergonomics, overflow, and vertical space**. However, direct product review uncovered **6 structural usability & context gaps** where a user still had to guess *what an item means* and *where to look next*:

| # | User Pain Point | Root Cause Found in `peers-team` (`b25498a`) | OSS Benchmark Pattern Adopted |
|---|---|---|---|
| **1** | **WBS에서 작업 상세·관련 설계·이슈 확인 불가** | `tasks` SQLite 테이블에 `description`, `spec_url/spec_path`, `issue_url/issue_number`, `acceptance_criteria` 컬럼 자체가 없음. WBS 행에 메타 신호도 부재. | **Linear / Plane / Huly**: Split/Slide-over Task Detail Drawer with inline Markdown description, Linked Design Docs, Linked GitHub Issues, Checkable Acceptance Criteria, and inline row badges (`📄 설계`, `#이슈`, `✓ 2/4`). |
| **2** | **할일 보드 세부 이력 등록 불가·내역 파악 불가** | `task_comments`/`task_audit`/`evidence` 테이블은 있으나 UI에서 작업 이력(worklog)·설계/이슈 연결·체크리스트를 등록/필터링하는 통합 타임라인 부재. 카드에 `"미배정 · 미할당"` 중복·`[이동 ⇄]` 모호 라벨. | **Linear / Plane Activity Stream**: Unified chronological timeline separating rich human worklog/comments from muted 1-line Korean state-transition micro-copy, filterable (`전체/이력·댓글/상태 변경/검증`) + inline worklog composer (`작업 이력/코멘트/차단 사유/결정 메모`). |
| **3** | **영역·브랜치에 브랜치별 커밋 이력 부재** | `github_sync.rs`가 `GET /compare/{base}...{head}`를 호출하면서도 응답의 `commits[]`를 버리고 `head_sha`만 저장. 로컬 `git log` 폴백 및 `areas.recent_commits_json` 부재. | **GitHub Projects / GitKraken**: Per-branch recent commit timeline (short SHA, message, author, relative time, commit link) directly on Area cards (top 2) + full commit drawer (up to 10) + problem-first sort (미승인/위반 최상단). |
| **4** | **PR을 봐도 변경 내용·실패 원인 파악 불가** | `github_sync.rs`가 `get_pull()`, `list_pull_files()`, `list_check_runs()`를 호출하고도 `body`, `+add/-del`, 파일 목록, 개별 실패 체크명을 저장/표시하지 않음. 게다가 `Failing/Need-You` PR이 화면 맨 아래에 묻힘. | **Graphite PR Inbox / Linear Reviews**: Problem-first ordering (`확인 필요·실패` 최상단), 3-second PR card (`1줄 변경 요약` + `+N -M · 파일수` + 실패 CI 체크명 + 쉬운 한글 `승인 필수/자동 가능`), and PR Review Brief drawer (summary, changed files bar, individual CI checks, commits, linked task/spec/issue). |
| **5** | **결정·논의가 상세하지만 너무 난잡해 집중 불가** | 모든 메시지에 합성 `▶ N steps · Ns` 사고 박스와 0건 반응 버튼 3개(`동의/검토중/위험 0`)가 도배됨. 상단 TL;DR 결단 카드 부재, 영문 `blocker/risk/agreement/decision` 잔존, `AGENT PEERS (DM)`이 스레드 아래 혼재. | **Zulip Topic Model / Linear Discussions**: Top **TL;DR 결단 요약 카드** (`핵심 쟁점 · 영향 범위 · 대표 결정`), **집중 보기(기본 ON)** — 0건 반응 & 합성 사고 로그 숨김(토글로 열기), 100% 한글 배지(`막힘/위험/협의/확정`), DM 목록 기본 접힘 분리. |
| **6** | **팀원·장치가 모든 프로젝트에서 동일하게 표시됨** | `devices`/`members`가 전역 풀로만 조회되고 `project_id` 필터링·`project_members` 테이블이 없어 어느 팀원이 현재 프로젝트의 어떤 영역·할일을 맡는지 알 수 없음. | **Plane Module Leads / Linear Team Roster**: Project-scoped **`이 프로젝트 참여자 · 담당 현황`** 우선 표시 (역할 · 담당 영역 · 진행 할일 · 실행 장치 + `+ 참여자 배정` CRUD), 전체 장치 풀은 프로젝트 참여 여부 배지 및 쉬운 상태 문장(`정상 작동 중` / `응답 지연`)으로 분리. |

---

## 2. Frozen Safety Boundary (`UXI-00`)

- **Immutable Formal-Verification & Relay Crates** (HARD BLOCK `exit 10`):
  - `crates/teamd-access-invariants/**`, `crates/teamd-invariants/**`, `crates/peers-relay-invariants/**`, `crates/peers-relay/**`, `crates/peers-reporter/**`
- **Zero Destructive DB Changes**:
  - ONLY idempotent additive `CREATE TABLE IF NOT EXISTS` and `ALTER TABLE ... ADD COLUMN` migrations. Verified against a pre-migration legacy SQLite fixture (`test_legacy_db_additive_migration_preserves_rows`).
- **100% Backward-Compatible API & 5-Gate Compatibility**:
  - All existing JSON fields remain intact; only additive fields and additive routes are introduced.
  - All 5 prior gates (`mobile_ux_v3`, `mobile_ux_v2`, `mobile_ux`, `ui_ux`, `onboarding`) + `uxi_gate.sh` + 180+ Rust tests MUST pass simultaneously.

---

## 3. 10-Round 100-Item Specification Matrix (`UXI-R01` ~ `UXI-R10`)

### Round 1 (`UXI-R01`) — Additive SQLite Schema, Legacy Migration & Rich Demo Seed (10 Items)
- `R01-01`: Idempotent additive columns on `tasks`: `description`, `spec_url`, `spec_path`, `issue_url`, `issue_number`, `acceptance_criteria_json`
- `R01-02`: Idempotent additive columns on `areas`: `recent_commits_json`, `pr_title`, `pr_summary`, `pr_additions`, `pr_deletions`, `pr_changed_files`, `pr_files_json`, `ci_checks_json`
- `R01-03`: New additive `project_members` table (`project_id`, `peer_id`, `project_role`, `owned_area_ids_json`, `notes`, `assigned_at`) with composite PK `(project_id, peer_id)`
- `R01-04`: `task_comments` additive column `entry_kind TEXT NOT NULL DEFAULT 'comment'` (`worklog|comment|blocker|decision`)
- `R01-05`: `Db::create_task` & `Db::update_task` support full detail/spec/issue/acceptance_criteria persistence + automatic `task_audit` logging
- `R01-06`: `Db::list_tasks`, `Db::get_task`, `Db::get_wbs` return all enriched fields + `comment_count` + `checklist_done`/`checklist_total`
- `R01-07`: `Db::list_project_members`, `Db::upsert_project_member`, `Db::delete_project_member` + inferred participation helper from `areas`/`tasks`/`threads`
- `R01-08`: `Db::update_area_git_context` stores `recent_commits_json`, PR summary/diff/files, and individual `ci_checks_json`
- `R01-09`: Rich realistic `--seed` dataset covering 2 projects (`peers-bridge`, `peers-team`), design doc paths, GitHub `#issue` links, checklists, worklogs, per-branch commits (3–5/branch), PR changed files & failing CI check details, and distinct project member assignments
- `R01-10`: Unit test `test_legacy_db_additive_migration_preserves_rows` proving zero-loss upgrade from pre-UXI SQLite schema

### Round 2 (`UXI-R02`) — Backend API & GitHub/Local Git Sync Enrichment (10 Items)
- `R02-01`: `github_sync.rs`: persist `compare()` commits (`sha`, `short_sha`, `message`, `author`, `date`, `url`) up to 10 per branch
- `R02-02`: `github_sync.rs`: local `git log` fallback when `project.local_path` exists and GitHub token is absent
- `R02-03`: `github_sync.rs`: persist `get_pull()` (`title`, `body`→summary, `additions`, `deletions`, `changed_files`), `list_pull_files()` (top 20 paths+diff), and `list_check_runs()` detailed check objects (`name`, `status`, `conclusion`, `url`)
- `R02-04`: `inflight.rs`: enrich every Inflight item with `pr_summary`, `pr_additions`, `pr_deletions`, `pr_changed_files`, `pr_files`, `ci_checks`, `recent_commits`, `task_description`, `spec_path/url`, `issue_number/url`
- `R02-05`: `inflight.rs`: Action-First section ordering (`failing` / `need_you` FIRST → `review` → `verifying` → `shipping` → `coding` → `landed`)
- `R02-06`: `server.rs`: `GET /api/areas/{id}/commits` + inline `recent_commits` array on `GET /api/areas`
- `R02-07`: `server.rs`: `POST /api/tasks/{id}/comments` accepts `entry_kind` (`worklog|comment|blocker|decision`) & optional `evidence_ref`; `GET /api/tasks/{id}/timeline` (or enriched comments+audit) returns unified history
- `R02-08`: `server.rs`: `GET /api/devices?project_id=...` returns `project_participants[]` (role, owned_areas, active_tasks, host_id, source: explicit|inferred) + `devices[]` annotated with `in_project` & `project_ids[]`
- `R02-09`: `server.rs`: `GET / POST / DELETE /api/projects/{id}/members` CRUD with validation + SSE broadcast on change
- `R02-10`: Synchronize `ALLOWED_PATTERNS` in all 5 existing UI/mobile gate scripts + Rust E2E tests for all new endpoints

### Round 3 (`UXI-R03`) — Pain Point #1: WBS 작업 상세 · 관련 설계 · 이슈 통합 뷰 (10 Items)
- `R03-01`: Unified Task Detail Drawer opens from WBS tree rows, Gantt bars, and Calendar agenda items without leaving WBS context
- `R03-02`: Top **작업 개요 & 설명** section displaying formatted description + inline `[✎ 편집]` toggle
- `R03-03`: Dedicated **관련 설계 · 이슈** card showing clickable `spec_path`/`spec_url` (`📄 설계서`) and `#issue_number`/`issue_url` (`#이슈`) + inline `[+ 설계·이슈 연결]` form
- `R03-04`: Interactive **완료 기준 체크리스트** (`acceptance_criteria`) — click checkbox to toggle & persist via `PATCH /api/tasks/{id}` + inline `+ 기준 추가`
- `R03-05`: WBS row inline context badges (`📄 설계`, `#이슈`, `✓ 2/4`, `💬 N`) so context availability is visible at a glance
- `R03-06`: WBS Milestone detail inspector shows `goal_criteria`, linked tasks completion breakdown, design/issue summary, and `[+ 마일스톤 할일 추가]`
- `R03-07`: Cross-links inside WBS task detail to linked Branch commits, Open PR, and Decision Threads (`브랜치 ↗`, `PR #42 ↗`, `논의 ↗`)
- `R03-08`: WBS Filter strip adds `설계 연결됨` / `차단` / `지연` quick filters
- `R03-09`: Desktop split-view WBS keeps persistent right detail drawer; Mobile opens Read-First sheet (`>=380px` body height)
- `R03-10`: Preserve WBS Gantt 1-finger pan, Calendar 7-col grid, and `firstRowTop <= 158px` on mobile

### Round 4 (`UXI-R04`) — Pain Point #2: 할일 보드 세부 이력 등록 & 통합 활동 타임라인 (10 Items)
- `R04-01`: In-drawer **세부 이력 등록 폼** (`#taskWorklogForm`) with kind selector (`작업 이력` / `코멘트` / `차단 사유` / `결정 메모`), textarea (`>=16px` mobile), optional link/ref, and `[이력 등록]` button
- `R04-02`: Real-time optimistic + server-persisted append (`POST /api/tasks/{id}/comments`) with instant timeline refresh & toast confirmation
- `R04-03`: **통합 활동 타임라인 (`#taskUnifiedTimeline`)** merging `task_comments` (rich cards with kind badge), `task_audit` (subdued 1-line Korean micro-copy), and `evidence` (pass/rework cards) chronologically
- `R04-04`: Timeline filter pills (`전체` / `이력·댓글` / `상태 변경` / `검증`) to cut noise on busy tasks
- `R04-05`: Upgraded `+ 새 할일` modal allowing optional `상세 설명`, `설계 문서 경로/URL`, `이슈 번호/URL`, and initial `완료 기준` at creation
- `R04-06`: Kanban card shows crisp context hints (`📄 설계`, `#이슈`, `✓ 2/4`, `💬 이력 N`) so cards are informative, not just titles
- `R04-07`: Fix duplicate `"미배정 · 미할당"` text → single clean `"담당자 미정"` and rename `[이동 ⇄]` → `[상태 변경]`
- `R04-08`: Problem-aware Tasks default/guidance: highlight `차단` count pill prominently and surface 1-tap `차단 사유 보기` on blocked cards
- `R04-09`: Inline `[✎ 상세·설계·이슈 편집]` saves via `PATCH /api/tasks/{id}` and records an audit entry automatically
- `R04-10`: Preserve mobile single-column Kanban (`cardWidth >= 330px`, `firstCardTop <= 205px`) and desktop drag/keyboard workflows

### Round 5 (`UXI-R05`) — Pain Point #3: 영역·브랜치별 커밋 이력 & 직관적 상태 요약 (10 Items)
- `R05-01`: Area cards display **최근 커밋 2건 미리보기** (short SHA mono pill + 1-line message + author + relative time) directly inside the card
- `R05-02`: Area Detail Inspector displays **브랜치 커밋 이력 타임라인 (최대 10건)** with SHA copy button, GitHub commit link (`↗`), author, timestamp, and `[↻ 커밋 동기화]` button
- `R05-03`: Problem-first Area sorting: `미승인` and `범위 위반(drift)` areas automatically float to the top of the list
- `R05-04`: Replace cryptic `쓰기 1 · 참조 1 · 금지 3 · 활성 0 · PR 1` with plain-Korean status summary (`정상 · 커밋 4건 · PR #41` / `승인 대기 · 범위 위반 1건`) and fold raw Baalda/glob rules into expandable `<details>`
- `R05-05`: Area card shows owner member name & device clearly (`담당: a1-coder · A1 서버`)
- `R05-06`: Clicking any branch node in the Git Branch Graph loads that branch's commit list + ahead/behind status in the inspector
- `R05-07`: Branch ahead/behind badge translated clearly (`main보다 +3 커밋 앞섬 · 1 뒤처짐`) instead of bare `+3/-1`
- `R05-08`: Area violation banner clearly names the exact out-of-scope file(s) and offers 1-tap jump to the related PR / Decision Thread
- `R05-09`: Support empty-commit branch state gracefully (`아직 커밋 없음 — 브랜치 동기화 또는 작업 시작 대기`)
- `R05-10`: Preserve `firstCardTop <= 192px`, `bigFullWidthCtaCount === 0`, and Git Graph 1-finger scroll passthrough on mobile

### Round 6 (`UXI-R06`) — Pain Point #4: PR 파악력 극대화 (Graphite / Linear Reviews 스타일) (10 Items)
- `R06-01`: Problem-first PR section order in UI (`🚨 확인 필요 · CI 실패` FIRST → `👀 리뷰 대기` → `⚙ 검증 중` → `🚀 병합 대기` → `✅ 완료`)
- `R06-02`: Korean stage headers (`확인 필요 · 실패`, `리뷰 대기`, `검증 중`, `병합 대기`, `작성 중`, `완료`) replacing mixed English `Failing / Verifying / Merge Queue`
- `R06-03`: Plain-Korean risk badges (`🛡 승인 필수` replacing `one-way`, `자동 가능` replacing `two-way`)
- `R06-04`: 3-second PR card shows: **1-line change summary (`pr_summary`)**, **diff scale (`+142 -28 · 4파일`)**, **specific failing CI check name** (when failing), and linked `#이슈`/`할일` pill
- `R06-05`: Upgraded **PR Review Brief Inspector (`openInflightInspector`)**: top `변경 요약` block explaining *What* & *Why*
- `R06-06`: **변경 파일 목록 (`pr_files`)** inside PR Inspector with per-file `+add / -del` bar and red highlight on out-of-scope area violations
- `R06-07`: **CI·검증 체크 상세 (`ci_checks`)** listing each individual check (`✓ cargo-test`, `✕ schema-migration-check`) with status color & external log link
- `R06-08`: **PR 포함 커밋 이력** + Linked Task / Design Doc / Decision Thread quick-jump chips inside PR Inspector
- `R06-09`: Sticky 1-tap PR action footer (`[✓ 승인]` / `[수정 요청]` / `[↗ GitHub]`) with clear confirmation feedback
- `R06-10`: Preserve `firstPrTop <= 205px`, `emptySecHeaders === 0`, and single-line `<=48px` stage pills on mobile

### Round 7 (`UXI-R07`) — Pain Point #5: 결정·논의 집중 모드 & 노이즈 제거 (Zulip / Linear 스타일) (10 Items)
- `R07-01`: Top **TL;DR 결단 요약 카드 (`.thr-tldr-card`)** in Thread Detail showing `핵심 쟁점`, `영향 영역/할일/PR`, `현재 상태`, and `필요한 결정` cleanly in 3 lines
- `R07-02`: **집중 보기(기본 ON)** — hide synthetic `▶ N steps · Ns` thinking/step boxes by default; add quiet header toggle `[세부 로그 보기]` to reveal when desired
- `R07-03`: **0건 반응 노이즈 제거** — hide zero-count reaction buttons (`위험 0`, `검토중 0`) on messages; render only reactions with `count > 0` plus a single subtle `+` reaction button
- `R07-04`: Full Koreanization of ALL thread kind badges (`blocker`→`막힘`, `risk`→`위험`, `agreement`→`협의`, `decision`→`확정`) in both list and detail views
- `R07-05`: Collapse `AGENT PEERS (DM)` section under a closed-by-default disclosure (`에이전트 1:1 메시지 (N) ▾`) so main thread list stays 100% focused on decisions
- `R07-06`: Distinguish automated system notices (`teamd` 발제/알림) as compact muted timeline rows vs prominent human/agent discussion cards
- `R07-07`: Clear 1-tap `[할일로 전환 / 연결]` link from a resolved/agreed thread back to execution (`Discussion → Summary → Task`)
- `R07-08`: Thread list groups/sorts **결단 대기(막힘·위험)** threads at the very top with calm visual hierarchy
- `R07-09`: Keep quick decision bar (`[✓ 승인] [⏰ 보류] [해결]`) crisp without duplicating metadata clutter
- `R07-10`: Preserve mobile `firstThreadTop <= 195px`, `firstMsgTop <= 265px`, unclipped `.room-title`, and `>=16px` composer

### Round 8 (`UXI-R08`) — Pain Point #6: 프로젝트별 팀원·참여자 & 담당 현황 분리 (Plane / Linear Roster) (10 Items)
- `R08-01`: When a project is selected, render **`이 프로젝트 참여자 · 담당 현황 (N명)`** as the primary top section in the Team/Devices tab
- `R08-02`: Each project participant card displays: Avatar, Name, **프로젝트 역할 (`리드/코더/검증자/리뷰어`)**, **담당 영역 배지 (`api`, `web`)**, **진행 중인 할일 목록 (클릭 시 할일 상세 이동)**, and 연결된 장치명 + 온라인 상태
- `R08-03`: Interactive **`+ 참여자 배정`** modal & per-card **`담당 편집 / 제외`** action backed by `POST/DELETE /api/projects/{id}/members`
- `R08-04`: Separate global host devices into a clearly labeled secondary section **`연결된 실행 장치 (이 프로젝트 M대 / 전체 K대)`** — filtering or visually dimming devices not participating in the current project (`다른 프로젝트 참여 중` toggle)
- `R08-05`: When `전체 프로젝트` is selected, show every member & device WITH their **참여 프로젝트 배지 목록** (`peers-bridge`, `peers-team`) so cross-project allocation is immediately clear
- `R08-06`: Replace jargon `Outbox 4 · 지연 (2-10m) · 신선 (<2m)` with plain-Korean status pills (`정상 작동 중`, `응답 지연 · 전송 대기 4건`, `오프라인`)
- `R08-07`: Project switcher change (`state.projectId`) triggers immediate scoped re-fetch of `/api/devices?project_id=...` so Devices/Members genuinely updates per project!
- `R08-08`: Topology SVG visually highlights devices/members belonging to the selected project and dims non-participating hosts
- `R08-09`: Clicking a participant's assigned task or area jumps directly to it (with `#mobReturnPill` on mobile)
- `R08-10`: Preserve Devices mobile `firstCardTop <= 202px`, `ctaSameRow === true`, `redundantDetailBtnCount === 0`, and `<= 1` offline toggle

### Round 9 (`UXI-R09`) — 전역 직관성 · 쉬운 한국어 용어 통일 · 홈 시선 유도 & 어포던스 (10 Items)
- `R09-01`: Rename ambiguous `진행중` tab label to **`PR·배포`** in both desktop folder tabs and mobile `#mobBottomNav` (eliminating confusion with `할일`)
- `R09-02`: Add a calm, actionable **"지금 확인 필요 N건"** hero signpost card at the top of Portfolio/Home explaining *what needs attention right now* with 1-tap jump buttons (linked to `#mobReturnPill` on mobile)
- `R09-03`: Replace vague button copy: `[콘솔 진입]` → `[작업 현황 보기]`, `[이동 ⇄]` → `[상태 변경]`, `clean`/`dirty` → `정상`/`수정 중` in Action Center & cards
- `R09-04`: Add subtle clickable affordances (`›` / hover tint) on interactive Portfolio KPI tiles & project metric tiles so users instantly know they can tap them
- `R09-05`: Add concise 1-line contextual subtitle on desktop headers (and compact tooltip/help) explaining each tab's role (`할일: 작업 생성·이력 관리`, `PR·배포: 변경 요약·CI·승인`, `영역·브랜치: 코드 범위·커밋 이력`, `팀원·장치: 프로젝트 참여자·실행 호스트`)
- `R09-06`: Unify notification badge semantics so 🔔 Action Center header clearly shows category breakdown (`PR 결단 · 영역 승인 · 차단 할일 · 긴급 논의`)
- `R09-07`: Eliminate ALL remaining English jargon pills across Action Center, WBS, Tasks, Areas, PRs, Threads, and Devices
- `R09-08`: Keep desktop `1440/1280/1024` clean with balanced spacing and zero horizontal overflow
- `R09-09`: Verify WCAG AA `>=4.5:1` Light & Dark contrast and `>=12px` mobile HTML text across all new UI elements
- `R09-10`: Verify `prefers-reduced-motion`, focus traps, keyboard Esc/Tab, and zero console/page/request errors

### Round 10 (`UXI-R10`) — 6중 게이트 · 데스크톱+모바일 시각 QA · 이종 교차검증 · A1 실운영 배포 (10 Items)
- `R10-01`: `scripts/uxi_gate.sh --strict-uxi` 6/6 PASS (scope, Rust tests + legacy DB upgrade test, security/PII/syntax, hooks, live API CRUD smoke, Headless Chrome 6-pain-point desktop+mobile probe, `NEW_LEAKS=0`)
- `R10-02`: All 5 prior isolation gates (`mobile_ux_v3 --strict-v3`, `mobile_ux_v2 --strict-v2`, `mobile_ux --strict-mobile`, `ui_ux`, `onboarding`) PASS simultaneously
- `R10-03`: `RUSTFLAGS="-D warnings" cargo test --workspace`, Python test suite, and Rust/Python Parity tests all PASS
- `R10-04`: Capture & visually inspect Desktop `1440×900` + Mobile `390×844` screenshots across all 6 pain-point views
- `R10-05`: Heterogeneous Cross-Model Independent Verification (`.herdr/verify/<fork>-verdict.json`) + `dg backprop` recorded
- `R10-06`: Single-pass consolidated polish resolving every visual QA & verifier finding
- `R10-07`: Advisor Gate 3 final sign-off (`[advisor:pass]`)
- `R10-08`: Update final measured evidence in `docs/ux-intuitiveness-benchmark.md` and check off `UXI-R01..R10` in `TODO.md`
- `R10-09`: Close all 10 GitHub issues, verify clean `git worktree list`, and push `origin/main`
- `R10-10`: Atomic A1 production deploy (all 3 binaries `teamd`, `peers-relay`, `peers-reporter`) + live `/health` (`relay.connected: true`) + live API/HTML verification

---

## 4. Verification Evidence (Final Sign-Off @ `673cb42`)

| Gate / Check | Status | Details |
|---|---|---|
| `scripts/uxi_gate.sh --strict-uxi` (baseline `b25498ab`, zero skips) | **6/6 PASS** ✅ | 186/186 Rust tests + 12/12 strict 6-pain-point Chrome assertions (WBS detail/spec/issue/checklist, live worklog CRUD, Area commits 10/3, PR brief/files 3/CI 2/failing-first, Threads TL;DR + 0 noise + Korean, Project-scoped Roster 4 members + assign, mobile `PR·배포`), `NEW_LEAKS=0` |
| `scripts/mobile_ux_v3_gate.sh --strict-v3` | **6/6 PASS** ✅ | 24/24 strict assertions (`pf 166px`, `wbs 154px`, `tasks 196px/350px`, `insp 421px`, `areas 186px`, `inflight 204px`, `threadsList 151px`, `threadDetail 257px`, `devices 189px`), DB untouched |
| `scripts/mobile_ux_v2_gate.sh --strict-v2` | **6/6 PASS** ✅ | 32/32 assertions, `0/720` tiny font violations, real touch swipe verified |
| `scripts/mobile_ux_gate.sh --strict-mobile` | **6/6 PASS** ✅ | 53/53 assertions across 6 viewports (`1440/768/390/360/430/844`), WCAG AA Light 5.04–17.13:1 & Dark 7.86–14.83:1 |
| `scripts/ui_ux_gate.sh` + `scripts/onboarding_gate.sh` | **5/5 + 6/6 PASS** ✅ | Desktop 21 views (`1440/1280/1024`) + Onboarding 16 checks + 8 CLI dry-runs + 20 docs links |
| `RUSTFLAGS="-D warnings" cargo test --workspace` + Python suite | **186/186 + 90/90 PASS** ✅ | Zero warnings, legacy SQLite zero-loss migration, `safeHttpUrl` XSS guard & `is_safe_git_branch_ref` + `--end-of-options` option-injection regression tests |
| Cross-Model Verifier (`gpt-6-luna`) + Advisor Gate 3 (`pi:kiro/claude-opus-5.5`) | **PASS + `[advisor:pass]`** ✅ | Verifier R2 `PASS` (`0` findings); Advisor Gate 3 R2 verified `673cb42` security patch + full no-skip 6/6 `uxi_gate.sh` → `.herdr/verify/advisor-pass-uxi.json` |
