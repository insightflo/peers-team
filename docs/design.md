# peers-team 설계안 v0.1

> 상태: 설계 초안(구현 없음). 2026-12-01. 검토 대상은 이 문서와 `scenarios.md`다.
> 근거 파일은 `peers_bridge/` 와 `dgate/` 기준이며 줄 번호는 작성 시점 기준이다.

## 1. 결론

- peers-team은 **peers-bridge 허브 위의 과제 장부(ledger) 층**이다. 허브는 디렉터리·전송·대시보드를 맡고, peers-team은 **과제의 상태·임대(lease)·증거·영역**을 맡는다. dgate는 장치별 실행기 그대로 두고 코드를 고치지 않는다. dgate의 역할계약서·verdict JSON·fork/재작업 한도 개념만 과제 프로토콜로 차용한다.
- 신뢰의 뿌리는 허브가 아니다. **verdict 원문 + fork_id + target_head + 실행 증거**를 받아야 과제가 `verified`가 되고, 머지 승인은 GitHub 보호 규칙이 집행한다. 에이전트 자기 보고(self-report)로는 `done`이 될 수 없다.
- 첫 버전(v0)은 **스케줄러 없이 ledger·lease·audit·재시도**만 넣는다. 배정은 사람(또는 리드 에이전트)이 한다. 사람 승인 지점은 두 곳: ① 영역표 승인 ② 머지 승인(GitHub required review).
- 구현 전 **선행 3건**이 필요하다: ① 대상 저장소 GitHub CI + 브랜치 보호 ② 과제 ledger(임대·감사) ③ 검증 증거 수신 경로. 이게 끝나야 팀 층 첫 증분을 만든다.

## 2. 범위

| 포함 | 제외 |
|---|---|
| `teamd`(A1, Python 표준 라이브러리 단일 파일) + 자체 SQLite | dgate 코드 수정 |
| `reporter`(각 장치, dgate 파일을 읽어 증거 push) | 허브에 스케줄러 지능 넣기 |
| `team.html`(Team 탭; 지도는 peers-bridge 대시보드 그대로, 링크만) | GOAT 설치·통합(보류) |
| 데이터 모델 3개(팀원·과제 ledger·영역표) + 증거 계약 | 장치 원격 제어·GUI 조작 |
| 브로커 접점: 기존 API만 사용(수정 최소화) | 운영 반영(이번엔 문서만) |

## 3. 구성 요소

```
사용자 ──▶ 대시보드(team.html Team 탭) ──▶ teamd (A1 localhost)
                                             │  자체 SQLite: members/tasks/areas/evidence/audit
                                             │  읽기 전용 구독: GET /api/peers, /api/messages, /api/stream (SSE)
                                             │  발송: POST /api/messages (허브 토큰)
                                             ▼
                                   peers-bridge 브로커(broker.remote-hub.ts)
                                             │ /register /heartbeat /poll-messages /mark-message-delivered
                 ┌─────────────┬──────────────┼──────────────┬─────────────┐
               맥(A1 외)      A1(대표 에이전트)  Windows       Proxmox      Instabox
                 │              │              │              │             │
             openbot_bridge  openbot_bridge   ...            ...          ...
                 │              │
             reporter ──────▶ teamd (증거 push, localhost 전용 엔드포인트)
                 │
             dgate (forks DB, .herdr/verify/<fork_id>-verdict.json, dg merge-train)
```

- **teamd**: 과제 ledger의 유일한 작성자. 브로커를 읽기 전용으로 구독해 피어 상태·메시지를 보고, 배정 메시지는 브로커 `POST /api/messages`로 보낸다. 증거 수신용 localhost 엔드포인트(`POST /evidence`)를 따로 연다(브로커 수정 0을 위해).
- **reporter**: 각 장치에서 dgate의 `forks` 상태·`fork_intervals`·verdict 파일을 읽어 teamd로 push한다. 로컬 outbox 파일에 먼저 쓰고 멱등 키로 재전송한다(허브 다운 대비). dgate를 호출만 하고 고치지 않는다.
- **team.html**: Team 탭. 과제 목록·상태·증거 링크·영역표. 피어 지도는 기존 대시보드 유지.
- **브로커**: `broker.remote-hub.ts` 그대로. teamd는 `HUB_TOKEN`(`CLAUDE_PEERS_HUB_TOKEN`)을 받아 `Authorization: Bearer`로 호출한다(`route()` L1382-1393). 변경이 필요해도 최대 1건(§7).

## 4. 데이터 모델 (SQLite, teamd 소유)

### 4.1 팀원 `members` — 피어 1행에 1:1

