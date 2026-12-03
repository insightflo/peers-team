"""Unit tests for teamd/inflight.py timeline engine."""

from __future__ import annotations

import http.client
import json
import sqlite3
import tempfile
import threading
import unittest
from pathlib import Path

from teamd import db
from teamd.inflight import INFLIGHT_SECTIONS, SHIPPING_WINDOW_MS, build_inflight_board
from teamd.seed import seed_demo_data
from teamd.server import create_server


MIN_MS = 60 * 1000
HOUR_MS = 60 * MIN_MS


class InflightBoardTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmpdir = tempfile.TemporaryDirectory()
        self.db_path = Path(self.tmpdir.name) / "test.db"
        self.conn = db.connect(self.db_path)
        db.init_db(self.conn)

    def tearDown(self) -> None:
        self.conn.close()
        self.tmpdir.cleanup()

    def _find_item(self, board: dict, task_id: str) -> dict:
        for sec in board["sections"]:
            for item in sec["items"]:
                if item["id"] == task_id:
                    return item
        raise AssertionError(f"Task {task_id} not found in inflight board")

    def test_seed_data_board_sections_summary_and_need_you(self) -> None:
        seed_demo_data(self.conn, force=True)
        now = db.now_ms() + 1000
        board = build_inflight_board(self.conn, project_id="peers-bridge", now=now)

        section_keys = [s["key"] for s in board["sections"]]
        self.assertEqual(section_keys, [k for k, _ in INFLIGHT_SECTIONS])
        self.assertEqual(
            section_keys,
            [
                "shipping",
                "merge_queue",
                "ready_review",
                "verifying",
                "failing",
                "agent_working",
                "shipped",
            ],
        )

        # In seed data:
        # T-01, T-02 -> shipped (done + merge_sha > 30m ago)
        # T-03 -> merge_queue (verified, shared passing/clean/no violation)
        # T-04 -> failing (blocked)
        # T-05 -> verifying
        # T-06 -> failing (running, but web area has ci_status='failing', area_violation=1, dirty)
        # T-07, T-08 -> queued without pr_number, excluded
        by_key = {s["key"]: s for s in board["sections"]}
        self.assertEqual([i["id"] for i in by_key["shipped"]["items"]], ["T-01", "T-02"])
        self.assertEqual([i["id"] for i in by_key["merge_queue"]["items"]], ["T-03"])
        self.assertEqual([i["id"] for i in by_key["verifying"]["items"]], ["T-05"])
        self.assertEqual([i["id"] for i in by_key["failing"]["items"]], ["T-04", "T-06"])
        self.assertEqual(by_key["shipping"]["count"], 0)
        self.assertEqual(by_key["ready_review"]["count"], 0)
        self.assertEqual(by_key["agent_working"]["count"], 0)

        summary = board["summary"]
        self.assertEqual(summary["need_you_count"], 2)
        self.assertEqual(
            summary["need_you_breakdown"],
            {"to_approve": 0, "review_risk": 0, "failing": 2},
        )
        self.assertEqual(summary["landed_count"], 2)
        self.assertEqual(summary["now_ms"], now)
        self.assertLess(summary["range"]["min_ms"], summary["range"]["max_ms"])
        self.assertEqual(sum(summary["time_breakdown_pct"].values()), 100)

        # T-03 in merge_queue is fastest to live (23m vs T-05 verifying 28m)
        self.assertIsNotNone(summary["next_live"])
        self.assertEqual(summary["next_live"]["task_id"], "T-03")
        self.assertEqual(summary["next_live"]["pr_number"], 41)

        # Stack info on T-05 (area=api, merge_order=['shared'])
        t05 = self._find_item(board, "T-05")
        self.assertEqual(t05["stack"]["group_id"], "shared")
        self.assertEqual(t05["stack"]["position"], 2)
        self.assertEqual(t05["stack"]["total"], 3)
        self.assertEqual(t05["stack"]["blocked_by_areas"], ["shared"])

    def test_verified_one_way_risk_goes_to_ready_review_with_need_you(self) -> None:
        seed_demo_data(self.conn, force=True)
        now = db.now_ms()
        # Insert valid one-way evidence for T-03 (which is verified + passing/clean)
        self.conn.execute(
            """
            INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status,
                target_head, decision, producer_model, merge_danger_door,
                merge_danger_rad, reporter_host_id, reporter_peer_id,
                verdict_sha256, payload_path, valid, reject_reason,
                reported_at, received_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            (
                "EV-03",
                "idem-ev-03",
                "T-03",
                "fk_shared_03",
                "pass",
                "aabbccddeeff00112233445566778899aabbccdd",
                "pass",
                "claude-sonnet",
                "one-way",
                "high",
                "mac",
                "mac-verifier",
                "0" * 64,
                "/tmp/ev03.json",
                1,
                None,
                now - 5 * MIN_MS,
                now - 4 * MIN_MS,
            ),
        )
        self.conn.commit()

        board = build_inflight_board(self.conn, project_id="peers-bridge", now=now)
        t03 = self._find_item(board, "T-03")
        self.assertEqual(t03["section"], "ready_review")
        self.assertTrue(t03["need_you"])
        self.assertEqual(t03["need_you_reason"], "one-way 리스크 확인")
        self.assertEqual(t03["merge_danger_door"], "one-way")
        self.assertEqual(board["summary"]["need_you_breakdown"]["review_risk"], 1)

    def test_area_violation_and_blocked_classify_as_failing_with_need_you(self) -> None:
        seed_demo_data(self.conn, force=True)
        now = db.now_ms()
        board = build_inflight_board(self.conn, project_id="peers-bridge", now=now)

        t04 = self._find_item(board, "T-04")
        self.assertEqual(t04["section"], "failing")
        self.assertTrue(t04["need_you"])
        self.assertEqual(t04["need_you_reason"], "CI/검증 실패 — 수정 담당자 없음")

        t06 = self._find_item(board, "T-06")
        self.assertEqual(t06["section"], "failing")
        self.assertTrue(t06["need_you"])
        self.assertEqual(t06["area_violation"], 1)
        self.assertEqual(t06["need_you_reason"], "영역 위반(shared 분리)")

    def test_done_with_merge_sha_transitions_shipping_to_shipped(self) -> None:
        seed_demo_data(self.conn, force=True)
        now = db.now_ms()
        # Move T-03 to done with merge_sha at `now - 10m` -> shipping
        merge_time = now - 10 * MIN_MS
        self.conn.execute(
            "UPDATE tasks SET status = 'done', merge_sha = 'deadbeef1', updated_at = ? WHERE task_id = 'T-03'",
            (merge_time,),
        )
        self.conn.execute(
            """
            INSERT INTO task_audit (task_id, at, actor, event, detail)
            VALUES (?, ?, 'teamd', 'transition', ?)
            """,
            ("T-03", merge_time, json.dumps({"from": "verified", "to": "done", "merge_sha": "deadbeef1"})),
        )
        self.conn.commit()

        board_shipping = build_inflight_board(self.conn, project_id="peers-bridge", now=now)
        t03_shipping = self._find_item(board_shipping, "T-03")
        self.assertEqual(t03_shipping["section"], "shipping")
        self.assertFalse(t03_shipping["need_you"])
        self.assertIsNotNone(t03_shipping["forecast_live_in_min"])

        # Advance `now` past SHIPPING_WINDOW_MS (30m) -> shipped
        later = merge_time + SHIPPING_WINDOW_MS + 60_000
        board_shipped = build_inflight_board(self.conn, project_id="peers-bridge", now=later)
        t03_shipped = self._find_item(board_shipped, "T-03")
        self.assertEqual(t03_shipped["section"], "shipped")
        self.assertIsNone(t03_shipped["forecast_live_in_min"])

    def test_rail_actual_and_forecast_and_path_to_production(self) -> None:
        seed_demo_data(self.conn, force=True)
        now = db.now_ms()
        board = build_inflight_board(self.conn, project_id="peers-bridge", now=now)

        t05 = self._find_item(board, "T-05")
        rail = t05["rail"]
        actual = [s for s in rail if not s["forecast"]]
        forecast = [s for s in rail if s["forecast"]]
        self.assertGreaterEqual(len(actual), 1)
        self.assertGreaterEqual(len(forecast), 1)
        self.assertTrue(all(s["end_ms"] <= now for s in actual))
        self.assertTrue(all(s["start_ms"] >= now for s in forecast))

        steps = t05["path_to_production"]
        self.assertEqual(
            [s["step"] for s in steps],
            [
                "agent_exec",
                "pr_checks",
                "verifier_pass",
                "human_review",
                "merge_train",
                "live_deploy",
            ],
        )
        step_map = {s["step"]: s["state"] for s in steps}
        self.assertEqual(step_map["agent_exec"], "done")
        self.assertEqual(step_map["verifier_pass"], "active")
        self.assertEqual(step_map["live_deploy"], "pending")
        self.assertLessEqual(len(t05["recent_events"]), 5)

    def test_project_id_filtering(self) -> None:
        seed_demo_data(self.conn, force=True)
        now = db.now_ms()
        # Create a second project, area, and active task
        self.conn.execute(
            "INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at) VALUES (?, ?, 'main', 1, 20, ?)",
            ("other-proj", "insightflo/other-proj", now - HOUR_MS),
        )
        self.conn.execute(
            """
            INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                ci_status, mergeable_state, area_violation, approved_by, approved_at, created_at
            ) VALUES (?, ?, ?, ?, ?, 'direct', 'mac', 'abc', '[]', 'provisioned', 'passing', 'clean', 0, 'human', ?, ?)
            """,
            ("other-core", "other-proj", "core", "['src/**']", "area/core", now - HOUR_MS, now - HOUR_MS),
        )
        self.conn.execute(
            """
            INSERT INTO tasks (
                task_id, project_id, milestone_id, area_id, parent_task_id,
                title, priority, depends_on, sort_order, assignee_id,
                status, attempt, branch, pr_number, reworks,
                created_by, created_at, updated_at
            ) VALUES (?, ?, NULL, ?, NULL, ?, 'P1', '[]', 1, 'mac-coder', 'running', 1, 'task/O-01', 99, 0, 'human', ?, ?)
            """,
            ("O-01", "other-proj", "other-core", "Other project task", now - 30 * MIN_MS, now - 5 * MIN_MS),
        )
        self.conn.commit()

        board_other = build_inflight_board(self.conn, project_id="other-proj", now=now)
        other_ids = [it["id"] for sec in board_other["sections"] for it in sec["items"]]
        self.assertEqual(other_ids, ["O-01"])

        board_peers = build_inflight_board(self.conn, project_id="peers-bridge", now=now)
        peers_ids = [it["id"] for sec in board_peers["sections"] for it in sec["items"]]
        self.assertNotIn("O-01", peers_ids)
        self.assertIn("T-05", peers_ids)

    def test_http_get_api_inflight(self) -> None:
        server_db = Path(self.tmpdir.name) / "server_test.db"
        server = create_server(
            db_path=server_db,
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
                conn.request("GET", "/api/inflight?project_id=peers-bridge")
                resp = conn.getresponse()
                body = json.loads(resp.read().decode("utf-8"))
            finally:
                conn.close()
            self.assertEqual(resp.status, 200)
            self.assertIn("summary", body)
            self.assertIn("sections", body)
            self.assertEqual(
                [s["key"] for s in body["sections"]],
                [k for k, _ in INFLIGHT_SECTIONS],
            )
            self.assertEqual(body["summary"]["landed_count"], 2)
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=3)


if __name__ == "__main__":
    unittest.main()
