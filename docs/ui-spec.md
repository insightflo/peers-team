# team.html 화면 설계 초안 v0.1

> 상태: UI 구조·와이어프레임 설계 초안 (구현 없음 · 문서 단계). 2026-12-03.
> 근거: [design.md](design.md) v0.2 (§1·§4·§6·§7). 피어 네트워크 지도는 기존 `peers-bridge` `dashboard.html`을 유지하고 상단 링크로 연결한다.

## 1. 설계 원칙

1. **대표의 5초 상황 파악**: 첫 화면을 열자마자 **① 지금 위험한 목표·일정 ② 내 결정이 필요한 건수 ③ 막힌 브랜치/과제 ④ 온라인 장치 상태**가 한눈에 들어와야 한다.
2. **행동과 판단의 분리**: 에이전트 실행 로그는 접어두고, 사람이 실제로 누르는 4개 관문(영역 승인 · 결정 대기함 · PR 머지 링크 · 목표/우선순위 조정)을 전면 배치한다.
3. **단일 정적 파일 + REST/SSE**: 기존 `peers-bridge` `dashboard.html`과 동일하게 빌드 체인 없는 단일 HTML(`team.html`)로 `teamd`가 서빙하고, `GET /api/team/stream`(SSE)으로 실시간 갱신한다.

## 2. 전역 내비게이션과 레이아웃

```
┌──────────────────────────────────────────────────────────────────────────────┐
│ peers-team  [프로젝트: 전체 ▾] [마일스톤: M1 v0.2 ▾]       [피어 지도 ↗] [⚙] │
├──────────────────────────────────────────────────────────────────────────────┤
│ KPI 스트립:  진척률 42% (5/12) │ ⚠ 지연위험 1 │ 🔴 결정대기 3 │ 🌿 드리프트 1 │
├──────────────┬───────────────┬───────────────┬───────────────┬───────────────┤
│ ① 목표·일정  │ ② 할일 보드   │ ③ 영역·브랜치 │ ④ 결정·논의(3)│ ⑤ 팀원·장치   │
├──────────────┴───────────────┴───────────────┴───────────────┴───────────────┤
│                                                                              │
│                      선택된 뷰 본문 (좌: 메인 목록/보드, 우: 상세 드로어)     │
│                                                                              │
└──────────────────────────────────────────────────────────────────────────────┘
```

- **상단 전역 필터**: `project_id` · `milestone_id` 필터가 모든 탭에 공통 적용된다.
- **KPI 스트립(클릭 필터)**:
  - `진척률`: `① 목표·일정`으로 이동
  - `⚠ 지연위험`: `status='at_risk'` 마일스톤/마감 임박 과제 필터
  - `🔴 결정대기`: `④ 결정·논의`의 **대표 결정 대기함**으로 즉시 점프(영역 미승인 + `needs_human` 스레드 + `blocked` 과제 + 머지 대기 PR 합계)
  - `🌿 드리프트`: `③ 영역·브랜치`의 `drift_warn`/`area_violation` 필터
- **우측 슬라이드 상세 드로어**: 어느 탭에서든 과제·브랜치·스레드를 클릭하면 화면 이탈 없이 우측에서 상세 정보, 근거 링크(PR·verdict·compare), append-only `task_audit` 또는 `thread_comments`를 바로 확인·처리한다.

---

## 3. 5개 뷰 상세 설계 (핵심 4개 대시보드 뷰 + 팀원·장치 뷰)

### 뷰 ① 목표·일정 (Roadmap & Progress)
*목적: 프로젝트 팀의 전체 목표, 마감일, 진척률, 병목 과제를 조망한다.*

```
[+ 마일스톤 추가]   필터: [전체] [진행중] [지연위험] [완료]

┌─ M1: v0.2 분산 검증 파이프라인  [at_risk]  D-2 (12/05) ─────────────────────┐
│ 완료 기준: A1·맥 reporter 증거 수신 + area-check CI 통과                     │
│ ████████░░░░░░░░░░  33% (2/6 done · 2 running · 1 blocked · 1 queued)        │
│ 병목: [P0][blocked] #T-04 api 스키마 마이그레이션  → 대기중: #T-07, #T-08    │
│ 영역별 진척: api [1/2 ⚠] · web [0/2] · docs [1/1 ✓] · shared [0/1]          │
└──────────────────────────────────────────────────────────────────────────────┘
```

- **표시 항목**: 마일스톤 상태 배지(`planned|active|at_risk|done`), 마감일 D-day, 완료 기준, 전체/영역별 진척 바, 선행 의존(`depends_on`)으로 막혀 있는 연쇄 대기 과제 표시.
- **사람 액션**: 마일스톤 생성/수정, 마감일·상태 변경, 병목 과제 클릭 → 드로어에서 우선순위 변경·재배정·다음 마일스톤 이관.
- **데이터 소스**: `GET /api/milestones?project_id=…` (tasks 집계 포함).

