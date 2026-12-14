"""Mock-HTTP CLI contract tests for scripts/pt.

The tests run the real CLI as a subprocess against an in-process teamd
mock.  They intentionally use only Python's standard library so the CLI's
zero-dependency contract is exercised in the same way agents use it.
"""

from __future__ import annotations

import copy
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
PT_SCRIPT = ROOT / "scripts" / "pt"


class _MockTeamdServer(ThreadingHTTPServer):
    allow_reuse_address = True
    daemon_threads = True

    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.requests: list[dict[str, Any]] = []
        self.task: dict[str, Any] = {
            "task_id": "T1",
            "title": "Existing task",
            "status": "running",
            "acceptance_criteria": [
                {"text": "Alpha gate", "done": False},
                {"text": "Beta item", "done": True},
                {"text": "Gamma gate", "done": False},
            ],
        }
        self.members = [
            {
                "peer_id": "peer-mac-claude",
                "display_name": "Claude Mac",
                "host_id": "mac",
                "role": "agent",
                "active": True,
            },
            {
                "peer_id": "peer-win-codex",
                "display_name": "Codex Windows",
                "host_id": "win",
                "role": "agent",
                "active": False,
            },
        ]
        self.devices = [
            {
                "host_id": "mac",
                "display_name": "Mac Studio",
                "status": "active",
                "in_project": True,
                "members": [self.members[0]],
            },
            {
                "host_id": "win",
                "display_name": "Windows PC",
                "status": "offline",
                "in_project": False,
                "members": [self.members[1]],
            },
        ]
        self.participants = [
            {
                "peer_id": "peer-mac-claude",
                "display_name": "Claude Mac",
                "project_role": "owner",
                "owned_area_ids": ["server"],
                "active_tasks": [{"task_id": "T1"}],
                "host_id": "mac",
                "host_name": "Mac Studio",
                "online": True,
            }
        ]
        self.timeline_entries = [
            {"type": "worklog", "author": "agent", "body": "first work"},
            {"type": "comment", "author": "human", "body": "please review"},
            {
                "type": "worklog",
                "author": "agent",
                "body": "second work",
                "mentions": ["peer-mac-claude"],
                "evidence_ref": "ev-1",
            },
            {"type": "audit", "actor": "system", "event": "status changed"},
            {"type": "evidence", "reporter": "verifier", "verdict": "pass"},
        ]
        super().__init__(("127.0.0.1", 0), _MockTeamdHandler)

    @property
    def url(self) -> str:
        host, port = self.server_address[:2]
        return f"http://{host}:{port}"

    def dispatch(
        self,
        method: str,
        path: str,
        query: dict[str, list[str]],
        payload: dict[str, Any] | None,
    ) -> tuple[int, dict[str, Any]]:
        if method == "GET" and path == "/api/projects":
            return 200, {
                "projects": [
                    {
                        "project_id": "P1",
                        "name": "peers-team",
                        "repo": "insightflo/peers-team",
                        "status": "active",
                        "summary": {"pct": 0, "task_done": 0, "task_total": 0, "area_count": 2},
                    }
                ]
            }

        if method == "GET" and path == "/api/milestones":
            return 200, {"milestones": [{"milestone_id": "M1", "title": "Milestone", "status": "active"}]}

        if method == "GET" and path == "/api/devices":
            data: dict[str, Any] = {"devices": copy.deepcopy(self.devices)}
            if query.get("project_id"):
                data["project_participants"] = copy.deepcopy(self.participants)
            return 200, data

        if method == "GET" and path == "/api/areas":
            return 200, {
                "areas": [
                    {
                        "area_id": "server",
                        "name": "server",
                        "branch": "agx/server",
                        "approved_by": "human",
                        "owner_host_id": "mac",
                    },
                    {
                        "area_id": "client",
                        "name": "client",
                        "branch": "agx/client",
                        "approved_by": None,
                        "owner_host_id": None,
                    },
                ]
            }

        if method == "GET" and path == "/api/areas/server/commits":
            return 200, {
                "branch": "agx/server",
                "commits": [
                    {"sha": "1111111111", "short_sha": "1111111", "author": "devin", "message": "srv one"},
                    {"sha": "2222222222", "short_sha": "2222222", "author": "claude", "message": "srv two"},
                    {"sha": "3333333333", "short_sha": "3333333", "author": "codex", "message": "srv three"},
                ],
                "pr_title": "Server sync",
                "pr_additions": 120,
                "pr_deletions": 20,
                "pr_changed_files": 4,
                "ci_checks": [
                    {"conclusion": "success"},
                    {"conclusion": "success"},
                    {"conclusion": "failure"},
                ],
            }

        if method == "GET" and path == "/api/areas/client/commits":
            return 200, {
                "branch": "agx/client",
                "commits": [
                    {"sha": "4444444444", "short_sha": "4444444", "author": "gemini", "message": "client one"},
                ],
                "ci_status": "passing",
            }

        if method == "GET" and path == "/api/tasks/T1":
            return 200, copy.deepcopy(self.task)

        if method == "GET" and path == "/api/tasks/T1/timeline":
            return 200, {"task_id": "T1", "entries": copy.deepcopy(self.timeline_entries)}

        if method == "POST" and path == "/api/tasks":
            created = dict(payload or {})
            created.setdefault("task_id", "TNEW")
            created.setdefault("status", "queued")
            return 201, created

        if method == "PATCH" and path == "/api/tasks/T1":
            for key, value in (payload or {}).items():
                if key != "actor":
                    self.task[key] = value
            return 200, copy.deepcopy(self.task)

        if method == "POST" and path == "/api/tasks/T1/comments":
            entry = {"entry_id": "C1"}
            entry.update(payload or {})
            return 201, entry

        if method == "POST" and path == "/api/tasks/T1/transition":
            status = str((payload or {}).get("status") or "running")
            self.task["status"] = status
            return 200, {"task_id": "T1", "status": status}

        if method == "POST" and path == "/api/projects/P1/members":
            return 200, {"ok": True, "member": payload or {}}

        if method == "DELETE" and path.startswith("/api/projects/P1/members/"):
            peer_id = path.rsplit("/", 1)[-1]
            return 200, {"ok": True, "project_id": "P1", "removed": peer_id}

        return 404, {"error": f"unmocked {method} {path}"}


