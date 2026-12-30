"""Unit tests for Wave 2 UX P0 Python hub parity items.

Covers:
- [3-03] member_check inbox parity (LATEST_VERIFYING_IS_ME_WEB_SQL + subtitle)
- [6-02] Signal-alive no-progress detection (last_progress_at, warn & inbox thresholds)
- [10-01] Default "전체" area on project creation + empty area_id fallback
- [9-01] Server-side idempotency keys on POST projects/tasks/milestones/threads
"""

from __future__ import annotations

import json
import os
import tempfile
import threading
import unittest
from http.client import HTTPConnection
from pathlib import Path
from unittest import mock

from teamd import db, state_machine
from teamd.server import create_server


def _make_conn(tmp: str) -> db.sqlite3.Connection:
    conn = db.connect(Path(tmp) / "teamd.db")
    db.init_db(conn)
    return conn


def _add_people_tables(conn: db.sqlite3.Connection) -> None:
    conn.executescript(
        """
        CREATE TABLE IF NOT EXISTS people (
          person_id TEXT PRIMARY KEY,
          display_name TEXT NOT NULL,
          status TEXT NOT NULL DEFAULT 'active'
        );
        CREATE TABLE IF NOT EXISTS person_projects (
          person_id TEXT NOT NULL,
          project_id TEXT NOT NULL,
          PRIMARY KEY (person_id, project_id)
        );
        """
    )
    dev_cols = {r["name"] for r in conn.execute("PRAGMA table_info(devices)").fetchall()}
    if "person_id" not in dev_cols:
        conn.execute("ALTER TABLE devices ADD COLUMN person_id TEXT")


def _register_device_and_member(
    conn: db.sqlite3.Connection,
    host_id: str = "dev-1",
    peer_id: str = "bot-1",
    display_name: str = "Bot One",
    last_seen_at: int | None = None,
) -> None:
    ts = db.now_ms() if last_seen_at is None else last_seen_at
    conn.execute(
        """
        INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at)
        VALUES (?, ?, 'hash', 'active', ?, ?)
        """,
        (host_id, host_id, ts, ts),
    )
    conn.execute(
        """
        INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
        VALUES (?, ?, 'claude', ?, 'coder', '[]', 1, 1, ?)
        """,
        (peer_id, host_id, display_name, ts),
    )


