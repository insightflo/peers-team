"""End-to-end wiring tests connecting teamd.server, reporter, GitHub mock, and Broker mock."""

from __future__ import annotations

import json
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any
from urllib.parse import parse_qs, urlparse

from reporter.reporter import FileOutbox, ReporterClient, build_evidence_bundle
from teamd import db
from teamd.broker_client import BrokerClient
from teamd.github_sync import GitHubClient
from teamd.server import create_server


def _http_json(
    base_url: str,
    method: str,
    path: str,
    payload: dict[str, Any] | None = None,
    headers: dict[str, str] | None = None,
) -> tuple[int, Any]:
    url = f"{base_url.rstrip('/')}{path}"
    req_headers = {"Accept": "application/json"}
    if headers:
        req_headers.update(headers)
    data: bytes | None = None
    if payload is not None:
        data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        req_headers["Content-Type"] = "application/json; charset=utf-8"

    req = urllib.request.Request(url, data=data, headers=req_headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=10.0) as resp:
            raw = resp.read().decode("utf-8")
            return int(resp.status), json.loads(raw) if raw else {}
    except urllib.error.HTTPError as exc:
        raw = exc.read().decode("utf-8", errors="replace")
        exc.close()
        try:
            body = json.loads(raw) if raw else {}
        except json.JSONDecodeError:
            body = raw
        return int(exc.code), body


def _seed_minimal_project(conn: Any) -> dict[str, str]:
    """Insert a minimal project, device, member, and two approved areas for E2E tests."""
    ts = db.now_ms()
    project_id = "PRJ-E2E"
    host_id = "host-a1"
    peer_id = "a1-coder"
    verifier_id = "a1-verifier"
    api_area_id = "AREA-API"
    web_area_id = "AREA-WEB"
    milestone_id = "MS-E2E"

    with db.transaction(conn):
        conn.execute(
            """
            INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at)
            VALUES (?, 'acme/demo', 'main', 1, 20, ?)
            """,
            (project_id, ts),
        )
        conn.execute(
            """
            INSERT INTO milestones (milestone_id, project_id, title, goal_criteria, status, created_at, updated_at)
            VALUES (?, ?, 'E2E Milestone', 'All green', 'active', ?, ?)
            """,
            (milestone_id, project_id, ts, ts),
        )
        conn.execute(
            """
            INSERT INTO devices (host_id, display_name, tailscale_ip, token_hash, status, last_seen_at, created_at)
            VALUES (?, 'A1 Mac', '100.64.0.1', 'placeholder', 'active', ?, ?)
            """,
            (host_id, ts, ts),
        )
        conn.execute(
            """
            INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
            VALUES (?, ?, 'coder', 'A1 Coder', 'coder', '["python"]', 5, 1, ?)
            """,
            (peer_id, host_id, ts),
        )
        conn.execute(
            """
            INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
            VALUES (?, ?, 'verifier', 'A1 Verifier', 'verifier', '["review"]', 5, 1, ?)
            """,
            (verifier_id, host_id, ts),
        )
        conn.execute(
            """
            INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                approved_by, approved_at, created_at
            ) VALUES (?, ?, 'api', ?, 'area/api', 'two_tier', ?, 'aaa0001', '[]', 'provisioned', 'human', ?, ?)
            """,
            (api_area_id, project_id, json.dumps(["teamd/**"]), host_id, ts, ts),
        )
        conn.execute(
            """
            INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                approved_by, approved_at, created_at
            ) VALUES (?, ?, 'web', ?, 'area/web', 'two_tier', ?, 'aaa0001', '[]', 'provisioned', 'human', ?, ?)
            """,
            (web_area_id, project_id, json.dumps(["web/**"]), host_id, ts, ts),
        )

    return {
        "project_id": project_id,
        "milestone_id": milestone_id,
        "host_id": host_id,
        "peer_id": peer_id,
        "verifier_id": verifier_id,
        "api_area_id": api_area_id,
        "web_area_id": web_area_id,
    }


def _write_verdict(path: Path, verdict: dict[str, Any]) -> Path:
    path.write_text(json.dumps(verdict, ensure_ascii=False, indent=2), encoding="utf-8")
    return path


