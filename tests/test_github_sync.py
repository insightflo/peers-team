"""Tests for teamd.github_sync using a local ThreadingHTTPServer mock GitHub API."""

from __future__ import annotations

import json
import tempfile
import threading
import unittest
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

from teamd import db
from teamd.github_sync import (
    GitHubClient,
    GitHubSyncLoop,
    find_area_violations,
    match_scope_glob,
    summarize_check_runs,
)


class MockGitHubState:
    """In-memory GitHub REST API state served by ThreadingHTTPServer."""

    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.branches: dict[str, dict[str, Any]] = {}
        self.compares: dict[tuple[str, str], dict[str, Any]] = {}
        self.pulls_by_branch: dict[str, list[dict[str, Any]]] = {}
        self.pull_details: dict[int, dict[str, Any]] = {}
        self.pull_files: dict[int, list[dict[str, Any]]] = {}
        self.check_runs: dict[str, dict[str, Any]] = {}
        self.requests: list[dict[str, Any]] = []


def _make_handler(state: MockGitHubState) -> type[BaseHTTPRequestHandler]:
    class MockGitHubHandler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
            return

        def _send_json(self, code: int, payload: Any) -> None:
            raw = json.dumps(payload).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_GET(self) -> None:  # noqa: N802
            parsed = urllib.parse.urlparse(self.path)
            path = urllib.parse.unquote(parsed.path)
            qs = urllib.parse.parse_qs(parsed.query)

            with state.lock:
                state.requests.append(
                    {
                        "path": path,
                        "query": qs,
                        "authorization": self.headers.get("Authorization"),
                        "accept": self.headers.get("Accept"),
                    }
                )

                # Expect /repos/{owner}/{repo}/...
                parts = path.strip("/").split("/")
                if len(parts) < 4 or parts[0] != "repos":
                    self._send_json(404, {"message": "Not Found"})
                    return

                rest = parts[3:]  # after repos/{owner}/{repo}

                # GET /repos/{owner}/{repo}/branches/{branch...}
                if rest[0] == "branches" and len(rest) >= 2:
                    branch = "/".join(rest[1:])
                    data = state.branches.get(branch)
                    if data is None:
                        self._send_json(404, {"message": "Branch not found"})
                    else:
                        self._send_json(200, data)
                    return

                # GET /repos/{owner}/{repo}/compare/{base}...{head}
                if rest[0] == "compare" and len(rest) >= 2:
                    spec = "/".join(rest[1:])
                    if "..." not in spec:
                        self._send_json(404, {"message": "Bad compare spec"})
                        return
                    base, head = spec.split("...", 1)
                    data = state.compares.get((base, head))
                    if data is None:
                        self._send_json(404, {"message": "Compare not found"})
                    else:
                        self._send_json(200, data)
                    return

                # GET /repos/{owner}/{repo}/pulls
                if rest == ["pulls"]:
                    head_param = (qs.get("head") or [""])[0]
                    branch = head_param.split(":", 1)[1] if ":" in head_param else head_param
                    pulls = state.pulls_by_branch.get(branch, [])
                    self._send_json(200, pulls)
                    return

                # GET /repos/{owner}/{repo}/pulls/{number}
                if len(rest) == 2 and rest[0] == "pulls":
                    pr_num = int(rest[1])
                    detail = state.pull_details.get(pr_num)
                    if detail is None:
                        self._send_json(404, {"message": "PR not found"})
                    else:
                        self._send_json(200, detail)
                    return

                # GET /repos/{owner}/{repo}/pulls/{number}/files
                if len(rest) == 3 and rest[0] == "pulls" and rest[2] == "files":
                    pr_num = int(rest[1])
                    files = state.pull_files.get(pr_num, [])
                    self._send_json(200, files)
                    return

                # GET /repos/{owner}/{repo}/commits/{ref}/check-runs
                if len(rest) == 3 and rest[0] == "commits" and rest[2] == "check-runs":
                    ref = rest[1]
                    runs = state.check_runs.get(ref)
                    if runs is None:
                        self._send_json(200, {"total_count": 0, "check_runs": []})
                    else:
                        self._send_json(200, runs)
                    return

                self._send_json(404, {"message": "Not Found"})

    return MockGitHubHandler


