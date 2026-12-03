# peers-team UI/UX 외부 디자인 전달서 (Handoff Bundle)

> 이 파일 하나로 v0 · Stitch · Claude · GPT · Figma 디자이너에게 화면 구성/리디자인을 바로 의뢰할 수 있습니다.
> 아래 **§1 복사·붙여넣기용 프롬프트**를 그대로 붙여넣고, 함께 생성된 `docs/handoff-screens/01~05.png` 5장(및 원할 경우 `web/team.html`)을 첨부하세요.

---

## 1. 바로 복사해 쓰는 AI 디자인 의뢰 프롬프트

```text
너는 개발팀 관제 대시보드 전문 시니어 프로덕트 디자이너이자 프론트엔드 엔지니어다.
아래 제품 명세와 실제 API 계약을 바탕으로 `web/team.html`을 리디자인해 달라.

[제품 정의]
- 이름: peers-team (분산 AI 개발팀 PM · 관제탑)
- 목적: 여러 장치(Mac · A1 서버 · Windows)에 흩어진 AI 코더/검증 에이전트들을
  사람(대표)이 핵심 관문(영역 승인 · 결정/협의 · 머지 승인 · 목표/일정)만 잡고
  운영하는 팀 관리 대시보드.

[절대 지켜야 할 7대 UX/시각 조건]
1. 색상 팔레트(중요): 다크 모드 금지. 따뜻한 종이 톤의 밝은 라이트 테마를 유지한다.
   - 배경 --paper: oklch(97.6% .006 85), 패널 --panel: oklch(94.8% .008 85),
     카드 --card: oklch(99.2% .003 85), 본문 --ink: oklch(24% .012 60),
     보조 --ink-2: oklch(46% .012 60), 구분선 --rule: oklch(87% .012 80),
     포인트: ok(초록 oklch 50% .12 150) / auto(청록 48% .09 205) /
     human·warn(주황 58% .16 45) / danger(빨강 54% .17 25) / agent(보라 52% .10 290).
2. 풀 와이드 고밀도 + 다건 대응:
   - 화면 좌우 여백을 남기지 말고 100vw × 100dvh 꽉 채운다.
   - 과제 50건·영역 10개·결정 30건 이상이어도 무너지지 않게
     컴팩트한 행 높이, 전역 검색창, 필터, 좌/우 독립 스크롤을 설계한다.
3. 고정 우측 인스펙터(팝오버/오버레이 드로어 금지):
   - 좌측 메인 영역 + 우측 고정 상세 패널(약 420px) 2분할을 기본으로 한다.
   - 목록에서 다른 항목을 클릭해도 화면을 덮는 팝업 없이 우측 패널 내용만 교체된다.
4. 탭 ① 목표·일정:
   - 마일스톤별 진척률·마감 D-day·병목 과제·연쇄 대기를 한눈에 보여준다.
   - 각 마일스톤이 에이전트들에게 전파되었는지(`last_broadcast_at`, `notified_count`)
     배지와 [목표 전파] 버튼, 추가 시 [생성 즉시 에이전트 전파] 옵션을 제공한다.
5. 탭 ② 할일 보드:
   - "누가(담당자) · 어디서(장치 + 영역/브랜치) · 무엇을(과제 + 현재 상태)"가
     1초 만에 파악되어야 한다.
   - 상단 LIVE 실행 중 스트립 + 기본 보기는 [담당자·장치별] 그룹(영역별/상태 칸반/고밀도 표 전환).
6. 탭 ③ 영역·브랜치:
   - "영역(코드 경계 scope_globs · 소유 장치 · 승인 · 머지 순서)"과
     "Git 브랜치(main ← area/* ← task/* 트리 · +ahead/-behind · PR/CI/충돌)"를
     한 목록에 섞지 말고 두 구획으로 명확히 분리한다.
7. 탭 ④ 결정·논의 & 탭 ⑤ 팀원·장치:
   - ④ 결정·논의: [🔴 미결정]과 [✅ 결정 완료 / ADR]을 명확히 분리하고,
     모든 항목과 우측 고정 패널 상단에 영향 범위(마일스톤 · 관련 영역들 · 과제 · PR · one-way 여부)를 표시한다.
   - ⑤ 팀원·장치: 허브(teamd/peers-bridge) ↔ 장치 노드(A1/Mac/Windows) ↔ 하위 에이전트를
     보여주는 라이트 톤 SVG 토폴로지 + 클릭 시 우측 패널에서 팀원 가동률·토큰 재발급 확인.

[기술 제약]
- 빌드 체인·외부 CDN 프레임워크 0개(순수 단일 HTML + CSS + Vanilla JS).
- 아래 §3의 실제 REST/SSE 엔드포인트와 JSON 필드명을 변경 없이 그대로 사용한다.
- `file://` 직접 열기 시 `http://127.0.0.1:8787`로 자동 연결되게 유지한다.
- 모든 동적 문자열은 HTML 이스케이프 처리(XSS 방지).
```

---

## 2. 현재 화면 구조 & 스크린샷 (5개 탭)

함께 첨부할 현재 기준 스크린샷 (`1440×900`, 따뜻한 라이트 톤):
- `docs/handoff-screens/01-roadmap.png` — ① 목표·일정 (마일스톤 · 에이전트 전파 · 병목)
- `docs/handoff-screens/02-tasks.png` — ② 할일 보드 (LIVE 스트립 · 담당자/장치별 그룹)
- `docs/handoff-screens/03-areas.png` — ③ 영역·브랜치 (영역 경계 vs Git 브랜치 트리 분리)
- `docs/handoff-screens/04-inbox.png` — ④ 결정·논의 (미결정/결정완료 분리 · 영향 범위 · 우측 고정 인스펙터)
- `docs/handoff-screens/05-devices.png` — ⑤ 팀원·장치 (허브-장치-에이전트 SVG 토폴로지)

---

## 3. 실제 `teamd` API 계약 & 라이브 JSON 샘플

### 엔드포인트 목록
- `GET /api/team/stream` — SSE (`event: update`)
- `GET /api/team/overview?project_id=&milestone_id=`
- `GET /api/milestones?project_id=`, `POST /api/milestones` (`notify_agents?: bool`), `POST /api/milestones/{id}/broadcast`
- `GET /api/tasks?project_id=&milestone_id=&status=`, `POST /api/tasks`, `POST /api/tasks/{id}/assign`, `POST /api/tasks/{id}/transition`, `GET /api/tasks/{id}/audit`, `GET /api/tasks/{id}/evidence`
- `GET /api/areas?project_id=`, `POST /api/areas`, `POST /api/areas/{id}/approve`, `POST /api/projects/{id}/sync-github`
- `GET /api/inbox?project_id=`
- `GET /api/threads?project_id=&area_id=&kind=&status=`, `POST /api/threads`, `GET /api/threads/{id}`, `POST /api/threads/{id}/comments`, `POST /api/threads/{id}/resolve`
- `GET /api/devices`, `POST /api/devices`, `POST /api/devices/{host_id}/rotate-token`
- `POST /api/dev/reset-seed`

### 실제 응답 JSON 샘플

#### `GET /api/team/overview`
```json
{
  "filters": {
    "project_id": null,
    "milestone_id": null
  },
  "kpi": {
    "total_tasks": 8,
    "done_tasks": 2,
    "done": 2,
    "total": 8,
    "pct": 25,
    "at_risk_milestones": 1,
    "at_risk": 1,
    "inbox_count": 5,
    "drift_areas": 1,
    "drift_count": 1,
    "blocked_tasks": 1,
    "active_tasks": 2,
    "verified_tasks": 1,
    "unapproved_areas": 1,
    "online_devices": 3,
    "total_devices": 3
  },
  "inbox_counts": {
    "total": 5,
    "area_approval": 1,
    "thread": 2,
    "blocked_task": 1,
    "merge_pr": 1
  },
  "task_counts_by_status": {
    "blocked": 1,
    "done": 2,
    "queued": 2,
    "verifying": 1,
    "running": 1,
    "verified": 1
  },
  "projects": [
    {
      "project_id": "peers-bridge",
      "repo": "insightflo/peers-bridge",
      "default_branch": "main",
      "ci_ready": 1,
      "drift_warn_n": 20,
      "created_at": 1795076497546
    }
  ],
  "milestones": [
    {
      "milestone_id": "M1",
      "project_id": "peers-bridge",
      "title": "v0.2 분산 검증 파이프라인",
      "status": "at_risk",
      "due_at": 1796458897546,
      "pct": 33,
      "done_count": 2,
      "total_count": 6
    },
    {
      "milestone_id": "M2",
      "project_id": "peers-bridge",
      "title": "Phase 2 교차 장치 자동화",
      "status": "planned",
      "due_at": 1797495697546,
      "pct": 0,
      "done_count": 0,
      "total_count": 2
    }
  ]
}
```

#### `GET /api/milestones` (1건 예시)
```json
{
  "milestones": [
    {
      "milestone_id": "M1",
      "project_id": "peers-bridge",
      "title": "v0.2 분산 검증 파이프라인",
      "goal_criteria": "A1·맥 reporter 증거 수신 + area-check CI 통과 + 머지 트레인 1회 실증",
      "due_at": 1796458897546,
      "status": "at_risk",
      "last_broadcast_at": null,
      "notified_count": 0,
      "created_at": 1795422097546,
      "updated_at": 1796282497546,
      "done_count": 2,
      "total_count": 6,
      "blocked_count": 1,
      "running_count": 2,
      "queued_count": 0,
      "verified_count": 1,
      "pct": 33,
      "area_progress": [
        {
          "area_id": "docs",
          "area_name": "docs",
          "done": 1,
          "total": 1,
          "blocked": 0
        },
        {
          "area_id": "shared",
          "area_name": "shared",
          "done": 1,
          "total": 2,
          "blocked": 0
        },
        {
          "area_id": "api",
          "area_name": "api",
          "done": 0,
          "total": 2,
          "blocked": 1
        },
        {
          "area_id": "web",
          "area_name": "web",
          "done": 0,
          "total": 1,
          "blocked": 0
        }
      ],
      "bottlenecks": [
        {
          "task_id": "T-04",
          "title": "api 스키마 마이그레이션 (users.legacy_col 정리)",
          "priority": "P0",
          "status": "blocked",
          "area_id": "api",
          "area_name": "api",
          "waiting_task_ids": [
            "T-07",
            "T-08"
          ],
          "waiting_tasks": [
            "T-07",
            "T-08"
          ]
        }
      ]
    }
  ]
}
```

#### `GET /api/tasks` (2건 예시)
```json
{
  "tasks": [
    {
      "task_id": "T-04",
      "project_id": "peers-bridge",
      "milestone_id": "M1",
      "area_id": "api",
      "parent_task_id": null,
      "title": "api 스키마 마이그레이션 (users.legacy_col 정리)",
      "priority": "P0",
      "due_at": 1796372497546,
      "depends_on": [
        "T-02"
      ],
      "assignee_id": "a1-coder",
      "verifier_id": "mac-verifier",
      "status": "blocked",
      "attempt": 2,
      "broker_msg_id": 104,
      "fork_id": "fk_api_04",
      "target_head": "deadbeef00112233445566778899aabbccddeeff",
      "branch": "task/T-04",
      "pr_number": 42,
      "merge_sha": null,
      "lease_until": null,
      "last_heartbeat": 1796278897546,
      "reworks": 2,
      "close_reason": null,
      "created_by": "human",
      "created_at": 1796026897546,
      "updated_at": 1796282497546,
      "area_name": "api",
      "assignee_name": "A1 코더",
      "assignee_host": "a1",
      "milestone_title": "v0.2 분산 검증 파이프라인",
      "thread_count": 1
    },
    {
      "task_id": "T-02",
      "project_id": "peers-bridge",
      "milestone_id": "M1",
      "area_id": "shared",
      "parent_task_id": null,
      "title": "공통 타입 패키지(src/shared/types.ts) v2 스키마 정의",
      "priority": "P0",
      "due_at": 1796199697546,
      "depends_on": [],
      "assignee_id": "a1-coder",
      "verifier_id": "mac-verifier",
      "status": "done",
      "attempt": 1,
      "broker_msg_id": 102,
      "fork_id": "fk_shared_02",
      "target_head": "11223344556677889900aabbccddeeff00112233",
      "branch": "area/shared",
      "pr_number": 40,
      "merge_sha": "a1b2c3d",
      "lease_until": null,
      "last_heartbeat": 1796113297546,
      "reworks": 0,
      "close_reason": null,
      "created_by": "human",
      "created_at": 1795854097546,
      "updated_at": 1796113297546,
      "area_name": "shared",
      "assignee_name": "A1 코더",
      "assignee_host": "a1",
      "milestone_title": "v0.2 분산 검증 파이프라인",
      "thread_count": 1
    }
  ]
}
```

#### `GET /api/areas` (3건 예시)
```json
{
  "areas": [
    {
      "area_id": "docs",
      "project_id": "peers-bridge",
      "name": "docs",
      "scope_globs": [
        "docs/**"
      ],
      "branch": "area/docs",
      "branch_mode": "direct",
      "owner_host_id": "mac",
      "base_commit": "9c1e4a2",
      "merge_order": [],
      "branch_state": "merged",
      "head_sha": "9c1e4a2",
      "ahead_by": 0,
      "behind_by": 0,
      "open_pr_number": 39,
      "ci_status": "passing",
      "mergeable_state": "clean",
      "area_violation": 0,
      "last_synced_at": 1796285917546,
      "approved_by": "human",
      "approved_at": 1795335697546,
      "created_at": 1795335697546,
      "merge_order_names": [],
      "sub_branches": [],
      "task_counts": {
        "total": 1,
        "done": 1,
        "active": 0,
        "blocked": 0
      }
    },
    {
      "area_id": "shared",
      "project_id": "peers-bridge",
      "name": "shared",
      "scope_globs": [
        "src/shared/**"
      ],
      "branch": "area/shared",
      "branch_mode": "direct",
      "owner_host_id": "a1",
      "base_commit": "9c1e4a2",
      "merge_order": [],
      "branch_state": "ready",
      "head_sha": "a1b2c3d",
      "ahead_by": 2,
      "behind_by": 0,
      "open_pr_number": 41,
      "ci_status": "passing",
      "mergeable_state": "clean",
      "area_violation": 0,
      "last_synced_at": 1796285917546,
      "approved_by": "human",
      "approved_at": 1795422097546,
      "created_at": 1795422097546,
      "merge_order_names": [],
      "sub_branches": [
        {
          "task_id": "T-03",
          "title": "증거 번들 해시·멱등키 유틸리티 추가",
          "branch": "area/shared",
          "status": "verified",
          "priority": "P1",
          "pr_number": 41,
          "assignee_id": "a1-coder",
          "assignee_name": "A1 코더"
        }
      ],
      "task_counts": {
        "total": 2,
        "done": 1,
        "active": 0,
        "blocked": 0
      }
    },
    {
      "area_id": "api",
      "project_id": "peers-bridge",
      "name": "api",
      "scope_globs": [
        "src/api/**"
      ],
      "branch": "area/api",
      "branch_mode": "two_tier",
      "owner_host_id": "a1",
      "base_commit": "9c1e4a2",
      "merge_order": [
        "shared"
      ],
      "branch_state": "active",
      "head_sha": "d4e5f6a",
      "ahead_by": 5,
      "behind_by": 1,
      "open_pr_number": 42,
      "ci_status": "pending",
      "mergeable_state": "clean",
      "area_violation": 0,
      "last_synced_at": 1796285917546,
      "approved_by": "human",
      "approved_at": 1795422097546,
      "created_at": 1795422098546,
      "merge_order_names": [
        "shared"
      ],
      "sub_branches": [
        {
          "task_id": "T-07",
          "title": "교차 장치 verifier 자동 배정 스케줄러",
          "branch": "task/T-07",
          "status": "queued",
          "priority": "P1",
          "pr_number": null,
          "assignee_id": null,
          "assignee_name": null
        },
        {
          "task_id": "T-05",
          "title": "원격 reporter 증거 수신 엔드포인트 구현",
          "branch": "task/T-05",
          "status": "verifying",
          "priority": "P1",
          "pr_number": 44,
          "assignee_id": "a1-coder",
          "assignee_name": "A1 코더"
        },
        {
          "task_id": "T-04",
          "title": "api 스키마 마이그레이션 (users.legacy_col 정리)",
          "branch": "task/T-04",
          "status": "blocked",
          "priority": "P0",
          "pr_number": 42,
          "assignee_id": "a1-coder",
          "assignee_name": "A1 코더"
        }
      ],
      "task_counts": {
        "total": 3,
        "done": 0,
        "active": 1,
        "blocked": 1
      }
    }
  ]
}
```

#### `GET /api/inbox` (2건 예시)
```json
{
  "items": [
    {
      "id": "inbox-thread-THR-02",
      "kind": "thread",
      "severity": "critical",
      "title": "[area-violation] web PR #43이 src/shared/types.ts 수정",
      "subtitle": "blocker · 코멘트 2건 · 작성: teamd",
      "ref_id": "THR-02",
      "area_id": "web",
      "area_name": "web",
      "created_at": 1796284297546,
      "meta": {
        "thread_kind": "blocker",
        "milestone_id": "M1",
        "milestone_title": "v0.2 분산 검증 파이프라인",
        "affected_areas": [
          "web",
          "shared"
        ],
        "task_id": "T-06",
        "task_title": "팀 대시보드 영역·브랜치 드리프트 표시 구현",
        "pr_number": 43,
        "comment_count": 2
      }
    },
    {
      "id": "inbox-blocked-T-04",
      "kind": "blocked_task",
      "severity": "critical",
      "title": "[P0] 막힘: api 스키마 마이그레이션 (users.legacy_col 정리)",
      "subtitle": "담당: A1 코더 · attempt 2 · reworks 2",
      "ref_id": "T-04",
      "area_id": "api",
      "area_name": "api",
      "created_at": 1796282497546,
      "meta": {
        "priority": "P0",
        "attempt": 2,
        "reworks": 2,
        "milestone_id": "M1",
        "milestone_title": "v0.2 분산 검증 파이프라인",
        "affected_areas": [
          "api"
        ],
        "task_id": "T-04",
        "task_title": "api 스키마 마이그레이션 (users.legacy_col 정리)",
        "pr_number": 42
      }
    }
  ]
}
```

#### `GET /api/threads` (2건 예시)
```json
{
  "threads": [
    {
      "thread_id": "THR-02",
      "project_id": "peers-bridge",
      "area_id": "web",
      "related_areas": [
        "web",
        "shared"
      ],
      "milestone_id": "M1",
      "task_id": "T-06",
      "kind": "blocker",
      "severity": "critical",
      "status": "needs_human",
      "title": "[area-violation] web PR #43이 src/shared/types.ts 수정",
      "created_by": "teamd",
      "resolution": null,
      "decided_by": null,
      "decided_at": null,
      "created_at": 1796275297546,
      "updated_at": 1796284297546,
      "area_name": "web",
      "milestone_title": "v0.2 분산 검증 파이프라인",
      "task_title": "팀 대시보드 영역·브랜치 드리프트 표시 구현",
      "task_status": "running",
      "task_pr_number": 43,
      "comment_count": 2,
      "related_area_names": [
        "web",
        "shared"
      ],
      "impact": {
        "milestone_id": "M1",
        "milestone_title": "v0.2 분산 검증 파이프라인",
        "areas": [
          "web",
          "shared"
        ],
        "task_id": "T-06",
        "task_title": "팀 대시보드 영역·브랜치 드리프트 표시 구현",
        "task_status": "running",
        "pr_number": 43
      }
    },
    {
      "thread_id": "THR-01",
      "project_id": "peers-bridge",
      "area_id": "api",
      "related_areas": [
        "api",
        "web"
      ],
      "milestone_id": "M1",
      "task_id": "T-04",
      "kind": "risk",
      "severity": "warn",
      "status": "needs_human",
      "title": "[one-way] users.legacy_col 삭제 마이그레이션",
      "created_by": "teamd",
      "resolution": null,
      "decided_by": null,
      "decided_at": null,
      "created_at": 1796268097546,
      "updated_at": 1796282497546,
      "area_name": "api",
      "milestone_title": "v0.2 분산 검증 파이프라인",
      "task_title": "api 스키마 마이그레이션 (users.legacy_col 정리)",
      "task_status": "blocked",
      "task_pr_number": 42,
      "comment_count": 2,
      "related_area_names": [
        "api",
        "web"
      ],
      "impact": {
        "milestone_id": "M1",
        "milestone_title": "v0.2 분산 검증 파이프라인",
        "areas": [
          "api",
          "web"
        ],
        "task_id": "T-04",
        "task_title": "api 스키마 마이그레이션 (users.legacy_col 정리)",
        "task_status": "blocked",
        "pr_number": 42
      }
    }
  ]
}
```

#### `GET /api/devices` (2건 예시)
```json
{
  "devices": [
    {
      "host_id": "a1",
      "display_name": "A1 서버 (Ubuntu)",
      "tailscale_ip": "100.64.0.11",
      "status": "active",
      "last_seen_at": 1796285977546,
      "created_at": 1795076497546,
      "members": [
        {
          "peer_id": "a1-coder",
          "host_id": "a1",
          "agent_id": "openbot-a1",
          "display_name": "A1 코더",
          "role": "coder",
          "skills": [
            "python",
            "sqlite",
            "api"
          ],
          "capacity": 2,
          "active": 1,
          "created_at": 1795076497546,
          "active_tasks": 1
        }
      ]
    },
    {
      "host_id": "mac",
      "display_name": "MacBook Pro (대표)",
      "tailscale_ip": "100.64.0.33",
      "status": "active",
      "last_seen_at": 1796286037546,
      "created_at": 1795076497546,
      "members": [
        {
          "peer_id": "mac-coder",
          "host_id": "mac",
          "agent_id": "openbot-mac-coder",
          "display_name": "Mac 코더",
          "role": "coder",
          "skills": [
            "python",
            "docs",
            "git"
          ],
          "capacity": 2,
          "active": 1,
          "created_at": 1795076497546,
          "active_tasks": 0
        },
        {
          "peer_id": "mac-verifier",
          "host_id": "mac",
          "agent_id": "openbot-mac-verifier",
          "display_name": "Mac 검증자",
          "role": "verifier",
          "skills": [
            "review",
            "security",
            "ci"
          ],
          "capacity": 2,
          "active": 1,
          "created_at": 1795076497546,
          "active_tasks": 0
        }
      ]
    }
  ]
}
```
