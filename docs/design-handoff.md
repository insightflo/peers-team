# peers-team UI/UX 외부 디자인 전달서 v3 (7탭 목적 중심 시각화 · WBS/간트 · Inflight · 울돌목/AMOS 톤)

> 갱신: 2026-12-03. 7탭 비목록(Non-list) 기본 시각화 계약 + 보조 표 토글 + 실 백엔드 전체 API(`/api/projects`, `/api/wbs`, `/api/inflight`, `/api/milestones/<id>/broadcast`, `/api/threads`, `/api/devices`) 라이브 JSON 샘플 포함.

## 1. 핵심 디자인 & 7탭 목적 중심 레이아웃 계약

1. **시각 언어 (라이트 콘솔, 다크 모드 금지)**:
   - `울돌목 콘솔`의 은은한 연세이지/뉴트럴 외곽 바탕(`#eef4f1`) 위 둥근 순백 면(`#ffffff`), 짙은 차콜 액티브 필(`#222629`), 에메랄드 정상(`#10b981`), **연속 L자 하단 상태 바**(`[전체 | 레일 | 본문만]` 레이아웃 전환 + `● API 연결됨` + 브레드크럼), **폴더 탭**, **고정 우측 인스펙터**(`인스펙터 | 피드` + 하단 입력).
2. **원칙 — 비목록(Non-list) 기본 뷰 + 보조 표 토글**:
   - 모든 탭은 단순 행 목록(list)이 아닌 **목적에 맞는 공간/시각 표현**(매트릭스·간트·스윔레인/칸반·브랜치 그래프·수평 레일·결정 보드·SVG 토폴로지)을 기본으로 렌더링하고, 고밀도 표(`table`)는 필요한 탭의 보조 토글로만 제공한다.

| 탭 | View Key | 기본 시각화 (Non-list Default) | 보조 모드 / 주요 상호작용 |
|---|---|---|---|
| `0` | `portfolio` | **포트폴리오 헬스 매트릭스** (`AMOS v6` 4열 프로젝트 카드: 진척률·진행·차단·PR·대기함·드리프트) | 상단 전역 스위처(`[전체 포트폴리오]` ↔ `[개별 프로젝트]`), 프로젝트 등록/편집/보관(`/api/projects`) |
| `①` | `wbs` | **WBS 계층 트리 + 자유 조정 간트 차트** (마일스톤→과제→하위작업 접기/펼치기, `NOW` 세로선, 의존선 화살표) | 인라인 수정, 막대 드래그/리사이즈(`PATCH /api/milestones/<id>`, `PATCH /api/tasks/<id>`), 목표 전파(`POST /api/milestones/<id>/broadcast`) |
| `②` | `tasks` | **담당자·장치별 스윔레인 + 4열 칸반** + 상단 `LIVE` 스트립 | `[영역별]` 스윔레인 및 `[고밀도 표]` 보조 토글, 우측 인스펙터 빠른 상태 전이 |
| `③` | `areas` | **영역 소유권 맵(`scope_globs`·승인·머지 순서) + `main ← area/* ← task/*` Git 브랜치 그래프** | 영역 승인(`POST /api/areas/<id>/approve`), 리베이스 과제 생성, 드리프트/`area_violation` 배지 |
| `④` | `inflight` | **7섹션 Inflight PR 레일** (`NOW` 기준선, 실제 단계 필, 예측 점선, 하단 에이전트 활동선) | 상단 `Need you` 바 + 우측 고정 6단계 `Path to production` 스테퍼 |
| `⑤` | `threads` | **결정·논의 보드** (미결정 대기함 4종 ↔ 결정완료 ADR 분리 + `impact` 영향 범위 배지 + 2×2 리스크/결정 프레이밍) | 고정 우측 인스펙터 코멘트(`@영역`), 결론 확정·1클릭 후속 과제 생성 |
| `⑥` | `devices` | **모노라인 SVG 허브↔장치↔에이전트 토폴로지** (점선 화살표 + 줌/리셋 컨트롤) | 장치별 실시간 `active_tasks` 요약 및 토큰 회전(`/api/devices/<host_id>/rotate-token`) |

## 2. 최신 API 엔드포인트 & 실제 JSON 샘플