class _MockGitHubServer:
    """Local ThreadingHTTPServer simulating GitHub REST API responses."""

    def __init__(self) -> None:
        self.requests: list[tuple[str, str]] = []
        parent = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
                return

            def _send(self, code: int, data: Any) -> None:
                raw = json.dumps(data).encode("utf-8")
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def do_GET(self) -> None:  # noqa: N802
                parsed = urlparse(self.path)
                path = parsed.path
                query = parse_qs(parsed.query)
                parent.requests.append(("GET", self.path))

                # Area 1: area/api -> behind_by=25 (drift_warn) + PR #101 with out-of-scope file
                if path == "/repos/acme/demo/branches/area/api":
                    self._send(200, {"name": "area/api", "commit": {"sha": "1111111aaaaaaa"}})
                    return
                if path == "/repos/acme/demo/compare/main...area/api":
                    self._send(200, {"ahead_by": 2, "behind_by": 25})
                    return
                if path == "/repos/acme/demo/pulls" and query.get("head") == ["acme:area/api"]:
                    self._send(
                        200,
                        [
                            {
                                "number": 101,
                                "state": "open",
                                "head": {"ref": "area/api", "sha": "1111111aaaaaaa"},
                            }
                        ],
                    )
                    return
                if path == "/repos/acme/demo/pulls/101":
                    self._send(
                        200,
                        {
                            "number": 101,
                            "state": "open",
                            "merged": False,
                            "mergeable_state": "clean",
                            "head": {"ref": "area/api", "sha": "1111111aaaaaaa"},
                        },
                    )
                    return
                if path == "/repos/acme/demo/commits/1111111aaaaaaa/check-runs":
                    self._send(
                        200,
                        {"check_runs": [{"status": "completed", "conclusion": "success"}]},
                    )
                    return
                if path == "/repos/acme/demo/pulls/101/files":
                    self._send(
                        200,
                        [
                            {"filename": "teamd/server.py"},
                            {"filename": "web/unauthorized_change.js"},
                        ],
                    )
                    return

                # Area 2: area/web -> PR #202 merged -> branch_state='merged', verified task -> done
                if path == "/repos/acme/demo/branches/area/web":
                    self._send(200, {"name": "area/web", "commit": {"sha": "2222222bbbbbbb"}})
                    return
                if path == "/repos/acme/demo/compare/main...area/web":
                    self._send(200, {"ahead_by": 0, "behind_by": 0})
                    return
                if path == "/repos/acme/demo/pulls" and query.get("head") == ["acme:area/web"]:
                    self._send(
                        200,
                        [
                            {
                                "number": 202,
                                "state": "closed",
                                "merged": True,
                                "merged_at": "2026-12-03T07:00:00Z",
                                "merge_commit_sha": "deadbeef12345678",
                                "head": {"ref": "area/web", "sha": "2222222bbbbbbb"},
                            }
                        ],
                    )
                    return
                if path == "/repos/acme/demo/pulls/202":
                    self._send(
                        200,
                        {
                            "number": 202,
                            "state": "closed",
                            "merged": True,
                            "mergeable_state": "unknown",
                            "merge_commit_sha": "deadbeef12345678",
                            "head": {"ref": "area/web", "sha": "2222222bbbbbbb"},
                        },
                    )
                    return

                self._send(404, {"message": f"Not Found: {self.path}"})

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        host, port = self.server.server_address[:2]
        self.base_url = f"http://{host}:{port}"

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=3.0)


class _MockBrokerServer:
    """Local ThreadingHTTPServer simulating peers-bridge broker."""

    def __init__(self) -> None:
        self.sent_messages: list[dict[str, Any]] = []
        self._next_id = 500
        self._lock = threading.Lock()
        parent = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
                return

            def _send(self, code: int, data: Any) -> None:
                raw = json.dumps(data, ensure_ascii=False).encode("utf-8")
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def do_POST(self) -> None:  # noqa: N802
                if self.path != "/api/messages":
                    self._send(404, {"error": "not found"})
                    return
                length = int(self.headers.get("Content-Length") or "0")
                body = json.loads(self.rfile.read(length).decode("utf-8")) if length else {}
                auth = self.headers.get("Authorization") or ""
                with parent._lock:
                    parent._next_id += 1
                    msg_id = parent._next_id
                    record = {
                        "id": msg_id,
                        "to_id": body.get("to_id"),
                        "text": body.get("text"),
                        "authorization": auth,
                        "delivered": 0,
                    }
                    parent.sent_messages.append(record)
                self._send(201, {"id": msg_id, "ok": True})

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        host, port = self.server.server_address[:2]
        self.base_url = f"http://{host}:{port}"

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=3.0)


