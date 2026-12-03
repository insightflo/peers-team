"""peers-bridge broker HTTP client, message formatters, and DB sync helpers."""

from __future__ import annotations

import json
import logging
import re
import sqlite3
import urllib.error
import urllib.parse
import urllib.request
from typing import Any

from .db import now_ms, transaction

logger = logging.getLogger(__name__)

LEASE_DURATION_MS = 10 * 60 * 1000  # 10 minutes
_AREA_MENTION_RE = re.compile(
    r"(?:^|(?<=[\s(\[{,;]))@(?:([A-Za-z0-9_-]+):)?([A-Za-z0-9_-]+)(?![A-Za-z0-9_:-])"
)


class BrokerError(RuntimeError):
    """Raised when a peers-bridge broker request fails or returns invalid data."""

    def __init__(self, message: str, status_code: int | None = None) -> None:
        super().__init__(message)
        self.status_code = status_code


def _parse_scope_globs(raw: Any) -> list[str]:
    if isinstance(raw, list):
        return [str(x) for x in raw]
    if isinstance(raw, str) and raw.strip():
        try:
            parsed = json.loads(raw)
            if isinstance(parsed, list):
                return [str(x) for x in parsed]
        except json.JSONDecodeError:
            return [raw.strip()]
    return []


def format_task_dispatch_message(
    task: dict[str, Any],
    area: dict[str, Any],
    area_adrs: list[dict[str, Any]],
) -> str:
    """Format a structured task assignment message for peers-bridge."""
    task_id = str(task["task_id"])
    title = str(task.get("title") or "")
    area_name = str(area.get("name") or area.get("area_id") or "")
    branch = str(task.get("branch") or area.get("branch") or "")
    scope_globs = _parse_scope_globs(area.get("scope_globs"))
    scope_text = ", ".join(scope_globs) if scope_globs else "(none)"
    fork_id = str(task.get("fork_id") or "<생성한 fork_id>")

    lines = [
        f"[task:{task_id}]",
        f"제목: {title}",
        f"영역: {area_name}",
        f"브랜치: {branch}",
        f"scope_globs: {scope_text}",
        "",
        "PR 본문 필수 메타 계약:",
        f"task_id: {task_id}",
        f"fork_id: {fork_id}",
        f"area: {area_name}",
    ]

    confirmed_adrs = [
        adr
        for adr in (area_adrs or [])
        if adr.get("status") == "resolved"
        and adr.get("kind") in ("agreement", "decision")
    ]
    if confirmed_adrs:
        lines.append("")
        lines.append("확정 합의(ADR):")
        for adr in confirmed_adrs:
            tid = adr.get("thread_id", "")
            adr_title = adr.get("title", "")
            resolution = adr.get("resolution") or ""
            summary = f"- [{tid}] {adr_title}"
            if resolution:
                summary += f" -> {resolution}"
            lines.append(summary)

    return "\n".join(lines)


def format_thread_mention_message(
    thread: dict[str, Any],
    comment: dict[str, Any],
    target_area_name: str,
) -> str:
    """Format a structured thread mention notification for peers-bridge."""
    thread_id = str(thread["thread_id"])
    title = str(thread.get("title") or "")
    author = str(comment.get("author") or "unknown")
    body = str(comment.get("body") or "")

    return "\n".join(
        [
            f"[thread:{thread_id}]",
            f"영역: {target_area_name}",
            f"제목: {title}",
            f"작성자: {author}",
            f"내용: {body}",
        ]
    )


def extract_area_mentions(
    body: str,
    explicit_mentions: list[str] | None = None,
) -> list[str]:
    """Extract deduplicated area names from @area:<name>/@<name> and explicit mentions."""
    seen: set[str] = set()
    result: list[str] = []

    def _add(name: str) -> None:
        cleaned = name.strip()
        if cleaned and cleaned not in seen:
            seen.add(cleaned)
            result.append(cleaned)

    for item in explicit_mentions or []:
        if not isinstance(item, str):
            continue
        raw = item.strip()
        if not raw:
            continue
        if raw.startswith("@"):
            raw = raw[1:]
        if raw.startswith("area:"):
            _add(raw[len("area:") :])
        elif ":" not in raw:
            _add(raw)

    if body:
        for match in _AREA_MENTION_RE.finditer(body):
            prefix, name = match.group(1), match.group(2)
            if prefix is None or prefix == "area":
                _add(name)

    return result