---

### 뷰 ② 할일 보드 (Task Ledger & Kanban)
*목적: 모든 과제의 현재 실행·검증 상태와 임대(lease) 건강도를 추적한다.*

- **보기 전환**: `[칸반 보드]` ↔ `[표(리스트)]` 토글.
- **칸반 6열**:
  1. `대기 (queued / requeued)` — `depends_on` 미충족 배지 표시
  2. `전달됨 (dispatched / accepted)` — 10분 lease 카운트다운 표시
  3. `실행 중 (running)` — `fork_id`, 마지막 heartbeat 경과, 60분 TTL 바
  4. `검증 중 (verifying)` — PR 링크, verifier 모델/장치
  5. `머지 대기 (verified)` — `merge_danger` 배지(`two-way` 초록 / `one-way` 주황 경고), CI 상태, GitHub PR 리뷰 바로가기
  6. `막힘 (blocked)` — 사유 태그(`rework≥2` / `area-violation` / `attempt≥3`), 연결된 `blocker` 스레드 바로가기
  - *(종료 상태 `done` / `cancelled` / `human_closed`는 상단 토글 또는 표 보기에서 조회)*
- **과제 카드 구성**: `[P0] 제목`, `영역 태그`, `담당자(장치)`, `attempt/reworks`, `lease 잔여시간`, `PR #N`.
- **우측 드로어 액션**: 배정/재배정, 우선순위 변경, `cancelled`(사유 입력), `human_closed`(사유 입력), 연결된 증거 원문 JSON 보기, `task_audit` 타임라인.
- **데이터 소스**: `GET /api/tasks`, `POST /api/tasks`, `POST /api/tasks/{id}/assign`, `POST /api/tasks/{id}/transition`.

---

### 뷰 ③ 영역·브랜치 현황판 (Areas & Repo Branches)
*목적: 저장소별 영역 경계, 브랜치 계층(`main ← area/<name> ← task/<id>`), 드리프트·충돌·머지 순서를 관리한다.*

```
저장소: insightflo/peers-bridge  [main @ 9c1e4a2]  CI: ✓ 준비됨  [+ 영역 제안] [🔄 지금 동기화]

영역      브랜치(모드)       scope_globs       상태         main 대비     PR / CI      승인
──────────────────────────────────────────────────────────────────────────────────────────────
shared    area/shared(직결)  src/shared/**     ready        +2 / -0       #41 ✓ Clean  human ✓
api       area/api(2단계)    src/api/**        active       +5 / -1       #42 ⏳ Run   human ✓
web       area/web(2단계)    src/web/**        drift_warn   +4 / -22 ⚠    #43 ✗ Dirty  human ✓
docs      area/docs(직결)    docs/**           merged       0 / 0         #39 Merged   human ✓
infra     area/infra(직결)   .github/**        provisioned  —             —            [승인 대기]
```

- **브랜치 계층 드릴다운**: `2단계(two_tier)` 영역 행을 펼치면 하위 `task/<id>` 브랜치·PR 목록이 트리로 표시된다.
- **머지 순서 시각화**: 상단 또는 하단에 `merge_order` 직렬 체인 표시 (예: `shared → api → web`).
- **사람 액션**:
  - 미승인 영역 `[영역 승인]` 버튼 (glob 겹침 정적 검사 결과 확인 후 `approved_by` 서명)
  - `drift_warn` 영역 `[리베이스 과제 생성]` 1클릭 버튼
  - `area_violation` 영역 `[충돌 파일 보기]` → `shared` 분리 스레드 열기
  - GitHub compare / PR 페이지 외부 링크
- **데이터 소스**: `GET /api/areas`, `POST /api/areas`, `POST /api/areas/{id}/approve`, `POST /api/projects/{id}/sync-github`.

---

### 뷰 ④ 대표 결정 대기함 & 영역 논의 공간 (Inbox & Threads)
*목적: 사람의 판단이 필요한 항목만 모으고, 영역별 리스크·협의를 결론까지 추적한다.*

화면은 **좌/우 2단(또는 상단 대기함 + 하단 전체 스레드)**으로 구성한다.