```sql
CREATE TABLE members (
  peer_id      TEXT PRIMARY KEY,   -- 브로커 peers.id (kind='openbot' 자식)
  host_id      TEXT NOT NULL,      -- 브로커 peers.host_id (장치)
  agent_id     TEXT NOT NULL,      -- OpenBot agent id
  display_name TEXT NOT NULL,
  role         TEXT NOT NULL DEFAULT 'coder',  -- lead|sublead|coder|verifier|advisor|explore
  skills       TEXT NOT NULL DEFAULT '[]',     -- JSON ["python","react","docs"]
  capacity     INTEGER NOT NULL DEFAULT 1,     -- 동시 과제 한도
  active_tasks INTEGER NOT NULL DEFAULT 0,
  created_at   INTEGER NOT NULL
);
```

- 브로커 `peers.role` 컬럼(기본값 `'peer'`, 대시보드 폼 기본 `'openbot'`)은 그대로 두고, teamd가 역할 어휘를 따로 가진다. 두 역할 열을 동기화하지 않는다(허브는 표시용).
- 역할 어휘는 dgate `roster.rs:25-33` `RoleSlot { Lead, Explore, Coder, Verifier, Advisor }`에서 가져오되, 세션 역할 `HERDR_ROLE=sublead`(`hook.rs:462-465`)와 맞추기 위해 `sublead`를 추가한다. **dgate `.herdr/roles/`에는 `carbon.md/explore.md/lead.md/verifier.md`만 있어 `coder.md`·`sublead.md`가 없다** — 어휘 결정은 §12 미결정 사항.

### 4.2 과제 ledger `tasks`

```sql
CREATE TABLE tasks (
  task_id       TEXT PRIMARY KEY,            -- teamd 생성 ULID
  title         TEXT NOT NULL,
  area_id       TEXT REFERENCES areas(id),
  assignee_id   TEXT REFERENCES members(peer_id),
  verifier_id   TEXT REFERENCES members(peer_id),  -- assignee와 다른 장치/세션
  status        TEXT NOT NULL DEFAULT 'queued',
    -- queued|dispatched|accepted|running|verified|done|blocked|requeued
  attempt       INTEGER NOT NULL DEFAULT 0,
  broker_msg_id INTEGER,                -- 브로커 messages.id (배정 메시지)
  fork_id       TEXT,                   -- reporter가 보고한 dgate fork_id
  target_head   TEXT,                   -- 검증 대상 커밋
  branch        TEXT,                   -- area/<이름> 또는 task/<id>
  pr_number     INTEGER,
  merge_sha     TEXT,                   -- 머지 완료 커밋 (done 조건)
  lease_until   INTEGER,                -- 임대 만료 ms
  last_heartbeat INTEGER,
  reworks       INTEGER NOT NULL DEFAULT 0,
  created_by    TEXT NOT NULL,          -- 사람 또는 리드 peer_id
  created_at    INTEGER NOT NULL,
  updated_at    INTEGER NOT NULL
);
CREATE TABLE task_audit (
  seq INTEGER PRIMARY KEY, task_id TEXT NOT NULL, at INTEGER NOT NULL,
  actor TEXT NOT NULL, event TEXT NOT NULL, detail TEXT  -- JSON
);
```

- **상태 기계** (적대적 검토 B 대응). 브로커의 `delivered=1`은 OpenBot 큐 수신일 뿐 응답 완료가 아니다(`OpenBotClient.send()` L308-331이 `deliveries[]`만 확인하고 바로 성공 처리, L670에서 `/mark-message-delivered`). 그래서 다섯 단계로 나눈다.

| 상태 | 진입 조건 | 근거 |
|---|---|---|
| `queued` | 과제 생성, 배정 대상 미정 | teamd |
| `dispatched` | 배정 메시지를 `POST /api/messages`로 보냄, `broker_msg_id` 기록 | 브로커 `insertMessageRow` |
| `accepted` | 해당 메시지 `delivered=1` 관측 | `GET /api/messages?limit=` 폴링 / `/api/stream` |
| `running` | reporter가 `fork_id` 보고 + `fork_intervals.phase='exec'` | `db.rs:417-427` |
| `verified` | verdict 원문 `decision='pass'` 수신 + §5 증거 검증 통과 | `verdict.rs:563` |
| `done` | PR 머지 + `merge_sha` 기록 + 영역표 반영 | GitHub |
| `blocked` | rework 한도 초과·verdict `fail`/`human`·영역 충돌 | `backprop.rs:14` exit 3 |
| `requeued` | 임대 만료·무응답 → `queued`로 재진입(attempt+1) | teamd |

