# peers-team 설계안 v0.2

> 상태: 설계안 v0.2 (구현 없음 · 문서 단계). 2026-12-03.
> v0.1 대비 변경: ① 4개 기둥(PM·영역/브랜치·실행/신뢰·리스크/협의) 확장 ② `dgate`/`peers_bridge` 대조에서 발견한 결함 5건 수정 ③ Phase 1/2 단계 분할.
> 함께 볼 문서: [scenarios.md](scenarios.md) · [scenarios.html](scenarios.html) · [ui-spec.md](ui-spec.md)

## 1. 목표와 4축 구조

**목표**: 여러 장치(맥·A1·Windows·Proxmox·Instabox)에 흩어진 에이전트를 ‘채팅으로 따로 시키는 워커’가 아니라, 사람이 핵심 관문만 잡고 운영하는 **하나의 신뢰 가능한 분산 개발 팀**으로 묶는다.

```
┌──────────────────────────────────────────────────────────────────────┐
│  peers-team (teamd + team.html) — 분산 개발팀 PM · 관제탑 (신규)      │
│  [1] PM: 프로젝트 · 목표(마일스톤) · 일정 · 할일 · 전체 진척         │
│  [2] 영역·브랜치: scope 경계 · 영역 브랜치 생명주기 · 머지 순서      │
│  [3] 실행·신뢰: 과제 상태 기계 · 임대(lease) · 증거 게이트 · 감사    │
│  [4] 리스크·협의: 영역별/간 논의 스레드 · 대표 결정 대기함 · 합의(ADR)│
└───────────┬──────────────────────────┬──────────────────┬────────────┘
            │ 읽기 구독 + 알림 발송     │ 장치별 토큰 push │ REST API (PAT)
            ▼                          ▼                  ▼
  ┌───────────────────┐     ┌────────────────────┐   ┌─────────────────┐
  │ peers-bridge 허브 │     │ 각 장치 reporter   │   │ GitHub (SSOT)   │
  │ 통신·접속·메시지  │     │ → dgate (무수정)   │   │ 코드·브랜치·CI  │
  │ (무수정 원칙)     │     │ 로컬 실행·이종검증 │   │ 보호규칙·머지   │
  └───────────────────┘     └────────────────────┘   └─────────────────┘
```

- **원칙 1 — 무수정 접착층**: `peers-bridge`와 `dgate` 코드는 고치지 않는다. `teamd`는 자체 SQLite 장부와 REST/UI만 소유한다.
- **원칙 2 — 신뢰의 뿌리는 증거 + GitHub 보호 규칙**: 에이전트 자기 보고("끝냈다")로 `done`이 될 수 없다. 검증 증거 번들 통과(`verified`) + GitHub required review/CI 머지(`merge_sha`)가 있어야 완료된다.
- **원칙 3 — A1 무의존 설계**: A1에는 `gh` 바이너리도, 모든 대상 저장소의 로컬 git 클론도 두지 않는다. `teamd`는 Python 표준 라이브러리(`urllib`)로 **GitHub REST API**를 직접 조회하고, `dg merge-train`은 **맥**(또는 GitHub Actions)에서 실행한다.
- **원칙 4 — 사람 관문 집중**: 사람은 4곳만 판단한다 — ① 영역표 승인 ② 대표 결정 대기함(리스크·협의·`blocked`) ③ PR 머지 승인 ④ 목표/일정 우선순위 조정.

## 2. 범위와 단계 분할

| 구분 | Phase 1 (v0 — 관제·신뢰 기반) | Phase 2 (분산 확장·자동화) | 제외 |
|---|---|---|---|
| **PM 층** | `projects`·`milestones`·`tasks` 장부, 목표 진척률·일정 지연 계산, `team.html` 4개 뷰 | 마일스톤 자동 리스크 예측, 과제 템플릿 | AI 자동 스케줄러(사람/리드가 배정) |
| **영역·브랜치** | `areas` 승인, GitHub API 기반 브랜치 현황판(`ahead/behind`·CI·충돌), CI `area-check` | 선행 머지 후 리베이스 과제 자동 생성·`merge-train` 연동 | import 그래프 정적 분석 |
| **실행·신뢰** | 상태 기계·lease·감사, Tailscale+장치 토큰 `POST /evidence`, 동일 장치 이종 모델 검증 | 교차 장치 `verifier` 자동 배정 + verifier 독립 reporter 직접 제출 | `dgate` 내부 코드 수정 |
| **리스크·협의** | 영역별/간 `threads`·`thread_comments`, 자동 안건 생성, `@영역` 브로커 알림, 대표 대기함 | 스레드 → 과제 1클릭 일괄 분할, 결정 요약 프롬프트 자동 주입 | 실시간 일반 잡담 메신저 |

