"""Tests for unified progress count calculations in teamd.db."""

from __future__ import annotations

import sqlite3
import unittest

from teamd import db


def _setup_db() -> tuple[sqlite3.Connection, str, str, str]:
    conn = db.connect(":memory:")
    db.init_db(conn)
    ts = 1_700_000_000_000
    project_id = "proj-prog"
    area_id = "area-py"
    ms_id = "M-prog"
    conn.execute(
        "INSERT INTO projects (project_id, name, repo, created_at) VALUES (?, ?, ?, ?)",
        (project_id, "Progress Test", "owner/repo", ts),
    )
    conn.execute(
        """
        INSERT INTO areas (
            area_id, project_id, name, scope_globs, branch, base_commit,
            approved_by, approved_at, created_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        """,
        (area_id, project_id, "python", '["teamd/**"]', "area/python", "abc123", "human", ts, ts),
    )
    conn.execute(
        """
        INSERT INTO milestones (
            milestone_id, project_id, title, goal_criteria, status, created_at, updated_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?)
        """,
        (ms_id, project_id, "Progress Milestone", "All countable tasks done", "active", ts, ts),
    )
    return conn, project_id, area_id, ms_id


def _insert_task(
    conn: sqlite3.Connection,
    task_id: str,
    project_id: str,
    area_id: str,
    milestone_id: str | None,
    status: str,
    *,
    proposed_by_person_id: str | None = None,
    approved_at: int | None = None,
) -> None:
    ts = 1_700_000_000_000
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
            ts,
            ts,
            proposed_by_person_id,
            approved_at,
        ),
    )


