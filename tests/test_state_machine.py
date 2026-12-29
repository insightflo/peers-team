"""Unit tests for teamd.state_machine (transitions, guards, heartbeats, leases, watchdog)."""

from __future__ import annotations

import json
import sqlite3
import tempfile
import threading
import unittest
from pathlib import Path
from typing import Any

from teamd import db
from teamd.state_machine import (
    ALLOWED_TRANSITIONS,
    MAX_ATTEMPTS,
    MAX_REWORKS,
    TERMINAL_STATES,
    TTL_ACCEPTED_MS,
    TTL_DISPATCHED_MS,
    TTL_RUNNING_CODING_MS,
    TTL_RUNNING_EXPLORE_MS,
    TTL_VERIFYING_MS,
    InvalidTransitionError,
    LeaseWatchdog,
    assert_transition,
    assign_task,
    can_transition,
    compute_lease_until,
    record_heartbeat,
    sweep_expired_leases,
)


def _setup_fixture_db(conn: sqlite3.Connection, base_ts: int = 1_700_000_000_000) -> None:
    """Populate minimal project, device, members, and approved/unapproved areas."""
    db.init_db(conn)
    with db.transaction(conn):
        conn.execute(
            """
            INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at)
            VALUES ('proj-1', 'owner/repo', 'main', 1, 20, ?)
            """,
            (base_ts,),
        )
        conn.execute(
            """
            INSERT INTO milestones (milestone_id, project_id, title, goal_criteria, due_at, status, created_at, updated_at)
            VALUES ('M1', 'proj-1', 'Milestone 1', 'All green', ?, 'active', ?, ?)
            """,
            (base_ts + 86_400_000, base_ts, base_ts),
        )
        conn.execute(
            """
            INSERT INTO devices (host_id, display_name, tailscale_ip, token_hash, status, last_seen_at, created_at)
            VALUES ('host-a1', 'A1', '100.64.0.1', 'hash-a1', 'active', ?, ?)
            """,
            (base_ts, base_ts),
        )
        conn.executemany(
            """
            INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
            VALUES (?, 'host-a1', ?, ?, ?, '[]', ?, ?, ?)
            """,
            [
                ("coder-1", "agent-c1", "Coder 1", "coder", 1, 1, base_ts),
                ("coder-2", "agent-c2", "Coder 2", "coder", 2, 1, base_ts),
                ("coder-inactive", "agent-c3", "Inactive", "coder", 2, 0, base_ts),
                ("verifier-1", "agent-v1", "Verifier 1", "verifier", 2, 1, base_ts),
            ],
        )
        conn.executemany(
            """
            INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                approved_by, approved_at, created_at
            ) VALUES (?, 'proj-1', ?, ?, ?, 'two_tier', 'host-a1', 'abc1234', '[]', 'active', ?, ?, ?)
            """,
            [
                ("area-api", "api", '["src/api/**"]', "area/api", "human", base_ts, base_ts),
                ("area-unapproved", "infra", '["infra/**"]', "area/infra", None, None, base_ts),
            ],
        )


def _insert_task(
    conn: sqlite3.Connection,
    task_id: str,
    *,
    area_id: str = "area-api",
    status: str = "queued",
    depends_on: list[str] | None = None,
    assignee_id: str | None = None,
    attempt: int = 0,
    fork_id: str | None = None,
    lease_until: int | None = None,
    ts: int = 1_700_000_000_000,
) -> None:
    with db.transaction(conn):
        conn.execute(
            """
            INSERT INTO tasks (
                task_id, project_id, milestone_id, area_id, title, priority,
                depends_on, assignee_id, status, attempt, fork_id, lease_until,
                created_by, created_at, updated_at
            ) VALUES (?, 'proj-1', 'M1', ?, ?, 'P1', ?, ?, ?, ?, ?, ?, 'human', ?, ?)
            """,
            (
                task_id,
                area_id,
                f"Task {task_id}",
                json.dumps(depends_on or []),
                assignee_id,
                status,
                attempt,
                fork_id,
                lease_until,
                ts,
                ts,
            ),
        )


