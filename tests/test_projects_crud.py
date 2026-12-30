"""Tests for M1 multi-project schema migration, CRUD API, isolation, and archiving."""

from __future__ import annotations

import http.client
import json
import sqlite3
import tempfile
import threading
import time
import unittest
from pathlib import Path
from typing import Any

from teamd import db
from teamd.server import create_server


class ProjectsCrudTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self.db_path = Path(self._tmpdir.name) / "projects_test.db"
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
    ) -> tuple[int, dict[str, Any] | str, dict[str, str]]:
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
            resp_headers = {k.lower(): v for k, v in resp.getheaders()}
            ctype = resp_headers.get("content-type", "")
            if "application/json" in ctype and raw:
                return resp.status, json.loads(raw), resp_headers
            return resp.status, raw, resp_headers
        finally:
            conn.close()

    def test_legacy_db_alter_table_migration(self) -> None:
        legacy_path = Path(self._tmpdir.name) / "legacy.db"
        conn = sqlite3.connect(str(legacy_path))
        conn.row_factory = sqlite3.Row
        conn.execute(
            """
            CREATE TABLE projects (
              project_id     TEXT PRIMARY KEY,
              repo           TEXT NOT NULL UNIQUE,
              default_branch TEXT NOT NULL DEFAULT 'main',
              ci_ready       INTEGER NOT NULL DEFAULT 0,
              drift_warn_n   INTEGER NOT NULL DEFAULT 20,
              created_at     INTEGER NOT NULL
            )
            """
        )
        conn.execute(
            """
            INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at)
            VALUES ('legacy-proj', 'insightflo/legacy-proj', 'main', 1, 15, 1700000000000)
            """
        )
        conn.commit()
        conn.close()

        migrated = db.connect(legacy_path)
        try:
            db.init_db(migrated)
            cols = {
                row["name"]
                for row in migrated.execute("PRAGMA table_info(projects)").fetchall()
            }
            for expected in (
                "name",
                "description",
                "status",
                "deploy_env",
                "deploy_url",
                "ruleset_ready",
                "merge_strategy",
                "updated_at",
            ):
                self.assertIn(expected, cols)

            proj = db.get_project(migrated, "legacy-proj")
            assert proj is not None
            self.assertEqual(proj["name"], "legacy-proj")
            self.assertEqual(proj["description"], "")
            self.assertEqual(proj["status"], "active")
            self.assertEqual(proj["deploy_env"], "")
            self.assertEqual(proj["deploy_url"], "")
            self.assertEqual(proj["ci_ready"], 1)
            self.assertEqual(proj["ruleset_ready"], 0)
            self.assertEqual(proj["drift_warn_n"], 15)
            self.assertEqual(proj["merge_strategy"], "squash")
            self.assertIsNone(proj["updated_at"])
            self.assertEqual(proj["summary"]["task_total"], 0)
            self.assertEqual(proj["summary"]["pct"], 0)
        finally:
            migrated.close()

    def test_create_second_project_summary_and_isolation(self) -> None:
        # Subscribe to SSE to verify project CRUD broadcasts update frames
        sse_q = self.server.bus.subscribe()
        try:
            # Create peers-team without explicit project_id (derived from repo slug)
            status, payload, _ = self._request(
                "POST",
                "/api/projects",
                {
                    "repo": "insightflo/peers_team",
                    "description": "멀티 프로젝트 오케스트레이션 대시보드",
                    "deploy_env": "A1 + Cloudflare",
                    "deploy_url": "https://team.example.com",
                    "ci_ready": True,
                    "ruleset_ready": True,
                    "drift_warn_n": 10,
                    "merge_strategy": "rebase",
                },
            )
            self.assertEqual(status, 201)
            assert isinstance(payload, dict)
            proj = payload["project"]
            self.assertEqual(proj["project_id"], "peers-team")
            self.assertEqual(proj["name"], "peers-team")
            self.assertEqual(proj["repo"], "insightflo/peers_team")
            self.assertEqual(proj["status"], "active")
            self.assertEqual(proj["deploy_env"], "A1 + Cloudflare")
            self.assertEqual(proj["deploy_url"], "https://team.example.com")
            self.assertEqual(proj["ci_ready"], 1)
            self.assertEqual(proj["ruleset_ready"], 1)
            self.assertEqual(proj["drift_warn_n"], 10)
            self.assertEqual(proj["merge_strategy"], "rebase")
            self.assertIsNotNone(proj["updated_at"])

            frame = sse_q.get(timeout=2)
            self.assertIsNotNone(frame)
            self.assertIn("project_created", frame or "")

            # Duplicate project_id / repo -> 409 Conflict
            dup_status, _, _ = self._request(
                "POST",
                "/api/projects",
                {"repo": "insightflo/peers_team"},
            )
            self.assertEqual(dup_status, 409)

            # Create milestone, area (approved), and tasks inside peers-team
            st, ms, _ = self._request(
                "POST",
                "/api/milestones",
                {
                    "project_id": "peers-team",
                    "title": "M1 멀티 프로젝트",
                    "goal_criteria": "프로젝트 CRUD + 전환 완료",
                    "status": "active",
                },
            )
            self.assertEqual(st, 201)
            assert isinstance(ms, dict)
            pt_ms_id = ms["milestone_id"]

            st, area, _ = self._request(
                "POST",
                "/api/areas",
                {
                    "project_id": "peers-team",
                    "name": "backend",
                    "scope_globs": ["teamd/**"],
                },
            )
            self.assertEqual(st, 201)
            assert isinstance(area, dict)
            pt_area_id = area["area_id"]

            st, _, _ = self._request(
                "POST",
                f"/api/areas/{pt_area_id}/approve",
                {"approved_by": "human"},
            )
            self.assertEqual(st, 200)

            st, t1, _ = self._request(
                "POST",
                "/api/tasks",
                {
                    "project_id": "peers-team",
                    "milestone_id": pt_ms_id,
                    "area_id": pt_area_id,
                    "title": "projects CRUD 구현",
                    "status": "done",
                },
                {"Sec-Fetch-Site": "same-origin"},
            )
            self.assertEqual(st, 201)
            assert isinstance(t1, dict)

            st, t2, _ = self._request(
                "POST",
                "/api/tasks",
                {
                    "project_id": "peers-team",
                    "milestone_id": pt_ms_id,
                    "area_id": pt_area_id,
                    "title": "UI 스위처 연동",
                    "status": "running",
                    "pr_number": 99,
                },
            )
            self.assertEqual(st, 201)
            assert isinstance(t2, dict)

            # GET /api/projects summary check for both projects
            st, listing, _ = self._request("GET", "/api/projects")
            self.assertEqual(st, 200)
            assert isinstance(listing, dict)
            by_id = {p["project_id"]: p for p in listing["projects"]}
            self.assertEqual(set(by_id.keys()), {"peers-bridge", "peers-team"})

            pb_sum = by_id["peers-bridge"]["summary"]
            self.assertEqual(pb_sum["milestone_count"], 2)
            self.assertEqual(pb_sum["area_count"], 5)
            self.assertEqual(pb_sum["task_total"], 8)
            self.assertEqual(pb_sum["task_done"], 2)
            self.assertEqual(pb_sum["task_running"], 2)
            self.assertEqual(pb_sum["task_blocked"], 1)
            self.assertEqual(pb_sum["open_pr_count"], 4)
            self.assertGreaterEqual(pb_sum["inbox_count"], 1)
            self.assertEqual(pb_sum["drift_count"], 1)
            self.assertEqual(pb_sum["pct"], 25)

            pt_sum = by_id["peers-team"]["summary"]
            self.assertEqual(pt_sum["milestone_count"], 1)
            self.assertEqual(pt_sum["area_count"], 2)
            self.assertEqual(pt_sum["task_total"], 2)
            self.assertEqual(pt_sum["task_done"], 1)
            self.assertEqual(pt_sum["task_running"], 1)
            self.assertEqual(pt_sum["task_blocked"], 0)
            self.assertEqual(pt_sum["open_pr_count"], 1)
            self.assertEqual(pt_sum["inbox_count"], 0)
            self.assertEqual(pt_sum["drift_count"], 0)
            self.assertEqual(pt_sum["pct"], 50)

            # GET /api/projects/<id> (200 and 404)
            st, single, _ = self._request("GET", "/api/projects/peers-team")
            self.assertEqual(st, 200)
            assert isinstance(single, dict)
            self.assertEqual(single["project"]["summary"]["task_total"], 2)

            st, _, _ = self._request("GET", "/api/projects/does-not-exist")
            self.assertEqual(st, 404)

            # Isolation filters: milestones, areas, tasks per project
            st, pb_ms, _ = self._request("GET", "/api/milestones?project_id=peers-bridge")
            self.assertEqual(st, 200)
            assert isinstance(pb_ms, dict)
            self.assertTrue(all(m["project_id"] == "peers-bridge" for m in pb_ms["milestones"]))
            self.assertEqual(len(pb_ms["milestones"]), 2)

            st, pt_ms, _ = self._request("GET", "/api/milestones?project_id=peers-team")
            self.assertEqual(st, 200)
            assert isinstance(pt_ms, dict)
            self.assertEqual([m["milestone_id"] for m in pt_ms["milestones"]], [pt_ms_id])

            st, pt_areas, _ = self._request("GET", "/api/areas?project_id=peers-team")
            self.assertEqual(st, 200)
            assert isinstance(pt_areas, dict)
            self.assertEqual([a["area_id"] for a in pt_areas["areas"]], ["peers-team-all", pt_area_id])

            st, pt_tasks, _ = self._request("GET", "/api/tasks?project_id=peers-team")
            self.assertEqual(st, 200)
            assert isinstance(pt_tasks, dict)
            self.assertEqual(
                {t["task_id"] for t in pt_tasks["tasks"]},
                {t1["task_id"], t2["task_id"]},
            )
            st, pb_tasks, _ = self._request("GET", "/api/tasks?project_id=peers-bridge")
            self.assertEqual(st, 200)
            assert isinstance(pb_tasks, dict)
            self.assertEqual(len(pb_tasks["tasks"]), 8)
            self.assertTrue(all(t["project_id"] == "peers-bridge" for t in pb_tasks["tasks"]))
        finally:
            self.server.bus.unsubscribe(sse_q)

    def test_patch_project_and_validation_errors(self) -> None:
        st, created, _ = self._request(
            "POST",
            "/api/projects",
            {"repo": "insightflo/peers-team", "name": "Peers Team"},
        )
        self.assertEqual(st, 201)
        assert isinstance(created, dict)
        old_updated_at = created["project"]["updated_at"]
        time.sleep(0.005)

        sse_q = self.server.bus.subscribe()
        try:
            st, patched, _ = self._request(
                "PATCH",
                "/api/projects/peers-team",
                {
                    "name": "Peers Team Hub",
                    "description": "업데이트된 설명",
                    "status": "paused",
                    "deploy_env": "A1",
                    "deploy_url": "https://hub.example.com",
                    "ci_ready": True,
                    "ruleset_ready": 1,
                    "drift_warn_n": 12,
                    "merge_strategy": "merge",
                },
            )
            self.assertEqual(st, 200)
            assert isinstance(patched, dict)
            p = patched["project"]
            self.assertEqual(p["name"], "Peers Team Hub")
            self.assertEqual(p["description"], "업데이트된 설명")
            self.assertEqual(p["status"], "paused")
            self.assertEqual(p["deploy_env"], "A1")
            self.assertEqual(p["deploy_url"], "https://hub.example.com")
            self.assertEqual(p["ci_ready"], 1)
            self.assertEqual(p["ruleset_ready"], 1)
            self.assertEqual(p["drift_warn_n"], 12)
            self.assertEqual(p["merge_strategy"], "merge")
            self.assertGreaterEqual(p["updated_at"], old_updated_at)

            frame = sse_q.get(timeout=2)
            self.assertIsNotNone(frame)
            self.assertIn("project_updated", frame or "")
        finally:
            self.server.bus.unsubscribe(sse_q)

        # Invalid merge_strategy -> 400
        st, _, _ = self._request(
            "PATCH",
            "/api/projects/peers-team",
            {"merge_strategy": "fast-forward"},
        )
        self.assertEqual(st, 400)

        # Invalid repo format -> 400
        st, _, _ = self._request(
            "PATCH",
            "/api/projects/peers-team",
            {"repo": "not-a-valid-repo"},
        )
        self.assertEqual(st, 400)

        # Invalid status -> 400
        st, _, _ = self._request(
            "PATCH",
            "/api/projects/peers-team",
            {"status": "deleted"},
        )
        self.assertEqual(st, 400)

        # Invalid drift_warn_n < 1 -> 400
        st, _, _ = self._request(
            "PATCH",
            "/api/projects/peers-team",
            {"drift_warn_n": 0},
        )
        self.assertEqual(st, 400)

        # Unknown project -> 404
        st, _, _ = self._request(
            "PATCH",
            "/api/projects/unknown-proj",
            {"name": "Nope"},
        )
        self.assertEqual(st, 404)

    def test_other_websites_cannot_use_the_hub_through_the_browser(self) -> None:
        own_origin = f"http://{self.host}:{self.port}"
        st, _, _ = self._request("POST", "/api/projects", {"project_id": "keep-me", "repo": "acme/keep-me"})
        self.assertEqual(st, 201)

        # Another origin, an opaque origin (sandboxed iframe) and another local port.
        for origin in ("https://evil.example", "null", "http://localhost:1"):
            for method, path in (
                ("POST", "/api/dev/reset-seed"),
                ("GET", "/api/projects"),
                ("PATCH", "/api/projects/keep-me"),
                ("DELETE", "/api/projects/keep-me?hard=1"),
                ("GET", "/api/team/stream"),
            ):
                with self.subTest(origin=origin, method=method, path=path):
                    body = {} if method in ("POST", "PATCH") else None
                    st, res, _ = self._request(method, path, body, {"Origin": origin})
                    self.assertEqual(st, 403, res)
        st, _, _ = self._request(
            "POST", "/api/dev/reset-seed", {}, {"Sec-Fetch-Site": "cross-site"}
        )
        self.assertEqual(st, 403)

        # The console itself, a console behind a Host-rewriting proxy, and non-browser
        # clients keep working, and nothing was wiped above.
        for headers in (
            {"Origin": own_origin},
            {"Origin": "https://team.example.com", "Sec-Fetch-Site": "same-origin"},
            {},
        ):
            with self.subTest(headers=headers):
                st, res, _ = self._request("GET", "/api/projects/keep-me", None, headers)
                self.assertEqual(st, 200, res)
        # Following a link to the console from another site is not an attack.
        st, _, _ = self._request("GET", "/", None, {"Sec-Fetch-Site": "cross-site"})
        self.assertEqual(st, 200)

    def test_delete_soft_archive_and_hard_delete_guards_and_cors(self) -> None:
        # CORS preflight includes DELETE
        st, _, headers = self._request("OPTIONS", "/api/projects/peers-bridge")
        self.assertEqual(st, 204)
        self.assertIn("DELETE", headers.get("access-control-allow-methods", ""))

        # Create an empty project
        st, _, _ = self._request(
            "POST",
            "/api/projects",
            {"repo": "insightflo/empty-proj", "name": "Empty Project"},
        )
        self.assertEqual(st, 201)

        sse_q = self.server.bus.subscribe()
        try:
            # Soft archive empty-proj
            st, res, _ = self._request("DELETE", "/api/projects/empty-proj")
            self.assertEqual(st, 200)
            assert isinstance(res, dict)
            self.assertTrue(res["ok"])
            self.assertTrue(res["archived"])
            self.assertFalse(res["deleted"])
            self.assertEqual(res["project"]["status"], "archived")

            frame = sse_q.get(timeout=2)
            self.assertIsNotNone(frame)
            self.assertIn("project_archived", frame or "")

            # Excluded when include_archived=0 (or omitted), included when include_archived=1
            st, active_only, _ = self._request("GET", "/api/projects?include_archived=0")
            self.assertEqual(st, 200)
            assert isinstance(active_only, dict)
            self.assertNotIn(
                "empty-proj", [p["project_id"] for p in active_only["projects"]]
            )

            st, all_projs, _ = self._request("GET", "/api/projects?include_archived=1")
            self.assertEqual(st, 200)
            assert isinstance(all_projs, dict)
            self.assertIn(
                "empty-proj", [p["project_id"] for p in all_projs["projects"]]
            )

            # Hard delete on project with tasks (peers-bridge) -> 400 blocked
            st, err, _ = self._request("DELETE", "/api/projects/peers-bridge?hard=1")
            self.assertEqual(st, 400)
            assert isinstance(err, dict)
            self.assertIn("error", err)

            # peers-bridge still exists
            st, pb, _ = self._request("GET", "/api/projects/peers-bridge")
            self.assertEqual(st, 200)
            assert isinstance(pb, dict)
            self.assertEqual(pb["project"]["project_id"], "peers-bridge")

            # Hard delete on empty-proj (0 tasks) -> 200 deleted
            st, hard_res, _ = self._request("DELETE", "/api/projects/empty-proj?hard=1")
            self.assertEqual(st, 200)
            assert isinstance(hard_res, dict)
            self.assertTrue(hard_res["ok"])
            self.assertTrue(hard_res["deleted"])

            frame2 = sse_q.get(timeout=2)
            self.assertIsNotNone(frame2)
            self.assertIn("project_deleted", frame2 or "")

            # Confirm physically removed
            st, _, _ = self._request("GET", "/api/projects/empty-proj")
            self.assertEqual(st, 404)
        finally:
            self.server.bus.unsubscribe(sse_q)


if __name__ == "__main__":
    unittest.main()