## 3. 구성 요소와 네트워크 경계

```
사용자 ──▶ team.html (대시보드: 목표/보드/브랜치/대기함/논의)
              │ HTTPS/Tailscale (대시보드 토큰)
              ▼
          teamd (A1, Python stdlib 단일 서버 + 자체 SQLite + evidence 디스크 디렉터리)
              ├──(읽기 구독)──▶ peers-bridge: GET /api/peers, /api/messages, /api/stream
              ├──(배정·알림)──▶ peers-bridge: POST /api/messages (HUB_TOKEN)
              ├──(GitHub API)─▶ api.github.com: branches, compare, pulls, files, status (PAT)
              └──(증거 수신)◀── 각 장치 reporter (Tailscale IP 바인딩, POST /evidence, 장치별 Bearer 토큰)
                                    │ 로컬 읽기 전용
                                    ▼
                                dgate (forks DB, .herdr/verify/<fork_id>-verdict.json)
```

- **teamd (A1)**: 장부의 유일한 작성자. Tailscale 인터페이스에 바인딩해 원격 `reporter`와 `team.html`을 받는다(공용 인터넷 비노출).
  - **인증 분리**: ① `HUB_TOKEN`(브로커 호출용, teamd만 보유) ② `DEVICE_TOKEN`(장치별 개별 발급, `devices.token_hash`에 SHA256 저장 — 특정 장치 폐기/교체 가능) ③ `GITHUB_PAT`(최소 권한: `contents:read`, `pull_requests:read`, 필요 시 `statuses:write`) ④ `UI_TOKEN`(대시보드 접근용).
- **reporter (각 장치)**: 로컬 dgate의 `forks`·`fork_intervals`·verdict 파일을 읽어 `~/.peers-team/outbox/<idempotency_key>.json`에 원자적 기록(`write→fsync→rename`) 후 teamd `POST /evidence`·`POST /heartbeat`로 push한다.
- **merge-train 실행기 (맥)**: `gh`와 저장소 클론이 있는 맥(또는 GitHub Actions)에서 `dg merge-train --pr N`을 실행한다. 머지 완료는 teamd가 GitHub API로 `merge_commit_sha`를 확인해 `done`으로 반영한다.

## 4. 데이터 모델 (SQLite, teamd 소유)

### 4.1 프로젝트·목표(일정) — `projects`, `milestones`

```sql
CREATE TABLE projects (
  project_id     TEXT PRIMARY KEY,          -- 예: peers-bridge, peers-team
  repo           TEXT NOT NULL UNIQUE,      -- GitHub "owner/name"
  default_branch TEXT NOT NULL DEFAULT 'main',
  ci_ready       INTEGER NOT NULL DEFAULT 0,-- 선행 ① CI·보호규칙 점검 여부
  drift_warn_n   INTEGER NOT NULL DEFAULT 20,-- main 대비 behind 경고 커밋 수
  created_at     INTEGER NOT NULL
);

CREATE TABLE milestones (
  milestone_id   TEXT PRIMARY KEY,          -- ULID
  project_id     TEXT NOT NULL REFERENCES projects(project_id),
  title          TEXT NOT NULL,             -- 예: "v0.2 분산 검증 파이프라인"
  goal_criteria  TEXT NOT NULL,             -- 완료 기준 요약
  due_at         INTEGER,                   -- 목표일 (epoch ms, nullable)
  status         TEXT NOT NULL DEFAULT 'planned',
    -- planned | active | at_risk | done | cancelled
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL
);
```

- 마일스톤 진척률(`done / total`, `blocked` 수, `due_at` 경과/위험)은 별도 카운터 컬럼 없이 `tasks` 집계 뷰로 계산한다(드리프트 원천 차단).

### 4.2 팀원·장치 인증 — `members`, `devices`

