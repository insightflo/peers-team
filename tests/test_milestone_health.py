"""Tests for derived milestone health and overview KPI counts in teamd.db."""

from __future__ import annotations

import sqlite3
import unittest
from unittest import mock

from teamd import db

DAY_MS = 24 * 60 * 60 * 1000
BASE_NOW_MS = 1_767_000_000_000  # fixed UTC epoch ms for deterministic assertions


def _setup_db() -> tuple[sqlite3.Connection, str, str]:
    conn = db.connect(":memory:")
    db.init_db(conn)
    project_id = "proj-health"
    area_id = "area-py"
    conn.execute(
        "INSERT INTO projects (project_id, name, repo, created_at) VALUES (?, ?, ?, ?)",
        (project_id, "Health Test", "owner/repo", BASE_NOW_MS),
    )
    conn.execute(
        """
        INSERT INTO areas (
            area_id, project_id, name, scope_globs, branch, base_commit,
            approved_by, approved_at, created_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        """,
        (
            area_id,
            project_id,
            "python",
            '["teamd/**"]',
            "area/python",
            "abc123",
            "human",
            BASE_NOW_MS,
            BASE_NOW_MS,
        ),
    )
    return conn, project_id, area_id


def _insert_milestone(
    conn: sqlite3.Connection,
    milestone_id: str,
    project_id: str,
    *,
    status: str = "active",
    due_at: int | None = None,
    sort_order: int = 0,
) -> None:
    conn.execute(
        """
        INSERT INTO milestones (
            milestone_id, project_id, title, goal_criteria, due_at,
            status, sort_order, created_at, updated_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        """,
        (
            milestone_id,
            project_id,
            f"Milestone {milestone_id}",
            "Verify health derivation",
            due_at,
            status,
            sort_order,
            BASE_NOW_MS,
            BASE_NOW_MS,
        ),
    )


def _insert_task(
    conn: sqlite3.Connection,
    task_id: str,
    project_id: str,
    area_id: str,
    milestone_id: str,
    status: str,
    *,
    proposed_by_person_id: str | None = None,
    approved_at: int | None = None,
) -> None:
    conn.execute(
        """
        INSERT INTO tasks (
            task_id, project_id, milestone_id, area_id, title, status,
            created_by, created_at, updated_at, proposed_by_person_id, approved_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        """,
        (
            task_id,
            project_id,
            milestone_id,
            area_id,
            f"Task {task_id}",
            status,
            "human",
            BASE_NOW_MS,
            BASE_NOW_MS,
            proposed_by_person_id,
            approved_at,
        ),
    )


