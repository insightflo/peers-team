"""Unit tests for v0.2.3 Python companion parity (#142, #159, #161)."""

from __future__ import annotations

import http.client
import json
import sqlite3
import tempfile
import threading
import unittest
from pathlib import Path

from teamd import db, inflight, state_machine
from teamd.server import create_server

MIN_MS = 60 * 1000
HOUR_MS = 60 * MIN_MS


def _setup_base() -> sqlite3.Connection:
    conn = db.connect(":memory:")
    db.init_db(conn)
    now = 1_767_000_000_000
    conn.execute(
        "INSERT INTO projects (project_id, name, repo, created_at) VALUES (?, ?, ?, ?)",
        ("proj-comp", "Companion", "acme/companion", now),
    )
    conn.execute(
        """
        INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at)
        VALUES ('mac', 'Mac', 'tok-mac', 'active', ?, ?)
        """,
        (now, now),
    )
    conn.execute(
        """
        INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
        VALUES ('mac-coder', 'mac', 'a1', 'Mac Coder', 'coder', '[]', 2, 1, ?)
        """,
        (now,),
    )
    conn.execute(
        """
        INSERT INTO areas (
            area_id, project_id, name, scope_globs, branch, base_commit,
            ci_status, mergeable_state, area_violation,
            approved_by, approved_at, created_at
        )
        VALUES ('core', 'proj-comp', 'core', '["teamd/**"]', 'area/core', 'abc', 'passing', 'clean', 0, 'human', ?, ?)
        """,
        (now, now),
    )
    return conn


class TruthfulInflightParityTests(unittest.TestCase):
    def _find_item(self, board: dict, task_id: str) -> dict:
        for sec in board["sections"]:
            for it in sec["items"]:
                if it["id"] == task_id:
                    return it
        raise AssertionError(f"Task {task_id} not found")

    def test_blocked_without_failure_evidence_vs_failed_and_verifier_fields(self) -> None:
        conn = _setup_base()
        try:
            now = 1_767_000_000_000
            # Blocked task without PR and without CI/rework/fail evidence -> blocked
            conn.execute(
                """
                INSERT INTO tasks (
                    task_id, project_id, area_id, title, status, reworks,
                    created_by, created_at, updated_at
                ) VALUES ('T-BLK-PURE', 'proj-comp', 'core', 'Pure blocked', 'blocked', 0, 'human', ?, ?)
                """,
                (now - 30 * MIN_MS, now - 10 * MIN_MS),
            )
            # Blocked task with rework evidence -> failed
            conn.execute(
                """
                INSERT INTO tasks (
                    task_id, project_id, area_id, title, status, reworks,
                    created_by, created_at, updated_at
                ) VALUES ('T-BLK-FAIL', 'proj-comp', 'core', 'Rework blocked', 'blocked', 1, 'human', ?, ?)
                """,
                (now - 30 * MIN_MS, now - 10 * MIN_MS),
            )
            # Task with invalid evidence must expose null verifier fields; valid evidence populates them
            conn.execute(
                """
                INSERT INTO tasks (
                    task_id, project_id, area_id, title, status, pr_number,
                    created_by, created_at, updated_at
                ) VALUES ('T-EV', 'proj-comp', 'core', 'Evidence task', 'verified', 101, 'human', ?, ?)
                """,
                (now - 20 * MIN_MS, now - 5 * MIN_MS),
            )
            conn.execute(
                """
                INSERT INTO evidence (
                    evidence_id, idempotency_key, task_id, fork_id, fork_status,
                    target_head, decision, producer_model, merge_danger_door,
                    merge_danger_rad, reporter_host_id, reporter_peer_id,
                    verdict_sha256, payload_path, valid, reject_reason,
                    reported_at, received_at
                ) VALUES ('EV-BAD', 'k-bad', 'T-EV', 'f1', 'pass', 'aaa', 'pass', 'bad-model', 'two-way', 'low', 'mac', 'bad-verifier', '00', '/tmp/b', 0, 'err', ?, ?)
                """,
                (now - 1 * MIN_MS, now - 1 * MIN_MS),
            )
            reported_at = now - 3 * MIN_MS
            conn.execute(
                """
                INSERT INTO evidence (
                    evidence_id, idempotency_key, task_id, fork_id, fork_status,
                    target_head, decision, producer_model, merge_danger_door,
                    merge_danger_rad, reporter_host_id, reporter_peer_id,
                    verdict_sha256, payload_path, valid, reject_reason,
                    reported_at, received_at
                ) VALUES ('EV-OK', 'k-ok', 'T-EV', 'f2', 'pass', 'bbb', 'pass', 'claude-sonnet', 'two-way', 'low', 'mac', 'win-verifier', '11', '/tmp/o', 1, NULL, ?, ?)
                """,
                (reported_at, reported_at),
            )

            board = inflight.build_inflight_board(conn, project_id="proj-comp", now=now)
            self.assertIsNone(board["summary"]["next_live"])
            self.assertEqual(board["summary"]["need_you_breakdown"]["blocked"], 2)
            self.assertEqual(board["summary"]["need_you_breakdown"]["failing"], 0)
            self.assertIn("blocked", board["summary"]["time_breakdown_pct"])
            self.assertEqual(sum(board["summary"]["time_breakdown_pct"].values()), 100)

            pure = self._find_item(board, "T-BLK-PURE")
            self.assertEqual(pure["status"], "blocked")
            self.assertEqual(pure["need_you_reason"], "작업 차단됨 — 담당자 미배정")
            self.assertIsNone(pure["forecast_live_in_min"])
            self.assertTrue(any(s["kind"] == "blocked" and s["status"] == "blocked" for s in pure["rail"]))
            p2p_pure = {s["step"]: s["state"] for s in pure["path_to_production"]}
            self.assertEqual(p2p_pure["agent_exec"], "blocked")
            self.assertEqual(p2p_pure["verifier_pass"], "pending")

            reworked = self._find_item(board, "T-BLK-FAIL")
            self.assertTrue(any(s["kind"] == "failed" and s["status"] == "failed" for s in reworked["rail"]))
            p2p_fail = {s["step"]: s["state"] for s in reworked["path_to_production"]}
            self.assertEqual(p2p_fail["agent_exec"], "failed")

            ev_item = self._find_item(board, "T-EV")
            self.assertEqual(ev_item["status"], "verified")
            self.assertEqual(ev_item["verifier_id"], "win-verifier")
            self.assertEqual(ev_item["verifier_model"], "claude-sonnet")
            self.assertEqual(ev_item["verified_at"], reported_at)
        finally:
            conn.close()