class StateMachineTransitionTest(unittest.TestCase):
    def test_allowed_and_disallowed_transitions(self) -> None:
        self.assertEqual(TERMINAL_STATES, {"done", "cancelled", "human_closed"})
        self.assertEqual(MAX_ATTEMPTS, 3)
        self.assertEqual(MAX_REWORKS, 2)
        self.assertEqual(set(ALLOWED_TRANSITIONS.keys()), set(db.VALID_TASK_STATUSES))

        # Core valid paths including dispatched -> running direct jump
        valid_pairs = [
            ("queued", "dispatched"),
            ("dispatched", "accepted"),
            ("dispatched", "running"),
            ("accepted", "running"),
            ("running", "verifying"),
            ("verifying", "verified"),
            ("verified", "done"),
            ("running", "requeued"),
            ("requeued", "queued"),
            ("verifying", "blocked"),
            ("blocked", "queued"),
            ("queued", "cancelled"),
            ("running", "human_closed"),
        ]
        for src, dst in valid_pairs:
            self.assertTrue(can_transition(src, dst), f"Expected {src} -> {dst} allowed")
            assert_transition(src, dst)

        # Disallowed jumps
        invalid_pairs = [
            ("queued", "running"),
            ("queued", "done"),
            ("dispatched", "done"),
            ("running", "done"),
            ("verifying", "done"),
            ("queued", "verified"),
            ("unknown_state", "queued"),
        ]
        for src, dst in invalid_pairs:
            self.assertFalse(can_transition(src, dst), f"Expected {src} -> {dst} disallowed")
            with self.assertRaises(InvalidTransitionError):
                assert_transition(src, dst)

    def test_terminal_states_are_immutable(self) -> None:
        for terminal in TERMINAL_STATES:
            for dst in db.VALID_TASK_STATUSES:
                self.assertFalse(
                    can_transition(terminal, dst),
                    f"Terminal state {terminal} must not transition to {dst}",
                )
                with self.assertRaises(InvalidTransitionError):
                    assert_transition(terminal, dst)

    def test_compute_lease_until(self) -> None:
        now = 1_700_000_000_000
        self.assertEqual(compute_lease_until("dispatched", now), now + TTL_DISPATCHED_MS)
        self.assertEqual(compute_lease_until("accepted", now), now + TTL_ACCEPTED_MS)
        self.assertEqual(
            compute_lease_until("running", now, task_kind="explore"),
            now + TTL_RUNNING_EXPLORE_MS,
        )
        self.assertEqual(
            compute_lease_until("running", now, task_kind="coding"),
            now + TTL_RUNNING_CODING_MS,
        )
        self.assertEqual(compute_lease_until("verifying", now), now + TTL_VERIFYING_MS)

        for non_lease in ("queued", "verified", "done", "blocked", "requeued", "cancelled", "human_closed"):
            self.assertIsNone(compute_lease_until(non_lease, now))