- **임대(lease)**: `running` 진입 시 `lease_until = now + TTL`. TTL은 dgate fork TTL을 그대로 쓴다: 탐색형 10분(`engine.rs:39 TTL_EXPLORE_MS`), 코딩형 60분(`TTL_CODING_MS`). reporter는 dgate `touch_fork`(L1774) 시점에 heartbeat를 보낸다. 만료·3회 연속 미수신 → `requeued`. dgate의 `settle_orphans()`(L2057)가 `closed_by='ttl'`로 닫는 것과 같은 규칙이다.
- **재작업 한도**: dgate `DEFAULT_MAX_REWORKS=2`(`pipeline.rs:26`), `apply_verdict_to_fork`에서 `rework_count >= max_reworks`면 에스컬레이션(`engine.rs:2876`). teamd는 같은 값(2)을 쓰고 초과 시 `blocked`.
- **audit**: 모든 상태 전이를 `task_audit`에 append-only로 남긴다. 갱신·삭제 없음.

### 4.3 영역표 `areas`

```sql
CREATE TABLE areas (
  area_id      TEXT PRIMARY KEY,
  project      TEXT NOT NULL,
  name         TEXT NOT NULL,          -- api / web / docs / shared
  scope_globs  TEXT NOT NULL,          -- JSON ["src/api/**"]
  branch       TEXT NOT NULL,          -- area/<name>
  device_id    TEXT,                   -- 담당 장치 host_id (nullable = 미배정)
  base_commit  TEXT NOT NULL,          -- 분기 기준 커밋
  depends_on   TEXT NOT NULL DEFAULT '[]', -- JSON [area_id] 머지 순서
  approved_by  TEXT,                   -- 사람 승인자 (NULL이면 배정 불가)
  created_at   INTEGER NOT NULL
);
```

- **비겹침 검사** (적대적 검토 C 대응). 1단계는 dgate `scopes_overlap()`(`suggest_sublead.rs:54-56`, 접두어 비교)과 같은 규칙으로 glob 겹침을 거른다. 2단계는 영역 가지의 변경 파일 목록(`git diff --name-only base..head`)이 선언 scope 밖이면 위반으로 표시한다. 3단계(미결정)는 import 정적 분석. 공용 타입·스키마·마이그레이션은 **`shared` 영역**으로 분리해 직렬 머지한다.
- `approved_by`가 NULL인 영역에는 과제를 배정할 수 없다(사람 승인 지점 ①).

## 5. 증거 계약 (적대적 검토 E 대응)

reporter가 teamd `POST /evidence`로 보내는 번들. **`verified`는 이 번들이 온전할 때만** 진입한다.

```json
{
  "schema": 1,
  "task_id": "01J…",
  "fork_id": "…",                         // dgate forks.fork_id
  "fork_status": "ok",                    // forks.status 원문
  "target_head": "sha",                   // verdict.target_head 또는 HEAD
  "verdict_path": ".herdr/verify/<fork_id>-verdict.json",
  "verdict": { /* 원문 그대로: decision, reason, findings, checked_commands, artifacts, merge_danger, producer_model */ },
  "intervals": [ {"attempt":1,"phase":"exec","started_at_ms":…,"ended_at_ms":…} ],
  "evidence_files": [ {"path":"…","sha256":"…","size":…,"content_base64?":…} ],
  "branch": "area/api", "head": "sha",
  "reporter_peer": "a1-coder", "reported_at": 1730000000000,
  "idempotency_key": "<fork_id>:<target_head>:<verdict_sha256>"
}
```

- teamd 검증 항목: ① verdict 원문의 `fork_id`·`target_head`가 과제 기록과 일치 ② `producer_model`이 assignee와 다른 세션/장치(verifier 분리) ③ `decision='pass'` ④ `merge_danger` 없음(backprop의 strict 게임과 같은 기준, `backprop.rs:14`) ⑤ `checked_commands`·`artifacts` 비어 있지 않음.
- 실패 시 `blocked` + audit. self-report(메시지 텍스트로 "끝났다")는 상태를 바꾸지 않는다.
- 멱등: 같은 `idempotency_key`는 중복 저장하지 않는다.

## 6. 브로커 접점 (수정 최소화)

| 방향 | API | 비고 |
|---|---|---|
| 읽기 | `GET /api/peers`(`dashboardPeers()`), `GET /api/messages?limit=`(`recentMessages`), `GET /api/stream`(SSE) | teamd 구독. 읽기만 하므로 허브 상태를 오염시키지 않는다 |
| 쓰기 | `POST /api/messages`(`resolveRecipient`+`insertMessageRow`) | 호스트 주소로 보내면 `representativeChild()`(L446-449)가 대표 에이전트로 리다이렉트 |
| 쓰기 | `PATCH /api/peers/{id}`로 `role` 표시 갱신(선택) | 동기화하지 않음. 표시용 |
| 안 함 | `/mark-message-delivered`·`/register`·`/heartbeat` | bridge 전용. teamd는 건드리지 않음 |