class ProgressCountsTest(unittest.TestCase):
    def test_repro_a_human_closed_and_cancelled_is_100_pct(self) -> None:
        conn, pid, aid, mid = _setup_db()
        try:
            _insert_task(conn, "T-1", pid, aid, mid, "human_closed")
            _insert_task(conn, "T-2", pid, aid, mid, "cancelled")

            proj = db.get_project(conn, pid)
            assert proj is not None
            self.assertEqual(proj["summary"]["task_done"], 1)
            self.assertEqual(proj["summary"]["task_total"], 1)
            self.assertEqual(proj["summary"]["pct"], 100)

            ms = db.list_milestones(conn, project_id=pid)[0]
            self.assertEqual(ms["done_count"], 1)
            self.assertEqual(ms["total_count"], 1)
            self.assertEqual(ms["pct"], 100)
            self.assertEqual(len(ms["area_progress"]), 1)
            self.assertEqual(ms["area_progress"][0]["done"], 1)
            self.assertEqual(ms["area_progress"][0]["total"], 1)

            area = db.list_areas(conn, project_id=pid)[0]
            self.assertEqual(area["task_counts"]["done"], 1)
            self.assertEqual(area["task_counts"]["total"], 1)

            ov = db.get_overview(conn, project_id=pid, milestone_id=mid)
            self.assertEqual(ov["kpi"]["done_tasks"], 1)
            self.assertEqual(ov["kpi"]["total_tasks"], 1)
            self.assertEqual(ov["kpi"]["done"], 1)
            self.assertEqual(ov["kpi"]["total"], 1)
            self.assertEqual(ov["kpi"]["pct"], 100)
            self.assertEqual(ov["task_counts_by_status"]["human_closed"], 1)
            self.assertEqual(ov["task_counts_by_status"]["cancelled"], 1)
        finally:
            conn.close()

    def test_repro_b_mixed_statuses_is_4_of_5_80_pct(self) -> None:
        conn, pid, aid, mid = _setup_db()
        try:
            for i in range(3):
                _insert_task(conn, f"T-done-{i}", pid, aid, mid, "done")
            _insert_task(conn, "T-hc", pid, aid, mid, "human_closed")
            _insert_task(conn, "T-cancel", pid, aid, mid, "cancelled")
            _insert_task(conn, "T-ver", pid, aid, mid, "verified")

            proj = db.get_project(conn, pid)
            assert proj is not None
            self.assertEqual(proj["summary"]["task_done"], 4)
            self.assertEqual(proj["summary"]["task_total"], 5)
            self.assertEqual(proj["summary"]["pct"], 80)

            ms = db.list_milestones(conn, project_id=pid)[0]
            self.assertEqual(ms["done_count"], 4)
            self.assertEqual(ms["total_count"], 5)
            self.assertEqual(ms["verified_count"], 1)
            self.assertEqual(ms["pct"], 80)
            self.assertEqual(ms["area_progress"][0]["done"], 4)
            self.assertEqual(ms["area_progress"][0]["total"], 5)

            area = db.list_areas(conn, project_id=pid)[0]
            self.assertEqual(area["task_counts"]["done"], 4)
            self.assertEqual(area["task_counts"]["total"], 5)

            ov = db.get_overview(conn, project_id=pid, milestone_id=mid)
            self.assertEqual(ov["kpi"]["done_tasks"], 4)
            self.assertEqual(ov["kpi"]["total_tasks"], 5)
            self.assertEqual(ov["kpi"]["verified_tasks"], 1)
            self.assertEqual(ov["kpi"]["pct"], 80)
        finally:
            conn.close()

    def test_zero_task_and_all_excluded_milestones_are_zero_of_zero(self) -> None:
        conn, pid, aid, mid = _setup_db()
        try:
            proj = db.get_project(conn, pid)
            assert proj is not None
            self.assertEqual(proj["summary"]["task_done"], 0)
            self.assertEqual(proj["summary"]["task_total"], 0)
            self.assertEqual(proj["summary"]["pct"], 0)

            ms = db.list_milestones(conn, project_id=pid)[0]
            self.assertEqual(ms["done_count"], 0)
            self.assertEqual(ms["total_count"], 0)
            self.assertEqual(ms["pct"], 0)
            self.assertEqual(ms["area_progress"], [])

            _insert_task(conn, "T-cancel", pid, aid, mid, "cancelled")
            _insert_task(
                conn,
                "T-prop",
                pid,
                aid,
                mid,
                "queued",
                proposed_by_person_id="P-guest",
                approved_at=None,
            )

            ms2 = db.list_milestones(conn, project_id=pid)[0]
            self.assertEqual(ms2["done_count"], 0)
            self.assertEqual(ms2["total_count"], 0)
            self.assertEqual(ms2["pct"], 0)
            self.assertEqual(ms2["area_progress"], [])

            area = db.list_areas(conn, project_id=pid)[0]
            self.assertEqual(area["task_counts"]["done"], 0)
            self.assertEqual(area["task_counts"]["total"], 0)

            ov = db.get_overview(conn, project_id=pid, milestone_id=mid)
            self.assertEqual(ov["kpi"]["done_tasks"], 0)
            self.assertEqual(ov["kpi"]["total_tasks"], 0)
            self.assertEqual(ov["kpi"]["pct"], 0)
        finally:
            conn.close()

    def test_unapproved_proposals_excluded_and_approved_proposals_included(self) -> None:
        conn, pid, aid, mid = _setup_db()
        try:
            _insert_task(conn, "T-done", pid, aid, mid, "done")
            _insert_task(
                conn,
                "T-prop-queued",
                pid,
                aid,
                mid,
                "queued",
                proposed_by_person_id="P-1",
                approved_at=None,
            )
            _insert_task(
                conn,
                "T-prop-running",
                pid,
                aid,
                mid,
                "running",
                proposed_by_person_id="P-1",
                approved_at=None,
            )
            _insert_task(
                conn,
                "T-prop-blocked",
                pid,
                aid,
                mid,
                "blocked",
                proposed_by_person_id="P-1",
                approved_at=None,
            )
            _insert_task(
                conn,
                "T-prop-done",
                pid,
                aid,
                mid,
                "done",
                proposed_by_person_id="P-1",
                approved_at=None,
            )
            _insert_task(
                conn,
                "T-prop-approved",
                pid,
                aid,
                mid,
                "human_closed",
                proposed_by_person_id="P-1",
                approved_at=1_700_000_000_500,
            )

            proj = db.get_project(conn, pid)
            assert proj is not None
            self.assertEqual(proj["summary"]["task_done"], 2)
            self.assertEqual(proj["summary"]["task_total"], 2)
            self.assertEqual(proj["summary"]["task_running"], 0)
            self.assertEqual(proj["summary"]["task_blocked"], 0)
            self.assertEqual(proj["summary"]["pct"], 100)

            ms = db.list_milestones(conn, project_id=pid)[0]
            self.assertEqual(ms["done_count"], 2)
            self.assertEqual(ms["total_count"], 2)
            self.assertEqual(ms["running_count"], 0)
            self.assertEqual(ms["blocked_count"], 0)
            self.assertEqual(ms["queued_count"], 0)
            self.assertEqual(ms["pct"], 100)
            self.assertEqual(ms["area_progress"][0]["done"], 2)
            self.assertEqual(ms["area_progress"][0]["total"], 2)

            area = db.list_areas(conn, project_id=pid)[0]
            self.assertEqual(area["task_counts"]["done"], 2)
            self.assertEqual(area["task_counts"]["total"], 2)
            self.assertEqual(area["task_counts"]["active"], 0)
            self.assertEqual(area["task_counts"]["blocked"], 0)

            ov = db.get_overview(conn, project_id=pid, milestone_id=mid)
            self.assertEqual(ov["kpi"]["done_tasks"], 2)
            self.assertEqual(ov["kpi"]["total_tasks"], 2)
            self.assertEqual(ov["kpi"]["active_tasks"], 0)
            self.assertEqual(ov["kpi"]["blocked_tasks"], 0)
            self.assertEqual(ov["kpi"]["pct"], 100)
        finally:
            conn.close()

    def test_init_db_migrates_legacy_tasks_table_for_proposal_columns(self) -> None:
        conn = db.connect(":memory:")
        try:
            conn.executescript(
                """
                CREATE TABLE projects (
                  project_id TEXT PRIMARY KEY,
                  repo TEXT NOT NULL UNIQUE,
                  default_branch TEXT NOT NULL DEFAULT 'main',
                  ci_ready INTEGER NOT NULL DEFAULT 0,
                  drift_warn_n INTEGER NOT NULL DEFAULT 20,
                  created_at INTEGER NOT NULL
                );
                CREATE TABLE milestones (
                  milestone_id TEXT PRIMARY KEY,
                  project_id TEXT NOT NULL,
                  title TEXT NOT NULL,
                  goal_criteria TEXT NOT NULL,
                  due_at INTEGER,
                  status TEXT NOT NULL DEFAULT 'planned',
                  created_at INTEGER NOT NULL,
                  updated_at INTEGER NOT NULL
                );
                CREATE TABLE areas (
                  area_id TEXT PRIMARY KEY,
                  project_id TEXT NOT NULL,
                  name TEXT NOT NULL,
                  scope_globs TEXT NOT NULL,
                  branch TEXT NOT NULL,
                  branch_mode TEXT NOT NULL DEFAULT 'two_tier',
                  owner_host_id TEXT,
                  base_commit TEXT NOT NULL,
                  merge_order TEXT NOT NULL DEFAULT '[]',
                  branch_state TEXT NOT NULL DEFAULT 'provisioned',
                  head_sha TEXT,
                  ahead_by INTEGER NOT NULL DEFAULT 0,
                  behind_by INTEGER NOT NULL DEFAULT 0,
                  open_pr_number INTEGER,
                  ci_status TEXT,
                  mergeable_state TEXT,
                  area_violation INTEGER NOT NULL DEFAULT 0,
                  last_synced_at INTEGER,
                  approved_by TEXT,
                  approved_at INTEGER,
                  created_at INTEGER NOT NULL
                );
                CREATE TABLE tasks (
                  task_id TEXT PRIMARY KEY,
                  project_id TEXT NOT NULL,
                  milestone_id TEXT,
                  area_id TEXT NOT NULL,
                  parent_task_id TEXT,
                  title TEXT NOT NULL,
                  priority TEXT NOT NULL DEFAULT 'P1',
                  due_at INTEGER,
                  depends_on TEXT NOT NULL DEFAULT '[]',
                  assignee_id TEXT,
                  verifier_id TEXT,
                  status TEXT NOT NULL DEFAULT 'queued',
                  attempt INTEGER NOT NULL DEFAULT 0,
                  broker_msg_id INTEGER,
                  fork_id TEXT,
                  target_head TEXT,
                  branch TEXT,
                  pr_number INTEGER,
                  merge_sha TEXT,
                  lease_until INTEGER,
                  last_heartbeat INTEGER,
                  reworks INTEGER NOT NULL DEFAULT 0,
                  close_reason TEXT,
                  created_by TEXT NOT NULL,
                  created_at INTEGER NOT NULL,
                  updated_at INTEGER NOT NULL
                );
                """
            )
            db.init_db(conn)
            cols = {
                row["name"]
                for row in conn.execute("PRAGMA table_info(tasks)").fetchall()
            }
            self.assertIn("proposed_by_person_id", cols)
            self.assertIn("approved_at", cols)
        finally:
            conn.close()


if __name__ == "__main__":
    unittest.main()