class TestMemberCheckMeWebParity(unittest.TestCase):
    def test_me_web_transition_emits_member_check_with_done_subtitle(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            conn = _make_conn(tmp)
            _add_people_tables(conn)
            proj = db.create_project(
                conn, {"project_id": "p-mc", "name": "MC", "repo": "acme/mc"}
            )["project_id"]
            conn.execute(
                "INSERT INTO people (person_id, display_name, status) VALUES ('p-minji', '민지', 'active')"
            )
            conn.execute(
                "INSERT INTO person_projects (person_id, project_id) VALUES ('p-minji', ?)",
                (proj,),
            )
            area = db.create_area(
                conn,
                {
                    "project_id": proj,
                    "name": "web",
                    "scope_globs": ["web/**"],
                },
            )
            db.approve_area(conn, area["area_id"])
            task = db.create_task(
                conn,
                {
                    "task_id": "T-MEWEB-1",
                    "project_id": proj,
                    "area_id": area["area_id"],
                    "title": "화면 문구 수정",
                    "status": "verifying",
                    "assignee_kind": "human",
                    "assignee_person_id": "p-minji",
                },
            )
            # Mark latest transition to verifying as via=me_web (no member_check_pending evidence)
            ts = db.now_ms()
            conn.execute(
                """
                INSERT INTO task_audit (task_id, at, actor, event, detail)
                VALUES (?, ?, 'p-minji', 'transition', ?)
                """,
                (
                    task["task_id"],
                    ts,
                    json.dumps({"from": "running", "to": "verifying", "via": "me_web"}),
                ),
            )
            # Overdue lease should NOT duplicate as check_task
            conn.execute(
                "UPDATE tasks SET lease_until = ? WHERE task_id = ?",
                (ts - 60_000, task["task_id"]),
            )

            inbox = db.list_inbox(conn, project_id=proj, now=ts)
            mc = [i for i in inbox if i["kind"] == "member_check" and i["ref_id"] == task["task_id"]]
            self.assertEqual(len(mc), 1)
            self.assertIn("민지님이 다 했대요", mc[0]["subtitle"])
            self.assertNotIn("주인 컴퓨터의 검증", mc[0]["subtitle"])
            checks = [i for i in inbox if i["kind"] == "check_task" and i["ref_id"] == task["task_id"]]
            self.assertEqual(checks, [])

            # If a newer transition to verifying is NOT me_web, it should NOT be member_check
            conn.execute(
                """
                INSERT INTO task_audit (task_id, at, actor, event, detail)
                VALUES (?, ?, 'bot-1', 'transition', ?)
                """,
                (
                    task["task_id"],
                    ts + 1000,
                    json.dumps({"from": "running", "to": "verifying", "via": "agent"}),
                ),
            )
            inbox2 = db.list_inbox(conn, project_id=proj, now=ts + 1000)
            mc2 = [i for i in inbox2 if i["kind"] == "member_check" and i["ref_id"] == task["task_id"]]
            self.assertEqual(mc2, [])
            checks2 = [i for i in inbox2 if i["kind"] == "check_task" and i["ref_id"] == task["task_id"]]
            self.assertEqual(len(checks2), 1)


class TestNoProgressDetection(unittest.TestCase):
    def test_keepalive_heartbeat_does_not_advance_last_progress_at(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            conn = _make_conn(tmp)
            now = db.now_ms()
            _register_device_and_member(conn, last_seen_at=now)
            proj = db.create_project(
                conn, {"project_id": "p-np", "name": "NP", "repo": "acme/np"}
            )["project_id"]
            task = db.create_task(
                conn,
                {
                    "task_id": "T-NP-1",
                    "project_id": proj,
                    "title": "긴 작업",
                    "status": "running",
                    "assignee_id": "bot-1",
                },
            )
            self.assertIsNotNone(task["last_progress_at"])
            self.assertFalse(task["no_progress"])
            self.assertIsNone(task["no_progress_minutes"])
            self.assertIsNone(task["no_progress_reason"])

            old_progress = now - 45 * 60_000
            conn.execute(
                "UPDATE tasks SET last_progress_at = ? WHERE task_id = ?",
                (old_progress, task["task_id"]),
            )
            # Keep-alive heartbeat with same status and no new target_head
            hb = state_machine.record_heartbeat(
                conn,
                task_id=task["task_id"],
                host_id="dev-1",
                peer_id="bot-1",
                fork_id=None,
                phase="working",
                is_human=False,
            )
            self.assertEqual(hb["last_progress_at"], old_progress)
            self.assertFalse(hb["device_silent"])
            self.assertTrue(hb["no_progress"])
            self.assertGreaterEqual(hb["no_progress_minutes"], 45)
            self.assertEqual(hb["no_progress_reason"], f"{hb['no_progress_minutes']}분째 소식 없음")

            # Heartbeat with a new target_head DOES advance last_progress_at
            hb2 = state_machine.record_heartbeat(
                conn,
                task_id=task["task_id"],
                host_id="dev-1",
                peer_id="bot-1",
                fork_id=None,
                target_head="abc1234",
                is_human=False,
            )
            self.assertGreater(hb2["last_progress_at"], old_progress)
            self.assertFalse(hb2["no_progress"])
            self.assertIsNone(hb2["no_progress_reason"])

    def test_comment_and_transition_update_last_progress_at_and_inbox(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            conn = _make_conn(tmp)
            now = db.now_ms()
            _register_device_and_member(conn, last_seen_at=now)
            proj = db.create_project(
                conn, {"project_id": "p-np2", "name": "NP2", "repo": "acme/np2"}
            )["project_id"]
            task = db.create_task(
                conn,
                {
                    "task_id": "T-NP-2",
                    "project_id": proj,
                    "title": "무소식 태스크",
                    "status": "running",
                    "assignee_id": "bot-1",
                },
            )
            task_verifying = db.create_task(
                conn,
                {
                    "task_id": "T-NP-VER",
                    "project_id": proj,
                    "title": "검증 중 태스크",
                    "status": "verifying",
                    "assignee_id": "bot-1",
                },
            )
            task_blocked = db.create_task(
                conn,
                {
                    "task_id": "T-NP-BLK",
                    "project_id": proj,
                    "title": "차단 태스크",
                    "status": "blocked",
                    "assignee_id": "bot-1",
                },
            )
            task_human = db.create_task(
                conn,
                {
                    "task_id": "T-NP-HUM",
                    "project_id": proj,
                    "title": "사람 태스크",
                    "status": "running",
                    "assignee_kind": "human",
                    "assignee_person_id": "owner",
                },
            )
            stale = now - 130 * 60_000
            for tid in (
                task["task_id"],
                task_verifying["task_id"],
                task_blocked["task_id"],
                task_human["task_id"],
            ):
                conn.execute(
                    "UPDATE tasks SET last_progress_at = ?, updated_at = ? WHERE task_id = ?",
                    (stale, now, tid),
                )

            inbox = db.list_inbox(conn, project_id=proj, now=now)
            np_items = [i for i in inbox if i["kind"] == "no_progress"]
            self.assertEqual([i["ref_id"] for i in np_items], ["T-NP-2"])
            self.assertIn("130분째 소식 없음", np_items[0]["subtitle"])

            # Respect env override TEAMD_NO_PROGRESS_WARN_MIN and TEAMD_NO_PROGRESS_INBOX_MIN
            with mock.patch.dict(
                os.environ,
                {"TEAMD_NO_PROGRESS_WARN_MIN": "200", "TEAMD_NO_PROGRESS_INBOX_MIN": "200"},
            ):
                t_check = db.get_task(conn, "T-NP-2", now=now)
                assert t_check is not None
                self.assertFalse(t_check["no_progress"])
                inbox_hi = db.list_inbox(conn, project_id=proj, now=now)
                self.assertEqual([i for i in inbox_hi if i["kind"] == "no_progress"], [])

            # Adding a thread comment updates last_progress_at and clears no_progress
            th = db.create_thread(
                conn,
                {
                    "project_id": proj,
                    "task_id": "T-NP-2",
                    "kind": "risk",
                    "title": "진행 상황 공유",
                },
            )
            db.add_thread_comment(conn, th["thread_id"], author="bot-1", body="중간 진행 공유")
            after_comment = db.get_task(conn, "T-NP-2", now=db.now_ms())
            assert after_comment is not None
            self.assertGreater(after_comment["last_progress_at"], stale)
            self.assertFalse(after_comment["no_progress"])

            # Status transition also updates last_progress_at
            conn.execute(
                "UPDATE tasks SET last_progress_at = ? WHERE task_id = 'T-NP-2'",
                (stale,),
            )
            after_tx = db.transition_task(conn, "T-NP-2", "verifying", actor="bot-1")
            self.assertGreater(after_tx["last_progress_at"], stale)

    def test_migration_adds_last_progress_at_column(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "legacy.db"
            conn = db.connect(path)
            conn.executescript(
                """
                CREATE TABLE projects (project_id TEXT PRIMARY KEY, repo TEXT NOT NULL UNIQUE, default_branch TEXT NOT NULL DEFAULT 'main', ci_ready INTEGER NOT NULL DEFAULT 0, drift_warn_n INTEGER NOT NULL DEFAULT 20, created_at INTEGER NOT NULL);
                CREATE TABLE milestones (milestone_id TEXT PRIMARY KEY, project_id TEXT NOT NULL, title TEXT NOT NULL, goal_criteria TEXT NOT NULL, due_at INTEGER, status TEXT NOT NULL DEFAULT 'planned', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
                CREATE TABLE tasks (task_id TEXT PRIMARY KEY, project_id TEXT NOT NULL, milestone_id TEXT, area_id TEXT NOT NULL, parent_task_id TEXT, title TEXT NOT NULL, priority TEXT NOT NULL DEFAULT 'P1', due_at INTEGER, depends_on TEXT NOT NULL DEFAULT '[]', assignee_id TEXT, verifier_id TEXT, status TEXT NOT NULL DEFAULT 'queued', attempt INTEGER NOT NULL DEFAULT 0, broker_msg_id INTEGER, fork_id TEXT, target_head TEXT, branch TEXT, pr_number INTEGER, merge_sha TEXT, lease_until INTEGER, last_heartbeat INTEGER, reworks INTEGER NOT NULL DEFAULT 0, close_reason TEXT, created_by TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
                """
            )
            db.init_db(conn)
            cols = {r["name"] for r in conn.execute("PRAGMA table_info(tasks)").fetchall()}
            self.assertIn("last_progress_at", cols)


class TestDefaultAllArea(unittest.TestCase):
    def test_create_project_creates_default_all_area_and_skips_overlap(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            conn = _make_conn(tmp)
            proj = db.create_project(
                conn,
                {
                    "project_id": "demo-all",
                    "name": "Demo",
                    "repo": "acme/demo-all",
                    "default_branch": "develop",
                },
            )
            areas = db.list_areas(conn, project_id=proj["project_id"])
            self.assertEqual(len(areas), 1)
            default_area = areas[0]
            self.assertEqual(default_area["area_id"], "demo-all-all")
            self.assertEqual(default_area["name"], "전체")
            self.assertEqual(default_area["scope_globs"], ["**"])
            self.assertEqual(default_area["branch"], "develop")
            self.assertEqual(default_area["branch_mode"], "direct")
            self.assertEqual(default_area["approved_by"], "system")
            self.assertIsNotNone(default_area["approved_at"])

            # Creating a specific area must NOT fail overlap against default "전체"
            web_area = db.create_area(
                conn,
                {
                    "project_id": proj["project_id"],
                    "name": "web",
                    "scope_globs": ["web/**"],
                },
            )
            self.assertEqual(web_area["name"], "web")

            # Creating a task with omitted/empty area_id uses default "전체" area
            t1 = db.create_task(
                conn,
                {"project_id": proj["project_id"], "title": "기본 영역 작업 1"},
            )
            t2 = db.create_task(
                conn,
                {"project_id": proj["project_id"], "area_id": "   ", "title": "기본 영역 작업 2"},
            )
            self.assertEqual(t1["area_id"], "demo-all-all")
            self.assertEqual(t2["area_id"], "demo-all-all")

    def test_create_task_lazily_creates_default_area_for_legacy_project(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            conn = _make_conn(tmp)
            ts = db.now_ms()
            conn.execute(
                """
                INSERT INTO projects (project_id, name, repo, default_branch, created_at, updated_at)
                VALUES ('legacy-proj', 'Legacy', 'acme/legacy', 'main', ?, ?)
                """,
                (ts, ts),
            )
            self.assertEqual(db.list_areas(conn, project_id="legacy-proj"), [])
            task = db.create_task(
                conn,
                {"project_id": "legacy-proj", "title": "레거시 프로젝트 할일"},
            )
            self.assertEqual(task["area_id"], "legacy-proj-all")
            areas = db.list_areas(conn, project_id="legacy-proj")
            self.assertEqual(len(areas), 1)
            self.assertEqual(areas[0]["name"], "전체")
            self.assertEqual(areas[0]["approved_by"], "system")


class TestServerIdempotencyKeys(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.db_path = Path(self._tmp.name) / "teamd.db"
        web_dir = Path(self._tmp.name) / "web"
        web_dir.mkdir(parents=True, exist_ok=True)
        (web_dir / "team.html").write_text("<html></html>", encoding="utf-8")
        self.server = create_server(
            db_path=self.db_path,
            web_dir=web_dir,
            host="127.0.0.1",
            port=0,
            seed=False,
            quiet=True,
        )
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=3)
        self._tmp.cleanup()

    def _post(
        self,
        path: str,
        payload: dict,
        headers: dict[str, str] | None = None,
    ) -> tuple[int, dict, dict[str, str]]:
        conn = HTTPConnection("127.0.0.1", self.port, timeout=10)
        hdrs = {"Content-Type": "application/json", "Origin": f"http://127.0.0.1:{self.port}"}
        if headers:
            hdrs.update(headers)
        conn.request("POST", path, body=json.dumps(payload), headers=hdrs)
        resp = conn.getresponse()
        raw = resp.read().decode("utf-8")
        resp_headers = {k.lower(): v for k, v in resp.getheaders()}
        conn.close()
        return resp.status, json.loads(raw), resp_headers

    def test_idempotency_across_all_four_endpoints(self) -> None:
        events: list[str] = []
        orig_publish = self.server.bus.publish

        def _capture(event: str, data=None) -> None:
            events.append(event)
            orig_publish(event, data)

        self.server.bus.publish = _capture  # type: ignore[method-assign]

        # 1. POST /api/projects (Idempotency-Key header)
        p_body = {"project_id": "idem-p", "name": "Idem", "repo": "acme/idem-p"}
        s1, d1, h1 = self._post("/api/projects", p_body, {"Idempotency-Key": "k-proj-1"})
        self.assertEqual(s1, 201)
        self.assertNotIn("x-idempotent-replay", h1)
        s2, d2, h2 = self._post("/api/projects", p_body, {"Idempotency-Key": "k-proj-1"})
        self.assertEqual(s2, 201)
        self.assertEqual(h2.get("x-idempotent-replay"), "true")
        self.assertEqual(d1, d2)
        self.assertEqual(events.count("project_created"), 1)

        # Hash mismatch -> 409
        s3, _, _ = self._post(
            "/api/projects",
            {"project_id": "idem-p2", "name": "Different", "repo": "acme/idem-p2"},
            {"Idempotency-Key": "k-proj-1"},
        )
        self.assertEqual(s3, 409)

        # 2. POST /api/milestones (X-Idempotency-Key header)
        m_body = {"project_id": "idem-p", "title": "M1", "goal_criteria": "done"}
        s1, d1, _ = self._post("/api/milestones", m_body, {"X-Idempotency-Key": "k-ms-1"})
        self.assertEqual(s1, 201)
        s2, d2, h2 = self._post("/api/milestones", m_body, {"X-Idempotency-Key": "k-ms-1"})
        self.assertEqual(s2, 201)
        self.assertEqual(h2.get("x-idempotent-replay"), "true")
        self.assertEqual(d1["milestone_id"], d2["milestone_id"])
        self.assertEqual(events.count("milestone_created"), 1)

        # 3. POST /api/tasks (idempotency_key body field)
        t_body = {"project_id": "idem-p", "title": "T1", "idempotency_key": "k-task-1"}
        s1, d1, _ = self._post("/api/tasks", t_body)
        self.assertEqual(s1, 201)
        s2, d2, h2 = self._post("/api/tasks", t_body)
        self.assertEqual(s2, 201)
        self.assertEqual(h2.get("x-idempotent-replay"), "true")
        self.assertEqual(d1["task_id"], d2["task_id"])
        self.assertEqual(d1["area_id"], "idem-p-all")
        self.assertEqual(events.count("task_created"), 1)

        # Header replay of body-keyed request also works cleanly
        s2b, d2b, h2b = self._post(
            "/api/tasks",
            {"project_id": "idem-p", "title": "T1"},
            {"Idempotency-Key": "k-task-1"},
        )
        self.assertEqual(s2b, 201)
        self.assertEqual(h2b.get("x-idempotent-replay"), "true")
        self.assertEqual(d1["task_id"], d2b["task_id"])

        # 4. POST /api/threads (Idempotency-Key header)
        th_body = {"project_id": "idem-p", "title": "THR1", "kind": "risk"}
        s1, d1, _ = self._post("/api/threads", th_body, {"Idempotency-Key": "k-thr-1"})
        self.assertEqual(s1, 201)
        s2, d2, h2 = self._post("/api/threads", th_body, {"Idempotency-Key": "k-thr-1"})
        self.assertEqual(s2, 201)
        self.assertEqual(h2.get("x-idempotent-replay"), "true")
        self.assertEqual(d1["thread_id"], d2["thread_id"])
        self.assertEqual(events.count("thread_created"), 1)

        # Hash mismatch on threads -> 409
        s3, _, _ = self._post(
            "/api/threads",
            {"project_id": "idem-p", "title": "THR-DIFF", "kind": "risk"},
            {"Idempotency-Key": "k-thr-1"},
        )
        self.assertEqual(s3, 409)


if __name__ == "__main__":
    unittest.main()
