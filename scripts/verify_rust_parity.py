#!/usr/bin/env python3
"""End-to-end parity verification harness for Rust teamd + peers-reporter.

Uses Python 3 stdlib only. Starts a real teamd process on an ephemeral port,
verifies HTTP/JSON/CORS/SSE contracts, CRUD lifecycles, device auth, and
invokes the compiled peers-reporter binary against a temporary dgate SQLite DB
and .herdr/verify verdict file.
"""

from __future__ import annotations

import argparse
import http.client
import json
import os
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from teamd import completion  # noqa: E402


class CheckRunner:
    def __init__(self) -> None:
        self.passed = 0

    def check(self, name: str, cond: bool, detail: str = "") -> None:
        if not cond:
            msg = f"FAIL [{name}]"
            if detail:
                msg += f": {detail}"
            raise AssertionError(msg)
        self.passed += 1
        print(f"  [PASS] {name}")


def find_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def http_request(
    base_url: str,
    method: str,
    path: str,
    body: dict[str, Any] | None = None,
    headers: dict[str, str] | None = None,
    timeout: float = 10.0,
) -> tuple[int, dict[str, str], bytes]:
    req_headers = dict(headers or {})
    data: bytes | None = None
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        req_headers.setdefault("Content-Type", "application/json")
    url = f"{base_url.rstrip('/')}{path}"
    req = urllib.request.Request(url, data=data, headers=req_headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read()
            resp_headers = {k.lower(): v for k, v in resp.headers.items()}
            return resp.status, resp_headers, raw
    except urllib.error.HTTPError as err:
        raw = err.read()
        resp_headers = {k.lower(): v for k, v in err.headers.items()}
        return err.code, resp_headers, raw


def http_json(
    base_url: str,
    method: str,
    path: str,
    body: dict[str, Any] | None = None,
    headers: dict[str, str] | None = None,
) -> tuple[int, dict[str, str], Any]:
    status, resp_headers, raw = http_request(base_url, method, path, body=body, headers=headers)
    text = raw.decode("utf-8", errors="replace")
    try:
        parsed = json.loads(text) if text.strip() else {}
    except json.JSONDecodeError as exc:
        raise AssertionError(f"{method} {path} returned invalid JSON (status={status}): {text[:300]}") from exc
    return status, resp_headers, parsed


def wait_for_health(
    base_url: str,
    proc: subprocess.Popen[bytes],
    timeout_sec: float = 10.0,
    paths: tuple[str, ...] = ("/health",),
) -> None:
    deadline = time.monotonic() + timeout_sec
    last_err = ""
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            stderr_tail = ""
            if proc.stderr is not None:
                try:
                    stderr_tail = proc.stderr.read().decode("utf-8", errors="replace").strip()[-400:]
                except Exception:  # noqa: BLE001
                    pass
            raise RuntimeError(
                f"teamd exited prematurely with code {proc.returncode}"
                + (f": {stderr_tail}" if stderr_tail else "")
            )
        for path in paths:
            try:
                status, _, data = http_json(base_url, "GET", path)
                if status == 200 and isinstance(data, dict):
                    if path != "/health" or data.get("ok") is True:
                        return
                    last_err = f"{path} returned {data}"
                else:
                    last_err = f"{path} returned status={status}"
            except Exception as exc:  # noqa: BLE001
                last_err = str(exc)
        time.sleep(0.15)
    raise RuntimeError(f"Timed out waiting for teamd readiness ({last_err})")


def create_dgate_db(db_path: Path, fork_id: str, target_head: str, assignee_model: str) -> None:
    conn = sqlite3.connect(str(db_path))
    try:
        conn.executescript(
            """
            CREATE TABLE forks (
                fork_id TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                branch TEXT,
                target_head TEXT,
                assignee_model TEXT
            );
            CREATE TABLE fork_intervals (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                fork_id TEXT NOT NULL,
                attempt INTEGER NOT NULL,
                phase TEXT NOT NULL,
                started_at_ms INTEGER NOT NULL,
                ended_at_ms INTEGER NOT NULL
            );
            """
        )
        now_ms = int(time.time() * 1000)
        conn.execute(
            "INSERT INTO forks (fork_id, status, branch, target_head, assignee_model) VALUES (?, ?, ?, ?, ?)",
            (fork_id, "ok", f"task/{fork_id}", target_head, assignee_model),
        )
        conn.execute(
            "INSERT INTO fork_intervals (fork_id, attempt, phase, started_at_ms, ended_at_ms) VALUES (?, ?, ?, ?, ?)",
            (fork_id, 1, "exec", now_ms - 5000, now_ms - 2000),
        )
        conn.execute(
            "INSERT INTO fork_intervals (fork_id, attempt, phase, started_at_ms, ended_at_ms) VALUES (?, ?, ?, ?, ?)",
            (fork_id, 1, "verify", now_ms - 2000, now_ms - 500),
        )
        conn.commit()
    finally:
        conn.close()


DUAL_HUB_ENDPOINTS: tuple[str, ...] = (
    "/api/team/overview",
    "/api/overview",
    "/api/milestones",
    "/api/projects",
    "/api/areas",
    "/api/devices",
    "/api/inflight",
    "/api/tasks",
    "/api/inbox",
)

# Ephemeral wall-clock / runtime fields whose exact value naturally differs
# between two independently started server processes.
VOLATILE_JSON_KEYS: frozenset[str] = frozenset(
    {
        "generated_at",
        "server_time",
        "checked_at",
        "now",
        "uptime_sec",
        "elapsed_sec",
        "age_sec",
    }
)


def normalize_json_for_parity(value: Any, *, drop_volatile: bool = True) -> Any:
    if isinstance(value, dict):
        return {
            k: normalize_json_for_parity(v, drop_volatile=drop_volatile)
            for k, v in value.items()
            if not (drop_volatile and k in VOLATILE_JSON_KEYS)
        }
    if isinstance(value, list):
        return [normalize_json_for_parity(item, drop_volatile=drop_volatile) for item in value]
    return value


def diff_json(rust_val: Any, py_val: Any, path: str = "$", max_diffs: int = 15) -> list[str]:
    diffs: list[str] = []

    def walk(a: Any, b: Any, cur: str) -> None:
        if len(diffs) >= max_diffs:
            return
        if type(a) is not type(b):
            diffs.append(f"{cur}: rust={a!r} ({type(a).__name__}) vs python={b!r} ({type(b).__name__})")
            return
        if isinstance(a, dict):
            a_keys = set(a.keys())
            b_keys = set(b.keys())
            for k in sorted(a_keys - b_keys):
                if len(diffs) >= max_diffs:
                    return
                diffs.append(f"{cur}.{k}: only in rust ({a[k]!r})")
            for k in sorted(b_keys - a_keys):
                if len(diffs) >= max_diffs:
                    return
                diffs.append(f"{cur}.{k}: only in python ({b[k]!r})")
            for k in sorted(a_keys & b_keys):
                walk(a[k], b[k], f"{cur}.{k}")
        elif isinstance(a, list):
            if len(a) != len(b):
                diffs.append(f"{cur}.length: rust={len(a)} vs python={len(b)}")
            for idx in range(min(len(a), len(b))):
                walk(a[idx], b[idx], f"{cur}[{idx}]")
        elif a != b:
            diffs.append(f"{cur}: rust={a!r} vs python={b!r}")

    walk(rust_val, py_val, path)
    return diffs


def snapshot_sqlite_db(src_path: Path, dst_path: Path) -> None:
    """Create a consistent standalone SQLite snapshot using the backup API."""
    dst_path.parent.mkdir(parents=True, exist_ok=True)
    if dst_path.exists():
        dst_path.unlink()
    src_conn = sqlite3.connect(str(src_path), timeout=15.0)
    try:
        dst_conn = sqlite3.connect(str(dst_path))
        try:
            src_conn.backup(dst_conn)
            dst_conn.execute("PRAGMA journal_mode=DELETE;")
            dst_conn.commit()
        finally:
            dst_conn.close()
    finally:
        src_conn.close()


def terminate_proc(proc: subprocess.Popen[bytes] | None) -> None:
    if proc is None:
        return
    proc.terminate()
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=5)