### `GET /api/projects` (`POST / PATCH / DELETE` 지원)
```json
{
  "projects": [
    {
      "project_id": "peers-bridge",
      "name": "peers-bridge",
      "description": "",
      "repo": "insightflo/peers-bridge",
      "default_branch": "main",
      "status": "active",
      "deploy_env": "",
      "deploy_url": "",
      "ci_ready": 1,
      "ruleset_ready": 0,
      "drift_warn_n": 20,
      "merge_strategy": "squash",
      "created_at": 1795080013853,
      "updated_at": null,
      "summary": {
        "milestone_count": 2,
        "area_count": 5,
        "task_total": 8,
        "task_done": 2,
        "task_running": 2,
        "task_blocked": 1,
        "open_pr_count": 4,
        "inbox_count": 5,
        "drift_count": 1,
        "pct": 25
      }
    }
  ]
}
```

### `GET /api/wbs` (`PATCH /api/milestones/<id>`, `PATCH /api/tasks/<id>` 지원)
```json
{
  "project_id": "peers-bridge",
  "milestones": [
    {
      "milestone_id": "M1",
      "project_id": "peers-bridge",
      "title": "v0.2 분산 검증 파이프라인",
      "goal_criteria": "A1·맥 reporter 증거 수신 + area-check CI 통과 + 머지 트레인 1회 실증",
      "start_at": 1795684813853,
      "due_at": 1796462413853,
      "status": "at_risk",
      "sort_order": 10,
      "last_broadcast_at": null,
      "notified_count": 0,
      "created_at": 1795425613853,
      "updated_at": 1796286013853,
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
      ],
      "tasks": [
        {
          "task_id": "T-01",
          "project_id": "peers-bridge",
          "milestone_id": "M1",
          "area_id": "docs",
          "parent_task_id": null,
          "title": "설계 문서 v0.2 및 CI 블루프린트 반영",
          "priority": "P1",
          "start_at": 1795684813853,
          "due_at": 1796116813853,
          "depends_on": [],
          "sort_order": 10,
          "assignee_id": "mac-coder",
          "verifier_id": "mac-verifier",
          "status": "done",
          "attempt": 1,
          "broker_msg_id": 101,
          "fork_id": "fk_docs_01",
          "target_head": "e1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6c7d8e9f0",
          "branch": "area/docs",
          "pr_number": 39,
          "merge_sha": "9c1e4a2",
          "lease_until": null,
          "last_heartbeat": 1796030413853,
          "reworks": 0,
          "close_reason": null,
          "created_by": "human",
          "created_at": 1795771213853,
          "updated_at": 1796030413853,
          "area_name": "docs",
          "assignee_name": "Mac 코더",
          "assignee_host": "mac",
          "milestone_title": "v0.2 분산 검증 파이프라인",
          "thread_count": 0,
          "children": []
        },
        {
          "task_id": "T-02",
          "project_id": "peers-bridge",
          "milestone_id": "M1",
          "area_id": "shared",
          "parent_task_id": null,
          "title": "공통 타입 패키지(src/shared/types.ts) v2 스키마 정의",
          "priority": "P0",
          "start_at": 1795771213853,
          "due_at": 1796203213853,
          "depends_on": [],
          "sort_order": 20,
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
          "last_heartbeat": 1796116813853,
          "reworks": 0,
          "close_reason": null,
          "created_by": "human",
          "created_at": 1795857613853,
          "updated_at": 1796116813853,
          "area_name": "shared",
          "assignee_name": "A1 코더",
          "assignee_host": "a1",
          "milestone_title": "v0.2 분산 검증 파이프라인",
          "thread_count": 1,
          "children": [
            {
              "task_id": "T-03",
              "project_id": "peers-bridge",
              "milestone_id": "M1",
              "area_id": "shared",
              "parent_task_id": "T-02",
              "title": "증거 번들 해시·멱등키 유틸리티 추가",
              "priority": "P1",
              "start_at": 1796030413853,
              "due_at": 1796376013853,
              "depends_on": [
                "T-02"
              ],
              "sort_order": 30,
              "assignee_id": "a1-coder",
              "verifier_id": "mac-verifier",
              "status": "verified",
              "attempt": 1,
              "broker_msg_id": 103,
              "fork_id": "fk_shared_03",
              "target_head": "aabbccddeeff00112233445566778899aabbccdd",
              "branch": "area/shared",
              "pr_number": 41,
              "merge_sha": null,
              "lease_until": null,
              "last_heartbeat": 1796275213853,
              "reworks": 0,
              "close_reason": null,
              "created_by": "human",
              "created_at": 1795944013853,
              "updated_at": 1796275213853,
              "area_name": "shared",
              "assignee_name": "A1 코더",
              "assignee_host": "a1",
              "milestone_title": "v0.2 분산 검증 파이프라인",
              "thread_count": 0,
              "children": []
            }
          ]
        },
        {
          "task_id": "T-04",
          "project_id": "peers-bridge",
          "milestone_id": "M1",
          "area_id": "api",
          "parent_task_id": null,
          "title": "api 스키마 마이그레이션 (users.legacy_col 정리)",
          "priority": "P0",
          "start_at": 1796116813853,
          "due_at": 1796376013853,
          "depends_on": [
            "T-02"
          ],
          "sort_order": 40,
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
          "last_heartbeat": 1796282413853,
          "reworks": 2,
          "close_reason": null,
          "created_by": "human",
          "created_at": 1796030413853,
          "updated_at": 1796286013853,
          "area_name": "api",
          "assignee_name": "A1 코더",
          "assignee_host": "a1",
          "milestone_title": "v0.2 분산 검증 파이프라인",
          "thread_count": 1,
          "children": [
            {
              "task_id": "T-05",
              "project_id": "peers-bridge",
              "milestone_id": "M1",
              "area_id": "api",
              "parent_task_id": "T-04",
              "title": "원격 reporter 증거 수신 엔드포인트 구현",
              "priority": "P1",
              "start_at": 1796203213853,
              "due_at": 1796462413853,
              "depends_on": [
                "T-03"
              ],
              "sort_order": 50,
              "assignee_id": "a1-coder",
              "verifier_id": "mac-verifier",
              "status": "verifying",
              "attempt": 1,
              "broker_msg_id": 105,
              "fork_id": "fk_api_05",
              "target_head": "5566778899aabbccddeeff001122334455667788",
              "branch": "task/T-05",
              "pr_number": 44,
              "merge_sha": null,
              "lease_until": 1796290813853,
              "last_heartbeat": 1796289313853,
              "reworks": 0,
              "close_reason": null,
              "created_by": "human",
              "created_at": 1796116813853,
              "updated_at": 1796288713853,
              "area_name": "api",
              "assignee_name": "A1 코더",
              "assignee_host": "a1",
              "milestone_title": "v0.2 분산 검증 파이프라인",
              "thread_count": 1,
              "children": []
            }
          ]
        },
        {
          "task_id": "T-06",
          "project_id": "peers-bridge",
          "milestone_id": "M1",
          "area_id": "web",
          "parent_task_id": null,
          "title": "팀 대시보드 영역·브랜치 드리프트 표시 구현",
          "priority": "P1",
          "start_at": 1796116813853,
          "due_at": 1796462413853,
          "depends_on": [
            "T-02"
          ],
          "sort_order": 60,
          "assignee_id": "win-coder",
          "verifier_id": "mac-verifier",
          "status": "running",
          "attempt": 1,
          "broker_msg_id": 106,
          "fork_id": "fk_web_06",
          "target_head": "99887766554433221100ffeeddccbbaa99887766",
          "branch": "task/T-06",
          "pr_number": 43,
          "merge_sha": null,
          "lease_until": 1796292313853,
          "last_heartbeat": 1796289493853,
          "reworks": 1,
          "close_reason": null,
          "created_by": "human",
          "created_at": 1796116813853,
          "updated_at": 1796289493853,
          "area_name": "web",
          "assignee_name": "Win 코더",
          "assignee_host": "win",
          "milestone_title": "v0.2 분산 검증 파이프라인",
          "thread_count": 1,
          "children": []
        }
      ]
    },
    {
      "milestone_id": "M2",
      "project_id": "peers-bridge",
      "title": "Phase 2 교차 장치 자동화",
      "goal_criteria": "교차 장치 verifier 자동 배정 + 선행 머지 후 리베이스 과제 자동 생성",
      "start_at": 1796548813853,
      "due_at": 1797499213853,
      "status": "planned",
      "sort_order": 20,
      "last_broadcast_at": null,
      "notified_count": 0,
      "created_at": 1795684813853,
      "updated_at": 1796116813853,
      "done_count": 0,
      "total_count": 2,
      "blocked_count": 0,
      "running_count": 0,
      "queued_count": 2,
      "verified_count": 0,
      "pct": 0,
      "area_progress": [
        {
          "area_id": "api",
          "area_name": "api",
          "done": 0,
          "total": 1,
          "blocked": 0
        },
        {
          "area_id": "web",
          "area_name": "web",
          "done": 0,
          "total": 1,
          "blocked": 0
        }
      ],
      "bottlenecks": [],
      "tasks": [
        {
          "task_id": "T-07",
          "project_id": "peers-bridge",
          "milestone_id": "M2",
          "area_id": "api",
          "parent_task_id": null,
          "title": "교차 장치 verifier 자동 배정 스케줄러",
          "priority": "P1",
          "start_at": 1796548813853,
          "due_at": 1797153613853,
          "depends_on": [
            "T-04"
          ],
          "sort_order": 70,
          "assignee_id": null,
          "verifier_id": null,
          "status": "queued",
          "attempt": 0,
          "broker_msg_id": null,
          "fork_id": null,
          "target_head": null,
          "branch": "task/T-07",
          "pr_number": null,
          "merge_sha": null,
          "lease_until": null,
          "last_heartbeat": null,
          "reworks": 0,
          "close_reason": null,
          "created_by": "human",
          "created_at": 1796203213853,
          "updated_at": 1796203213853,
          "area_name": "api",
          "assignee_name": null,
          "assignee_host": null,
          "milestone_title": "Phase 2 교차 장치 자동화",
          "thread_count": 0,
          "children": []
        },
        {
          "task_id": "T-08",
          "project_id": "peers-bridge",
          "milestone_id": "M2",
          "area_id": "web",
          "parent_task_id": null,
          "title": "선행 머지 후 리베이스 일괄 트리거 UI",
          "priority": "P2",
          "start_at": 1796808013853,
          "due_at": 1797326413853,
          "depends_on": [
            "T-04"
          ],
          "sort_order": 80,
          "assignee_id": null,
          "verifier_id": null,
          "status": "queued",
          "attempt": 0,
          "broker_msg_id": null,
          "fork_id": null,
          "target_head": null,
          "branch": "task/T-08",
          "pr_number": null,
          "merge_sha": null,
          "lease_until": null,
          "last_heartbeat": null,
          "reworks": 0,
          "close_reason": null,
          "created_by": "human",
          "created_at": 1796203214853,
          "updated_at": 1796203214853,
          "area_name": "web",
          "assignee_name": null,
          "assignee_host": null,
          "milestone_title": "Phase 2 교차 장치 자동화",
          "thread_count": 0,
          "children": []
        }
      ]
    }
  ],
  "unscheduled_tasks": [],
  "edges": [
    {
      "from_task_id": "T-02",
      "to_task_id": "T-03"
    },
    {
      "from_task_id": "T-02",
      "to_task_id": "T-04"
    },
    {
      "from_task_id": "T-03",
      "to_task_id": "T-05"
    },
    {
      "from_task_id": "T-02",
      "to_task_id": "T-06"
    },
    {
      "from_task_id": "T-04",
      "to_task_id": "T-07"
    },
    {
      "from_task_id": "T-04",
      "to_task_id": "T-08"
    }
  ],
  "range": {
    "min_start_at": 1795684813853,
    "max_due_at": 1797499213853
  }
}
```