class _MockTeamdHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
        return

    @property
    def mock_server(self) -> _MockTeamdServer:
        return self.server  # type: ignore[return-value]

    def _send_json(self, status: int, body: dict[str, Any]) -> None:
        raw = json.dumps(body, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def _handle(self) -> None:
        parsed = urllib.parse.urlsplit(self.path)
        query = urllib.parse.parse_qs(parsed.query)
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length) if length else b""
        payload = json.loads(raw.decode("utf-8")) if raw else None
        record = {
            "method": self.command,
            "path": parsed.path,
            "query": query,
            "payload": payload,
        }
        with self.mock_server.lock:
            self.mock_server.requests.append(record)
            status, body = self.mock_server.dispatch(self.command, parsed.path, query, payload)
        self._send_json(status, body)

    def do_GET(self) -> None:  # noqa: N802
        self._handle()

    def do_POST(self) -> None:  # noqa: N802
        self._handle()

    def do_PATCH(self) -> None:  # noqa: N802
        self._handle()

    def do_DELETE(self) -> None:  # noqa: N802
        self._handle()


class PtCliTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self.server = _MockTeamdServer()
        self._thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self._thread.start()

        self.env = os.environ.copy()
        self.env.update(
            {
                "TEAMD_ACCESS_TOKEN": "test-token",
                "TEAMD_ACTOR": "test-agent",
                "TEAMD_PROJECT": "P1",
                "NO_PROXY": "*",
                "no_proxy": "*",
            }
        )
        for key in (
            "TEAMD_USER",
            "TEAMD_PASSWORD",
            "TEAMD_LOCAL_TOKEN",
            "TEAMD_DB_PATH",
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ):
            self.env.pop(key, None)

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self._thread.join(timeout=3)
        self._tmpdir.cleanup()

    def run_pt(self, *args: str, expected: int = 0) -> subprocess.CompletedProcess[str]:
        cmd = [sys.executable, str(PT_SCRIPT), "--url", self.server.url, *args]
        proc = subprocess.run(
            cmd,
            cwd=str(ROOT),
            env=self.env,
            text=True,
            capture_output=True,
            timeout=10,
        )
        if proc.returncode != expected:
            self.fail(
                f"pt {' '.join(args)} exited {proc.returncode}, expected {expected}\n"
                f"stdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
            )
        return proc

    def stdout_json(self, proc: subprocess.CompletedProcess[str]) -> dict[str, Any]:
        try:
            return json.loads(proc.stdout)
        except json.JSONDecodeError as exc:
            self.fail(f"stdout was not JSON ({exc}): {proc.stdout!r}")

    def last_request(self, method: str, path: str) -> dict[str, Any]:
        matches = [r for r in self.server.requests if r["method"] == method and r["path"] == path]
        self.assertTrue(matches, f"missing {method} {path}; requests={self.server.requests!r}")
        return matches[-1]

    def test_task_add_extended_fields_and_repeated_criteria(self) -> None:
        proc = self.run_pt(
            "task",
            "add",
            "Implement CLI sync",
            "--area",
            "server",
            "-p",
            "P1",
            "-m",
            "M1",
            "--description",
            "Detailed description",
            "--spec-url",
            "https://example.com/spec",
            "--spec-path",
            "docs/spec.md",
            "--issue-url",
            "https://github.com/example/repo/issues/42",
            "--issue-number",
            "42",
            "--criteria",
            "compile passes",
            "--criteria",
            "tests pass",
        )

        self.assertIn("Created task: TNEW", proc.stdout)
        req = self.last_request("POST", "/api/tasks")
        payload = req["payload"]
        self.assertEqual(payload["project_id"], "P1")
        self.assertEqual(payload["milestone_id"], "M1")
        self.assertEqual(payload["description"], "Detailed description")
        self.assertEqual(payload["spec_url"], "https://example.com/spec")
        self.assertEqual(payload["spec_path"], "docs/spec.md")
        self.assertEqual(payload["issue_url"], "https://github.com/example/repo/issues/42")
        self.assertEqual(payload["issue_number"], 42)
        self.assertEqual(
            payload["acceptance_criteria"],
            [
                {"text": "compile passes", "done": False},
                {"text": "tests pass", "done": False},
            ],
        )

    def test_task_add_json_mode(self) -> None:
        proc = self.run_pt(
            "task",
            "add",
            "JSON task",
            "--area",
            "server",
            "-p",
            "P1",
            "-m",
            "M1",
            "--json",
        )
        data = self.stdout_json(proc)
        self.assertEqual(data["task_id"], "TNEW")
        self.assertEqual(data["title"], "JSON task")
        self.assertEqual(data["project_id"], "P1")

    def test_task_add_rejects_javascript_urls_before_http(self) -> None:
        for flag in ("--spec-url", "--issue-url"):
            self.server.requests.clear()
            proc = self.run_pt(
                "task",
                "add",
                "Bad URL",
                "--area",
                "server",
                "-p",
                "P1",
                "-m",
                "M1",
                flag,
                "javascript:alert(1)",
                expected=1,
            )
            self.assertIn(f"invalid {flag}", proc.stderr)
            self.assertIn("http:// or https://", proc.stderr)
            self.assertFalse(
                any(r["method"] == "POST" and r["path"] == "/api/tasks" for r in self.server.requests),
                f"{flag} rejection should happen before POST /api/tasks",
            )

    def test_task_update_all_detail_fields_json(self) -> None:
        proc = self.run_pt(
            "task",
            "update",
            "T1",
            "--title",
            "Updated title",
            "--desc",
            "Updated description",
            "--spec-url",
            "https://spec.example.com/v2",
            "--spec-path",
            "specs/v2.md",
            "--issue-url",
            "https://github.com/example/repo/issues/99",
            "--issue-number",
            "99",
            "--priority",
            "P0",
            "--area",
            "client",
            "-m",
            "M2",
            "--actor",
            "reviewer",
            "--json",
        )

        data = self.stdout_json(proc)
        self.assertEqual(data["title"], "Updated title")
        req = self.last_request("PATCH", "/api/tasks/T1")
        payload = req["payload"]
        self.assertEqual(payload["actor"], "reviewer")
        self.assertEqual(payload["title"], "Updated title")
        self.assertEqual(payload["description"], "Updated description")
        self.assertEqual(payload["spec_url"], "https://spec.example.com/v2")
        self.assertEqual(payload["spec_path"], "specs/v2.md")
        self.assertEqual(payload["issue_url"], "https://github.com/example/repo/issues/99")
        self.assertEqual(payload["issue_number"], 99)
        self.assertEqual(payload["priority"], "P0")
        self.assertEqual(payload["area_id"], "client")
        self.assertEqual(payload["milestone_id"], "M2")
        self.assertNotIn("acceptance_criteria", payload)

    def test_task_update_check_and_uncheck_by_index(self) -> None:
        proc = self.run_pt(
            "task",
            "update",
            "T1",
            "--desc",
            "criteria update",
            "--check",
            "1",
            "--uncheck",
            "2",
            "--json",
        )

        data = self.stdout_json(proc)
        expected = [
            {"text": "Alpha gate", "done": True},
            {"text": "Beta item", "done": False},
            {"text": "Gamma gate", "done": False},
        ]
        self.assertEqual(data["acceptance_criteria"], expected)
        self.last_request("GET", "/api/tasks/T1")
        patch = self.last_request("PATCH", "/api/tasks/T1")
        self.assertEqual(patch["payload"]["description"], "criteria update")
        self.assertEqual(patch["payload"]["acceptance_criteria"], expected)

    def test_task_update_check_by_case_insensitive_text(self) -> None:
        proc = self.run_pt("task", "update", "T1", "--check", "GATE", "--json")
        data = self.stdout_json(proc)
        self.assertEqual(
            data["acceptance_criteria"],
            [
                {"text": "Alpha gate", "done": True},
                {"text": "Beta item", "done": True},
                {"text": "Gamma gate", "done": False},
            ],
        )

    def test_task_update_replaces_criteria(self) -> None:
        self.run_pt(
            "task",
            "update",
            "T1",
            "--criteria",
            "new gate one",
            "--criteria",
            "new gate two",
        )
        patch = self.last_request("PATCH", "/api/tasks/T1")
        self.assertEqual(
            patch["payload"]["acceptance_criteria"],
            [
                {"text": "new gate one", "done": False},
                {"text": "new gate two", "done": False},
            ],
        )
        self.assertFalse(
            any(r["method"] == "GET" and r["path"] == "/api/tasks/T1" for r in self.server.requests),
            "replacement criteria should not require fetching existing criteria",
        )

    def test_task_update_rejects_invalid_urls(self) -> None:
        for flag in ("--spec-url", "--issue-url"):
            self.server.requests.clear()
            proc = self.run_pt("task", "update", "T1", flag, "ftp://example.invalid/x", expected=1)
            self.assertIn(f"invalid {flag}", proc.stderr)
            self.assertFalse(any(r["method"] == "PATCH" for r in self.server.requests))

    def test_task_log_worklog_blocker_evidence_mentions_and_json(self) -> None:
        proc = self.run_pt(
            "task",
            "log",
            "T1",
            "Implemented update",
            "--kind",
            "worklog",
            "--evidence",
            "evidence-1",
            "--mentions",
            "peer-one, peer-two",
            "--json",
        )
        data = self.stdout_json(proc)
        self.assertEqual(data["entry_kind"], "worklog")
        req = self.last_request("POST", "/api/tasks/T1/comments")
        self.assertEqual(
            req["payload"],
            {
                "author": "test-agent",
                "body": "Implemented update",
                "entry_kind": "worklog",
                "mentions": ["peer-one", "peer-two"],
                "evidence_ref": "evidence-1",
            },
        )

        blocker = self.run_pt("task", "log", "T1", "Blocked on review", "--kind", "blocker")
        self.assertIn("Logged blocker on T1", blocker.stdout)
        req = self.last_request("POST", "/api/tasks/T1/comments")
        self.assertEqual(req["payload"]["entry_kind"], "blocker")
        self.assertEqual(req["payload"]["body"], "Blocked on review")

    def test_task_timeline_all_filter_limit_and_json(self) -> None:
        all_entries = self.run_pt("task", "timeline", "T1")
        self.assertIn("[worklog] agent: first work", all_entries.stdout)
        self.assertIn("[comment] human: please review", all_entries.stdout)
        self.assertIn("mentions=peer-mac-claude", all_entries.stdout)
        self.assertIn("evidence=ev-1", all_entries.stdout)
        self.assertIn("[audit] system: status changed", all_entries.stdout)
        self.assertIn("[evidence] verifier: pass", all_entries.stdout)

        worklogs = self.run_pt("task", "timeline", "T1", "--kind", "worklog")
        self.assertIn("first work", worklogs.stdout)
        self.assertIn("second work", worklogs.stdout)
        self.assertNotIn("please review", worklogs.stdout)
        self.assertNotIn("status changed", worklogs.stdout)

        limited = self.run_pt("task", "timeline", "T1", "--kind", "worklog", "--limit", "1", "--json")
        data = self.stdout_json(limited)
        self.assertEqual(len(data["entries"]), 1)
        self.assertEqual(data["entries"][0]["body"], "second work")
        self.last_request("GET", "/api/tasks/T1/timeline")

    def test_areas_commits_limit_and_pr_ci_human_output(self) -> None:
        proc = self.run_pt("areas", "-p", "P1", "--commits", "--limit", "2")
        self.assertIn("server", proc.stdout)
        self.assertIn("1111111 devin srv one", proc.stdout)
        self.assertIn("2222222 claude srv two", proc.stdout)
        self.assertNotIn("3333333 codex srv three", proc.stdout)
        self.assertIn("PR: Server sync", proc.stdout)
        self.assertIn("diff: +120/-20, files=4", proc.stdout)
        self.assertIn("CI: 2/3 passing, 1 failing", proc.stdout)
        self.last_request("GET", "/api/areas/server/commits")
        self.last_request("GET", "/api/areas/client/commits")

    def test_areas_single_area_commits_json(self) -> None:
        proc = self.run_pt(
            "areas",
            "-p",
            "P1",
            "--commits",
            "--area",
            "server",
            "--limit",
            "1",
            "--json",
        )
        data = self.stdout_json(proc)
        self.assertEqual(len(data["areas"]), 1)
        self.assertEqual(data["areas"][0]["area_id"], "server")
        self.assertEqual(len(data["areas"][0]["commits"]), 1)
        self.assertEqual(data["areas"][0]["commits"][0]["message"], "srv one")
        self.last_request("GET", "/api/areas/server/commits")
        self.assertFalse(any(r["path"] == "/api/areas/client/commits" for r in self.server.requests))

    def test_roster_list_human_and_json(self) -> None:
        human = self.run_pt("roster", "-p", "P1")
        self.assertIn("Roster for P1", human.stdout)
        self.assertIn("Claude Mac (peer-mac-claude)", human.stdout)
        self.assertIn("role=owner", human.stdout)
        self.assertIn("areas=server", human.stdout)
        self.assertIn("active_tasks=1(T1)", human.stdout)
        self.assertIn("host=Mac Studio", human.stdout)
        self.assertIn("[online]", human.stdout)

        proc = self.run_pt("roster", "list", "-p", "P1", "--json")
        data = self.stdout_json(proc)
        self.assertEqual(data["project_participants"][0]["peer_id"], "peer-mac-claude")
        req = self.last_request("GET", "/api/devices")
        self.assertEqual(req["query"].get("project_id"), ["P1"])

    def test_roster_add_resolves_friendly_name_and_posts_json(self) -> None:
        proc = self.run_pt(
            "roster",
            "add",
            "Claude Mac",
            "-p",
            "P1",
            "--role",
            "owner",
            "--areas",
            "server, client",
            "--notes",
            "primary reviewer",
            "--json",
        )
        data = self.stdout_json(proc)
        self.assertEqual(data["member"]["peer_id"], "peer-mac-claude")
        post = self.last_request("POST", "/api/projects/P1/members")
        self.assertEqual(
            post["payload"],
            {
                "peer_id": "peer-mac-claude",
                "project_role": "owner",
                "owned_area_ids": ["server", "client"],
                "notes": "primary reviewer",
            },
        )
        resolution = [r for r in self.server.requests if r["method"] == "GET" and r["path"] == "/api/devices" and not r["query"]]
        self.assertTrue(resolution, "friendly-name resolution should read the unscoped device member list")

    def test_roster_remove_uses_delete_and_json(self) -> None:
        proc = self.run_pt("roster", "remove", "peer-mac-claude", "-p", "P1", "--json")
        data = self.stdout_json(proc)
        self.assertEqual(data["removed"], "peer-mac-claude")
        self.last_request("DELETE", "/api/projects/P1/members/peer-mac-claude")

    def test_devices_project_human_and_json(self) -> None:
        human = self.run_pt("devices", "--project", "P1")
        self.assertIn("Mac Studio", human.stdout)
        self.assertIn("[in-project]", human.stdout)
        self.assertIn("participants=Claude Mac:owner/tasks=1", human.stdout)

        proc = self.run_pt("devices", "--project", "P1", "--json")
        data = self.stdout_json(proc)
        self.assertTrue(data["devices"][0]["in_project"])
        self.assertEqual(data["project_participants"][0]["display_name"], "Claude Mac")
        req = self.last_request("GET", "/api/devices")
        self.assertEqual(req["query"].get("project_id"), ["P1"])

    def test_existing_commands_still_work(self) -> None:
        projects = self.run_pt("projects")
        self.assertIn("P1", projects.stdout)
        self.assertIn("insightflo/peers-team", projects.stdout)

        members = self.run_pt("members")
        self.assertIn("peer-mac-claude", members.stdout)
        self.assertIn("Claude Mac", members.stdout)

        started = self.run_pt("start", "T1")
        self.assertIn("Task T1 -> [running]", started.stdout)
        transition = self.last_request("POST", "/api/tasks/T1/transition")
        self.assertEqual(transition["payload"]["status"], "running")
        self.assertEqual(transition["payload"]["actor"], "test-agent")


if __name__ == "__main__":
    unittest.main()
