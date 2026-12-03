"""Tests for WBS hierarchy, Gantt schedule columns, and PATCH endpoints."""

from __future__ import annotations

import json
import sqlite3
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

from teamd import db
from teamd.server import create_server

DAY_MS = 24 * 3600 * 1000


def _http_json(
    url: str,
    method: str = "GET",
    payload: dict[str, Any] | None = None,
) -> tuple[int, dict[str, Any]]:
    data: bytes | None = None
    headers = {"Accept": "application/json"}
    if payload is not None:
        data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:
            return resp.status, json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8")
        exc.close()
        return exc.code, json.loads(body) if body else {}


class WbsScheduleTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self.tmp_path = Path(self._tmpdir.name)
        self.db_path = self.tmp_path / "teamd.db"
        self.server = create_server(
            db_path=self.db_path,
            host="127.0.0.1",
            port=0,
            seed=True,
            quiet=True,
        )
        host, port = self.server.server_address[:2]
        self.base_url = f"http://{host}:{port}"
        self.server_thread = threading.Thread(
            target=self.server.serve_forever, daemon=True
        )
        self.server_thread.start()

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.server_thread.join(timeout=3)
        self._tmpdir.cleanup()

    def test_legacy_db_migration_adds_start_at_and_sort_order(self) -> None:
        legacy_path = self.tmp_path / "legacy_wbs.db"
        conn = sqlite3.connect(str(legacy_path))
        conn.row_factory = sqlite3.Row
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
              project_id TEXT NOT NULL REFERENCES projects(project_id),
              title TEXT NOT NULL,
              goal_criteria TEXT NOT NULL,
              due_at INTEGER,
              status TEXT NOT NULL DEFAULT 'planned',
              created_at INTEGER NOT NULL,
              updated_at INTEGER NOT NULL
            );
            CREATE TABLE areas (
              area_id TEXT PRIMARY KEY,
              project_id TEXT NOT NULL REFERENCES projects(project_id),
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
              project_id TEXT NOT NULL REFERENCES projects(project_id),
              milestone_id TEXT REFERENCES milestones(milestone_id),
              area_id TEXT NOT NULL REFERENCES areas(area_id),
              parent_task_id TEXT REFERENCES tasks(task_id),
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
            INSERT INTO projects VALUES ('p1', 'org/repo', 'main', 0, 20, 1000);
            INSERT INTO milestones VALUES ('M-OLD', 'p1', 'Legacy MS', 'Done', 5000, 'active', 1000, 1000);
            INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, approved_by, approved_at, created_at)
              VALUES ('a1', 'p1', 'api', '["src/**"]', 'area/api', 'abc', 'human', 1000, 1000);
            INSERT INTO tasks (task_id, project_id, milestone_id, area_id, title, due_at, created_by, created_at, updated_at)
              VALUES ('T-OLD', 'p1', 'M-OLD', 'a1', 'Legacy Task', 4000, 'human', 1000, 1000);
            """
        )
        conn.commit()
        conn.close()

        migrated = db.connect(legacy_path)
        try:
            db.init_db(migrated)
            ms_cols = {
                r["name"]
                for r in migrated.execute("PRAGMA table_info(milestones)").fetchall()
            }
            task_cols = {
                r["name"]
                for r in migrated.execute("PRAGMA table_info(tasks)").fetchall()
            }
            self.assertIn("start_at", ms_cols)
            self.assertIn("sort_order", ms_cols)
            self.assertIn("start_at", task_cols)
            self.assertIn("sort_order", task_cols)

            ms_list = db.list_milestones(migrated, project_id="p1")
            self.assertEqual(len(ms_list), 1)
            self.assertIsNone(ms_list[0]["start_at"])
            self.assertEqual(ms_list[0]["sort_order"], 0)

            task_list = db.list_tasks(migrated, project_id="p1")
            self.assertEqual(len(task_list), 1)
            self.assertIsNone(task_list[0]["start_at"])
            self.assertEqual(task_list[0]["sort_order"], 0)
        finally:
            migrated.close()

    def test_get_wbs_returns_tree_edges_range_and_unscheduled(self) -> None:
        # Create an unscheduled task (milestone_id = None)
        c_status, unsched = _http_json(
            f"{self.base_url}/api/tasks",
            method="POST",
            payload={
                "area_id": "api",
                "title": "미배정 백로그 작업",
                "start_at": db.now_ms() + 15 * DAY_MS,
                "due_at": db.now_ms() + 17 * DAY_MS,
                "sort_order": 5,
            },
        )
        self.assertEqual(c_status, 201)
        unsched_id = unsched["task_id"]

        status, wbs = _http_json(f"{self.base_url}/api/wbs?project_id=peers-bridge")
        self.assertEqual(status, 200)
        self.assertEqual(wbs["project_id"], "peers-bridge")

        # Milestones ordered by sort_order ASC (M1=10, M2=20)
        ms_ids = [m["milestone_id"] for m in wbs["milestones"]]
        self.assertEqual(ms_ids, ["M1", "M2"])

        m1 = wbs["milestones"][0]
        self.assertIsNotNone(m1["start_at"])
        self.assertIsNotNone(m1["due_at"])
        self.assertLessEqual(m1["start_at"], m1["due_at"])

        # M1 root tasks should be T-01, T-02 (child T-03), T-04 (child T-05), T-06
        m1_root_ids = [t["task_id"] for t in m1["tasks"]]
        self.assertEqual(m1_root_ids, ["T-01", "T-02", "T-04", "T-06"])

        t02 = next(t for t in m1["tasks"] if t["task_id"] == "T-02")
        self.assertEqual([c["task_id"] for c in t02["children"]], ["T-03"])
        t04 = next(t for t in m1["tasks"] if t["task_id"] == "T-04")
        self.assertEqual([c["task_id"] for c in t04["children"]], ["T-05"])

        # Unscheduled tasks separated from milestones
        unsched_ids = [t["task_id"] for t in wbs["unscheduled_tasks"]]
        self.assertIn(unsched_id, unsched_ids)

        # Edges reflect depends_on relationships
        edges = wbs["edges"]
        self.assertIn({"from_task_id": "T-02", "to_task_id": "T-03"}, edges)
        self.assertIn({"from_task_id": "T-04", "to_task_id": "T-07"}, edges)
        self.assertIn({"from_task_id": "T-04", "to_task_id": "T-08"}, edges)

        # Range covers min_start_at..max_due_at including the newly created task
        wbs_range = wbs["range"]
        self.assertIsNotNone(wbs_range["min_start_at"])
        self.assertIsNotNone(wbs_range["max_due_at"])
        self.assertLessEqual(wbs_range["min_start_at"], wbs_range["max_due_at"])
        self.assertGreaterEqual(wbs_range["max_due_at"], unsched["due_at"])

    def test_patch_milestone_schedule_order_validation_and_sse(self) -> None:
        sub_q = self.server.bus.subscribe()
        try:
            now = db.now_ms()
            new_start = now - 3 * DAY_MS
            new_due = now + 5 * DAY_MS

            status, updated = _http_json(
                f"{self.base_url}/api/milestones/M2",
                method="PATCH",
                payload={
                    "title": "Phase 2 일정 조정",
                    "start_at": new_start,
                    "due_at": new_due,
                    "sort_order": 1,
                    "status": "active",
                },
            )
            self.assertEqual(status, 200)
            self.assertEqual(updated["title"], "Phase 2 일정 조정")
            self.assertEqual(updated["start_at"], new_start)
            self.assertEqual(updated["due_at"], new_due)
            self.assertEqual(updated["sort_order"], 1)
            self.assertEqual(updated["status"], "active")

            # SSE frame published
            frame = sub_q.get(timeout=2.0)
            self.assertIsNotNone(frame)
            assert frame is not None
            self.assertIn("milestone_updated", frame)
            self.assertIn("M2", frame)

            # list_milestones now puts M2 first because sort_order=1 < M1(10)
            g_status, g_body = _http_json(f"{self.base_url}/api/milestones")
            self.assertEqual(g_status, 200)
            self.assertEqual(
                [m["milestone_id"] for m in g_body["milestones"]], ["M2", "M1"]
            )

            # Reversed dates (start_at > due_at) -> 400
            bad_status, bad_body = _http_json(
                f"{self.base_url}/api/milestones/M2",
                method="PATCH",
                payload={"start_at": new_due + DAY_MS, "due_at": new_due},
            )
            self.assertEqual(bad_status, 400)
            self.assertIn("error", bad_body)

            # Unknown milestone -> 404
            nf_status, _ = _http_json(
                f"{self.base_url}/api/milestones/M-UNKNOWN",
                method="PATCH",
                payload={"sort_order": 99},
            )
            self.assertEqual(nf_status, 404)
        finally:
            self.server.bus.unsubscribe(sub_q)

    def test_patch_task_schedule_deps_parent_guards_and_audit(self) -> None:
        sub_q = self.server.bus.subscribe()
        try:
            now = db.now_ms()
            new_start = now + 1 * DAY_MS
            new_due = now + 6 * DAY_MS

            # Valid schedule + depends_on + parent_task_id + sort_order update
            status, updated = _http_json(
                f"{self.base_url}/api/tasks/T-08",
                method="PATCH",
                payload={
                    "start_at": new_start,
                    "due_at": new_due,
                    "depends_on": ["T-04", "T-06"],
                    "parent_task_id": "T-07",
                    "sort_order": 5,
                    "actor": "pm-lead",
                },
            )
            self.assertEqual(status, 200)
            self.assertEqual(updated["start_at"], new_start)
            self.assertEqual(updated["due_at"], new_due)
            self.assertEqual(updated["depends_on"], ["T-04", "T-06"])
            self.assertEqual(updated["parent_task_id"], "T-07")
            self.assertEqual(updated["sort_order"], 5)

            # SSE broadcast received
            frame = sub_q.get(timeout=2.0)
            self.assertIsNotNone(frame)
            assert frame is not None
            self.assertIn("task_updated", frame)
            self.assertIn("T-08", frame)

            # Verify task_audit recorded schedule_updated
            a_status, a_body = _http_json(f"{self.base_url}/api/tasks/T-08/audit")
            self.assertEqual(a_status, 200)
            sched_events = [
                e for e in a_body["audit"] if e["event"] == "schedule_updated"
            ]
            self.assertEqual(len(sched_events), 1)
            self.assertEqual(sched_events[0]["actor"], "pm-lead")
            changes = sched_events[0]["detail"]["changes"]
            self.assertEqual(changes["parent_task_id"]["to"], "T-07")
            self.assertEqual(changes["depends_on"]["to"], ["T-04", "T-06"])

            # Non-schedule metadata update records 'updated'
            m_status, m_updated = _http_json(
                f"{self.base_url}/api/tasks/T-08",
                method="PATCH",
                payload={"title": "리베이스 일괄 트리거 UI (수정)", "priority": "P1"},
            )
            self.assertEqual(m_status, 200)
            self.assertEqual(m_updated["priority"], "P1")
            a2_status, a2_body = _http_json(f"{self.base_url}/api/tasks/T-08/audit")
            self.assertEqual(a2_status, 200)
            self.assertTrue(
                any(e["event"] == "updated" for e in a2_body["audit"])
            )

            # Self-reference parent_task_id -> 400
            self_status, _ = _http_json(
                f"{self.base_url}/api/tasks/T-07",
                method="PATCH",
                payload={"parent_task_id": "T-07"},
            )
            self.assertEqual(self_status, 400)

            # Cyclic parent_task_id (T-08 -> T-07, now trying T-07 -> T-08) -> 400
            cyc_status, _ = _http_json(
                f"{self.base_url}/api/tasks/T-07",
                method="PATCH",
                payload={"parent_task_id": "T-08"},
            )
            self.assertEqual(cyc_status, 400)

            # start_at > due_at -> 400
            inv_status, _ = _http_json(
                f"{self.base_url}/api/tasks/T-08",
                method="PATCH",
                payload={"start_at": new_due + DAY_MS, "due_at": new_due},
            )
            self.assertEqual(inv_status, 400)

            # Unapproved area ('infra' in demo seed has approved_by IS NULL) -> 400
            unapp_status, _ = _http_json(
                f"{self.base_url}/api/tasks/T-08",
                method="PATCH",
                payload={"area_id": "infra"},
            )
            self.assertEqual(unapp_status, 400)

            # Unknown task -> 404
            nf_status, _ = _http_json(
                f"{self.base_url}/api/tasks/T-DOES-NOT-EXIST",
                method="PATCH",
                payload={"sort_order": 1},
            )
            self.assertEqual(nf_status, 404)
        finally:
            self.server.bus.unsubscribe(sub_q)


if __name__ == "__main__":
    unittest.main()