class E2EWiringTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmpdir = tempfile.TemporaryDirectory()
        self.tmp_path = Path(self.tmpdir.name)
        self.db_path = self.tmp_path / "teamd.db"
        self.outbox_dir = self.tmp_path / "outbox"
        self.verdict_dir = self.tmp_path / "verdicts"
        self.verdict_dir.mkdir(parents=True, exist_ok=True)
        self._servers: list[tuple[Any, threading.Thread]] = []
        self._mocks: list[Any] = []

    def tearDown(self) -> None:
        for srv, th in reversed(self._servers):
            srv.shutdown()
            srv.server_close()
            th.join(timeout=3.0)
        for mock in reversed(self._mocks):
            mock.close()
        self.tmpdir.cleanup()

    def _start_teamd(
        self,
        *,
        github_client: GitHubClient | None = None,
        broker_client: BrokerClient | None = None,
        require_cross_device: bool = False,
        watchdog_interval: float = 0.0,
    ) -> tuple[Any, str]:
        server = create_server(
            db_path=self.db_path,
            host="127.0.0.1",
            port=0,
            seed=False,
            quiet=True,
            github_client=github_client,
            broker_client=broker_client,
            require_cross_device=require_cross_device,
            watchdog_interval=watchdog_interval,
        )
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self._servers.append((server, thread))
        host, port = server.server_address[:2]
        return server, f"http://{host}:{port}"

    def test_1_rotate_token_assign_heartbeat_two_way_pass_and_idempotent_replay(self) -> None:
        server, base_url = self._start_teamd()
        ids = _seed_minimal_project(server.conn)

        # Also verify POST /api/devices creates a device with one-time plain token
        code, dev_resp = _http_json(
            base_url,
            "POST",
            "/api/devices",
            {"host_id": "host-b1", "display_name": "B1 Linux", "tailscale_ip": "100.64.0.2"},
        )
        self.assertEqual(code, HTTPStatus.CREATED)
        self.assertEqual(dev_resp["host_id"], "host-b1")
        self.assertTrue(dev_resp["token"])

        # 1) Rotate device token for host-a1
        code, rot = _http_json(
            base_url, "POST", f"/api/devices/{ids['host_id']}/rotate-token", {}
        )
        self.assertEqual(code, HTTPStatus.OK)
        token = rot["token"]
        self.assertTrue(token)

        # Unauthorized heartbeat must return 401
        code_unauth, _ = _http_json(
            base_url,
            "POST",
            "/heartbeat",
            {"task_id": "TSK-NOPE", "peer_id": ids["peer_id"], "fork_id": "fk-1"},
            headers={"Authorization": "Bearer wrong-token"},
        )
        self.assertEqual(code_unauth, HTTPStatus.UNAUTHORIZED)

        # Create task
        code, task = _http_json(
            base_url,
            "POST",
            "/api/tasks",
            {
                "project_id": ids["project_id"],
                "milestone_id": ids["milestone_id"],
                "area_id": ids["api_area_id"],
                "title": "Wire server endpoints",
                "created_by": "human",
            },
        )
        self.assertEqual(code, HTTPStatus.CREATED)
        task_id = task["task_id"]

        # 2) Assign task (with broker_msg_id -> dispatched)
        code, assigned = _http_json(
            base_url,
            "POST",
            f"/api/tasks/{task_id}/assign",
            {
                "assignee_id": ids["peer_id"],
                "verifier_id": ids["verifier_id"],
                "broker_msg_id": 1001,
            },
        )
        self.assertEqual(code, HTTPStatus.OK)
        self.assertEqual(assigned["status"], "dispatched")
        self.assertEqual(assigned["assignee_id"], ids["peer_id"])

        # 3) Reporter sends heartbeat -> dispatched -> running directly
        outbox = FileOutbox(self.outbox_dir)
        reporter = ReporterClient(teamd_url=base_url, device_token=token, outbox=outbox)
        hb = reporter.send_heartbeat(
            task_id=task_id,
            fork_id="fk-wire-1",
            peer_id=ids["peer_id"],
            phase="coding",
        )
        self.assertTrue(hb["ok"])
        self.assertEqual(hb["status"], HTTPStatus.OK)
        self.assertEqual(hb["response"]["status"], "running")
        self.assertEqual(hb["response"]["fork_id"], "fk-wire-1")

        # 4) Hand off task to verifying, then reporter submits valid two-way pass verdict
        with server.db_lock:
            db.transition_task(server.conn, task_id, "verifying", actor=ids["peer_id"])
        verdict_path = _write_verdict(
            self.verdict_dir / "fk-wire-1-verdict.json",
            {
                "fork_id": "fk-wire-1",
                "target_head": "abc1234def5678",
                "decision": "pass",
                "producer_model": "gemini-2.5-pro",
                "merge_danger": {
                    "door": "two-way",
                    "blast_radius": "teamd/server.py new routes only",
                },
                "checked_commands": ["python3 -m unittest discover -s tests -v"],
                "artifacts": ["teamd/server.py"],
            },
        )
        bundle = build_evidence_bundle(
            task_id=task_id,
            fork_id="fk-wire-1",
            verdict_path=verdict_path,
            assignee_model="claude-sonnet-4",
            reporter_peer_id=ids["verifier_id"],
        )
        submit_res = reporter.submit_evidence(bundle)
        self.assertEqual(submit_res["sent"], 1)
        self.assertEqual(submit_res["rejected"], 0)
        self.assertEqual(submit_res["pending"], 0)

        # 5) GET /api/tasks/<id>/evidence + status == 'verified'
        code, ev_list = _http_json(base_url, "GET", f"/api/tasks/{task_id}/evidence")
        self.assertEqual(code, HTTPStatus.OK)
        self.assertEqual(len(ev_list["evidence"]), 1)
        self.assertTrue(ev_list["evidence"][0]["valid"])

        with server.db_lock:
            task_now = db.get_task(server.conn, task_id)
        self.assertIsNotNone(task_now)
        self.assertEqual(task_now["status"], "verified")

        # 6) Idempotent replay directly to POST /evidence -> 200 & idempotent=True
        code, replay = _http_json(
            base_url,
            "POST",
            "/evidence",
            bundle,
            headers={"Authorization": f"Bearer {token}"},
        )
        self.assertEqual(code, HTTPStatus.OK)
        self.assertTrue(replay["idempotent"])
        self.assertTrue(replay["valid"])

        code, ev_list_after = _http_json(base_url, "GET", f"/api/tasks/{task_id}/evidence")
        self.assertEqual(code, HTTPStatus.OK)
        self.assertEqual(len(ev_list_after["evidence"]), 1)

    def test_2_one_way_verdict_verifies_task_and_opens_risk_needs_human_thread(self) -> None:
        server, base_url = self._start_teamd()
        ids = _seed_minimal_project(server.conn)

        _, rot = _http_json(base_url, "POST", f"/api/devices/{ids['host_id']}/rotate-token", {})
        token = rot["token"]

        _, task = _http_json(
            base_url,
            "POST",
            "/api/tasks",
            {
                "project_id": ids["project_id"],
                "milestone_id": ids["milestone_id"],
                "area_id": ids["api_area_id"],
                "title": "Irreversible DB migration",
                "created_by": "human",
            },
        )
        task_id = task["task_id"]

        _http_json(
            base_url,
            "POST",
            f"/api/tasks/{task_id}/assign",
            {"assignee_id": ids["peer_id"], "broker_msg_id": 2001},
        )

        reporter = ReporterClient(
            teamd_url=base_url,
            device_token=token,
            outbox=FileOutbox(self.outbox_dir),
        )
        reporter.send_heartbeat(task_id=task_id, fork_id="fk-oneway", peer_id=ids["peer_id"])
        with server.db_lock:
            db.transition_task(server.conn, task_id, "verifying", actor=ids["peer_id"])

        verdict_path = _write_verdict(
            self.verdict_dir / "fk-oneway-verdict.json",
            {
                "fork_id": "fk-oneway",
                "target_head": "111222333444",
                "decision": "pass",
                "producer_model": "gpt-5",
                "merge_danger": {
                    "door": "one-way",
                    "blast_radius": "Drops legacy column in SQLite schema",
                },
                "checked_commands": ["python3 -m unittest"],
                "artifacts": ["migrations/001.sql"],
            },
        )
        bundle = build_evidence_bundle(
            task_id=task_id,
            fork_id="fk-oneway",
            verdict_path=verdict_path,
            assignee_model="claude-sonnet-4",
            reporter_peer_id=ids["verifier_id"],
        )
        res = reporter.submit_evidence(bundle)
        self.assertEqual(res["sent"], 1)

        with server.db_lock:
            task_now = db.get_task(server.conn, task_id)
        self.assertEqual(task_now["status"], "verified")

        code, threads_resp = _http_json(
            base_url,
            "GET",
            f"/api/threads?project_id={ids['project_id']}&kind=risk&status=needs_human",
        )
        self.assertEqual(code, HTTPStatus.OK)
        matching = [t for t in threads_resp["threads"] if t["task_id"] == task_id]
        self.assertEqual(len(matching), 1)
        self.assertEqual(matching[0]["kind"], "risk")
        self.assertEqual(matching[0]["status"], "needs_human")

    def test_3_same_model_family_returns_422_removes_outbox_and_blocks_task(self) -> None:
        server, base_url = self._start_teamd()
        ids = _seed_minimal_project(server.conn)

        _, rot = _http_json(base_url, "POST", f"/api/devices/{ids['host_id']}/rotate-token", {})
        token = rot["token"]

        _, task = _http_json(
            base_url,
            "POST",
            "/api/tasks",
            {
                "project_id": ids["project_id"],
                "milestone_id": ids["milestone_id"],
                "area_id": ids["api_area_id"],
                "title": "Self-verified task",
                "created_by": "human",
            },
        )
        task_id = task["task_id"]

        _http_json(
            base_url,
            "POST",
            f"/api/tasks/{task_id}/assign",
            {"assignee_id": ids["peer_id"], "broker_msg_id": 3001},
        )

        outbox = FileOutbox(self.outbox_dir)
        reporter = ReporterClient(teamd_url=base_url, device_token=token, outbox=outbox)
        reporter.send_heartbeat(task_id=task_id, fork_id="fk-samefam", peer_id=ids["peer_id"])
        with server.db_lock:
            db.transition_task(server.conn, task_id, "verifying", actor=ids["peer_id"])

        verdict_path = _write_verdict(
            self.verdict_dir / "fk-samefam-verdict.json",
            {
                "fork_id": "fk-samefam",
                "target_head": "999888777666",
                "decision": "pass",
                "producer_model": "claude-opus-4",
                "merge_danger": {
                    "door": "two-way",
                    "blast_radius": "Minor refactor",
                },
                "checked_commands": ["python3 -m unittest"],
                "artifacts": ["teamd/server.py"],
            },
        )
        bundle = build_evidence_bundle(
            task_id=task_id,
            fork_id="fk-samefam",
            verdict_path=verdict_path,
            assignee_model="claude-sonnet-4",
            reporter_peer_id=ids["verifier_id"],
        )
        res = reporter.submit_evidence(bundle)
        self.assertEqual(res["sent"], 0)
        self.assertEqual(res["rejected"], 1)
        self.assertEqual(res["pending"], 0)
        self.assertEqual(res["results"][0]["status"], HTTPStatus.UNPROCESSABLE_ENTITY)
        self.assertEqual(len(outbox.list_pending()), 0)

        with server.db_lock:
            task_now = db.get_task(server.conn, task_id)
        self.assertEqual(task_now["status"], "blocked")

    def test_4_sync_github_updates_drift_violation_and_merged_to_done(self) -> None:
        # First verify 400 when github_client is not configured
        server_no_gh, url_no_gh = self._start_teamd(github_client=None)
        ids_no_gh = _seed_minimal_project(server_no_gh.conn)
        code_400, err_body = _http_json(
            url_no_gh, "POST", f"/api/projects/{ids_no_gh['project_id']}/sync-github", {}
        )
        self.assertEqual(code_400, HTTPStatus.BAD_REQUEST)
        self.assertIn("GITHUB_TOKEN", err_body["error"])

        # Now start server wired to mock GitHub server on a fresh DB
        gh_mock = _MockGitHubServer()
        self._mocks.append(gh_mock)
        self.db_path = self.tmp_path / "teamd_gh.db"
        gh_client = GitHubClient(token="ghp_e2e_test", base_url=gh_mock.base_url)
        server, base_url = self._start_teamd(github_client=gh_client)
        ids = _seed_minimal_project(server.conn)

        # Create a verified task tied to PR #202 on area/web
        ts = db.now_ms()
        with server.db_lock, db.transaction(server.conn):
            server.conn.execute(
                """
                INSERT INTO tasks (
                    task_id, project_id, milestone_id, area_id, title,
                    status, pr_number, created_by, created_at, updated_at
                ) VALUES ('TSK-MERGED', ?, ?, ?, 'Web PR #202 task', 'verified', 202, 'human', ?, ?)
                """,
                (ids["project_id"], ids["milestone_id"], ids["web_area_id"], ts, ts),
            )

        code, sync_res = _http_json(
            base_url, "POST", f"/api/projects/{ids['project_id']}/sync-github", {}
        )
        self.assertEqual(code, HTTPStatus.OK)
        self.assertEqual(sync_res["synced_areas"], 2)
        self.assertEqual(sync_res["drift_warnings"], 1)
        self.assertEqual(sync_res["violations"], 1)
        self.assertEqual(sync_res["merged_tasks"], 1)
        self.assertEqual(sync_res["errors"], [])

        code, areas_resp = _http_json(
            base_url, "GET", f"/api/areas?project_id={ids['project_id']}"
        )
        self.assertEqual(code, HTTPStatus.OK)
        by_name = {a["name"]: a for a in areas_resp["areas"]}
        self.assertEqual(by_name["api"]["branch_state"], "drift_warn")
        self.assertEqual(by_name["api"]["area_violation"], 1)
        self.assertEqual(by_name["web"]["branch_state"], "merged")

        with server.db_lock:
            merged_task = db.get_task(server.conn, "TSK-MERGED")
        self.assertEqual(merged_task["status"], "done")
        self.assertEqual(merged_task["merge_sha"], "deadbeef12345678")

    def test_5_broker_dispatch_and_thread_mention_notifications(self) -> None:
        broker_mock = _MockBrokerServer()
        self._mocks.append(broker_mock)
        broker_client = BrokerClient(base_url=broker_mock.base_url, hub_token="hub-secret-e2e")

        server, base_url = self._start_teamd(
            broker_client=broker_client,
            watchdog_interval=0.05,
        )
        self.assertIsNotNone(server.watchdog)
        self.assertTrue(server.watchdog.is_running)

        ids = _seed_minimal_project(server.conn)

        # Create task and assign with dispatch_broker=True
        code, task = _http_json(
            base_url,
            "POST",
            "/api/tasks",
            {
                "project_id": ids["project_id"],
                "milestone_id": ids["milestone_id"],
                "area_id": ids["api_area_id"],
                "title": "Broker dispatched task",
                "created_by": "human",
            },
        )
        self.assertEqual(code, HTTPStatus.CREATED)
        task_id = task["task_id"]

        code, assigned = _http_json(
            base_url,
            "POST",
            f"/api/tasks/{task_id}/assign",
            {
                "assignee_id": ids["peer_id"],
                "dispatch_broker": True,
            },
        )
        self.assertEqual(code, HTTPStatus.OK)
        self.assertEqual(assigned["status"], "dispatched")
        self.assertIsNotNone(assigned["broker_msg_id"])
        self.assertEqual(len(broker_mock.sent_messages), 1)
        dispatch_msg = broker_mock.sent_messages[0]
        self.assertEqual(dispatch_msg["to_id"], ids["peer_id"])
        self.assertEqual(dispatch_msg["authorization"], "Bearer hub-secret-e2e")
        self.assertIn(f"[task:{task_id}]", dispatch_msg["text"])

        # Create thread and post a comment mentioning @area:api
        code, thread = _http_json(
            base_url,
            "POST",
            "/api/threads",
            {
                "project_id": ids["project_id"],
                "area_id": ids["web_area_id"],
                "kind": "agreement",
                "severity": "info",
                "title": "API schema alignment",
                "created_by": "human",
            },
        )
        self.assertEqual(code, HTTPStatus.CREATED)
        thread_id = thread["thread_id"]

        code, comment = _http_json(
            base_url,
            "POST",
            f"/api/threads/{thread_id}/comments",
            {
                "author": "human",
                "body": "응답 스키마 확인 부탁드립니다 @area:api",
            },
        )
        self.assertEqual(code, HTTPStatus.CREATED)
        self.assertEqual(comment["thread_id"], thread_id)
        self.assertEqual(len(broker_mock.sent_messages), 2)
        mention_msg = broker_mock.sent_messages[1]
        self.assertEqual(mention_msg["to_id"], ids["peer_id"])
        self.assertIn(f"[thread:{thread_id}]", mention_msg["text"])
        self.assertIn("@area:api", mention_msg["text"])


if __name__ == "__main__":
    unittest.main()