```sql
CREATE TABLE devices (
  host_id        TEXT PRIMARY KEY,          -- 브로커 peers.host_id
  display_name   TEXT NOT NULL,
  tailscale_ip   TEXT,
  token_hash     TEXT NOT NULL,             -- reporter Bearer 토큰 SHA256
  status         TEXT NOT NULL DEFAULT 'active', -- active | revoked
  last_seen_at   INTEGER,
  created_at     INTEGER NOT NULL
);

CREATE TABLE members (
  peer_id        TEXT PRIMARY KEY,          -- 브로커 peers.id (kind='openbot')
  host_id        TEXT NOT NULL REFERENCES devices(host_id),
  agent_id       TEXT NOT NULL,
  display_name   TEXT NOT NULL,
  role           TEXT NOT NULL DEFAULT 'coder',
    -- lead | sublead | coder | verifier | advisor | explore
  skills         TEXT NOT NULL DEFAULT '[]',-- JSON ["python","react","docs"]
  capacity       INTEGER NOT NULL DEFAULT 1,-- 동시 활성 과제 상한
  active         INTEGER NOT NULL DEFAULT 1,-- 교체 시 0 (감사 이력 보존)
  created_at     INTEGER NOT NULL
);
```

- v0.1의 비정규화 컬럼 `members.active_tasks`는 제거했다. 가동 중인 과제 수는 `SELECT COUNT(*) FROM tasks WHERE assignee_id = ? AND status IN ('dispatched','accepted','running','verifying')`로 산출한다.
- 역할 어휘는 dgate `roster.rs` 5종 + `sublead`를 쓴다. dgate `.herdr/roles/`에 없는 `coder.md`·`sublead.md`는 `dgate`를 건드리지 않기 위해 v0에서는 `peers-team` 과제 배정 프롬프트 템플릿으로 보완한다.

### 4.3 영역·브랜치 생명주기 — `areas`

```sql
CREATE TABLE areas (
  area_id         TEXT PRIMARY KEY,         -- ULID
  project_id      TEXT NOT NULL REFERENCES projects(project_id),
  name            TEXT NOT NULL,            -- api | web | docs | shared
  scope_globs     TEXT NOT NULL,            -- JSON ["src/api/**"]
  branch          TEXT NOT NULL,            -- area/<name>
  branch_mode     TEXT NOT NULL DEFAULT 'two_tier', -- two_tier(area←task) | direct(area만)
  owner_host_id   TEXT REFERENCES devices(host_id),
  base_commit     TEXT NOT NULL,            -- 분기 기준 main SHA
  merge_order     TEXT NOT NULL DEFAULT '[]',-- JSON [area_id] 선행 머지 대상(v0.1 depends_on 개명)
  -- GitHub API 동기화 필드 (브랜치 생명주기)
  branch_state    TEXT NOT NULL DEFAULT 'provisioned',
    -- provisioned | active | drift_warn | ready | merged | archived
  head_sha        TEXT,
  ahead_by        INTEGER NOT NULL DEFAULT 0,
  behind_by       INTEGER NOT NULL DEFAULT 0,
  open_pr_number  INTEGER,
  ci_status       TEXT,                     -- pending | passing | failing | unknown
  mergeable_state TEXT,                     -- clean | dirty | behind | blocked | unknown
  area_violation  INTEGER NOT NULL DEFAULT 0,
  last_synced_at  INTEGER,
  -- 사람 승인
  approved_by     TEXT,                     -- NULL이면 배정 불가 (사람 승인 지점 ①)
  approved_at     INTEGER,
  created_at      INTEGER NOT NULL,
  UNIQUE(project_id, name)
);
```

- **2단계 브랜치 계층**: 기본은 `main ← area/<name> ← task/<task_id>`(과제별 PR이 영역 브랜치로 모이고, 마일스톤·영역 단위로 `area/<name> → main` 직렬 머지). 단일 과제만 있는 소규모 영역은 `branch_mode='direct'`로 `area/<name> → main` 직접 PR을 허용한다.
- **비겹침 검사**: ① 등록 시 glob 겹침 정적 검사(접두어 비교 + 와일드카드 교집합 경고, `src/**` 등 상위 포괄 패턴은 승인 전 차단) ② PR 생성/갱신 시 GitHub API `GET /repos/{owner}/{repo}/pulls/{n}/files`로 변경 파일 전체를 선언 `scope_globs`와 대조. 위반 시 `area_violation=1` + `blocker` 스레드 자동 개설 + CI check 실패.
- **드리프트 관리**: `teamd`가 주기적으로(기본 5분 + PR 이벤트 시) `GET /repos/{owner}/{repo}/compare/{default_branch}...{branch}`를 호출해 `ahead_by`/`behind_by`를 갱신한다. `behind_by >= projects.drift_warn_n`이거나 `mergeable_state == 'dirty'`면 `branch_state='drift_warn'`으로 표시하고 리스크 스레드를 올린다.