class GlobAndCheckRunsUnitTest(unittest.TestCase):
    def test_match_scope_glob_and_find_area_violations(self) -> None:
        self.assertTrue(match_scope_glob("docs/design.md", "docs/**"))
        self.assertTrue(match_scope_glob("docs/nested/spec.md", "docs/**"))
        self.assertTrue(match_scope_glob("docs", "docs/**"))
        self.assertFalse(match_scope_glob("docs2/design.md", "docs/**"))
        self.assertTrue(match_scope_glob("bridge.py", "bridge.py"))
        self.assertTrue(match_scope_glob("README_KO.md", "README*.md"))
        self.assertFalse(match_scope_glob("teamd/server.py", "docs/**"))
        self.assertFalse(match_scope_glob("", "docs/**"))

        violations = find_area_violations(
            ["docs/design.md", "teamd/server.py", "README.md", "web/index.html"],
            ["docs/**", "README*.md"],
        )
        self.assertEqual(violations, ["teamd/server.py", "web/index.html"])

    def test_summarize_check_runs(self) -> None:
        self.assertEqual(summarize_check_runs({"check_runs": []}), "unknown")
        self.assertEqual(
            summarize_check_runs(
                {
                    "check_runs": [
                        {"status": "completed", "conclusion": "success"},
                        {"status": "completed", "conclusion": "skipped"},
                    ]
                }
            ),
            "passing",
        )
        self.assertEqual(
            summarize_check_runs(
                {
                    "check_runs": [
                        {"status": "completed", "conclusion": "success"},
                        {"status": "in_progress", "conclusion": None},
                    ]
                }
            ),
            "pending",
        )
        self.assertEqual(
            summarize_check_runs(
                {
                    "check_runs": [
                        {"status": "in_progress", "conclusion": None},
                        {"status": "completed", "conclusion": "failure"},
                    ]
                }
            ),
            "failing",
        )


class GitHubPaginationTest(unittest.TestCase):
    def test_pull_files_and_check_runs_are_read_past_the_first_page(self) -> None:
        def transport(method: str, url: str, headers: Any, timeout: float) -> tuple[int, Any]:
            parsed = urllib.parse.urlparse(url)
            query = urllib.parse.parse_qs(parsed.query)
            self.assertEqual(query["per_page"], ["100"])
            first_page = query["page"] == ["1"]
            if parsed.path.endswith("/pulls/7/files"):
                names = [f"web/file_{i}.js" for i in range(100)] if first_page else ["Cargo.toml"]
                return 200, [{"filename": name} for name in names]
            conclusions = ["success"] * 100 if first_page else ["failure"]
            runs = [{"status": "completed", "conclusion": c} for c in conclusions]
            return 200, {"total_count": 101, "check_runs": runs}

        client = GitHubClient(token="t", transport=transport)
        files = client.list_pull_files("acme/demo", 7)
        self.assertEqual(len(files), 101)
        self.assertEqual(files[-1]["filename"], "Cargo.toml")
        self.assertEqual(client.list_check_runs("acme/demo", "sha-7"), "failing")


class GitHubSyncIntegrationTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmpdir = tempfile.TemporaryDirectory()
        self.db_path = Path(self.tmpdir.name) / "teamd.db"
        self.conn = db.connect(self.db_path)
        db.init_db(self.conn)

        self.state = MockGitHubState()
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), _make_handler(self.state))
        self.port = self.server.server_address[1]
        self.server_thread = threading.Thread(
            target=self.server.serve_forever, daemon=True
        )
        self.server_thread.start()
        self.base_url = f"http://127.0.0.1:{self.port}"
        self.client = GitHubClient(token="test-pat-123", base_url=self.base_url)

        ts = 1_700_000_000_000
        with db.transaction(self.conn):
            self.conn.execute(
                """
                INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at)
                VALUES ('proj-1', 'acme/peers-team', 'main', 1, 10, ?)
                """,
                (ts,),
            )

        self.area_api = db.create_area(
            self.conn,
            {
                "area_id": "AREA-API",
                "project_id": "proj-1",
                "name": "api",
                "scope_globs": ["teamd/**"],
                "branch": "area/api",
                "base_commit": "base000",
            },
        )
        db.approve_area(self.conn, "AREA-API", "human")

        self.area_web = db.create_area(
            self.conn,
            {
                "area_id": "AREA-WEB",
                "project_id": "proj-1",
                "name": "web",
                "scope_globs": ["web/**"],
                "branch": "area/web",
                "base_commit": "base000",
            },
        )
        db.approve_area(self.conn, "AREA-WEB", "human")

        self.area_docs = db.create_area(
            self.conn,
            {
                "area_id": "AREA-DOCS",
                "project_id": "proj-1",
                "name": "docs",
                "scope_globs": ["docs/**"],
                "branch": "area/docs",
                "base_commit": "base000",
            },
        )
        db.approve_area(self.conn, "AREA-DOCS", "human")

        self.area_missing = db.create_area(
            self.conn,
            {
                "area_id": "AREA-NEW",
                "project_id": "proj-1",
                "name": "infra",
                "scope_globs": ["infra/**"],
                "branch": "area/infra",
                "base_commit": "base000",
            },
        )
        db.approve_area(self.conn, "AREA-NEW", "human")

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.conn.close()
        self.tmpdir.cleanup()

    def _get_area(self, area_id: str) -> dict[str, Any]:
        for a in db.list_areas(self.conn, project_id="proj-1"):
            if a["area_id"] == area_id:
                return a
        raise AssertionError(f"Area not found: {area_id}")

    def test_drift_warn_and_no_duplicate_risk_thread(self) -> None:
        self.state.branches["area/api"] = {"name": "area/api", "commit": {"sha": "sha-api-1"}}
        self.state.compares[("main", "area/api")] = {"ahead_by": 3, "behind_by": 12}
        self.state.pulls_by_branch["area/api"] = [
            {"number": 101, "state": "open", "head": {"ref": "area/api", "sha": "sha-api-1"}}
        ]
        self.state.pull_details[101] = {
            "number": 101,
            "state": "open",
            "merged": False,
            "merge_commit_sha": None,
            "mergeable_state": "behind",
            "head": {"ref": "area/api", "sha": "sha-api-1"},
        }
        self.state.pull_files[101] = [{"filename": "teamd/github_sync.py"}]
        self.state.check_runs["sha-api-1"] = {
            "total_count": 1,
            "check_runs": [{"status": "completed", "conclusion": "success"}],
        }

        from teamd.github_sync import sync_project_branches

        res1 = sync_project_branches(self.conn, "proj-1", self.client, now=1_700_000_100_000)
        self.assertEqual(res1["errors"], [])
        self.assertEqual(res1["synced_areas"], 4)
        self.assertEqual(res1["drift_warnings"], 1)
        self.assertEqual(res1["violations"], 0)

        api = self._get_area("AREA-API")
        self.assertEqual(api["branch_state"], "drift_warn")
        self.assertEqual(api["ahead_by"], 3)
        self.assertEqual(api["behind_by"], 12)
        self.assertEqual(api["open_pr_number"], 101)
        self.assertEqual(api["ci_status"], "passing")
        self.assertEqual(api["mergeable_state"], "behind")
        self.assertEqual(api["area_violation"], 0)
        self.assertEqual(api["last_synced_at"], 1_700_000_100_000)

        # Verify HTTP headers sent over real urllib request
        self.assertTrue(any(r["authorization"] == "Bearer test-pat-123" for r in self.state.requests))
        self.assertTrue(
            any(r["accept"] == "application/vnd.github+json" for r in self.state.requests)
        )

        # Exactly one risk thread created
        risk_threads = db.list_threads(self.conn, project_id="proj-1", area_id="AREA-API", kind="risk")
        self.assertEqual(len(risk_threads), 1)
        self.assertEqual(risk_threads[0]["status"], "needs_human")

        # Re-running sync must NOT duplicate the risk thread
        res2 = sync_project_branches(self.conn, "proj-1", self.client, now=1_700_000_200_000)
        self.assertEqual(res2["drift_warnings"], 1)
        risk_threads_after = db.list_threads(
            self.conn, project_id="proj-1", area_id="AREA-API", kind="risk"
        )
        self.assertEqual(len(risk_threads_after), 1)

    def test_area_violation_creates_blocker_thread_without_duplicates(self) -> None:
        self.state.branches["area/web"] = {"name": "area/web", "commit": {"sha": "sha-web-1"}}
        self.state.compares[("main", "area/web")] = {"ahead_by": 2, "behind_by": 0}
        self.state.pulls_by_branch["area/web"] = [
            {"number": 202, "state": "open", "head": {"ref": "area/web", "sha": "sha-web-1"}}
        ]
        self.state.pull_details[202] = {
            "number": 202,
            "state": "open",
            "merged": False,
            "merge_commit_sha": None,
            "mergeable_state": "clean",
            "head": {"ref": "area/web", "sha": "sha-web-1"},
        }
        # Contains a file outside web/**
        self.state.pull_files[202] = [
            {"filename": "web/team.html"},
            {"filename": "teamd/server.py"},
        ]
        self.state.check_runs["sha-web-1"] = {
            "total_count": 1,
            "check_runs": [{"status": "completed", "conclusion": "success"}],
        }

        from teamd.github_sync import sync_project_branches

        res = sync_project_branches(self.conn, "proj-1", self.client, now=1_700_000_300_000)
        self.assertEqual(res["errors"], [])
        self.assertEqual(res["violations"], 1)

        web = self._get_area("AREA-WEB")
        self.assertEqual(web["area_violation"], 1)
        # Cannot be 'ready' because area_violation == 1
        self.assertEqual(web["branch_state"], "active")

        blockers = db.list_threads(
            self.conn, project_id="proj-1", area_id="AREA-WEB", kind="blocker"
        )
        self.assertEqual(len(blockers), 1)
        self.assertEqual(blockers[0]["severity"], "critical")
        self.assertEqual(blockers[0]["status"], "needs_human")

        detail = db.get_thread_detail(self.conn, blockers[0]["thread_id"])
        self.assertIn("teamd/server.py", detail["comments"][0]["body"])

        # Re-run must not duplicate blocker thread
        sync_project_branches(self.conn, "proj-1", self.client, now=1_700_000_400_000)
        blockers_after = db.list_threads(
            self.conn, project_id="proj-1", area_id="AREA-WEB", kind="blocker"
        )
        self.assertEqual(len(blockers_after), 1)

    def test_merged_pr_transitions_verified_tasks_to_done_with_audit(self) -> None:
        verified_task = db.create_task(
            self.conn,
            {
                "task_id": "T-VERIFIED-1",
                "project_id": "proj-1",
                "area_id": "AREA-DOCS",
                "title": "Update design docs",
                "status": "verified",
                "pr_number": 303,
            },
        )
        running_task = db.create_task(
            self.conn,
            {
                "task_id": "T-RUNNING-1",
                "project_id": "proj-1",
                "area_id": "AREA-DOCS",
                "title": "Unverified follow-up",
                "status": "running",
                "pr_number": 303,
            },
        )

        self.state.branches["area/docs"] = {"name": "area/docs", "commit": {"sha": "sha-docs-head"}}
        self.state.compares[("main", "area/docs")] = {"ahead_by": 0, "behind_by": 0}
        self.state.pulls_by_branch["area/docs"] = [
            {
                "number": 303,
                "state": "closed",
                "merged_at": "2026-12-03T10:00:00Z",
                "head": {"ref": "area/docs", "sha": "sha-docs-head"},
            }
        ]
        self.state.pull_details[303] = {
            "number": 303,
            "state": "closed",
            "merged": True,
            "merge_commit_sha": "deadbeef1234567890",
            "mergeable_state": "clean",
            "head": {"ref": "area/docs", "sha": "sha-docs-head"},
        }

        from teamd.github_sync import sync_project_branches

        res = sync_project_branches(self.conn, "proj-1", self.client, now=1_700_000_500_000)
        self.assertEqual(res["errors"], [])
        self.assertEqual(res["merged_tasks"], 1)

        docs = self._get_area("AREA-DOCS")
        self.assertEqual(docs["branch_state"], "merged")
        self.assertIsNone(docs["open_pr_number"])

        t_done = db.get_task(self.conn, verified_task["task_id"])
        assert t_done is not None
        self.assertEqual(t_done["status"], "done")
        self.assertEqual(t_done["merge_sha"], "deadbeef1234567890")

        audit = db.list_task_audit(self.conn, verified_task["task_id"])
        merged_events = [a for a in audit if a["event"] == "merged"]
        self.assertEqual(len(merged_events), 1)
        self.assertEqual(merged_events[0]["actor"], "teamd")
        self.assertEqual(merged_events[0]["detail"]["merge_sha"], "deadbeef1234567890")
        self.assertEqual(merged_events[0]["detail"]["pr_number"], 303)

        # Running task must NOT be transitioned to done
        t_still_running = db.get_task(self.conn, running_task["task_id"])
        assert t_still_running is not None
        self.assertEqual(t_still_running["status"], "running")
        self.assertIsNone(t_still_running["merge_sha"])

    def test_branch_404_keeps_provisioned_without_error_and_ready_state(self) -> None:
        # area/infra is absent from self.state.branches -> 404
        # area/api is ready: open PR, passing CI, clean mergeable, no violations
        self.state.branches["area/api"] = {"name": "area/api", "commit": {"sha": "sha-ready"}}
        self.state.compares[("main", "area/api")] = {"ahead_by": 4, "behind_by": 1}
        self.state.pulls_by_branch["area/api"] = [
            {"number": 404, "state": "open", "head": {"ref": "area/api", "sha": "sha-ready"}}
        ]
        self.state.pull_details[404] = {
            "number": 404,
            "state": "open",
            "merged": False,
            "merge_commit_sha": None,
            "mergeable_state": "clean",
            "head": {"ref": "area/api", "sha": "sha-ready"},
        }
        self.state.pull_files[404] = [{"filename": "teamd/github_sync.py"}]
        self.state.check_runs["sha-ready"] = {
            "total_count": 2,
            "check_runs": [
                {"status": "completed", "conclusion": "success"},
                {"status": "completed", "conclusion": "neutral"},
            ],
        }

        from teamd.github_sync import sync_project_branches

        res = sync_project_branches(self.conn, "proj-1", self.client, now=1_700_000_600_000)
        self.assertEqual(res["errors"], [])
        self.assertEqual(res["synced_areas"], 4)

        infra = self._get_area("AREA-NEW")
        self.assertEqual(infra["branch_state"], "provisioned")
        self.assertEqual(infra["last_synced_at"], 1_700_000_600_000)

        api = self._get_area("AREA-API")
        self.assertEqual(api["branch_state"], "ready")
        self.assertEqual(api["ci_status"], "passing")
        self.assertEqual(api["mergeable_state"], "clean")
        self.assertEqual(api["area_violation"], 0)

    def test_sync_loop_sync_now_and_background_lifecycle(self) -> None:
        synced_events: list[dict[str, Any]] = []
        done_event = threading.Event()

        def on_sync(res: dict[str, Any]) -> None:
            synced_events.append(res)
            done_event.set()

        loop = GitHubSyncLoop(
            db_path=self.db_path,
            client_factory=lambda: GitHubClient(token="loop-tok", base_url=self.base_url),
            interval_sec=60.0,
            on_sync=on_sync,
        )

        # Direct sync_now
        direct = loop.sync_now("proj-1")
        assert isinstance(direct, dict)
        self.assertEqual(direct["project_id"], "proj-1")
        self.assertEqual(direct["errors"], [])

        # Background start/stop
        synced_events.clear()
        done_event.clear()
        loop.start()
        try:
            self.assertTrue(done_event.wait(timeout=3.0))
            self.assertGreaterEqual(len(synced_events), 1)
            self.assertEqual(synced_events[0]["project_id"], "proj-1")
        finally:
            loop.stop()


if __name__ == "__main__":
    unittest.main()
