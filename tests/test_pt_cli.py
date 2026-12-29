"""Mock-HTTP CLI contract tests for scripts/pt.

The tests run the real CLI as a subprocess against an in-process teamd
mock.  They intentionally use only Python's standard library so the CLI's
zero-dependency contract is exercised in the same way agents use it.
"""

from __future__ import annotations

import copy
import importlib.machinery
import importlib.util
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


def load_pt_module() -> Any:
    loader = importlib.machinery.SourceFileLoader("pt_cli_under_test", str(PT_SCRIPT))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    if spec is None:
        raise RuntimeError("cannot load scripts/pt")
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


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
        self.thread = {
            "thread_id": "TH1",
            "kind": "decision",
            "severity": "warn",
            "status": "needs_human",
            "title": "외부 API 키 대기",
            "decision_question": "외부 API 키가 도착하기 전 임시 구현을 계속할까요?",
            "waiting_on": "external",
            "waiting_reason": "외부 제공사 API 키 발급 회신 대기",
        }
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

        if method == "PATCH" and path in ("/api/areas/server", "/api/areas/client"):
            updated = {"area_id": path.rsplit("/", 1)[-1], "name": path.rsplit("/", 1)[-1]}
            updated.update(payload or {})
            return 200, updated

        if method == "GET" and path == "/api/inbox":
            return 200, {
                "total": 1,
                "items": [
                    {
                        "item_type": "decision",
                        "id": "INBOX1",
                        "ref_id": "TH1",
                        "title": self.thread["title"],
                        "decision_question": self.thread["decision_question"],
                        "waiting_on": self.thread["waiting_on"],
                        "waiting_reason": self.thread["waiting_reason"],
                    }
                ],
            }

        if method == "GET" and path == "/api/threads":
            return 200, {"threads": [copy.deepcopy(self.thread)]}

        if method == "POST" and path == "/api/threads":
            created = dict(payload or {})
            created.setdefault("thread_id", "THNEW")
            warnings = []
            if not created.get("context_summary"):
                warnings.append("context_summary is missing")
            if created.get("waiting_on") == "human" and not created.get("decision_question"):
                warnings.append("human decision_question is missing")
            if warnings:
                created["data_quality_warnings"] = warnings
            return 201, created

        if method == "PATCH" and path == "/api/threads/TH1":
            for key, value in (payload or {}).items():
                self.thread[key] = value
            return 200, copy.deepcopy(self.thread)

        if method == "GET" and path == "/api/tasks":
            return 200, {"tasks": []}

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

    def test_decide_parser_supports_legacy_create_and_update_forms(self) -> None:
        module = load_pt_module()
        parser = module.build_parser()

        legacy = parser.parse_args(["decide", "제목", "--body", "상세 본문"])
        self.assertEqual(legacy.title, "제목")
        self.assertIsNone(legacy.thread_ref)
        self.assertEqual(legacy.body, "상세 본문")

        update = parser.parse_args([
            "decide",
            "update",
            "TH1",
            "--waiting-on",
            "external",
            "--waiting-reason",
            "외부 응답 대기",
        ])
        self.assertEqual(update.title, "update")
        self.assertEqual(update.thread_ref, "TH1")
        self.assertEqual(update.waiting_on, "external")
        self.assertEqual(update.waiting_reason, "외부 응답 대기")

        repeated = parser.parse_args([
            "decide",
            "제목",
            "--option",
            "A|첫째",
            "--option",
            "*B|둘째",
        ])
        self.assertEqual(repeated.option, ["A|첫째", "*B|둘째"])

        thread_update = parser.parse_args(["thread", "update", "TH1", "--title", "새 제목"])
        self.assertEqual(thread_update.thread_id, "TH1")
        self.assertEqual(thread_update.new_title, "새 제목")

    def test_decide_create_extended_fields_sends_exact_json_payload(self) -> None:
        proc = self.run_pt(
            "decide",
            "배포 경로 선택",
            "--body",
            "배포 경로를 확정해야 합니다.",
            "--question",
            "어느 배포 경로로 진행할까요?",
            "--context",
            "두 경로의 비용과 롤백 위험이 다릅니다.",
            "--option",
            "점진 배포|트래픽을 나눠 위험을 낮춥니다",
            "--option",
            "*즉시 배포|빠르지만 롤백 준비가 필요합니다",
            "--recommend",
            "즉시 배포",
            "--approve-effect",
            "운영 배포를 시작합니다",
            "--reject-effect",
            "배포를 보류하고 점진안을 재검토합니다",
            "--waiting-on",
            "human",
            "--waiting-reason",
            "대표 승인 필요",
        )

        self.assertIn("Opened decision thread: THNEW", proc.stdout)
        self.assertNotIn("data_quality_warning", proc.stderr)
        req = self.last_request("POST", "/api/threads")
        self.assertEqual(
            req["payload"],
            {
                "project_id": "P1",
                "kind": "decision",
                "severity": "warn",
                "status": "needs_human",
                "title": "배포 경로 선택",
                "body": "배포 경로를 확정해야 합니다.",
                "created_by": "test-agent",
                "decision_question": "어느 배포 경로로 진행할까요?",
                "context_summary": "두 경로의 비용과 롤백 위험이 다릅니다.",
                "options": [
                    {
                        "id": "opt1",
                        "label": "점진 배포",
                        "detail": "트래픽을 나눠 위험을 낮춥니다",
                        "recommended": False,
                    },
                    {
                        "id": "opt2",
                        "label": "즉시 배포",
                        "detail": "빠르지만 롤백 준비가 필요합니다",
                        "recommended": True,
                    },
                ],
                "recommendation": "즉시 배포",
                "approve_effect": "운영 배포를 시작합니다",
                "reject_effect": "배포를 보류하고 점진안을 재검토합니다",
                "waiting_on": "human",
                "waiting_reason": "대표 승인 필요",
            },
        )

    def test_decide_legacy_title_body_invocation_still_posts_same_shape(self) -> None:
        proc = self.run_pt("decide", "제목", "--body", "레거시 본문")
        self.assertIn("Opened decision thread: THNEW", proc.stdout)
        self.assertIn("data_quality_warning: context_summary is missing", proc.stderr)
        req = self.last_request("POST", "/api/threads")
        self.assertEqual(
            req["payload"],
            {
                "project_id": "P1",
                "kind": "decision",
                "severity": "warn",
                "status": "needs_human",
                "title": "제목",
                "body": "레거시 본문",
                "created_by": "test-agent",
            },
        )

    def test_decide_update_sends_patch_with_waiting_context(self) -> None:
        proc = self.run_pt(
            "decide",
            "update",
            "TH1",
            "--status",
            "needs_human",
            "--title",
            "외부 API 응답 대기 중",
            "--severity",
            "critical",
            "--question",
            "키 도착 전 mock 구현을 유지할까요?",
            "--context",
            "외부 제공사 승인이 늦어지고 있습니다.",
            "--option",
            "mock 유지|검증만 분리합니다",
            "--option",
            "*작업 중지|외부 응답까지 구현을 멈춥니다",
            "--recommend",
            "작업 중지",
            "--approve-effect",
            "mock 경로를 계속 사용합니다",
            "--reject-effect",
            "구현을 중지합니다",
            "--waiting-on",
            "external",
            "--waiting-reason",
            "외부 제공사 API 키 발급 회신 대기",
        )

        self.assertIn("Updated decision thread: TH1", proc.stdout)
        req = self.last_request("PATCH", "/api/threads/TH1")
        self.assertEqual(
            req["payload"],
            {
                "status": "needs_human",
                "title": "외부 API 응답 대기 중",
                "severity": "critical",
                "decision_question": "키 도착 전 mock 구현을 유지할까요?",
                "context_summary": "외부 제공사 승인이 늦어지고 있습니다.",
                "options": [
                    {"id": "opt1", "label": "mock 유지", "detail": "검증만 분리합니다", "recommended": False},
                    {"id": "opt2", "label": "작업 중지", "detail": "외부 응답까지 구현을 멈춥니다", "recommended": True},
                ],
                "recommendation": "작업 중지",
                "approve_effect": "mock 경로를 계속 사용합니다",
                "reject_effect": "구현을 중지합니다",
                "waiting_on": "external",
                "waiting_reason": "외부 제공사 API 키 발급 회신 대기",
            },
        )

    def test_thread_update_clean_grammar_sends_patch(self) -> None:
        self.run_pt("thread", "update", "TH1", "--waiting-on", "external", "--waiting-reason", "고객 회신 대기")
        req = self.last_request("PATCH", "/api/threads/TH1")
        self.assertEqual(req["payload"], {"waiting_on": "external", "waiting_reason": "고객 회신 대기"})

    def test_area_update_resolves_name_and_patches_description_scope_owner(self) -> None:
        proc = self.run_pt(
            "area",
            "update",
            "server",
            "--desc",
            "백엔드 API와 MCP 서버 변경을 담당하는 영역",
            "--scope",
            "crates/**, scripts/pt",
            "--owner",
            "mac",
        )

        self.assertIn("Updated area: server", proc.stdout)
        patch = self.last_request("PATCH", "/api/areas/server")
        self.assertEqual(
            patch["payload"],
            {
                "description": "백엔드 API와 MCP 서버 변경을 담당하는 영역",
                "scope_globs": ["crates/**", "scripts/pt"],
                "owner_host_id": "mac",
            },
        )
        lookup = [r for r in self.server.requests if r["method"] == "GET" and r["path"] == "/api/areas"]
        self.assertTrue(lookup)
        self.assertEqual(lookup[-1]["query"].get("project_id"), ["P1"])

    def test_inbox_and_status_show_decision_and_waiting_context(self) -> None:
        inbox = self.run_pt("inbox")
        self.assertIn("decision_question: 외부 API 키가 도착하기 전 임시 구현을 계속할까요?", inbox.stdout)
        self.assertIn("waiting_on: external", inbox.stdout)
        self.assertIn("waiting_reason: 외부 제공사 API 키 발급 회신 대기", inbox.stdout)

        status = self.run_pt("status")
        self.assertIn("[Open Decisions / Threads]", status.stdout)
        self.assertIn("decision_question: 외부 API 키가 도착하기 전 임시 구현을 계속할까요?", status.stdout)
        self.assertIn("waiting_on: external", status.stdout)
        self.assertIn("waiting_reason: 외부 제공사 API 키 발급 회신 대기", status.stdout)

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

    def test_start_preserves_existing_assignee_id(self) -> None:
        self.server.task["assignee_id"] = "peer-existing"

        self.run_pt("start", "T1", "--actor", "peer-mac-claude")

        self.last_request("GET", "/api/tasks/T1")
        transition = self.last_request("POST", "/api/tasks/T1/transition")
        self.assertEqual(transition["payload"]["status"], "running")
        self.assertEqual(transition["payload"]["actor"], "peer-mac-claude")
        self.assertNotIn("assignee_id", transition["payload"])
        self.assertFalse(
            any(r["method"] == "GET" and r["path"] == "/api/devices" for r in self.server.requests),
            "pt start should not resolve actor when assignee_id is already set",
        )


