"""Tests for live device presence derivation, KPI counts, and silent-device task flags."""

from __future__ import annotations

import sqlite3
import unittest
from unittest import mock

from teamd import db, inflight, state_machine

MIN_MS = 60 * 1000
BASE_NOW_MS = 1_767_000_000_000


def _setup_db() -> tuple[sqlite3.Connection, str, str, str]:
    conn = db.connect(":memory:")
    db.init_db(conn)
    project_id = "proj-presence"
    area_id = "area-py"
    milestone_id = "M1"
    conn.execute(
        "INSERT INTO projects (project_id, name, repo, created_at) VALUES (?, ?, ?, ?)",
        (project_id, "Presence Test", "owner/repo", BASE_NOW_MS),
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
            "Milestone 1",
            "Verify device presence",
            BASE_NOW_MS + 7 * 24 * 60 * MIN_MS,
            "active",
            1,
            BASE_NOW_MS,
            BASE_NOW_MS,
        ),
    )
    return conn, project_id, area_id, milestone_id


def _insert_device(
    conn: sqlite3.Connection,
    host_id: str,
    *,
    status: str = "active",
    last_seen_at: int | None = None,
    created_offset: int = 0,
) -> None:
    conn.execute(
        """
        INSERT INTO devices (
            host_id, display_name, tailscale_ip, token_hash, status,
            last_seen_at, created_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?)
        """,
        (
            host_id,
            f"Host {host_id}",
            None,
            f"hash-{host_id}",
            status,
            last_seen_at,
            BASE_NOW_MS + created_offset,
        ),
    )


def _insert_member(conn: sqlite3.Connection, peer_id: str, host_id: str) -> None:
    conn.execute(
        """
        INSERT INTO members (
            peer_id, host_id, agent_id, display_name, role, skills,
            capacity, active, created_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        """,
        (
            peer_id,
            host_id,
            f"agent-{peer_id}",
            f"Member {peer_id}",
            "coder",
            "[]",
            2,
            1,
            BASE_NOW_MS,
        ),
    )


