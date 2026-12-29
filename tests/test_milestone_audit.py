"""Tests for milestone_audit history and due_changes/first_due_at in teamd.db."""

from __future__ import annotations

import http.client
import json
import sqlite3
import tempfile
import threading
import unittest
from pathlib import Path

from teamd import db
from teamd.server import create_server

DAY_MS = 24 * 60 * 60 * 1000
BASE_DUE = 1_766_880_000_000  # 2025-12-28T00:00:00Z


def _setup_db() -> tuple[sqlite3.Connection, str]:
    conn = db.connect(":memory:")
    db.init_db(conn)
    pid = "ms-audit-py"
    db.create_project(
        conn,
        {
            "project_id": pid,
            "name": pid,
            "repo": f"acme/{pid}",
        },
    )
    return conn, pid


def _find_ms(items: list[dict], milestone_id: str) -> dict:
    for m in items:
        if m["milestone_id"] == milestone_id:
            return m
    raise AssertionError(f"Milestone {milestone_id} not found")


class MilestoneAuditTest(unittest.TestCase):
    def test_pushing_due_date_twice_records_two_oldest_first_changes_and_preserves_first_due_at(self) -> None:
        conn, pid = _setup_db()
        due1 = BASE_DUE
        due2 = BASE_DUE + 3 * DAY_MS
        due3 = BASE_DUE + 8 * DAY_MS

        created = db.create_milestone(
            conn,
            {
                "project_id": pid,
                "milestone_id": "M-TWICE",
                "title": "Release",
                "start_at": due1 - 10 * DAY_MS,
                "due_at": due1,
                "status": "active",
            },
        )
        self.assertEqual(created["due_changes"], [])
        self.assertIsNone(created["first_due_at"])

        db.update_milestone(conn, "M-TWICE", {"due_at": due2, "actor": "owner"})
        after_second = db.update_milestone(conn, "M-TWICE", {"due_at": due3, "actor": "pm"})

        changes = after_second["due_changes"]
        self.assertEqual(len(changes), 2)
        self.assertEqual(changes[0]["field"], "due_at")
        self.assertEqual(changes[0]["old_value"], str(due1))
        self.assertEqual(changes[0]["new_value"], str(due2))
        self.assertEqual(changes[0]["actor"], "owner")
        self.assertGreater(changes[0]["at"], 0)

        self.assertEqual(changes[1]["field"], "due_at")
        self.assertEqual(changes[1]["old_value"], str(due2))
        self.assertEqual(changes[1]["new_value"], str(due3))
        self.assertEqual(changes[1]["actor"], "pm")
        self.assertGreaterEqual(changes[1]["at"], changes[0]["at"])

        self.assertEqual(after_second["first_due_at"], str(due1))

        listed = db.list_milestones(conn, project_id=pid)
        self.assertEqual(_find_ms(listed, "M-TWICE")["due_changes"], changes)
        self.assertEqual(_find_ms(listed, "M-TWICE")["first_due_at"], str(due1))

        ov = db.get_overview(conn, project_id=pid)
        self.assertEqual(_find_ms(ov["milestones"], "M-TWICE")["due_changes"], changes)
        self.assertEqual(_find_ms(ov["milestones"], "M-TWICE")["first_due_at"], str(due1))

        wbs = db.get_wbs(conn, project_id=pid)
        self.assertEqual(_find_ms(wbs["milestones"], "M-TWICE")["due_changes"], changes)
        self.assertEqual(_find_ms(wbs["milestones"], "M-TWICE")["first_due_at"], str(due1))

    def test_updating_with_same_due_date_does_not_add_audit_row(self) -> None:
        conn, pid = _setup_db()
        db.create_milestone(
            conn,
            {
                "project_id": pid,
                "milestone_id": "M-NOOP",
                "title": "Noop",
                "due_at": BASE_DUE,
                "status": "planned",
            },
        )
        updated = db.update_milestone(
            conn,
            "M-NOOP",
            {
                "title": "Noop Renamed",
                "due_at": BASE_DUE,
                "status": "planned",
                "start_at": None,
            },
        )
        self.assertEqual(updated["due_changes"], [])
        self.assertIsNone(updated["first_due_at"])
        cnt = conn.execute(
            "SELECT COUNT(*) AS cnt FROM milestone_audit WHERE milestone_id = ?",
            ("M-NOOP",),
        ).fetchone()["cnt"]
        self.assertEqual(cnt, 0)

    def test_start_at_and_status_changes_log_without_polluting_due_changes(self) -> None:
        conn, pid = _setup_db()
        start1 = BASE_DUE - 10 * DAY_MS
        start2 = BASE_DUE - 5 * DAY_MS
        db.create_milestone(
            conn,
            {
                "project_id": pid,
                "milestone_id": "M-FIELDS",
                "title": "Fields",
                "start_at": start1,
                "due_at": BASE_DUE,
                "status": "planned",
            },
        )
        updated = db.update_milestone(
            conn,
            "M-FIELDS",
            {"start_at": start2, "status": "active"},
        )
        self.assertEqual(updated["due_changes"], [])
        self.assertIsNone(updated["first_due_at"])

        rows = [
            (r["field"], r["old_value"], r["new_value"], r["actor"])
            for r in conn.execute(
                "SELECT field, old_value, new_value, actor FROM milestone_audit WHERE milestone_id = ? ORDER BY id ASC",
                ("M-FIELDS",),
            ).fetchall()
        ]
        self.assertEqual(
            rows,
            [
                ("status", "planned", "active", "human"),
                ("start_at", str(start1), str(start2), "human"),
            ],
        )

    def test_legacy_v024_db_without_milestone_audit_returns_empty_due_changes_and_null_first_due_at(self) -> None:
        conn = db.connect(":memory:")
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
            INSERT INTO projects (project_id, repo, created_at) VALUES ('legacy-p', 'acme/legacy', 1);
            INSERT INTO milestones (milestone_id, project_id, title, goal_criteria, due_at, status, created_at, updated_at)
            VALUES ('M-OLD', 'legacy-p', 'Old Goal', '', 1766880000000, 'active', 1, 1);
            """
        )
        db.init_db(conn)
        items = db.list_milestones(conn, project_id="legacy-p")
        self.assertEqual(len(items), 1)
        self.assertEqual(items[0]["due_changes"], [])
        self.assertIsNone(items[0]["first_due_at"])

        new_due = BASE_DUE + 5 * DAY_MS
        updated = db.update_milestone(conn, "M-OLD", {"due_at": new_due})
        self.assertEqual(len(updated["due_changes"]), 1)
        self.assertEqual(updated["due_changes"][0]["old_value"], str(BASE_DUE))
        self.assertEqual(updated["due_changes"][0]["new_value"], str(new_due))
        self.assertEqual(updated["first_due_at"], str(BASE_DUE))

    def test_rest_patch_milestone_records_actor_and_returns_due_changes(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            web_dir = Path(tmpdir) / "web"
            web_dir.mkdir(parents=True, exist_ok=True)
            (web_dir / "team.html").write_text("ok", encoding="utf-8")
            server = create_server(
                db_path=Path(tmpdir) / "teamd.db",
                web_dir=web_dir,
                host="127.0.0.1",
                port=0,
            )
            t = threading.Thread(target=server.serve_forever, daemon=True)
            t.start()
            try:
                port = server.server_address[1]
                conn_http = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
                db_path = Path(tmpdir) / "teamd.db"
                setup_conn = db.connect(db_path)
                try:
                    db.create_project(
                        setup_conn,
                        {"project_id": "p-rest", "name": "p-rest", "repo": "acme/p-rest"},
                    )
                    db.create_milestone(
                        setup_conn,
                        {
                            "project_id": "p-rest",
                            "milestone_id": "M-REST",
                            "title": "REST Goal",
                            "due_at": BASE_DUE,
                            "status": "active",
                        },
                    )
                finally:
                    setup_conn.close()
                new_due = BASE_DUE + 8 * DAY_MS
                conn_http.request(
                    "PATCH",
                    "/api/milestones/M-REST",
                    body=json.dumps({"due_at": new_due, "actor": "duet2"}),
                    headers={"Content-Type": "application/json"},
                )
                resp = conn_http.getresponse()
                body = json.loads(resp.read().decode("utf-8"))
                self.assertEqual(resp.status, 200)
                self.assertEqual(len(body["due_changes"]), 1)
                self.assertEqual(body["due_changes"][0]["actor"], "duet2")
                self.assertEqual(body["first_due_at"], str(BASE_DUE))
                conn_http.close()
            finally:
                server.shutdown()
                server.server_close()
                t.join(timeout=2)


if __name__ == "__main__":
    unittest.main()