class AssignAndHeartbeatTest(unittest.TestCase):
    def setUp(self) -> None:
        self.base_ts = 1_700_000_000_000
        self.conn = db.connect(":memory:")
        _setup_fixture_db(self.conn, self.base_ts)

    def tearDown(self) -> None:
        self.conn.close()

    def test_assign_task_queued_and_dispatched(self) -> None:
        _insert_task(self.conn, "T-1", ts=self.base_ts)

        # Assign without broker_msg_id -> stays queued, no lease
        t_assigned = assign_task(
            self.conn,
            "T-1",
            assignee_id="coder-1",
            verifier_id="verifier-1",
            actor="human",
            broker_msg_id=None,
            now=self.base_ts + 1000,
        )
        self.assertEqual(t_assigned["status"], "queued")
        self.assertEqual(t_assigned["assignee_id"], "coder-1")
        self.assertEqual(t_assigned["verifier_id"], "verifier-1")
        self.assertIsNone(t_assigned["lease_until"])

        # Dispatch with broker_msg_id -> dispatched + 10m lease
        t_disp = assign_task(
            self.conn,
            "T-1",
            assignee_id="coder-1",
            actor="teamd",
            broker_msg_id=501,
            now=self.base_ts + 2000,
        )
        self.assertEqual(t_disp["status"], "dispatched")
        self.assertEqual(t_disp["broker_msg_id"], 501)
        self.assertEqual(t_disp["lease_until"], self.base_ts + 2000 + TTL_DISPATCHED_MS)

        audits = db.list_task_audit(self.conn, "T-1")
        self.assertEqual([a["event"] for a in audits], ["assigned", "dispatched"])

    def test_assign_task_guards(self) -> None:
        # 1. Unapproved area rejected
        _insert_task(self.conn, "T-UNAPP", area_id="area-unapproved", ts=self.base_ts)
        with self.assertRaises(ValueError):
            assign_task(self.conn, "T-UNAPP", assignee_id="coder-2", broker_msg_id=10, now=self.base_ts)

        # 2. Unfinished depends_on rejected
        _insert_task(self.conn, "T-DEP", status="running", ts=self.base_ts)
        _insert_task(self.conn, "T-CHILD", depends_on=["T-DEP"], ts=self.base_ts)
        with self.assertRaises(ValueError):
            assign_task(self.conn, "T-CHILD", assignee_id="coder-2", broker_msg_id=11, now=self.base_ts)

        # Once dependency is done, assignment succeeds
        with db.transaction(self.conn):
            self.conn.execute("UPDATE tasks SET status = 'done' WHERE task_id = 'T-DEP'")
        assigned = assign_task(self.conn, "T-CHILD", assignee_id="coder-2", broker_msg_id=12, now=self.base_ts)
        self.assertEqual(assigned["status"], "dispatched")

        # 3. Inactive member rejected
        _insert_task(self.conn, "T-INACT", ts=self.base_ts)
        with self.assertRaises(ValueError):
            assign_task(self.conn, "T-INACT", assignee_id="coder-inactive", broker_msg_id=13, now=self.base_ts)

        # 4. Capacity exceeded rejected (coder-1 has capacity=1)
        _insert_task(self.conn, "T-CAP1", ts=self.base_ts)
        _insert_task(self.conn, "T-CAP2", ts=self.base_ts)
        assign_task(self.conn, "T-CAP1", assignee_id="coder-1", broker_msg_id=14, now=self.base_ts)
        with self.assertRaises(ValueError):
            assign_task(self.conn, "T-CAP2", assignee_id="coder-1", broker_msg_id=15, now=self.base_ts)

        # 5. Terminal task assignment rejected with InvalidTransitionError
        _insert_task(self.conn, "T-DONE", status="done", ts=self.base_ts)
        with self.assertRaises(InvalidTransitionError):
            assign_task(self.conn, "T-DONE", assignee_id="coder-2", broker_msg_id=16, now=self.base_ts)

    def test_heartbeat_dispatched_to_running_and_late_fork_ignored(self) -> None:
        _insert_task(self.conn, "T-HB", ts=self.base_ts)
        assign_task(self.conn, "T-HB", assignee_id="coder-1", broker_msg_id=200, now=self.base_ts)

        # Direct transition dispatched -> running upon fork_id arrival
        t_run = record_heartbeat(
            self.conn,
            task_id="T-HB",
            host_id="host-a1",
            peer_id="coder-1",
            fork_id="fk_new_01",
            phase="exec",
            task_kind="coding",
            now=self.base_ts + 5_000,
        )
        self.assertEqual(t_run["status"], "running")
        self.assertEqual(t_run["fork_id"], "fk_new_01")
        self.assertEqual(t_run["last_heartbeat"], self.base_ts + 5_000)
        self.assertEqual(t_run["lease_until"], self.base_ts + 5_000 + TTL_RUNNING_CODING_MS)

        # Subsequent heartbeat with matching fork_id refreshes lease
        t_refresh = record_heartbeat(
            self.conn,
            task_id="T-HB",
            host_id="host-a1",
            peer_id="coder-1",
            fork_id="fk_new_01",
            phase="exec",
            task_kind="explore",
            now=self.base_ts + 10_000,
        )
        self.assertEqual(t_refresh["status"], "running")
        self.assertEqual(t_refresh["last_heartbeat"], self.base_ts + 10_000)
        self.assertEqual(t_refresh["lease_until"], self.base_ts + 10_000 + TTL_RUNNING_EXPLORE_MS)

        # Stale heartbeat from an old/different fork_id is ignored; state unchanged, audit logged
        t_late = record_heartbeat(
            self.conn,
            task_id="T-HB",
            host_id="host-a1",
            peer_id="coder-2",
            fork_id="fk_old_99",
            phase="exec",
            now=self.base_ts + 20_000,
        )
        self.assertEqual(t_late["status"], "running")
        self.assertEqual(t_late["fork_id"], "fk_new_01")
        self.assertEqual(t_late["last_heartbeat"], self.base_ts + 10_000)
        self.assertEqual(t_late["lease_until"], self.base_ts + 10_000 + TTL_RUNNING_EXPLORE_MS)

        audits = db.list_task_audit(self.conn, "T-HB")
        self.assertEqual(audits[-1]["event"], "late_heartbeat")
        self.assertEqual(audits[-1]["detail"]["reason"], "fork_id_mismatch")
        self.assertEqual(audits[-1]["detail"]["fork_id"], "fk_old_99")
        self.assertEqual(audits[-1]["detail"]["current_fork_id"], "fk_new_01")


