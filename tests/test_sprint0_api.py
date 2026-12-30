"""End-to-end and unit tests for teamd Sprint 0 (schema, seed, HTTP/SSE API)."""

from __future__ import annotations

import http.client
import json
import tempfile
import threading
import unittest
from pathlib import Path
from typing import Any

from teamd import __version__, db
from teamd.seed import seed_demo_data
from teamd.server import create_server


EXPECTED_TABLES = {
    "projects",
    "milestones",
    "devices",
    "members",
    "areas",
    "tasks",
    "evidence",
    "task_audit",
    "milestone_audit",
    "threads",
    "thread_comments",
    "idempotency_keys",
}


class Sprint0ApiTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self.db_path = Path(self._tmpdir.name) / "teamd_test.db"
        self.web_dir = Path(self._tmpdir.name) / "web"
        self.web_dir.mkdir(parents=True, exist_ok=True)
        (self.web_dir / "team.html").write_text(
            "<!doctype html><html><body>teamd ok</body></html>", encoding="utf-8"
        )
        self.server = create_server(
            db_path=self.db_path,
            web_dir=self.web_dir,
            host="127.0.0.1",
            port=0,
            seed=True,
            quiet=True,
        )
        self.host, self.port = self.server.server_address[:2]
        self._thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self._thread.start()

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self._thread.join(timeout=3)
        self._tmpdir.cleanup()

    def _request(
        self,
        method: str,
        path: str,
        body: dict[str, Any] | None = None,
        extra_headers: dict[str, str] | None = None,
    ) -> tuple[int, dict[str, Any] | str]:
        conn = http.client.HTTPConnection(self.host, self.port, timeout=5)
        try:
            headers: dict[str, str] = dict(extra_headers or {})
            payload = None
            if body is not None:
                payload = json.dumps(body, ensure_ascii=False).encode("utf-8")
                headers["Content-Type"] = "application/json"
            conn.request(method, path, body=payload, headers=headers)
            resp = conn.getresponse()
            raw = resp.read().decode("utf-8")
            ctype = resp.getheader("Content-Type", "")
            if "application/json" in ctype:
                return resp.status, json.loads(raw)
            return resp.status, raw
        finally:
            conn.close()

    def test_schema_wal_no_denormalized_active_tasks_and_seed_idempotency(self) -> None:
        self.assertEqual(__version__, "0.1.0-sprint0")
        with self.server.db_lock:
            mode = self.server.conn.execute("PRAGMA journal_mode;").fetchone()[0]
            self.assertEqual(mode.lower(), "wal")

            fk = self.server.conn.execute("PRAGMA foreign_keys;").fetchone()[0]
            self.assertEqual(fk, 1)

            tables = {
                r[0]
                for r in self.server.conn.execute(
                    "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'"
                ).fetchall()
            }
            self.assertEqual(tables, EXPECTED_TABLES)

            member_cols = {
                r[1]
                for r in self.server.conn.execute("PRAGMA table_info(members);").fetchall()
            }
            self.assertNotIn("active_tasks", member_cols)

            # Seed idempotency when force=False
            second = seed_demo_data(self.server.conn, force=False)
            self.assertFalse(second["seeded"])

    def test_get_all_endpoints_and_expected_fields(self) -> None:
        # Static HTML
        status, html = self._request("GET", "/")
        self.assertEqual(status, 200)
        self.assertIn("teamd ok", str(html))

        # Overview
        status, overview = self._request("GET", "/api/team/overview")
        self.assertEqual(status, 200)
        assert isinstance(overview, dict)
        self.assertIn("kpi", overview)
        self.assertIn("inbox_counts", overview)
        self.assertEqual(overview["kpi"]["total_tasks"], 8)
        self.assertEqual(overview["kpi"]["done_tasks"], 2)
        self.assertEqual(overview["kpi"]["total"], 8)
        self.assertEqual(overview["kpi"]["done"], 2)
        self.assertEqual(overview["kpi"]["at_risk_milestones"], 1)
        self.assertEqual(overview["kpi"]["at_risk"], 1)
        self.assertEqual(overview["kpi"]["drift_areas"], 1)
        self.assertEqual(overview["kpi"]["drift_count"], 1)
        self.assertEqual(overview["kpi"]["total_devices"], 3)
        self.assertGreaterEqual(overview["kpi"]["online_devices"], 1)
        self.assertEqual(
            overview["kpi"]["online_devices"] + overview["kpi"]["slow_devices"], 3
        )
        self.assertEqual(overview["kpi"]["silent_devices"], 0)
        self.assertEqual(overview["kpi"]["never_devices"], 0)

        # Milestones
        status, ms_data = self._request("GET", "/api/milestones")
        self.assertEqual(status, 200)
        assert isinstance(ms_data, dict)
        milestones = ms_data["milestones"]
        self.assertEqual(len(milestones), 2)
        m1 = next(m for m in milestones if m["milestone_id"] == "M1")
        self.assertEqual(m1["total_count"], 6)
        self.assertEqual(m1["done_count"], 2)
        self.assertEqual(m1["blocked_count"], 1)
        self.assertTrue(len(m1["area_progress"]) >= 3)
        self.assertTrue(
            any(
                b["task_id"] == "T-04"
                and set(b["waiting_task_ids"]) == {"T-07", "T-08"}
                and set(b["waiting_tasks"]) == {"T-07", "T-08"}
                for b in m1["bottlenecks"]
            )
        )

        # Tasks
        status, task_data = self._request("GET", "/api/tasks")
        self.assertEqual(status, 200)
        assert isinstance(task_data, dict)
        tasks = task_data["tasks"]
        self.assertEqual(len(tasks), 8)
        t04 = next(t for t in tasks if t["task_id"] == "T-04")
        self.assertEqual(t04["area_name"], "api")
        self.assertEqual(t04["assignee_name"], "A1 코더")
        self.assertEqual(t04["assignee_host"], "a1")
        self.assertEqual(t04["milestone_title"], "v0.2 분산 검증 파이프라인")
        self.assertGreaterEqual(t04["thread_count"], 1)

        # Areas
        status, area_data = self._request("GET", "/api/areas")
        self.assertEqual(status, 200)
        assert isinstance(area_data, dict)
        areas = area_data["areas"]
        self.assertEqual(len(areas), 5)
        web_area = next(a for a in areas if a["area_id"] == "web")
        self.assertEqual(web_area["merge_order_names"], ["shared", "api"])
        self.assertTrue(any(sb["branch"] == "task/T-06" for sb in web_area["sub_branches"]))

        # Inbox (4 kinds present in demo data)
        status, inbox_data = self._request("GET", "/api/inbox")
        self.assertEqual(status, 200)
        assert isinstance(inbox_data, dict)
        items = inbox_data["items"]
        kinds = {i["kind"] for i in items}
        self.assertEqual(kinds, {"area_approval", "thread", "blocked_task", "merge_pr"})
        # Sorted critical -> warn -> info
        ranks = [{"critical": 0, "warn": 1, "info": 2}[i["severity"]] for i in items]
        self.assertEqual(ranks, sorted(ranks))
        for item in items:
            for key in ("id", "kind", "severity", "title", "subtitle", "ref_id", "area_id", "area_name", "created_at", "meta"):
                self.assertIn(key, item)

        # Threads
        status, th_data = self._request("GET", "/api/threads")
        self.assertEqual(status, 200)
        assert isinstance(th_data, dict)
        self.assertEqual(len(th_data["threads"]), 4)
        thr01 = next(t for t in th_data["threads"] if t["thread_id"] == "THR-01")
        self.assertEqual(thr01["comment_count"], 2)
        self.assertEqual(thr01["area_name"], "api")
        self.assertEqual(thr01["related_area_names"], ["api", "web"])

        # Devices
        status, dev_data = self._request("GET", "/api/devices")
        self.assertEqual(status, 200)
        assert isinstance(dev_data, dict)
        self.assertEqual(len(dev_data["devices"]), 3)

    def test_unapproved_area_blocks_task_creation_until_approved(self) -> None:
        # infra is unapproved in seed data -> 400
        status, err = self._request(
            "POST",
            "/api/tasks",
            {
                "project_id": "peers-bridge",
                "milestone_id": "M1",
                "area_id": "infra",
                "title": "CI 워크플로우 추가",
                "priority": "P1",
            },
        )
        self.assertEqual(status, 400)
        assert isinstance(err, dict)
        self.assertIn("error", err)

        # Approve infra
        status, approved = self._request(
            "POST",
            "/api/areas/infra/approve",
            {"approved_by": "human"},
        )
        self.assertEqual(status, 200)
        assert isinstance(approved, dict)
        self.assertEqual(approved["approved_by"], "human")
        self.assertIsNotNone(approved["approved_at"])

        # Now task creation succeeds -> 201
        status, created = self._request(
            "POST",
            "/api/tasks",
            {
                "project_id": "peers-bridge",
                "milestone_id": "M1",
                "area_id": "infra",
                "title": "CI 워크플로우 추가",
                "priority": "P1",
            },
        )
        self.assertEqual(status, 201)
        assert isinstance(created, dict)
        self.assertEqual(created["area_id"], "infra")
        self.assertEqual(created["status"], "queued")

    def test_glob_overlap_area_rejected(self) -> None:
        # src/** overlaps existing src/api/**, src/web/**, src/shared/**
        status, err = self._request(
            "POST",
            "/api/areas",
            {
                "project_id": "peers-bridge",
                "name": "all-src",
                "scope_globs": ["src/**"],
                "branch_mode": "two_tier",
            },
        )
        self.assertEqual(status, 400)
        assert isinstance(err, dict)
        self.assertIn("overlap", err["error"].lower())

        # Non-overlapping scope succeeds
        status, created = self._request(
            "POST",
            "/api/areas",
            {
                "project_id": "peers-bridge",
                "name": "scripts",
                "scope_globs": ["scripts/**"],
                "branch_mode": "direct",
            },
        )
        self.assertEqual(status, 201)
        assert isinstance(created, dict)
        self.assertIsNone(created["approved_by"])

    def test_unicode_and_space_area_names_and_branch_validation(self) -> None:
        status, billing = self._request(
            "POST",
            "/api/areas",
            {
                "project_id": "peers-bridge",
                "name": "billing",
                "scope_globs": ["src/billing/**"],
            },
        )
        self.assertEqual(status, 201)
        assert isinstance(billing, dict)
        self.assertEqual(billing["name"], "billing")
        self.assertEqual(billing["branch"], "area/billing")

        cases = [
            ("결제", "src/pay/**"),
            ("결제2", "src/pay2/**"),
            ("결제 화면", "src/pay-ui/**"),
            ("🚀 결제", "src/pay-emoji/**"),
            ("pay page", "src/pay-page/**"),
            ("pay  page", "src/pay-page2/**"),
        ]
        seen_branches: set[str] = set()
        by_name: dict[str, dict[str, Any]] = {}
        for name, glob in cases:
            st, created = self._request(
                "POST",
                "/api/areas",
                {
                    "project_id": "peers-bridge",
                    "name": name,
                    "scope_globs": [glob],
                },
            )
            self.assertEqual(st, 201, f"expected 201 for '{name}', got {st}: {created}")
            assert isinstance(created, dict)
            self.assertEqual(created["name"], name)
            branch = created["branch"]
            self.assertTrue(
                db.is_safe_git_branch_ref(branch),
                f"unsafe branch derived for '{name}': {branch!r}",
            )
            self.assertNotIn(branch, seen_branches, f"duplicate branch '{branch}' for '{name}'")
            seen_branches.add(branch)
            by_name[name] = created

        for name in ("결제", "결제2", "결제 화면", "🚀 결제"):
            area = by_name[name]
            self.assertEqual(area["branch"], f"area/{area['area_id'].lower()}")
        self.assertEqual(by_name["pay page"]["branch"], "area/pay-page")
        self.assertEqual(
            by_name["pay  page"]["branch"],
            f"area/{by_name['pay  page']['area_id'].lower()}",
        )

        # Explicit invalid branches return HTTP 400 with exact Korean message.
        for bad in ("--output=/tmp/pwned", "브랜치", "pay page", "area/bad branch"):
            st, err = self._request(
                "POST",
                "/api/areas",
                {
                    "project_id": "peers-bridge",
                    "name": "valid-name",
                    "scope_globs": ["src/bad/**"],
                    "branch": bad,
                },
            )
            self.assertEqual(st, 400, f"expected 400 for explicit branch {bad!r}, got {st}: {err}")
            assert isinstance(err, dict)
            self.assertEqual(err["error"], "브랜치 이름에는 영어, 숫자, -, /만 쓸 수 있어요")

    def test_task_transition_audit_and_auto_blocker_thread(self) -> None:
        # Create a queued task in approved area 'api'
        status, created = self._request(
            "POST",
            "/api/tasks",
            {
                "project_id": "peers-bridge",
                "milestone_id": "M1",
                "area_id": "api",
                "title": "상태 전이 검증 과제",
                "priority": "P0",
            },
        )
        self.assertEqual(status, 201)
        assert isinstance(created, dict)
        task_id = created["task_id"]

        # queued -> running
        status, running = self._request(
            "POST",
            f"/api/tasks/{task_id}/transition",
            {"status": "running", "actor": "teamd", "assignee_id": "a1-coder"},
        )
        self.assertEqual(status, 200)
        assert isinstance(running, dict)
        self.assertEqual(running["status"], "running")

        # running -> blocked (should auto-create blocker thread with needs_human)
        status, blocked = self._request(
            "POST",
            f"/api/tasks/{task_id}/transition",
            {"status": "blocked", "actor": "teamd", "close_reason": "reworks 한도 초과"},
        )
        self.assertEqual(status, 200)
        assert isinstance(blocked, dict)
        self.assertEqual(blocked["status"], "blocked")
        auto_thread_id = blocked.get("auto_thread_id")
        self.assertIsNotNone(auto_thread_id)

        # Verify task_audit has created + 2 transitions
        status, audit_data = self._request("GET", f"/api/tasks/{task_id}/audit")
        self.assertEqual(status, 200)
        assert isinstance(audit_data, dict)
        events = [a["event"] for a in audit_data["audit"]]
        self.assertEqual(events, ["created", "transition", "transition"])

        # Verify auto-created blocker thread
        status, detail = self._request("GET", f"/api/threads/{auto_thread_id}")
        self.assertEqual(status, 200)
        assert isinstance(detail, dict)
        self.assertEqual(detail["thread"]["kind"], "blocker")
        self.assertEqual(detail["thread"]["status"], "needs_human")
        self.assertEqual(detail["thread"]["task_id"], task_id)
        self.assertEqual(len(detail["comments"]), 1)

    def test_thread_comment_and_resolve_with_followup_task(self) -> None:
        # Add comment to THR-02
        status, cmt = self._request(
            "POST",
            "/api/threads/THR-02/comments",
            {
                "author": "human",
                "body": "shared 영역으로 DriftBadge 타입을 분리해서 진행합니다.",
                "mentions": ["area:shared", "area:web"],
            },
        )
        self.assertEqual(status, 201)
        assert isinstance(cmt, dict)
        self.assertEqual(cmt["thread_id"], "THR-02")

        # Resolve THR-02 with followup task
        status, resolved = self._request(
            "POST",
            "/api/threads/THR-02/resolve",
            {
                "resolution": "DriftBadge 타입을 shared 영역으로 분리 후 web에서 참조",
                "decided_by": "human",
                "create_followup_task": True,
                "followup_title": "DriftBadge 공통 타입 shared 분리",
                "followup_area_id": "shared",
            },
        )
        self.assertEqual(status, 200)
        assert isinstance(resolved, dict)
        self.assertEqual(resolved["thread"]["status"], "resolved")
        self.assertEqual(resolved["thread"]["decided_by"], "human")
        self.assertIsNotNone(resolved["followup_task"])
        self.assertEqual(resolved["followup_task"]["status"], "queued")
        self.assertEqual(resolved["followup_task"]["area_id"], "shared")
        self.assertEqual(resolved["followup_task"]["title"], "DriftBadge 공통 타입 shared 분리")

    def test_devices_live_active_tasks_aggregation(self) -> None:
        def get_active_map() -> dict[str, int]:
            st, data = self._request("GET", "/api/devices")
            self.assertEqual(st, 200)
            assert isinstance(data, dict)
            out: dict[str, int] = {}
            for dev in data["devices"]:
                for m in dev["members"]:
                    out[m["peer_id"]] = m["active_tasks"]
            return out

        # Seed initial state:
        # a1-coder: T-05 (verifying) => 1 active
        # win-coder: T-06 (running) => 1 active
        # mac-coder: T-01 (done) => 0 active
        # mac-verifier: 0 assigned => 0 active
        initial = get_active_map()
        self.assertEqual(initial["a1-coder"], 1)
        self.assertEqual(initial["win-coder"], 1)
        self.assertEqual(initial["mac-coder"], 0)
        self.assertEqual(initial["mac-verifier"], 0)

        # Assign T-07 to a1-coder and move to running -> a1-coder active_tasks becomes 2
        st, _ = self._request(
            "POST",
            "/api/tasks/T-07/transition",
            {"status": "running", "assignee_id": "a1-coder", "actor": "teamd"},
        )
        self.assertEqual(st, 200)
        after_start = get_active_map()
        self.assertEqual(after_start["a1-coder"], 2)

        # Complete T-07 (done) -> a1-coder active_tasks drops back to 1
        st, _ = self._request(
            "POST",
            "/api/tasks/T-07/transition",
            {"status": "done", "actor": "human"},
            {"Sec-Fetch-Site": "same-origin"},
        )
        self.assertEqual(st, 200)
        after_done = get_active_map()
        self.assertEqual(after_done["a1-coder"], 1)

    def test_only_a_person_at_the_console_finishes_a_task(self) -> None:
        def move(status: str, headers: dict[str, str] | None = None) -> tuple[int, Any]:
            body = {"status": status, "actor": "human"}
            return self._request("POST", "/api/tasks/T-05/transition", body, headers)

        for finished in ("done", "verified", "human_closed"):
            st, refused = move(finished)
            self.assertEqual((st, refused["code"]), (403, "agent_cannot_finish"))
            st, refused = self._request(
                "POST", "/api/tasks", {"area_id": "docs", "title": "made up", "status": finished}
            )
            self.assertEqual((st, refused["code"]), (403, "agent_cannot_finish"))
        _, refused = move("done")
        self.assertIn("waiting for its check", refused["error"])
        self.assertIn("submit_evidence", refused["error"])

        # On plain http a browser sends only `Origin`.
        st, task = move("done", {"Origin": f"http://{self.host}:{self.port}"})
        self.assertEqual((st, task["status"]), (200, "done"))
        self.assertEqual(move("done")[0], 200, "repeating what already happened is fine")
        st, refused = move("verified")
        self.assertIn("is closed (done)", refused["error"])

    def test_dev_reset_seed_restores_clean_demo_state(self) -> None:
        # Mutate state: create milestone and approve infra
        st, _ = self._request(
            "POST",
            "/api/milestones",
            {"project_id": "peers-bridge", "title": "임시 마일스톤", "goal_criteria": "테스트"},
        )
        self.assertEqual(st, 201)
        st, _ = self._request("POST", "/api/areas/infra/approve", {"approved_by": "human"})
        self.assertEqual(st, 200)

        # Reset seed
        st, summary = self._request("POST", "/api/dev/reset-seed")
        self.assertEqual(st, 200)
        assert isinstance(summary, dict)
        self.assertTrue(summary["seeded"])

        # Verify restored
        st, ms_data = self._request("GET", "/api/milestones")
        self.assertEqual(st, 200)
        assert isinstance(ms_data, dict)
        self.assertEqual(len(ms_data["milestones"]), 2)

        st, area_data = self._request("GET", "/api/areas")
        self.assertEqual(st, 200)
        assert isinstance(area_data, dict)
        infra = next(a for a in area_data["areas"] if a["area_id"] == "infra")
        self.assertIsNone(infra["approved_by"])

    def test_sse_stream_broadcasts_updates(self) -> None:
        conn = http.client.HTTPConnection(self.host, self.port, timeout=5)
        try:
            conn.request("GET", "/api/team/stream")
            resp = conn.getresponse()
            self.assertEqual(resp.status, 200)
            self.assertIn("text/event-stream", resp.getheader("Content-Type", ""))

            # Read initial connected comment
            first_line = resp.readline().decode("utf-8")
            self.assertTrue(first_line.startswith(": connected"))
            resp.readline()  # blank line

            # Trigger mutation in another request
            st, _ = self._request(
                "POST",
                "/api/milestones",
                {"project_id": "peers-bridge", "title": "SSE 테스트", "goal_criteria": "푸시 확인"},
            )
            self.assertEqual(st, 201)

            event_line = resp.readline().decode("utf-8")
            data_line = resp.readline().decode("utf-8")
            self.assertEqual(event_line.strip(), "event: update")
            self.assertTrue(data_line.startswith("data: "))
            payload = json.loads(data_line[len("data: ") :])
            self.assertEqual(payload["reason"], "milestone_created")
        finally:
            conn.close()


if __name__ == "__main__":
    unittest.main()