### 4.4 과제 장부·증거·감사 — `tasks`, `evidence`, `task_audit`

```sql
CREATE TABLE tasks (
  task_id        TEXT PRIMARY KEY,          -- ULID
  project_id     TEXT NOT NULL REFERENCES projects(project_id),
  milestone_id   TEXT REFERENCES milestones(milestone_id),
  area_id        TEXT NOT NULL REFERENCES areas(area_id),
  parent_task_id TEXT REFERENCES tasks(task_id),
  title          TEXT NOT NULL,
  priority       TEXT NOT NULL DEFAULT 'P1',-- P0 | P1 | P2
  due_at         INTEGER,
  depends_on     TEXT NOT NULL DEFAULT '[]',-- JSON [task_id] 선행 과제
  assignee_id    TEXT REFERENCES members(peer_id),
  verifier_id    TEXT REFERENCES members(peer_id),
  status         TEXT NOT NULL DEFAULT 'queued',
    -- queued | dispatched | accepted | running | verifying
    -- | verified | done | blocked | requeued | cancelled | human_closed
  attempt        INTEGER NOT NULL DEFAULT 0,
  broker_msg_id  INTEGER,
  fork_id        TEXT,
  target_head    TEXT,
  branch         TEXT,                      -- task/<id> 또는 area/<name>
  pr_number      INTEGER,
  merge_sha      TEXT,
  lease_until    INTEGER,                   -- dispatched/accepted/running/verifying 공통 임대 만료 ms
  last_heartbeat INTEGER,
  reworks        INTEGER NOT NULL DEFAULT 0,
  close_reason   TEXT,                      -- cancelled/human_closed 사유
  created_by     TEXT NOT NULL,
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL
);

CREATE TABLE evidence (
  evidence_id      TEXT PRIMARY KEY,        -- ULID
  idempotency_key  TEXT NOT NULL UNIQUE,    -- "<fork_id>:<target_head>:<verdict_sha256>"
  task_id          TEXT NOT NULL REFERENCES tasks(task_id),
  fork_id          TEXT NOT NULL,
  fork_status      TEXT NOT NULL,
  target_head      TEXT NOT NULL,
  decision         TEXT NOT NULL,           -- pass | rework | fail | human
  producer_model   TEXT,
  merge_danger_door TEXT,                   -- one-way | two-way | NULL
  merge_danger_rad TEXT,                    -- blast_radius (<=500자)
  reporter_host_id TEXT NOT NULL REFERENCES devices(host_id),
  reporter_peer_id TEXT NOT NULL,
  verdict_sha256   TEXT NOT NULL,
  payload_path     TEXT NOT NULL,           -- 디스크 저장 경로 (evidence/<task_id>/<id>.json)
  valid            INTEGER NOT NULL,        -- 1=통과, 0=거부
  reject_reason    TEXT,
  reported_at      INTEGER NOT NULL,
  received_at      INTEGER NOT NULL
);

CREATE TABLE task_audit (
  seq       INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id   TEXT NOT NULL,
  at        INTEGER NOT NULL,
  actor     TEXT NOT NULL,
  event     TEXT NOT NULL,
  detail    TEXT                            -- JSON
);
```

#### 상태 기계와 단계별 타임아웃

