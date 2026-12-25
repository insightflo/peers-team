"""Device-local dgate watcher, schema-2 evidence builder, and idempotent outbox reporter.

Stdlib-only implementation for peers-team:
- FileOutbox: atomic write -> fsync -> os.replace outbox with idempotency tracking
- Read-only dgate SQLite inspection (strictly ``mode=ro`` URI)
- Evidence bundle schema 2 builder (docs/design.md §5)
- ReporterClient & ReporterDaemon with exponential backoff (2s -> 60s)
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sqlite3
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

DEFAULT_OUTBOX_DIR = Path.home() / ".peers-team" / "outbox"
DEFAULT_MAX_FILES = 500
# The bundle itself is refused, so resending the same bytes cannot succeed.
# 401/403 are deliberately absent: they describe the device token, not the evidence,
# and the queued bundle must survive until the token is reissued.
PERMANENT_REJECT_STATUSES: frozenset[int] = frozenset({400, 409, 422})


class OutboxFullError(RuntimeError):
    """Raised when the local outbox reaches its configured max_files limit."""


def _now_ms() -> int:
    return int(time.time() * 1000)


def backoff_sec(attempt: int) -> int:
    """Compute exponential backoff seconds capped at 60s: 2, 4, 8, 16, 32, 60."""
    if attempt <= 0:
        return 2
    return min(60, 2**attempt)


def _safe_key(idempotency_key: str) -> str:
    """Convert an idempotency key into a collision-resistant, filesystem-safe stem."""
    cleaned = re.sub(r"[^A-Za-z0-9._-]+", "_", idempotency_key).strip("._")
    digest = hashlib.sha256(idempotency_key.encode("utf-8")).hexdigest()[:12]
    if not cleaned:
        return f"item_{digest}"
    if len(cleaned) > 160:
        cleaned = cleaned[:160].rstrip("._")
    return f"{cleaned}_{digest}"


def _atomic_write_bytes(target_path: Path, data: bytes) -> None:
    """Atomically write bytes via temp file -> flush -> fsync -> os.replace."""
    target_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_name = f".tmp.{os.getpid()}.{time.time_ns()}.{target_path.name}"
    tmp_path = target_path.parent / tmp_name
    try:
        with open(tmp_path, "wb") as fh:
            fh.write(data)
            fh.flush()
            os.fsync(fh.fileno())
        os.replace(tmp_path, target_path)
    except Exception:
        try:
            tmp_path.unlink(missing_ok=True)
        except OSError:
            pass
        raise


def _atomic_write_json(target_path: Path, obj: Any) -> None:
    raw = json.dumps(obj, ensure_ascii=False, sort_keys=True, indent=2).encode("utf-8")
    _atomic_write_bytes(target_path, raw)


class FileOutbox:
    """Atomic filesystem outbox with idempotency tracking and max_files cap."""

    _SENT_FILE = ".sent_keys.json"
    _REJECTED_FILE = ".rejected_log.json"
    _REJECTED_KEYS_FILE = ".rejected_keys.json"

    def __init__(
        self,
        outbox_dir: str | Path | None = None,
        *,
        max_files: int = DEFAULT_MAX_FILES,
    ) -> None:
        self.dir = Path(outbox_dir).expanduser() if outbox_dir is not None else DEFAULT_OUTBOX_DIR
        self.max_files = max(1, int(max_files))
        self.dir.mkdir(parents=True, exist_ok=True)
        self._lock = threading.RLock()
        self._sent_keys: set[str] = self._load_keys(self._sent_path())
        self._rejected_keys: set[str] = self._load_keys(self._rejected_keys_path())
        self._rejected: list[dict[str, Any]] = self._load_rejected()

    def _sent_path(self) -> Path:
        return self.dir / self._SENT_FILE

    def _rejected_path(self) -> Path:
        return self.dir / self._REJECTED_FILE

    def _rejected_keys_path(self) -> Path:
        return self.dir / self._REJECTED_KEYS_FILE

    @staticmethod
    def _load_keys(path: Path) -> set[str]:
        if not path.is_file():
            return set()
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(data, list):
                return {str(k) for k in data}
        except (OSError, json.JSONDecodeError):
            pass
        return set()

    def _save_sent_keys(self) -> None:
        _atomic_write_json(self._sent_path(), sorted(self._sent_keys))

    def _load_rejected(self) -> list[dict[str, Any]]:
        path = self._rejected_path()
        if not path.is_file():
            return []
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(data, list):
                return [item for item in data if isinstance(item, dict)]
        except (OSError, json.JSONDecodeError):
            pass
        return []

    def _save_rejected(self) -> None:
        # Keep the most recent 500 rejection records to bound metadata growth.
        del self._rejected[:-500]
        _atomic_write_json(self._rejected_path(), self._rejected)

    def path_for_key(self, idempotency_key: str) -> Path:
        return self.dir / f"{_safe_key(idempotency_key)}.json"

    def is_sent(self, idempotency_key: str) -> bool:
        with self._lock:
            return idempotency_key in self._sent_keys

    def is_rejected(self, idempotency_key: str) -> bool:
        """Return True when teamd already refused this exact bundle for good."""
        with self._lock:
            return idempotency_key in self._rejected_keys

    def is_pending(self, idempotency_key: str) -> bool:
        with self._lock:
            return self.path_for_key(idempotency_key).is_file()

    def enqueue(
        self,
        idempotency_key: str,
        endpoint: str,
        payload: dict[str, Any],
    ) -> Path:
        """Atomically persist a pending request unless already pending or sent."""
        if not idempotency_key or not isinstance(idempotency_key, str):
            raise ValueError("idempotency_key must be a non-empty string.")
        if not endpoint or not isinstance(endpoint, str):
            raise ValueError("endpoint must be a non-empty string.")

        with self._lock:
            target = self.path_for_key(idempotency_key)
            if idempotency_key in self._sent_keys or target.is_file():
                return target

            pending = self.list_pending()
            if len(pending) >= self.max_files:
                raise OutboxFullError(
                    f"Outbox at {self.dir} reached max_files={self.max_files}."
                )

            entry = {
                "idempotency_key": idempotency_key,
                "endpoint": endpoint,
                "payload": payload,
                "created_at": _now_ms(),
                "created_at_ns": time.time_ns(),
                "attempts": 0,
                "next_retry_at": 0.0,
                "last_error": None,
            }
            _atomic_write_json(target, entry)
            return target

    def list_pending(self) -> list[Path]:
        """Return pending outbox files ordered by creation time."""
        with self._lock:
            if not self.dir.is_dir():
                return []
            candidates: list[tuple[int, str, Path]] = []
            for p in self.dir.iterdir():
                if not p.is_file():
                    continue
                if p.name.startswith(".") or not p.name.endswith(".json"):
                    continue
                order_ns = 0
                try:
                    data = json.loads(p.read_text(encoding="utf-8"))
                    if isinstance(data, dict) and isinstance(data.get("created_at_ns"), int):
                        order_ns = data["created_at_ns"]
                    else:
                        order_ns = p.stat().st_mtime_ns
                except (OSError, json.JSONDecodeError):
                    try:
                        order_ns = p.stat().st_mtime_ns
                    except OSError:
                        continue
                candidates.append((order_ns, p.name, p))
            candidates.sort(key=lambda item: (item[0], item[1]))
            return [item[2] for item in candidates]

    def read_item(self, path: Path) -> dict[str, Any]:
        with self._lock:
            data = json.loads(Path(path).read_text(encoding="utf-8"))
            if not isinstance(data, dict):
                raise ValueError(f"Outbox item must be a JSON object: {path}")
            return data

    def update_item(self, path: Path, item: dict[str, Any]) -> None:
        with self._lock:
            _atomic_write_json(Path(path), item)

    def mark_sent(self, path: Path, idempotency_key: str) -> None:
        """Record idempotency_key as sent and remove the outbox file."""
        with self._lock:
            self._sent_keys.add(idempotency_key)
            self._save_sent_keys()
            Path(path).unlink(missing_ok=True)

    def remember_rejected_key(self, idempotency_key: str) -> None:
        """Persist a refused key so directory rescans do not queue it again."""
        with self._lock:
            if idempotency_key not in self._rejected_keys:
                self._rejected_keys.add(idempotency_key)
                _atomic_write_json(self._rejected_keys_path(), sorted(self._rejected_keys))

    def mark_rejected(self, path: Path, reason: str) -> None:
        """Remove permanently rejected item from outbox and log reason."""
        with self._lock:
            p = Path(path)
            key = p.stem
            if p.is_file():
                try:
                    item = json.loads(p.read_text(encoding="utf-8"))
                    if isinstance(item, dict) and item.get("idempotency_key"):
                        key = str(item["idempotency_key"])
                except (OSError, json.JSONDecodeError):
                    pass
            self._rejected.append(
                {
                    "idempotency_key": key,
                    "path": str(p),
                    "reason": str(reason),
                    "rejected_at": _now_ms(),
                }
            )
            self._save_rejected()
            p.unlink(missing_ok=True)


def read_dgate_fork(dgate_db_path: str | Path, fork_id: str) -> dict[str, Any]:
    """Read fork metadata and intervals from dgate SQLite strictly in read-only mode."""
    resolved = Path(dgate_db_path).expanduser().resolve()
    if not resolved.is_file():
        raise FileNotFoundError(f"dgate DB not found: {resolved}")

    uri = f"file:{urllib.parse.quote(str(resolved))}?mode=ro"
    conn = sqlite3.connect(uri, uri=True)
    conn.row_factory = sqlite3.Row
    try:
        tables = {
            row[0]
            for row in conn.execute(
                "SELECT name FROM sqlite_master WHERE type='table'"
            ).fetchall()
        }

        fork_dict: dict[str, Any] | None = None
        if "forks" in tables:
            cols = {
                row[1]
                for row in conn.execute("PRAGMA table_info(forks)").fetchall()
            }
            id_col = "fork_id" if "fork_id" in cols else ("id" if "id" in cols else None)
            if id_col is not None:
                row = conn.execute(
                    f"SELECT * FROM forks WHERE {id_col} = ? LIMIT 1",
                    (fork_id,),
                ).fetchone()
                if row is not None:
                    fork_dict = dict(row)

        intervals: list[dict[str, Any]] = []
        if "fork_intervals" in tables:
            iv_cols = {
                row[1]
                for row in conn.execute("PRAGMA table_info(fork_intervals)").fetchall()
            }
            if "fork_id" in iv_cols:
                order_parts = [c for c in ("attempt", "started_at_ms") if c in iv_cols]
                order_clause = f" ORDER BY {', '.join(order_parts)}" if order_parts else ""
                rows = conn.execute(
                    f"SELECT * FROM fork_intervals WHERE fork_id = ?{order_clause}",
                    (fork_id,),
                ).fetchall()
                intervals = [dict(r) for r in rows]

        fork_status = "unknown"
        if fork_dict is not None:
            for key in ("status", "fork_status", "state"):
                if fork_dict.get(key):
                    fork_status = str(fork_dict[key])
                    break

        return {
            "fork": fork_dict,
            "fork_status": fork_status,
            "intervals": intervals,
        }
    finally:
        conn.close()


def read_verdict_file(verdict_path: str | Path) -> tuple[dict[str, Any], str]:
    """Load verdict JSON file and return (parsed_dict, raw_bytes_sha256_hex)."""
    p = Path(verdict_path).expanduser()
    raw = p.read_bytes()
    verdict_sha256 = hashlib.sha256(raw).hexdigest()
    parsed = json.loads(raw.decode("utf-8"))
    if not isinstance(parsed, dict):
        raise ValueError(f"Verdict file must contain a JSON object: {p}")
    return parsed, verdict_sha256


def make_idempotency_key(fork_id: str, target_head: str, verdict_sha256: str) -> str:
    """Build canonical idempotency key per docs/design.md §5."""
    return f"{fork_id}:{target_head}:{verdict_sha256}"


def _hash_evidence_files(
    evidence_files: list[str | Path | dict[str, Any]] | None,
) -> list[dict[str, Any]]:
    result: list[dict[str, Any]] = []
    if not evidence_files:
        return result
    for entry in evidence_files:
        if isinstance(entry, dict) and {"path", "sha256", "size"}.issubset(entry.keys()):
            result.append(
                {
                    "path": str(entry["path"]),
                    "sha256": str(entry["sha256"]),
                    "size": int(entry["size"]),
                }
            )
            continue
        p = Path(str(entry)).expanduser()
        raw = p.read_bytes()
        result.append(
            {
                "path": str(entry),
                "sha256": hashlib.sha256(raw).hexdigest(),
                "size": len(raw),
            }
        )
    return result


def build_evidence_bundle(
    task_id: str,
    fork_id: str,
    verdict_path: str | Path,
    *,
    dgate_db_path: str | Path | None = None,
    branch: str = "",
    head: str = "",
    assignee_model: str = "",
    reporter_peer_id: str = "",
    evidence_files: list[str | Path | dict[str, Any]] | None = None,
) -> dict[str, Any]:
    """Build a schema-2 evidence bundle matching docs/design.md §5."""
    verdict, verdict_sha256 = read_verdict_file(verdict_path)

    fork_status = "ok"
    intervals: list[dict[str, Any]] = []
    fork_meta: dict[str, Any] = {}
    if dgate_db_path is not None:
        dgate_info = read_dgate_fork(dgate_db_path, fork_id)
        fork_status = str(dgate_info.get("fork_status") or "unknown")
        intervals = list(dgate_info.get("intervals") or [])
        fork_meta = dgate_info.get("fork") or {}
    elif verdict.get("decision"):
        fork_status = "ok" if verdict.get("decision") == "pass" else str(verdict["decision"])

    target_head = str(
        verdict.get("target_head")
        or head
        or fork_meta.get("target_head")
        or fork_meta.get("head")
        or ""
    )
    resolved_head = head or target_head
    resolved_branch = branch or str(fork_meta.get("branch") or "")
    resolved_assignee_model = assignee_model or str(
        fork_meta.get("assignee_model") or fork_meta.get("model") or ""
    )

    computed_files = _hash_evidence_files(evidence_files)
    idempotency_key = make_idempotency_key(fork_id, target_head, verdict_sha256)

    return {
        "schema": 2,
        "task_id": task_id,
        "fork_id": fork_id,
        "fork_status": fork_status,
        "target_head": target_head,
        "verdict_path": str(verdict_path),
        "verdict": verdict,
        "intervals": intervals,
        "evidence_files": computed_files,
        "branch": resolved_branch,
        "head": resolved_head,
        "assignee_model": resolved_assignee_model,
        "reporter_peer_id": reporter_peer_id,
        "reported_at": _now_ms(),
        "verdict_sha256": verdict_sha256,
        "idempotency_key": idempotency_key,
    }


class ReporterClient:
    """HTTP client for teamd with outbox-backed idempotent evidence delivery."""

    def __init__(
        self,
        teamd_url: str,
        device_token: str,
        outbox: FileOutbox,
        timeout: float = 10.0,
    ) -> None:
        self.teamd_url = teamd_url.rstrip("/")
        self.device_token = device_token
        self.outbox = outbox
        self.timeout = float(timeout)

    def _post_json(
        self,
        endpoint: str,
        payload: dict[str, Any],
    ) -> tuple[int, Any]:
        url = f"{self.teamd_url}/{endpoint.lstrip('/')}"
        body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        headers = {
            "Content-Type": "application/json; charset=utf-8",
            "Authorization": f"Bearer {self.device_token}",
        }
        req = urllib.request.Request(url, data=body, headers=headers, method="POST")
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                status = int(resp.status)
                raw = resp.read().decode("utf-8", errors="replace")
                return status, self._parse_response_body(raw)
        except urllib.error.HTTPError as exc:
            status = int(exc.code)
            try:
                raw = exc.read().decode("utf-8", errors="replace")
            except OSError:
                raw = str(exc.reason)
            finally:
                exc.close()
            return status, self._parse_response_body(raw)
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            return 0, str(exc)

    @staticmethod
    def _parse_response_body(raw: str) -> Any:
        if not raw:
            return {}
        try:
            return json.loads(raw)
        except json.JSONDecodeError:
            return raw

    def flush_outbox(self, *, respect_backoff: bool = False) -> dict[str, Any]:
        """Deliver pending outbox items in creation order.

        - 2xx -> mark_sent
        - 400/409/422 -> mark_rejected and remember the key (prevent infinite retry loop)
        - 401/403 / 5xx / URLError / timeout -> keep in outbox with exponential backoff
        """
        sent = 0
        rejected = 0
        failed = 0
        skipped = 0
        next_backoff_sec = 0
        results: list[dict[str, Any]] = []
        now = time.time()

        for path in self.outbox.list_pending():
            try:
                item = self.outbox.read_item(path)
            except (OSError, ValueError, json.JSONDecodeError) as exc:
                self.outbox.mark_rejected(path, f"Corrupt outbox item: {exc}")
                rejected += 1
                results.append({"path": str(path), "outcome": "rejected", "error": str(exc)})
                continue

            if respect_backoff and float(item.get("next_retry_at", 0.0)) > now:
                skipped += 1
                continue

            key = str(item.get("idempotency_key") or path.stem)
            endpoint = str(item.get("endpoint") or "/evidence")
            payload = item.get("payload")
            if not isinstance(payload, dict):
                self.outbox.mark_rejected(path, "Invalid outbox payload (expected object).")
                rejected += 1
                results.append({"idempotency_key": key, "outcome": "rejected", "status": 0})
                continue

            status, resp_body = self._post_json(endpoint, payload)
            if 200 <= status < 300:
                self.outbox.mark_sent(path, key)
                sent += 1
                results.append(
                    {
                        "idempotency_key": key,
                        "outcome": "sent",
                        "status": status,
                        "response": resp_body,
                    }
                )
            elif status in PERMANENT_REJECT_STATUSES:
                reason = f"HTTP {status}: {resp_body}"
                self.outbox.remember_rejected_key(key)
                self.outbox.mark_rejected(path, reason)
                rejected += 1
                results.append(
                    {
                        "idempotency_key": key,
                        "outcome": "rejected",
                        "status": status,
                        "reason": reason,
                    }
                )
            else:
                attempts = int(item.get("attempts", 0)) + 1
                delay = backoff_sec(attempts)
                item["attempts"] = attempts
                item["next_retry_at"] = time.time() + delay
                item["last_error"] = f"HTTP {status}: {resp_body}" if status else str(resp_body)
                self.outbox.update_item(path, item)
                failed += 1
                next_backoff_sec = max(next_backoff_sec, delay)
                results.append(
                    {
                        "idempotency_key": key,
                        "outcome": "retry",
                        "status": status,
                        "attempts": attempts,
                        "backoff_sec": delay,
                        "error": item["last_error"],
                    }
                )

        return {
            "sent": sent,
            "rejected": rejected,
            "failed": failed,
            "skipped": skipped,
            "pending": len(self.outbox.list_pending()),
            "next_backoff_sec": next_backoff_sec,
            "results": results,
        }

    def submit_evidence(
        self,
        bundle: dict[str, Any],
        *,
        endpoint: str = "/evidence",
    ) -> dict[str, Any]:
        """Atomically persist bundle to outbox, then immediately attempt delivery."""
        key = str(bundle.get("idempotency_key") or "")
        if not key:
            raise ValueError("Evidence bundle must contain a non-empty 'idempotency_key'.")
        outbox_path = self.outbox.enqueue(key, endpoint, bundle)
        flush_result = self.flush_outbox(respect_backoff=False)
        return {
            "idempotency_key": key,
            "outbox_path": str(outbox_path),
            **flush_result,
        }

    def send_heartbeat(
        self,
        task_id: str,
        fork_id: str,
        peer_id: str,
        phase: str = "exec",
        *,
        extra: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        """Send POST /heartbeat to teamd; never propagates network errors."""
        payload: dict[str, Any] = {
            "task_id": task_id,
            "fork_id": fork_id,
            "peer_id": peer_id,
            "phase": phase,
            "reported_at": _now_ms(),
        }
        if extra:
            payload.update(extra)
        status, resp_body = self._post_json("/heartbeat", payload)
        return {
            "ok": 200 <= status < 300,
            "status": status,
            "response": resp_body,
        }


def scan_verify_dir(
    verify_dir: str | Path,
    task_map: dict[str, str | dict[str, Any]],
    outbox: FileOutbox,
    *,
    dgate_db_path: str | Path | None = None,
    reporter_peer_id: str = "",
    endpoint: str = "/evidence",
    errors: list[str] | None = None,
) -> list[dict[str, Any]]:
    """Scan ``*-verdict.json`` files and enqueue new verdicts mapped in ``task_map``.

    One unreadable verdict must not hold back the others: its error is appended to
    ``errors`` and the scan moves on. A full outbox ends the scan early so the caller
    can flush; the remaining verdicts are picked up by the next scan.
    """
    vdir = Path(verify_dir).expanduser()
    if not vdir.is_dir():
        return []

    enqueued: list[dict[str, Any]] = []
    for verdict_file in sorted(vdir.glob("*-verdict.json")):
        if not verdict_file.is_file():
            continue
        try:
            verdict, _ = read_verdict_file(verdict_file)
        except (OSError, ValueError, json.JSONDecodeError):
            continue

        fork_id = str(verdict.get("fork_id") or "")
        if not fork_id:
            suffix = "-verdict.json"
            if verdict_file.name.endswith(suffix):
                fork_id = verdict_file.name[: -len(suffix)]
        if not fork_id or fork_id not in task_map:
            continue

        mapping = task_map[fork_id]
        if isinstance(mapping, str):
            task_id = mapping
            branch = ""
            head = ""
            assignee_model = ""
            evidence_files = None
            peer_id = reporter_peer_id
        elif isinstance(mapping, dict):
            task_id = str(mapping.get("task_id") or "")
            branch = str(mapping.get("branch") or "")
            head = str(mapping.get("head") or "")
            assignee_model = str(mapping.get("assignee_model") or "")
            evidence_files = mapping.get("evidence_files")
            peer_id = str(mapping.get("reporter_peer_id") or reporter_peer_id)
        else:
            continue

        if not task_id:
            continue

        try:
            bundle = build_evidence_bundle(
                task_id=task_id,
                fork_id=fork_id,
                verdict_path=verdict_file,
                dgate_db_path=dgate_db_path,
                branch=branch,
                head=head,
                assignee_model=assignee_model,
                reporter_peer_id=peer_id,
                evidence_files=evidence_files,
            )
            key = bundle["idempotency_key"]
            if outbox.is_sent(key) or outbox.is_pending(key) or outbox.is_rejected(key):
                continue
            path = outbox.enqueue(key, endpoint, bundle)
        except OutboxFullError as exc:
            if errors is not None:
                errors.append(str(exc))
            break
        except (OSError, ValueError, TypeError, sqlite3.Error) as exc:
            if errors is not None:
                errors.append(f"{verdict_file.name}: {type(exc).__name__}: {exc}")
            continue
        enqueued.append(
            {
                "task_id": task_id,
                "fork_id": fork_id,
                "idempotency_key": key,
                "outbox_path": str(path),
            }
        )
    return enqueued


class ReporterDaemon:
    """Polling daemon that scans verify_dir and flushes outbox with backoff."""

    def __init__(
        self,
        client: ReporterClient,
        *,
        verify_dir: str | Path | None = None,
        task_map: dict[str, str | dict[str, Any]] | None = None,
        dgate_db_path: str | Path | None = None,
        reporter_peer_id: str = "",
        poll_interval_sec: float = 5.0,
    ) -> None:
        self.client = client
        self.verify_dir = Path(verify_dir).expanduser() if verify_dir is not None else None
        self.task_map = task_map if task_map is not None else {}
        self.dgate_db_path = dgate_db_path
        self.reporter_peer_id = reporter_peer_id
        self.poll_interval_sec = max(0.1, float(poll_interval_sec))
        self._reported_errors: set[str] = set()

    def _report_errors(self, errors: list[str]) -> None:
        """Log each ongoing problem once instead of on every poll."""
        for message in errors:
            if message not in self._reported_errors:
                print(f"[reporter] {message}", file=sys.stderr, flush=True)
        self._reported_errors = set(errors)

    def run_once(self, *, respect_backoff: bool = False) -> dict[str, Any]:
        enqueued: list[dict[str, Any]] = []
        scan_errors: list[str] = []
        if self.verify_dir is not None and self.task_map:
            enqueued = scan_verify_dir(
                self.verify_dir,
                self.task_map,
                self.client.outbox,
                dgate_db_path=self.dgate_db_path,
                reporter_peer_id=self.reporter_peer_id,
                errors=scan_errors,
            )
        self._report_errors(scan_errors)
        flush_result = self.client.flush_outbox(respect_backoff=respect_backoff)
        return {"enqueued": enqueued, "flush": flush_result}

    def run_forever(self, stop_event: threading.Event | None = None) -> None:
        event = stop_event or threading.Event()
        while not event.is_set():
            try:
                self.run_once(respect_backoff=True)
            except Exception as exc:  # noqa: BLE001 - the daemon must outlive one bad tick
                self._report_errors([f"tick failed: {type(exc).__name__}: {exc}"])
            event.wait(self.poll_interval_sec)


def _build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="python3 -m reporter.reporter",
        description="peers-team device-local dgate reporter with atomic outbox.",
    )
    parser.add_argument("--teamd-url", required=True, help="Base URL of teamd (e.g. http://127.0.0.1:8765)")
    parser.add_argument("--token", required=True, help="Device Bearer token for teamd")
    parser.add_argument(
        "--outbox",
        default=str(DEFAULT_OUTBOX_DIR),
        help=f"Outbox directory (default: {DEFAULT_OUTBOX_DIR})",
    )
    parser.add_argument("--max-files", type=int, default=DEFAULT_MAX_FILES, help="Max pending outbox files")
    parser.add_argument("--timeout", type=float, default=10.0, help="HTTP timeout seconds")
    parser.add_argument("--verify-dir", default=None, help="Optional .herdr/verify directory to scan")
    parser.add_argument("--task-map", default=None, help="Optional JSON file mapping fork_id -> task_id")
    parser.add_argument("--dgate-db", default=None, help="Optional dgate SQLite path (opened read-only)")
    parser.add_argument("--peer-id", default="", help="Reporter peer_id")
    parser.add_argument("--interval", type=float, default=5.0, help="Daemon poll interval seconds")
    parser.add_argument(
        "--flush-once",
        action="store_true",
        help="Scan (if configured) and flush outbox once, then exit",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = _build_arg_parser()
    args = parser.parse_args(argv)

    task_map: dict[str, str | dict[str, Any]] = {}
    if args.task_map:
        raw = Path(args.task_map).expanduser().read_text(encoding="utf-8")
        loaded = json.loads(raw)
        if not isinstance(loaded, dict):
            raise ValueError("--task-map JSON must be an object.")
        task_map = loaded

    outbox = FileOutbox(args.outbox, max_files=args.max_files)
    client = ReporterClient(
        teamd_url=args.teamd_url,
        device_token=args.token,
        outbox=outbox,
        timeout=args.timeout,
    )
    daemon = ReporterDaemon(
        client,
        verify_dir=args.verify_dir,
        task_map=task_map,
        dgate_db_path=args.dgate_db,
        reporter_peer_id=args.peer_id,
        poll_interval_sec=args.interval,
    )

    if args.flush_once:
        result = daemon.run_once(respect_backoff=False)
        print(json.dumps(result, ensure_ascii=False))
        return 0

    stop_event = threading.Event()
    try:
        daemon.run_forever(stop_event)
    except KeyboardInterrupt:
        stop_event.set()
    return 0


if __name__ == "__main__":
    sys.exit(main())
