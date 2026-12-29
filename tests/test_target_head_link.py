"""Tests for target_head link metadata, clear rules, and hint parity."""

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

from teamd import db, evidence, state_machine
from teamd.server import create_server


def _seed_minimal(conn: sqlite3.Connection, base_ts: int = 1_730_000_000_000) -> str:
    """Seed minimal project, device, members, area, and return raw device token."""
    raw_token = "tok-link-test-a1"
    raw_token_b = "tok-link-test-a2"
    with db.transaction(conn):
        conn.execute(
            """
            INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at)
            VALUES ('proj-link', 'owner/repo', 'main', 1, 20, ?)
            """,
            (base_ts,),
        )
        conn.execute(
            """
            INSERT INTO milestones (milestone_id, project_id, title, goal_criteria, due_at, status, created_at, updated_at)
            VALUES ('M-LINK', 'proj-link', 'Link parity', 'All green', ?, 'active', ?, ?)
            """,
            (base_ts + 86_400_000, base_ts, base_ts),
        )
        conn.executemany(
            """
            INSERT INTO devices (host_id, display_name, tailscale_ip, token_hash, status, last_seen_at, created_at)
            VALUES (?, ?, ?, ?, 'active', ?, ?)
            """,
            [
                ("host-a1", "A1", "100.64.0.1", evidence.hash_token(raw_token), base_ts, base_ts),
                ("host-a2", "A2", "100.64.0.2", evidence.hash_token(raw_token_b), base_ts, base_ts),
            ],
        )
        conn.executemany(
            """
            INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
            VALUES (?, ?, ?, ?, 'coder', '[]', 2, 1, ?)
            """,
            [
                ("coder-a1", "host-a1", "agent-a1", "Coder A1", base_ts),
                ("coder-a2", "host-a2", "agent-a2", "Coder A2", base_ts),
            ],
        )
        conn.execute(
            """
            INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                approved_by, approved_at, created_at
            ) VALUES ('area-py', 'proj-link', 'python', '["teamd/**"]', 'area/python', 'two_tier', 'host-a1', 'abc1234', '[]', 'active', 'human', ?, ?)
            """,
            (base_ts, base_ts),
        )
    return raw_token


def _audit_events(conn: sqlite3.Connection, task_id: str, event: str) -> list[dict[str, Any]]:
    rows = conn.execute(
        """
        SELECT at, actor, event, detail FROM task_audit
        WHERE task_id = ? AND event = ?
        ORDER BY seq ASC
        """,
        (task_id, event),
    ).fetchall()
    return [
        {
            "at": r["at"],
            "actor": r["actor"],
            "event": r["event"],
            "detail": json.loads(r["detail"] or "{}"),
        }
        for r in rows
    ]


class TargetHeadLinkDbTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self.root = Path(self._tmpdir.name)
        self.db_path = self.root / "link.db"
        self.evidence_dir = self.root / "evidence"
        self.conn = db.connect(self.db_path)
        db.init_db(self.conn)
        self.base_ts = 1_730_000_000_000
        self.token_a1 = _seed_minimal(self.conn, base_ts=self.base_ts)

    def tearDown(self) -> None:
        self.conn.close()
        self._tmpdir.cleanup()

    def test_schema_additive_columns_and_migration(self) -> None:
        cols = {
            row["name"]
            for row in self.conn.execute("PRAGMA table_info(tasks)").fetchall()
        }
        for expected in (
            "target_head",
            "fork_id_host",
            "fork_id_at",
            "target_head_source",
            "target_head_host",
            "target_head_at",
            "target_head_stage",
        ):
            self.assertIn(expected, cols)

        # Verify init_db migrates a legacy tasks table without the new columns.
        legacy_path = self.root / "legacy.db"
        legacy = db.connect(legacy_path)
        try:
            legacy.execute(
                """
                CREATE TABLE tasks (
                    task_id TEXT PRIMARY KEY,
                    project_id TEXT NOT NULL,
                    milestone_id TEXT,
                    area_id TEXT NOT NULL,
                    title TEXT NOT NULL,
                    assignee_id TEXT,
                    status TEXT NOT NULL DEFAULT 'queued',
                    fork_id TEXT,
                    target_head TEXT,
                    created_by TEXT NOT NULL DEFAULT 'human',
                    created_at INTEGER NOT NULL DEFAULT 0,
                    updated_at INTEGER NOT NULL DEFAULT 0
                )
                """
            )
            db.init_db(legacy)
            migrated_cols = {
                row["name"]
                for row in legacy.execute("PRAGMA table_info(tasks)").fetchall()
            }
            for expected in (
                "fork_id_host",
                "fork_id_at",
                "target_head_source",
                "target_head_host",
                "target_head_at",
                "target_head_stage",
            ):
                self.assertIn(expected, migrated_cols)
        finally:
            legacy.close()

    def test_is_meaningful_target_head_helper(self) -> None:
        self.assertIsNone(db.is_meaningful_target_head(None))
        self.assertIsNone(db.is_meaningful_target_head(""))
        self.assertIsNone(db.is_meaningful_target_head("   "))
        self.assertIsNone(db.is_meaningful_target_head("no-code"))
        self.assertIsNone(db.is_meaningful_target_head("NO-CODE"))
        self.assertIsNone(db.is_meaningful_target_head("  No-Code  "))
        self.assertEqual(db.is_meaningful_target_head("  abc1234  "), "abc1234")

    def test_agent_heartbeat_records_fork_and_target_head_metadata_with_audit(self) -> None:
        task = db.create_task(
            self.conn,
            {
                "task_id": "T-LINK-1",
                "area_id": "area-py",
                "title": "Record link metadata",
                "created_by": "human",
            },
        )
        state_machine.assign_task(
            self.conn,
            task["task_id"],
            "coder-a1",
            broker_msg_id=101,
            now=self.base_ts + 1000,
        )

        # Heartbeat with fork_id and no-code -> ignored, hint returned.
        hb1 = state_machine.record_heartbeat(
            self.conn,
            task["task_id"],
            host_id="host-a1",
            peer_id="coder-a1",
            fork_id="fk-link-1",
            phase="claimed",
            target_head="No-Code",
            now=self.base_ts + 2000,
        )
        self.assertEqual(hb1["status"], "running")
        self.assertEqual(hb1["fork_id"], "fk-link-1")
        self.assertEqual(hb1["fork_id_host"], "host-a1")
        self.assertEqual(hb1["fork_id_at"], self.base_ts + 2000)
        self.assertIsNone(hb1["target_head"])
        self.assertEqual(hb1["target_head_hint"], db.TARGET_HEAD_HINT)

        # Agent sets meaningful target_head -> metadata stored, stage='work', hint omitted, no audit on initial write.
        hb2 = state_machine.record_heartbeat(
            self.conn,
            task["task_id"],
            host_id="host-a1",
            peer_id="coder-a1",
            fork_id="fk-link-1",
            phase="coding",
            target_head="aaaaaaa1111111",
            now=self.base_ts + 3000,
        )
        self.assertEqual(hb2["target_head"], "aaaaaaa1111111")
        self.assertEqual(hb2["target_head_source"], "agent")
        self.assertEqual(hb2["target_head_host"], "host-a1")
        self.assertEqual(hb2["target_head_at"], self.base_ts + 3000)
        self.assertEqual(hb2["target_head_stage"], "work")
        self.assertNotIn("target_head_hint", hb2)
        self.assertEqual(_audit_events(self.conn, task["task_id"], "target_head_updated"), [])

        # Same agent updates target_head before verified -> updated + audit recorded.
        hb3 = state_machine.record_heartbeat(
            self.conn,
            task["task_id"],
            host_id="host-a1",
            peer_id="coder-a1",
            fork_id="fk-link-1",
            phase="coding",
            target_head="bbbbbbb2222222",
            now=self.base_ts + 4000,
        )
        self.assertEqual(hb3["target_head"], "bbbbbbb2222222")
        self.assertEqual(hb3["target_head_at"], self.base_ts + 4000)
        self.assertEqual(hb3["target_head_stage"], "work")

        # Another host cannot replace agent target_head and receives skip feedback.
        hb_other = state_machine.record_heartbeat(
            self.conn,
            task["task_id"],
            host_id="host-a2",
            peer_id="coder-a2",
            fork_id="fk-link-1",
            phase="coding",
            target_head="ccccccc3333333",
            now=self.base_ts + 4500,
        )
        self.assertEqual(hb_other["target_head"], "bbbbbbb2222222")
        self.assertEqual(hb_other["target_head_host"], "host-a1")
        self.assertTrue(hb_other["link_metadata_skipped"])
        self.assertEqual(hb_other["target_head_notice"], db.TARGET_HEAD_SKIP_NOTICE)

        # Once verified, agent cannot update target_head.
        db.transition_task(self.conn, task["task_id"], "verified", actor="human")
        hb_after = db.update_task(
            self.conn,
            task["task_id"],
            {"target_head": "ddddddd4444444", "host_id": "host-a1"},
            actor="coder-a1",
            is_human=False,
        )
        self.assertEqual(hb_after["target_head"], "bbbbbbb2222222")

        # Only changes to an existing non-empty target_head emit target_head_updated.
        audits = _audit_events(self.conn, task["task_id"], "target_head_updated")
        self.assertEqual(len(audits), 1)
        self.assertEqual(
            audits[0]["detail"],
            {
                "previous": "aaaaaaa1111111",
                "next": "bbbbbbb2222222",
                "source": "agent",
                "host_id": "host-a1",
            },
        )

    def test_target_head_stage_lifecycle_and_verifying_hint(self) -> None:
        # create_task with target_head sets stage='work' and source='human' for human creator.
        created = db.create_task(
            self.conn,
            {
                "task_id": "T-STAGE-H",
                "area_id": "area-py",
                "title": "Human created head",
                "target_head": "1111111aaaaaaa",
                "created_by": "human",
            },
        )
        self.assertEqual(created["target_head_stage"], "work")
        self.assertEqual(created["target_head_source"], "human")

        # Human-set head does NOT trigger hint even when verifying at stage='work'.
        self.assertFalse(
            db.needs_target_head_hint(
                {
                    "fork_id": "fk-h",
                    "target_head": "1111111aaaaaaa",
                    "target_head_stage": "work",
                    "target_head_source": "human",
                    "status": "verifying",
                }
            )
        )

        # Agent workflow: running head -> stage='work', verifying without new head -> hint!
        task = db.create_task(
            self.conn,
            {
                "task_id": "T-STAGE-A",
                "area_id": "area-py",
                "title": "Agent stage lifecycle",
                "created_by": "human",
            },
        )
        state_machine.assign_task(
            self.conn,
            task["task_id"],
            "coder-a1",
            broker_msg_id=110,
            now=self.base_ts + 1000,
        )
        hb_work = state_machine.record_heartbeat(
            self.conn,
            task["task_id"],
            host_id="host-a1",
            peer_id="coder-a1",
            fork_id="fk-stage-1",
            target_head="aaaaaaa1111111",
            now=self.base_ts + 2000,
        )
        self.assertEqual(hb_work["target_head_stage"], "work")
        self.assertNotIn("target_head_hint", hb_work)

        # Transition into verifying without passing target_head keeps stage='work' and hints.
        verifying = db.transition_task(
            self.conn, task["task_id"], "verifying", actor="coder-a1", is_human=False
        )
        self.assertEqual(verifying["target_head_stage"], "work")
        self.assertTrue(db.needs_target_head_hint(verifying))
        self.assertEqual(verifying["target_head_hint"], db.TARGET_HEAD_HINT)

        # Heartbeat while verifying with same target_head promotes stage='verifying' without audit.
        hb_verify = state_machine.record_heartbeat(
            self.conn,
            task["task_id"],
            host_id="host-a1",
            peer_id="coder-a1",
            fork_id="fk-stage-1",
            target_head="aaaaaaa1111111",
            now=self.base_ts + 3000,
        )
        self.assertEqual(hb_verify["target_head_stage"], "verifying")
        self.assertFalse(db.needs_target_head_hint(hb_verify))
        self.assertNotIn("target_head_hint", hb_verify)
        self.assertEqual(_audit_events(self.conn, task["task_id"], "target_head_updated"), [])

        # transition_task into verifying WITH target_head also sets stage='verifying'.
        task2 = db.create_task(
            self.conn,
            {
                "task_id": "T-STAGE-A2",
                "area_id": "area-py",
                "title": "Direct verifying transition head",
                "created_by": "human",
            },
        )
        state_machine.assign_task(
            self.conn,
            task2["task_id"],
            "coder-a1",
            broker_msg_id=111,
            now=self.base_ts + 4000,
        )
        state_machine.record_heartbeat(
            self.conn,
            task2["task_id"],
            host_id="host-a1",
            peer_id="coder-a1",
            fork_id="fk-stage-2",
            now=self.base_ts + 5000,
        )
        verifying2 = db.transition_task(
            self.conn,
            task2["task_id"],
            "verifying",
            actor="coder-a1",
            is_human=False,
            target_head="bbbbbbb2222222",
            host_id="host-a1",
        )
        self.assertEqual(verifying2["target_head_stage"], "verifying")
        self.assertNotIn("target_head_hint", verifying2)
        self.assertEqual(_audit_events(self.conn, task2["task_id"], "target_head_updated"), [])

    def test_unassigned_agent_heartbeat_skips_link_metadata_with_notice(self) -> None:
        task = db.create_task(
            self.conn,
            {
                "task_id": "T-UNASSIGNED-HB",
                "area_id": "area-py",
                "title": "Unassigned heartbeat",
                "created_by": "human",
            },
        )
        # Task is queued and unassigned; heartbeat must not save fork_id or target_head.
        hb = state_machine.record_heartbeat(
            self.conn,
            task["task_id"],
            host_id="host-a1",
            peer_id="coder-a1",
            fork_id="fk-unassigned-1",
            target_head="deadbeef1234567",
            now=self.base_ts + 1000,
        )
        self.assertIsNone(hb["fork_id"])
        self.assertIsNone(hb["target_head"])
        self.assertIsNone(hb["target_head_stage"])
        self.assertTrue(hb["link_metadata_skipped"])
        self.assertEqual(hb["fork_id_notice"], db.FORK_ID_SKIP_NOTICE)
        self.assertEqual(hb["target_head_notice"], db.TARGET_HEAD_SKIP_NOTICE)

        # Even if task is dispatched without an assignee, unassigned agent cannot attach link metadata.
        db.transition_task(self.conn, task["task_id"], "dispatched", actor="human")
        hb_disp = state_machine.record_heartbeat(
            self.conn,
            task["task_id"],
            host_id="host-a1",
            peer_id="coder-a1",
            fork_id="fk-unassigned-2",
            target_head="deadbeef7654321",
            now=self.base_ts + 2000,
        )
        self.assertEqual(hb_disp["status"], "dispatched")
        self.assertIsNone(hb_disp["fork_id"])
        self.assertIsNone(hb_disp["target_head"])
        self.assertTrue(hb_disp["link_metadata_skipped"])
        self.assertEqual(hb_disp["fork_id_notice"], db.FORK_ID_SKIP_NOTICE)
        self.assertEqual(hb_disp["target_head_notice"], db.TARGET_HEAD_SKIP_NOTICE)

    def test_human_target_head_preserved_on_agent_update_and_requeue(self) -> None:
        task = db.create_task(
            self.conn,
            {
                "task_id": "T-LINK-H",
                "area_id": "area-py",
                "title": "Human head preservation",
                "created_by": "human",
            },
        )
        pinned = db.update_task(
            self.conn,
            task["task_id"],
            {"target_head": "hhhhhhh9999999", "host_id": "console"},
            actor="human",
            is_human=True,
        )
        self.assertEqual(pinned["target_head"], "hhhhhhh9999999")
        self.assertEqual(pinned["target_head_source"], "human")
        self.assertEqual(pinned["target_head_host"], "console")

        state_machine.assign_task(
            self.conn,
            task["task_id"],
            "coder-a1",
            broker_msg_id=102,
            now=self.base_ts + 1000,
        )
        hb = state_machine.record_heartbeat(
            self.conn,
            task["task_id"],
            host_id="host-a1",
            peer_id="coder-a1",
            fork_id="fk-link-h",
            target_head="aaaaaaa1111111",
            now=self.base_ts + 2000,
        )
        self.assertEqual(hb["fork_id"], "fk-link-h")
        self.assertEqual(hb["fork_id_host"], "host-a1")
        self.assertEqual(hb["target_head"], "hhhhhhh9999999")
        self.assertEqual(hb["target_head_source"], "human")
        self.assertNotIn("target_head_hint", hb)

        requeued = db.transition_task(
            self.conn, task["task_id"], "requeued", actor="human"
        )
        self.assertIsNone(requeued["fork_id"])
        self.assertIsNone(requeued["fork_id_host"])
        self.assertIsNone(requeued["fork_id_at"])
        self.assertEqual(requeued["target_head"], "hhhhhhh9999999")
        self.assertEqual(requeued["target_head_source"], "human")
        self.assertEqual(requeued["target_head_host"], "console")

    def test_agent_target_head_cleared_on_requeue_reassignment_and_lease_expiry(self) -> None:
        task = db.create_task(
            self.conn,
            {
                "task_id": "T-LINK-A",
                "area_id": "area-py",
                "title": "Agent head clear rules",
                "created_by": "human",
            },
        )
        state_machine.assign_task(
            self.conn,
            task["task_id"],
            "coder-a1",
            broker_msg_id=103,
            now=self.base_ts + 1000,
        )
        state_machine.record_heartbeat(
            self.conn,
            task["task_id"],
            host_id="host-a1",
            peer_id="coder-a1",
            fork_id="fk-link-a1",
            target_head="1111111aaaaaaa",
            now=self.base_ts + 2000,
        )

        # Requeue clears fork_id metadata and agent target_head metadata.
        requeued = db.transition_task(
            self.conn, task["task_id"], "requeued", actor="teamd"
        )
        for col in (
            "fork_id",
            "fork_id_host",
            "fork_id_at",
            "target_head",
            "target_head_source",
            "target_head_host",
            "target_head_at",
            "target_head_stage",
        ):
            self.assertIsNone(requeued[col])

        # Re-dispatch and reassign to another agent clears fork_id and agent target_head.
        db.transition_task(self.conn, task["task_id"], "queued", actor="teamd")
        state_machine.assign_task(
            self.conn,
            task["task_id"],
            "coder-a1",
            broker_msg_id=104,
            now=self.base_ts + 3000,
        )
        state_machine.record_heartbeat(
            self.conn,
            task["task_id"],
            host_id="host-a1",
            peer_id="coder-a1",
            fork_id="fk-link-a2",
            target_head="2222222bbbbbbb",
            now=self.base_ts + 4000,
        )
        reassigned = db.update_task(
            self.conn,
            task["task_id"],
            {"assignee_id": "coder-a2"},
            actor="human",
            is_human=True,
        )
        for col in (
            "fork_id",
            "fork_id_host",
            "fork_id_at",
            "target_head",
            "target_head_source",
            "target_head_host",
            "target_head_at",
            "target_head_stage",
        ):
            self.assertIsNone(reassigned[col])

        # Lease expiry clears fork_id metadata and agent target_head metadata.
        state_machine.record_heartbeat(
            self.conn,
            task["task_id"],
            host_id="host-a2",
            peer_id="coder-a2",
            fork_id="fk-link-a3",
            target_head="3333333ccccccc",
            now=self.base_ts + 5000,
        )
        events = state_machine.sweep_expired_leases(
            self.conn, now=self.base_ts + 5000 + state_machine.TTL_RUNNING_CODING_MS + 1
        )
        self.assertEqual(len(events), 1)
        expired_task = db.get_task(self.conn, task["task_id"])
        assert expired_task is not None
        for col in (
            "fork_id",
            "fork_id_host",
            "fork_id_at",
            "target_head",
            "target_head_source",
            "target_head_host",
            "target_head_at",
            "target_head_stage",
        ):
            self.assertIsNone(expired_task[col])

    def test_evidence_without_task_id_is_still_refused(self) -> None:
        with self.assertRaises(ValueError) as ctx:
            evidence.ingest_evidence(
                self.conn,
                payload={"fork_id": "fk-missing-task", "verdict": {"decision": "pass"}},
                bearer_token=self.token_a1,
                evidence_dir=self.evidence_dir,
            )
        self.assertIn("task_id is required", str(ctx.exception))


class TargetHeadLinkHttpTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self.root = Path(self._tmpdir.name)
        self.db_path = self.root / "http_link.db"
        self.evidence_dir = self.root / "evidence"
        self.server = create_server(
            db_path=self.db_path,
            host="127.0.0.1",
            port=0,
            seed=False,
            quiet=True,
            evidence_dir=self.evidence_dir,
        )
        self.token_a1 = _seed_minimal(self.server.conn)
        self.host, self.port = self.server.server_address[:2]
        self.base_url = f"http://{self.host}:{self.port}"
        self._thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self._thread.start()

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self._thread.join(timeout=3)
        self._tmpdir.cleanup()

    def _req(
        self,
        method: str,
        path: str,
        body: dict[str, Any] | None = None,
        headers: dict[str, str] | None = None,
    ) -> tuple[int, Any]:
        req_headers = {"Content-Type": "application/json"}
        if headers:
            req_headers.update(headers)
        data = json.dumps(body).encode("utf-8") if body is not None else None
        req = urllib.request.Request(
            self.base_url + path,
            data=data,
            headers=req_headers,
            method=method,
        )
        try:
            with urllib.request.urlopen(req, timeout=5) as resp:
                return resp.status, json.loads(resp.read().decode("utf-8"))
        except urllib.error.HTTPError as err:
            raw = err.read().decode("utf-8")
            return err.code, json.loads(raw) if raw else None

    def test_heartbeat_http_hint_and_evidence_requires_task_id(self) -> None:
        st, created = self._req(
            "POST",
            "/api/tasks",
            {"task_id": "T-HTTP-LINK", "area_id": "area-py", "title": "HTTP link parity"},
            {"Sec-Fetch-Site": "same-origin"},
        )
        self.assertEqual(st, 201)
        st, _ = self._req(
            "POST",
            f"/api/tasks/{created['task_id']}/assign",
            {"assignee_id": "coder-a1", "broker_msg_id": 201},
        )
        self.assertEqual(st, 200)

        # Heartbeat without meaningful target_head returns target_head_hint.
        st, hb = self._req(
            "POST",
            "/heartbeat",
            {
                "task_id": "T-HTTP-LINK",
                "peer_id": "coder-a1",
                "fork_id": "fk-http-1",
                "target_head": "no-code",
            },
            {"Authorization": f"Bearer {self.token_a1}"},
        )
        self.assertEqual(st, 200)
        self.assertEqual(hb["fork_id_host"], "host-a1")
        self.assertIsNotNone(hb["fork_id_at"])
        self.assertEqual(hb["target_head_hint"], db.TARGET_HEAD_HINT)

        # Heartbeat with meaningful target_head stores it and omits hint.
        st, hb2 = self._req(
            "POST",
            "/heartbeat",
            {
                "task_id": "T-HTTP-LINK",
                "peer_id": "coder-a1",
                "fork_id": "fk-http-1",
                "target_head": "abcdef1234567",
            },
            {"Authorization": f"Bearer {self.token_a1}"},
        )
        self.assertEqual(st, 200)
        self.assertEqual(hb2["target_head"], "abcdef1234567")
        self.assertEqual(hb2["target_head_source"], "agent")
        self.assertEqual(hb2["target_head_host"], "host-a1")
        self.assertNotIn("target_head_hint", hb2)

        # Evidence without task_id is still refused over HTTP (400).
        st, err = self._req(
            "POST",
            "/evidence",
            {"fork_id": "fk-http-1", "verdict": {"decision": "pass"}},
            {"Authorization": f"Bearer {self.token_a1}"},
        )
        self.assertEqual(st, 400)
        self.assertIn("task_id is required", err["error"])

    def test_patch_human_target_head_cannot_be_overwritten_by_non_console(self) -> None:
        st, _ = self._req(
            "POST",
            "/api/tasks",
            {"task_id": "T-HTTP-PIN", "area_id": "area-py", "title": "Pin via console"},
            {"Sec-Fetch-Site": "same-origin"},
        )
        self.assertEqual(st, 201)

        # Console (human) sets target_head.
        st, pinned = self._req(
            "PATCH",
            "/api/tasks/T-HTTP-PIN",
            {"target_head": "1234567abcdef", "host_id": "console"},
            {"Sec-Fetch-Site": "same-origin"},
        )
        self.assertEqual(st, 200)
        self.assertEqual(pinned["target_head"], "1234567abcdef")
        self.assertEqual(pinned["target_head_source"], "human")
        self.assertEqual(pinned["target_head_stage"], "work")
        self.assertEqual(_audit_events(self.server.conn, "T-HTTP-PIN", "target_head_updated"), [])

        # Non-console PATCH cannot overwrite human target_head even if body passes is_human=True.
        st, after = self._req(
            "PATCH",
            "/api/tasks/T-HTTP-PIN",
            {"target_head": "deadbeef12345", "is_human": True, "host_id": "host-a1"},
        )
        self.assertEqual(st, 200)
        self.assertEqual(after["target_head"], "1234567abcdef")
        self.assertEqual(after["target_head_source"], "human")


if __name__ == "__main__":
    unittest.main()