| 상태 | 진입 조건 | 임대(lease) TTL | 만료/실패 시 |
|---|---|---|---|
| `queued` | 과제 생성(선행 `depends_on` 미완료 시 대기) | 없음 | — |
| `dispatched` | 브로커 `POST /api/messages` 성공(`broker_msg_id` 기록) | **10분** | `requeued`(attempt+1) |
| `accepted` | 브로커 `delivered=1` 관측 | **10분** | `requeued` (fork 미생성·무응답 대응) |
| `running` | reporter가 `fork_id` + `phase='exec'` 보고(`accepted` 미관측이어도 직행 허용) | 탐색 **10분** / 코딩 **60분** | heartbeat 3회 누락 또는 만료 → `requeued` |
| `verifying` | coder가 PR/커밋 완료 보고 → verifier 검증 대기·진행 | **30분** | 만료 → 끝난 작업을 다시 시키지 않고 `verifying`에 두며, 대표 결정 대기함에 `검증 기다림`으로 표시 |
| `verified` | §5 증거 검증 통과(`decision='pass'`) + 영역 위반 없음 | 없음(사람 머지 대기) | 머지 지연 SLA 초과 시 알림 |
| `done` | GitHub API로 PR 머지 + `merge_sha` 확인. PR이 없는 과제는 사람이 콘솔에서 완료 처리 | 종료 | — |
| `blocked` | rework ≥ 2 · `fail`/`human` · `attempt` ≥ 3 · 영역 위반 · 증거 거부 | 없음 | 자동 `blocker` 스레드 개설 → 사람 결정 |
| `requeued` | 임대 만료·장치 교체 → `queued` 재진입(`attempt+1`) | 즉시 | `attempt ≥ 3` → `blocked` |
| `cancelled` | 사람이 진행 전/중 과제 취소(`close_reason` 필수) | 종료 | 배정 에이전트에게 취소 알림 발송 |
| `human_closed` | 사람이 `dg close --ok` 또는 수동 예외 종료를 **명시 승인** | 종료 | `verdict` 없이도 audit에 승인자 기록 |

- **완료 권한**: 에이전트 요청(MCP, `pt`, 콘솔이 아닌 HTTP 호출)으로는 `verified`·`done`·`human_closed`가 될 수 없다. `verified`는 통과한 증거로만, `done`은 머지 확인 또는 콘솔을 쓰는 사람으로만 바뀐다. 로그인이 꺼진 허브는 브라우저가 붙이는 헤더로 콘솔을 구분하므로 실수만 막는다. 위조까지 막으려면 로그인을 켠다.
- **브로커 메시지 캡 보완**: `broker.remote-hub.ts`의 `/api/stream` 스냅샷은 `recent_messages` 100건, `/api/messages`는 최대 500건만 반환한다. 장기 오프라인 등으로 `delivered=1`을 놓치더라도 reporter가 해당 `task_id`의 `fork_id`를 보고하면 `dispatched → running` 직행을 허용해 허위 만료를 막는다.

### 4.5 리스크·협의 논의 공간 — `threads`, `thread_comments`

```sql
CREATE TABLE threads (
  thread_id      TEXT PRIMARY KEY,          -- ULID
  project_id     TEXT NOT NULL REFERENCES projects(project_id),
  area_id        TEXT REFERENCES areas(area_id), -- NULL = 프로젝트 공용
  related_areas  TEXT NOT NULL DEFAULT '[]',-- JSON [area_id] 영역 간 협의 대상
  milestone_id   TEXT REFERENCES milestones(milestone_id),
  task_id        TEXT REFERENCES tasks(task_id),
  kind           TEXT NOT NULL,             -- risk | agreement | blocker | decision
  severity       TEXT NOT NULL DEFAULT 'warn', -- info | warn | critical
  status         TEXT NOT NULL DEFAULT 'open', -- open | needs_human | resolved | deferred
  title          TEXT NOT NULL,
  created_by     TEXT NOT NULL,             -- peer_id | "human" | "teamd"
  resolution     TEXT,                      -- 확정된 합의/결정 요약
  decided_by     TEXT,
  decided_at     INTEGER,
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL
);

CREATE TABLE thread_comments (
  comment_id     TEXT PRIMARY KEY,          -- ULID
  thread_id      TEXT NOT NULL REFERENCES threads(thread_id),
  author         TEXT NOT NULL,             -- peer_id | "human" | "teamd"
  body           TEXT NOT NULL,
  mentions       TEXT NOT NULL DEFAULT '[]',-- JSON ["area:api","peer:mac-coder"]
  evidence_ref   TEXT,                      -- PR/커밋/evidence_id 링크
  created_at     INTEGER NOT NULL
);
```

- **자동 안건 발화**:
  1. `area_violation=1` 감지 → 해당 영역 + `shared`에 `kind='blocker', severity='critical', status='needs_human'` 자동 생성.
  2. 증거 번들의 `merge_danger.door == 'one-way'` → 해당 영역에 `kind='risk', severity='warn', status='needs_human'` 자동 생성(머지 전 사람 확인 강제).
  3. `rework >= 2` / `attempt >= 3` / `branch_state == 'drift_warn'` → `blocker`/`risk` 스레드 자동 생성 + findings/compare 링크 첨부.