class TaskVersionCasParityTests(unittest.TestCase):
    def test_version_increments_except_heartbeat_and_cas_conflicts(self) -> None:
        conn = _setup_base()
        try:
            created = db.create_task(
                conn,
                {
                    "project_id": "proj-comp",
                    "area_id": "core",
                    "title": "CAS task",
                },
            )
            tid = created["task_id"]
            self.assertEqual(created["version"], 1)

            # update_task bumps version from 1 -> 2
            v2 = db.update_task(
                conn, tid, {"expected_version": 1, "title": "CAS v2"}, "human"
            )
            self.assertEqual(v2["version"], 2)

            # Unchanged payload with matching expected_version keeps version unchanged
            same = db.update_task(
                conn, tid, {"expected_version": 2, "title": "CAS v2"}, "human"
            )
            self.assertEqual(same["version"], 2)

            # Assign task bumps version 2 -> 3
            v3 = state_machine.assign_task(
                conn, tid, assignee_id="mac-coder", actor="human", now=1_767_000_000_000
            )
            self.assertEqual(v3["version"], 3)

            # Heartbeat MUST NOT bump version
            hb = state_machine.record_heartbeat(
                conn,
                tid,
                host_id="mac",
                peer_id="mac-coder",
                fork_id="fk-1",
                now=1_767_000_010_000,
            )
            self.assertEqual(hb["version"], 3)

            # Stale expected_version raises ConflictError and preserves assignee
            with self.assertRaises(db.ConflictError):
                db.update_task(
                    conn,
                    tid,
                    {"expected_version": 2, "assignee_id": None},
                    "other",
                )
            with self.assertRaises(db.ConflictError):
                db.transition_task(
                    conn, tid, "blocked", actor="other", expected_version=2
                )
            after_err = db.get_task(conn, tid)
            assert after_err is not None
            self.assertEqual(after_err["version"], 3)
            self.assertEqual(after_err["assignee_id"], "mac-coder")

            # Invalid expected_version raises ValueError
            for bad in (0, -1, "abc", True):
                with self.assertRaises(ValueError, msg=f"bad={bad!r}"):
                    db.update_task(conn, tid, {"expected_version": bad}, "human")

            # transition_task with matching expected_version bumps 3 -> 4
            v4 = db.transition_task(
                conn, tid, "verifying", actor="mac-coder", expected_version=3
            )
            self.assertEqual(v4["version"], 4)

            # sweep_expired_leases bumps version on expiry
            exp_task = db.create_task(
                conn,
                {
                    "project_id": "proj-comp",
                    "area_id": "core",
                    "title": "Expiring task",
                    "status": "running",
                    "lease_until": 100,
                },
            )
            self.assertEqual(exp_task["version"], 1)
            swept = state_machine.sweep_expired_leases(conn, now=200)
            self.assertEqual(len(swept), 1)
            reloaded = db.get_task(conn, exp_task["task_id"])
            assert reloaded is not None
            self.assertEqual(reloaded["version"], 2)
        finally:
            conn.close()

    def test_http_cas_returns_409(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            server = create_server(
                db_path=Path(tmpdir) / "cas.db",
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
                    conn.request(
                        "PATCH",
                        "/api/tasks/T-07",
                        body=json.dumps({"expected_version": 99, "title": "Stale"}),
                        headers={"Content-Type": "application/json"},
                    )
                    resp = conn.getresponse()
                    resp.read()
                    self.assertEqual(resp.status, 409)
                finally:
                    conn.close()
            finally:
                server.shutdown()
                server.server_close()
                thread.join(timeout=3)

    def test_legacy_migration_adds_version_column(self) -> None:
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
                CREATE TABLE areas (
                    area_id TEXT PRIMARY KEY,
                    project_id TEXT NOT NULL,
                    name TEXT NOT NULL,
                    scope_globs TEXT NOT NULL,
                    branch TEXT NOT NULL,
                    branch_mode TEXT NOT NULL DEFAULT 'two_tier',
                    created_at INTEGER NOT NULL,
                    UNIQUE(project_id, name)
                );
                CREATE TABLE tasks (
                    task_id TEXT PRIMARY KEY,
                    project_id TEXT NOT NULL,
                    milestone_id TEXT,
                    area_id TEXT NOT NULL,
                    title TEXT NOT NULL,
                    priority TEXT NOT NULL DEFAULT 'P1',
                    depends_on TEXT NOT NULL DEFAULT '[]',
                    assignee_id TEXT,
                    status TEXT NOT NULL DEFAULT 'queued',
                    attempt INTEGER NOT NULL DEFAULT 0,
                    reworks INTEGER NOT NULL DEFAULT 0,
                    created_by TEXT NOT NULL,
                    created_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL
                );
                INSERT INTO projects (project_id, repo, created_at) VALUES ('p1', 'a/p1', 1);
                INSERT INTO areas (area_id, project_id, name, scope_globs, branch, created_at) VALUES ('a1', 'p1', 'core', '[]', 'area/core', 1);
                INSERT INTO tasks (task_id, project_id, area_id, title, created_by, created_at, updated_at) VALUES ('T-OLD', 'p1', 'a1', 'Old', 'human', 1, 1);
                """
            )
            db.init_db(conn)
            db.init_db(conn)  # idempotent
            t = db.get_task(conn, "T-OLD")
            assert t is not None
            self.assertEqual(t["version"], 1)
        finally:
            conn.close()


class UnifiedInboxAndBlockReasonParityTests(unittest.TestCase):
    def test_folds_only_auto_blocker_thread_and_keeps_decision_separate(self) -> None:
        conn = _setup_base()
        try:
            # 1. Blocked task + hub auto-created blocker thread + decision thread -> 2 items
            t_blk = db.create_task(
                conn,
                {
                    "project_id": "proj-comp",
                    "area_id": "core",
                    "title": "Blocked task",
                    "status": "running",
                },
            )
            blk_id = t_blk["task_id"]
            blocked = db.transition_task(
                conn, blk_id, "blocked", actor="mac-coder", close_reason="API 키 대기"
            )
            auto_thr_id = blocked["auto_thread_id"]
            self.assertEqual(blocked["block_reason"], "API 키 대기")

            db.create_thread(
                conn,
                {
                    "project_id": "proj-comp",
                    "area_id": "core",
                    "task_id": blk_id,
                    "kind": "decision",
                    "severity": "warn",
                    "status": "needs_human",
                    "created_by": "human",
                    "title": "Decision while blocked",
                },
            )
            inbox_blk = db.list_inbox(conn, project_id="proj-comp")
            self.assertEqual(len(inbox_blk), 2)
            blk_item = next(i for i in inbox_blk if i["kind"] == "blocked_task")
            self.assertEqual(blk_item["ref_id"], blk_id)
            self.assertEqual(blk_item["thread_id"], auto_thr_id)
            self.assertEqual(blk_item["linked_thread_ids"], [auto_thr_id])
            self.assertEqual(blk_item["block_reason"], "API 키 대기")
            self.assertIn("API 키 대기", blk_item["subtitle"])

            # 2. Verifying (overdue) + decision -> 2 items
            conn.execute("DELETE FROM thread_comments")
            conn.execute("DELETE FROM threads")
            conn.execute("DELETE FROM tasks")
            t_ver = db.create_task(
                conn,
                {
                    "project_id": "proj-comp",
                    "area_id": "core",
                    "title": "Verifying task",
                    "status": "verifying",
                    "lease_until": 1,
                },
            )
            db.create_thread(
                conn,
                {
                    "project_id": "proj-comp",
                    "area_id": "core",
                    "task_id": t_ver["task_id"],
                    "kind": "decision",
                    "severity": "warn",
                    "status": "needs_human",
                    "created_by": "human",
                    "title": "Decision while verifying",
                },
            )
            inbox_ver = db.list_inbox(conn, project_id="proj-comp")
            self.assertEqual(len(inbox_ver), 2)
            self.assertEqual({i["kind"] for i in inbox_ver}, {"check_task", "thread"})

            # 3. Unblocked task + decision -> 1 item
            conn.execute("DELETE FROM thread_comments")
            conn.execute("DELETE FROM threads")
            conn.execute("DELETE FROM tasks")
            t_run = db.create_task(
                conn,
                {
                    "project_id": "proj-comp",
                    "area_id": "core",
                    "title": "Running task",
                    "status": "running",
                },
            )
            db.create_thread(
                conn,
                {
                    "project_id": "proj-comp",
                    "area_id": "core",
                    "task_id": t_run["task_id"],
                    "kind": "decision",
                    "severity": "warn",
                    "status": "needs_human",
                    "created_by": "human",
                    "title": "Decision on unblocked task",
                },
            )
            inbox_run = db.list_inbox(conn, project_id="proj-comp")
            self.assertEqual(len(inbox_run), 1)
            self.assertEqual(inbox_run[0]["kind"], "thread")
        finally:
            conn.close()

    def test_block_reason_ignores_pre_block_and_auto_thread_and_cancel_notifies(self) -> None:
        conn = _setup_base()
        try:
            parent = db.create_task(
                conn,
                {
                    "project_id": "proj-comp",
                    "area_id": "core",
                    "title": "Parent task",
                    "status": "running",
                },
            )
            pid = parent["task_id"]
            child = db.create_task(
                conn,
                {
                    "project_id": "proj-comp",
                    "area_id": "core",
                    "title": "Waiting child",
                    "depends_on": [pid],
                },
            )
            cid = child["task_id"]

            # Pre-block manual blocker thread (must NOT leak into later block without reason)
            conn.execute(
                """
                INSERT INTO threads (
                    thread_id, project_id, area_id, task_id, kind, severity,
                    status, title, created_by, created_at, updated_at
                ) VALUES ('THR-PRE', 'proj-comp', 'core', ?, 'blocker', 'warn', 'needs_human', 'Old pre-block reason', 'human', 1, 1)
                """,
                (pid,),
            )

            # Block without reason -> block_reason MUST be None (ignores pre-block manual thread)
            blocked = db.transition_task(conn, pid, "blocked", actor="mac-coder")
            self.assertIsNone(blocked["block_reason"])
            self.assertNotIn("auto_thread_id", blocked)

            # Cancel while blocked with manual thread -> manual stays open, child gets 1 dependency_cancelled audit
            db.transition_task(
                conn, pid, "cancelled", actor="human", close_reason="중복 작업"
            )
            man_row = conn.execute(
                "SELECT status FROM threads WHERE thread_id = 'THR-PRE'"
            ).fetchone()
            self.assertEqual(man_row["status"], "needs_human")

            notifs = [
                a
                for a in db.list_task_audit(conn, cid)
                if a["event"] == "dependency_cancelled"
            ]
            self.assertEqual(len(notifs), 1)
            self.assertEqual(notifs[0]["detail"]["cancelled_task_id"], pid)

            # Separate task with auto-created teamd blocker thread -> teamd thread ignored for block_reason,
            # and cancel-while-blocked closes it AND notifies waiting downstream task (1 record).
            p2 = db.create_task(
                conn,
                {
                    "project_id": "proj-comp",
                    "area_id": "core",
                    "title": "Auto blocker parent",
                    "status": "running",
                },
            )
            p2id = p2["task_id"]
            c2 = db.create_task(
                conn,
                {
                    "project_id": "proj-comp",
                    "area_id": "core",
                    "title": "Auto blocker child",
                    "depends_on": [p2id],
                },
            )
            c2id = c2["task_id"]
            b2 = db.transition_task(conn, p2id, "blocked", actor="mac-coder")
            self.assertIsNone(b2["block_reason"])
            auto_thr_id = b2["auto_thread_id"]
            assert auto_thr_id is not None

            db.transition_task(
                conn, p2id, "cancelled", actor="human", close_reason="불필요"
            )
            auto_row = conn.execute(
                "SELECT status FROM threads WHERE thread_id = ?", (auto_thr_id,)
            ).fetchone()
            self.assertEqual(auto_row["status"], "resolved")
            notifs2 = [
                a
                for a in db.list_task_audit(conn, c2id)
                if a["event"] == "dependency_cancelled"
            ]
            self.assertEqual(len(notifs2), 1)
            self.assertEqual(notifs2[0]["detail"]["cancelled_task_id"], p2id)
        finally:
            conn.close()


if __name__ == "__main__":
    unittest.main()