class LeaseSweepAndWatchdogTest(unittest.TestCase):
    def setUp(self) -> None:
        self.base_ts = 1_700_000_000_000
        self.conn = db.connect(":memory:")
        _setup_fixture_db(self.conn, self.base_ts)

    def tearDown(self) -> None:
        self.conn.close()

    def test_lease_expiry_requeue_progression_then_blocked_with_blocker_thread(self) -> None:
        _insert_task(self.conn, "T-EXP", attempt=1, ts=self.base_ts)

        # Attempt 1 -> dispatch & expire -> requeued to queued (attempt 1 -> 2)
        t1 = assign_task(self.conn, "T-EXP", assignee_id="coder-1", broker_msg_id=301, now=self.base_ts)
        record_heartbeat(
            self.conn,
            "T-EXP",
            host_id="host-a1",
            peer_id="coder-1",
            fork_id="fk_attempt_1",
            phase="exec",
            task_kind="explore",
            now=self.base_ts + 1_000,
        )

        # Before expiry: sweep returns nothing
        self.assertEqual(sweep_expired_leases(self.conn, now=self.base_ts + 2_000), [])

        emitted: list[list[dict[str, Any]]] = []
        exp_ts_1 = self.base_ts + 1_000 + TTL_RUNNING_EXPLORE_MS
        events_1 = sweep_expired_leases(self.conn, now=exp_ts_1, on_event=emitted.append)
        self.assertEqual(len(events_1), 1)
        self.assertEqual(events_1[0]["type"], "task_requeued")
        self.assertEqual(events_1[0]["attempt"], 2)
        self.assertEqual(len(emitted), 1)

        after_1 = db.get_task(self.conn, "T-EXP")
        assert after_1 is not None
        self.assertEqual(after_1["status"], "queued")
        self.assertEqual(after_1["attempt"], 2)
        self.assertIsNone(after_1["lease_until"])
        self.assertIsNone(after_1["fork_id"])
        self.assertIsNone(after_1["assignee_id"])

        # Re-dispatch (attempt=2) & expire -> 3rd attempt reaches MAX_ATTEMPTS -> blocked + blocker thread
        assign_task(self.conn, "T-EXP", assignee_id="coder-1", broker_msg_id=302, now=exp_ts_1 + 1_000)
        exp_ts_2 = exp_ts_1 + 1_000 + TTL_DISPATCHED_MS
        events_2 = sweep_expired_leases(self.conn, now=exp_ts_2, on_event=emitted.append)
        self.assertEqual(len(events_2), 1)
        self.assertEqual(events_2[0]["type"], "task_blocked")
        self.assertEqual(events_2[0]["attempt"], 3)
        self.assertIn("thread_id", events_2[0])

        after_2 = db.get_task(self.conn, "T-EXP")
        assert after_2 is not None
        self.assertEqual(after_2["status"], "blocked")
        self.assertEqual(after_2["attempt"], 3)
        self.assertIsNone(after_2["lease_until"])

        # Verify blocker thread created with kind='blocker', severity='critical', status='needs_human'
        threads = self.conn.execute(
            "SELECT * FROM threads WHERE task_id = 'T-EXP' AND kind = 'blocker'"
        ).fetchall()
        self.assertEqual(len(threads), 1)
        self.assertEqual(threads[0]["severity"], "critical")
        self.assertEqual(threads[0]["status"], "needs_human")

        # Verify audit trail includes lease_expired, requeued, attempts_exhausted
        audit_events = [a["event"] for a in db.list_task_audit(self.conn, "T-EXP")]
        self.assertIn("lease_expired", audit_events)
        self.assertIn("requeued", audit_events)
        self.assertIn("attempts_exhausted", audit_events)

        # Verify duplicate blocker thread is NOT created if one is already open
        with db.transaction(self.conn):
            self.conn.execute(
                """
                UPDATE tasks
                SET status = 'dispatched', attempt = 2, lease_until = ?
                WHERE task_id = 'T-EXP'
                """,
                (exp_ts_2 + 500,),
            )
        sweep_expired_leases(self.conn, now=exp_ts_2 + 1_000)
        threads_after = self.conn.execute(
            "SELECT * FROM threads WHERE task_id = 'T-EXP' AND kind = 'blocker'"
        ).fetchall()
        self.assertEqual(len(threads_after), 1)

    def test_manual_restart_does_not_inherit_the_expired_lease(self) -> None:
        _insert_task(self.conn, "T-MANUAL", attempt=1, ts=self.base_ts)
        # Dispatched long ago, so this lease has expired by wall-clock time.
        assign_task(self.conn, "T-MANUAL", assignee_id="coder-1", broker_msg_id=401, now=self.base_ts)

        parked = db.transition_task(self.conn, "T-MANUAL", "queued")
        self.assertIsNone(parked["lease_until"])
        self.assertIsNone(parked["assignee_id"])

        restarted = db.transition_task(self.conn, "T-MANUAL", "running")
        self.assertIsNone(restarted["lease_until"])
        self.assertEqual(sweep_expired_leases(self.conn), [])
        kept = db.get_task(self.conn, "T-MANUAL")
        assert kept is not None
        self.assertEqual(kept["status"], "running")
        self.assertEqual(kept["attempt"], 1)
        self.assertIsNone(kept["assignee_id"])

    def test_moving_between_active_statuses_renews_the_lease(self) -> None:
        _insert_task(self.conn, "T-VERIFY", attempt=1, ts=self.base_ts)
        assign_task(self.conn, "T-VERIFY", assignee_id="coder-1", broker_msg_id=402, now=self.base_ts)

        before = db.now_ms()
        verifying = db.transition_task(self.conn, "T-VERIFY", "verifying")
        self.assertGreaterEqual(verifying["lease_until"], before + TTL_VERIFYING_MS)

        # Editing priority without changing status is not a sign of life.
        same = db.transition_task(self.conn, "T-VERIFY", "verifying", priority="P0")
        self.assertEqual(same["lease_until"], verifying["lease_until"])

    def test_finished_work_waits_for_its_check_instead_of_being_done_again(self) -> None:
        _insert_task(self.conn, "T-CHECK", attempt=1, ts=self.base_ts)
        assign_task(self.conn, "T-CHECK", assignee_id="coder-1", broker_msg_id=403, now=self.base_ts)
        db.transition_task(self.conn, "T-CHECK", "verifying")
        self.conn.execute("UPDATE tasks SET lease_until = 1 WHERE task_id = 'T-CHECK'")

        def overdue() -> list[str]:
            return [i["ref_id"] for i in db.list_inbox(self.conn) if i["kind"] == "check_task"]

        self.assertEqual(sweep_expired_leases(self.conn), [])
        kept = db.get_task(self.conn, "T-CHECK")
        assert kept is not None
        self.assertEqual(
            (kept["status"], kept["assignee_id"], kept["attempt"]), ("verifying", "coder-1", 1)
        )
        self.assertEqual(overdue(), ["T-CHECK"], "the person sees that the check is missing")

        # A task nobody holds a lease on counts from its last change.
        self.conn.execute("UPDATE tasks SET lease_until = NULL WHERE task_id = 'T-CHECK'")
        self.assertEqual(overdue(), [])
        self.conn.execute("UPDATE tasks SET updated_at = 1 WHERE task_id = 'T-CHECK'")
        self.assertEqual(overdue(), ["T-CHECK"])

    def test_lease_watchdog_start_sweep_and_stop(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            db_path = Path(tmpdir) / "watchdog.db"
            conn = db.connect(db_path)
            try:
                _setup_fixture_db(conn, self.base_ts)
                _insert_task(
                    conn,
                    "T-WD",
                    status="dispatched",
                    assignee_id="coder-1",
                    attempt=0,
                    lease_until=self.base_ts + 1_000,
                    ts=self.base_ts,
                )
            finally:
                conn.close()

            done_evt = threading.Event()
            seen_events: list[dict[str, Any]] = []

            def _on_event(events: list[dict[str, Any]]) -> None:
                seen_events.extend(events)
                done_evt.set()

            watchdog = LeaseWatchdog(
                db_path=db_path,
                interval_sec=0.05,
                on_event=_on_event,
                now_fn=lambda: self.base_ts + 5_000,
            )
            watchdog.start()
            self.assertTrue(watchdog.is_running)
            try:
                self.assertTrue(done_evt.wait(timeout=3.0), "Watchdog did not sweep expired lease in time")
            finally:
                watchdog.stop(timeout=3.0)

            self.assertFalse(watchdog.is_running)
            self.assertEqual(len(seen_events), 1)
            self.assertEqual(seen_events[0]["task_id"], "T-WD")
            self.assertEqual(seen_events[0]["type"], "task_requeued")

            check_conn = db.connect(db_path)
            try:
                task = db.get_task(check_conn, "T-WD")
                assert task is not None
                self.assertEqual(task["status"], "queued")
                self.assertEqual(task["attempt"], 1)
            finally:
                check_conn.close()


if __name__ == "__main__":
    unittest.main()