- **에이전트 간 협의 전달**: 코멘트에 `mentions`로 영역(`area:api`)을 지정하면 `teamd`가 브로커 `POST /api/messages`로 해당 영역 대표 에이전트에게 `[thread:<thread_id>]` 알림을 발송한다. 에이전트 응답은 CLI/HTTP API(`POST /api/threads/{id}/comments`) 또는 태그 회신으로 스레드에 적재된다.
- **합의 축적(ADR)**: `status='resolved'`된 `agreement`·`decision` 스레드는 해당 영역의 확정 규약 목록으로 유지되어, 이후 같은 영역에 새 과제를 배정할 때 배정 메시지 요약에 링크/결론이 함께 포함된다.

## 5. 증거 계약과 검증 규칙 (v0.1 결함 수정)

reporter가 `POST /evidence` (`Authorization: Bearer <DEVICE_TOKEN>`)로 전송하는 번들:

```json
{
  "schema": 2,
  "task_id": "01J...",
  "fork_id": "fk_...",
  "fork_status": "ok",
  "target_head": "full_40_char_sha",
  "verdict_path": ".herdr/verify/<fork_id>-verdict.json",
  "verdict": {
    "schema_version": 1,
    "fork_id": "fk_...",
    "target_head": "full_40_char_sha",
    "decision": "pass",
    "reason": "...",
    "findings": [],
    "checked_commands": ["pytest -q"],
    "artifacts": ["..."],
    "merge_danger": { "door": "two-way", "blast_radius": "..." },
    "producer_model": "openai/gpt-5.4"
  },
  "intervals": [{ "attempt": 1, "phase": "exec", "started_at_ms": 0, "ended_at_ms": 0 }],
  "evidence_files": [{ "path": "...", "sha256": "...", "size": 1234 }],
  "branch": "task/01J...",
  "head": "full_40_char_sha",
  "assignee_model": "anthropic/claude-opus-4",
  "reporter_peer_id": "a1-coder",
  "reported_at": 1730000000000,
  "idempotency_key": "<fork_id>:<target_head>:<verdict_sha256>"
}
```

### teamd 검증 규칙 (6항목)

1. **장치 토큰 인증**: Bearer 토큰이 `devices` 테이블의 활성 장치와 일치하고, `reporter_host_id`가 해당 장치와 일치해야 한다.
2. **과제·커밋 결속**: `verdict.fork_id == tasks.fork_id`, `verdict.target_head`가 PR HEAD(또는 `tasks.target_head`)와 일치(7자 이상 prefix 또는 full SHA — `verdict.rs:145` 동일). 이미 재배정된 옛 `fork_id`의 늦은 증거는 거부하고 `task_audit`에 `late_evidence`로 기록.
3. **판정·근거 충실성**: `decision == 'pass'`이고 `checked_commands`·`artifacts`가 비어 있지 않아야 한다. `decision == 'rework'`면 `reworks++`(2회 도달 시 `blocked`), `fail`/`human`은 즉시 `blocked`.
4. **`merge_danger` 검증 (v0.1 역전 오류 수정)**: `dgate` `verdict.rs:448-468`에 맞춰 strict 모드에서는 **`merge_danger` 객체 존재가 필수**다(`door ∈ {one-way, two-way}`, `blast_radius` 1~500자). 누락 시 거부(`blocked`). **`door == 'one-way'`인 경우 거부하지 않고 `verified` 전이 + `risk`(`needs_human`) 스레드를 자동 생성**해 머지 전 사람 검토를 강제한다.
5. **이종 검증자 확인 (v0.1 오해 수정)**:
   - **Phase 1 (동일 장치 이종 모델)**: `verdict.producer_model`이 존재하고 `assignee_model`과 **다른 모델 계열**이어야 한다(`dgate` `normalize_model_family` 규칙 동일).
   - **Phase 2 (교차 장치 독립 검증)**: `tasks.verifier_id`가 별도 장치에 배정되며, **verifier 장치의 토큰으로 인증된 reporter**가 직접 `POST /evidence`를 제출해야만 통과한다(coder 장치에서의 로컬 파일 위조 원천 차단).
