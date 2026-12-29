"""Tests for GET /api/team/flow and teamd.flow.get_team_flow."""

from __future__ import annotations

import http.client
import json
import sqlite3
import tempfile
import threading
import time
import unittest
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from teamd import db, flow
from teamd.server import create_server

DAY_MS = 24 * 60 * 60 * 1000


def _utc_ms(year: int, month: int, day: int, hour: int = 0, minute: int = 0) -> int:
    return int(
        datetime(year, month, day, hour, minute, tzinfo=timezone.utc).timestamp() * 1000
    )


def _setup_schema(conn: sqlite3.Connection) -> None:
    db.init_db(conn)


def _insert_project(
    conn: sqlite3.Connection,
    project_id: str,
    repo: str,
    *,
    status: str = "active",
    ts: int = 1_700_000_000_000,
) -> None:
    conn.execute(
        "INSERT INTO projects (project_id, name, repo, status, created_at) VALUES (?, ?, ?, ?, ?)",
        (project_id, project_id, repo, status, ts),
    )


def _insert_area(
    conn: sqlite3.Connection,
    area_id: str,
    project_id: str,
    name: str = "python",
    *,
    ts: int = 1_700_000_000_000,
) -> None:
    conn.execute(
        """
        INSERT INTO areas (
            area_id, project_id, name, scope_globs, branch, base_commit,
            approved_by, approved_at, created_at
        )
        VALUES (?, ?, ?, '["**"]', ?, 'abc', 'human', ?, ?)
        """,
        (area_id, project_id, name, f"area/{name}", ts, ts),
    )


def _insert_task(
    conn: sqlite3.Connection,
    task_id: str,
    project_id: str,
    area_id: str,
    *,
    status: str = "queued",
    created_at: int,
    updated_at: int | None = None,
    proposed_by_person_id: str | None = None,
    approved_at: int | None = None,
) -> None:
    conn.execute(
        """
        INSERT INTO tasks (
            task_id, project_id, area_id, title, status, created_by,
            created_at, updated_at, proposed_by_person_id, approved_at
        )
        VALUES (?, ?, ?, ?, ?, 'human', ?, ?, ?, ?)
        """,
        (
            task_id,
            project_id,
            area_id,
            f"Task {task_id}",
            status,
            created_at,
            created_at if updated_at is None else updated_at,
            proposed_by_person_id,
            approved_at,
        ),
    )


def _insert_transition(
    conn: sqlite3.Connection,
    task_id: str,
    at: int,
    from_status: str,
    to_status: str,
) -> None:
    conn.execute(
        """
        INSERT INTO task_audit (task_id, at, actor, event, detail)
        VALUES (?, ?, 'human', 'transition', ?)
        """,
        (
            task_id,
            at,
            json.dumps({"from": from_status, "to": to_status}),
        ),
    )