class BrokerClient:
    """HTTP client for peers-bridge REST API + teamd SQLite synchronization."""

    def __init__(
        self,
        base_url: str,
        hub_token: str = "",
        timeout: float = 10.0,
    ) -> None:
        self.base_url = base_url.rstrip("/")
        self.hub_token = hub_token
        self.timeout = timeout

    def _request(
        self,
        method: str,
        path: str,
        body: dict[str, Any] | None = None,
    ) -> Any:
        url = f"{self.base_url}{path}"
        headers: dict[str, str] = {"Accept": "application/json"}
        if self.hub_token:
            headers["Authorization"] = f"Bearer {self.hub_token}"

        data: bytes | None = None
        if body is not None:
            data = json.dumps(body, ensure_ascii=False).encode("utf-8")
            headers["Content-Type"] = "application/json"

        req = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                raw = resp.read().decode("utf-8")
                if not raw:
                    return {}
                return json.loads(raw)
        except urllib.error.HTTPError as exc:
            detail = ""
            try:
                detail = exc.read().decode("utf-8", errors="replace")
            except Exception:
                pass
            finally:
                exc.close()
            raise BrokerError(
                f"Broker HTTP {exc.code} on {method} {path}: {detail or exc.reason}",
                status_code=exc.code,
            ) from exc
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            raise BrokerError(
                f"Broker connection failed on {method} {path}: {exc}"
            ) from exc
        except json.JSONDecodeError as exc:
            raise BrokerError(
                f"Broker returned invalid JSON on {method} {path}: {exc}"
            ) from exc

    def get_peers(self) -> list[dict[str, Any]]:
        payload = self._request("GET", "/api/peers")
        if isinstance(payload, list):
            return payload
        if isinstance(payload, dict) and isinstance(payload.get("peers"), list):
            return payload["peers"]
        raise BrokerError("Unexpected /api/peers response shape")

    def get_messages(self, limit: int = 200) -> list[dict[str, Any]]:
        query = urllib.parse.urlencode({"limit": limit})
        payload = self._request("GET", f"/api/messages?{query}")
        if isinstance(payload, list):
            return payload
        if isinstance(payload, dict) and isinstance(payload.get("messages"), list):
            return payload["messages"]
        raise BrokerError("Unexpected /api/messages response shape")

    def send_message(self, to_id: str, text: str) -> dict[str, Any]:
        payload = self._request(
            "POST",
            "/api/messages",
            body={"to_id": to_id, "text": text},
        )
        if not isinstance(payload, dict) or payload.get("id") is None:
            raise BrokerError(f"Unexpected /api/messages POST response: {payload}")
        return payload

    def sync_peers_to_db(
        self,
        conn: sqlite3.Connection,
        now: int | None = None,
    ) -> dict[str, Any]:
        """Synchronize broker peers (hosts and openbot children) into devices/members."""
        peers = self.get_peers()
        ts = now if now is not None else now_ms()
        hosts_synced = 0
        members_synced = 0

        with transaction(conn):
            # Pass 1: sync openbot-host devices (and any implicit hosts referenced by openbot peers)
            for peer in peers:
                kind = peer.get("kind") or ""
                if kind == "openbot-host":
                    host_id = str(peer.get("host_id") or peer["id"])
                    display_name = str(peer.get("alias") or host_id)
                    is_online = peer.get("status") == "online"
                    self._upsert_device(
                        conn,
                        host_id=host_id,
                        display_name=display_name,
                        is_online=is_online,
                        ts=ts,
                    )
                    hosts_synced += 1

            # Pass 2: sync openbot child agents into members
            for peer in peers:
                kind = peer.get("kind") or ""
                if kind != "openbot":
                    continue
                peer_id = str(peer["id"])
                host_id = str(peer.get("host_id") or peer_id)
                agent_id = str(peer.get("agent_id") or peer_id)
                display_name = str(peer.get("alias") or agent_id)
                role = str(peer.get("role") or "coder")
                is_online = peer.get("status", "online") == "online"
                active = 1 if is_online else 0

                # Ensure parent device exists without clobbering token_hash
                existing_dev = conn.execute(
                    "SELECT 1 FROM devices WHERE host_id = ?", (host_id,)
                ).fetchone()
                if existing_dev is None:
                    self._upsert_device(
                        conn,
                        host_id=host_id,
                        display_name=host_id,
                        is_online=is_online,
                        ts=ts,
                    )
                    hosts_synced += 1

                conn.execute(
                    """
                    INSERT INTO members (
                        peer_id, host_id, agent_id, display_name, role,
                        skills, capacity, active, created_at
                    ) VALUES (?, ?, ?, ?, ?, '[]', 1, ?, ?)
                    ON CONFLICT(peer_id) DO UPDATE SET
                        host_id = excluded.host_id,
                        agent_id = excluded.agent_id,
                        display_name = excluded.display_name,
                        role = excluded.role,
                        active = excluded.active
                    """,
                    (peer_id, host_id, agent_id, display_name, role, active, ts),
                )
                members_synced += 1

        return {
            "hosts_synced": hosts_synced,
            "members_synced": members_synced,
            "total_peers": len(peers),
        }

    @staticmethod
    def _upsert_device(
        conn: sqlite3.Connection,
        host_id: str,
        display_name: str,
        is_online: bool,
        ts: int,
    ) -> None:
        existing = conn.execute(
            "SELECT host_id, last_seen_at FROM devices WHERE host_id = ?",
            (host_id,),
        ).fetchone()
        new_status = "active" if is_online else "offline"
        if existing is None:
            conn.execute(
                """
                INSERT INTO devices (
                    host_id, display_name, tailscale_ip, token_hash,
                    status, last_seen_at, created_at
                ) VALUES (?, ?, NULL, '', ?, ?, ?)
                """,
                (host_id, display_name, new_status, ts if is_online else None, ts),
            )
            return

        # Never overwrite token_hash; preserve last_seen_at when host is offline.
        if is_online:
            conn.execute(
                """
                UPDATE devices
                SET display_name = ?, status = ?, last_seen_at = ?
                WHERE host_id = ?
                """,
                (display_name, new_status, ts, host_id),
            )
        else:
            conn.execute(
                """
                UPDATE devices
                SET display_name = ?, status = ?
                WHERE host_id = ?
                """,
                (display_name, new_status, host_id),
            )

    def dispatch_task_to_broker(
        self,
        conn: sqlite3.Connection,
        task_id: str,
        now: int | None = None,
    ) -> dict[str, Any]:
        """Dispatch a queued task to its assignee via peers-bridge."""
        task_row = conn.execute(
            "SELECT * FROM tasks WHERE task_id = ?", (task_id,)
        ).fetchone()
        if task_row is None:
            raise LookupError(f"Task not found: {task_id}")
        task = dict(task_row)

        assignee_id = task.get("assignee_id")
        if not assignee_id:
            raise ValueError(f"Task {task_id} has no assignee_id")

        area_row = conn.execute(
            "SELECT * FROM areas WHERE area_id = ?", (task["area_id"],)
        ).fetchone()
        if area_row is None:
            raise LookupError(f"Area not found: {task['area_id']}")
        area = dict(area_row)

        adr_rows = conn.execute(
            """
            SELECT * FROM threads
            WHERE area_id = ?
              AND status = 'resolved'
              AND kind IN ('agreement', 'decision')
            ORDER BY decided_at DESC, updated_at DESC
            """,
            (area["area_id"],),
        ).fetchall()
        area_adrs = [dict(r) for r in adr_rows]

        text = format_task_dispatch_message(task, area, area_adrs)
        resp = self.send_message(str(assignee_id), text)
        broker_msg_id = resp.get("id")
        if broker_msg_id is None:
            raise BrokerError(f"Broker did not return message id for task {task_id}")

        ts = now if now is not None else now_ms()
        lease_until = ts + LEASE_DURATION_MS
        old_status = task["status"]

        with transaction(conn):
            conn.execute(
                """
                UPDATE tasks
                SET status = 'dispatched',
                    broker_msg_id = ?,
                    lease_until = ?,
                    updated_at = ?
                WHERE task_id = ?
                """,
                (broker_msg_id, lease_until, ts, task_id),
            )
            conn.execute(
                """
                INSERT INTO task_audit (task_id, at, actor, event, detail)
                VALUES (?, ?, 'teamd', 'dispatch', ?)
                """,
                (
                    task_id,
                    ts,
                    json.dumps(
                        {
                            "from": old_status,
                            "to": "dispatched",
                            "assignee_id": assignee_id,
                            "broker_msg_id": broker_msg_id,
                            "lease_until": lease_until,
                        },
                        ensure_ascii=False,
                    ),
                ),
            )

        return {
            "ok": True,
            "task_id": task_id,
            "broker_msg_id": broker_msg_id,
            "to_id": assignee_id,
            "status": "dispatched",
            "lease_until": lease_until,
        }

    def poll_delivery_acks(
        self,
        conn: sqlite3.Connection,
        now: int | None = None,
    ) -> list[str]:
        """Promote dispatched tasks to accepted when broker reports delivered == 1."""
        dispatched_rows = conn.execute(
            """
            SELECT task_id, broker_msg_id
            FROM tasks
            WHERE status = 'dispatched'
              AND broker_msg_id IS NOT NULL
            """
        ).fetchall()
        if not dispatched_rows:
            return []

        messages = self.get_messages(limit=500)
        by_id: dict[Any, dict[str, Any]] = {
            msg["id"]: msg for msg in messages if isinstance(msg, dict) and "id" in msg
        }

        ts = now if now is not None else now_ms()
        lease_until = ts + LEASE_DURATION_MS
        acked: list[str] = []

        for row in dispatched_rows:
            task_id = row["task_id"]
            msg_id = row["broker_msg_id"]
            msg = by_id.get(msg_id)
            if msg is None or msg.get("delivered") != 1:
                continue

            with transaction(conn):
                cur = conn.execute(
                    """
                    UPDATE tasks
                    SET status = 'accepted',
                        lease_until = ?,
                        updated_at = ?
                    WHERE task_id = ? AND status = 'dispatched'
                    """,
                    (lease_until, ts, task_id),
                )
                if cur.rowcount > 0:
                    conn.execute(
                        """
                        INSERT INTO task_audit (task_id, at, actor, event, detail)
                        VALUES (?, ?, 'teamd', 'delivery_ack', ?)
                        """,
                        (
                            task_id,
                            ts,
                            json.dumps(
                                {
                                    "from": "dispatched",
                                    "to": "accepted",
                                    "broker_msg_id": msg_id,
                                    "delivered": 1,
                                    "lease_until": lease_until,
                                },
                                ensure_ascii=False,
                            ),
                        ),
                    )
                    acked.append(task_id)

        return acked

    def notify_thread_mentions(
        self,
        conn: sqlite3.Connection,
        thread_id: str,
        comment: dict[str, Any],
    ) -> list[dict[str, Any]]:
        """Notify representative area agents mentioned in a thread comment."""
        thread_row = conn.execute(
            "SELECT * FROM threads WHERE thread_id = ?", (thread_id,)
        ).fetchone()
        if thread_row is None:
            raise LookupError(f"Thread not found: {thread_id}")
        thread = dict(thread_row)

        mentioned_areas = extract_area_mentions(
            str(comment.get("body") or ""),
            comment.get("mentions"),
        )
        if not mentioned_areas:
            return []

        results: list[dict[str, Any]] = []
        for area_name in mentioned_areas:
            area_row = conn.execute(
                """
                SELECT * FROM areas
                WHERE project_id = ? AND (name = ? OR area_id = ?)
                LIMIT 1
                """,
                (thread["project_id"], area_name, area_name),
            ).fetchone()
            if area_row is None:
                logger.warning(
                    "Mentioned area '%s' not found in project '%s'",
                    area_name,
                    thread["project_id"],
                )
                continue
            area = dict(area_row)

            target_peer_id = self._find_area_representative(conn, area)
            if target_peer_id is None:
                logger.warning(
                    "No active representative agent found for area '%s'",
                    area["name"],
                )
                continue

            text = format_thread_mention_message(thread, comment, area["name"])
            try:
                resp = self.send_message(target_peer_id, text)
                results.append(
                    {
                        "area": area["name"],
                        "to_id": target_peer_id,
                        "ok": True,
                        "id": resp.get("id"),
                    }
                )
            except Exception as exc:
                logger.warning(
                    "Failed to notify peer '%s' for thread '%s': %s",
                    target_peer_id,
                    thread_id,
                    exc,
                )
                results.append(
                    {
                        "area": area["name"],
                        "to_id": target_peer_id,
                        "ok": False,
                        "error": str(exc),
                    }
                )

        return results

    @staticmethod
    def _find_area_representative(
        conn: sqlite3.Connection,
        area: dict[str, Any],
    ) -> str | None:
        owner_host_id = area.get("owner_host_id")
        if owner_host_id:
            row = conn.execute(
                """
                SELECT peer_id FROM members
                WHERE host_id = ? AND active = 1
                ORDER BY CASE WHEN role = 'coder' THEN 0 ELSE 1 END, created_at ASC
                LIMIT 1
                """,
                (owner_host_id,),
            ).fetchone()
            if row is not None:
                return str(row["peer_id"])

        row = conn.execute(
            """
            SELECT m.peer_id
            FROM tasks t
            JOIN members m ON m.peer_id = t.assignee_id
            WHERE t.area_id = ? AND m.active = 1
            ORDER BY t.updated_at DESC
            LIMIT 1
            """,
            (area["area_id"],),
        ).fetchone()
        return str(row["peer_id"]) if row is not None else None
