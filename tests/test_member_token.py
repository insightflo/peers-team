"""Tests that the Python reference server rejects member-prefixed device tokens."""

from __future__ import annotations

import hashlib
import http.client
import json
import tempfile
import threading
import unittest
from pathlib import Path
from typing import Any

from teamd import db
from teamd.server import create_server


MEMBER_TOKEN = "ptm_test_member_token_123"
OWNER_TOKEN = "owner_test_token_123"


class MemberTokenRejectionTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self.db_path = Path(self._tmpdir.name) / "member_token_test.db"
        self.web_dir = Path(self._tmpdir.name) / "web"
        self.web_dir.mkdir(parents=True, exist_ok=True)
        (self.web_dir / "team.html").write_text(
            "<!doctype html><html><body>teamd ok</body></html>", encoding="utf-8"
        )
        self.evidence_dir = Path(self._tmpdir.name) / "evidence"
        self.server = create_server(
            db_path=self.db_path,
            web_dir=self.web_dir,
            host="127.0.0.1",
            port=0,
            seed=True,
            quiet=True,
            evidence_dir=self.evidence_dir,
        )
        self.host, self.port = self.server.server_address[:2]
        self._thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self._thread.start()

        member_hash = hashlib.sha256(MEMBER_TOKEN.encode()).hexdigest()
        owner_hash = hashlib.sha256(OWNER_TOKEN.encode()).hexdigest()
        ts = 1_730_000_000_000
        with self.server.db_lock:
            with db.transaction(self.server.conn):
                self.server.conn.execute(
                    """
                    INSERT INTO devices (
                        host_id, display_name, tailscale_ip, token_hash, status,
                        last_seen_at, created_at
                    ) VALUES (?, ?, ?, ?, 'active', ?, ?)
                    """,
                    (
                        "member-python",
                        "Python Member",
                        None,
                        f"ptm:{member_hash}",
                        ts,
                        ts,
                    ),
                )
                self.server.conn.execute(
                    """
                    INSERT INTO devices (
                        host_id, display_name, tailscale_ip, token_hash, status,
                        last_seen_at, created_at
                    ) VALUES (?, ?, ?, ?, 'active', ?, ?)
                    """,
                    (
                        "owner-python",
                        "Python Owner",
                        None,
                        owner_hash,
                        ts,
                        ts,
                    ),
                )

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
            if "application/json" in ctype and raw:
                return resp.status, json.loads(raw)
            return resp.status, raw
        finally:
            conn.close()

    def test_member_prefixed_token_rejected_by_heartbeat_and_evidence(self) -> None:
        status, _ = self._request(
            "POST",
            "/heartbeat",
            {"task_id": "T-01"},
            {"Authorization": f"Bearer {MEMBER_TOKEN}"},
        )
        self.assertEqual(status, 401)

        status, _ = self._request(
            "POST",
            "/evidence",
            {"task_id": "T-01"},
            {"Authorization": f"Bearer {MEMBER_TOKEN}"},
        )
        self.assertEqual(status, 401)

    def test_owner_device_token_still_authenticates_heartbeat(self) -> None:
        status, _ = self._request(
            "POST",
            "/heartbeat",
            {"task_id": "T-01"},
            {"Authorization": f"Bearer {OWNER_TOKEN}"},
        )
        self.assertEqual(status, 200)


if __name__ == "__main__":
    unittest.main()
