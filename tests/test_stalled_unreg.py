"""Tests for v0.2.5 Item 1: unregister release, stalled_assignment, and requeue clearing."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from teamd import db
from teamd.evidence import hash_token, ingest_evidence
from teamd.seed import seed_demo_data


def _add_device_and_member(
    conn,
    host_id: str,
    member_id: str,
    display_name: str,
    last_seen_at: int | None,
    person_id: str | None = None,
) -> str:
    raw_token = f"tok-{host_id}"
    token_hash = hash_token(raw_token)
    now = db.now_ms()
    cols = {r["name"] for r in conn.execute("PRAGMA table_info(devices)").fetchall()}
    with db.transaction(conn):
        if "person_id" in cols:
            conn.execute(
                """
                INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at, person_id)
                VALUES (?, ?, ?, 'active', ?, ?, ?)
                """,
                (host_id, display_name, token_hash, last_seen_at, now, person_id),
            )
        else:
            conn.execute(
                """
                INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at)
                VALUES (?, ?, ?, 'active', ?, ?)
                """,
                (host_id, display_name, token_hash, last_seen_at, now),
            )
        conn.execute(
            """
            INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
            VALUES (?, ?, ?, ?, 'coder', '[]', 1, 1, ?)
            """,
            (member_id, host_id, member_id, display_name, now),
        )
    return raw_token


class TestStalledAndUnregister(unittest.TestCase):
    def setUp(self) -> None:
        self.tmpdir = tempfile.TemporaryDirectory()
        self.evidence_dir = Path(self.tmpdir.name) / "evidence"
        self.evidence_dir.mkdir(parents=True, exist_ok=True)
        self.conn = db.connect(":memory:")
        db.init_db(self.conn)
        seed_demo_data(self.conn, False)
        # Ensure devices.person_id exists to exercise invited-member path too.
        dev_cols = {
            r["name"] for r in self.conn.execute("PRAGMA table_info(devices)").fetchall()
        }
        if "person_id" not in dev_cols:
            self.conn.execute("ALTER TABLE devices ADD COLUMN person_id TEXT")

    def tearDown(self) -> None:
        self.conn.close()
        self.tmpdir.cleanup()

    def _make_task(
        self,
        title: str,
        status: str = "queued",
        assignee: str | None = None,
        depends_on: list[str] | None = None,
    ) -> str:
        task = db.create_task(
            self.conn,
            {
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": title,
                "assignee_id": assignee,
                "depends_on": depends_on or [],
            },
        )
        tid = task["task_id"]
        if status != "queued":
            with db.transaction(self.conn):
                self.conn.execute(
                    "UPDATE tasks SET status = ?, assignee_id = ? WHERE task_id = ?",
                    (status, assignee, tid),
                )
        return tid

    def _assert_release_matrix(self, host_id: str, member_id: str) -> None:
        t_queued = self._make_task("queued", "queued", member_id)
        t_requeued = self._make_task("requeued", "requeued", member_id)
        t_dispatched = self._make_task("dispatched", "dispatched", member_id)
        t_accepted = self._make_task("accepted", "accepted", member_id)
        t_running = self._make_task("running", "running", member_id)
        t_blocked = self._make_task("blocked", "blocked", member_id)
        t_verifying = self._make_task("verifying", "verifying", member_id)
        t_verified = self._make_task("verified", "verified", member_id)
        t_done = self._make_task("done", "done", member_id)
        t_cancelled = self._make_task("cancelled", "cancelled", member_id)

        with db.transaction(self.conn):
            self.conn.execute(
                """
                INSERT INTO task_audit (task_id, at, actor, event, detail)
                VALUES (?, ?, ?, 'heartbeat', ?)
                """,
                (
                    t_running,
                    db.now_ms(),
                    member_id,
                    json.dumps({"host_id": host_id, "phase": "claimed", "via": "mcp"}),
                ),
            )

        res = db.unregister_device(self.conn, host_id, purge=False)
        self.assertTrue(res["ok"])
        self.assertEqual(res["status"], "revoked")

        for tid, expected_status in (
            (t_queued, "queued"),
            (t_requeued, "requeued"),
            (t_blocked, "blocked"),
        ):
            row = db.get_task(self.conn, tid)
            assert row is not None
            self.assertEqual(row["status"], expected_status)
            self.assertIsNone(row["assignee_id"])
            audits = db.list_task_audit(self.conn, tid)
            self.assertTrue(
                any(
                    a["event"] == "computer_disconnected"
                    and a["detail"].get("previous_assignee_id") == member_id
                    and a["detail"].get("host_id") == host_id
                    for a in audits
                ),
                f"missing computer_disconnected audit for {tid}: {audits}",
            )

        for tid in (t_dispatched, t_accepted, t_running):
            row = db.get_task(self.conn, tid)
            assert row is not None
            self.assertEqual(row["status"], "queued")
            self.assertIsNone(row["assignee_id"])
            audits = db.list_task_audit(self.conn, tid)
            self.assertTrue(
                any(
                    a["event"] == "computer_disconnected"
                    and a["detail"].get("previous_assignee_id") == member_id
                    and a["detail"].get("to") == "queued"
                    for a in audits
                ),
                f"missing computer_disconnected audit for {tid}: {audits}",
            )

        run_audits = db.list_task_audit(self.conn, t_running)
        self.assertTrue(
            any(
                a["event"] == "heartbeat"
                and a["detail"].get("phase") == "claimed"
                and a["detail"].get("host_id") == host_id
                for a in run_audits
            )
        )

        for tid, expected_status in (
            (t_verifying, "verifying"),
            (t_verified, "verified"),
            (t_done, "done"),
            (t_cancelled, "cancelled"),
        ):
            row = db.get_task(self.conn, tid)
            assert row is not None
            self.assertEqual(row["status"], expected_status)
            self.assertEqual(row["assignee_id"], member_id)

    def test_unregister_owner_device_releases_tasks_and_audits(self) -> None:
        _add_device_and_member(self.conn, "owner-mac", "owner-mac", "Owner Mac", 100)
        self._assert_release_matrix("owner-mac", "owner-mac")

    def test_unregister_invited_member_device_releases_tasks_and_audits(self) -> None:
        _add_device_and_member(
            self.conn,
            "member-mac",
            "member-mac:coder",
            "Minji Mac",
            100,
            person_id="person-minji",
        )
        self._assert_release_matrix("member-mac", "member-mac:coder")

    def test_stalled_assignment_threshold_deps_presence_and_dedup(self) -> None:
        now = 10_000_000_000
        minute = 60_000
        _add_device_and_member(
            self.conn, "silent-host", "silent-peer", "Claude Silent", now - 120 * minute
        )
        _add_device_and_member(
            self.conn, "never-host", "never-peer", "Codex Never", None
        )
        _add_device_and_member(
            self.conn, "recent-host", "recent-peer", "Recent Silent", now - 20 * minute
        )
        _add_device_and_member(
            self.conn, "online-host", "online-peer", "Gemini Online", now - 10_000
        )

        t_59 = self._make_task("59m ago", "queued", "silent-peer")
        t_61 = self._make_task("61m ago", "requeued", "silent-peer")
        t_recent = self._make_task("seen 20m ago", "queued", "recent-peer")
        t_never = self._make_task("never seen", "queued", "never-peer")
        dep = self._make_task("unfinished dep", "running", "online-peer")
        t_dep = self._make_task("blocked by dep", "queued", "silent-peer", [dep])
        t_human = db.create_task(
            self.conn,
            {
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "human task",
                "assignee_kind": "human",
                "assignee_person_id": "owner",
            },
        )["task_id"]

        with db.transaction(self.conn):
            for tid, ts in (
                (t_59, now - 59 * minute),
                (t_61, now - 61 * minute),
                (t_recent, now - 120 * minute),
                (t_never, now - 61 * minute),
                (t_dep, now - 61 * minute),
                (t_human, now - 120 * minute),
            ):
                self.conn.execute(
                    "UPDATE tasks SET created_at = ?, updated_at = ? WHERE task_id = ?",
                    (ts, ts, tid),
                )
                self.conn.execute("DELETE FROM task_audit WHERE task_id = ?", (tid,))
            self.conn.execute(
                "INSERT INTO task_audit (task_id, at, actor, event, detail) VALUES (?, ?, 'human', 'assigned', ?)",
                (t_59, now - db.STALLED_ASSIGNMENT_MS + minute, json.dumps({"assignee_id": "silent-peer"})),
            )
            self.conn.execute(
                "INSERT INTO task_audit (task_id, at, actor, event, detail) VALUES (?, ?, 'human', 'assigned', ?)",
                (t_61, now - db.STALLED_ASSIGNMENT_MS - minute, json.dumps({"assignee_id": "silent-peer"})),
            )

        inbox = db.list_inbox(self.conn, project_id="peers-bridge", now=now)
        stalled = [i for i in inbox if i["kind"] == "stalled_assignment"]
        stalled_ids = [i["task_id"] for i in stalled]
        self.assertIn(t_61, stalled_ids)
        self.assertIn(t_never, stalled_ids)
        self.assertNotIn(t_59, stalled_ids)
        self.assertNotIn(t_recent, stalled_ids)
        self.assertNotIn(t_dep, stalled_ids)
        self.assertNotIn(t_human, stalled_ids)
        self.assertEqual(len(stalled), 2)

        row_61 = next(i for i in stalled if i["task_id"] == t_61)
        self.assertEqual(row_61["title"], "Claude Silent에게 맡긴 할일이 시작되지 않았어요")

        # Complete dep -> t_dep appears; start t_61 -> disappears; return never-host -> disappears.
        with db.transaction(self.conn):
            self.conn.execute("UPDATE tasks SET status = 'done' WHERE task_id = ?", (dep,))
            self.conn.execute("UPDATE tasks SET status = 'running' WHERE task_id = ?", (t_61,))
            self.conn.execute(
                "UPDATE devices SET last_seen_at = ? WHERE host_id = 'never-host'",
                (now - 5_000,),
            )
        inbox_after = db.list_inbox(self.conn, project_id="peers-bridge", now=now)
        stalled_after = [
            i["task_id"] for i in inbox_after if i["kind"] == "stalled_assignment"
        ]
        self.assertEqual(stalled_after, [t_dep])

    def test_transition_to_queued_clears_agent_keeps_human_and_blocks_self_approval(self) -> None:
        tok_a = _add_device_and_member(
            self.conn, "agent-a", "agent-a", "Agent A", db.now_ms()
        )
        _add_device_and_member(self.conn, "agent-b", "agent-b", "Agent B", db.now_ms())

        t_q = self._make_task("run to queued", "running", "agent-a")
        with db.transaction(self.conn):
            self.conn.execute(
                """
                INSERT INTO task_audit (task_id, at, actor, event, detail)
                VALUES (?, ?, 'agent-a', 'heartbeat', ?)
                """,
                (t_q, db.now_ms(), json.dumps({"host_id": "agent-a", "phase": "claimed"})),
            )
        after_q = db.transition_task(self.conn, t_q, "queued", actor="human")
        self.assertEqual(after_q["status"], "queued")
        self.assertIsNone(after_q["assignee_id"])
        q_audits = db.list_task_audit(self.conn, t_q)
        self.assertTrue(
            any(
                a["event"] == "transition"
                and a["detail"].get("to") == "queued"
                and a["detail"].get("previous_assignee_id") == "agent-a"
                and a["detail"].get("assignee_id") is None
                for a in q_audits
            )
        )

        # Original worker still gets ConflictError (409) when trying to pass its own task.
        db.transition_task(self.conn, t_q, "verifying", actor="human")
        with self.assertRaises(db.ConflictError):
            ingest_evidence(
                self.conn,
                {
                    "task_id": t_q,
                    "fork_id": "fk-self",
                    "coder_model": "anthropic/claude",
                    "verdict": {
                        "target_head": "abc123",
                        "decision": "pass",
                        "producer_model": "google/gemini",
                        "checked_commands": ["pytest"],
                        "artifacts": ["log.txt"],
                        "merge_danger": {"door": "two-way", "blast_radius": "low"},
                    },
                },
                bearer_token=tok_a,
                evidence_dir=self.evidence_dir,
            )

        # Requeued clears agent assignee too.
        t_rq = self._make_task("run to requeued", "running", "agent-a")
        after_rq = db.transition_task(self.conn, t_rq, "requeued", actor="human")
        self.assertEqual(after_rq["status"], "requeued")
        self.assertIsNone(after_rq["assignee_id"])

        # Explicit new assignee overrides clearing.
        t_exp = self._make_task("explicit reassign", "running", "agent-a")
        after_exp = db.transition_task(
            self.conn, t_exp, "queued", actor="human", assignee_id="agent-b"
        )
        self.assertEqual(after_exp["assignee_id"], "agent-b")

        # Human assignee is preserved on queued / requeued.
        t_human = db.create_task(
            self.conn,
            {
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "human assigned",
                "assignee_kind": "human",
                "assignee_person_id": "owner",
            },
        )["task_id"]
        db.transition_task(self.conn, t_human, "running", actor="human")
        h_q = db.transition_task(self.conn, t_human, "queued", actor="human")
        self.assertEqual(h_q["assignee_kind"], "human")
        self.assertEqual(h_q["assignee_person_id"], "owner")
        h_rq = db.transition_task(self.conn, t_human, "requeued", actor="human")
        self.assertEqual(h_rq["assignee_kind"], "human")
        self.assertEqual(h_rq["assignee_person_id"], "owner")


if __name__ == "__main__":
    unittest.main()