#### 상단: 대표 결정 대기함 (Needs Human)
다섯 가지 출처의 승인·결정 대기 건을 우선순위(`critical → warn → info`) 순으로 단일 큐에 모은다:
1. **영역 승인 대기** (`areas.approved_by IS NULL`) → `[승인]` / `[범위 수정]`
2. **리스크·협의 스레드** (`threads.status = 'needs_human'`, 예: `one-way` 변경, `area-violation`, 영역 간 스펙 충돌) → `[결론 확정]`
3. **`blocked` 과제** (rework 한도 초과, attempt ≥ 3) → `[재배정]` / `[취소]` / `[수동 종료]`
4. **머지 승인 대기 PR** (`tasks.status = 'verified'`, 특히 SLA 24h 초과 강조) → `[GitHub PR 열기 ↗]`
5. **검증 기다림** (`tasks.status = 'verifying'`인데 30분 넘게 검증이 없는 과제) → 다른 에이전트에게 검증을 맡기거나 직접 확인해 완료 처리. PR이 없는 `verified` 과제는 `완료 확인 대기`로 표시

#### 하단: 영역별 리스크·협의 공간 (Threads & Agreements)
- **필터**: `영역(전체 | 공용 | api | web | docs | shared)` · `유형(risk | agreement | blocker | decision)` · `상태(open | needs_human | resolved | deferred)`
- **스레드 상세 패널**:
  - 헤더: 유형·심각도 배지, 관련 영역 태그(`api` ↔ `web`), 연결 과제/PR/verdict 링크
  - 본문: append-only `thread_comments` (사람·각 영역 에이전트 구분 아이콘, `@area:api` 멘션 시 브로커 자동 발송 표시)
  - 결론 박스: 대표가 `resolution` 입력 후 `[합의 확정(resolved)]` → 확정된 `agreement`/`decision`은 해당 영역의 **확정 합의 목록(ADR)** 탭에 영구 보관
  - 연계 액션: `[이 결론으로 후속 과제 생성]` (예: `shared` 분리 과제, 스펙 수정 과제 1클릭 생성)
- **데이터 소스**: `GET /api/inbox`, `GET /api/threads`, `POST /api/threads`, `POST /api/threads/{id}/comments`, `POST /api/threads/{id}/resolve`.

---

### 뷰 ⑤ 팀원·장치 가동판 (Members & Devices)
*목적: `peers-bridge` 접속 상태와 장치별 reporter 토큰·가동률(capacity)을 관리한다.*

- **장치 카드(host_id 기준)**: 온라인/오프라인 상태(브로커 실시간), Tailscale IP, reporter 마지막 통신 시각, 활성 토큰 상태(`[토큰 재발급]` / `[폐기]`).
- **하위 팀원(members) 행**: `peer_id`, `role`, `skills`, 현재 가동률(`진행 과제 수 / capacity` — 실시간 쿼리 집계), 교체 시 비활성화 이력 토글.
- **데이터 소스**: `GET /api/devices`, `POST /api/devices/{id}/rotate-token`, `GET /api/members`, `PATCH /api/members/{id}`.

---

## 4. `teamd` HTTP / SSE API 계약 요약

| 영역 | 엔드포인트 | 용도 |
|---|---|---|
| 실시간 | `GET /api/team/stream` | SSE — 장부·브랜치·스레드·대기함 변경 푸시 |
| 요약 | `GET /api/team/overview` | 상단 KPI 스트립 + 대표 결정 대기함 집계 |
| PM | `GET/POST /api/projects`, `GET/POST/PATCH /api/milestones` | 프로젝트·마일스톤·일정 관리 |
| 영역·브랜치 | `GET/POST /api/areas`, `POST /api/areas/{id}/approve`, `POST /api/projects/{id}/sync-github` | 영역 승인·GitHub API 브랜치 동기화 |
| 과제 | `GET/POST /api/tasks`, `POST /api/tasks/{id}/assign`, `POST /api/tasks/{id}/transition`, `GET /api/tasks/{id}/audit` | 과제 배정·상태 전이·감사 조회 |
| 논의·대기함 | `GET /api/inbox`, `GET/POST /api/threads`, `POST /api/threads/{id}/comments`, `POST /api/threads/{id}/resolve` | 리스크·협의 스레드·결론 확정 |
| 증거(원격) | `POST /evidence`, `POST /heartbeat` | 장치별 `DEVICE_TOKEN` 인증 전용(Tailscale) |
| 팀원·장치 | `GET /api/devices`, `POST /api/devices`, `GET/PATCH /api/members` | 장치 토큰 발급·폐기, 팀원 역할·capacity |

## 5. Phase 1 vs Phase 2 UI 범위

- **Phase 1 (최소 완성)**: 전역 필터 + KPI 스트립 + 5개 뷰 전부 제공(단, 리베이스 과제 생성·`merge-train` 실행은 수동 버튼/외부 링크, 교차 장치 verifier 배정 UI는 비활성).
- **Phase 2 (확장)**: `verifying` 열의 교차 장치 verifier 자동 추천, 선행 머지 후 리베이스 일괄 트리거, 마일스톤 간트/타임라인 시각화 보강.
