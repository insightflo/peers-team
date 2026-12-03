"""Realistic Korean demo seed data for peers-team Sprint 0."""

from __future__ import annotations

import hashlib
import json
import sqlite3
from typing import Any

from .db import now_ms, transaction

DAY_MS = 24 * 3600 * 1000
HOUR_MS = 3600 * 1000
MIN_MS = 60 * 1000


def _sha256(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def seed_demo_data(conn: sqlite3.Connection, force: bool = False) -> dict[str, Any]:
    """Populate realistic Korean demo data.

    When force=False, inserts only if the projects table is empty.
    When force=True, clears all 10 tables in FK-safe order and re-inserts.
    """
    existing = conn.execute("SELECT COUNT(*) AS cnt FROM projects").fetchone()["cnt"]
    if existing > 0 and not force:
        return {"seeded": False, "reason": "already_populated", "projects": existing}

    ts = now_ms()

    with transaction(conn):
        if force:
            for table in (
                "thread_comments",
                "threads",
                "task_audit",
                "evidence",
                "tasks",
                "areas",
                "members",
                "devices",
                "milestones",
                "projects",
            ):
                conn.execute(f"DELETE FROM {table}")

        # 1. Project
        conn.execute(
            """
            INSERT INTO projects (
                project_id, repo, default_branch, ci_ready, drift_warn_n, created_at
            ) VALUES (?, ?, 'main', 1, 20, ?)
            """,
            ("peers-bridge", "insightflo/peers-bridge", ts - 14 * DAY_MS),
        )

        # 2. Milestones
        milestones = [
            (
                "M1",
                "peers-bridge",
                "v0.2 분산 검증 파이프라인",
                "A1·맥 reporter 증거 수신 + area-check CI 통과 + 머지 트레인 1회 실증",
                ts - 7 * DAY_MS,
                ts + 2 * DAY_MS,
                "at_risk",
                10,
                ts - 10 * DAY_MS,
                ts - 1 * HOUR_MS,
            ),
            (
                "M2",
                "peers-bridge",
                "Phase 2 교차 장치 자동화",
                "교차 장치 verifier 자동 배정 + 선행 머지 후 리베이스 과제 자동 생성",
                ts + 3 * DAY_MS,
                ts + 14 * DAY_MS,
                "planned",
                20,
                ts - 7 * DAY_MS,
                ts - 2 * DAY_MS,
            ),
        ]
        conn.executemany(
            """
            INSERT INTO milestones (
                milestone_id, project_id, title, goal_criteria, start_at, due_at,
                status, sort_order, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            milestones,
        )

        # 3. Devices
        devices = [
            (
                "a1",
                "A1 서버 (Ubuntu)",
                "100.64.0.11",
                _sha256("dev-token-a1-demo"),
                "active",
                ts - 2 * MIN_MS,
                ts - 14 * DAY_MS,
            ),
            (
                "win",
                "Windows 데스크탑",
                "100.64.0.22",
                _sha256("dev-token-win-demo"),
                "active",
                ts - 5 * MIN_MS,
                ts - 12 * DAY_MS,
            ),
            (
                "mac",
                "MacBook Pro (대표)",
                "100.64.0.33",
                _sha256("dev-token-mac-demo"),
                "active",
                ts - 1 * MIN_MS,
                ts - 14 * DAY_MS,
            ),
        ]
        conn.executemany(
            """
            INSERT INTO devices (
                host_id, display_name, tailscale_ip, token_hash, status,
                last_seen_at, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?)
            """,
            devices,
        )

        # 4. Members (no active_tasks column — always computed live)
        members = [
            (
                "a1-coder",
                "a1",
                "openbot-a1",
                "A1 코더",
                "coder",
                json.dumps(["python", "sqlite", "api"], ensure_ascii=False),
                2,
                1,
                ts - 14 * DAY_MS,
            ),
            (
                "win-coder",
                "win",
                "openbot-win",
                "Win 코더",
                "coder",
                json.dumps(["typescript", "web", "ui"], ensure_ascii=False),
                2,
                1,
                ts - 12 * DAY_MS,
            ),
            (
                "mac-coder",
                "mac",
                "openbot-mac-coder",
                "Mac 코더",
                "coder",
                json.dumps(["python", "docs", "git"], ensure_ascii=False),
                2,
                1,
                ts - 14 * DAY_MS,
            ),
            (
                "mac-verifier",
                "mac",
                "openbot-mac-verifier",
                "Mac 검증자",
                "verifier",
                json.dumps(["review", "security", "ci"], ensure_ascii=False),
                2,
                1,
                ts - 14 * DAY_MS,
            ),
        ]
        conn.executemany(
            """
            INSERT INTO members (
                peer_id, host_id, agent_id, display_name, role, skills,
                capacity, active, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            members,
        )

        # 5. Areas
        areas = [
            (
                "shared",
                "peers-bridge",
                "shared",
                json.dumps(["src/shared/**"], ensure_ascii=False),
                "area/shared",
                "direct",
                "a1",
                "9c1e4a2",
                json.dumps([], ensure_ascii=False),
                "ready",
                "a1b2c3d",
                2,
                0,
                41,
                "passing",
                "clean",
                0,
                ts - 3 * MIN_MS,
                "human",
                ts - 10 * DAY_MS,
                ts - 10 * DAY_MS,
            ),
            (
                "api",
                "peers-bridge",
                "api",
                json.dumps(["src/api/**"], ensure_ascii=False),
                "area/api",
                "two_tier",
                "a1",
                "9c1e4a2",
                json.dumps(["shared"], ensure_ascii=False),
                "active",
                "d4e5f6a",
                5,
                1,
                42,
                "pending",
                "clean",
                0,
                ts - 3 * MIN_MS,
                "human",
                ts - 10 * DAY_MS,
                ts - 10 * DAY_MS + 1000,
            ),
            (
                "web",
                "peers-bridge",
                "web",
                json.dumps(["src/web/**"], ensure_ascii=False),
                "area/web",
                "two_tier",
                "win",
                "9c1e4a2",
                json.dumps(["shared", "api"], ensure_ascii=False),
                "drift_warn",
                "7890abc",
                4,
                22,
                43,
                "failing",
                "dirty",
                1,
                ts - 3 * MIN_MS,
                "human",
                ts - 9 * DAY_MS,
                ts - 9 * DAY_MS,
            ),
            (
                "docs",
                "peers-bridge",
                "docs",
                json.dumps(["docs/**"], ensure_ascii=False),
                "area/docs",
                "direct",
                "mac",
                "9c1e4a2",
                json.dumps([], ensure_ascii=False),
                "merged",
                "9c1e4a2",
                0,
                0,
                39,
                "passing",
                "clean",
                0,
                ts - 3 * MIN_MS,
                "human",
                ts - 11 * DAY_MS,
                ts - 11 * DAY_MS,
            ),
            (
                "infra",
                "peers-bridge",
                "infra",
                json.dumps([".github/**"], ensure_ascii=False),
                "area/infra",
                "direct",
                "mac",
                "9c1e4a2",
                json.dumps([], ensure_ascii=False),
                "provisioned",
                "9c1e4a2",
                0,
                0,
                None,
                None,
                None,
                0,
                None,
                None,
                None,
                ts - 1 * DAY_MS,
            ),
        ]
        conn.executemany(
            """
            INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                head_sha, ahead_by, behind_by, open_pr_number, ci_status,
                mergeable_state, area_violation, last_synced_at,
                approved_by, approved_at, created_at
            ) VALUES (
                ?, ?, ?, ?, ?, ?,
                ?, ?, ?, ?,
                ?, ?, ?, ?, ?,
                ?, ?, ?,
                ?, ?, ?
            )
            """,
            areas,
        )

        # 6. Tasks (8 total: M1 x 6, M2 x 2; includes 2 subtasks for hierarchical WBS)
        # Statuses: done x2, verified x1, verifying x1, running x1, blocked x1 (P0), queued x2 (depends on P0)
        tasks = [
            (
                "T-01",
                "peers-bridge",
                "M1",
                "docs",
                None,
                "설계 문서 v0.2 및 CI 블루프린트 반영",
                "P1",
                ts - 7 * DAY_MS,
                ts - 2 * DAY_MS,
                json.dumps([]),
                10,
                "mac-coder",
                "mac-verifier",
                "done",
                1,
                101,
                "fk_docs_01",
                "e1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6c7d8e9f0",
                "area/docs",
                39,
                "9c1e4a2",
                None,
                ts - 3 * DAY_MS,
                0,
                None,
                "human",
                ts - 6 * DAY_MS,
                ts - 3 * DAY_MS,
            ),
            (
                "T-02",
                "peers-bridge",
                "M1",
                "shared",
                None,
                "공통 타입 패키지(src/shared/types.ts) v2 스키마 정의",
                "P0",
                ts - 6 * DAY_MS,
                ts - 1 * DAY_MS,
                json.dumps([]),
                20,
                "a1-coder",
                "mac-verifier",
                "done",
                1,
                102,
                "fk_shared_02",
                "11223344556677889900aabbccddeeff00112233",
                "area/shared",
                40,
                "a1b2c3d",
                None,
                ts - 2 * DAY_MS,
                0,
                None,
                "human",
                ts - 5 * DAY_MS,
                ts - 2 * DAY_MS,
            ),
            (
                "T-03",
                "peers-bridge",
                "M1",
                "shared",
                "T-02",
                "증거 번들 해시·멱등키 유틸리티 추가",
                "P1",
                ts - 3 * DAY_MS,
                ts + 1 * DAY_MS,
                json.dumps(["T-02"]),
                30,
                "a1-coder",
                "mac-verifier",
                "verified",
                1,
                103,
                "fk_shared_03",
                "aabbccddeeff00112233445566778899aabbccdd",
                "area/shared",
                41,
                None,
                None,
                ts - 4 * HOUR_MS,
                0,
                None,
                "human",
                ts - 4 * DAY_MS,
                ts - 4 * HOUR_MS,
            ),
            (
                "T-04",
                "peers-bridge",
                "M1",
                "api",
                None,
                "api 스키마 마이그레이션 (users.legacy_col 정리)",
                "P0",
                ts - 2 * DAY_MS,
                ts + 1 * DAY_MS,
                json.dumps(["T-02"]),
                40,
                "a1-coder",
                "mac-verifier",
                "blocked",
                2,
                104,
                "fk_api_04",
                "deadbeef00112233445566778899aabbccddeeff",
                "task/T-04",
                42,
                None,
                None,
                ts - 2 * HOUR_MS,
                2,
                None,
                "human",
                ts - 3 * DAY_MS,
                ts - 1 * HOUR_MS,
            ),
            (
                "T-05",
                "peers-bridge",
                "M1",
                "api",
                "T-04",
                "원격 reporter 증거 수신 엔드포인트 구현",
                "P1",
                ts - 1 * DAY_MS,
                ts + 2 * DAY_MS,
                json.dumps(["T-03"]),
                50,
                "a1-coder",
                "mac-verifier",
                "verifying",
                1,
                105,
                "fk_api_05",
                "5566778899aabbccddeeff001122334455667788",
                "task/T-05",
                44,
                None,
                ts + 20 * MIN_MS,
                ts - 5 * MIN_MS,
                0,
                None,
                "human",
                ts - 2 * DAY_MS,
                ts - 15 * MIN_MS,
            ),
            (
                "T-06",
                "peers-bridge",
                "M1",
                "web",
                None,
                "팀 대시보드 영역·브랜치 드리프트 표시 구현",
                "P1",
                ts - 2 * DAY_MS,
                ts + 2 * DAY_MS,
                json.dumps(["T-02"]),
                60,
                "win-coder",
                "mac-verifier",
                "running",
                1,
                106,
                "fk_web_06",
                "99887766554433221100ffeeddccbbaa99887766",
                "task/T-06",
                43,
                None,
                ts + 45 * MIN_MS,
                ts - 2 * MIN_MS,
                1,
                None,
                "human",
                ts - 2 * DAY_MS,
                ts - 2 * MIN_MS,
            ),
            (
                "T-07",
                "peers-bridge",
                "M2",
                "api",
                None,
                "교차 장치 verifier 자동 배정 스케줄러",
                "P1",
                ts + 3 * DAY_MS,
                ts + 10 * DAY_MS,
                json.dumps(["T-04"]),
                70,
                None,
                None,
                "queued",
                0,
                None,
                None,
                None,
                "task/T-07",
                None,
                None,
                None,
                None,
                0,
                None,
                "human",
                ts - 1 * DAY_MS,
                ts - 1 * DAY_MS,
            ),
            (
                "T-08",
                "peers-bridge",
                "M2",
                "web",
                None,
                "선행 머지 후 리베이스 일괄 트리거 UI",
                "P2",
                ts + 6 * DAY_MS,
                ts + 12 * DAY_MS,
                json.dumps(["T-04"]),
                80,
                None,
                None,
                "queued",
                0,
                None,
                None,
                None,
                "task/T-08",
                None,
                None,
                None,
                None,
                0,
                None,
                "human",
                ts - 1 * DAY_MS + 1000,
                ts - 1 * DAY_MS + 1000,
            ),
        ]
        conn.executemany(
            """
            INSERT INTO tasks (
                task_id, project_id, milestone_id, area_id, parent_task_id,
                title, priority, start_at, due_at, depends_on, sort_order,
                assignee_id, verifier_id,
                status, attempt, broker_msg_id, fork_id, target_head, branch,
                pr_number, merge_sha, lease_until, last_heartbeat, reworks,
                close_reason, created_by, created_at, updated_at
            ) VALUES (
                ?, ?, ?, ?, ?,
                ?, ?, ?, ?, ?, ?,
                ?, ?,
                ?, ?, ?, ?, ?, ?,
                ?, ?, ?, ?, ?,
                ?, ?, ?, ?
            )
            """,
            tasks,
        )

        # 7. Task Audit (2~4 realistic entries per task)
        audit_entries = [
            ("T-01", ts - 6 * DAY_MS, "human", "created", {"status": "queued", "area_id": "docs"}),
            ("T-01", ts - 5 * DAY_MS, "teamd", "transition", {"from": "queued", "to": "running", "assignee_id": "mac-coder"}),
            ("T-01", ts - 4 * DAY_MS, "mac-verifier", "evidence_verified", {"decision": "pass", "pr_number": 39}),
            ("T-01", ts - 3 * DAY_MS, "teamd", "transition", {"from": "verified", "to": "done", "merge_sha": "9c1e4a2"}),

            ("T-02", ts - 5 * DAY_MS, "human", "created", {"status": "queued", "area_id": "shared"}),
            ("T-02", ts - 4 * DAY_MS, "teamd", "transition", {"from": "queued", "to": "running", "assignee_id": "a1-coder"}),
            ("T-02", ts - 2 * DAY_MS, "teamd", "transition", {"from": "verified", "to": "done", "merge_sha": "a1b2c3d"}),

            ("T-03", ts - 4 * DAY_MS, "human", "created", {"status": "queued", "area_id": "shared"}),
            ("T-03", ts - 2 * DAY_MS, "teamd", "transition", {"from": "queued", "to": "running", "assignee_id": "a1-coder"}),
            ("T-03", ts - 4 * HOUR_MS, "mac-verifier", "transition", {"from": "verifying", "to": "verified", "pr_number": 41}),

            ("T-04", ts - 3 * DAY_MS, "human", "created", {"status": "queued", "priority": "P0", "area_id": "api"}),
            ("T-04", ts - 2 * DAY_MS, "teamd", "transition", {"from": "queued", "to": "running", "assignee_id": "a1-coder"}),
            ("T-04", ts - 6 * HOUR_MS, "mac-verifier", "rework_requested", {"reworks": 2, "reason": "one-way 마이그레이션 백업 계획 누락"}),
            ("T-04", ts - 1 * HOUR_MS, "teamd", "transition", {"from": "verifying", "to": "blocked", "reason": "reworks >= 2 및 one-way 위험 확인 필요"}),

            ("T-05", ts - 2 * DAY_MS, "human", "created", {"status": "queued", "area_id": "api"}),
            ("T-05", ts - 1 * DAY_MS, "teamd", "transition", {"from": "queued", "to": "running", "assignee_id": "a1-coder"}),
            ("T-05", ts - 15 * MIN_MS, "a1-coder", "transition", {"from": "running", "to": "verifying", "pr_number": 44}),

            ("T-06", ts - 2 * DAY_MS, "human", "created", {"status": "queued", "area_id": "web"}),
            ("T-06", ts - 1 * DAY_MS, "teamd", "transition", {"from": "queued", "to": "running", "assignee_id": "win-coder"}),
            ("T-06", ts - 2 * HOUR_MS, "teamd", "area_violation_detected", {"pr_number": 43, "file": "src/shared/types.ts"}),

            ("T-07", ts - 1 * DAY_MS, "human", "created", {"status": "queued", "depends_on": ["T-04"]}),
            ("T-07", ts - 12 * HOUR_MS, "teamd", "dependency_wait", {"waiting_for": "T-04"}),

            ("T-08", ts - 1 * DAY_MS + 1000, "human", "created", {"status": "queued", "depends_on": ["T-04"]}),
            ("T-08", ts - 12 * HOUR_MS, "teamd", "dependency_wait", {"waiting_for": "T-04"}),
        ]
        conn.executemany(
            """
            INSERT INTO task_audit (task_id, at, actor, event, detail)
            VALUES (?, ?, ?, ?, ?)
            """,
            [
                (tid, at, actor, ev, json.dumps(detail, ensure_ascii=False))
                for tid, at, actor, ev, detail in audit_entries
            ],
        )

        # 8. Threads (4 threads matching brief)
        threads = [
            (
                "THR-01",
                "peers-bridge",
                "api",
                json.dumps(["api", "web"], ensure_ascii=False),
                "M1",
                "T-04",
                "risk",
                "warn",
                "needs_human",
                "[one-way] users.legacy_col 삭제 마이그레이션",
                "teamd",
                None,
                None,
                None,
                ts - 5 * HOUR_MS,
                ts - 1 * HOUR_MS,
            ),
            (
                "THR-02",
                "peers-bridge",
                "web",
                json.dumps(["web", "shared"], ensure_ascii=False),
                "M1",
                "T-06",
                "blocker",
                "critical",
                "needs_human",
                "[area-violation] web PR #43이 src/shared/types.ts 수정",
                "teamd",
                None,
                None,
                None,
                ts - 3 * HOUR_MS,
                ts - 30 * MIN_MS,
            ),
            (
                "THR-03",
                "peers-bridge",
                "api",
                json.dumps(["api", "web"], ensure_ascii=False),
                "M1",
                "T-05",
                "agreement",
                "info",
                "open",
                "api ↔ web 응답 스키마 v2 필드 병행 협의",
                "a1-coder",
                None,
                None,
                None,
                ts - 8 * HOUR_MS,
                ts - 2 * HOUR_MS,
            ),
            (
                "THR-04",
                "peers-bridge",
                "shared",
                json.dumps(["shared", "api", "web", "docs"], ensure_ascii=False),
                "M1",
                "T-02",
                "decision",
                "info",
                "resolved",
                "확정 ADR: 모든 PR 본문에 task_id/fork_id/area 메타 필수",
                "human",
                "모든 PR 본문 첫 3줄에 task_id:, fork_id:, area: 메타 라인을 필수로 기재하고 CI area-check로 검증한다.",
                "human",
                ts - 4 * DAY_MS,
                ts - 5 * DAY_MS,
                ts - 4 * DAY_MS,
            ),
        ]
        conn.executemany(
            """
            INSERT INTO threads (
                thread_id, project_id, area_id, related_areas, milestone_id,
                task_id, kind, severity, status, title, created_by,
                resolution, decided_by, decided_at, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            threads,
        )

        # 9. Thread Comments
        comments = [
            (
                "CMT-01",
                "THR-01",
                "a1-coder",
                "users.legacy_col 삭제는 되돌릴 수 없는 one-way 마이그레이션입니다. 기존 백업 스냅샷 보관 후 DROP COLUMN 진행안을 올립니다.",
                json.dumps(["area:web"], ensure_ascii=False),
                "PR#42",
                ts - 4 * HOUR_MS,
            ),
            (
                "CMT-02",
                "THR-01",
                "mac-verifier",
                "web 클라이언트가 구 필드를 참조하는지 확인 완료 전까지 머지 보류(needs_human) 요청합니다.",
                json.dumps(["area:api", "area:web"], ensure_ascii=False),
                "verdict:fk_api_04",
                ts - 1 * HOUR_MS,
            ),
            (
                "CMT-03",
                "THR-02",
                "teamd",
                "PR #43 변경 파일 중 src/shared/types.ts가 web 영역 scope_globs(src/web/**) 범위를 벗어났습니다.",
                json.dumps(["area:web", "area:shared"], ensure_ascii=False),
                "PR#43",
                ts - 3 * HOUR_MS,
            ),
            (
                "CMT-04",
                "THR-02",
                "win-coder",
                "신규 DriftBadge 타입이 필요해 임시로 shared/types.ts를 수정했습니다. shared 분리 과제로 빼는 것이 맞을지 대표 결정 요청합니다.",
                json.dumps(["area:shared"], ensure_ascii=False),
                "PR#43",
                ts - 30 * MIN_MS,
            ),
            (
                "CMT-05",
                "THR-03",
                "win-coder",
                "@area:api v2 응답에서 area_progress와 bottlenecks 필드를 항상 배열로 보장해 주실 수 있나요?",
                json.dumps(["area:api"], ensure_ascii=False),
                None,
                ts - 6 * HOUR_MS,
            ),
            (
                "CMT-06",
                "THR-03",
                "a1-coder",
                "@area:web 확인했습니다. 빈 경우에도 null 대신 []를 반환하도록 v2 응답 계약을 맞추겠습니다.",
                json.dumps(["area:web"], ensure_ascii=False),
                "PR#44",
                ts - 2 * HOUR_MS,
            ),
            (
                "CMT-07",
                "THR-04",
                "human",
                "영역 감사 자동화를 위해 모든 PR 본문에 task_id/fork_id/area 3개 메타 라인을 강제합니다.",
                json.dumps(["area:shared"], ensure_ascii=False),
                "PR#40",
                ts - 4 * DAY_MS,
            ),
        ]
        conn.executemany(
            """
            INSERT INTO thread_comments (
                comment_id, thread_id, author, body, mentions, evidence_ref, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?)
            """,
            comments,
        )

    return {
        "seeded": True,
        "projects": 1,
        "milestones": len(milestones),
        "devices": len(devices),
        "members": len(members),
        "areas": len(areas),
        "tasks": len(tasks),
        "threads": len(threads),
    }