class MilestoneHealthTest(unittest.TestCase):
    def test_health_constants_defined(self) -> None:
        self.assertEqual(db.HEALTH_AT_RISK_BLOCKED_DAYS, 7)
        self.assertEqual(db.HEALTH_AT_RISK_LOW_PROGRESS_DAYS, 3)
        self.assertEqual(db.HEALTH_AT_RISK_REMAINING_RATIO, 0.5)

    def test_repro_abc_and_overview_kpis_then_unblock_b(self) -> None:
        conn, pid, aid = _setup_db()
        try:
            # Repro A: past due date without human status change -> late
            _insert_milestone(
                conn, "M-A", pid, status="active", due_at=BASE_NOW_MS - 2 * DAY_MS, sort_order=1
            )
            _insert_task(conn, "A-1", pid, aid, "M-A", "done")
            _insert_task(conn, "A-2", pid, aid, "M-A", "queued")

            # Repro B: due in 2 days, 10 tasks (1 blocked, 9 queued) -> at_risk
            _insert_milestone(
                conn, "M-B", pid, status="active", due_at=BASE_NOW_MS + 2 * DAY_MS, sort_order=2
            )
            _insert_task(conn, "B-1", pid, aid, "M-B", "blocked")
            for i in range(2, 11):
                _insert_task(conn, f"B-{i}", pid, aid, "M-B", "queued")

            # Repro C: all countable tasks done (even with past due + cancelled + unapproved) -> done
            _insert_milestone(
                conn, "M-C", pid, status="active", due_at=BASE_NOW_MS - 5 * DAY_MS, sort_order=3
            )
            _insert_task(conn, "C-1", pid, aid, "M-C", "done")
            _insert_task(conn, "C-2", pid, aid, "M-C", "human_closed")
            _insert_task(conn, "C-3", pid, aid, "M-C", "cancelled")
            _insert_task(
                conn,
                "C-4",
                pid,
                aid,
                "M-C",
                "queued",
                proposed_by_person_id="P-guest",
                approved_at=None,
            )

            with mock.patch.object(db, "now_ms", return_value=BASE_NOW_MS):
                milestones = {m["milestone_id"]: m for m in db.list_milestones(conn, project_id=pid)}
                overview = db.get_overview(conn, project_id=pid)

            # Human-set status remains untouched on all three
            self.assertEqual(milestones["M-A"]["status"], "active")
            self.assertEqual(milestones["M-A"]["health"], "late")
            self.assertEqual(milestones["M-A"]["days_left"], -2)
            self.assertEqual(milestones["M-A"]["days_overdue"], 2)
            self.assertIn("마감 2일 지남", milestones["M-A"]["health_reasons"])

            self.assertEqual(milestones["M-B"]["status"], "active")
            self.assertEqual(milestones["M-B"]["health"], "at_risk")
            self.assertEqual(milestones["M-B"]["days_left"], 2)
            self.assertEqual(milestones["M-B"]["days_overdue"], 0)
            self.assertIn("차단 과제 1건", milestones["M-B"]["health_reasons"])
            self.assertIn("마감 2일 남음 · 잔여 100%", milestones["M-B"]["health_reasons"])

            self.assertEqual(milestones["M-C"]["status"], "active")
            self.assertEqual(milestones["M-C"]["health"], "done")
            self.assertIsNone(milestones["M-C"]["days_left"])
            self.assertIsNone(milestones["M-C"]["days_overdue"])
            self.assertEqual(milestones["M-C"]["health_reasons"], ["모든 과제 완료 (2/2)"])

            self.assertEqual(overview["kpi"]["late_milestones"], 1)
            self.assertEqual(overview["kpi"]["at_risk_milestones"], 1)
            self.assertEqual(overview["kpi"]["at_risk"], 1)

            ov_ms = {m["milestone_id"]: m for m in overview["milestones"]}
            for mid in ("M-A", "M-B", "M-C"):
                self.assertEqual(ov_ms[mid]["status"], milestones[mid]["status"])
                self.assertEqual(ov_ms[mid]["health"], milestones[mid]["health"])
                self.assertEqual(ov_ms[mid]["health_reasons"], milestones[mid]["health_reasons"])
                self.assertEqual(ov_ms[mid]["days_left"], milestones[mid]["days_left"])
                self.assertEqual(ov_ms[mid]["days_overdue"], milestones[mid]["days_overdue"])

            # Unblock B-1 and complete 6 tasks (6/10 done -> remaining_ratio 0.4 <= 0.5) -> on_track
            conn.execute(
                "UPDATE tasks SET status = 'done' WHERE task_id IN ('B-1','B-2','B-3','B-4','B-5','B-6')"
            )
            with mock.patch.object(db, "now_ms", return_value=BASE_NOW_MS):
                updated_ms = {m["milestone_id"]: m for m in db.list_milestones(conn, project_id=pid)}
                updated_ov = db.get_overview(conn, project_id=pid)

            self.assertEqual(updated_ms["M-B"]["health"], "on_track")
            self.assertEqual(updated_ms["M-B"]["health_reasons"], [])
            self.assertEqual(updated_ms["M-B"]["done_count"], 6)
            self.assertEqual(updated_ms["M-B"]["total_count"], 10)
            self.assertEqual(updated_ms["M-B"]["blocked_count"], 0)
            self.assertEqual(updated_ov["kpi"]["at_risk_milestones"], 0)
            self.assertEqual(updated_ov["kpi"]["at_risk"], 0)
            self.assertEqual(updated_ov["kpi"]["late_milestones"], 1)
        finally:
            conn.close()

    def test_past_due_zero_task_and_excluded_tasks_are_late(self) -> None:
        conn, pid, aid = _setup_db()
        try:
            _insert_milestone(
                conn, "M-empty", pid, status="planned", due_at=BASE_NOW_MS - 3 * DAY_MS, sort_order=1
            )
            _insert_milestone(
                conn, "M-excl", pid, status="active", due_at=BASE_NOW_MS - 3 * DAY_MS, sort_order=2
            )
            _insert_task(conn, "E-1", pid, aid, "M-excl", "cancelled")
            _insert_task(
                conn,
                "E-2",
                pid,
                aid,
                "M-excl",
                "queued",
                proposed_by_person_id="P-guest",
                approved_at=None,
            )

            with mock.patch.object(db, "now_ms", return_value=BASE_NOW_MS):
                milestones = {m["milestone_id"]: m for m in db.list_milestones(conn, project_id=pid)}
                overview = db.get_overview(conn, project_id=pid)

            for mid in ("M-empty", "M-excl"):
                self.assertEqual(milestones[mid]["total_count"], 0)
                self.assertEqual(milestones[mid]["health"], "late")
                self.assertEqual(milestones[mid]["health_reasons"], ["할일 없이 마감이 지남"])
                self.assertEqual(milestones[mid]["days_left"], -3)
                self.assertEqual(milestones[mid]["days_overdue"], 3)
            self.assertEqual(overview["kpi"]["late_milestones"], 2)
            self.assertEqual(overview["kpi"]["at_risk_milestones"], 0)
        finally:
            conn.close()

    def test_cancelled_milestone_is_cancelled_and_excluded_from_risk_counts(self) -> None:
        conn, pid, aid = _setup_db()
        try:
            _insert_milestone(
                conn, "M-canc-past", pid, status="cancelled", due_at=BASE_NOW_MS - 5 * DAY_MS, sort_order=1
            )
            _insert_task(conn, "CP-1", pid, aid, "M-canc-past", "queued")
            _insert_milestone(
                conn, "M-canc-empty", pid, status="cancelled", due_at=BASE_NOW_MS - 2 * DAY_MS, sort_order=2
            )
            _insert_milestone(
                conn, "M-canc-done", pid, status="cancelled", due_at=BASE_NOW_MS + 1 * DAY_MS, sort_order=3
            )
            _insert_task(conn, "CD-1", pid, aid, "M-canc-done", "done")
            _insert_milestone(
                conn, "M-canc-nodate", pid, status="cancelled", due_at=None, sort_order=4
            )

            with mock.patch.object(db, "now_ms", return_value=BASE_NOW_MS):
                milestones = {m["milestone_id"]: m for m in db.list_milestones(conn, project_id=pid)}
                overview = db.get_overview(conn, project_id=pid)

            for mid in ("M-canc-past", "M-canc-empty", "M-canc-done", "M-canc-nodate"):
                self.assertEqual(milestones[mid]["status"], "cancelled")
                self.assertEqual(milestones[mid]["health"], "cancelled")
                self.assertEqual(milestones[mid]["health_reasons"], ["취소됨"])
                self.assertIsNone(milestones[mid]["days_left"])
                self.assertIsNone(milestones[mid]["days_overdue"])
            self.assertEqual(overview["kpi"]["late_milestones"], 0)
            self.assertEqual(overview["kpi"]["at_risk_milestones"], 0)
        finally:
            conn.close()

    def test_overview_excludes_archived_projects_unless_selected(self) -> None:
        conn, pid, aid = _setup_db()
        try:
            # Active project milestone (on_track)
            _insert_milestone(
                conn, "M-active", pid, status="active", due_at=BASE_NOW_MS + 20 * DAY_MS, sort_order=1
            )
            _insert_task(conn, "ACT-1", pid, aid, "M-active", "queued")

            # Archived project with late milestone and blocked task
            arch_pid = "proj-archived"
            arch_aid = "area-arch"
            conn.execute(
                "INSERT INTO projects (project_id, name, repo, status, created_at) VALUES (?, ?, ?, ?, ?)",
                (arch_pid, "Archived", "owner/arch", "archived", BASE_NOW_MS),
            )
            conn.execute(
                """
                INSERT INTO areas (
                    area_id, project_id, name, scope_globs, branch, base_commit,
                    approved_by, approved_at, created_at
                )
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                """,
                (arch_aid, arch_pid, "python", '["teamd/**"]', "area/python", "def456", "human", BASE_NOW_MS, BASE_NOW_MS),
            )
            _insert_milestone(
                conn, "M-arch-late", arch_pid, status="active", due_at=BASE_NOW_MS - 4 * DAY_MS, sort_order=1
            )
            _insert_task(conn, "AR-1", arch_pid, arch_aid, "M-arch-late", "blocked")

            with mock.patch.object(db, "now_ms", return_value=BASE_NOW_MS):
                ov_all = db.get_overview(conn)
                ov_arch = db.get_overview(conn, project_id=arch_pid)

            all_ms_ids = {m["milestone_id"] for m in ov_all["milestones"]}
            self.assertEqual(all_ms_ids, {"M-active"})
            self.assertEqual(ov_all["kpi"]["total_tasks"], 1)
            self.assertEqual(ov_all["kpi"]["blocked_tasks"], 0)
            self.assertEqual(ov_all["kpi"]["late_milestones"], 0)
            self.assertEqual(ov_all["kpi"]["at_risk_milestones"], 0)

            arch_ms_ids = {m["milestone_id"] for m in ov_arch["milestones"]}
            self.assertEqual(arch_ms_ids, {"M-arch-late"})
            self.assertEqual(ov_arch["kpi"]["total_tasks"], 1)
            self.assertEqual(ov_arch["kpi"]["blocked_tasks"], 1)
            self.assertEqual(ov_arch["kpi"]["late_milestones"], 1)
        finally:
            conn.close()

    def test_missing_due_date_precedence(self) -> None:
        conn, pid, aid = _setup_db()
        try:
            _insert_milestone(conn, "M-nodate", pid, status="planned", due_at=None, sort_order=1)
            _insert_task(conn, "N-1", pid, aid, "M-nodate", "queued")

            _insert_milestone(conn, "M-done", pid, status="done", due_at=None, sort_order=2)

            _insert_milestone(conn, "M-risk", pid, status="at_risk", due_at=None, sort_order=3)
            _insert_task(conn, "R-1", pid, aid, "M-risk", "blocked")

            with mock.patch.object(db, "now_ms", return_value=BASE_NOW_MS):
                milestones = {m["milestone_id"]: m for m in db.list_milestones(conn, project_id=pid)}

            self.assertEqual(milestones["M-nodate"]["health"], "no_date")
            self.assertEqual(milestones["M-nodate"]["health_reasons"], ["마감일 미설정"])
            self.assertIsNone(milestones["M-nodate"]["days_left"])
            self.assertIsNone(milestones["M-nodate"]["days_overdue"])

            self.assertEqual(milestones["M-done"]["health"], "done")
            self.assertEqual(milestones["M-done"]["health_reasons"], ["완료 처리됨"])

            self.assertEqual(milestones["M-risk"]["health"], "at_risk")
            self.assertEqual(
                milestones["M-risk"]["health_reasons"],
                ["담당자 위험 표시", "차단 과제 1건"],
            )
        finally:
            conn.close()

    def test_threshold_boundaries_and_precedence(self) -> None:
        # days_left == 7 with blocked -> at_risk; days_left == 8 -> on_track
        h7 = db.compute_milestone_health(
            "active", BASE_NOW_MS + 7 * DAY_MS, 4, 2, 1, now=BASE_NOW_MS
        )
        self.assertEqual(h7["health"], "at_risk")
        self.assertEqual(h7["days_left"], 7)

        h8 = db.compute_milestone_health(
            "active", BASE_NOW_MS + 8 * DAY_MS, 4, 2, 1, now=BASE_NOW_MS
        )
        self.assertEqual(h8["health"], "on_track")
        self.assertEqual(h8["days_left"], 8)

        # days_left == 3 with remaining_ratio == 0.5 (not > 0.5) -> on_track
        h3_half = db.compute_milestone_health(
            "active", BASE_NOW_MS + 3 * DAY_MS, 4, 2, 0, now=BASE_NOW_MS
        )
        self.assertEqual(h3_half["health"], "on_track")
        self.assertEqual(h3_half["days_left"], 3)

        # days_left == 3 with remaining_ratio == 0.6 (> 0.5) -> at_risk
        h3_low = db.compute_milestone_health(
            "active", BASE_NOW_MS + 3 * DAY_MS, 5, 2, 0, now=BASE_NOW_MS
        )
        self.assertEqual(h3_low["health"], "at_risk")
        self.assertEqual(h3_low["health_reasons"], ["마감 3일 남음 · 잔여 60%"])

        # days_left == 4 with remaining_ratio == 0.6 (> 3 days) -> on_track
        h4_low = db.compute_milestone_health(
            "active", BASE_NOW_MS + 4 * DAY_MS, 5, 2, 0, now=BASE_NOW_MS
        )
        self.assertEqual(h4_low["health"], "on_track")

        # Sub-day overdue with remaining task -> late with "마감 지남"
        h_subday = db.compute_milestone_health(
            "active", BASE_NOW_MS - 1_000, 2, 0, 0, now=BASE_NOW_MS
        )
        self.assertEqual(h_subday["health"], "late")
        self.assertEqual(h_subday["days_overdue"], 0)
        self.assertEqual(h_subday["health_reasons"], ["마감 지남"])

        # Human at_risk + past due + remaining -> late (rule 3 before rule 4)
        h_late_risk = db.compute_milestone_health(
            "at_risk", BASE_NOW_MS - DAY_MS, 3, 1, 1, now=BASE_NOW_MS
        )
        self.assertEqual(h_late_risk["health"], "late")
        self.assertEqual(
            h_late_risk["health_reasons"],
            ["마감 1일 지남", "차단 과제 1건", "담당자 위험 표시"],
        )

        # Human at_risk + far future due + no blockers -> at_risk
        h_human = db.compute_milestone_health(
            "at_risk", BASE_NOW_MS + 30 * DAY_MS, 4, 3, 0, now=BASE_NOW_MS
        )
        self.assertEqual(h_human["health"], "at_risk")
        self.assertEqual(h_human["health_reasons"], ["담당자 위험 표시"])


if __name__ == "__main__":
    unittest.main()