### `GET /api/inflight`
```json
{
  "summary": {
    "need_you_count": 2,
    "need_you_breakdown": {
      "to_approve": 0,
      "review_risk": 0,
      "failing": 2
    },
    "next_live": {
      "task_id": "T-03",
      "pr_number": 41,
      "title": "증거 번들 해시·멱등키 유틸리티 추가",
      "live_in_min": 23
    },
    "landed_count": 2,
    "time_breakdown_pct": {
      "agent_work": 87,
      "verifying": 0,
      "ready_wait": 12,
      "failing": 1,
      "shipping": 0
    },
    "now_ms": 1796289944928,
    "range": {
      "min_ms": 1795857613853,
      "max_ms": 1796291624928
    }
  },
  "sections": [
    {
      "key": "merge_queue",
      "label": "Merge Queue",
      "count": 1,
      "items": [
        {
          "id": "T-03",
          "project_id": "peers-bridge",
          "pr_number": 41,
          "title": "증거 번들 해시·멱등키 유틸리티 추가",
          "branch": "area/shared",
          "area_id": "shared",
          "area_name": "shared",
          "section": "merge_queue",
          "assignee": {
            "peer_id": "a1-coder",
            "display_name": "A1 코더",
            "host_id": "a1",
            "active_now": false
          },
          "stack": {
            "group_id": "shared",
            "position": 1,
            "total": 3,
            "blocked_by_areas": []
          },
          "ci_status": "passing",
          "mergeable_state": "clean",
          "area_violation": 0,
          "merge_danger_door": null,
          "reworks": 0,
          "attempt": 1,
          "need_you": false,
          "need_you_reason": null,
          "rail": [
            {
              "kind": "agent_work",
              "label": "Agent Work",
              "start_ms": 1796116813853,
              "end_ms": 1796275213853,
              "duration_ms": 158400000,
              "status": "done",
              "forecast": false
            },
            {
              "kind": "merge_queue",
              "label": "Merge Queue",
              "start_ms": 1796275213853,
              "end_ms": 1796289944928,
              "duration_ms": 14731075,
              "status": "active",
              "forecast": false
            },
            {
              "kind": "merge_queue",
              "label": "Est. Merge Queue",
              "start_ms": 1796289944928,
              "end_ms": 1796290424928,
              "duration_ms": 480000,
              "status": "pending",
              "forecast": true
            },
            {
              "kind": "build_deploy",
              "label": "Est. Build & Deploy",
              "start_ms": 1796290424928,
              "end_ms": 1796291324928,
              "duration_ms": 900000,
              "status": "pending",
              "forecast": true
            }
          ],
          "agent_activity": {
            "start_ms": 1796116813853,
            "end_ms": 1796275213853,
            "active": false,
            "last_event": "transition"
          },
          "forecast_live_in_min": 23,
          "path_to_production": [
            {
              "step": "agent_exec",
              "label": "Agent Work",
              "state": "done",
              "at_ms": 1795944013853,
              "duration_ms": null,
              "detail": "branch=area/shared"
            },
            {
              "step": "pr_checks",
              "label": "PR Checks",
              "state": "done",
              "at_ms": 1796289433853,
              "duration_ms": null,
              "detail": "ci=passing, mergeable=clean"
            },
            {
              "step": "verifier_pass",
              "label": "Verifier Pass",
              "state": "done",
              "at_ms": 1796275213853,
              "duration_ms": null,
              "detail": "door=unknown"
            },
            {
              "step": "human_review",
              "label": "Human Review",
              "state": "done",
              "at_ms": 1796275213853,
              "duration_ms": null,
              "detail": "approval"
            },
            {
              "step": "merge_train",
              "label": "Merge Train",
              "state": "active",
              "at_ms": null,
              "duration_ms": null,
              "detail": "pr=#41"
            },
            {
              "step": "live_deploy",
              "label": "Live Deploy",
              "state": "pending",
              "at_ms": null,
              "duration_ms": null,
              "detail": "sha=-"
            }
          ],
          "recent_events": [
            {
              "seq": 10,
              "at": 1796275213853,
              "actor": "mac-verifier",
              "event": "transition",
              "detail": {
                "from": "verifying",
                "to": "verified",
                "pr_number": 41
              }
            },
            {
              "seq": 9,
              "at": 1796116813853,
              "actor": "teamd",
              "event": "transition",
              "detail": {
                "from": "queued",
                "to": "running",
                "assignee_id": "a1-coder"
              }
            },
            {
              "seq": 8,
              "at": 1795944013853,
              "actor": "human",
              "event": "created",
              "detail": {
                "status": "queued",
                "area_id": "shared"
              }
            }
          ]
        }
      ]
    },
    {
      "key": "verifying",
      "label": "Verifying",
      "count": 1,
      "items": [
        {
          "id": "T-05",
          "project_id": "peers-bridge",
          "pr_number": 44,
          "title": "원격 reporter 증거 수신 엔드포인트 구현",
          "branch": "task/T-05",
          "area_id": "api",
          "area_name": "api",
          "section": "verifying",
          "assignee": {
            "peer_id": "a1-coder",
            "display_name": "A1 코더",
            "host_id": "a1",
            "active_now": false
          },
          "stack": {
            "group_id": "shared",
            "position": 2,
            "total": 3,
            "blocked_by_areas": [
              "shared"
            ]
          },
          "ci_status": "pending",
          "mergeable_state": "clean",
          "area_violation": 0,
          "merge_danger_door": null,
          "reworks": 0,
          "attempt": 1,
          "need_you": false,
          "need_you_reason": null,
          "rail": [
            {
              "kind": "agent_work",
              "label": "Agent Work",
              "start_ms": 1796203213853,
              "end_ms": 1796288713853,
              "duration_ms": 85500000,
              "status": "done",
              "forecast": false
            },
            {
              "kind": "verifying",
              "label": "Verifying",
              "start_ms": 1796288713853,
              "end_ms": 1796289944928,
              "duration_ms": 1231075,
              "status": "active",
              "forecast": false
            },
            {
              "kind": "verifying",
              "label": "Est. Verifying",
              "start_ms": 1796289944928,
              "end_ms": 1796290244928,
              "duration_ms": 300000,
              "status": "pending",
              "forecast": true
            },
            {
              "kind": "merge_queue",
              "label": "Est. Merge Queue",
              "start_ms": 1796290244928,
              "end_ms": 1796290724928,
              "duration_ms": 480000,
              "status": "pending",
              "forecast": true
            },
            {
              "kind": "build_deploy",
              "label": "Est. Build & Deploy",
              "start_ms": 1796290724928,
              "end_ms": 1796291624928,
              "duration_ms": 900000,
              "status": "pending",
              "forecast": true
            }
          ],
          "agent_activity": {
            "start_ms": 1796203213853,
            "end_ms": 1796289313853,
            "active": false,
            "last_event": "transition"
          },
          "forecast_live_in_min": 28,
          "path_to_production": [
            {
              "step": "agent_exec",
              "label": "Agent Work",
              "state": "done",
              "at_ms": 1796116813853,
              "duration_ms": null,
              "detail": "branch=task/T-05"
            },
            {
              "step": "pr_checks",
              "label": "PR Checks",
              "state": "active",
              "at_ms": 1796289433853,
              "duration_ms": null,
              "detail": "ci=pending, mergeable=clean"
            },
            {
              "step": "verifier_pass",
              "label": "Verifier Pass",
              "state": "active",
              "at_ms": 1796288713853,
              "duration_ms": null,
              "detail": "door=unknown"
            },
            {
              "step": "human_review",
              "label": "Human Review",
              "state": "pending",
              "at_ms": null,
              "duration_ms": null,
              "detail": "approval"
            },
            {
              "step": "merge_train",
              "label": "Merge Train",
              "state": "pending",
              "at_ms": null,
              "duration_ms": null,
              "detail": "pr=#44"
            },
            {
              "step": "live_deploy",
              "label": "Live Deploy",
              "state": "pending",
              "at_ms": null,
              "duration_ms": null,
              "detail": "sha=-"
            }
          ],
          "recent_events": [
            {
              "seq": 17,
              "at": 1796288713853,
              "actor": "a1-coder",
              "event": "transition",
              "detail": {
                "from": "running",
                "to": "verifying",
                "pr_number": 44
              }
            },
            {
              "seq": 16,
              "at": 1796203213853,
              "actor": "teamd",
              "event": "transition",
              "detail": {
                "from": "queued",
                "to": "running",
                "assignee_id": "a1-coder"
              }
            },
            {
              "seq": 15,
              "at": 1796116813853,
              "actor": "human",
              "event": "created",
              "detail": {
                "status": "queued",
                "area_id": "api"
              }
            }
          ]
        }
      ]
    },
    {
      "key": "failing",
      "label": "Failing",
      "count": 2,
      "items": [
        {
          "id": "T-04",
          "project_id": "peers-bridge",
          "pr_number": 42,
          "title": "api 스키마 마이그레이션 (users.legacy_col 정리)",
          "branch": "task/T-04",
          "area_id": "api",
          "area_name": "api",
          "section": "failing",
          "assignee": {
            "peer_id": "a1-coder",
            "display_name": "A1 코더",
            "host_id": "a1",
            "active_now": false
          },
          "stack": {
            "group_id": "shared",
            "position": 2,
            "total": 3,
            "blocked_by_areas": [
              "shared"
            ]
          },
          "ci_status": "pending",
          "mergeable_state": "clean",
          "area_violation": 0,
          "merge_danger_door": null,
          "reworks": 2,
          "attempt": 2,
          "need_you": true,
          "need_you_reason": "CI/검증 실패 — 수정 담당자 없음",
          "rail": [
            {
              "kind": "agent_work",
              "label": "Agent Work",
              "start_ms": 1796116813853,
              "end_ms": 1796286013853,
              "duration_ms": 169200000,
              "status": "done",
              "forecast": false
            },
            {
              "kind": "failed",
              "label": "Failed",
              "start_ms": 1796286013853,
              "end_ms": 1796289944928,
              "duration_ms": 3931075,
              "status": "failed",
              "forecast": false
            }
          ],
          "agent_activity": {
            "start_ms": 1796116813853,
            "end_ms": 1796282413853,
            "active": false,
            "last_event": "transition"
          },
          "forecast_live_in_min": null,
          "path_to_production": [
            {
              "step": "agent_exec",
              "label": "Agent Work",
              "state": "done",
              "at_ms": 1796030413853,
              "duration_ms": null,
              "detail": "branch=task/T-04"
            },
            {
              "step": "pr_checks",
              "label": "PR Checks",
              "state": "active",
              "at_ms": 1796289433853,
              "duration_ms": null,
              "detail": "ci=pending, mergeable=clean"
            },
            {
              "step": "verifier_pass",
              "label": "Verifier Pass",
              "state": "failed",
              "at_ms": null,
              "duration_ms": null,
              "detail": "door=unknown"
            },
            {
              "step": "human_review",
              "label": "Human Review",
              "state": "failed",
              "at_ms": null,
              "duration_ms": null,
              "detail": "approval"
            },
            {
              "step": "merge_train",
              "label": "Merge Train",
              "state": "pending",
              "at_ms": null,
              "duration_ms": null,
              "detail": "pr=#42"
            },
            {
              "step": "live_deploy",
              "label": "Live Deploy",
              "state": "pending",
              "at_ms": null,
              "duration_ms": null,
              "detail": "sha=-"
            }
          ],
          "recent_events": [
            {
              "seq": 14,
              "at": 1796286013853,
              "actor": "teamd",
              "event": "transition",
              "detail": {
                "from": "verifying",
                "to": "blocked",
                "reason": "reworks >= 2 및 one-way 위험 확인 필요"
              }
            },
            {
              "seq": 13,
              "at": 1796268013853,
              "actor": "mac-verifier",
              "event": "rework_requested",
              "detail": {
                "reworks": 2,
                "reason": "one-way 마이그레이션 백업 계획 누락"
              }
            },
            {
              "seq": 12,
              "at": 1796116813853,
              "actor": "teamd",
              "event": "transition",
              "detail": {
                "from": "queued",
                "to": "running",
                "assignee_id": "a1-coder"
              }
            },
            {
              "seq": 11,
              "at": 1796030413853,
              "actor": "human",
              "event": "created",
              "detail": {
                "status": "queued",
                "priority": "P0",
                "area_id": "api"
              }
            }
          ]
        },
        {
          "id": "T-06",
          "project_id": "peers-bridge",
          "pr_number": 43,
          "title": "팀 대시보드 영역·브랜치 드리프트 표시 구현",
          "branch": "task/T-06",
          "area_id": "web",
          "area_name": "web",
          "section": "failing",
          "assignee": {
            "peer_id": "win-coder",
            "display_name": "Win 코더",
            "host_id": "win",
            "active_now": true
          },
          "stack": {
            "group_id": "shared",
            "position": 3,
            "total": 3,
            "blocked_by_areas": [
              "shared",
              "api"
            ]
          },
          "ci_status": "failing",
          "mergeable_state": "dirty",
          "area_violation": 1,
          "merge_danger_door": null,
          "reworks": 1,
          "attempt": 1,
          "need_you": true,
          "need_you_reason": "영역 위반(shared 분리)",
          "rail": [
            {
              "kind": "agent_work",
              "label": "Agent Work",
              "start_ms": 1796203213853,
              "end_ms": 1796282413853,
              "duration_ms": 79200000,
              "status": "done",
              "forecast": false
            },
            {
              "kind": "failed",
              "label": "Failed",
              "start_ms": 1796282413853,
              "end_ms": 1796289944928,
              "duration_ms": 7531075,
              "status": "failed",
              "forecast": false
            }
          ],
          "agent_activity": {
            "start_ms": 1796203213853,
            "end_ms": 1796289944928,
            "active": true,
            "last_event": "area_violation_detected"
          },
          "forecast_live_in_min": null,
          "path_to_production": [
            {
              "step": "agent_exec",
              "label": "Agent Work",
              "state": "active",
              "at_ms": 1796116813853,
              "duration_ms": null,
              "detail": "branch=task/T-06"
            },
            {
              "step": "pr_checks",
              "label": "PR Checks",
              "state": "failed",
              "at_ms": 1796289433853,
              "duration_ms": null,
              "detail": "ci=failing, mergeable=dirty"
            },
            {
              "step": "verifier_pass",
              "label": "Verifier Pass",
              "state": "pending",
              "at_ms": null,
              "duration_ms": null,
              "detail": "door=unknown"
            },
            {
              "step": "human_review",
              "label": "Human Review",
              "state": "pending",
              "at_ms": null,
              "duration_ms": null,
              "detail": "approval"
            },
            {
              "step": "merge_train",
              "label": "Merge Train",
              "state": "pending",
              "at_ms": null,
              "duration_ms": null,
              "detail": "pr=#43"
            },
            {
              "step": "live_deploy",
              "label": "Live Deploy",
              "state": "pending",
              "at_ms": null,
              "duration_ms": null,
              "detail": "sha=-"
            }
          ],
          "recent_events": [
            {
              "seq": 20,
              "at": 1796282413853,
              "actor": "teamd",
              "event": "area_violation_detected",
              "detail": {
                "pr_number": 43,
                "file": "src/shared/types.ts"
              }
            },
            {
              "seq": 19,
              "at": 1796203213853,
              "actor": "teamd",
              "event": "transition",
              "detail": {
                "from": "queued",
                "to": "running",
                "assignee_id": "win-coder"
              }
            },
            {
              "seq": 18,
              "at": 1796116813853,
              "actor": "human",
              "event": "created",
              "detail": {
                "status": "queued",
                "area_id": "web"
              }
            }
          ]
        }
      ]
    }
  ]
}
```

