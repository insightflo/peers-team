"""Tests for v0.2.4 PR 5 human task assignment parity in Python teamd."""

from __future__ import annotations

import json
import sqlite3
import tempfile
import threading
import unittest
from unittest import mock
from pathlib import Path
from urllib import error as urllib_error
from urllib import request as urllib_request

from teamd import db, inflight, server, state_machine

MIN_MS = 60 * 1000
BASE_NOW_MS = 1_767_000_000_000


def _setup_db() -> tuple[sqlite3.Connection, str, str, str]:
    conn = db.connect(":memory:")
    db.init_db(conn)
    project_id = "proj-human"
    area_id = "area-py"
    milestone_id = "M1"
    conn.execute(
        "INSERT INTO projects (project_id, name, repo, created_at) VALUES (?, ?, ?, ?)",
        (project_id, "Human Assign Test", "owner/repo", BASE_NOW_MS),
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
            "Verify human task assignment parity",
            BASE_NOW_MS + 7 * 24 * 60 * MIN_MS,
            "active",
            1,
            BASE_NOW_MS,
            BASE_NOW_MS,
        ),
    )
    conn.execute(
        """
        INSERT INTO devices (
            host_id, display_name, tailscale_ip, token_hash, status,
            last_seen_at, created_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?)
        """,
        ("mac", "MacBook", None, "hash-mac", "active", BASE_NOW_MS - 30 * MIN_MS, BASE_NOW_MS),
    )
    conn.execute(
        """
        INSERT INTO members (
            peer_id, host_id, agent_id, display_name, role, skills,
            capacity, active, created_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        """,
        ("mac-coder", "mac", "codex", "Mac Coder", "coder", "[]", 5, 1, BASE_NOW_MS),
    )
    return conn, project_id, area_id, milestone_id


def _add_people_tables(conn: sqlite3.Connection) -> None:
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
    dev_cols = {
        r["name"] for r in conn.execute("PRAGMA table_info(devices)").fetchall()
    }
    if "person_id" not in dev_cols:
        conn.execute("ALTER TABLE devices ADD COLUMN person_id TEXT")


def _http_json(
    base_url: str,
    method: str,
    path: str,
    body: dict | None = None,
) -> tuple[int, dict]:
    data = json.dumps(body).encode("utf-8") if body is not None else None
    req = urllib_request.Request(
        f"{base_url}{path}",
        data=data,
        method=method,
        headers={"Content-Type": "application/json"} if data is not None else {},
    )
    try:
        with urllib_request.urlopen(req, timeout=5) as resp:
            return resp.status, json.loads(resp.read().decode("utf-8"))
    except urllib_error.HTTPError as exc:
        return exc.code, json.loads(exc.read().decode("utf-8"))