def _insert_task(
    conn: sqlite3.Connection,
    task_id: str,
    project_id: str,
    area_id: str,
    milestone_id: str,
    *,
    status: str,
    assignee_id: str | None = None,
    lease_until: int | None = None,
) -> None:
    conn.execute(
        """
        INSERT INTO tasks (
            task_id, project_id, milestone_id, area_id, title, status,
            assignee_id, lease_until, created_by, created_at, updated_at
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
            assignee_id,
            lease_until,
            "human",
            BASE_NOW_MS,
            BASE_NOW_MS,
        ),
    )


class TestDevicePresence(unittest.TestCase):
    def test_constants_and_boundaries(self) -> None:
        self.assertEqual(db.PRESENCE_ONLINE_MS, 2 * 60 * 1000)
        self.assertEqual(db.PRESENCE_SLOW_MS, 10 * 60 * 1000)

        never = db.compute_device_presence(None, now=BASE_NOW_MS)
        self.assertEqual(
            never, {"presence": "never", "age_ms": None, "silent_minutes": None}
        )

        empty = db.compute_device_presence("  ", now=BASE_NOW_MS)
        self.assertEqual(empty["presence"], "never")

        skew = db.compute_device_presence(BASE_NOW_MS + 5_000, now=BASE_NOW_MS)
        self.assertEqual(
            skew, {"presence": "online", "age_ms": 0, "silent_minutes": 0}
        )

        at_online = db.compute_device_presence(
            BASE_NOW_MS - db.PRESENCE_ONLINE_MS, now=BASE_NOW_MS
        )
        self.assertEqual(
            at_online,
            {
                "presence": "online",
                "age_ms": db.PRESENCE_ONLINE_MS,
                "silent_minutes": 2,
            },
        )

        past_online = db.compute_device_presence(
            BASE_NOW_MS - db.PRESENCE_ONLINE_MS - 1, now=BASE_NOW_MS
        )
        self.assertEqual(past_online["presence"], "slow")

        at_slow = db.compute_device_presence(
            BASE_NOW_MS - db.PRESENCE_SLOW_MS, now=BASE_NOW_MS
        )
        self.assertEqual(
            at_slow,
            {
                "presence": "slow",
                "age_ms": db.PRESENCE_SLOW_MS,
                "silent_minutes": 10,
            },
        )

        past_slow = db.compute_device_presence(
            BASE_NOW_MS - db.PRESENCE_SLOW_MS - 1, now=BASE_NOW_MS
        )
        self.assertEqual(past_slow["presence"], "silent")
        self.assertEqual(past_slow["silent_minutes"], 10)

    def test_repro_five_devices_one_silent_50m_and_fresh_heartbeat_recovery(
        self,
    ) -> None:
        conn, pid, aid, mid = _setup_db()
        try:
            for i in range(1, 5):
                _insert_device(
                    conn,
                    f"d{i}",
                    last_seen_at=BASE_NOW_MS - 30_000,
                    created_offset=i,
                )
            _insert_device(
                conn,
                "d5",
                last_seen_at=BASE_NOW_MS - 50 * MIN_MS,
                created_offset=5,
            )
            _insert_member(conn, "m5", "d5")
            _insert_task(
                conn,
                "T-SILENT",
                pid,
                aid,
                mid,
                status="running",
                assignee_id="m5",
                lease_until=BASE_NOW_MS + 10 * MIN_MS,
            )
            # Non-active tasks on the same silent device should not be flagged.
            _insert_task(
                conn, "T-QUEUED", pid, aid, mid, status="queued", assignee_id="m5"
            )
            _insert_task(
                conn, "T-DONE", pid, aid, mid, status="done", assignee_id="m5"
            )

            with mock.patch("teamd.db.now_ms", return_value=BASE_NOW_MS):
                devices = {d["host_id"]: d for d in db.list_devices(conn)}
                self.assertEqual(len(devices), 5)
                for i in range(1, 5):
                    self.assertEqual(devices[f"d{i}"]["presence"], "online")
                self.assertEqual(devices["d5"]["presence"], "silent")
                self.assertEqual(devices["d5"]["silent_minutes"], 50)
                self.assertEqual(devices["d5"]["age_ms"], 50 * MIN_MS)

                ov = db.get_overview(conn, project_id=pid)
                self.assertEqual(ov["kpi"]["online_devices"], 4)
                self.assertEqual(ov["kpi"]["slow_devices"], 0)
                self.assertEqual(ov["kpi"]["silent_devices"], 1)
                self.assertEqual(ov["kpi"]["never_devices"], 0)
                self.assertEqual(ov["kpi"]["total_devices"], 5)
                self.assertEqual(ov["kpi"]["active_tasks"], 0)

                tasks = {t["task_id"]: t for t in db.list_tasks(conn, project_id=pid)}
                self.assertTrue(tasks["T-SILENT"]["device_silent"])
                self.assertEqual(tasks["T-SILENT"]["device_silent_minutes"], 50)
                self.assertFalse(tasks["T-QUEUED"]["device_silent"])
                self.assertIsNone(tasks["T-QUEUED"]["device_silent_minutes"])
                self.assertFalse(tasks["T-DONE"]["device_silent"])
                self.assertIsNone(tasks["T-DONE"]["device_silent_minutes"])

                single = db.get_task(conn, "T-SILENT")
                assert single is not None
                self.assertTrue(single["device_silent"])
                self.assertEqual(single["device_silent_minutes"], 50)

                proj = db.get_project(conn, pid)
                assert proj is not None
                self.assertEqual(proj["summary"]["task_running"], 0)

                ms = db.list_milestones(conn, project_id=pid)[0]
                self.assertEqual(ms["running_count"], 0)

                board = inflight.build_inflight_board(
                    conn, project_id=pid, now=BASE_NOW_MS
                )
                items = [
                    it for sec in board["sections"] for it in sec["items"]
                ]
                silent_item = next(it for it in items if it["id"] == "T-SILENT")
                self.assertTrue(silent_item["device_silent"])
                self.assertEqual(silent_item["device_silent_minutes"], 50)
                self.assertFalse(silent_item["assignee"]["active_now"])

                # Lease reassignment rules remain untouched: active lease stays running.
                swept = state_machine.sweep_expired_leases(conn, now=BASE_NOW_MS)
                self.assertEqual(swept, [])
                row = conn.execute(
                    "SELECT status FROM tasks WHERE task_id = 'T-SILENT'"
                ).fetchone()
                self.assertEqual(row["status"], "running")

            # Fresh heartbeat on d5 restores 5/5 online and clears task flag.
            conn.execute(
                "UPDATE devices SET last_seen_at = ? WHERE host_id = 'd5'",
                (BASE_NOW_MS - 30_000,),
            )
            with mock.patch("teamd.db.now_ms", return_value=BASE_NOW_MS):
                ov_after = db.get_overview(conn, project_id=pid)
                self.assertEqual(ov_after["kpi"]["online_devices"], 5)
                self.assertEqual(ov_after["kpi"]["silent_devices"], 0)
                self.assertEqual(ov_after["kpi"]["total_devices"], 5)
                self.assertEqual(ov_after["kpi"]["active_tasks"], 1)

                task_after = db.get_task(conn, "T-SILENT")
                assert task_after is not None
                self.assertFalse(task_after["device_silent"])
                self.assertIsNone(task_after["device_silent_minutes"])

                board_after = inflight.build_inflight_board(
                    conn, project_id=pid, now=BASE_NOW_MS
                )
                items_after = [
                    it for sec in board_after["sections"] for it in sec["items"]
                ]
                item_after = next(
                    it for it in items_after if it["id"] == "T-SILENT"
                )
                self.assertFalse(item_after["device_silent"])
                self.assertIsNone(item_after["device_silent_minutes"])
                self.assertTrue(item_after["assignee"]["active_now"])
        finally:
            conn.close()

    def test_slow_never_and_revoked_devices(self) -> None:
        conn, pid, aid, mid = _setup_db()
        try:
            _insert_device(
                conn, "online-1", last_seen_at=BASE_NOW_MS - 60_000, created_offset=1
            )
            _insert_device(
                conn, "slow-1", last_seen_at=BASE_NOW_MS - 5 * MIN_MS, created_offset=2
            )
            _insert_device(conn, "never-1", last_seen_at=None, created_offset=3)
            _insert_device(
                conn,
                "silent-1",
                last_seen_at=BASE_NOW_MS - 20 * MIN_MS,
                created_offset=4,
            )
            # Revoked devices across all timestamp categories must be excluded from counts.
            _insert_device(
                conn,
                "rev-online",
                status="revoked",
                last_seen_at=BASE_NOW_MS - 10_000,
                created_offset=5,
            )
            _insert_device(
                conn,
                "rev-slow",
                status="revoked",
                last_seen_at=BASE_NOW_MS - 5 * MIN_MS,
                created_offset=6,
            )
            _insert_device(
                conn,
                "rev-silent",
                status="revoked",
                last_seen_at=BASE_NOW_MS - 50 * MIN_MS,
                created_offset=7,
            )
            _insert_device(
                conn,
                "rev-never",
                status="revoked",
                last_seen_at=None,
                created_offset=8,
            )

            _insert_member(conn, "m-slow", "slow-1")
            _insert_member(conn, "m-never", "never-1")
            _insert_member(conn, "m-rev", "rev-silent")
            _insert_task(
                conn, "T-SLOW", pid, aid, mid, status="running", assignee_id="m-slow"
            )
            _insert_task(
                conn, "T-NEVER", pid, aid, mid, status="running", assignee_id="m-never"
            )
            _insert_task(
                conn, "T-REV", pid, aid, mid, status="running", assignee_id="m-rev"
            )

            with mock.patch("teamd.db.now_ms", return_value=BASE_NOW_MS):
                devices = {d["host_id"]: d for d in db.list_devices(conn)}
                self.assertEqual(devices["online-1"]["presence"], "online")
                self.assertEqual(devices["slow-1"]["presence"], "slow")
                self.assertEqual(devices["slow-1"]["silent_minutes"], 5)
                self.assertEqual(devices["never-1"]["presence"], "never")
                self.assertIsNone(devices["never-1"]["age_ms"])
                self.assertIsNone(devices["never-1"]["silent_minutes"])
                self.assertEqual(devices["silent-1"]["presence"], "silent")
                self.assertEqual(devices["silent-1"]["silent_minutes"], 20)

                ov = db.get_overview(conn, project_id=pid)
                self.assertEqual(ov["kpi"]["online_devices"], 1)
                self.assertEqual(ov["kpi"]["slow_devices"], 1)
                self.assertEqual(ov["kpi"]["silent_devices"], 1)
                self.assertEqual(ov["kpi"]["never_devices"], 1)
                self.assertEqual(ov["kpi"]["total_devices"], 4)
                # slow, never, and revoked tasks are not flagged as device_silent.
                self.assertEqual(ov["kpi"]["active_tasks"], 3)

                tasks = {t["task_id"]: t for t in db.list_tasks(conn, project_id=pid)}
                for tid in ("T-SLOW", "T-NEVER", "T-REV"):
                    self.assertFalse(tasks[tid]["device_silent"])
                    self.assertIsNone(tasks[tid]["device_silent_minutes"])
        finally:
            conn.close()


if __name__ == "__main__":
    unittest.main()