class _StubDevicesClient:
    def __init__(self, devices: list[dict[str, Any]] | None = None, error: Exception | None = None) -> None:
        self._devices = devices or []
        self._error = error

    def request(self, method: str, path: str, payload: dict[str, Any] | None = None) -> dict[str, Any]:
        if method != "GET" or path != "/api/devices":
            raise AssertionError(f"unexpected request: {method} {path}")
        if self._error is not None:
            raise self._error
        return {"devices": copy.deepcopy(self._devices)}


class ResolveActorAssigneeIdTest(unittest.TestCase):
    def setUp(self) -> None:
        self.pt = load_pt_module()

    def test_exact_peer_id_match_is_case_insensitive(self) -> None:
        client = _StubDevicesClient(
            [
                {
                    "host_id": "mac",
                    "display_name": "Mac Studio",
                    "status": "active",
                    "members": [
                        {
                            "peer_id": "peer-mac-claude",
                            "display_name": "Claude Mac",
                            "host_id": "mac",
                            "role": "agent",
                            "active": True,
                        },
                        {
                            "peer_id": "peer-other",
                            "display_name": "peer-mac-claude",
                            "host_id": "win",
                            "role": "agent",
                            "active": True,
                        },
                    ],
                }
            ]
        )

        self.assertEqual(
            self.pt.resolve_actor_assignee_id(client, "  PEER-MAC-CLAUDE  "),
            "peer-mac-claude",
        )

    def test_unique_display_name_and_agent_id_match(self) -> None:
        client = _StubDevicesClient(
            [
                {
                    "host_id": "mac",
                    "display_name": "Mac Studio",
                    "status": "active",
                    "members": [
                        {
                            "peer_id": "peer-mac-claude",
                            "display_name": "Claude Mac",
                            "agent_id": "claude-code-mac",
                            "host_id": "mac",
                            "role": "agent",
                            "active": True,
                        },
                        {
                            "peer_id": "peer-win-codex",
                            "display_name": "Codex Win",
                            "agent_id": "codex-win-1",
                            "host_id": "win",
                            "role": "agent",
                            "active": True,
                        },
                    ],
                }
            ]
        )

        self.assertEqual(
            self.pt.resolve_actor_assignee_id(client, "  claude mac "),
            "peer-mac-claude",
        )
        self.assertEqual(
            self.pt.resolve_actor_assignee_id(client, "CODEX-WIN-1"),
            "peer-win-codex",
        )

    def test_host_id_and_device_name_prefer_active_worker(self) -> None:
        client = _StubDevicesClient(
            [
                {
                    "host_id": "mac",
                    "display_name": "Mac Studio",
                    "status": "active",
                    "members": [
                        {
                            "peer_id": "peer-mac-reporter",
                            "host_id": "mac",
                            "role": "reporter",
                            "active": True,
                        },
                        {
                            "peer_id": "peer-mac-verifier",
                            "host_id": "mac",
                            "role": "verifier",
                            "active": True,
                        },
                        {
                            "peer_id": "peer-mac-idle-worker",
                            "host_id": "mac",
                            "role": "agent",
                            "active": False,
                        },
                        {
                            "peer_id": "peer-mac-active-worker",
                            "host_id": "mac",
                            "role": "agent",
                            "active": True,
                        },
                    ],
                },
                {
                    "host_id": "linux",
                    "display_name": "Linux Box",
                    "status": "offline",
                    "members": [
                        {
                            "peer_id": "peer-linux-reporter",
                            "host_id": "linux",
                            "role": "reporter",
                            "active": False,
                        },
                        {
                            "peer_id": "peer-linux-worker",
                            "host_id": "linux",
                            "role": "agent",
                            "active": False,
                        },
                    ],
                },
                {
                    "host_id": "solo",
                    "display_name": "Solo Node",
                    "status": "offline",
                    "members": [
                        {
                            "peer_id": "peer-solo",
                            "host_id": "solo",
                            "role": "reporter",
                            "active": False,
                        },
                    ],
                },
            ]
        )

        self.assertEqual(self.pt.resolve_actor_assignee_id(client, "mac"), "peer-mac-active-worker")
        self.assertEqual(
            self.pt.resolve_actor_assignee_id(client, "mac studio"),
            "peer-mac-active-worker",
        )
        self.assertEqual(self.pt.resolve_actor_assignee_id(client, "linux"), "peer-linux-worker")
        self.assertEqual(self.pt.resolve_actor_assignee_id(client, "solo node"), "peer-solo")

    def test_non_member_ambiguous_and_lookup_error_return_none(self) -> None:
        client = _StubDevicesClient(
            [
                {
                    "host_id": "mac",
                    "display_name": "Mac Studio",
                    "status": "active",
                    "members": [
                        {
                            "peer_id": "peer-agent-1",
                            "display_name": "Shared Agent",
                            "agent_id": "shared-agent-id",
                            "host_id": "mac",
                            "role": "agent",
                            "active": True,
                        },
                        {
                            "peer_id": "peer-agent-2",
                            "display_name": "Shared Agent",
                            "agent_id": "shared-agent-id",
                            "host_id": "mac",
                            "role": "agent",
                            "active": True,
                        },
                    ],
                }
            ]
        )

        self.assertIsNone(self.pt.resolve_actor_assignee_id(client, None))
        self.assertIsNone(self.pt.resolve_actor_assignee_id(client, "   "))
        # Must not substring-match "peer-agent-1", "Shared Agent", or role "agent"
        self.assertIsNone(self.pt.resolve_actor_assignee_id(client, "agent"))
        self.assertIsNone(self.pt.resolve_actor_assignee_id(client, "shared agent"))
        self.assertIsNone(self.pt.resolve_actor_assignee_id(client, "shared-agent-id"))
        self.assertIsNone(self.pt.resolve_actor_assignee_id(client, "mac"))
        self.assertIsNone(self.pt.resolve_actor_assignee_id(client, "mac studio"))

        error_client = _StubDevicesClient(error=RuntimeError("teamd unreachable"))
        self.assertIsNone(self.pt.resolve_actor_assignee_id(error_client, "peer-agent-1"))


if __name__ == "__main__":
    unittest.main()
