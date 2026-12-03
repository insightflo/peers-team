"""Tests for milestone agent broadcast and thread/inbox impact metadata (UX U1)."""

from __future__ import annotations

import json
import sqlite3
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

from teamd import db
from teamd.broker_client import (
    BrokerClient,
    broadcast_milestone_to_broker,
    format_milestone_broadcast_message,
    format_task_dispatch_message,
)
from teamd.seed import seed_demo_data
from teamd.server import create_server


class _MockBrokerState:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.messages: list[dict[str, Any]] = []
        self.next_msg_id = 500


def _make_mock_broker_handler(state: _MockBrokerState) -> type[BaseHTTPRequestHandler]:
    class MockBrokerHandler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
            return

        def _send_json(self, status: int, payload: Any) -> None:
            raw = json.dumps(payload, ensure_ascii=False).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_POST(self) -> None:  # noqa: N802
            if self.path != "/api/messages":
                self._send_json(404, {"error": "not_found"})
                return
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length).decode("utf-8")
            body = json.loads(raw) if raw else {}
            with state.lock:
                msg_id = state.next_msg_id
                state.next_msg_id += 1
                msg = {
                    "id": msg_id,
                    "to_id": str(body.get("to_id", "")),
                    "text": str(body.get("text", "")),
                }
                state.messages.append(msg)
                self._send_json(
                    200,
                    {"ok": True, "id": msg_id, "to_id": msg["to_id"]},
                )

    return MockBrokerHandler


def _http_json(
    url: str,
    method: str = "GET",
    payload: dict[str, Any] | None = None,
) -> tuple[int, dict[str, Any]]:
    data: bytes | None = None
    headers = {"Accept": "application/json"}
    if payload is not None:
        data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:
            return resp.status, json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8")
        exc.close()
        return exc.code, json.loads(body) if body else {}


class MilestoneBroadcastAndImpactTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self.tmp_path = Path(self._tmpdir.name)

        # Start mock broker server
        self.broker_state = _MockBrokerState()
        self.broker_server = ThreadingHTTPServer(
            ("127.0.0.1", 0), _make_mock_broker_handler(self.broker_state)
        )
        b_host, b_port = self.broker_server.server_address[:2]
        self.broker_thread = threading.Thread(
            target=self.broker_server.serve_forever, daemon=True
        )
        self.broker_thread.start()
        self.broker_client = BrokerClient(
            base_url=f"http://{b_host}:{b_port}",
            hub_token="test-token",
            timeout=5.0,
        )

        # Start teamd server with broker client
        self.db_path = self.tmp_path / "teamd.db"
        self.server = create_server(
            db_path=self.db_path,
            host="127.0.0.1",
            port=0,
            seed=True,
            quiet=True,
            broker_client=self.broker_client,
        )
        s_host, s_port = self.server.server_address[:2]
        self.base_url = f"http://{s_host}:{s_port}"
        self.server_thread = threading.Thread(
            target=self.server.serve_forever, daemon=True
        )
        self.server_thread.start()

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.server_thread.join(timeout=3)
        self.broker_server.shutdown()
        self.broker_server.server_close()
        self.broker_thread.join(timeout=3)
        self._tmpdir.cleanup()

    def test_legacy_db_migration_adds_broadcast_columns(self) -> None:
        legacy_path = self.tmp_path / "legacy.db"
        conn = sqlite3.connect(str(legacy_path))
        conn.row_factory = sqlite3.Row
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
            INSERT INTO projects VALUES ('p1', 'org/repo', 'main', 0, 20, 1000);
            INSERT INTO milestones VALUES ('M-OLD', 'p1', 'Legacy MS', 'Done', NULL, 'active', 1000, 1000);
            """
        )
        conn.commit()
        conn.close()

        migrated = db.connect(legacy_path)
        try:
            db.init_db(migrated)
            cols = {
                r["name"]
                for r in migrated.execute("PRAGMA table_info(milestones)").fetchall()
            }
            self.assertIn("last_broadcast_at", cols)
            self.assertIn("notified_count", cols)

            milestones = db.list_milestones(migrated, project_id="p1")
            self.assertEqual(len(milestones), 1)
            self.assertIsNone(milestones[0]["last_broadcast_at"])
            self.assertEqual(milestones[0]["notified_count"], 0)
        finally:
            migrated.close()

    def test_create_milestone_with_notify_agents_updates_broadcast_state(self) -> None:
        # Mark one member inactive to ensure only active=1 members are counted
        with self.server.db_lock:
            all_members = self.server.conn.execute(
                "SELECT peer_id FROM members ORDER BY created_at ASC"
            ).fetchall()
            self.assertGreaterEqual(len(all_members), 2)
            inactive_peer = all_members[-1]["peer_id"]
            self.server.conn.execute(
                "UPDATE members SET active = 0 WHERE peer_id = ?", (inactive_peer,)
            )
            expected_active = [
                r["peer_id"]
                for r in self.server.conn.execute(
                    "SELECT peer_id FROM members WHERE active = 1"
                ).fetchall()
            ]

        status, body = _http_json(
            f"{self.base_url}/api/milestones",
            method="POST",
            payload={
                "title": "U1 마일스톤 전파 테스트",
                "goal_criteria": "모든 활성 에이전트가 목표를 수신",
                "due_at": 1796256000000,
                "status": "active",
                "notify_agents": True,
            },
        )
        self.assertEqual(status, 201)
        ms_id = body["milestone_id"]
        self.assertIsNotNone(body["last_broadcast_at"])
        self.assertEqual(body["notified_count"], len(expected_active))
        self.assertIn("broadcast", body)
        self.assertEqual(body["broadcast"]["mode"], "broker")
        self.assertEqual(body["broadcast"]["notified_count"], len(expected_active))

        # Verify persisted via GET /api/milestones
        g_status, g_body = _http_json(f"{self.base_url}/api/milestones")
        self.assertEqual(g_status, 200)
        matched = [m for m in g_body["milestones"] if m["milestone_id"] == ms_id]
        self.assertEqual(len(matched), 1)
        self.assertEqual(matched[0]["last_broadcast_at"], body["last_broadcast_at"])
        self.assertEqual(matched[0]["notified_count"], len(expected_active))

        # Verify broker received messages for all active members only
        with self.broker_state.lock:
            sent_to = [m["to_id"] for m in self.broker_state.messages]
            self.assertEqual(set(sent_to), set(expected_active))
            self.assertNotIn(inactive_peer, sent_to)
            for msg in self.broker_state.messages:
                self.assertTrue(msg["text"].startswith(f"[milestone:{ms_id}]\n"))
                self.assertIn("U1 마일스톤 전파 테스트", msg["text"])
                self.assertIn("모든 활성 에이전트가 목표를 수신", msg["text"])

    def test_post_milestone_broadcast_endpoint_and_local_fallback(self) -> None:
        # Subscribe to SSE EventBus before broadcasting
        sub_q = self.server.bus.subscribe()
        try:
            with self.server.db_lock:
                ms = db.list_milestones(self.server.conn)[0]
                ms_id = ms["milestone_id"]
                active_peers = [
                    r["peer_id"]
                    for r in self.server.conn.execute(
                        "SELECT peer_id FROM members WHERE active = 1"
                    ).fetchall()
                ]

            status, res = _http_json(
                f"{self.base_url}/api/milestones/{ms_id}/broadcast",
                method="POST",
                payload={},
            )
            self.assertEqual(status, 200)
            self.assertTrue(res["ok"])
            self.assertEqual(res["milestone_id"], ms_id)
            self.assertEqual(res["mode"], "broker")
            self.assertEqual(res["notified_count"], len(active_peers))
            self.assertIsNotNone(res["last_broadcast_at"])

            # Verify SSE update frame published
            frame = sub_q.get(timeout=2.0)
            self.assertIsNotNone(frame)
            assert frame is not None
            self.assertIn("event: update", frame)
            self.assertIn("milestone_broadcast", frame)
            self.assertIn(ms_id, frame)

            # Verify broker got [milestone:<id>] for every active peer
            with self.broker_state.lock:
                sent_ids = [
                    m["to_id"]
                    for m in self.broker_state.messages
                    if m["text"].startswith(f"[milestone:{ms_id}]\n")
                ]
                self.assertEqual(set(sent_ids), set(active_peers))

            # Unknown milestone returns 404
            nf_status, _ = _http_json(
                f"{self.base_url}/api/milestones/M-DOES-NOT-EXIST/broadcast",
                method="POST",
                payload={},
            )
            self.assertEqual(nf_status, 404)
        finally:
            self.server.bus.unsubscribe(sub_q)

        # Verify recorded_local mode when client is None
        local_conn = db.connect(self.tmp_path / "local.db")
        try:
            db.init_db(local_conn)
            seed_demo_data(local_conn, force=True)
            local_ms = db.list_milestones(local_conn)[0]
            local_res = broadcast_milestone_to_broker(
                local_conn,
                local_ms["milestone_id"],
                client=None,
                now=1700000000000,
            )
            self.assertTrue(local_res["ok"])
            self.assertEqual(local_res["mode"], "recorded_local")
            self.assertGreater(local_res["notified_count"], 0)
            self.assertEqual(local_res["last_broadcast_at"], 1700000000000)
        finally:
            local_conn.close()

    def test_dispatch_task_includes_milestone_section_and_keeps_3arg_compat(self) -> None:
        # 3-arg compatibility check
        msg_3arg = format_task_dispatch_message(
            task={"task_id": "T-1", "title": "작업", "branch": "task/T-1"},
            area={"area_id": "api", "name": "api", "scope_globs": ["src/**"]},
            area_adrs=[],
        )
        self.assertTrue(msg_3arg.startswith("[task:T-1]\n"))
        self.assertNotIn("## 마일스톤 목표", msg_3arg)

        # Formatter check for milestone broadcast message
        bmsg = format_milestone_broadcast_message(
            milestone={
                "milestone_id": "M-99",
                "project_id": "p1",
                "title": "v1.0 출시",
                "status": "active",
                "due_at": 1796256000000,
                "goal_criteria": "CI 100% 통과",
            },
            project={"project_id": "p1", "repo": "org/peers"},
        )
        self.assertTrue(bmsg.startswith("[milestone:M-99]\n"))
        self.assertIn("org/peers", bmsg)
        self.assertIn("v1.0 출시", bmsg)
        self.assertIn("CI 100% 통과", bmsg)

        # End-to-end dispatch_task_to_broker includes milestone title & goal_criteria
        with self.server.db_lock:
            ms = db.create_milestone(
                self.server.conn,
                {
                    "title": "결제 안정화 마일스톤",
                    "goal_criteria": "결제 성공률 99.9% 및 E2E 통과",
                    "due_at": 1796256000000,
                    "status": "active",
                },
            )
            area = db.list_areas(self.server.conn)[0]
            if area["approved_by"] is None:
                db.approve_area(self.server.conn, area["area_id"])
            member_row = self.server.conn.execute(
                "SELECT peer_id FROM members WHERE active = 1 LIMIT 1"
            ).fetchone()
            assert member_row is not None
            task = db.create_task(
                self.server.conn,
                {
                    "area_id": area["area_id"],
                    "milestone_id": ms["milestone_id"],
                    "title": "결제 재시도 로직 구현",
                    "assignee_id": member_row["peer_id"],
                },
            )
            dispatch_res = self.broker_client.dispatch_task_to_broker(
                self.server.conn, task["task_id"]
            )
            self.assertTrue(dispatch_res["ok"])

        with self.broker_state.lock:
            dispatched_msgs = [
                m
                for m in self.broker_state.messages
                if m["text"].startswith(f"[task:{task['task_id']}]\n")
            ]
            self.assertEqual(len(dispatched_msgs), 1)
            text = dispatched_msgs[0]["text"]
            self.assertIn("## 마일스톤 목표", text)
            self.assertIn("결제 안정화 마일스톤", text)
            self.assertIn("결제 성공률 99.9% 및 E2E 통과", text)

    def test_threads_and_inbox_include_impact_metadata(self) -> None:
        with self.server.db_lock:
            ms = db.create_milestone(
                self.server.conn,
                {
                    "title": "영향범위 검증 마일스톤",
                    "goal_criteria": "영향 메타 노출 확인",
                    "status": "active",
                },
            )
            areas = db.list_areas(self.server.conn)
            approved_areas = [a for a in areas if a["approved_by"] is not None]
            self.assertGreaterEqual(len(approved_areas), 2)
            a1, a2 = approved_areas[0], approved_areas[1]

            task = db.create_task(
                self.server.conn,
                {
                    "area_id": a1["area_id"],
                    "milestone_id": ms["milestone_id"],
                    "title": "스레드 연계 태스크",
                    "pr_number": 4242,
                    "status": "verified",
                },
            )
            thr = db.create_thread(
                self.server.conn,
                {
                    "area_id": a1["area_id"],
                    "related_areas": [a1["area_id"], a2["area_id"]],
                    "milestone_id": ms["milestone_id"],
                    "task_id": task["task_id"],
                    "kind": "decision",
                    "severity": "critical",
                    "status": "needs_human",
                    "title": "영향범위 결정 스레드",
                },
            )

        # GET /api/threads
        t_status, t_body = _http_json(f"{self.base_url}/api/threads")
        self.assertEqual(t_status, 200)
        matched = [
            th for th in t_body["threads"] if th["thread_id"] == thr["thread_id"]
        ]
        self.assertEqual(len(matched), 1)
        th_item = matched[0]
        self.assertEqual(th_item["milestone_title"], "영향범위 검증 마일스톤")
        self.assertEqual(th_item["task_title"], "스레드 연계 태스크")
        self.assertEqual(th_item["task_status"], "verified")
        self.assertEqual(th_item["task_pr_number"], 4242)
        self.assertEqual(
            th_item["impact"],
            {
                "milestone_id": ms["milestone_id"],
                "milestone_title": "영향범위 검증 마일스톤",
                "areas": [a1["name"], a2["name"]],
                "task_id": task["task_id"],
                "task_title": "스레드 연계 태스크",
                "task_status": "verified",
                "pr_number": 4242,
            },
        )

        # GET /api/threads/<id>
        d_status, d_body = _http_json(
            f"{self.base_url}/api/threads/{thr['thread_id']}"
        )
        self.assertEqual(d_status, 200)
        self.assertEqual(d_body["thread"]["impact"], th_item["impact"])

        # GET /api/inbox
        i_status, i_body = _http_json(f"{self.base_url}/api/inbox")
        self.assertEqual(i_status, 200)
        items = i_body["items"]
        self.assertGreater(len(items), 0)

        required_meta_keys = {
            "milestone_id",
            "milestone_title",
            "affected_areas",
            "task_id",
            "task_title",
            "pr_number",
        }
        for item in items:
            self.assertTrue(
                required_meta_keys.issubset(item["meta"].keys()),
                f"Inbox item {item['id']} ({item['kind']}) missing meta keys: {item['meta']}",
            )

        # Check our specific thread inbox item
        thr_inbox = [
            it for it in items if it["ref_id"] == thr["thread_id"] and it["kind"] == "thread"
        ]
        self.assertEqual(len(thr_inbox), 1)
        self.assertEqual(thr_inbox[0]["meta"]["milestone_title"], "영향범위 검증 마일스톤")
        self.assertEqual(thr_inbox[0]["meta"]["affected_areas"], [a1["name"], a2["name"]])
        self.assertEqual(thr_inbox[0]["meta"]["task_title"], "스레드 연계 태스크")
        self.assertEqual(thr_inbox[0]["meta"]["pr_number"], 4242)

        # Check our specific merge_pr inbox item
        merge_inbox = [
            it for it in items if it["ref_id"] == task["task_id"] and it["kind"] == "merge_pr"
        ]
        self.assertEqual(len(merge_inbox), 1)
        self.assertEqual(merge_inbox[0]["meta"]["milestone_title"], "영향범위 검증 마일스톤")
        self.assertEqual(merge_inbox[0]["meta"]["affected_areas"], [a1["name"]])
        self.assertEqual(merge_inbox[0]["meta"]["task_title"], "스레드 연계 태스크")
        self.assertEqual(merge_inbox[0]["meta"]["pr_number"], 4242)


if __name__ == "__main__":
    unittest.main()