class TeamFlowTest(unittest.TestCase):
    def setUp(self) -> None:
        self.conn = db.connect(":memory:")
        _setup_schema(self.conn)
        # Anchor: 2026-06-15 03:00 UTC (= 2026-06-15 12:00 KST, safely mid-day in both UTC and KST)
        self.now = _utc_ms(2026, 6, 15, 3, 0)

    def tearDown(self) -> None:
        self.conn.close()

    def test_1_last_day_matches_overview_with_exclusions(self) -> None:
        _insert_project(self.conn, "p-active", "owner/active", status="active", ts=self.now - 20 * DAY_MS)
        _insert_area(self.conn, "a-active", "p-active")
        _insert_project(self.conn, "p-arch", "owner/arch", status="archived", ts=self.now - 20 * DAY_MS)
        _insert_area(self.conn, "a-arch", "p-arch")

        t0 = self.now - 10 * DAY_MS
        # Active countable tasks
        _insert_task(self.conn, "T-done", "p-active", "a-active", status="done", created_at=t0, updated_at=t0 + 2 * DAY_MS)
        _insert_transition(self.conn, "T-done", t0 + 2 * DAY_MS, "running", "done")

        _insert_task(self.conn, "T-hc", "p-active", "a-active", status="human_closed", created_at=t0, updated_at=t0 + 3 * DAY_MS)
        _insert_transition(self.conn, "T-hc", t0 + 3 * DAY_MS, "blocked", "human_closed")

        _insert_task(self.conn, "T-open", "p-active", "a-active", status="running", created_at=t0, updated_at=t0 + 1 * DAY_MS)

        # Approved proposal (counts starting at approved_at)
        _insert_task(
            self.conn,
            "T-prop-ok",
            "p-active",
            "a-active",
            status="queued",
            created_at=t0,
            updated_at=t0 + 4 * DAY_MS,
            proposed_by_person_id="person-1",
            approved_at=t0 + 4 * DAY_MS,
        )

        # Unapproved proposal (excluded)
        _insert_task(
            self.conn,
            "T-prop-wait",
            "p-active",
            "a-active",
            status="queued",
            created_at=t0,
            updated_at=t0,
            proposed_by_person_id="person-1",
            approved_at=None,
        )

        # Cancelled task (excluded)
        _insert_task(self.conn, "T-cancel", "p-active", "a-active", status="cancelled", created_at=t0, updated_at=t0 + 2 * DAY_MS)
        _insert_transition(self.conn, "T-cancel", t0 + 2 * DAY_MS, "queued", "cancelled")

        # Direct done task with no audit rows (reconciled)
        _insert_task(self.conn, "T-noaudit-done", "p-active", "a-active", status="done", created_at=t0, updated_at=self.now - DAY_MS)

        # Archived project tasks (excluded when project_id is None, included when explicitly requested)
        _insert_task(self.conn, "T-arch-1", "p-arch", "a-arch", status="done", created_at=t0, updated_at=t0)
        _insert_task(self.conn, "T-arch-2", "p-arch", "a-arch", status="queued", created_at=t0, updated_at=t0)

        overview_all = db.get_overview(self.conn, project_id=None, now=self.now)
        flow_all = db.get_team_flow(self.conn, project_id=None, days=14, tz_offset_min=540, now=self.now)
        self.assertEqual(len(flow_all["days"]), 14)
        self.assertEqual(flow_all["days"][-1]["total"], overview_all["kpi"]["total_tasks"])
        self.assertEqual(flow_all["days"][-1]["done"], overview_all["kpi"]["done_tasks"])
        self.assertEqual(flow_all["days"][-1]["total"], 5)
        self.assertEqual(flow_all["days"][-1]["done"], 3)

        # Explicit archived project keeps its tasks and matches overview.
        overview_arch = db.get_overview(self.conn, project_id="p-arch", now=self.now)
        flow_arch = db.get_team_flow(self.conn, project_id="p-arch", days=14, tz_offset_min=540, now=self.now)
        self.assertEqual(flow_arch["days"][-1]["total"], overview_arch["kpi"]["total_tasks"])
        self.assertEqual(flow_arch["days"][-1]["done"], overview_arch["kpi"]["done_tasks"])
        self.assertEqual(flow_arch["days"][-1]["total"], 2)
        self.assertEqual(flow_arch["days"][-1]["done"], 1)

    def test_2_reopen_after_done_gives_1_0_1(self) -> None:
        _insert_project(self.conn, "p1", "owner/p1", ts=self.now - 10 * DAY_MS)
        _insert_area(self.conn, "a1", "p1")

        # Created 5d ago -> done 3d ago -> reopened yesterday -> done today
        _insert_task(
            self.conn,
            "T-reopen",
            "p1",
            "a1",
            status="done",
            created_at=self.now - 5 * DAY_MS,
            updated_at=self.now,
        )
        _insert_transition(self.conn, "T-reopen", self.now - 3 * DAY_MS, "running", "done")
        _insert_transition(self.conn, "T-reopen", self.now - 1 * DAY_MS, "done", "running")
        _insert_transition(self.conn, "T-reopen", self.now, "running", "done")

        res = flow.get_team_flow(self.conn, project_id="p1", days=6, tz_offset_min=540, now=self.now)
        by_idx_done = [d["done"] for d in res["days"]]
        by_idx_total = [d["total"] for d in res["days"]]
        # Days: [today-5, today-4, today-3, today-2, today-1, today]
        self.assertEqual(by_idx_total, [1, 1, 1, 1, 1, 1])
        self.assertEqual(by_idx_done, [0, 0, 1, 1, 0, 1])
        self.assertEqual(by_idx_done[-3:], [1, 0, 1])
        self.assertEqual(res["last7"], {"done": 1, "created": 1})

    def test_2b_last7_done_requires_currently_done_latest_entry(self) -> None:
        _insert_project(self.conn, "p1", "owner/p1", ts=self.now - 10 * DAY_MS)
        _insert_area(self.conn, "a1", "p1")

        # Case 1: completed 3d ago -> reopened yesterday -> still open today => last7.done == 0
        _insert_task(
            self.conn,
            "T-still-open",
            "p1",
            "a1",
            status="running",
            created_at=self.now - 5 * DAY_MS,
            updated_at=self.now - 1 * DAY_MS,
        )
        _insert_transition(self.conn, "T-still-open", self.now - 3 * DAY_MS, "running", "done")
        _insert_transition(self.conn, "T-still-open", self.now - 1 * DAY_MS, "done", "running")

        res_open = flow.get_team_flow(self.conn, project_id="p1", days=7, tz_offset_min=540, now=self.now)
        self.assertEqual(res_open["last7"]["done"], 0)
        self.assertEqual(res_open["days"][-1]["done"], 0)

        # Case 2: completed 3d ago -> reopened yesterday -> completed today => last7.done == 1
        _insert_transition(self.conn, "T-still-open", self.now, "running", "done")
        self.conn.execute(
            "UPDATE tasks SET status = 'done', updated_at = ? WHERE task_id = 'T-still-open'",
            (self.now,),
        )

        res_redone = flow.get_team_flow(self.conn, project_id="p1", days=7, tz_offset_min=540, now=self.now)
        self.assertEqual(res_redone["last7"]["done"], 1)
        self.assertEqual(res_redone["days"][-1]["done"], 1)

    def test_3_cancel_drops_total_and_proposal_starts_at_approved_at(self) -> None:
        _insert_project(self.conn, "p1", "owner/p1", ts=self.now - 10 * DAY_MS)
        _insert_area(self.conn, "a1", "p1")

        # Task A: created 5d ago, done 4d ago, cancelled 2d ago (drops both total and done starting 2d ago)
        _insert_task(
            self.conn,
            "T-A",
            "p1",
            "a1",
            status="cancelled",
            created_at=self.now - 5 * DAY_MS,
            updated_at=self.now - 2 * DAY_MS,
        )
        _insert_transition(self.conn, "T-A", self.now - 4 * DAY_MS, "queued", "done")
        _insert_transition(self.conn, "T-A", self.now - 2 * DAY_MS, "done", "cancelled")

        # Proposal B: created 5d ago, approved 1d ago (must NOT count before 1d ago)
        _insert_task(
            self.conn,
            "T-B",
            "p1",
            "a1",
            status="done",
            created_at=self.now - 5 * DAY_MS,
            updated_at=self.now,
            proposed_by_person_id="member-1",
            approved_at=self.now - 1 * DAY_MS,
        )
        # Even if a transition existed before approved_at, it must not count pre-approval.
        _insert_transition(self.conn, "T-B", self.now - 3 * DAY_MS, "queued", "running")
        _insert_transition(self.conn, "T-B", self.now, "running", "done")

        # Unapproved proposal C: never counts
        _insert_task(
            self.conn,
            "T-C",
            "p1",
            "a1",
            status="done",
            created_at=self.now - 5 * DAY_MS,
            updated_at=self.now,
            proposed_by_person_id="member-2",
            approved_at=None,
        )

        res = db.get_team_flow(self.conn, project_id="p1", days=6, tz_offset_min=540, now=self.now)
        # Days: [today-5, today-4, today-3, today-2, today-1, today]
        self.assertEqual([d["total"] for d in res["days"]], [1, 1, 1, 0, 1, 1])
        self.assertEqual([d["done"] for d in res["days"]], [0, 1, 1, 0, 0, 1])
        self.assertEqual(res["last7"], {"done": 1, "created": 1})

    def test_4_timezone_boundary_540_vs_0(self) -> None:
        _insert_project(self.conn, "p1", "owner/p1", ts=_utc_ms(2026, 6, 1))
        _insert_area(self.conn, "a1", "p1")

        # 2026-06-14 16:00 UTC is:
        #   - 2026-06-14 in UTC (tz_offset_min=0)
        #   - 2026-06-15 01:00 in KST (tz_offset_min=540)
        event_ts = _utc_ms(2026, 6, 14, 16, 0)
        now_ts = _utc_ms(2026, 6, 15, 2, 0)

        _insert_task(
            self.conn,
            "T-tz",
            "p1",
            "a1",
            status="done",
            created_at=_utc_ms(2026, 6, 13, 12, 0),
            updated_at=event_ts,
        )
        _insert_transition(self.conn, "T-tz", event_ts, "running", "done")

        res_utc = db.get_team_flow(self.conn, project_id="p1", days=3, tz_offset_min=0, now=now_ts)
        res_kst = db.get_team_flow(self.conn, project_id="p1", days=3, tz_offset_min=540, now=now_ts)

        self.assertEqual([d["date"] for d in res_utc["days"]], ["2026-06-13", "2026-06-14", "2026-06-15"])
        self.assertEqual([d["done"] for d in res_utc["days"]], [0, 1, 1])

        self.assertEqual([d["date"] for d in res_kst["days"]], ["2026-06-13", "2026-06-14", "2026-06-15"])
        self.assertEqual([d["done"] for d in res_kst["days"]], [0, 0, 1])

    def test_clamp_and_legacy_schema_without_proposal_cols(self) -> None:
        res_low = db.get_team_flow(self.conn, days=-5, tz_offset_min=-2000, now=self.now)
        res_high = db.get_team_flow(self.conn, days=500, tz_offset_min=2000, now=self.now)
        self.assertEqual(len(res_low["days"]), 1)
        self.assertEqual(len(res_high["days"]), 90)

        legacy = sqlite3.connect(":memory:")
        legacy.row_factory = sqlite3.Row
        try:
            legacy.execute(
                "CREATE TABLE projects (project_id TEXT PRIMARY KEY, status TEXT NOT NULL DEFAULT 'active')"
            )
            legacy.execute(
                """
                CREATE TABLE tasks (
                    task_id TEXT PRIMARY KEY,
                    project_id TEXT NOT NULL,
                    status TEXT NOT NULL,
                    created_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL
                )
                """
            )
            legacy.execute("INSERT INTO projects (project_id, status) VALUES ('lp', 'active')")
            legacy.execute(
                "INSERT INTO tasks (task_id, project_id, status, created_at, updated_at) VALUES ('LT-1', 'lp', 'done', ?, ?)",
                (self.now - 2 * DAY_MS, self.now),
            )
            res = db.get_team_flow(legacy, days=3, now=self.now)
            self.assertEqual([d["total"] for d in res["days"]], [1, 1, 1])
            self.assertEqual([d["done"] for d in res["days"]], [0, 0, 1])
            self.assertEqual(res["last7"], {"done": 1, "created": 1})
        finally:
            legacy.close()

    def test_5_http_endpoint(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            db_path = Path(tmpdir) / "teamd.db"
            web_dir = Path(tmpdir) / "web"
            web_dir.mkdir(parents=True, exist_ok=True)
            (web_dir / "team.html").write_text("<html>ok</html>", encoding="utf-8")
            server = create_server(
                db_path=db_path,
                web_dir=web_dir,
                host="127.0.0.1",
                port=0,
                seed=True,
                quiet=True,
            )
            host, port = server.server_address[:2]
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                conn = http.client.HTTPConnection(host, port, timeout=5)
                try:
                    conn.request("GET", "/api/team/flow?days=7&tz_offset_min=540")
                    resp = conn.getresponse()
                    data = json.loads(resp.read().decode("utf-8"))
                    self.assertEqual(resp.status, 200)
                    self.assertEqual(len(data["days"]), 7)
                    self.assertIn("last7", data)
                    self.assertIn("done", data["last7"])
                    self.assertIn("created", data["last7"])

                    conn.request("GET", "/api/team/overview")
                    ov_resp = conn.getresponse()
                    ov = json.loads(ov_resp.read().decode("utf-8"))
                    self.assertEqual(ov_resp.status, 200)
                    self.assertEqual(data["days"][-1]["total"], ov["kpi"]["total_tasks"])
                    self.assertEqual(data["days"][-1]["done"], ov["kpi"]["done_tasks"])

                    # Clamping via HTTP query params
                    conn.request("GET", "/api/team/flow?days=999&tz_offset_min=-9999&project_id=")
                    clamp_resp = conn.getresponse()
                    clamp_data = json.loads(clamp_resp.read().decode("utf-8"))
                    self.assertEqual(clamp_resp.status, 200)
                    self.assertEqual(len(clamp_data["days"]), 90)

                    # Invalid non-integer days -> 400
                    conn.request("GET", "/api/team/flow?days=abc")
                    bad_resp = conn.getresponse()
                    bad_resp.read()
                    self.assertEqual(bad_resp.status, 400)
                finally:
                    conn.close()
            finally:
                server.shutdown()
                server.server_close()
                thread.join(timeout=3)

    def test_6_performance_1000_tasks_20000_audits(self) -> None:
        _insert_project(self.conn, "p-perf", "owner/perf", ts=self.now - 30 * DAY_MS)
        _insert_area(self.conn, "a-perf", "p-perf")

        task_rows = []
        audit_rows = []
        statuses = ("queued", "dispatched", "running", "verifying", "done")
        for i in range(1000):
            tid = f"PERF-{i:04d}"
            created_at = self.now - ((i % 25) + 1) * DAY_MS
            final_status = "cancelled" if i % 20 == 0 else ("done" if i % 2 == 0 else "running")
            task_rows.append(
                (
                    tid,
                    "p-perf",
                    "a-perf",
                    f"Perf Task {i}",
                    final_status,
                    "bench",
                    created_at,
                    created_at + 19 * 3600 * 1000,
                )
            )
            for j in range(20):
                step_at = created_at + j * 3600 * 1000
                if j == 19:
                    to_st = final_status
                else:
                    to_st = statuses[j % len(statuses)]
                from_st = statuses[(j - 1) % len(statuses)] if j > 0 else "queued"
                audit_rows.append(
                    (
                        tid,
                        step_at,
                        "bench",
                        "transition",
                        json.dumps({"from": from_st, "to": to_st}),
                    )
                )

        self.conn.executemany(
            """
            INSERT INTO tasks (
                task_id, project_id, area_id, title, status, created_by, created_at, updated_at
            )
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            """,
            task_rows,
        )
        self.conn.executemany(
            """
            INSERT INTO task_audit (task_id, at, actor, event, detail)
            VALUES (?, ?, ?, ?, ?)
            """,
            audit_rows,
        )
        self.conn.commit()

        t0 = time.perf_counter()
        res = db.get_team_flow(self.conn, project_id="p-perf", days=30, tz_offset_min=540, now=self.now)
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        print(f"\n[bench] get_team_flow(1000 tasks, 20000 audits): {elapsed_ms:.2f} ms")

        self.assertEqual(len(res["days"]), 30)
        self.assertEqual(res["days"][-1]["total"], 950)
        self.assertEqual(res["days"][-1]["done"], 450)
        self.assertLess(elapsed_ms, 200.0, f"Expected < 200ms, got {elapsed_ms:.2f}ms")


if __name__ == "__main__":
    unittest.main()
