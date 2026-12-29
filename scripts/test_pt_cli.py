#!/usr/bin/env python3
"""Unit tests for target_head handling in scripts/pt."""

from __future__ import annotations

import http.server
import importlib.machinery
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from typing import Any
from unittest import mock

PT_PATH = Path(__file__).resolve().with_name("pt")


def load_pt_module() -> Any:
    loader = importlib.machinery.SourceFileLoader("pt_cli_mod", str(PT_PATH))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    assert spec is not None
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


def init_temp_git_repo(path: Path) -> str:
    env = {
        **os.environ,
        "GIT_AUTHOR_NAME": "Test User",
        "GIT_AUTHOR_EMAIL": "test@example.invalid",
        "GIT_COMMITTER_NAME": "Test User",
        "GIT_COMMITTER_EMAIL": "test@example.invalid",
    }
    subprocess.run(["git", "init", "-q"], cwd=path, env=env, check=True)
    (path / "README.md").write_text("hello\n", encoding="utf-8")
    subprocess.run(["git", "add", "README.md"], cwd=path, env=env, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial commit"], cwd=path, env=env, check=True)
    return subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=path, env=env, text=True
    ).strip()


class MockHubServer:
    """Minimal HTTP server recording transition and MCP heartbeat payloads."""

    def __init__(self, *, echo_target_head: bool = True) -> None:
        self.echo_target_head = echo_target_head
        self.requests: list[dict[str, Any]] = []
        self.tasks: dict[str, dict[str, Any]] = {
            "T-1": {
                "task_id": "T-1",
                "title": "Sample task",
                "status": "queued",
                "assignee_id": "worker-1",
                "fork_id": None,
            }
        }
        self._lock = threading.Lock()
        hub = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def _send_json(self, code: int, obj: dict[str, Any]) -> None:
                raw = json.dumps(obj).encode("utf-8")
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def _read_json(self) -> dict[str, Any]:
                length = int(self.headers.get("Content-Length") or "0")
                if not length:
                    return {}
                return json.loads(self.rfile.read(length).decode("utf-8"))

            def do_GET(self) -> None:  # noqa: N802
                with hub._lock:
                    hub.requests.append({"method": "GET", "path": self.path, "payload": None})
                    if self.path == "/api/tasks":
                        self._send_json(200, {"tasks": list(hub.tasks.values())})
                        return
                    if self.path.startswith("/api/tasks/"):
                        tid = self.path.rsplit("/", 1)[-1]
                        task = hub.tasks.get(tid)
                        if task is None:
                            self._send_json(404, {"error": "not found"})
                            return
                        self._send_json(200, dict(task))
                        return
                self._send_json(404, {"error": "not found"})

            def do_POST(self) -> None:  # noqa: N802
                payload = self._read_json()
                with hub._lock:
                    hub.requests.append({"method": "POST", "path": self.path, "payload": payload})
                    if self.path.startswith("/api/tasks/") and self.path.endswith("/transition"):
                        tid = self.path.split("/")[3]
                        task = hub.tasks.setdefault(tid, {"task_id": tid, "assignee_id": "worker-1"})
                        task["status"] = payload.get("status", task.get("status"))
                        # Older hubs ignore unknown fields such as target_head.
                        if hub.echo_target_head and "target_head" in payload:
                            task["target_head"] = payload["target_head"]
                        resp = {
                            "task_id": tid,
                            "status": task["status"],
                            "assignee_id": task.get("assignee_id"),
                        }
                        if hub.echo_target_head and "target_head" in task:
                            resp["target_head"] = task["target_head"]
                        self._send_json(200, resp)
                        return
                    if self.path == "/mcp":
                        params = payload.get("params") or {}
                        args = params.get("arguments") or {}
                        tid = args.get("task_id", "T-1")
                        task = hub.tasks.setdefault(tid, {"task_id": tid, "assignee_id": "worker-1"})
                        if args.get("fork_id"):
                            task["fork_id"] = args["fork_id"]
                        if hub.echo_target_head and "target_head" in args:
                            task["target_head"] = args["target_head"]
                        self._send_json(
                            200,
                            {
                                "jsonrpc": "2.0",
                                "id": payload.get("id", 1),
                                "result": {
                                    "isError": False,
                                    "structuredContent": {"task": dict(task)},
                                },
                            },
                        )
                        return
                self._send_json(404, {"error": "not found"})

            def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
                return

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.base_url = f"http://127.0.0.1:{self.server.server_port}"
        self._thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self._thread.start()

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self._thread.join(timeout=5)

    def posts(self, path: str) -> list[dict[str, Any]]:
        with self._lock:
            return [r["payload"] for r in self.requests if r["method"] == "POST" and r["path"] == path]


class PtTargetHeadTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory(prefix="pt-target-head-")
        self.tmp_path = Path(self.tmp.name)
        self.hub = MockHubServer()

    def tearDown(self) -> None:
        self.hub.close()
        self.tmp.cleanup()

    def _run_pt(
        self,
        *args: str,
        cwd: Path,
        env_overrides: dict[str, str] | None = None,
    ) -> subprocess.CompletedProcess[str]:
        env = {
            k: v
            for k, v in os.environ.items()
            if k not in {
                "TEAMD_ACCESS_TOKEN",
                "TEAMD_LOCAL_TOKEN",
                "TEAMD_USER",
                "TEAMD_PASSWORD",
                "DGATE_FORK_ID",
                "FORK_ID",
            }
        }
        env["HOME"] = str(self.tmp_path / "empty-home")
        if env_overrides:
            env.update(env_overrides)
        return subprocess.run(
            [sys.executable, str(PT_PATH), "--url", self.hub.base_url, *args],
            cwd=cwd,
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )

    def test_start_and_verify_include_git_head_in_repo(self) -> None:
        repo = self.tmp_path / "repo"
        repo.mkdir()
        head_sha = init_temp_git_repo(repo)
        self.assertEqual(len(head_sha), 40)

        start_res = self._run_pt("start", "T-1", "--actor", "worker-1", cwd=repo)
        self.assertEqual(start_res.returncode, 0, msg=start_res.stderr)
        self.assertEqual(start_res.stderr, "")

        verify_res = self._run_pt("verify", "T-1", "--actor", "worker-1", cwd=repo)
        self.assertEqual(verify_res.returncode, 0, msg=verify_res.stderr)
        self.assertEqual(verify_res.stderr, "")

        transitions = self.hub.posts("/api/tasks/T-1/transition")
        self.assertEqual(len(transitions), 2)
        self.assertEqual(transitions[0]["status"], "running")
        self.assertEqual(transitions[0]["target_head"], head_sha)
        self.assertEqual(transitions[1]["status"], "verifying")
        self.assertEqual(transitions[1]["target_head"], head_sha)

    def test_start_and_verify_forward_target_head_with_fork_id_heartbeat(self) -> None:
        repo = self.tmp_path / "repo-hb"
        repo.mkdir()
        head_sha = init_temp_git_repo(repo)

        res = self._run_pt(
            "start",
            "T-1",
            "--actor",
            "worker-1",
            "--fork-id",
            "fk-test-1",
            cwd=repo,
        )
        self.assertEqual(res.returncode, 0, msg=res.stderr)
        self.assertEqual(res.stderr, "")

        transitions = self.hub.posts("/api/tasks/T-1/transition")
        self.assertEqual(transitions[-1]["target_head"], head_sha)

        mcp_calls = self.hub.posts("/mcp")
        self.assertEqual(len(mcp_calls), 1)
        hb_args = mcp_calls[0]["params"]["arguments"]
        self.assertEqual(hb_args["fork_id"], "fk-test-1")
        self.assertEqual(hb_args["phase"], "start")
        self.assertEqual(hb_args["target_head"], head_sha)

        verify_res = self._run_pt(
            "verify",
            "T-1",
            "--actor",
            "worker-1",
            "--fork-id",
            "fk-test-1",
            cwd=repo,
        )
        self.assertEqual(verify_res.returncode, 0, msg=verify_res.stderr)
        transitions = self.hub.posts("/api/tasks/T-1/transition")
        self.assertEqual(transitions[-1]["target_head"], head_sha)

    def test_explicit_target_head_overrides_git_head(self) -> None:
        repo = self.tmp_path / "repo-explicit"
        repo.mkdir()
        head_sha = init_temp_git_repo(repo)
        override_sha = "1" * 40
        self.assertNotEqual(override_sha, head_sha)

        start_res = self._run_pt(
            "start",
            "T-1",
            "--actor",
            "worker-1",
            "--target-head",
            override_sha,
            cwd=repo,
        )
        self.assertEqual(start_res.returncode, 0, msg=start_res.stderr)

        verify_res = self._run_pt(
            "verify",
            "T-1",
            "--actor",
            "worker-1",
            "--target-head",
            override_sha,
            cwd=repo,
        )
        self.assertEqual(verify_res.returncode, 0, msg=verify_res.stderr)

        transitions = self.hub.posts("/api/tasks/T-1/transition")
        self.assertEqual(transitions[0]["target_head"], override_sha)
        self.assertEqual(transitions[1]["target_head"], override_sha)

    def test_start_and_verify_outside_git_repo_omit_target_head(self) -> None:
        plain_dir = self.tmp_path / "not-a-repo"
        plain_dir.mkdir()

        start_res = self._run_pt("start", "T-1", "--actor", "worker-1", cwd=plain_dir)
        self.assertEqual(start_res.returncode, 0, msg=start_res.stderr)
        self.assertEqual(start_res.stderr, "")

        verify_res = self._run_pt("verify", "T-1", "--actor", "worker-1", cwd=plain_dir)
        self.assertEqual(verify_res.returncode, 0, msg=verify_res.stderr)
        self.assertEqual(verify_res.stderr, "")

        transitions = self.hub.posts("/api/tasks/T-1/transition")
        self.assertEqual(len(transitions), 2)
        self.assertNotIn("target_head", transitions[0])
        self.assertNotIn("target_head", transitions[1])

    def test_start_and_verify_when_git_unavailable_omit_target_head(self) -> None:
        repo = self.tmp_path / "repo-no-git"
        repo.mkdir()
        init_temp_git_repo(repo)
        empty_bin = self.tmp_path / "empty-bin"
        empty_bin.mkdir()

        start_res = self._run_pt(
            "start",
            "T-1",
            "--actor",
            "worker-1",
            cwd=repo,
            env_overrides={"PATH": str(empty_bin)},
        )
        self.assertEqual(start_res.returncode, 0, msg=start_res.stderr)
        self.assertEqual(start_res.stderr, "")

        verify_res = self._run_pt(
            "verify",
            "T-1",
            "--actor",
            "worker-1",
            cwd=repo,
            env_overrides={"PATH": str(empty_bin)},
        )
        self.assertEqual(verify_res.returncode, 0, msg=verify_res.stderr)
        self.assertEqual(verify_res.stderr, "")

        transitions = self.hub.posts("/api/tasks/T-1/transition")
        self.assertEqual(len(transitions), 2)
        self.assertNotIn("target_head", transitions[0])
        self.assertNotIn("target_head", transitions[1])

    def test_detect_git_head_returns_none_on_error(self) -> None:
        pt_mod = load_pt_module()
        with mock.patch.object(pt_mod.subprocess, "check_output", side_effect=FileNotFoundError):
            self.assertIsNone(pt_mod.detect_git_head())
        with mock.patch.object(
            pt_mod.subprocess,
            "check_output",
            side_effect=subprocess.TimeoutExpired(cmd=["git", "rev-parse", "HEAD"], timeout=2),
        ):
            self.assertIsNone(pt_mod.detect_git_head())
        with mock.patch.object(pt_mod.subprocess, "check_output", return_value="   \n"):
            self.assertIsNone(pt_mod.detect_git_head())

    def test_compatible_with_older_hub_ignoring_target_head(self) -> None:
        older_hub = MockHubServer(echo_target_head=False)
        self.addCleanup(older_hub.close)
        repo = self.tmp_path / "repo-older-hub"
        repo.mkdir()
        head_sha = init_temp_git_repo(repo)

        env = {
            k: v
            for k, v in os.environ.items()
            if k not in {
                "TEAMD_ACCESS_TOKEN",
                "TEAMD_LOCAL_TOKEN",
                "TEAMD_USER",
                "TEAMD_PASSWORD",
                "DGATE_FORK_ID",
                "FORK_ID",
            }
        }
        env["HOME"] = str(self.tmp_path / "empty-home")

        for cmd, expected_status in (("start", "running"), ("verify", "verifying")):
            res = subprocess.run(
                [sys.executable, str(PT_PATH), "--url", older_hub.base_url, "--json", cmd, "T-1", "--actor", "worker-1"],
                cwd=repo,
                env=env,
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(res.returncode, 0, msg=res.stderr)
            self.assertEqual(res.stderr, "")
            body = json.loads(res.stdout)
            self.assertEqual(body["status"], expected_status)
            self.assertNotIn("target_head", body)

        transitions = older_hub.posts("/api/tasks/T-1/transition")
        self.assertEqual(len(transitions), 2)
        self.assertEqual(transitions[0]["target_head"], head_sha)
        self.assertEqual(transitions[1]["target_head"], head_sha)

    def test_block_does_not_include_target_head(self) -> None:
        repo = self.tmp_path / "repo-block"
        repo.mkdir()
        init_temp_git_repo(repo)

        res = self._run_pt("block", "T-1", "--actor", "worker-1", cwd=repo)
        self.assertEqual(res.returncode, 0, msg=res.stderr)
        transitions = self.hub.posts("/api/tasks/T-1/transition")
        self.assertEqual(len(transitions), 1)
        self.assertEqual(transitions[0]["status"], "blocked")
        self.assertNotIn("target_head", transitions[0])


if __name__ == "__main__":
    unittest.main()