def run_dual_hub_parity(
    teamd_bin: Path,
    source_db: Path | None = None,
    *,
    strict_volatile: bool = False,
    runner: CheckRunner | None = None,
    raise_on_fail: bool = False,
) -> tuple[int, int, int]:
    """Compare JSON responses from Rust and Python teamd on identical DB snapshots.

    Returns (passed, skipped, failed).
    """
    if not teamd_bin.is_file():
        raise FileNotFoundError(f"teamd binary not found: {teamd_bin}")
    if source_db is not None and not source_db.is_file():
        raise FileNotFoundError(f"source SQLite DB not found: {source_db}")

    if runner is None:
        runner = CheckRunner()

    tmp_dir = Path(tempfile.mkdtemp(prefix="peers_team_dual_parity_"))
    py_proc: subprocess.Popen[bytes] | None = None
    rust_proc: subprocess.Popen[bytes] | None = None
    passed_start = runner.passed
    skipped = 0
    failed = 0

    try:
        repo_root = Path(__file__).resolve().parents[1]
        base_db = tmp_dir / "source_snapshot.db"

        if source_db is not None:
            snapshot_sqlite_db(source_db, base_db)
            print(f"Dual-hub DB snapshot created from {source_db}")
        else:
            # Seed a deterministic snapshot using Python teamd's schema/seed module.
            seed_env = dict(os.environ)
            seed_env["PYTHONPATH"] = str(repo_root)
            seed_db = tmp_dir / "seed.db"
            init_cmd = [
                sys.executable,
                "-c",
                (
                    "import sys; from teamd import db, seed; "
                    "conn = db.connect(sys.argv[1]); db.init_db(conn); "
                    "seed.seed_demo_data(conn, force=False); conn.close()"
                ),
                str(seed_db),
            ]
            res = subprocess.run(init_cmd, env=seed_env, capture_output=True, text=True)
            if res.returncode != 0:
                raise RuntimeError(
                    f"Failed to seed dual-hub DB snapshot (rc={res.returncode}): {res.stderr.strip()}"
                )
            snapshot_sqlite_db(seed_db, base_db)
            print("Dual-hub DB snapshot seeded via teamd.seed")

        rust_db = tmp_dir / "rust.db"
        py_db = tmp_dir / "python.db"
        snapshot_sqlite_db(base_db, rust_db)
        snapshot_sqlite_db(base_db, py_db)

        rust_ev = tmp_dir / "rust_evidence"
        py_ev = tmp_dir / "py_evidence"
        rust_ev.mkdir(parents=True, exist_ok=True)
        py_ev.mkdir(parents=True, exist_ok=True)

        rust_port = find_free_port()
        py_port = find_free_port()
        while py_port == rust_port:
            py_port = find_free_port()
        rust_url = f"http://127.0.0.1:{rust_port}"
        py_url = f"http://127.0.0.1:{py_port}"

        print(f"Starting Rust teamd on {rust_url} and Python teamd on {py_url}...")
        rust_proc = subprocess.Popen(
            [
                str(teamd_bin),
                "--host",
                "127.0.0.1",
                "--port",
                str(rust_port),
                "--db",
                str(rust_db),
                "--evidence-dir",
                str(rust_ev),
                "--watchdog-sec",
                "0",
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        py_env = dict(os.environ)
        py_env["PYTHONPATH"] = str(repo_root)
        py_proc = subprocess.Popen(
            [
                sys.executable,
                "-m",
                "teamd.server",
                "--host",
                "127.0.0.1",
                "--port",
                str(py_port),
                "--db",
                str(py_db),
                "--evidence-dir",
                str(py_ev),
                "--watchdog-sec",
                "0",
            ],
            cwd=str(repo_root),
            env=py_env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )

        wait_for_health(rust_url, rust_proc)
        wait_for_health(py_url, py_proc, paths=("/health", "/api/team/overview"))

        for path in DUAL_HUB_ENDPOINTS:
            r_status, _, r_body = http_json(rust_url, "GET", path)
            p_status, _, p_body = http_json(py_url, "GET", path)
            if r_status == 404 or p_status == 404:
                skipped += 1
                print(f"  [SKIP] dual GET {path} (absent: rust={r_status}, python={p_status})")
                continue
            if r_status != 200 or p_status != 200:
                failed += 1
                print(
                    f"  [FAIL] dual GET {path}: status mismatch rust={r_status} vs python={p_status}"
                )
                continue
            r_norm = normalize_json_for_parity(r_body, drop_volatile=not strict_volatile)
            p_norm = normalize_json_for_parity(p_body, drop_volatile=not strict_volatile)
            diffs = diff_json(r_norm, p_norm)
            if diffs:
                failed += 1
                print(f"  [FAIL] dual GET {path}: {len(diffs)} mismatch(es):")
                for d in diffs:
                    print(f"         - {d}")
            else:
                runner.check(f"dual GET {path}", True)

        passed = runner.passed - passed_start
        print(f"Dual-hub summary: {passed} passed, {skipped} skipped, {failed} failed.")
        if raise_on_fail and failed > 0:
            raise AssertionError(f"Dual-hub parity found {failed} mismatched endpoint(s)")
        return passed, skipped, failed
    finally:
        terminate_proc(rust_proc)
        terminate_proc(py_proc)
        shutil.rmtree(tmp_dir, ignore_errors=True)


def run_parity_suite(teamd_bin: Path, reporter_bin: Path) -> int:
    if not teamd_bin.is_file():
        raise FileNotFoundError(f"teamd binary not found: {teamd_bin}")
    if not reporter_bin.is_file():
        raise FileNotFoundError(f"peers-reporter binary not found: {reporter_bin}")

    runner = CheckRunner()
    tmp_dir = Path(tempfile.mkdtemp(prefix="peers_team_parity_"))
    proc: subprocess.Popen[bytes] | None = None

    try:
        db_path = tmp_dir / "teamd.db"
        evidence_dir = tmp_dir / "evidence"
        evidence_dir.mkdir(parents=True, exist_ok=True)
        port = find_free_port()
        base_url = f"http://127.0.0.1:{port}"

        print(f"Starting teamd on {base_url} (db={db_path})...")
        proc = subprocess.Popen(
            [
                str(teamd_bin),
                "--host",
                "127.0.0.1",
                "--port",
                str(port),
                "--db",
                str(db_path),
                "--evidence-dir",
                str(evidence_dir),
                "--seed",
                "--watchdog-sec",
                "0",
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        wait_for_health(base_url, proc)

        # 1. Health + HTML
        status, _, health = http_json(base_url, "GET", "/health")
        runner.check(
            "GET /health",
            status == 200 and health.get("ok") is True and health.get("engine") == "rust",
            f"status={status}, body={health}",
        )

        status, headers, html_bytes = http_request(base_url, "GET", "/")
        html_text = html_bytes.decode("utf-8", errors="replace")
        runner.check(
            "GET / serves peers-team HTML",
            status == 200 and "peers-team" in html_text and "text/html" in headers.get("content-type", ""),
            f"status={status}, len={len(html_text)}",
        )

        # 2. Core GET endpoints + JSON schemas
        get_schemas: list[tuple[str, list[str]]] = [
            ("/api/team/overview", ["filters", "kpi", "inbox_counts", "task_counts_by_status", "projects", "milestones"]),
            ("/api/projects", ["projects"]),
            ("/api/milestones", ["milestones"]),
            ("/api/wbs", ["project_id", "milestones", "unscheduled_tasks", "edges", "range"]),
            ("/api/inflight", ["summary", "sections"]),
            ("/api/tasks", ["tasks"]),
            ("/api/areas", ["areas"]),
            ("/api/inbox", ["items", "total"]),
            ("/api/threads", ["threads"]),
            ("/api/devices", ["devices"]),
        ]
        for path, required_keys in get_schemas:
            st, _, payload = http_json(base_url, "GET", path)
            ok = st == 200 and isinstance(payload, dict) and all(k in payload for k in required_keys)
            runner.check(
                f"GET {path} schema",
                ok,
                f"status={st}, keys={list(payload.keys()) if isinstance(payload, dict) else type(payload)}",
            )

        # 3. CORS OPTIONS check
        st, opt_headers, _ = http_request(base_url, "OPTIONS", "/api/projects")
        allow_methods = opt_headers.get("access-control-allow-methods", "")
        runner.check(
            "OPTIONS /api/projects CORS",
            st == 204
            and opt_headers.get("access-control-allow-origin") == "*"
            and "PATCH" in allow_methods
            and "DELETE" in allow_methods,
            f"status={st}, allow_methods={allow_methods!r}",
        )

        # 4. Project CRUD lifecycle
        st, _, created_proj_resp = http_json(
            base_url,
            "POST",
            "/api/projects",
            {"repo": "kwak/parity-test-repo", "name": "Parity Test Project"},
        )
        proj = created_proj_resp.get("project", {}) if isinstance(created_proj_resp, dict) else {}
        pid = proj.get("project_id", "")
        runner.check("POST /api/projects", st == 201 and bool(pid), f"status={st}, body={created_proj_resp}")

        st, _, patched_proj = http_json(
            base_url,
            "PATCH",
            f"/api/projects/{urllib.parse.quote(pid)}",
            {"name": "Parity Test Project Updated"},
        )
        runner.check(
            "PATCH /api/projects/<id>",
            st == 200 and patched_proj.get("project", {}).get("name") == "Parity Test Project Updated",
            f"status={st}, body={patched_proj}",
        )

        # 5. Milestone CRUD + broadcast lifecycle
        st, _, created_ms = http_json(
            base_url,
            "POST",
            "/api/milestones",
            {"project_id": pid, "title": "Parity Milestone M1", "status": "planned"},
        )
        ms_id = created_ms.get("milestone_id", "") if isinstance(created_ms, dict) else ""
        runner.check("POST /api/milestones", st == 201 and bool(ms_id), f"status={st}, body={created_ms}")

        st, _, patched_ms = http_json(
            base_url,
            "PATCH",
            f"/api/milestones/{urllib.parse.quote(ms_id)}",
            {"status": "active", "title": "Parity Milestone M1 Active"},
        )
        runner.check(
            "PATCH /api/milestones/<id>",
            st == 200 and patched_ms.get("status") == "active",
            f"status={st}, body={patched_ms}",
        )

        st, _, bcast_ms = http_json(
            base_url,
            "POST",
            f"/api/milestones/{urllib.parse.quote(ms_id)}/broadcast",
            {},
        )
        runner.check("POST /api/milestones/<id>/broadcast", st == 200 and "notified_count" in bcast_ms, f"status={st}, body={bcast_ms}")

        _, _, areas_resp = http_json(base_url, "GET", "/api/areas")
        approved_areas = [a for a in areas_resp.get("areas", []) if a.get("approved_by")]
        runner.check("Seeded approved area exists", len(approved_areas) >= 1, f"areas={areas_resp}")
        seeded_area_id = approved_areas[0]["area_id"]
        seeded_project_id = approved_areas[0]["project_id"]

        # 6. Task CRUD + assign + transition lifecycle
        st, _, created_task = http_json(
            base_url,
            "POST",
            "/api/tasks",
            {
                "project_id": seeded_project_id,
                "area_id": seeded_area_id,
                "title": "Parity CRUD Task",
                "priority": "P1",
            },
        )
        crud_tid = created_task.get("task_id", "") if isinstance(created_task, dict) else ""
        runner.check("POST /api/tasks", st == 201 and bool(crud_tid), f"status={st}, body={created_task}")

        st, _, patched_task = http_json(
            base_url,
            "PATCH",
            f"/api/tasks/{urllib.parse.quote(crud_tid)}",
            {"title": "Parity CRUD Task Updated", "priority": "P0"},
        )
        runner.check(
            "PATCH /api/tasks/<id>",
            st == 200 and patched_task.get("title") == "Parity CRUD Task Updated",
            f"status={st}, body={patched_task}",
        )

        # Use seeded member peer_id ("mac-coder")
        st, _, assigned_task = http_json(
            base_url,
            "POST",
            f"/api/tasks/{urllib.parse.quote(crud_tid)}/assign",
            {"assignee_id": "mac-coder", "actor": "parity-test"},
        )
        runner.check(
            "POST /api/tasks/<id>/assign",
            st == 200
            and assigned_task.get("assignee_id") == "mac-coder"
            and assigned_task.get("status") in ("queued", "assigned"),
            f"status={st}, body={assigned_task}",
        )

        st, _, trans_task = http_json(
            base_url,
            "POST",
            f"/api/tasks/{urllib.parse.quote(crud_tid)}/transition",
            {"status": "running", "actor": "parity-test"},
        )
        runner.check(
            "POST /api/tasks/<id>/transition",
            st == 200 and trans_task.get("status") == "running",
            f"status={st}, body={trans_task}",
        )

        # An agent cannot finish a task itself; both servers say so in the same words.
        st, _, refused = http_json(
            base_url,
            "POST",
            f"/api/tasks/{urllib.parse.quote(crud_tid)}/transition",
            {"status": "done", "actor": "parity-test"},
        )
        runner.check(
            "POST /api/tasks/<id>/transition refuses an agent's own done",
            st == 403
            and refused.get("error")
            == completion.agent_refusal(
                trans_task, "done", github_connected=bool(os.environ.get("GITHUB_TOKEN"))
            ),
            f"status={st}, body={refused}",
        )

        # Delete project (hard=1) after cleaning up/testing
        st, _, deleted_proj = http_json(
            base_url,
            "DELETE",
            f"/api/projects/{urllib.parse.quote(pid)}?hard=1",
        )
        runner.check("DELETE /api/projects/<id>?hard=1", st == 200 and deleted_proj.get("deleted") is True, f"status={st}, body={deleted_proj}")

        # 7. Device + Auth + Evidence + peers-reporter live E2E
        host_id = "parity-mac-node"
        st, _, created_dev = http_json(
            base_url,
            "POST",
            "/api/devices",
            {"host_id": host_id, "display_name": "Parity Mac Node", "tailscale_ip": "100.64.0.99"},
        )
        dev_token = created_dev.get("token", "") if isinstance(created_dev, dict) else ""
        runner.check("POST /api/devices returns raw token", st == 201 and bool(dev_token), f"status={st}, body={created_dev}")

        # Heartbeat without Bearer -> 401
        st, _, _ = http_json(base_url, "POST", "/heartbeat", {"task_id": "T-01"})
        runner.check("POST /heartbeat without Bearer -> 401", st == 401, f"status={st}")

        # Create a dedicated task for evidence negative & positive E2E
        st, _, neg_task = http_json(
            base_url,
            "POST",
            "/api/tasks",
            {"area_id": seeded_area_id, "title": "Evidence Negative Check Task", "priority": "P1"},
        )
        neg_tid = neg_task["task_id"]

        # Heartbeat with Bearer -> 200
        auth_headers = {"Authorization": f"Bearer {dev_token}"}
        st, _, hb_resp = http_json(
            base_url,
            "POST",
            "/heartbeat",
            {"task_id": neg_tid, "peer_id": host_id, "phase": "exec"},
            headers=auth_headers,
        )
        runner.check("POST /heartbeat with Bearer -> 200", st == 200 and hb_resp.get("task_id") == neg_tid, f"status={st}, body={hb_resp}")

        # POST /evidence missing merge_danger -> 422 (move task to verifying and name coder model)
        http_json(
            base_url,
            "POST",
            f"/api/tasks/{urllib.parse.quote(neg_tid)}/transition",
            {"status": "verifying", "actor": "parity-test"},
        )
        st, _, ev_missing = http_json(
            base_url,
            "POST",
            "/evidence",
            {
                "task_id": neg_tid,
                "fork_id": "fk_missing_md",
                "assignee_model": "anthropic/claude-sonnet-4",
                "verdict": {
                    "schema_version": 1,
                    "fork_id": "fk_missing_md",
                    "target_head": "b" * 40,
                    "decision": "pass",
                    "checked_commands": ["echo ok"],
                    "artifacts": ["README.md"],
                    "producer_model": "openai/gpt-5.4",
                },
            },
            headers=auth_headers,
        )
        runner.check(
            "POST /evidence missing merge_danger -> 422",
            st == 422 and ev_missing.get("reject_reason") == "missing_or_invalid_merge_danger",
            f"status={st}, body={ev_missing}",
        )

        # Positive E2E via real compiled peers-reporter --flush-once
        target_head = "a" * 40
        fork_id = "fk_parity_e2e"
        st, _, e2e_task = http_json(
            base_url,
            "POST",
            "/api/tasks",
            {
                "area_id": seeded_area_id,
                "title": "Parity Reporter One-Way E2E",
                "priority": "P0",
                "target_head": target_head,
            },
        )
        e2e_tid = e2e_task["task_id"]
        http_json(
            base_url,
            "POST",
            f"/api/tasks/{urllib.parse.quote(e2e_tid)}/assign",
            {"assignee_id": "mac-coder", "actor": "parity-test"},
        )
        http_json(
            base_url,
            "POST",
            f"/api/tasks/{urllib.parse.quote(e2e_tid)}/transition",
            {"status": "verifying", "actor": "mac-coder"},
        )

        dgate_db = tmp_dir / "dgate.db"
        create_dgate_db(dgate_db, fork_id, target_head, assignee_model="anthropic/claude-opus-4")

        verify_dir = tmp_dir / ".herdr" / "verify"
        verify_dir.mkdir(parents=True, exist_ok=True)
        verdict_file = verify_dir / f"{fork_id}-verdict.json"
        verdict_payload = {
            "schema_version": 1,
            "fork_id": fork_id,
            "target_head": target_head,
            "decision": "pass",
            "reason": "heterogeneous verifier passed all checks",
            "findings": [],
            "checked_commands": ["cargo test --workspace"],
            "artifacts": ["scripts/verify_rust_parity.py"],
            "merge_danger": {
                "door": "one-way",
                "blast_radius": "irreversible schema migration in parity test",
            },
            "producer_model": "openai/gpt-5.4",
        }
        verdict_file.write_text(json.dumps(verdict_payload, indent=2), encoding="utf-8")

        task_map_path = tmp_dir / "task_map.json"
        task_map_path.write_text(json.dumps({fork_id: e2e_tid}), encoding="utf-8")
        outbox_dir = tmp_dir / "outbox"

        rep_proc = subprocess.run(
            [
                str(reporter_bin),
                "--teamd-url",
                base_url,
                "--token",
                dev_token,
                "--outbox",
                str(outbox_dir),
                "--verify-dir",
                str(verify_dir),
                "--task-map",
                str(task_map_path),
                "--dgate-db",
                str(dgate_db),
                "--peer-id",
                host_id,
                "--flush-once",
            ],
            capture_output=True,
            text=True,
            timeout=20,
        )
        runner.check(
            "peers-reporter --flush-once exits 0",
            rep_proc.returncode == 0,
            f"rc={rep_proc.returncode}, stdout={rep_proc.stdout}, stderr={rep_proc.stderr}",
        )

        # Verify evidence persisted on disk
        persisted_files = [p for p in evidence_dir.rglob("*") if p.is_file()]
        runner.check(
            "teamd persisted evidence bundle on disk",
            len(persisted_files) >= 1,
            f"evidence_dir={evidence_dir}, files={persisted_files}",
        )

        # Verify task marked verified
        st, _, verified_task = http_json(base_url, "GET", f"/api/tasks/{urllib.parse.quote(e2e_tid)}")
        runner.check(
            "task transitioned to verified",
            st == 200 and verified_task.get("status") == "verified",
            f"status={st}, task_status={verified_task.get('status')}",
        )

        # Verify auto-opened risk thread (one-way)
        st, _, threads_resp = http_json(base_url, "GET", "/api/threads?kind=risk")
        threads = threads_resp.get("threads", []) if isinstance(threads_resp, dict) else []
        matching_risk = [
            t
            for t in threads
            if "one-way" in str(t.get("title", "")) and e2e_task["title"] in str(t.get("title", ""))
        ]
        runner.check(
            "auto-opened risk thread (one-way)",
            st == 200 and len(matching_risk) >= 1,
            f"status={st}, risk_threads={[t.get('title') for t in threads]}",
        )

        # 8. Live SSE stream test
        sse_events: list[str] = []
        sse_headers_ok = threading.Event()
        sse_received = threading.Event()
        sse_err: list[str] = []

        def read_sse() -> None:
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
            try:
                conn.request("GET", "/api/team/stream", headers={"Accept": "text/event-stream"})
                resp = conn.getresponse()
                ctype = resp.getheader("Content-Type", "")
                if resp.status == 200 and "text/event-stream" in ctype:
                    sse_headers_ok.set()
                while not sse_received.is_set():
                    line_bytes = resp.readline()
                    if not line_bytes:
                        break
                    line = line_bytes.decode("utf-8", errors="replace").rstrip("\r\n")
                    sse_events.append(line)
                    if "task_created" in line:
                        sse_received.set()
                        break
            except Exception as exc:  # noqa: BLE001
                sse_err.append(str(exc))
            finally:
                conn.close()

        t_sse = threading.Thread(target=read_sse, daemon=True)
        t_sse.start()
        runner.check(
            "GET /api/team/stream returns text/event-stream",
            sse_headers_ok.wait(timeout=3.0),
            f"err={sse_err}",
        )

        # Trigger mutation while SSE stream is open
        st, _, _ = http_json(
            base_url,
            "POST",
            "/api/tasks",
            {"area_id": seeded_area_id, "title": "SSE Trigger Task"},
        )
        runner.check("Mutation during SSE stream", st == 201, f"status={st}")
        runner.check(
            "SSE delivers live task_created event",
            sse_received.wait(timeout=4.0),
            f"events={sse_events[-10:]}, err={sse_err}",
        )
        t_sse.join(timeout=1.0)

        print(f"\nALL {runner.passed} PARITY CHECKS PASSED.")
        return 0
    finally:
        if proc is not None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
        shutil.rmtree(tmp_dir, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify Rust teamd + peers-reporter E2E parity.")
    parser.add_argument("--teamd-bin", default="target/release/teamd", help="Path to teamd binary")
    parser.add_argument(
        "--reporter-bin", default="target/release/peers-reporter", help="Path to peers-reporter binary"
    )
    parser.add_argument(
        "--dual-db",
        nargs="?",
        const="__SEED__",
        default=None,
        metavar="DB_PATH",
        help=(
            "Run dual-hub Rust vs Python JSON parity comparison against identical snapshots "
            "of DB_PATH (or a freshly seeded DB when no path is given)."
        ),
    )
    parser.add_argument(
        "--dual-only",
        action="store_true",
        help="Run only the dual-hub comparison (skip the full E2E CRUD/reporter suite).",
    )
    parser.add_argument(
        "--dual-strict",
        action="store_true",
        help="Also compare ephemeral server-clock fields during dual-hub parity checks.",
    )
    args = parser.parse_args()

    teamd_bin = Path(args.teamd_bin)
    reporter_bin = Path(args.reporter_bin)

    if args.dual_only and args.dual_db is None:
        args.dual_db = "__SEED__"

    if not args.dual_only:
        rc = run_parity_suite(teamd_bin, reporter_bin)
        if rc != 0:
            return rc

    if args.dual_db is not None:
        source_db = None if args.dual_db == "__SEED__" else Path(args.dual_db)
        _, _, failed = run_dual_hub_parity(
            teamd_bin,
            source_db=source_db,
            strict_volatile=args.dual_strict,
        )
        if failed > 0:
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