6. **원자적 저장·디스크 보관**: 원문 JSON은 A1 디스크(`$TEAMD_DATA/evidence/<task_id>/<evidence_id>.json`)에 저장하고, `evidence` 메타 insert + `tasks` 상태 갱신 + `task_audit` append를 **단일 SQLite 트랜잭션**으로 커밋한다. 같은 `idempotency_key` 재전송은 HTTP 200 idempotent 응답.

## 6. 브로커·GitHub 접점

### 6.1 peers-bridge (변경 0건)
- **읽기**: `GET /api/peers`, `GET /api/messages?limit=500`, `GET /api/stream` (SSE).
- **쓰기**: `POST /api/messages` — 본문 첫 줄에 `[task:<task_id>]` 또는 `[thread:<thread_id>]` 구조화 태그를 붙여 일반 대화와 구분한다.
- **대표 에이전트 계약**: 배정 메시지를 받은 대표 에이전트는 ① 작업 시작 시 `fork_id`를 생성(또는 회신) ② PR 본문에 `task_id:` · `fork_id:` · `area:` 메타 라인을 포함한다.

### 6.2 GitHub REST API (teamd 직접 호출, `gh` 불필요)
- `GET /repos/{owner}/{repo}/branches/{branch}` → `head_sha`
- `GET /repos/{owner}/{repo}/compare/{default}...{branch}` → `ahead_by`, `behind_by`
- `GET /repos/{owner}/{repo}/pulls?head=...&state=all` → `open_pr_number`, `mergeable_state`, `merge_commit_sha`
- `GET /repos/{owner}/{repo}/pulls/{n}/files` → 변경 파일 목록(영역 감사)
- `GET /repos/{owner}/{repo}/commits/{sha}/check-runs` → `ci_status`

### 6.3 가지 통제·머지
- **main 직접 push 금지**: GitHub ruleset(PR 필수, required review 1, required status check: `ci-full` + `teamd-area-check`)으로 집행. `HERDR_MERGE_GATE` env는 로컬 보조 가드로만 둔다.
- **영역 감사 강제**: 대상 저장소 `.github/workflows/area-check.yml`이 PR 본문의 `area:`와 영역표(`areas.json` 또는 teamd API)를 대조해 scope 밖 파일 변경 시 CI를 fail 시킨다(절차가 아니라 기술적 차단).
- **머지 실행**: 사람이 PR을 승인하면 맥에서 `dg merge-train --pr N`을 실행한다. `merge_order` 선행 영역이 머지되면 `teamd`가 후속 영역의 `behind_by`를 갱신해 `drift_warn`/`sync_needed`를 띄운다.

## 7. 신뢰 경계 (사람 관문 4곳)

| 관문 | 자동 처리 | 사람 승인/결정 |
|---|---|---|
| ① **영역표 승인** | glob 겹침 정적 검사, 브랜치 상태 조회 | `areas.approved_by` 서명(승인 전 배정 차단) |
| ② **대표 결정 대기함** | `area-violation`·`one-way`·`rework≥2`·장기 드리프트 스레드 자동 개설 | 리스크 수용/기각, 영역 분리(`shared`), `blocked` 재배정·`cancelled`·`human_closed` 확정 |
| ③ **PR 머지 승인** | 증거 검증, `area-check`, `ci-full`, `merge_sha` 기록 | GitHub required review 승인 (머지 지연 SLA 24h 초과 시 리마인드) |
| ④ **목표·일정 관리** | 마일스톤 진척률·지연 위험 자동 집계 | 마일스톤 생성, 우선순위(`P0~P2`)·마감일 조정 |

## 8. 실패 모드별 동작

| 상황 | 감지 | 동작 |
|---|---|---|
| 허브 다운 | `teamd` SSE 단절 / `POST /api/messages` 실패 | `teamd`는 증거 수신·GitHub 동기화 유지. 배정은 `queued` 유지 후 복구 시 재전송 |
| `teamd` 재시작 | reporter HTTP 오류·타임아웃 | 로컬 outbox 유지 + 지수 백오프(2s→60s) 재전송, `idempotency_key`로 1회만 반영 |
| 장치 슬립·토큰 만료 | 브로커 `offline` / heartbeat 누락 | lease 만료 → `requeued`(`attempt+1`), `attempt≥3`이면 `blocked` + `blocker` 스레드 |
| 대표 에이전트 fork 미생성 | `accepted` 후 10분 경과 | lease 만료 → `requeued` + 감사 기록 |
| `merge_danger: one-way` | `POST /evidence` 파싱 | `verified` 전이 + `risk`(`needs_human`) 스레드 자동 생성 → 사람 확인 전 머지 보류 |
| 두 영역 같은 파일 수정 | GitHub Actions `area-check` + `teamd` PR files 조회 | PR 차단, `area_violation=1`, `blocked` + `blocker` 스레드 → 사람이 `shared` 분리 |
| A1 전체 장애 | 운영자 확인 | 각 장치 dgate DB·reporter outbox + GitHub PR/브랜치에서 장부 재구성(오프사이트 스냅샷 병행) |
| 팀원·장치 교체 | `GET /api/peers` 새 `peer_id` / 토큰 폐기 | 기존 `members.active=0`, 진행 과제는 `requeued(member_replaced)`, `devices.status='revoked'` |