- **v0 브로커 변경 0건.** 필요해도 최대 1건: 메시지에 `kind`/`ref_id` 메타 컬럼 추가(과제 배정 메시지를 일반 대화와 구분). 지금은 메시지 본문 첫 줄 `[task:<task_id>]` 태그로 구분한다.
- 오프라인 장치: 브로커는 미전달 메시지를 `messages.delivered=0`으로 보관하고 호스트가 재접속하면 `handlePollMessages()`(L774)로 흘려보낸다. teamd는 별도 큐를 두지 않고 이를 신뢰하되, `accepted` 미진입이 lease만료를 넘으면 `requeued`한다.

## 7. 가지 통제·머지 (적대적 검토 D·F 대응)

- 영역 가지 `area/<이름>`은 PR로만 머지. **main 직접 push 금지**는 GitHub ruleset으로 강제한다. `HERDR_MERGE_GATE`(`hook.rs:461 run_guard()`)는 리드 세션 env일 뿐이라 다른 장치 셸은 우회되므로 보조 수단으로만 둔다.
- 머지는 `dg merge-train --pr N`(`merge_train.rs:216`)을 쓴다. 절차: `update_branch → add_label(ci-full) → wait_for_ci_run → check_merge_state==Clean → squash_merge(--delete-branch)`. **이 저장소(peers_bridge)엔 `.github/workflows`가 없고 CI가 없다** → 선행 ①.
- merge-train은 `fork_id`·`merge_commit_sha`를 기록하지 않는다(`MergeTrainReport` L165에 `ci_run_id`만). teamd가 보완한다: PR 본문에 `task_id:`·`fork_id:`·`area:` 메타를 강제하고, 머지 후 `gh pr view --json mergeCommit`으로 `merge_sha`를 받아 ledger에 기록한다.
- 여러 영역 PR: `depends_on` 순서로 직렬 머지. 머지 후 남은 영역은 리베이스 과제(`rebase:<area>` 제목, 자동 생성)를 만나고, 충돌하면 `blocked`로 올린다. 마지막에 통합 검증 과제(전체 CI + verifier)를 하나 둔다.
- 가지 수명: `base_commit`이 main HEAD와 20커밋 이상 벌어지면 재동기화 권고.
- 장치별 토큰: gh 토큰은 장치마다 최소 권한(contents: write, PR만)으로 둔다. 브로커 토큰은 하나뿐이라 v0에서는 teamd만 갖고 reporter는 teamd 전용 엔드포인트(localhost)로 보고한다.

## 8. 신뢰 경계

| 단계 | 자동 | 사람 승인 |
|---|---|---|
| 팀원 등록 | 브로커 피어 → members 동기화(대표 에이전트 1개) | 추가 팀원 등록은 사람이 |
| 프로젝트 → 영역표 | glob 겹침 검사, 제안 | **① 영역표 승인**(`approved_by`) |
| 과제 배정 | 사람/리드가 지정, teamd는 capacity·role만 검사 | — |
| 실행·검증 | dgate fork·verdict, reporter 증거 push | — |
| `verified` → 머지 | teamd 증거 검증, PR 생성, merge-train | **② 머지 승인**(GitHub required review) |
| `blocked` | audit 기록 | 사람이 재배정·폐기·영역 분리 결정 |

## 9. 실패 모드별 동작

| 상황 | 동작 |
|---|---|
| 허브 다운 | teamd(A1에 있음)는 증거 수신·ledger 유지. reporter는 outbox에 쌓고 멱등 재전송. 배정 메시지는 브로커 복구 뒤 발송 재시도 |
| 장치 슬립·로그인 만료 | 호스트 `status='offline'`(`cleanStalePeers()` L194). 과제는 `accepted` 미진입 또는 heartbeat 미수신 → lease 만료 → `requeued`(attempt+1). `attempt ≥ 3`이면 `blocked` |
| 한도 소진(rework > 2) | `blocked` + audit. dgate `apply_verdict_to_fork` 에스컬레이션(exit 3)과 동일 |
| 검증자 = 담당자 | teamd가 증거 거부(`producer_model`·peer_id 검사) → `blocked` |
| 두 영역 같은 파일 수정 | 변경 파일 감사에서 위반 → PR에 `area-violation` 라벨, merge-train 중단, `blocked` → 사람이 `shared` 영역으로 분리 |
| 허브 재시작 중 보고 유실 | reporter outbox + `idempotency_key`로 재전송, teamd 중복 무시 |
| 대표 에이전트 응답 없음 | `queued`로 유지. 사람이 다른 팀원 재배정 |

