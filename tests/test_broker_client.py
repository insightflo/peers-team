"""Unit and mock-server integration tests for teamd.broker_client."""

from __future__ import annotations

import json
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any
from urllib.parse import parse_qs, urlparse

from teamd import db
from teamd.broker_client import (
    LEASE_DURATION_MS,
    BrokerClient,
    BrokerError,
    extract_area_mentions,
    format_task_dispatch_message,
    format_thread_mention_message,
)
from teamd.seed import seed_demo_data


class _MockBrokerState:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.peers: list[dict[str, Any]] = []
        self.messages: list[dict[str, Any]] = []
        self.next_msg_id = 100
        self.fail_post_status: int | None = None
        self.seen_auth_headers: list[str | None] = []


def _make_handler(state: _MockBrokerState) -> type[BaseHTTPRequestHandler]:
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

        def do_GET(self) -> None:  # noqa: N802
            parsed = urlparse(self.path)
            with state.lock:
                state.seen_auth_headers.append(self.headers.get("Authorization"))
                if parsed.path == "/api/peers":
                    self._send_json(200, {"peers": list(state.peers)})
                    return
                if parsed.path == "/api/messages":
                    qs = parse_qs(parsed.query)
                    limit = int(qs.get("limit", ["200"])[0])
                    msgs = list(reversed(state.messages))[:limit]
                    self._send_json(200, {"messages": msgs})
                    return
            self._send_json(404, {"error": "not_found"})

        def do_POST(self) -> None:  # noqa: N802
            parsed = urlparse(self.path)
            if parsed.path != "/api/messages":
                self._send_json(404, {"error": "not_found"})
                return

            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length).decode("utf-8")
            body = json.loads(raw) if raw else {}

            with state.lock:
                state.seen_auth_headers.append(self.headers.get("Authorization"))
                if state.fail_post_status is not None:
                    self._send_json(
                        state.fail_post_status,
                        {"error": "service_unavailable"},
                    )
                    return

                msg_id = state.next_msg_id
                state.next_msg_id += 1
                to_id = str(body.get("to_id", ""))
                to_alias = to_id
                for p in state.peers:
                    if p.get("id") == to_id:
                        to_alias = str(p.get("alias") or to_id)
                        break

                msg = {
                    "id": msg_id,
                    "from_id": "teamd",
                    "from_alias": "teamd",
                    "to_id": to_id,
                    "to_alias": to_alias,
                    "text": str(body.get("text", "")),
                    "delivered": 0,
                }
                state.messages.append(msg)
                self._send_json(
                    200,
                    {
                        "ok": True,
                        "id": msg_id,
                        "to_id": to_id,
                        "to_alias": to_alias,
                    },
                )

    return MockBrokerHandler


class BrokerClientTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self.db_path = Path(self._tmpdir.name) / "broker_test.db"
        self.conn = db.connect(self.db_path)
        db.init_db(self.conn)
        seed_demo_data(self.conn, force=True)

        self.state = _MockBrokerState()
        self.state.peers = [
            {
                "id": "a1",
                "host_id": "a1",
                "alias": "A1 Host",
                "kind": "openbot-host",
                "status": "online",
            },
            {
                "id": "a1-coder",
                "host_id": "a1",
                "agent_id": "openbot-a1",
                "alias": "A1 코더",
                "kind": "openbot",
                "role": "coder",
                "status": "online",
            },
        ]

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), _make_handler(self.state))
        host, port = self.server.server_address[:2]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

        self.client = BrokerClient(
            base_url=f"http://{host}:{port}",
            hub_token="test-hub-token",
            timeout=5.0,
        )

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=3)
        self.conn.close()
        self._tmpdir.cleanup()

    def test_formatters_and_extract_area_mentions(self) -> None:
        mentions = extract_area_mentions(
            "확인 요청 @area:api 및 @web 그리고 @area:api, email user@example.com, @peer:mac-coder",
            explicit_mentions=["area:shared", "@docs", "peer:win-coder"],
        )
        self.assertEqual(mentions, ["shared", "docs", "api", "web"])

        msg = format_task_dispatch_message(
            task={
                "task_id": "T-100",
                "title": "인증 미들웨어 추가",
                "branch": "task/T-100",
            },
            area={
                "area_id": "api",
                "name": "api",
                "branch": "area/api",
                "scope_globs": ["src/api/**"],
            },
            area_adrs=[
                {
                    "thread_id": "THR-1",
                    "kind": "agreement",
                    "status": "resolved",
                    "title": "JWT 만료시간 15분 고정",
                    "resolution": "access_token=900s",
                },
                {
                    "thread_id": "THR-2",
                    "kind": "risk",
                    "status": "resolved",
                    "title": "무시되어야 하는 리스크",
                    "resolution": "ignored",
                },
                {
                    "thread_id": "THR-3",
                    "kind": "decision",
                    "status": "open",
                    "title": "미확정 결정",
                    "resolution": "",
                },
            ],
        )
        self.assertTrue(msg.startswith("[task:T-100]\n"))
        self.assertIn("task_id: T-100", msg)
        self.assertIn("fork_id:", msg)
        self.assertIn("area: api", msg)
        self.assertIn("src/api/**", msg)
        self.assertIn("THR-1", msg)
        self.assertIn("access_token=900s", msg)
        self.assertNotIn("THR-2", msg)
        self.assertNotIn("THR-3", msg)

        tmsg = format_thread_mention_message(
            thread={"thread_id": "THR-9", "title": "API 스키마 변경 협의"},
            comment={"author": "win-coder", "body": "@area:api 확인 부탁드립니다"},
            target_area_name="api",
        )
        self.assertTrue(tmsg.startswith("[thread:THR-9]\n"))
        self.assertIn("영역: api", tmsg)
        self.assertIn("win-coder", tmsg)
        self.assertIn("@area:api 확인 부탁드립니다", tmsg)

    def test_dispatch_task_to_broker_success_and_503_failure(self) -> None:
        # Prepare a resolved ADR in 'api' area and a queued task assigned to 'a1-coder'
        adr = db.create_thread(
            self.conn,
            {
                "project_id": "peers-bridge",
                "area_id": "api",
                "kind": "agreement",
                "severity": "info",
                "title": "에러 응답은 RFC7807 JSON 사용",
                "created_by": "human",
            },
        )
        db.resolve_thread(
            self.conn,
            adr["thread_id"],
            resolution="application/problem+json 표준 준수",
            decided_by="human",
        )
        task = db.create_task(
            self.conn,
            {
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "POST /api/orders 구현",
                "assignee_id": "a1-coder",
                "branch": "task/orders",
            },
        )
        task_id = task["task_id"]

        # 1) Simulate broker 503 -> must remain queued
        self.state.fail_post_status = 503
        with self.assertRaises(BrokerError) as ctx:
            self.client.dispatch_task_to_broker(self.conn, task_id, now=1_000_000)
        self.assertEqual(ctx.exception.status_code, 503)

        after_fail = db.get_task(self.conn, task_id)
        assert after_fail is not None
        self.assertEqual(after_fail["status"], "queued")
        self.assertIsNone(after_fail["broker_msg_id"])

        # 2) Broker recovers -> dispatched + broker_msg_id + lease_until + ADR included
        self.state.fail_post_status = None
        res = self.client.dispatch_task_to_broker(self.conn, task_id, now=2_000_000)
        self.assertTrue(res["ok"])
        self.assertEqual(res["status"], "dispatched")
        msg_id = res["broker_msg_id"]

        after_ok = db.get_task(self.conn, task_id)
        assert after_ok is not None
        self.assertEqual(after_ok["status"], "dispatched")
        self.assertEqual(after_ok["broker_msg_id"], msg_id)
        self.assertEqual(after_ok["lease_until"], 2_000_000 + LEASE_DURATION_MS)

        sent_msg = self.state.messages[-1]
        self.assertEqual(sent_msg["to_id"], "a1-coder")
        self.assertTrue(sent_msg["text"].startswith(f"[task:{task_id}]\n"))
        self.assertIn("application/problem+json 표준 준수", sent_msg["text"])

        audits = db.list_task_audit(self.conn, task_id)
        self.assertEqual(audits[-1]["event"], "dispatch")
        self.assertEqual(audits[-1]["detail"]["broker_msg_id"], msg_id)

    def test_poll_delivery_acks_promotes_to_accepted(self) -> None:
        task = db.create_task(
            self.conn,
            {
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "배달 확인 테스트 과제",
                "assignee_id": "a1-coder",
            },
        )
        task_id = task["task_id"]
        res = self.client.dispatch_task_to_broker(self.conn, task_id, now=3_000_000)
        msg_id = res["broker_msg_id"]

        # Not delivered yet
        acked_before = self.client.poll_delivery_acks(self.conn, now=3_010_000)
        self.assertEqual(acked_before, [])
        self.assertEqual(db.get_task(self.conn, task_id)["status"], "dispatched")

        # Broker marks message as delivered=1
        with self.state.lock:
            for m in self.state.messages:
                if m["id"] == msg_id:
                    m["delivered"] = 1

        acked_after = self.client.poll_delivery_acks(self.conn, now=3_020_000)
        self.assertEqual(acked_after, [task_id])

        updated = db.get_task(self.conn, task_id)
        assert updated is not None
        self.assertEqual(updated["status"], "accepted")
        self.assertEqual(updated["lease_until"], 3_020_000 + LEASE_DURATION_MS)

        audits = db.list_task_audit(self.conn, task_id)
        self.assertEqual(audits[-1]["event"], "delivery_ack")
        self.assertEqual(audits[-1]["detail"]["delivered"], 1)

    def test_notify_thread_mentions_sends_and_handles_failure(self) -> None:
        th = db.create_thread(
            self.conn,
            {
                "project_id": "peers-bridge",
                "area_id": "web",
                "kind": "agreement",
                "severity": "warn",
                "title": "페이지네이션 파라미터 통일",
                "created_by": "win-coder",
            },
        )
        thread_id = th["thread_id"]
        comment = {
            "author": "win-coder",
            "body": "@area:api cursor 기반으로 변경 가능할까요?",
            "mentions": [],
        }

        results = self.client.notify_thread_mentions(self.conn, thread_id, comment)
        self.assertEqual(len(results), 1)
        self.assertTrue(results[0]["ok"])
        self.assertEqual(results[0]["area"], "api")
        self.assertEqual(results[0]["to_id"], "a1-coder")

        sent = self.state.messages[-1]
        self.assertEqual(sent["to_id"], "a1-coder")
        self.assertTrue(sent["text"].startswith(f"[thread:{thread_id}]\n"))
        self.assertIn("cursor 기반으로 변경 가능할까요?", sent["text"])

        # Failure must not raise
        self.state.fail_post_status = 503
        fail_results = self.client.notify_thread_mentions(self.conn, thread_id, comment)
        self.assertEqual(len(fail_results), 1)
        self.assertFalse(fail_results[0]["ok"])
        self.assertIn("503", fail_results[0]["error"])

    def test_sync_peers_to_db_preserves_token_hash_and_offline_last_seen(self) -> None:
        existing_a1 = self.conn.execute(
            "SELECT token_hash, last_seen_at FROM devices WHERE host_id = 'a1'"
        ).fetchone()
        existing_win = self.conn.execute(
            "SELECT token_hash, last_seen_at FROM devices WHERE host_id = 'win'"
        ).fetchone()
        assert existing_a1 is not None and existing_win is not None

        self.state.peers = [
            {
                "id": "a1",
                "host_id": "a1",
                "alias": "A1 Host Updated",
                "kind": "openbot-host",
                "status": "online",
            },
            {
                "id": "win",
                "host_id": "win",
                "alias": "Win Host",
                "kind": "openbot-host",
                "status": "offline",
            },
            {
                "id": "linux-box",
                "host_id": "linux-box",
                "alias": "Linux Box",
                "kind": "openbot-host",
                "status": "online",
            },
            {
                "id": "linux-coder",
                "host_id": "linux-box",
                "agent_id": "openbot-linux",
                "alias": "Linux 코더",
                "kind": "openbot",
                "role": "coder",
                "status": "online",
            },
        ]

        sync_ts = 9_999_000
        summary = self.client.sync_peers_to_db(self.conn, now=sync_ts)
        self.assertEqual(summary["hosts_synced"], 3)
        self.assertEqual(summary["members_synced"], 1)

        # Verify Bearer token header was sent
        self.assertIn("Bearer test-hub-token", self.state.seen_auth_headers)

        # Existing a1: token_hash preserved, last_seen_at updated
        a1_row = self.conn.execute(
            "SELECT token_hash, last_seen_at, display_name, status FROM devices WHERE host_id = 'a1'"
        ).fetchone()
        self.assertEqual(a1_row["token_hash"], existing_a1["token_hash"])
        self.assertEqual(a1_row["last_seen_at"], sync_ts)
        self.assertEqual(a1_row["display_name"], "A1 Host Updated")
        self.assertEqual(a1_row["status"], "active")

        # Existing win (offline): token_hash AND last_seen_at preserved
        win_row = self.conn.execute(
            "SELECT token_hash, last_seen_at, status FROM devices WHERE host_id = 'win'"
        ).fetchone()
        self.assertEqual(win_row["token_hash"], existing_win["token_hash"])
        self.assertEqual(win_row["last_seen_at"], existing_win["last_seen_at"])
        self.assertEqual(win_row["status"], "offline")

        # New host & member upserted
        linux_dev = self.conn.execute(
            "SELECT host_id, display_name, status FROM devices WHERE host_id = 'linux-box'"
        ).fetchone()
        self.assertIsNotNone(linux_dev)
        self.assertEqual(linux_dev["display_name"], "Linux Box")

        linux_mem = self.conn.execute(
            "SELECT peer_id, host_id, agent_id, role, active FROM members WHERE peer_id = 'linux-coder'"
        ).fetchone()
        self.assertIsNotNone(linux_mem)
        self.assertEqual(linux_mem["host_id"], "linux-box")
        self.assertEqual(linux_mem["agent_id"], "openbot-linux")
        self.assertEqual(linux_mem["active"], 1)


if __name__ == "__main__":
    unittest.main()