### `GET /api/inbox` & `GET /api/threads` (영향 범위 `impact` 포함)
```json
{
  "inbox": [
    {
      "id": "inbox-thread-THR-02",
      "kind": "thread",
      "severity": "critical",
      "title": "[area-violation] web PR #43이 src/shared/types.ts 수정",
      "subtitle": "blocker · 코멘트 2건 · 작성: teamd",
      "ref_id": "THR-02",
      "area_id": "web",
      "area_name": "web",
      "created_at": 1796287813853,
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
      "created_at": 1796286013853,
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
  ],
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
      "created_at": 1796278813853,
      "updated_at": 1796287813853,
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
      "created_at": 1796271613853,
      "updated_at": 1796286013853,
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

### `GET /api/devices`
```json
{
  "devices": [
    {
      "host_id": "a1",
      "display_name": "A1 서버 (Ubuntu)",
      "tailscale_ip": "100.64.0.11",
      "status": "active",
      "last_seen_at": 1796289493853,
      "created_at": 1795080013853,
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
          "created_at": 1795080013853,
          "active_tasks": 1
        }
      ]
    },
    {
      "host_id": "mac",
      "display_name": "MacBook Pro (대표)",
      "tailscale_ip": "100.64.0.33",
      "status": "active",
      "last_seen_at": 1796289553853,
      "created_at": 1795080013853,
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
          "created_at": 1795080013853,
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
          "created_at": 1795080013853,
          "active_tasks": 0
        }
      ]
    }
  ]
}
```