class HumanAssignDbTests(unittest.TestCase):
    def test_idempotent_legacy_migration(self) -> None:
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
        conn.execute(
            "INSERT INTO projects (project_id, repo, created_at) VALUES ('p1', 'o/r', 1)"
        )
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, approved_by, created_at) "
            "VALUES ('a1', 'p1', 'py', '[]', 'main', 'sha', 'human', 1)"
        )
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, created_by, created_at, updated_at) "
            "VALUES ('T-LEGACY', 'p1', 'a1', 'Legacy task', 'human', 1, 1)"
        )

        db.init_db(conn)
        db.init_db(conn)  # idempotent

        cols = {r["name"] for r in conn.execute("PRAGMA table_info(tasks)").fetchall()}
        self.assertIn("assignee_kind", cols)
        self.assertIn("assignee_person_id", cols)

        row = conn.execute(
            "SELECT assignee_kind, assignee_person_id FROM tasks WHERE task_id = 'T-LEGACY'"
        ).fetchone()
        self.assertEqual(row["assignee_kind"], "agent")
        self.assertIsNone(row["assignee_person_id"])

        idxs = {
            r["name"] for r in conn.execute("PRAGMA index_list(tasks)").fetchall()
        }
        self.assertIn("idx_tasks_assignee_person", idxs)

        task = db.get_task(conn, "T-LEGACY")
        assert task is not None
        self.assertIsNone(task["assignee_kind"])
        self.assertIsNone(task["assignee_person_id"])
        self.assertIsNone(task["assignee_name"])
        self.assertIsNone(task["assignee_person"])

    def test_create_update_and_json_contract_owner_and_agent(self) -> None:
        conn, project_id, area_id, milestone_id = _setup_db()

        t_free = db.create_task(
            conn,
            {
                "task_id": "T-FREE",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Unassigned",
            },
        )
        self.assertIsNone(t_free["assignee_kind"])
        self.assertIsNone(t_free["assignee_person_id"])
        self.assertIsNone(t_free["assignee_name"])
        self.assertIsNone(t_free["assignee_person"])

        t_agent = db.create_task(
            conn,
            {
                "task_id": "T-AGENT",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Agent task",
                "assignee_id": "mac-coder",
            },
        )
        self.assertEqual(t_agent["assignee_kind"], "agent")
        self.assertIsNone(t_agent["assignee_person_id"])
        self.assertEqual(t_agent["assignee_name"], "Mac Coder")
        self.assertIsNone(t_agent["assignee_person"])

        t_owner = db.create_task(
            conn,
            {
                "task_id": "T-OWNER",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Owner task",
                "assignee_kind": "human",
                "assignee_person_id": "owner",
            },
        )
        self.assertEqual(t_owner["assignee_kind"], "human")
        self.assertEqual(t_owner["assignee_person_id"], "owner")
        self.assertIsNone(t_owner["assignee_id"])
        self.assertEqual(t_owner["assignee_name"], "대표")
        self.assertEqual(t_owner["assignee_person"], "대표")
        self.assertIsNone(t_owner["device_presence"])
        self.assertFalse(t_owner["device_silent"])
        self.assertIsNone(t_owner["device_silent_minutes"])
        self.assertFalse(t_owner["maybe_stuck"])
        self.assertIsNone(t_owner["stuck_reason"])

        # Conflicting combinations must fail
        with self.assertRaises(ValueError):
            db.create_task(
                conn,
                {
                    "project_id": project_id,
                    "area_id": area_id,
                    "title": "Both",
                    "assignee_id": "mac-coder",
                    "assignee_person_id": "owner",
                },
            )
        with self.assertRaises(ValueError):
            db.create_task(
                conn,
                {
                    "project_id": project_id,
                    "area_id": area_id,
                    "title": "Human without person",
                    "assignee_kind": "human",
                },
            )
        with self.assertRaises(ValueError):
            db.create_task(
                conn,
                {
                    "project_id": project_id,
                    "area_id": area_id,
                    "title": "Bad kind",
                    "assignee_kind": "robot",
                },
            )

        # update_task: agent -> human clears lease/broker_msg_id/assignee_id
        conn.execute(
            "UPDATE tasks SET lease_until = ?, broker_msg_id = 42 WHERE task_id = 'T-AGENT'",
            (BASE_NOW_MS + 60_000,),
        )
        switched = db.update_task(
            conn,
            "T-AGENT",
            {"assignee_kind": "human", "assignee_person_id": "alice"},
        )
        self.assertEqual(switched["assignee_kind"], "human")
        self.assertEqual(switched["assignee_person_id"], "alice")
        self.assertIsNone(switched["assignee_id"])
        self.assertIsNone(switched["lease_until"])
        self.assertIsNone(switched["broker_msg_id"])
        self.assertEqual(switched["assignee_name"], "alice")
        self.assertEqual(switched["assignee_person"], "alice")
        self.assertEqual(switched["version"], 2)

        # update_task: release human -> unassigned
        released = db.update_task(conn, "T-AGENT", {"assignee_person_id": None})
        self.assertIsNone(released["assignee_kind"])
        self.assertIsNone(released["assignee_person_id"])
        self.assertIsNone(released["assignee_id"])
        self.assertEqual(released["version"], 3)

    def test_people_table_validation_and_display_name(self) -> None:
        conn, project_id, area_id, milestone_id = _setup_db()
        _add_people_tables(conn)
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at) VALUES ('other', 'Other', 'o/other', ?)",
            (BASE_NOW_MS,),
        )
        conn.execute(
            "INSERT INTO people (person_id, display_name, status) VALUES ('p-alice', 'Alice Kim', 'active')"
        )
        conn.execute(
            "INSERT INTO people (person_id, display_name, status) VALUES ('p-removed', 'Old User', 'removed')"
        )
        conn.execute(
            "INSERT INTO people (person_id, display_name, status) VALUES ('p-other', 'Bob Lee', 'active')"
        )
        conn.execute(
            "INSERT INTO person_projects (person_id, project_id) VALUES ('p-alice', ?)",
            (project_id,),
        )
        conn.execute(
            "INSERT INTO person_projects (person_id, project_id) VALUES ('p-other', 'other')"
        )
        conn.execute("UPDATE devices SET person_id = 'p-alice' WHERE host_id = 'mac'")

        t_agent = db.create_task(
            conn,
            {
                "task_id": "T-A",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Agent on Alice device",
                "assignee_id": "mac-coder",
            },
        )
        self.assertEqual(t_agent["assignee_kind"], "agent")
        self.assertIsNone(t_agent["assignee_person_id"])
        self.assertEqual(t_agent["assignee_name"], "Mac Coder")
        self.assertEqual(t_agent["assignee_person"], "Alice Kim")

        t_h = db.create_task(
            conn,
            {
                "task_id": "T-H",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Human Alice task",
            },
        )
        assigned = db.assign_task_to_human(conn, "T-H", "p-alice", actor="owner")
        self.assertEqual(assigned["assignee_kind"], "human")
        self.assertEqual(assigned["assignee_person_id"], "p-alice")
        self.assertEqual(assigned["assignee_name"], "Alice Kim")
        self.assertEqual(assigned["assignee_person"], "Alice Kim")

        # Validation failures against people / person_projects
        for bad_pid in ("p-missing", "p-removed", "p-other"):
            with self.assertRaises(ValueError):
                db.assign_task_to_human(conn, t_h["task_id"], bad_pid)

    def test_assign_task_to_human_cas_and_closed_guard(self) -> None:
        conn, project_id, area_id, _ = _setup_db()
        task = db.create_task(
            conn,
            {
                "task_id": "T-CAS",
                "project_id": project_id,
                "area_id": area_id,
                "title": "CAS check",
                "assignee_id": "mac-coder",
            },
        )
        self.assertEqual(task["version"], 1)
        conn.execute(
            "UPDATE tasks SET lease_until = ?, broker_msg_id = 77 WHERE task_id = 'T-CAS'",
            (BASE_NOW_MS + 60_000,),
        )

        # Wrong expected_version -> ConflictError
        with self.assertRaises(db.ConflictError):
            db.assign_task_to_human(conn, "T-CAS", "owner", expected_version=99)

        # Invalid expected_version -> ValueError
        with self.assertRaises(ValueError):
            db.assign_task_to_human(conn, "T-CAS", "owner", expected_version=0)

        updated = db.assign_task_to_human(
            conn, "T-CAS", "owner", actor="owner", expected_version=1
        )
        self.assertEqual(updated["version"], 2)
        self.assertEqual(updated["assignee_kind"], "human")
        self.assertEqual(updated["assignee_person_id"], "owner")
        self.assertIsNone(updated["assignee_id"])
        self.assertIsNone(updated["lease_until"])
        self.assertIsNone(updated["broker_msg_id"])

        audit = db.list_task_audit(conn, "T-CAS")
        self.assertEqual(audit[-1]["event"], "assigned_human")

        # Stale version 1 fails now
        with self.assertRaises(db.ConflictError):
            db.assign_task_to_human(conn, "T-CAS", "owner", expected_version=1)

        # Closed task rejects assignment
        db.transition_task(conn, "T-CAS", "human_closed", actor="owner")
        with self.assertRaises(db.ConflictError):
            db.assign_task_to_human(conn, "T-CAS", "owner")

        with self.assertRaises(LookupError):
            db.assign_task_to_human(conn, "T-NOPE", "owner")

    def test_guards_assign_transition_and_sweep_skip_human(self) -> None:
        conn, project_id, area_id, _ = _setup_db()
        db.create_task(
            conn,
            {
                "task_id": "T-HUM",
                "project_id": project_id,
                "area_id": area_id,
                "title": "Human work",
                "status": "running",
                "assignee_kind": "human",
                "assignee_person_id": "owner",
            },
        )
        db.create_task(
            conn,
            {
                "task_id": "T-AGT",
                "project_id": project_id,
                "area_id": area_id,
                "title": "Agent work",
                "status": "running",
                "assignee_id": "mac-coder",
            },
        )

        # Force an expired lease onto T-HUM to verify sweep explicitly skips assignee_kind='human'
        conn.execute(
            "UPDATE tasks SET lease_until = ? WHERE task_id IN ('T-HUM', 'T-AGT')",
            (BASE_NOW_MS - 10_000,),
        )

        # assign_task rejects human-assigned task with ConflictError
        with self.assertRaises(db.ConflictError) as assign_ctx:
            state_machine.assign_task(conn, "T-HUM", "mac-coder", actor="mac-coder")
        assign_msg = str(assign_ctx.exception)
        self.assertIn("Call next_task for other work.", assign_msg)
        self.assertIn("다른 할일은 next_task로 받으세요.", assign_msg)
        self.assertNotIn("Release the assignee first", assign_msg)

        # transition_task rejects agent actor reassigning a human-assigned task
        with self.assertRaises(db.ConflictError) as transition_ctx:
            db.transition_task(
                conn,
                "T-HUM",
                "running",
                actor="mac-coder",
                assignee_id="mac-coder",
            )
        transition_msg = str(transition_ctx.exception)
        self.assertIn("Call next_task for other work.", transition_msg)
        self.assertIn("다른 할일은 next_task로 받으세요.", transition_msg)
        self.assertNotIn("Release the assignee first", transition_msg)

        # transition_task by human preserves human assignee & keeps lease_until None
        still_human = db.transition_task(conn, "T-HUM", "verifying", actor="owner")
        self.assertEqual(still_human["assignee_kind"], "human")
        self.assertEqual(still_human["assignee_person_id"], "owner")
        self.assertIsNone(still_human["lease_until"])

        # Move back to running with forced expired lease and run sweep
        db.transition_task(conn, "T-HUM", "running", actor="owner")
        conn.execute(
            "UPDATE tasks SET lease_until = ? WHERE task_id = 'T-HUM'",
            (BASE_NOW_MS - 10_000,),
        )
        events = state_machine.sweep_expired_leases(conn, now=BASE_NOW_MS)
        swept_ids = {ev["task_id"] for ev in events}
        self.assertIn("T-AGT", swept_ids)
        self.assertNotIn("T-HUM", swept_ids)

        hum_after = db.get_task(conn, "T-HUM")
        assert hum_after is not None
        self.assertEqual(hum_after["status"], "running")
        self.assertEqual(hum_after["assignee_kind"], "human")
        self.assertEqual(hum_after["assignee_person_id"], "owner")

        # Re-assigning swept agent task keeps assignee_kind='agent'
        reassigned = state_machine.assign_task(
            conn, "T-AGT", "mac-coder", actor="human", now=BASE_NOW_MS
        )
        self.assertEqual(reassigned["assignee_kind"], "agent")
        self.assertIsNone(reassigned["assignee_person_id"])

    def test_presence_isolation_in_devices_summary_overview_and_inflight(self) -> None:
        conn, project_id, area_id, milestone_id = _setup_db()
        # Silent device (last_seen 30 min ago)
        db.create_task(
            conn,
            {
                "task_id": "T-AGENT-QUIET",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Silent agent task",
                "status": "running",
                "assignee_id": "mac-coder",
            },
        )
        db.create_task(
            conn,
            {
                "task_id": "T-HUMAN-RUN",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Human running task",
                "status": "running",
                "assignee_kind": "human",
                "assignee_person_id": "owner",
            },
        )
        # Even if a malformed row had both assignee_kind='human' and assignee_id='mac-coder',
        # all presence/quiet/stuck aggregations must ignore it.
        conn.execute(
            "UPDATE tasks SET assignee_id = 'mac-coder' WHERE task_id = 'T-HUMAN-RUN'"
        )

        hum = db.get_task(conn, "T-HUMAN-RUN", now=BASE_NOW_MS)
        assert hum is not None
        self.assertIsNone(hum["device_presence"])
        self.assertFalse(hum["device_silent"])
        self.assertIsNone(hum["device_silent_minutes"])
        self.assertFalse(hum["maybe_stuck"])
        self.assertIsNone(hum["stuck_reason"])

        devices = db.list_devices(conn, now=BASE_NOW_MS)
        mac_member = devices[0]["members"][0]
        self.assertEqual(mac_member["active_tasks"], 1)
        self.assertEqual(mac_member["quiet_tasks"], 1)

        with mock.patch("teamd.db.now_ms", return_value=BASE_NOW_MS):
            summary = db._project_summary(conn, project_id)
        self.assertEqual(summary["task_quiet_device"], 1)

        overview = db.get_overview(conn, project_id=project_id, now=BASE_NOW_MS)
        self.assertEqual(overview["kpi"]["quiet_tasks"], 1)
        self.assertEqual(overview["kpi"]["stuck_tasks"], 1)
        self.assertEqual(overview["counts"]["quiet_tasks"], 1)
        self.assertEqual(
            [t["task_id"] for t in overview["stuck_tasks"]],
            ["T-AGENT-QUIET"],
        )

        board = inflight.build_inflight_board(conn, project_id=project_id, now=BASE_NOW_MS)
        by_id = {
            item["id"]: item
            for sec in board["sections"]
            for item in sec["items"]
        }
        self.assertTrue(by_id["T-AGENT-QUIET"]["maybe_stuck"])
        self.assertFalse(by_id["T-HUMAN-RUN"]["maybe_stuck"])
        self.assertFalse(by_id["T-HUMAN-RUN"]["device_silent"])
        self.assertIsNone(by_id["T-HUMAN-RUN"]["device_presence"])

    def _insert_member_check_evidence(
        self,
        conn: sqlite3.Connection,
        task_id: str,
        *,
        host_id: str = "member-mac",
        person_id: str = "p-alice",
    ) -> None:
        _add_people_tables(conn)
        conn.execute(
            """
            INSERT OR IGNORE INTO people (person_id, display_name, status)
            VALUES (?, 'Alice Kim', 'active')
            """,
            (person_id,),
        )
        conn.execute(
            """
            INSERT OR IGNORE INTO devices (
                host_id, display_name, tailscale_ip, token_hash, status,
                last_seen_at, created_at, person_id
            ) VALUES (?, 'Alice Mac', NULL, 'hash-alice', 'active', ?, ?, ?)
            """,
            (host_id, BASE_NOW_MS, BASE_NOW_MS, person_id),
        )
        conn.execute(
            """
            INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status,
                target_head, decision, producer_model, merge_danger_door,
                merge_danger_rad, reporter_host_id, reporter_peer_id,
                verdict_sha256, payload_path, valid, reject_reason,
                reported_at, received_at
            ) VALUES (?, ?, ?, 'fk_1', 'pass', 'deadbeef', 'pass', 'codex', 'two-way', 'low', ?, 'alice-bot', ?, '/tmp/ev.json', 0, 'member_check_pending', ?, ?)
            """,
            (
                f"EV-{task_id}",
                f"idem-{task_id}",
                task_id,
                host_id,
                "0" * 64,
                BASE_NOW_MS,
                BASE_NOW_MS,
            ),
        )

    def test_list_inbox_blocked_task_resolves_human_assignee(self) -> None:
        conn, project_id, area_id, milestone_id = _setup_db()
        _add_people_tables(conn)
        conn.execute(
            "INSERT INTO people (person_id, display_name, status) VALUES ('p-alice', 'Alice Kim', 'active')"
        )
        conn.execute(
            "INSERT INTO person_projects (person_id, project_id) VALUES ('p-alice', ?)",
            (project_id,),
        )
        db.create_task(
            conn,
            {
                "task_id": "T-BLK-OWNER",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Blocked owner task",
                "status": "blocked",
                "assignee_kind": "human",
                "assignee_person_id": "owner",
            },
        )
        db.create_task(
            conn,
            {
                "task_id": "T-BLK-ALICE",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Blocked alice task",
                "status": "blocked",
                "assignee_kind": "human",
                "assignee_person_id": "p-alice",
            },
        )
        db.create_task(
            conn,
            {
                "task_id": "T-BLK-AGENT",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Blocked agent task",
                "status": "blocked",
                "assignee_id": "mac-coder",
            },
        )
        db.create_task(
            conn,
            {
                "task_id": "T-BLK-FREE",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Blocked unassigned task",
                "status": "blocked",
            },
        )

        by_ref = {
            i["ref_id"]: i
            for i in db.list_inbox(conn, project_id=project_id)
            if i["kind"] == "blocked_task"
        }
        self.assertIn("담당: 대표", by_ref["T-BLK-OWNER"]["subtitle"])
        self.assertNotIn("미배정", by_ref["T-BLK-OWNER"]["subtitle"])
        self.assertIn("담당: Alice Kim", by_ref["T-BLK-ALICE"]["subtitle"])
        self.assertNotIn("미배정", by_ref["T-BLK-ALICE"]["subtitle"])
        self.assertIn("담당: Mac Coder", by_ref["T-BLK-AGENT"]["subtitle"])
        self.assertIn("담당: 미배정", by_ref["T-BLK-FREE"]["subtitle"])

    def test_list_inbox_merge_pr_resolves_human_assignee(self) -> None:
        conn, project_id, area_id, milestone_id = _setup_db()
        _add_people_tables(conn)
        conn.execute(
            "INSERT INTO people (person_id, display_name, status) VALUES ('p-alice', 'Alice Kim', 'active')"
        )
        conn.execute(
            "INSERT INTO person_projects (person_id, project_id) VALUES ('p-alice', ?)",
            (project_id,),
        )
        db.create_task(
            conn,
            {
                "task_id": "T-VER-OWNER",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Verified owner task",
                "status": "verified",
                "assignee_kind": "human",
                "assignee_person_id": "owner",
            },
        )
        db.create_task(
            conn,
            {
                "task_id": "T-VER-ALICE",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Verified alice task",
                "status": "verified",
                "assignee_kind": "human",
                "assignee_person_id": "p-alice",
            },
        )
        db.create_task(
            conn,
            {
                "task_id": "T-VER-FALLBACK",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Verified fallback task",
                "status": "verified",
            },
        )
        conn.execute(
            "UPDATE tasks SET assignee_kind = 'human', assignee_person_id = 'bob-id' WHERE task_id = 'T-VER-FALLBACK'"
        )
        db.create_task(
            conn,
            {
                "task_id": "T-VER-FREE",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Verified unassigned task",
                "status": "verified",
            },
        )

        by_ref = {
            i["ref_id"]: i
            for i in db.list_inbox(conn, project_id=project_id)
            if i["kind"] == "merge_pr"
        }
        self.assertIn("담당: 대표", by_ref["T-VER-OWNER"]["subtitle"])
        self.assertNotIn("미배정", by_ref["T-VER-OWNER"]["subtitle"])
        self.assertIn("담당: Alice Kim", by_ref["T-VER-ALICE"]["subtitle"])
        self.assertNotIn("미배정", by_ref["T-VER-ALICE"]["subtitle"])
        self.assertIn("담당: bob-id", by_ref["T-VER-FALLBACK"]["subtitle"])
        self.assertNotIn("미배정", by_ref["T-VER-FALLBACK"]["subtitle"])
        self.assertIn("담당: 미배정", by_ref["T-VER-FREE"]["subtitle"])

    def test_list_inbox_member_check_resolves_human_assignee(self) -> None:
        conn, project_id, area_id, milestone_id = _setup_db()
        _add_people_tables(conn)
        conn.execute(
            "INSERT INTO people (person_id, display_name, status) VALUES ('p-alice', 'Alice Kim', 'active')"
        )
        conn.execute(
            "INSERT INTO person_projects (person_id, project_id) VALUES ('p-alice', ?)",
            (project_id,),
        )
        db.create_task(
            conn,
            {
                "task_id": "T-MC-OWNER",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Member check owner task",
                "status": "verifying",
                "assignee_kind": "human",
                "assignee_person_id": "owner",
            },
        )
        db.create_task(
            conn,
            {
                "task_id": "T-MC-ALICE",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Member check alice task",
                "status": "verifying",
                "assignee_kind": "human",
                "assignee_person_id": "p-alice",
            },
        )
        self._insert_member_check_evidence(conn, "T-MC-OWNER")
        self._insert_member_check_evidence(conn, "T-MC-ALICE")
        # Force overdue lease to verify member_check does NOT double-emit as check_task
        conn.execute(
            "UPDATE tasks SET lease_until = ? WHERE task_id IN ('T-MC-OWNER', 'T-MC-ALICE')",
            (BASE_NOW_MS - 10_000,),
        )

        inbox = db.list_inbox(conn, project_id=project_id)
        by_ref = {i["ref_id"]: i for i in inbox if i["kind"] == "member_check"}
        self.assertIn("T-MC-OWNER", by_ref)
        self.assertIn("T-MC-ALICE", by_ref)
        self.assertIn("담당: 대표", by_ref["T-MC-OWNER"]["subtitle"])
        self.assertNotIn("미배정", by_ref["T-MC-OWNER"]["subtitle"])
        self.assertIn("담당: Alice Kim", by_ref["T-MC-ALICE"]["subtitle"])
        self.assertNotIn("미배정", by_ref["T-MC-ALICE"]["subtitle"])
        check_ids = {i["ref_id"] for i in inbox if i["kind"] == "check_task"}
        self.assertNotIn("T-MC-OWNER", check_ids)
        self.assertNotIn("T-MC-ALICE", check_ids)

    def test_list_inbox_check_task_resolves_human_assignee(self) -> None:
        conn, project_id, area_id, milestone_id = _setup_db()
        _add_people_tables(conn)
        conn.execute(
            "INSERT INTO people (person_id, display_name, status) VALUES ('p-alice', 'Alice Kim', 'active')"
        )
        conn.execute(
            "INSERT INTO person_projects (person_id, project_id) VALUES ('p-alice', ?)",
            (project_id,),
        )
        db.create_task(
            conn,
            {
                "task_id": "T-CHK-OWNER",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Check owner task",
                "status": "verifying",
                "assignee_kind": "human",
                "assignee_person_id": "owner",
            },
        )
        db.create_task(
            conn,
            {
                "task_id": "T-CHK-ALICE",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Check alice task",
                "status": "verifying",
                "assignee_kind": "human",
                "assignee_person_id": "p-alice",
            },
        )
        db.create_task(
            conn,
            {
                "task_id": "T-CHK-AGENT",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Check agent task",
                "status": "verifying",
                "assignee_id": "mac-coder",
            },
        )
        db.create_task(
            conn,
            {
                "task_id": "T-CHK-FREE",
                "project_id": project_id,
                "area_id": area_id,
                "milestone_id": milestone_id,
                "title": "Check unassigned task",
                "status": "verifying",
            },
        )
        conn.execute(
            "UPDATE tasks SET lease_until = ? WHERE task_id IN ('T-CHK-OWNER', 'T-CHK-ALICE', 'T-CHK-AGENT', 'T-CHK-FREE')",
            (BASE_NOW_MS - 10_000,),
        )

        by_ref = {
            i["ref_id"]: i
            for i in db.list_inbox(conn, project_id=project_id)
            if i["kind"] == "check_task"
        }
        self.assertIn("담당: 대표", by_ref["T-CHK-OWNER"]["subtitle"])
        self.assertNotIn("미배정", by_ref["T-CHK-OWNER"]["subtitle"])
        self.assertIn("담당: Alice Kim", by_ref["T-CHK-ALICE"]["subtitle"])
        self.assertNotIn("미배정", by_ref["T-CHK-ALICE"]["subtitle"])
        self.assertIn("담당: Mac Coder", by_ref["T-CHK-AGENT"]["subtitle"])
        self.assertIn("담당: 미배정", by_ref["T-CHK-FREE"]["subtitle"])


class HumanAssignHttpTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self._db_path = Path(self._tmpdir.name) / "teamd.db"
        self.srv = server.create_server(
            db_path=self._db_path,
            host="127.0.0.1",
            port=0,
            quiet=True,
        )
        host, port = self.srv.server_address[:2]
        self.base_url = f"http://{host}:{port}"
        self._thread = threading.Thread(target=self.srv.serve_forever, daemon=True)
        self._thread.start()

        with self.srv.db_lock:
            self.srv.conn.execute(
                "INSERT INTO projects (project_id, name, repo, created_at) VALUES ('p1', 'Proj', 'o/r', ?)",
                (BASE_NOW_MS,),
            )
            self.srv.conn.execute(
                """
                INSERT INTO areas (
                    area_id, project_id, name, scope_globs, branch, base_commit,
                    approved_by, approved_at, created_at
                ) VALUES ('a1', 'p1', 'py', '["teamd/**"]', 'area/py', 'sha', 'human', ?, ?)
                """,
                (BASE_NOW_MS, BASE_NOW_MS),
            )
            self.srv.conn.execute(
                """
                INSERT INTO devices (
                    host_id, display_name, token_hash, status, last_seen_at, created_at
                ) VALUES ('mac', 'Mac', 'h', 'active', ?, ?)
                """,
                (BASE_NOW_MS - 30 * MIN_MS, BASE_NOW_MS),
            )
            self.srv.conn.execute(
                """
                INSERT INTO members (
                    peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at
                ) VALUES ('mac-coder', 'mac', 'codex', 'Mac Coder', 'coder', '[]', 5, 1, ?)
                """,
                (BASE_NOW_MS,),
            )

    def tearDown(self) -> None:
        self.srv.shutdown()
        self.srv.server_close()
        self._thread.join(timeout=5)
        self._tmpdir.cleanup()

    def test_http_filters_assign_human_and_conflict(self) -> None:
        status, _ = _http_json(
            self.base_url,
            "POST",
            "/api/tasks",
            {"task_id": "T-FREE", "project_id": "p1", "area_id": "a1", "title": "Free"},
        )
        self.assertEqual(status, 201)
        status, _ = _http_json(
            self.base_url,
            "POST",
            "/api/tasks",
            {
                "task_id": "T-AGENT",
                "project_id": "p1",
                "area_id": "a1",
                "title": "Agent",
                "assignee_id": "mac-coder",
                "status": "running",
            },
        )
        self.assertEqual(status, 201)
        status, owner_task = _http_json(
            self.base_url,
            "POST",
            "/api/tasks",
            {
                "task_id": "T-OWNER",
                "project_id": "p1",
                "area_id": "a1",
                "title": "Owner",
                "assignee_kind": "human",
                "assignee_person_id": "owner",
                "status": "running",
            },
        )
        self.assertEqual(status, 201)
        self.assertEqual(owner_task["assignee_name"], "대표")
        self.assertEqual(owner_task["assignee_person"], "대표")

        # Legacy POST /api/tasks/<id>/assign-human endpoint is removed
        status, _ = _http_json(
            self.base_url,
            "POST",
            "/api/tasks/T-FREE/assign-human",
            {"assignee_person_id": "alice"},
        )
        self.assertEqual(status, 404)

        # Subscribe to SSE bus to assert task_assigned event parity
        sub = self.srv.bus.subscribe()
        try:
            # Assign T-FREE to alice via unified POST /api/tasks/<id>/assign
            status, missing = _http_json(
                self.base_url,
                "POST",
                "/api/tasks/T-FREE/assign",
                {"assignee_kind": "human"},
            )
            self.assertEqual(status, 400)
            self.assertIn("error", missing)

            status, bogus = _http_json(
                self.base_url,
                "POST",
                "/api/tasks/T-FREE/assign",
                {"assignee_kind": "bogus", "assignee_person_id": "alice"},
            )
            self.assertEqual(status, 400)
            self.assertIn("error", bogus)

            status, conflict_both = _http_json(
                self.base_url,
                "POST",
                "/api/tasks/T-FREE/assign",
                {"assignee_id": "mac-coder", "assignee_person_id": "alice"},
            )
            self.assertEqual(status, 400)
            self.assertIn("error", conflict_both)

            status, conflict_kind = _http_json(
                self.base_url,
                "POST",
                "/api/tasks/T-FREE/assign",
                {"assignee_kind": "agent", "assignee_person_id": "alice"},
            )
            self.assertEqual(status, 400)
            self.assertIn("error", conflict_kind)

            status, stale = _http_json(
                self.base_url,
                "POST",
                "/api/tasks/T-FREE/assign",
                {
                    "assignee_kind": "human",
                    "assignee_person_id": "alice",
                    "expected_version": 9,
                },
            )
            self.assertEqual(status, 409)
            self.assertIn("error", stale)

            status, alice = _http_json(
                self.base_url,
                "POST",
                "/api/tasks/T-FREE/assign",
                {
                    "assignee_kind": "human",
                    "assignee_person_id": "alice",
                    "expected_version": 1,
                },
            )
            self.assertEqual(status, 200)
            self.assertEqual(alice["assignee_kind"], "human")
            self.assertEqual(alice["assignee_person_id"], "alice")
            self.assertIsNone(alice["assignee_id"])
            self.assertEqual(alice["version"], 2)

            frame = sub.get(timeout=2)
            data_line = next(
                line for line in frame.splitlines() if line.startswith("data: ")
            )
            evt = json.loads(data_line[len("data: ") :])
            self.assertEqual(evt["reason"], "task_assigned")
            self.assertEqual(evt["task_id"], "T-FREE")
            self.assertEqual(evt["assignee_kind"], "human")
            self.assertIsNone(evt["assignee_id"])
            self.assertEqual(evt["assignee_person_id"], "alice")
            self.assertEqual(evt["status"], "queued")
        finally:
            self.srv.bus.unsubscribe(sub)

        # Agent assign endpoint rejects human-assigned task with 409 Conflict
        status, err = _http_json(
            self.base_url,
            "POST",
            "/api/tasks/T-OWNER/assign",
            {"assignee_id": "mac-coder"},
        )
        self.assertEqual(status, 409)
        self.assertIn("error", err)

        # Filters on GET /api/tasks
        status, res = _http_json(self.base_url, "GET", "/api/tasks?assignee_kind=human")
        self.assertEqual(status, 200)
        self.assertEqual({t["task_id"] for t in res["tasks"]}, {"T-OWNER", "T-FREE"})

        status, res = _http_json(self.base_url, "GET", "/api/tasks?assignee_kind=agent")
        self.assertEqual(status, 200)
        self.assertEqual([t["task_id"] for t in res["tasks"]], ["T-AGENT"])

        status, res = _http_json(self.base_url, "GET", "/api/tasks?mine=1")
        self.assertEqual(status, 200)
        self.assertEqual([t["task_id"] for t in res["tasks"]], ["T-OWNER"])

        status, res = _http_json(
            self.base_url, "GET", "/api/tasks?assignee_person_id=alice"
        )
        self.assertEqual(status, 200)
        self.assertEqual([t["task_id"] for t in res["tasks"]], ["T-FREE"])

        status, res = _http_json(self.base_url, "GET", "/api/tasks?assignee_kind=bogus")
        self.assertEqual(status, 400)

        # Overview excludes human-assigned tasks from stuck/quiet counts
        status, overview = _http_json(self.base_url, "GET", "/api/team/overview?project_id=p1")
        self.assertEqual(status, 200)
        self.assertEqual(
            [t["task_id"] for t in overview["stuck_tasks"]],
            ["T-AGENT"],
        )
        self.assertEqual(overview["kpi"]["quiet_tasks"], 1)
        self.assertEqual(overview["counts"]["quiet_tasks"], 1)

    def test_http_transition_running_guard_and_atomic_human_assign(self) -> None:
        status, _ = _http_json(
            self.base_url,
            "POST",
            "/api/tasks",
            {"task_id": "T-UNASSIGNED", "project_id": "p1", "area_id": "a1", "title": "Unassigned"},
        )
        self.assertEqual(status, 201)
        status, _ = _http_json(
            self.base_url,
            "POST",
            "/api/tasks",
            {"task_id": "T-PREASSIGNED", "project_id": "p1", "area_id": "a1", "title": "Preassigned"},
        )
        self.assertEqual(status, 201)

        # Unassigned task cannot move to running without assignee in DB or body
        status, prompt = _http_json(
            self.base_url,
            "POST",
            "/api/tasks/T-UNASSIGNED/transition",
            {"status": "running"},
        )
        self.assertEqual(status, 400)
        self.assertEqual(
            prompt["error"],
            "누가 할지 먼저 정해 주세요. 담당자를 지정한 뒤 '하는 중'으로 옮길 수 있습니다.",
        )

        # Conflicting agent + human assignees rejected with 400
        status, conflict_both = _http_json(
            self.base_url,
            "POST",
            "/api/tasks/T-UNASSIGNED/transition",
            {
                "status": "running",
                "assignee_id": "mac-coder",
                "assignee_person_id": "owner",
            },
        )
        self.assertEqual(status, 400)
        self.assertIn("error", conflict_both)

        # assignee_kind='agent' + assignee_person_id rejected with 400
        status, conflict_kind = _http_json(
            self.base_url,
            "POST",
            "/api/tasks/T-UNASSIGNED/transition",
            {
                "status": "running",
                "assignee_kind": "agent",
                "assignee_person_id": "owner",
            },
        )
        self.assertEqual(status, 400)
        self.assertIn("error", conflict_kind)

        # assignee_kind='human' without assignee_person_id rejected with 400
        status, missing_person = _http_json(
            self.base_url,
            "POST",
            "/api/tasks/T-UNASSIGNED/transition",
            {"status": "running", "assignee_kind": "human"},
        )
        self.assertEqual(status, 400)
        self.assertIn("error", missing_person)

        # Invalid status with assignee_person_id rolls back atomically
        status, invalid_st = _http_json(
            self.base_url,
            "POST",
            "/api/tasks/T-UNASSIGNED/transition",
            {"status": "not_a_status", "assignee_person_id": "owner"},
        )
        self.assertEqual(status, 400)
        self.assertIn("error", invalid_st)
        status, tasks_res = _http_json(self.base_url, "GET", "/api/tasks?project_id=p1")
        self.assertEqual(status, 200)
        after_rollback = next(
            t for t in tasks_res["tasks"] if t["task_id"] == "T-UNASSIGNED"
        )
        self.assertEqual(after_rollback["status"], "queued")
        self.assertIsNone(after_rollback["assignee_person_id"])
        self.assertEqual(after_rollback["version"], 1)

        # Stale expected_version with assignee_person_id returns 409 and rolls back
        status, stale = _http_json(
            self.base_url,
            "POST",
            "/api/tasks/T-UNASSIGNED/transition",
            {
                "status": "running",
                "assignee_person_id": "owner",
                "expected_version": 99,
            },
        )
        self.assertEqual(status, 409)
        self.assertIn("error", stale)
        status, tasks_res = _http_json(self.base_url, "GET", "/api/tasks?project_id=p1")
        self.assertEqual(status, 200)
        after_stale = next(
            t for t in tasks_res["tasks"] if t["task_id"] == "T-UNASSIGNED"
        )
        self.assertEqual(after_stale["status"], "queued")
        self.assertIsNone(after_stale["assignee_person_id"])
        self.assertEqual(after_stale["version"], 1)

        # Transition with assignee_person_id (no assignee_kind) persists atomically
        status, started = _http_json(
            self.base_url,
            "POST",
            "/api/tasks/T-UNASSIGNED/transition",
            {
                "status": "running",
                "assignee_person_id": "owner",
                "expected_version": 1,
            },
        )
        self.assertEqual(status, 200)
        self.assertEqual(started["status"], "running")
        self.assertEqual(started["assignee_kind"], "human")
        self.assertEqual(started["assignee_person_id"], "owner")
        self.assertIsNone(started["assignee_id"])
        self.assertIsNone(started["lease_until"])

        # Transition with assignee_kind='human' + assignee_person_id also persists atomically
        status, started2 = _http_json(
            self.base_url,
            "POST",
            "/api/tasks/T-PREASSIGNED/transition",
            {
                "status": "running",
                "assignee_kind": "human",
                "assignee_person_id": "alice",
            },
        )
        self.assertEqual(status, 200)
        self.assertEqual(started2["status"], "running")
        self.assertEqual(started2["assignee_kind"], "human")
        self.assertEqual(started2["assignee_person_id"], "alice")
        self.assertIsNone(started2["lease_until"])

        # Already human-assigned task can transition to running without repeating assignee
        status, _ = _http_json(
            self.base_url,
            "POST",
            "/api/tasks/T-PREASSIGNED/transition",
            {"status": "queued"},
        )
        self.assertEqual(status, 200)
        status, resumed = _http_json(
            self.base_url,
            "POST",
            "/api/tasks/T-PREASSIGNED/transition",
            {"status": "running"},
        )
        self.assertEqual(status, 200)
        self.assertEqual(resumed["status"], "running")
        self.assertEqual(resumed["assignee_kind"], "human")
        self.assertEqual(resumed["assignee_person_id"], "alice")

    def test_http_agent_assign_publishes_task_assigned_event(self) -> None:
        status, _ = _http_json(
            self.base_url,
            "POST",
            "/api/tasks",
            {"task_id": "T-AGENT-SSE", "project_id": "p1", "area_id": "a1", "title": "Agent SSE"},
        )
        self.assertEqual(status, 201)

        sub = self.srv.bus.subscribe()
        try:
            status, assigned = _http_json(
                self.base_url,
                "POST",
                "/api/tasks/T-AGENT-SSE/assign",
                {"assignee_id": "mac-coder"},
            )
            self.assertEqual(status, 200)
            self.assertEqual(assigned["assignee_kind"], "agent")
            self.assertEqual(assigned["assignee_id"], "mac-coder")
            self.assertIsNone(assigned["assignee_person_id"])

            frame = sub.get(timeout=2)
            data_line = next(
                line for line in frame.splitlines() if line.startswith("data: ")
            )
            evt = json.loads(data_line[len("data: ") :])
            self.assertEqual(evt["reason"], "task_assigned")
            self.assertEqual(evt["task_id"], "T-AGENT-SSE")
            self.assertEqual(evt["assignee_kind"], "agent")
            self.assertEqual(evt["assignee_id"], "mac-coder")
            self.assertIsNone(evt["assignee_person_id"])
        finally:
            self.srv.bus.unsubscribe(sub)


if __name__ == "__main__":
    unittest.main()