## 10. 선행 3건 (구현 전)

1. **GitHub CI + 브랜치 보호**(대상 저장소마다): merge-train이 `ci-full` 라벨·`check_merge_state==Clean`을 요구한다. peers_bridge엔 `.github/workflows` 없음 → `python3 -m unittest`를 돌리는 워크플로 + main ruleset(PR만, required review 1)이 먼저다.
2. **과제 ledger**: §4.2 스키마 + 상태 기계 + lease + audit. UI 없이 CLI(`teamd add/assign/status`)로 먼저.
3. **검증 증거 수신**: reporter 프로토타입 1개(A1) → teamd `POST /evidence` → `verified` 전이 1회 관측.

그 뒤 팀 층 첫 증분: `team.html` Team 탭, 다중 장치 reporter, 영역표 UI.

## 11. 적대적 검토 7항목 대응

| # | 지적 | 이 설계의 답 | 상태 |
|---|---|---|---|
| A | 허브 단일 실패점, 첨부 A1 로컬 | teamd는 허브와 같은 A1에 두되 ledger는 별도 SQLite. reporter outbox·멱등. DB 스냅샷/오프사이트 복제는 선행 ②에 포함(미구현) | 부분 — 복제는 미결정 |
| B | 상태 기계 위반(delivered≠완료) | §4.2 다섯 단계 분리, lease TTL, heartbeat, done은 머지 후만 | 대응 |
| C | 영역 비겹침(접두어만) | §4.3 glob + 변경 파일 감사 + `shared` 영역. import 분석은 미결정 | 부분 |
| D | merge-train 전제(CI·PR), fork_id/merge_sha 누락 | 선행 ① CI·보호, PR 본문 메타 강제, teamd가 `merge_sha` 기록 | 대응(선행 필요) |
| E | self-report 보고 | §5 증거 번들 + verifier 분리 + teamd 검증, self-report는 상태 불변 | 대응 |
| F | `HERDR_MERGE_GATE` env 우회 | GitHub ruleset·required review가 집행, env는 보조. 장치별 최소 권한 토큰 | 대응(선행 필요) |
| G | 스케줄러 없는 팀 층의 가치 | v0는 ledger·lease·audit·재시도만. 배정은 사람/리드. 가치는 "상태 추적 + 독립 검증 + 재시도" | 대응 |

## 12. 미결정 사항 (사용자 확인 필요)

1. **CI 도입 범위**: peers_bridge·dgate·새 저장소 전부? 워크플로 내용(유닛 테스트만 / lint 포함)?
2. **역할 어휘**: dgate 로스터(Lead/Explore/Coder/Verifier/Advisor) + `sublead`? `.herdr/roles/`에 없는 `coder.md`·`sublead.md`를 만들 것인가?
3. **리드를 에이전트로 둘지**: 사람 리드만 v0 / A1 대표 에이전트를 lead로?
4. **영역 판정 도구 수준**: v0 glob + 변경 파일 감사, import 분석은 v1?
5. **대표 에이전트 외 추가 팀원 등록**: 호스트당 1개 유지 / 다수 허용(`createManagedPeer`로 가능)?
6. **merge-train 실행 위치**: A1(gh·repo 필요) vs 맥. A1에 gh 로그인이 되어 있는지 확인 필요.
7. **증거 저장소 크기**: evidence 파일을 SQLite에 넣을지 디스크 파일로 둘지.
8. **허브 DB 복제**: A1 로컬 `ATTACHMENT_DIR`·DB 스냅샷을 어디에 둘지(라즈베리파이 Proxmox?).
9. **`shared` 영역 운영**: 누가 담당하나(사람 / 리드 에이전트)?
10. **브로커 `kind`/`ref_id` 컬럼 추가**: v0는 메시지 태그로 충분한지, 아님 브로커 1건 수정을 승인할지.
11. (시나리오 점검에서 추가) 사람이 `dg close --ok`로 수동 종료한 fork의 상태 — `human_closed`를 둘지, 무조건 `blocked`로 둘지.
12. (추가) PR 생성 시점 영역 감사를 GitHub required status check(`teamd-area-check`)로 기술적 강제할지 — CI 설계 범위에 포함되는지.
13. (추가) 늦은 증거·옛 fork PR, 대표 에이전트 계약(fork_id 회신·PR 메타 의무) 규칙을 `design.md` 정문에 넣을지.
