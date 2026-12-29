"""Unit tests for teamd.evidence (6-point verification, disk persistence, risk/blocker threads)."""

from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path
from typing import Any

from teamd import db
from teamd.evidence import (
    EvidenceAuthError,
    authenticate_device,
    hash_token,
    heads_match,
    ingest_evidence,
    list_task_evidence,
    normalize_model_family,
)
from teamd.seed import seed_demo_data
from teamd.state_machine import TTL_RUNNING_CODING_MS, record_heartbeat


class EvidenceVerifierTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self.root = Path(self._tmpdir.name)
        self.db_path = self.root / "teamd_evidence_test.db"
        self.evidence_dir = self.root / "evidence"
        self.conn = db.connect(self.db_path)
        db.init_db(self.conn)
        seed_demo_data(self.conn, force=True)

        # Create a clean task in 'verifying' state assigned to a1-coder (host_id='a1')
        self.task_id = "T-EV-01"
        self.fork_id = "fk_ev_01_current"
        self.target_head = "abcdef1234567890abcdef1234567890abcdef12"
        ts = 1_730_000_000_000
        with db.transaction(self.conn):
            self.conn.execute(
                """
                INSERT INTO tasks (
                    task_id, project_id, milestone_id, area_id, title,
                    priority, assignee_id, status, attempt, fork_id,
                    target_head, branch, reworks, created_by, created_at, updated_at
                ) VALUES (
                    ?, 'peers-bridge', 'M1', 'api', '증거 검증 테스트 과제',
                    'P1', 'a1-coder', 'verifying', 1, ?, ?, 'task/T-EV-01', 0,
                    'human', ?, ?
                )
                """,
                (self.task_id, self.fork_id, self.target_head, ts, ts),
            )

    def tearDown(self) -> None:
        self.conn.close()
        self._tmpdir.cleanup()

    def _make_payload(self, **overrides: Any) -> dict[str, Any]:
        verdict: dict[str, Any] = {
            "schema_version": 1,
            "fork_id": self.fork_id,
            "target_head": self.target_head,
            "decision": "pass",
            "reason": "All checks passed.",
            "findings": [],
            "checked_commands": ["python3 -m unittest discover -s tests -v"],
            "artifacts": ["teamd/evidence.py"],
            "merge_danger": {
                "door": "two-way",
                "blast_radius": "Isolated module addition; easily reversible.",
            },
            "producer_model": "openai/gpt-5.4",
        }
        if "verdict" in overrides:
            verdict_override = overrides.pop("verdict")
            if verdict_override is None:
                verdict = {}
            else:
                verdict.update(verdict_override)

        payload: dict[str, Any] = {
            "schema": 2,
            "task_id": self.task_id,
            "fork_id": self.fork_id,
            "fork_status": "ok",
            "target_head": self.target_head,
            "verdict": verdict,
            "assignee_model": "anthropic/claude-opus-4",
            "reporter_peer_id": "a1-verifier",
            "reported_at": 1_730_000_001_000,
        }
        payload.update(overrides)
        return payload

    def test_normalize_model_family_and_heads_match(self) -> None:
        self.assertEqual(normalize_model_family("anthropic/claude-opus-4"), "claude")
        self.assertEqual(normalize_model_family("google/gemini-2.5-pro"), "gemini")
        self.assertEqual(normalize_model_family("openai/gpt-5.4"), "gpt")
        self.assertEqual(normalize_model_family("zhipu/glm-4"), "glm")
        self.assertEqual(normalize_model_family("deepseek-r1"), "deepseek")
        self.assertEqual(normalize_model_family("qwen2.5-coder"), "qwen")
        self.assertEqual(normalize_model_family("meta/llama-3.3-70b"), "llama")
        self.assertEqual(normalize_model_family("mistral-large"), "mistral")
        self.assertEqual(normalize_model_family("xai/grok-3"), "grok")
        self.assertEqual(normalize_model_family("cognition/devin-v2"), "swe")
        self.assertEqual(normalize_model_family("swe-agent-1.0"), "swe")
        self.assertEqual(normalize_model_family("custom/phi3-mini"), "phi3")
        self.assertIsNone(normalize_model_family(None))
        self.assertIsNone(normalize_model_family("   "))

        self.assertTrue(heads_match(self.target_head, self.target_head))
        self.assertTrue(heads_match("abcdef1", self.target_head))
        self.assertTrue(heads_match(self.target_head, "ABCDEF123"))
        self.assertFalse(heads_match("abcdef", self.target_head))  # < 7 chars
        self.assertFalse(heads_match("1234567", self.target_head))
        self.assertFalse(heads_match(None, self.target_head))

    def test_valid_two_way_pass_and_idempotent_replay(self) -> None:
        payload = self._make_payload()
        res1 = ingest_evidence(
            self.conn,
            payload,
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
            now=1_730_000_002_000,
        )
        self.assertTrue(res1["ok"])
        self.assertFalse(res1["idempotent"])
        self.assertTrue(res1["valid"])
        self.assertEqual(res1["task_status"], "verified")
        self.assertIsNone(res1["auto_thread_id"])

        disk_file = Path(res1["payload_path"])
        self.assertTrue(disk_file.exists())
        self.assertEqual(disk_file.parent.name, self.task_id)
        saved = json.loads(disk_file.read_text(encoding="utf-8"))
        self.assertEqual(saved["task_id"], self.task_id)

        audits = db.list_task_audit(self.conn, self.task_id)
        self.assertEqual(len(audits), 1)
        self.assertEqual(audits[0]["event"], "evidence_verified")

        ev_list = list_task_evidence(self.conn, self.task_id)
        self.assertEqual(len(ev_list), 1)
        self.assertTrue(ev_list[0]["valid"])

        # Idempotent replay should return cached result without duplicating audit
        res2 = ingest_evidence(
            self.conn,
            payload,
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
            now=1_730_000_003_000,
        )
        self.assertTrue(res2["ok"])
        self.assertTrue(res2["idempotent"])
        self.assertEqual(res2["evidence_id"], res1["evidence_id"])
        self.assertEqual(res2["task_status"], "verified")
        self.assertEqual(len(db.list_task_audit(self.conn, self.task_id)), 1)
        self.assertEqual(len(list_task_evidence(self.conn, self.task_id)), 1)

    def test_one_way_pass_auto_opens_risk_needs_human_thread(self) -> None:
        payload = self._make_payload(
            verdict={
                "merge_danger": {
                    "door": "one-way",
                    "blast_radius": "Drops legacy column in production SQLite.",
                }
            }
        )
        res = ingest_evidence(
            self.conn,
            payload,
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
        )
        self.assertTrue(res["ok"])
        self.assertEqual(res["task_status"], "verified")
        self.assertIsNotNone(res["auto_thread_id"])

        thread = db.get_thread_detail(self.conn, res["auto_thread_id"])["thread"]
        self.assertEqual(thread["kind"], "risk")
        self.assertEqual(thread["severity"], "warn")
        self.assertEqual(thread["status"], "needs_human")
        self.assertEqual(thread["area_id"], "api")
        self.assertEqual(thread["task_id"], self.task_id)

    def test_missing_merge_danger_rejected_and_blocks_task(self) -> None:
        payload = self._make_payload()
        del payload["verdict"]["merge_danger"]
        res = ingest_evidence(
            self.conn,
            payload,
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
        )
        self.assertFalse(res["ok"])
        self.assertFalse(res["valid"])
        self.assertEqual(res["reject_reason"], "missing_or_invalid_merge_danger")
        self.assertEqual(res["task_status"], "blocked")
        self.assertIsNotNone(res["auto_thread_id"])

        thread = db.get_thread_detail(self.conn, res["auto_thread_id"])["thread"]
        self.assertEqual(thread["kind"], "blocker")
        self.assertEqual(thread["status"], "needs_human")

    def test_same_model_family_rejected_and_blocks_task(self) -> None:
        payload = self._make_payload(
            assignee_model="anthropic/claude-opus-4",
            verdict={"producer_model": "claude-sonnet-4-5"},
        )
        res = ingest_evidence(
            self.conn,
            payload,
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
        )
        self.assertFalse(res["ok"])
        self.assertFalse(res["valid"])
        self.assertEqual(res["reject_reason"], "same_model_family")
        self.assertEqual(res["task_status"], "blocked")

    def test_phase2_cross_device_verification(self) -> None:
        # Same host_id ('a1') as assignee ('a1-coder') must fail when require_cross_device=True
        same_host_payload = self._make_payload(idempotency_key="idem-same-host")
        res_fail = ingest_evidence(
            self.conn,
            same_host_payload,
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
            require_cross_device=True,
        )
        self.assertFalse(res_fail["ok"])
        self.assertFalse(res_fail["valid"])
        self.assertEqual(res_fail["reject_reason"], "same_device_verifier")
        self.assertEqual(res_fail["task_status"], "blocked")

        # Reset task back to verifying and submit from a different device ('mac')
        with db.transaction(self.conn):
            self.conn.execute(
                "UPDATE tasks SET status = 'verifying' WHERE task_id = ?",
                (self.task_id,),
            )
        diff_host_payload = self._make_payload(
            idempotency_key="idem-diff-host",
            reporter_peer_id="mac-verifier",
        )
        res_ok = ingest_evidence(
            self.conn,
            diff_host_payload,
            bearer_token="dev-token-mac-demo",
            evidence_dir=self.evidence_dir,
            require_cross_device=True,
        )
        self.assertTrue(res_ok["ok"])
        self.assertTrue(res_ok["valid"])
        self.assertEqual(res_ok["task_status"], "verified")

    def test_rework_once_stays_running_then_twice_blocks_with_findings(self) -> None:
        p1 = self._make_payload(
            idempotency_key="rework-1",
            verdict={
                "decision": "rework",
                "reason": "Missing edge case test.",
                "findings": ["Add null check in parser"],
            },
        )
        r1 = ingest_evidence(
            self.conn,
            p1,
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
        )
        self.assertTrue(r1["ok"])
        self.assertEqual(r1["task_status"], "running")
        self.assertEqual(r1["reworks"], 1)
        self.assertIsNone(r1["auto_thread_id"])

        audits1 = db.list_task_audit(self.conn, self.task_id)
        self.assertEqual(audits1[-1]["event"], "rework")

        p2 = self._make_payload(
            idempotency_key="rework-2",
            verdict={
                "decision": "rework",
                "reason": "Still failing boundary check.",
                "findings": ["Handle empty payload"],
            },
        )
        r2 = ingest_evidence(
            self.conn,
            p2,
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
        )
        self.assertTrue(r2["ok"])
        self.assertEqual(r2["task_status"], "blocked")
        self.assertEqual(r2["reworks"], 2)
        self.assertIsNotNone(r2["auto_thread_id"])

        detail = db.get_thread_detail(self.conn, r2["auto_thread_id"])
        self.assertEqual(detail["thread"]["kind"], "blocker")
        self.assertEqual(detail["thread"]["status"], "needs_human")
        self.assertIn("Handle empty payload", detail["comments"][0]["body"])

    def test_fail_and_human_decisions_block_immediately(self) -> None:
        payload = self._make_payload(
            verdict={
                "decision": "fail",
                "reason": "Security regression detected.",
                "findings": ["SQL injection vector"],
            }
        )
        res = ingest_evidence(
            self.conn,
            payload,
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
        )
        self.assertTrue(res["ok"])
        self.assertEqual(res["task_status"], "blocked")
        self.assertIsNotNone(res["auto_thread_id"])

    def test_late_evidence_for_old_fork_id_preserves_task_state(self) -> None:
        with db.transaction(self.conn):
            self.conn.execute(
                "UPDATE tasks SET status = 'running' WHERE task_id = ?",
                (self.task_id,),
            )
        stale_payload = self._make_payload(
            fork_id="fk_old_reassigned",
            verdict={"fork_id": "fk_old_reassigned"},
        )
        res = ingest_evidence(
            self.conn,
            stale_payload,
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
        )
        self.assertFalse(res["ok"])
        self.assertTrue(res["late"])
        self.assertFalse(res["valid"])
        self.assertEqual(res["reject_reason"], "late_evidence")
        self.assertEqual(res["task_status"], "running")

        task = db.get_task(self.conn, self.task_id)
        assert task is not None
        self.assertEqual(task["status"], "running")
        self.assertEqual(task["fork_id"], self.fork_id)

        audits = db.list_task_audit(self.conn, self.task_id)
        self.assertEqual(audits[-1]["event"], "late_evidence")

    def test_requeued_task_accepts_evidence_of_its_next_run(self) -> None:
        def submit(fork_id: str, decision: str) -> dict[str, Any]:
            return ingest_evidence(
                self.conn,
                self._make_payload(
                    fork_id=fork_id, verdict={"fork_id": fork_id, "decision": decision}
                ),
                bearer_token="dev-token-a1-demo",
                evidence_dir=self.evidence_dir,
            )

        self.assertEqual(submit(self.fork_id, "fail")["task_status"], "blocked")

        # A person puts the task back in the queue, and the next run starts.
        queued = db.transition_task(self.conn, self.task_id, "queued")
        self.assertIsNone(queued["fork_id"])
        audits = db.list_task_audit(self.conn, self.task_id)
        self.assertEqual(audits[-1]["detail"]["previous_fork_id"], self.fork_id)
        db.transition_task(self.conn, self.task_id, "dispatched")
        beat = record_heartbeat(
            self.conn, self.task_id, "a1", "a1-coder", fork_id="fk_second"
        )
        self.assertEqual(beat["fork_id"], "fk_second")

        self.assertEqual(submit(self.fork_id, "pass")["reject_reason"], "late_evidence")
        db.transition_task(self.conn, self.task_id, "verifying")
        self.assertEqual(submit("fk_second", "pass")["task_status"], "verified")

    def test_restarted_blocked_task_accepts_evidence_of_its_next_run(self) -> None:
        ingest_evidence(
            self.conn,
            self._make_payload(verdict={"decision": "fail"}),
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
        )
        # A person who overrules the verdict keeps the run, a new start does not.
        overruled = db.transition_task(self.conn, self.task_id, "verifying")
        self.assertEqual(overruled["fork_id"], self.fork_id)
        db.transition_task(self.conn, self.task_id, "blocked")
        self.assertIsNone(db.transition_task(self.conn, self.task_id, "running")["fork_id"])

    def test_same_verdict_for_another_task_is_not_a_replay(self) -> None:
        with db.transaction(self.conn):
            self.conn.execute(
                "INSERT INTO tasks (task_id, project_id, milestone_id, area_id, title, status,"
                " created_by, created_at, updated_at) VALUES"
                " ('T-EV-02', 'peers-bridge', 'M1', 'api', 'second', 'verifying', 'human', 1, 1)"
            )
        for task_id in (self.task_id, "T-EV-02"):
            with self.subTest(task_id=task_id):
                first, replay = (
                    ingest_evidence(
                        self.conn,
                        self._make_payload(task_id=task_id),
                        bearer_token="dev-token-a1-demo",
                        evidence_dir=self.evidence_dir,
                    )
                    for _ in range(2)
                )
                self.assertEqual(first["task_id"], task_id)
                self.assertFalse(first["idempotent"])
                self.assertEqual(first["task_status"], "verified")
                self.assertTrue(replay["idempotent"])
                self.assertEqual(replay["evidence_id"], first["evidence_id"])

    def test_evidence_for_closed_task_is_archived_without_reopening_it(self) -> None:
        for status in ("done", "cancelled", "human_closed"):
            for decision in ("pass", "rework", "fail"):
                with self.subTest(status=status, decision=decision):
                    db.transition_task(self.conn, self.task_id, status)
                    res = ingest_evidence(
                        self.conn,
                        self._make_payload(
                            idempotency_key=f"closed:{status}:{decision}",
                            verdict={"decision": decision},
                        ),
                        bearer_token="dev-token-a1-demo",
                        evidence_dir=self.evidence_dir,
                    )
                    self.assertTrue(res["late"])
                    self.assertEqual(res["reject_reason"], "late_evidence")
                    self.assertEqual(res["task_status"], status)

                    task = db.get_task(self.conn, self.task_id)
                    assert task is not None
                    self.assertEqual(task["status"], status)
                    self.assertEqual(task["reworks"], 0)
                    audit = db.list_task_audit(self.conn, self.task_id)[-1]
                    self.assertEqual(audit["event"], "late_evidence")
        self.assertEqual(len(list_task_evidence(self.conn, self.task_id)), 9)

    def test_rework_verdict_starts_a_fresh_running_lease(self) -> None:
        now = 1_730_000_002_000
        with db.transaction(self.conn):
            self.conn.execute(
                "UPDATE tasks SET lease_until = ? WHERE task_id = ?",
                (now + 1, self.task_id),
            )
        ingest_evidence(
            self.conn,
            self._make_payload(verdict={"decision": "rework"}),
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
            now=now,
        )
        task = db.get_task(self.conn, self.task_id)
        assert task is not None
        self.assertEqual(task["status"], "running")
        self.assertEqual(task["lease_until"], now + TTL_RUNNING_CODING_MS)

    def test_invalid_revoked_token_and_host_mismatch_raise_auth_error(self) -> None:
        payload = self._make_payload()

        with self.assertRaises(EvidenceAuthError) as ctx1:
            ingest_evidence(
                self.conn,
                payload,
                bearer_token="wrong-token",
                evidence_dir=self.evidence_dir,
            )
        self.assertEqual(ctx1.exception.status_code, 401)

        # Revoke a1 device
        with db.transaction(self.conn):
            self.conn.execute(
                "UPDATE devices SET status = 'revoked' WHERE host_id = 'a1'"
            )
        self.assertIsNone(authenticate_device(self.conn, "dev-token-a1-demo"))
        with self.assertRaises(EvidenceAuthError) as ctx2:
            ingest_evidence(
                self.conn,
                payload,
                bearer_token="dev-token-a1-demo",
                evidence_dir=self.evidence_dir,
            )
        self.assertEqual(ctx2.exception.status_code, 401)

        # Host mismatch with active mac token
        mismatch_payload = self._make_payload(reporter_host_id="a1")
        with self.assertRaises(EvidenceAuthError) as ctx3:
            ingest_evidence(
                self.conn,
                mismatch_payload,
                bearer_token="dev-token-mac-demo",
                evidence_dir=self.evidence_dir,
            )
        self.assertEqual(ctx3.exception.status_code, 403)

    def test_target_head_mismatch_and_empty_pass_evidence(self) -> None:
        bad_head_payload = self._make_payload(
            idempotency_key="bad-head",
            target_head="deadbeefdeadbeef",
            verdict={"target_head": "deadbeefdeadbeef"},
        )
        r1 = ingest_evidence(
            self.conn,
            bad_head_payload,
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
        )
        self.assertFalse(r1["valid"])
        self.assertEqual(r1["reject_reason"], "target_head_mismatch")
        self.assertEqual(r1["task_status"], "verifying")
        self.assertIsNone(r1["auto_thread_id"])
        self.assertEqual(
            r1["message"],
            f"넘긴 커밋은 {self.target_head}인데 deadbeefdeadbeef를 확인했어요. "
            f"{self.target_head}를 확인하거나, 맡은 에이전트에게 새 커밋을 target_head로 알려 달라고 하세요.",
        )

        empty_cmds_payload = self._make_payload(
            idempotency_key="empty-cmds",
            verdict={"checked_commands": []},
        )
        r2 = ingest_evidence(
            self.conn,
            empty_cmds_payload,
            bearer_token="dev-token-a1-demo",
            evidence_dir=self.evidence_dir,
        )
        self.assertFalse(r2["valid"])
        self.assertEqual(r2["reject_reason"], "missing_pass_evidence")
        self.assertEqual(r2["task_status"], "blocked")

    def test_returned_claim_and_named_assignee_require_active_claim(self) -> None:
        from teamd.db import ConflictError

        # Author creates a task naming another device as assignee without an active claim.
        with db.transaction(self.conn):
            self.conn.execute(
                "INSERT INTO tasks (task_id, project_id, milestone_id, area_id, title, status,"
                " created_by, assignee_id, created_at, updated_at) VALUES"
                " ('T-NAMED', 'peers-bridge', 'M1', 'api', 'named', 'queued', 'a1', 'mac-coder', 1, 1)"
            )
            self.conn.execute(
                "INSERT OR IGNORE INTO devices (host_id, display_name, token_hash, status, created_at)"
                " VALUES ('mac-coder', 'mac-coder', 'hash-mac-coder', 'active', 1)"
            )
            self.conn.execute(
                "INSERT OR IGNORE INTO members (peer_id, host_id, agent_id, display_name, created_at)"
                " VALUES ('mac-coder', 'mac-coder', 'mac-coder', 'mac-coder', 1)"
            )
        with self.assertRaises(ConflictError):
            ingest_evidence(
                self.conn,
                self._make_payload(task_id="T-NAMED", idempotency_key="named-self"),
                bearer_token="dev-token-a1-demo",
                evidence_dir=self.evidence_dir,
            )

        # Claim then return to queued: prior claim must not act as active worker.
        record_heartbeat(
            self.conn, "T-NAMED", "mac-coder", "mac-coder", phase="claimed"
        )
        db.transition_task(self.conn, "T-NAMED", "queued")
        with self.assertRaises(ConflictError):
            ingest_evidence(
                self.conn,
                self._make_payload(task_id="T-NAMED", idempotency_key="returned-q"),
                bearer_token="dev-token-a1-demo",
                evidence_dir=self.evidence_dir,
            )
        db.transition_task(self.conn, "T-NAMED", "verifying")
        with self.assertRaises(ConflictError):
            ingest_evidence(
                self.conn,
                self._make_payload(task_id="T-NAMED", idempotency_key="returned-v"),
                bearer_token="dev-token-a1-demo",
                evidence_dir=self.evidence_dir,
            )


if __name__ == "__main__":
    unittest.main()