## 9. 구현 전 선행 3건과 단계별 로드맵

### 선행 3건 (Phase 1 진입 조건)
1. **대상 저장소 GitHub CI + 브랜치 보호**: `.github/workflows/ci.yml`(테스트) + `area-check.yml`(영역 파일 감사) + main ruleset(PR 필수, required review 1).
2. **장부·PM·브랜치 코어 (`teamd` CLI/API)**: §4 스키마 + 상태 기계 + GitHub API 동기화 + `threads` 기본 CRUD.
3. **원격 증거 수신 프로토타입**: Tailscale 바인딩 + 장치별 토큰 발급 + A1/맥 reporter → `POST /evidence` → `verified` 전이 1회 실증.

### 단계별 구현
- **Phase 1**: 선행 3건 + [ui-spec.md](ui-spec.md)의 `team.html` 4개 대시보드 뷰(목표·일정 / 할일 보드 / 영역·브랜치 현황판 / 대표 결정 대기함·논의 스레드).
- **Phase 2**: 교차 장치 `verifier` 자동 배정 + verifier 독립 reporter 제출, 선행 머지 후 리베이스 과제 자동 생성, 맥 `merge-train` 반자동 트리거, 오프사이트 SQLite 스냅샷 복제.

## 10. 적대적 검토 및 v0.1 결함 해결 매트릭스

| 항목 | 원 지적 | v0.2 해결 |
|---|---|---|
| A. 허브/A1 단일 실패점 | 허브·첨부 A1 로컬 | `teamd` 별도 SQLite + 디스크 evidence + reporter outbox + GitHub SSOT. 오프사이트 복제는 Phase 2 |
| B. 상태 기계 위반 | `delivered≠완료`, 타임아웃·종료 상태 누락 | `dispatched`/`accepted`(10분)·`running`(10/60분)·`verifying`(30분), `cancelled`·`human_closed` 추가 |
| C. 영역 비겹침 | 접두어만, 머지 전 차단 부재 | GitHub API `pulls/{n}/files` + GitHub Actions `area-check` required status check |
| D. merge-train 전제 | A1 `gh` 없음, 로컬 클론 부재 | `teamd`는 GitHub REST API 직접 조회, `dg merge-train`은 맥에서 실행 |
| E. 증거 검증 역전·위조 | `merge_danger` 조건 역전, `producer_model` 오해, localhost 모순 | `merge_danger` 필수로 교정(`one-way`→리스크 스레드), Tailscale+장치별 토큰, Phase 2 verifier 독립 제출 |
| F. `HERDR_MERGE_GATE` 우회 | 로컬 env만으론 우회 가능 | GitHub ruleset·required review·required check가 집행 |
| G. PM·논의 부재 | 평면 과제 목록, 브랜치·협의 공간 없음 | `projects`/`milestones` 계층, 영역 브랜치 생명주기, `threads` 리스크·협의 공간 통합 |

## 11. 남은 확인 사항 (최소화 — 구현 착수 전 4건)

1. **선행 ① CI 첫 대상 저장소**: `peers_bridge`부터 붙일지, 새 실습 저장소부터 붙일지.
2. **오프사이트 스냅샷 대상**: A1 `teamd.db`·`evidence/` 백업을 Proxmox로 보낼지(주기: 일 1회 / 6시간).
3. **머지 승인 지연 SLA**: `verified` 후 사람 머지 대기 리마인드 기준(기본안: 24시간).
4. **팀원 교체 시 진행 과제 처리**: `members.active=0` 시 즉시 자동 `requeued`할지, 사람 확인 후 회수할지(기본안: 즉시 `requeued` + 알림).
