"""Unit and integration tests for reporter/reporter.py."""

from __future__ import annotations

import hashlib
import io
import json
import os
import sqlite3
import tempfile
import threading
import unittest
from contextlib import redirect_stderr, redirect_stdout
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

from reporter import (
    FileOutbox,
    OutboxFullError,
    ReporterClient,
    ReporterDaemon,
    backoff_sec,
    build_evidence_bundle,
    make_idempotency_key,
    read_dgate_fork,
    read_verdict_file,
    scan_verify_dir,
)
from reporter.reporter import main as reporter_cli_main


class _MockTeamdServer(ThreadingHTTPServer):
    allow_reuse_address = True
    daemon_threads = True

    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.evidence_status: int = 200
        self.heartbeat_status: int = 200
        self.evidence_requests: list[dict[str, Any]] = []
        self.heartbeat_requests: list[dict[str, Any]] = []
        super().__init__(("127.0.0.1", 0), _MockTeamdHandler)


class _MockTeamdHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
        return

    @property
    def mock_server(self) -> _MockTeamdServer:
        return self.server  # type: ignore[return-value]

    def _send_json(self, status: int, body: dict[str, Any]) -> None:
        raw = json.dumps(body).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_POST(self) -> None:  # noqa: N802
        length = int(self.headers.get("Content-Length", "0"))
        raw = self.rfile.read(length) if length else b"{}"
        payload = json.loads(raw.decode("utf-8"))
        auth_header = self.headers.get("Authorization", "")

        record = {
            "path": self.path,
            "authorization": auth_header,
            "payload": payload,
        }

        with self.mock_server.lock:
            if self.path == "/evidence":
                self.mock_server.evidence_requests.append(record)
                status = self.mock_server.evidence_status
            elif self.path == "/heartbeat":
                self.mock_server.heartbeat_requests.append(record)
                status = self.mock_server.heartbeat_status
            else:
                self._send_json(HTTPStatus.NOT_FOUND, {"error": "not found"})
                return

        if 200 <= status < 300:
            self._send_json(status, {"ok": True, "received": self.path})
        else:
            self._send_json(status, {"ok": False, "error": f"simulated {status}"})


def _create_sample_dgate_db(db_path: Path, fork_id: str) -> None:
    conn = sqlite3.connect(str(db_path))
    try:
        conn.execute(
            """
            CREATE TABLE forks (
                fork_id TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                branch TEXT,
                target_head TEXT,
                assignee_model TEXT
            )
            """
        )
        conn.execute(
            """
            CREATE TABLE fork_intervals (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                fork_id TEXT NOT NULL,
                attempt INTEGER NOT NULL,
                phase TEXT NOT NULL,
                started_at_ms INTEGER NOT NULL,
                ended_at_ms INTEGER NOT NULL
            )
            """
        )
        conn.execute(
            "INSERT INTO forks (fork_id, status, branch, target_head, assignee_model) VALUES (?, ?, ?, ?, ?)",
            (fork_id, "ok", "task/T-101", "a" * 40, "anthropic/claude-opus-4"),
        )
        conn.execute(
            "INSERT INTO fork_intervals (fork_id, attempt, phase, started_at_ms, ended_at_ms) VALUES (?, ?, ?, ?, ?)",
            (fork_id, 1, "exec", 1730000001000, 1730000005000),
        )
        conn.execute(
            "INSERT INTO fork_intervals (fork_id, attempt, phase, started_at_ms, ended_at_ms) VALUES (?, ?, ?, ?, ?)",
            (fork_id, 1, "verify", 1730000006000, 1730000009000),
        )
        conn.commit()
    finally:
        conn.close()


def _write_sample_verdict(verdict_path: Path, fork_id: str, target_head: str) -> bytes:
    verdict = {
        "schema_version": 1,
        "fork_id": fork_id,
        "target_head": target_head,
        "decision": "pass",
        "reason": "all checks passed",
        "findings": [],
        "checked_commands": ["python3 -m unittest discover -s tests -v"],
        "artifacts": ["tests/test_reporter.py"],
        "merge_danger": {"door": "two-way", "blast_radius": "isolated reporter package"},
        "producer_model": "openai/gpt-5.4",
    }
    raw = json.dumps(verdict, ensure_ascii=False, indent=2).encode("utf-8")
    verdict_path.parent.mkdir(parents=True, exist_ok=True)
    verdict_path.write_bytes(raw)
    return raw


class ReporterTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmpdir.name)
        self.outbox_dir = self.tmp / "outbox"
        self.server = _MockTeamdServer()
        host, port = self.server.server_address[:2]
        self.base_url = f"http://{host}:{port}"
        self._thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self._thread.start()

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self._thread.join(timeout=3)
        self._tmpdir.cleanup()

    def test_outage_503_persists_outbox_and_recovers_exactly_once(self) -> None:
        outbox = FileOutbox(self.outbox_dir)
        client = ReporterClient(self.base_url, "dev-tok-123", outbox, timeout=5.0)

        verdict_path = self.tmp / "fk_01-verdict.json"
        head = "1" * 40
        _write_sample_verdict(verdict_path, "fk_01", head)
        bundle = build_evidence_bundle(
            task_id="T-01",
            fork_id="fk_01",
            verdict_path=verdict_path,
            branch="task/T-01",
            head=head,
            assignee_model="anthropic/claude-opus-4",
            reporter_peer_id="mac-coder",
        )

        # Simulate 503 outage on teamd
        self.server.evidence_status = 503
        res1 = client.submit_evidence(bundle)
        self.assertEqual(res1["sent"], 0)
        self.assertEqual(res1["failed"], 1)
        self.assertEqual(res1["pending"], 1)
        self.assertEqual(res1["next_backoff_sec"], 2)

        pending = outbox.list_pending()
        self.assertEqual(len(pending), 1)
        # Ensure no leftover temp files from atomic write
        tmp_files = [p for p in self.outbox_dir.iterdir() if p.name.startswith(".tmp.")]
        self.assertEqual(tmp_files, [])

        # Recover server -> 200 OK
        self.server.evidence_status = 200
        res2 = client.flush_outbox()
        self.assertEqual(res2["sent"], 1)
        self.assertEqual(res2["failed"], 0)
        self.assertEqual(res2["pending"], 0)
        self.assertEqual(len(outbox.list_pending()), 0)

        # Exactly 1 successful delivery after recovery (1 failed + 1 succeeded = 2 total HTTP hits)
        self.assertEqual(len(self.server.evidence_requests), 2)
        self.assertEqual(self.server.evidence_requests[-1]["authorization"], "Bearer dev-tok-123")
        self.assertEqual(
            self.server.evidence_requests[-1]["payload"]["idempotency_key"],
            bundle["idempotency_key"],
        )

        # Re-submitting same idempotency_key must NOT re-enqueue or re-send
        res3 = client.submit_evidence(bundle)
        self.assertEqual(res3["sent"], 0)
        self.assertEqual(res3["pending"], 0)
        self.assertEqual(len(self.server.evidence_requests), 2)

    def test_422_permanent_reject_removes_from_outbox(self) -> None:
        outbox = FileOutbox(self.outbox_dir)
        client = ReporterClient(self.base_url, "dev-tok-422", outbox, timeout=5.0)

        verdict_path = self.tmp / "fk_422-verdict.json"
        _write_sample_verdict(verdict_path, "fk_422", "2" * 40)
        bundle = build_evidence_bundle("T-422", "fk_422", verdict_path)

        self.server.evidence_status = 422
        res = client.submit_evidence(bundle)
        self.assertEqual(res["sent"], 0)
        self.assertEqual(res["rejected"], 1)
        self.assertEqual(res["pending"], 0)
        self.assertEqual(len(outbox.list_pending()), 0)

        # Subsequent flush does nothing (no retry loop)
        res2 = client.flush_outbox()
        self.assertEqual(res2["sent"], 0)
        self.assertEqual(res2["rejected"], 0)
        self.assertEqual(len(self.server.evidence_requests), 1)

    def _daemon(self, verify_dir: Path, task_map: dict[str, Any], outbox: FileOutbox) -> ReporterDaemon:
        client = ReporterClient(self.base_url, "dev-tok-daemon", outbox, timeout=5.0)
        return ReporterDaemon(
            client, verify_dir=verify_dir, task_map=task_map, poll_interval_sec=0.1
        )

    def test_daemon_does_not_resend_permanently_rejected_verdict(self) -> None:
        verify_dir = self.tmp / "verify"
        _write_sample_verdict(verify_dir / "fk_409-verdict.json", "fk_409", "4" * 40)
        outbox = FileOutbox(self.outbox_dir)
        daemon = self._daemon(verify_dir, {"fk_409": "T-409"}, outbox)

        self.server.evidence_status = 409
        for _ in range(3):
            daemon.run_once(respect_backoff=True)
        self.assertEqual(len(self.server.evidence_requests), 1)
        self.assertEqual(outbox.list_pending(), [])

        # The refusal is remembered across a restart.
        restarted = self._daemon(verify_dir, {"fk_409": "T-409"}, FileOutbox(self.outbox_dir))
        restarted.run_once(respect_backoff=True)
        self.assertEqual(len(self.server.evidence_requests), 1)

        # A new verdict for the same fork has a new key and is still delivered.
        self.server.evidence_status = 200
        _write_sample_verdict(verify_dir / "fk_409-verdict.json", "fk_409", "5" * 40)
        result = restarted.run_once(respect_backoff=True)
        self.assertEqual(result["flush"]["sent"], 1)

    def test_revoked_token_keeps_evidence_until_token_is_reissued(self) -> None:
        verify_dir = self.tmp / "verify"
        _write_sample_verdict(verify_dir / "fk_401-verdict.json", "fk_401", "1" * 40)
        outbox = FileOutbox(self.outbox_dir)
        daemon = self._daemon(verify_dir, {"fk_401": "T-401"}, outbox)

        self.server.evidence_status = 401
        first = daemon.run_once(respect_backoff=True)
        self.assertEqual(first["flush"]["failed"], 1)
        self.assertEqual(len(outbox.list_pending()), 1)
        # Within the backoff window the hub is left alone.
        daemon.run_once(respect_backoff=True)
        self.assertEqual(len(self.server.evidence_requests), 1)

        self.server.evidence_status = 200
        reissued = daemon.run_once(respect_backoff=False)
        self.assertEqual(reissued["flush"]["sent"], 1)
        self.assertEqual(outbox.list_pending(), [])

    def test_full_outbox_still_drains_and_catches_up(self) -> None:
        verify_dir = self.tmp / "verify"
        task_map: dict[str, Any] = {}
        for idx in range(4):
            fork_id = f"fk_full_{idx}"
            _write_sample_verdict(verify_dir / f"{fork_id}-verdict.json", fork_id, str(idx) * 40)
            task_map[fork_id] = f"T-FULL-{idx}"
        outbox = FileOutbox(self.outbox_dir, max_files=2)
        daemon = self._daemon(verify_dir, task_map, outbox)

        with redirect_stderr(io.StringIO()) as err:
            first = daemon.run_once(respect_backoff=True)
            second = daemon.run_once(respect_backoff=True)
        self.assertEqual(first["flush"]["sent"], 2)
        self.assertEqual(second["flush"]["sent"], 2)
        self.assertIn("max_files=2", err.getvalue())
        self.assertEqual(len(self.server.evidence_requests), 4)

    def test_unreadable_evidence_file_does_not_block_other_verdicts(self) -> None:
        verify_dir = self.tmp / "verify"
        _write_sample_verdict(verify_dir / "fk_bad-verdict.json", "fk_bad", "b" * 40)
        _write_sample_verdict(verify_dir / "fk_good-verdict.json", "fk_good", "c" * 40)
        log_path = self.tmp / "late.log"
        outbox = FileOutbox(self.outbox_dir)
        daemon = self._daemon(
            verify_dir,
            {"fk_bad": {"task_id": "T-BAD", "evidence_files": [str(log_path)]}, "fk_good": "T-GOOD"},
            outbox,
        )

        with redirect_stderr(io.StringIO()) as err:
            first = daemon.run_once(respect_backoff=True)
            daemon.run_once(respect_backoff=True)
        self.assertEqual([e["fork_id"] for e in first["enqueued"]], ["fk_good"])
        self.assertEqual(first["flush"]["sent"], 1)
        self.assertEqual(err.getvalue().count("fk_bad-verdict.json"), 1)

        # Once the file appears the held-back verdict goes out too.
        log_path.write_text("ok", encoding="utf-8")
        recovered = daemon.run_once(respect_backoff=True)
        self.assertEqual([e["fork_id"] for e in recovered["enqueued"]], ["fk_bad"])
        self.assertEqual(recovered["flush"]["sent"], 1)

    def test_daemon_loop_survives_a_failing_tick(self) -> None:
        daemon = self._daemon(self.tmp / "verify", {}, FileOutbox(self.outbox_dir))
        stop = threading.Event()
        ticks: list[int] = []

        def flaky_run_once(*, respect_backoff: bool = False) -> dict[str, Any]:
            ticks.append(1)
            if len(ticks) == 1:
                raise OSError("disk hiccup")
            stop.set()
            return {}

        daemon.run_once = flaky_run_once  # type: ignore[method-assign]
        with redirect_stderr(io.StringIO()) as err:
            daemon.run_forever(stop)
        self.assertEqual(len(ticks), 2)
        self.assertIn("disk hiccup", err.getvalue())

    def test_exponential_backoff_sequence_and_cap(self) -> None:
        expected = [2, 4, 8, 16, 32, 60, 60]
        actual = [backoff_sec(attempt) for attempt in range(1, 8)]
        self.assertEqual(actual, expected)

        # Verify backoff advances on consecutive 503 failures and respect_backoff skips
        outbox = FileOutbox(self.outbox_dir)
        client = ReporterClient(self.base_url, "dev-tok-bo", outbox, timeout=5.0)
        verdict_path = self.tmp / "fk_bo-verdict.json"
        _write_sample_verdict(verdict_path, "fk_bo", "3" * 40)
        bundle = build_evidence_bundle("T-BO", "fk_bo", verdict_path)
        outbox.enqueue(bundle["idempotency_key"], "/evidence", bundle)

        self.server.evidence_status = 503
        observed_backoffs = []
        for _ in range(7):
            r = client.flush_outbox(respect_backoff=False)
            observed_backoffs.append(r["next_backoff_sec"])
        self.assertEqual(observed_backoffs, expected)

        # When respect_backoff=True, item is skipped until next_retry_at elapses
        skipped_res = client.flush_outbox(respect_backoff=True)
        self.assertEqual(skipped_res["skipped"], 1)
        self.assertEqual(skipped_res["failed"], 0)

    def test_readonly_dgate_sqlite_and_schema2_evidence_bundle(self) -> None:
        fork_id = "fk_ro_01"
        head = "a" * 40
        db_path = self.tmp / "dgate.db"
        _create_sample_dgate_db(db_path, fork_id)

        # Make DB strictly read-only at filesystem level to prove mode=ro never writes
        os.chmod(db_path, 0o444)
        try:
            dgate_info = read_dgate_fork(db_path, fork_id)
            self.assertEqual(dgate_info["fork_status"], "ok")
            self.assertEqual(len(dgate_info["intervals"]), 2)
            self.assertEqual(dgate_info["intervals"][0]["phase"], "exec")
            self.assertEqual(dgate_info["intervals"][1]["phase"], "verify")

            verdict_path = self.tmp / f"{fork_id}-verdict.json"
            raw_verdict = _write_sample_verdict(verdict_path, fork_id, head)
            expected_sha = hashlib.sha256(raw_verdict).hexdigest()

            parsed_verdict, actual_sha = read_verdict_file(verdict_path)
            self.assertEqual(actual_sha, expected_sha)
            self.assertEqual(parsed_verdict["decision"], "pass")

            artifact_file = self.tmp / "proof.log"
            artifact_bytes = b"unittest ok\n"
            artifact_file.write_bytes(artifact_bytes)

            bundle = build_evidence_bundle(
                task_id="T-101",
                fork_id=fork_id,
                verdict_path=verdict_path,
                dgate_db_path=db_path,
                reporter_peer_id="a1-coder",
                evidence_files=[artifact_file],
            )
        finally:
            os.chmod(db_path, 0o644)

        self.assertEqual(bundle["schema"], 2)
        self.assertEqual(bundle["task_id"], "T-101")
        self.assertEqual(bundle["fork_id"], fork_id)
        self.assertEqual(bundle["fork_status"], "ok")
        self.assertEqual(bundle["target_head"], head)
        self.assertEqual(bundle["branch"], "task/T-101")
        self.assertEqual(bundle["head"], head)
        self.assertEqual(bundle["assignee_model"], "anthropic/claude-opus-4")
        self.assertEqual(bundle["reporter_peer_id"], "a1-coder")
        self.assertEqual(len(bundle["intervals"]), 2)
        self.assertEqual(
            bundle["idempotency_key"],
            make_idempotency_key(fork_id, head, expected_sha),
        )
        self.assertEqual(len(bundle["evidence_files"]), 1)
        self.assertEqual(
            bundle["evidence_files"][0]["sha256"],
            hashlib.sha256(artifact_bytes).hexdigest(),
        )
        self.assertEqual(bundle["evidence_files"][0]["size"], len(artifact_bytes))

    def test_bearer_token_and_heartbeat(self) -> None:
        outbox = FileOutbox(self.outbox_dir)
        client = ReporterClient(self.base_url, "secret-device-token", outbox, timeout=5.0)

        hb_ok = client.send_heartbeat("T-09", "fk_09", "mac-coder", phase="exec")
        self.assertTrue(hb_ok["ok"])
        self.assertEqual(hb_ok["status"], 200)
        self.assertEqual(len(self.server.heartbeat_requests), 1)
        req = self.server.heartbeat_requests[0]
        self.assertEqual(req["authorization"], "Bearer secret-device-token")
        self.assertEqual(req["payload"]["task_id"], "T-09")
        self.assertEqual(req["payload"]["fork_id"], "fk_09")
        self.assertEqual(req["payload"]["peer_id"], "mac-coder")
        self.assertEqual(req["payload"]["phase"], "exec")

        # Heartbeat failure does not raise
        unreachable_client = ReporterClient("http://127.0.0.1:1", "tok", outbox, timeout=0.5)
        hb_fail = unreachable_client.send_heartbeat("T-09", "fk_09", "mac-coder")
        self.assertFalse(hb_fail["ok"])
        self.assertEqual(hb_fail["status"], 0)

    def test_outbox_max_files_and_creation_order(self) -> None:
        outbox = FileOutbox(self.outbox_dir, max_files=2)
        p1 = outbox.enqueue("k1", "/evidence", {"seq": 1})
        p2 = outbox.enqueue("k2", "/evidence", {"seq": 2})
        self.assertEqual(outbox.list_pending(), [p1, p2])

        # Duplicate enqueue is a no-op even at capacity
        self.assertEqual(outbox.enqueue("k1", "/evidence", {"seq": 1}), p1)

        with self.assertRaises(OutboxFullError):
            outbox.enqueue("k3", "/evidence", {"seq": 3})

    def test_scan_verify_dir_and_cli_flush_once(self) -> None:
        verify_dir = self.tmp / ".herdr" / "verify"
        _write_sample_verdict(verify_dir / "fk_scan-verdict.json", "fk_scan", "b" * 40)
        _write_sample_verdict(verify_dir / "fk_unmapped-verdict.json", "fk_unmapped", "c" * 40)

        outbox = FileOutbox(self.outbox_dir)
        enqueued = scan_verify_dir(
            verify_dir,
            {"fk_scan": {"task_id": "T-SCAN", "branch": "task/T-SCAN"}},
            outbox,
            reporter_peer_id="win-coder",
        )
        self.assertEqual(len(enqueued), 1)
        self.assertEqual(enqueued[0]["task_id"], "T-SCAN")

        # Re-scan must not duplicate pending items
        enqueued_again = scan_verify_dir(verify_dir, {"fk_scan": "T-SCAN"}, outbox)
        self.assertEqual(enqueued_again, [])

        # Flush via CLI --flush-once
        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = reporter_cli_main(
                [
                    "--teamd-url",
                    self.base_url,
                    "--token",
                    "cli-token",
                    "--outbox",
                    str(self.outbox_dir),
                    "--flush-once",
                ]
            )
        self.assertEqual(rc, 0)
        cli_out = json.loads(buf.getvalue())
        self.assertEqual(cli_out["flush"]["sent"], 1)
        self.assertEqual(cli_out["flush"]["pending"], 0)
        self.assertEqual(self.server.evidence_requests[-1]["authorization"], "Bearer cli-token")

        # Daemon run_once after flush does not re-enqueue sent verdict
        daemon = ReporterDaemon(
            ReporterClient(self.base_url, "cli-token", FileOutbox(self.outbox_dir)),
            verify_dir=verify_dir,
            task_map={"fk_scan": "T-SCAN"},
        )
        d_res = daemon.run_once()
        self.assertEqual(d_res["enqueued"], [])
        self.assertEqual(d_res["flush"]["sent"], 0)


if __name__ == "__main__":
    unittest.main()
