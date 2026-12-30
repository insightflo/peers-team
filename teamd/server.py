"""Stdlib ThreadingHTTPServer + SSE EventBus for teamd."""

from __future__ import annotations

import argparse
import json
import logging
import os
import queue
import secrets
import sqlite3
import threading
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Mapping
from urllib.parse import parse_qs, unquote, urlparse

from . import (
    __version__,
    broker_client as broker_mod,
    completion,
    db,
    evidence,
    github_sync,
    inflight,
    state_machine,
)
from .seed import seed_demo_data

logger = logging.getLogger(__name__)


class EventBus:
    """Thread-safe pub/sub broker for Server-Sent Events."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._subscribers: set[queue.Queue[str | None]] = set()
        self._closed = False

    def subscribe(self) -> queue.Queue[str | None]:
        q: queue.Queue[str | None] = queue.Queue(maxsize=128)
        with self._lock:
            if self._closed:
                q.put_nowait(None)
            else:
                self._subscribers.add(q)
        return q

    def unsubscribe(self, q: queue.Queue[str | None]) -> None:
        with self._lock:
            self._subscribers.discard(q)

    def publish(self, reason: str, extra: dict[str, Any] | None = None) -> None:
        payload: dict[str, Any] = {"ts": db.now_ms(), "reason": reason}
        if extra:
            payload.update(extra)
        frame = f"event: update\ndata: {json.dumps(payload, ensure_ascii=False)}\n\n"
        with self._lock:
            dead: list[queue.Queue[str | None]] = []
            for q in self._subscribers:
                try:
                    q.put_nowait(frame)
                except queue.Full:
                    dead.append(q)
            for q in dead:
                self._subscribers.discard(q)

    def close(self) -> None:
        with self._lock:
            self._closed = True
            for q in self._subscribers:
                try:
                    q.put_nowait(None)
                except queue.Full:
                    pass
            self._subscribers.clear()


def _without_default_port(authority: str) -> str:
    return authority.removesuffix(":80").removesuffix(":443").lower()


def is_cross_site_request(method: str, headers: Mapping[str, str]) -> bool:
    """Return True when a browser sent this request on behalf of another website.

    This server has no sign-in and trusts whoever can reach it, and any page the user
    visits can reach ``localhost`` through their browser. Browsers set
    ``Sec-Fetch-Site`` and ``Origin`` themselves and page scripts cannot change them;
    clients that are not browsers send neither and are unaffected. Following a link to
    the console is a GET without ``Origin`` and stays allowed.
    """
    fetch_site = (headers.get("Sec-Fetch-Site") or "").strip().lower()
    if fetch_site in ("same-origin", "none"):
        return False
    if fetch_site and method not in ("GET", "HEAD"):
        return True
    origin = (headers.get("Origin") or "").strip()
    if not origin:
        return False
    _, sep, authority = origin.partition("://")
    host = (headers.get("Host") or "").strip()
    # ``Origin: null`` (sandboxed iframe, local file) names no site we could trust.
    if not sep or not host:
        return True
    return _without_default_port(authority) != _without_default_port(host)


def is_person_at_console(headers: Mapping[str, str]) -> bool:
    """Return True when the console page sent this request, not an agent or a script.

    This server has no sign-in, so nothing proves who is asking. This keeps agents from
    finishing work by mistake; it does not stop someone who forges browser headers.
    """
    fetch_site = headers.get("Sec-Fetch-Site")
    if fetch_site is not None:
        return fetch_site.strip().lower() == "same-origin"
    # Browsers leave it out on plain http; is_cross_site_request checked Origin already.
    return bool((headers.get("Origin") or "").strip())


class TeamdRequestHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def parse_request(self) -> bool:
        if not super().parse_request():
            return False
        if self.command == "OPTIONS" or not is_cross_site_request(self.command, self.headers):
            return True
        # Read a small body first: closing on unread data can discard the answer.
        length = self.headers.get("Content-Length") or "0"
        if length.isdigit():
            self.rfile.read(min(int(length), 65_536))
        self.close_connection = True
        self._send_json(
            HTTPStatus.FORBIDDEN,
            {
                "code": "cross_site_request_blocked",
                "error": "Requests from another website are not allowed. "
                "Open the console at the teamd address itself.",
            },
        )
        return False

    def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
        if getattr(self.server, "quiet", False):
            return
        super().log_message(format, *args)

    @property
    def teamd(self) -> "TeamdServer":
        return self.server  # type: ignore[return-value]

    def _send_agent_cannot_finish(self, refusal: str) -> None:
        self._send_json(
            HTTPStatus.FORBIDDEN, {"code": "agent_cannot_finish", "error": refusal}
        )

    def _send_cors_headers(self) -> None:
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, PATCH, DELETE, OPTIONS")
        self.send_header(
            "Access-Control-Allow-Headers",
            "Content-Type, Authorization, Idempotency-Key, X-Idempotency-Key",
        )
        self.send_header("Access-Control-Expose-Headers", "X-Idempotent-Replay")

    def _send_json(
        self,
        status: int,
        data: Any,
        extra_headers: dict[str, str] | None = None,
    ) -> None:
        body = json.dumps(data, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self._send_cors_headers()
        self.send_header("Content-Type", "application/json; charset=utf-8")
        if extra_headers:
            for k, v in extra_headers.items():
                self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def _extract_idempotency_key(self, body: dict[str, Any]) -> str | None:
        hdr = self.headers.get("Idempotency-Key") or self.headers.get("X-Idempotency-Key")
        if hdr is not None and hdr.strip():
            return hdr.strip()
        raw_body_key = body.get("idempotency_key")
        if raw_body_key is None:
            return None
        if not isinstance(raw_body_key, str):
            raise ValueError("idempotency_key must be a string.")
        stripped = raw_body_key.strip()
        return stripped or None

    def _run_idempotent_post(
        self,
        scope: str,
        body: dict[str, Any],
        create_fn: Any,
        publish_fn: Any,
        status_code: int = HTTPStatus.CREATED,
    ) -> None:
        idem_key = self._extract_idempotency_key(body)
        if idem_key is None:
            with self.teamd.db_lock:
                payload = create_fn()
            publish_fn(payload)
            self._send_json(status_code, payload)
            return

        req_hash = db.hash_idempotency_payload(body)
        replayed = False
        replay_status = int(status_code)
        replay_payload: Any = None
        with self.teamd.db_lock:
            existing = db.get_idempotency_record(self.teamd.conn, scope, idem_key)
            if existing is not None:
                if existing["request_hash"] != req_hash:
                    raise db.ConflictError(
                        f"Idempotency-Key '{idem_key}' was already used with a different request payload."
                    )
                replayed = True
                replay_status = int(existing["status_code"])
                replay_payload = json.loads(existing["response_json"])
            else:
                payload = create_fn()
                db.store_idempotency_record(
                    self.teamd.conn,
                    scope,
                    idem_key,
                    req_hash,
                    int(status_code),
                    payload,
                )

        if replayed:
            self._send_json(
                replay_status,
                replay_payload,
                extra_headers={"X-Idempotent-Replay": "true"},
            )
            return
        publish_fn(payload)
        self._send_json(status_code, payload)

    def _send_html(self, status: int, html_bytes: bytes) -> None:
        self.send_response(status)
        self._send_cors_headers()
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(html_bytes)))
        self.end_headers()
        self.wfile.write(html_bytes)

    def _read_json_body(self) -> dict[str, Any]:
        raw_len = self.headers.get("Content-Length")
        if not raw_len:
            return {}
        try:
            length = int(raw_len)
        except ValueError as exc:
            raise ValueError("Invalid Content-Length header.") from exc
        if length == 0:
            return {}
        raw = self.rfile.read(length)
        try:
            parsed = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise ValueError(f"Invalid JSON payload: {exc}") from exc
        if not isinstance(parsed, dict):
            raise ValueError("JSON body must be an object.")
        return parsed

    def _qparam(self, query: dict[str, list[str]], key: str) -> str | None:
        vals = query.get(key)
        if not vals:
            return None
        v = vals[0].strip()
        return v or None

    def _extract_bearer_token(self) -> str:
        auth = self.headers.get("Authorization") or ""
        parts = auth.strip().split(None, 1)
        if len(parts) == 2 and parts[0].lower() == "bearer":
            return parts[1].strip()
        return ""

    def do_OPTIONS(self) -> None:  # noqa: N802
        self.send_response(HTTPStatus.NO_CONTENT)
        self._send_cors_headers()
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self) -> None:  # noqa: N802
        parsed = urlparse(self.path)
        path = parsed.path
        query = parse_qs(parsed.query)

        try:
            if path in ("/", "/team.html"):
                self._handle_team_html()
                return

            if path == "/api/team/stream":
                self._handle_sse_stream()
                return

            if path == "/api/team/overview":
                with self.teamd.db_lock:
                    data = db.get_overview(
                        self.teamd.conn,
                        project_id=self._qparam(query, "project_id"),
                        milestone_id=self._qparam(query, "milestone_id"),
                    )
                self._send_json(HTTPStatus.OK, data)
                return

            if path == "/api/team/flow":
                days_raw = self._qparam(query, "days")
                tz_raw = self._qparam(query, "tz_offset_min")
                days = 14 if days_raw is None else int(days_raw)
                tz_offset_min = 540 if tz_raw is None else int(tz_raw)
                with self.teamd.db_lock:
                    data = db.get_team_flow(
                        self.teamd.conn,
                        project_id=self._qparam(query, "project_id"),
                        days=days,
                        tz_offset_min=tz_offset_min,
                    )
                self._send_json(HTTPStatus.OK, data)
                return

            if path == "/api/projects":
                include_archived = (
                    self._qparam(query, "include_archived") or ""
                ).lower() in ("1", "true", "yes")
                with self.teamd.db_lock:
                    data = db.list_projects(
                        self.teamd.conn, include_archived=include_archived
                    )
                self._send_json(HTTPStatus.OK, {"projects": data})
                return

            if path == "/api/milestones":
                with self.teamd.db_lock:
                    data = db.list_milestones(
                        self.teamd.conn,
                        project_id=self._qparam(query, "project_id"),
                    )
                self._send_json(HTTPStatus.OK, {"milestones": data})
                return

            if path == "/api/wbs":
                with self.teamd.db_lock:
                    data = db.get_wbs(
                        self.teamd.conn,
                        project_id=self._qparam(query, "project_id"),
                    )
                self._send_json(HTTPStatus.OK, data)
                return

            if path == "/api/inflight":
                with self.teamd.db_lock:
                    data = inflight.build_inflight_board(
                        self.teamd.conn,
                        project_id=self._qparam(query, "project_id"),
                    )
                self._send_json(HTTPStatus.OK, data)
                return

            if path == "/api/tasks":
                mine_flag = (self._qparam(query, "mine") or "").lower() in (
                    "1",
                    "true",
                    "yes",
                )
                assignee_kind = self._qparam(query, "assignee_kind")
                assignee_person_id = self._qparam(query, "assignee_person_id")
                if mine_flag:
                    assignee_kind = "human"
                    if not assignee_person_id:
                        assignee_person_id = db.OWNER_PERSON_ID
                with self.teamd.db_lock:
                    data = db.list_tasks(
                        self.teamd.conn,
                        project_id=self._qparam(query, "project_id"),
                        milestone_id=self._qparam(query, "milestone_id"),
                        status=self._qparam(query, "status"),
                        area_id=self._qparam(query, "area_id"),
                        assignee_kind=assignee_kind,
                        assignee_person_id=assignee_person_id,
                        assignee_id=self._qparam(query, "assignee_id"),
                    )
                self._send_json(HTTPStatus.OK, {"tasks": data})
                return

            # GET /api/projects/<project_id>
            parts = [unquote(p) for p in path.strip("/").split("/") if p]
            if len(parts) == 3 and parts[0] == "api" and parts[1] == "projects":
                project_id = parts[2]
                with self.teamd.db_lock:
                    proj = db.get_project(self.teamd.conn, project_id)
                if proj is None:
                    raise LookupError(f"Project not found: {project_id}")
                self._send_json(HTTPStatus.OK, {"project": proj})
                return

            # GET /api/tasks/<id>/audit
            if len(parts) == 4 and parts[0] == "api" and parts[1] == "tasks" and parts[3] == "audit":
                task_id = parts[2]
                with self.teamd.db_lock:
                    audit = db.list_task_audit(self.teamd.conn, task_id)
                self._send_json(HTTPStatus.OK, {"task_id": task_id, "audit": audit})
                return

            # GET /api/tasks/<id>/evidence
            if len(parts) == 4 and parts[0] == "api" and parts[1] == "tasks" and parts[3] == "evidence":
                task_id = parts[2]
                with self.teamd.db_lock:
                    items = evidence.list_task_evidence(self.teamd.conn, task_id)
                self._send_json(HTTPStatus.OK, {"task_id": task_id, "evidence": items})
                return

            if path == "/api/areas":
                with self.teamd.db_lock:
                    data = db.list_areas(
                        self.teamd.conn,
                        project_id=self._qparam(query, "project_id"),
                    )
                self._send_json(HTTPStatus.OK, {"areas": data})
                return

            if path == "/api/inbox":
                with self.teamd.db_lock:
                    data = db.list_inbox(
                        self.teamd.conn,
                        project_id=self._qparam(query, "project_id"),
                    )
                self._send_json(HTTPStatus.OK, {"items": data, "total": len(data)})
                return

            if path == "/api/threads":
                with self.teamd.db_lock:
                    data = db.list_threads(
                        self.teamd.conn,
                        project_id=self._qparam(query, "project_id"),
                        area_id=self._qparam(query, "area_id"),
                        kind=self._qparam(query, "kind"),
                        status=self._qparam(query, "status"),
                    )
                self._send_json(HTTPStatus.OK, {"threads": data})
                return

            # GET /api/threads/<id>
            if len(parts) == 3 and parts[0] == "api" and parts[1] == "threads":
                thread_id = parts[2]
                with self.teamd.db_lock:
                    detail = db.get_thread_detail(self.teamd.conn, thread_id)
                self._send_json(HTTPStatus.OK, detail)
                return

            if path == "/api/devices":
                with self.teamd.db_lock:
                    data = db.list_devices(self.teamd.conn)
                self._send_json(HTTPStatus.OK, {"devices": data})
                return

            self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Not found: {path}"})
        except LookupError as exc:
            self._send_json(HTTPStatus.NOT_FOUND, {"error": str(exc)})
        except (ValueError, sqlite3.IntegrityError) as exc:
            self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})
        except Exception as exc:  # pragma: no cover - defensive 500
            self._send_json(HTTPStatus.INTERNAL_SERVER_ERROR, {"error": str(exc)})

    def do_POST(self) -> None:  # noqa: N802
        parsed = urlparse(self.path)
        path = parsed.path
        parts = [unquote(p) for p in path.strip("/").split("/") if p]

        try:
            body = self._read_json_body()

            if path == "/evidence":
                token = self._extract_bearer_token()
                with self.teamd.db_lock:
                    result = evidence.ingest_evidence(
                        self.teamd.conn,
                        body,
                        bearer_token=token,
                        evidence_dir=self.teamd.evidence_dir,
                        require_cross_device=self.teamd.require_cross_device,
                    )
                is_accepted = (
                    bool(result.get("valid"))
                    or bool(result.get("idempotent"))
                    or bool(result.get("late"))
                )
                if is_accepted:
                    self.teamd.bus.publish(
                        "evidence_ingested",
                        {
                            "task_id": result.get("task_id"),
                            "evidence_id": result.get("evidence_id"),
                            "task_status": result.get("task_status"),
                        },
                    )
                    self._send_json(HTTPStatus.OK, result)
                else:
                    self.teamd.bus.publish(
                        "evidence_rejected",
                        {
                            "task_id": result.get("task_id"),
                            "evidence_id": result.get("evidence_id"),
                            "task_status": result.get("task_status"),
                            "reject_reason": result.get("reject_reason"),
                        },
                    )
                    self._send_json(HTTPStatus.UNPROCESSABLE_ENTITY, result)
                return

            if path == "/heartbeat":
                token = self._extract_bearer_token()
                with self.teamd.db_lock:
                    device = evidence.authenticate_device(self.teamd.conn, token)
                    if device is None:
                        self._send_json(
                            HTTPStatus.UNAUTHORIZED,
                            {"error": "Invalid or revoked device token."},
                        )
                        return
                    task_id = str(body.get("task_id") or "").strip()
                    if not task_id:
                        raise ValueError("task_id is required.")
                    updated = state_machine.record_heartbeat(
                        self.teamd.conn,
                        task_id=task_id,
                        host_id=str(device["host_id"]),
                        peer_id=str(body.get("peer_id") or device["host_id"]),
                        fork_id=body.get("fork_id"),
                        phase=body.get("phase"),
                        task_kind=str(body.get("task_kind") or "coding"),
                        target_head=body.get("target_head"),
                        is_human=False,
                    )
                self.teamd.bus.publish(
                    "heartbeat",
                    {
                        "task_id": task_id,
                        "host_id": device["host_id"],
                        "status": updated["status"],
                    },
                )
                self._send_json(HTTPStatus.OK, updated)
                return

            if path == "/api/projects":
                def _create_project() -> dict[str, Any]:
                    return {"project": db.create_project(self.teamd.conn, body)}

                def _publish_project(payload: dict[str, Any]) -> None:
                    self.teamd.bus.publish(
                        "project_created", {"project_id": payload["project"]["project_id"]}
                    )

                self._run_idempotent_post(
                    "POST /api/projects",
                    body,
                    _create_project,
                    _publish_project,
                )
                return

            if path == "/api/milestones":
                notify_agents = bool(body.get("notify_agents", False))

                def _create_milestone() -> dict[str, Any]:
                    created = db.create_milestone(self.teamd.conn, body)
                    if notify_agents:
                        broadcast_info = broker_mod.broadcast_milestone_to_broker(
                            self.teamd.conn,
                            created["milestone_id"],
                            client=self.teamd.broker_client,
                        )
                        created["last_broadcast_at"] = broadcast_info["last_broadcast_at"]
                        created["notified_count"] = broadcast_info["notified_count"]
                        created["broadcast"] = broadcast_info
                    return created

                def _publish_milestone(payload: dict[str, Any]) -> None:
                    self.teamd.bus.publish(
                        "milestone_created",
                        {
                            "milestone_id": payload["milestone_id"],
                            "notified_count": payload.get("notified_count", 0),
                        },
                    )

                self._run_idempotent_post(
                    "POST /api/milestones",
                    body,
                    _create_milestone,
                    _publish_milestone,
                )
                return

            # POST /api/milestones/<id>/broadcast
            if (
                len(parts) == 4
                and parts[0] == "api"
                and parts[1] == "milestones"
                and parts[3] == "broadcast"
            ):
                milestone_id = parts[2]
                with self.teamd.db_lock:
                    result = broker_mod.broadcast_milestone_to_broker(
                        self.teamd.conn,
                        milestone_id,
                        client=self.teamd.broker_client,
                    )
                self.teamd.bus.publish(
                    "milestone_broadcast",
                    {
                        "milestone_id": milestone_id,
                        "notified_count": result["notified_count"],
                        "mode": result["mode"],
                    },
                )
                self._send_json(HTTPStatus.OK, result)
                return

            if path == "/api/tasks":
                is_human = is_person_at_console(self.headers)
                if not is_human:
                    refusal = completion.agent_new_task_refusal(str(body.get("status") or ""))
                    if refusal is not None:
                        self._send_agent_cannot_finish(refusal)
                        return
                create_body = dict(body)
                create_body["is_human"] = is_human

                def _create_task() -> dict[str, Any]:
                    return db.create_task(self.teamd.conn, create_body)

                def _publish_task(payload: dict[str, Any]) -> None:
                    self.teamd.bus.publish("task_created", {"task_id": payload["task_id"]})

                self._run_idempotent_post(
                    "POST /api/tasks",
                    body,
                    _create_task,
                    _publish_task,
                )
                return

            # POST /api/tasks/<id>/assign
            if len(parts) == 4 and parts[0] == "api" and parts[1] == "tasks" and parts[3] == "assign":
                task_id = parts[2]
                raw_kind = body.get("assignee_kind")
                if raw_kind is not None and not isinstance(raw_kind, str):
                    raise ValueError("Invalid assignee_kind (expected 'agent' or 'human').")
                assignee_kind = (
                    raw_kind.strip().lower()
                    if isinstance(raw_kind, str) and raw_kind.strip()
                    else None
                )
                raw_person_id = body.get("assignee_person_id")
                if raw_person_id is not None and not isinstance(raw_person_id, str):
                    raise ValueError("assignee_person_id must be a string.")
                assignee_person_id = (
                    raw_person_id.strip()
                    if isinstance(raw_person_id, str) and raw_person_id.strip()
                    else None
                )
                raw_assignee_id = body.get("assignee_id")
                if raw_assignee_id is not None and not isinstance(raw_assignee_id, str):
                    raise ValueError("assignee_id must be a string.")
                assignee_id = raw_assignee_id.strip() if isinstance(raw_assignee_id, str) else ""
                actor = str(body.get("actor") or "human")

                if assignee_kind is not None and assignee_kind not in db.VALID_ASSIGNEE_KINDS:
                    raise ValueError(
                        f"Invalid assignee_kind: {assignee_kind} (expected 'agent' or 'human')."
                    )

                if assignee_kind == "human" or assignee_person_id is not None:
                    if assignee_kind == "agent":
                        raise ValueError(
                            "assignee_kind='agent'일 때 assignee_person_id를 함께 지정할 수 없습니다."
                        )
                    if assignee_id:
                        raise ValueError(
                            "에이전트 담당자(assignee_id)와 사람 담당자(assignee_person_id)를 동시에 지정할 수 없습니다."
                        )
                    if not assignee_person_id:
                        raise ValueError("assignee_person_id is required.")
                    with self.teamd.db_lock:
                        updated = db.assign_task_to_human(
                            self.teamd.conn,
                            task_id=task_id,
                            person_id=assignee_person_id,
                            actor=actor,
                            expected_version=body.get("expected_version"),
                        )
                    self.teamd.bus.publish(
                        "task_assigned",
                        {
                            "task_id": task_id,
                            "assignee_kind": updated.get("assignee_kind"),
                            "assignee_id": updated.get("assignee_id"),
                            "assignee_person_id": updated.get("assignee_person_id"),
                            "status": updated.get("status"),
                        },
                    )
                    self._send_json(HTTPStatus.OK, updated)
                    return

                if not assignee_id:
                    raise ValueError("assignee_id is required.")
                dispatch_broker = bool(body.get("dispatch_broker", False))
                with self.teamd.db_lock:
                    updated = state_machine.assign_task(
                        self.teamd.conn,
                        task_id=task_id,
                        assignee_id=assignee_id,
                        verifier_id=body.get("verifier_id"),
                        actor=actor,
                        broker_msg_id=body.get("broker_msg_id"),
                    )
                    if dispatch_broker and self.teamd.broker_client is not None:
                        dispatch_info = self.teamd.broker_client.dispatch_task_to_broker(
                            self.teamd.conn, task_id
                        )
                        refreshed = db.get_task(self.teamd.conn, task_id)
                        if refreshed is not None:
                            updated = refreshed
                        updated["dispatch"] = dispatch_info
                self.teamd.bus.publish(
                    "task_assigned",
                    {
                        "task_id": task_id,
                        "assignee_kind": updated.get("assignee_kind"),
                        "assignee_id": updated.get("assignee_id"),
                        "assignee_person_id": updated.get("assignee_person_id"),
                        "status": updated.get("status"),
                    },
                )
                self._send_json(HTTPStatus.OK, updated)
                return

            # POST /api/tasks/<id>/transition
            if len(parts) == 4 and parts[0] == "api" and parts[1] == "tasks" and parts[3] == "transition":
                task_id = parts[2]
                new_status = body.get("status")
                if not new_status:
                    raise ValueError("status is required.")
                new_status_str = str(new_status)
                actor = str(body.get("actor") or "human")
                raw_kind = body.get("assignee_kind")
                if raw_kind is not None and not isinstance(raw_kind, str):
                    raise ValueError("Invalid assignee_kind (expected 'agent' or 'human').")
                assignee_kind = (
                    raw_kind.strip().lower()
                    if isinstance(raw_kind, str) and raw_kind.strip()
                    else None
                )
                raw_person_id = body.get("assignee_person_id")
                if raw_person_id is not None and not isinstance(raw_person_id, str):
                    raise ValueError("assignee_person_id must be a string.")
                assignee_person_id = (
                    raw_person_id.strip()
                    if isinstance(raw_person_id, str) and raw_person_id.strip()
                    else None
                )
                raw_assignee_id = body.get("assignee_id")
                if raw_assignee_id is not None and not isinstance(raw_assignee_id, str):
                    raise ValueError("assignee_id must be a string.")
                assignee_id = (
                    raw_assignee_id.strip()
                    if isinstance(raw_assignee_id, str) and raw_assignee_id.strip()
                    else None
                )

                if assignee_kind is not None and assignee_kind not in db.VALID_ASSIGNEE_KINDS:
                    raise ValueError(
                        f"Invalid assignee_kind: {assignee_kind} (expected 'agent' or 'human')."
                    )
                if assignee_id is not None and assignee_person_id is not None:
                    raise ValueError(
                        "에이전트 담당자(assignee_id)와 사람 담당자(assignee_person_id)를 동시에 지정할 수 없습니다."
                    )
                if assignee_kind == "human" and assignee_person_id is None:
                    raise ValueError("사람 담당자(assignee_person_id)를 선택해 주세요.")
                if assignee_kind == "agent" and assignee_person_id is not None:
                    raise ValueError(
                        "assignee_kind='agent'일 때 assignee_person_id를 함께 지정할 수 없습니다."
                    )

                with self.teamd.db_lock:
                    if not is_person_at_console(self.headers):
                        task = db.get_task(self.teamd.conn, task_id)
                        if task is None:
                            raise LookupError(f"Task not found: {task_id}")
                        refusal = completion.agent_refusal(
                            task,
                            new_status_str,
                            github_connected=self.teamd.github_client is not None,
                        )
                        if refusal is not None:
                            self._send_agent_cannot_finish(refusal)
                            return
                    with db.transaction(self.teamd.conn):
                        if new_status_str == "running":
                            db.require_assignee_for_running(
                                self.teamd.conn,
                                task_id,
                                incoming_assignee_id=assignee_id,
                                incoming_assignee_person_id=assignee_person_id,
                            )
                        if assignee_person_id is not None:
                            db.assign_task_to_human(
                                self.teamd.conn,
                                task_id=task_id,
                                person_id=assignee_person_id,
                                actor=actor,
                                expected_version=body.get("expected_version"),
                            )
                            transition_expected_version = None
                        else:
                            transition_expected_version = body.get("expected_version")
                        updated = db.transition_task(
                            self.teamd.conn,
                            task_id=task_id,
                            new_status=new_status_str,
                            actor=actor,
                            close_reason=body.get("close_reason"),
                            assignee_id=assignee_id,
                            priority=body.get("priority"),
                            expected_version=transition_expected_version,
                            target_head=body.get("target_head"),
                            is_human=is_person_at_console(self.headers),
                            host_id=body.get("host_id"),
                        )
                self.teamd.bus.publish("task_transition", {"task_id": task_id, "status": updated["status"]})
                self._send_json(HTTPStatus.OK, updated)
                return

            if path == "/api/areas":
                with self.teamd.db_lock:
                    created = db.create_area(self.teamd.conn, body)
                self.teamd.bus.publish("area_created", {"area_id": created["area_id"]})
                self._send_json(HTTPStatus.CREATED, created)
                return

            # POST /api/areas/<id>/approve
            if len(parts) == 4 and parts[0] == "api" and parts[1] == "areas" and parts[3] == "approve":
                area_id = parts[2]
                approved_by = str(body.get("approved_by") or "human")
                with self.teamd.db_lock:
                    updated = db.approve_area(self.teamd.conn, area_id, approved_by=approved_by)
                self.teamd.bus.publish("area_approved", {"area_id": updated["area_id"]})
                self._send_json(HTTPStatus.OK, updated)
                return

            if path == "/api/threads":
                def _create_thread() -> dict[str, Any]:
                    return db.create_thread(self.teamd.conn, body)

                def _publish_thread(payload: dict[str, Any]) -> None:
                    self.teamd.bus.publish(
                        "thread_created", {"thread_id": payload["thread_id"]}
                    )

                self._run_idempotent_post(
                    "POST /api/threads",
                    body,
                    _create_thread,
                    _publish_thread,
                )
                return

            # POST /api/threads/<id>/comments
            if len(parts) == 4 and parts[0] == "api" and parts[1] == "threads" and parts[3] == "comments":
                thread_id = parts[2]
                with self.teamd.db_lock:
                    comment = db.add_thread_comment(
                        self.teamd.conn,
                        thread_id=thread_id,
                        author=str(body.get("author") or "human"),
                        body=str(body.get("body") or ""),
                        mentions=body.get("mentions"),
                        evidence_ref=body.get("evidence_ref"),
                    )
                    if self.teamd.broker_client is not None:
                        try:
                            self.teamd.broker_client.notify_thread_mentions(
                                self.teamd.conn, thread_id, comment
                            )
                        except Exception as exc:
                            logger.warning(
                                "Best-effort broker mention notification failed for thread %s: %s",
                                thread_id,
                                exc,
                            )
                self.teamd.bus.publish("thread_comment", {"thread_id": thread_id})
                self._send_json(HTTPStatus.CREATED, comment)
                return

            # POST /api/threads/<id>/resolve
            if len(parts) == 4 and parts[0] == "api" and parts[1] == "threads" and parts[3] == "resolve":
                thread_id = parts[2]
                with self.teamd.db_lock:
                    result = db.resolve_thread(
                        self.teamd.conn,
                        thread_id=thread_id,
                        resolution=str(body.get("resolution") or ""),
                        decided_by=str(body.get("decided_by") or "human"),
                        create_followup_task=bool(body.get("create_followup_task", False)),
                        followup_title=body.get("followup_title"),
                        followup_area_id=body.get("followup_area_id"),
                    )
                self.teamd.bus.publish("thread_resolved", {"thread_id": thread_id})
                self._send_json(HTTPStatus.OK, result)
                return

            # POST /api/projects/<id>/sync-github
            if len(parts) == 4 and parts[0] == "api" and parts[1] == "projects" and parts[3] == "sync-github":
                project_id = parts[2]
                if self.teamd.github_client is None:
                    self._send_json(
                        HTTPStatus.BAD_REQUEST,
                        {"error": "GitHub 토큰이 설정되지 않았습니다 (GITHUB_TOKEN 환경변수 필요)"},
                    )
                    return
                with self.teamd.db_lock:
                    result = github_sync.sync_project_branches(
                        self.teamd.conn, project_id, self.teamd.github_client
                    )
                self.teamd.bus.publish(
                    "github_synced",
                    {
                        "project_id": project_id,
                        "synced_areas": result.get("synced_areas", 0),
                    },
                )
                self._send_json(HTTPStatus.OK, result)
                return

            if path == "/api/devices":
                host_id = str(body.get("host_id") or "").strip()
                display_name = str(body.get("display_name") or "").strip()
                if not host_id:
                    raise ValueError("host_id is required.")
                if not display_name:
                    raise ValueError("display_name is required.")
                tailscale_ip = body.get("tailscale_ip")
                if tailscale_ip is not None:
                    tailscale_ip = str(tailscale_ip).strip() or None
                raw_token = secrets.token_urlsafe(24)
                token_hash = evidence.hash_token(raw_token)
                ts = db.now_ms()
                with self.teamd.db_lock:
                    with db.transaction(self.teamd.conn):
                        self.teamd.conn.execute(
                            """
                            INSERT INTO devices (
                                host_id, display_name, tailscale_ip, token_hash,
                                status, last_seen_at, created_at
                            ) VALUES (?, ?, ?, ?, 'active', NULL, ?)
                            """,
                            (host_id, display_name, tailscale_ip, token_hash, ts),
                        )
                self.teamd.bus.publish("device_created", {"host_id": host_id})
                self._send_json(
                    HTTPStatus.CREATED,
                    {
                        "host_id": host_id,
                        "display_name": display_name,
                        "tailscale_ip": tailscale_ip,
                        "status": "active",
                        "created_at": ts,
                        "token": raw_token,
                    },
                )
                return

            # POST /api/devices/<host_id>/rotate-token
            if len(parts) == 4 and parts[0] == "api" and parts[1] == "devices" and parts[3] == "rotate-token":
                host_id = parts[2]
                raw_token = secrets.token_urlsafe(24)
                token_hash = evidence.hash_token(raw_token)
                with self.teamd.db_lock:
                    with db.transaction(self.teamd.conn):
                        row = self.teamd.conn.execute(
                            """
                            SELECT host_id, display_name, tailscale_ip, created_at
                            FROM devices
                            WHERE host_id = ?
                            """,
                            (host_id,),
                        ).fetchone()
                        if row is None:
                            raise LookupError(f"Device not found: {host_id}")
                        self.teamd.conn.execute(
                            """
                            UPDATE devices
                            SET token_hash = ?, status = 'active'
                            WHERE host_id = ?
                            """,
                            (token_hash, host_id),
                        )
                self.teamd.bus.publish("device_token_rotated", {"host_id": host_id})
                self._send_json(
                    HTTPStatus.OK,
                    {
                        "host_id": host_id,
                        "display_name": row["display_name"],
                        "tailscale_ip": row["tailscale_ip"],
                        "status": "active",
                        "token": raw_token,
                    },
                )
                return

            if path == "/api/dev/reset-seed":
                with self.teamd.db_lock:
                    summary = seed_demo_data(self.teamd.conn, force=True)
                self.teamd.bus.publish("seed_reset")
                self._send_json(HTTPStatus.OK, summary)
                return

            self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Not found: {path}"})
        except evidence.EvidenceAuthError as exc:
            self._send_json(HTTPStatus.UNAUTHORIZED, {"error": str(exc)})
        except LookupError as exc:
            self._send_json(HTTPStatus.NOT_FOUND, {"error": str(exc)})
        except db.ConflictError as exc:
            self._send_json(HTTPStatus.CONFLICT, {"error": str(exc)})
        except (ValueError, sqlite3.IntegrityError) as exc:
            self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})
        except Exception as exc:  # pragma: no cover - defensive 500
            self._send_json(HTTPStatus.INTERNAL_SERVER_ERROR, {"error": str(exc)})

    def do_PATCH(self) -> None:  # noqa: N802
        parsed = urlparse(self.path)
        path = parsed.path
        parts = [unquote(p) for p in path.strip("/").split("/") if p]

        try:
            body = self._read_json_body()

            # PATCH /api/projects/<project_id>
            if len(parts) == 3 and parts[0] == "api" and parts[1] == "projects":
                project_id = parts[2]
                with self.teamd.db_lock:
                    updated = db.update_project(self.teamd.conn, project_id, body)
                self.teamd.bus.publish(
                    "project_updated", {"project_id": project_id}
                )
                self._send_json(HTTPStatus.OK, {"project": updated})
                return

            # PATCH /api/milestones/<milestone_id>
            if len(parts) == 3 and parts[0] == "api" and parts[1] == "milestones":
                milestone_id = parts[2]
                actor = str(body.get("actor") or "human")
                with self.teamd.db_lock:
                    updated = db.update_milestone(
                        self.teamd.conn, milestone_id, body, actor=actor
                    )
                self.teamd.bus.publish(
                    "milestone_updated", {"milestone_id": milestone_id}
                )
                self._send_json(HTTPStatus.OK, updated)
                return

            # PATCH /api/tasks/<task_id>
            if len(parts) == 3 and parts[0] == "api" and parts[1] == "tasks":
                task_id = parts[2]
                actor = str(body.get("actor") or "human")
                with self.teamd.db_lock:
                    updated = db.update_task(
                        self.teamd.conn,
                        task_id,
                        body,
                        actor=actor,
                        is_human=is_person_at_console(self.headers),
                        host_id=body.get("host_id"),
                    )
                self.teamd.bus.publish("task_updated", {"task_id": task_id})
                self._send_json(HTTPStatus.OK, updated)
                return

            self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Not found: {path}"})
        except LookupError as exc:
            self._send_json(HTTPStatus.NOT_FOUND, {"error": str(exc)})
        except db.ConflictError as exc:
            self._send_json(HTTPStatus.CONFLICT, {"error": str(exc)})
        except (ValueError, sqlite3.IntegrityError) as exc:
            self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})
        except Exception as exc:  # pragma: no cover - defensive 500
            self._send_json(HTTPStatus.INTERNAL_SERVER_ERROR, {"error": str(exc)})

    def do_DELETE(self) -> None:  # noqa: N802
        parsed = urlparse(self.path)
        path = parsed.path
        query = parse_qs(parsed.query)
        parts = [unquote(p) for p in path.strip("/").split("/") if p]

        try:
            # DELETE /api/projects/<project_id>?hard=1
            if len(parts) == 3 and parts[0] == "api" and parts[1] == "projects":
                project_id = parts[2]
                hard = (self._qparam(query, "hard") or "").lower() in (
                    "1",
                    "true",
                    "yes",
                )
                with self.teamd.db_lock:
                    result = db.archive_project(
                        self.teamd.conn, project_id, hard=hard
                    )
                self.teamd.bus.publish(
                    "project_deleted" if hard else "project_archived",
                    {"project_id": project_id, "hard": hard},
                )
                self._send_json(HTTPStatus.OK, result)
                return

            self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Not found: {path}"})
        except LookupError as exc:
            self._send_json(HTTPStatus.NOT_FOUND, {"error": str(exc)})
        except (ValueError, sqlite3.IntegrityError) as exc:
            self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})
        except Exception as exc:  # pragma: no cover - defensive 500
            self._send_json(HTTPStatus.INTERNAL_SERVER_ERROR, {"error": str(exc)})

    def _handle_team_html(self) -> None:
        html_path = self.teamd.web_dir / "team.html"
        if html_path.is_file():
            self._send_html(HTTPStatus.OK, html_path.read_bytes())
            return
        accept = self.headers.get("Accept", "")
        if "text/html" in accept:
            msg = (
                "<!doctype html><html><head><meta charset='utf-8'><title>teamd</title></head>"
                "<body><h1>web/team.html not found</h1>"
                f"<p>Expected at: {html_path}</p>"
                "<p>API endpoints are running under <code>/api/*</code>.</p></body></html>"
            ).encode("utf-8")
            self._send_html(HTTPStatus.NOT_FOUND, msg)
        else:
            self._send_json(
                HTTPStatus.NOT_FOUND,
                {"error": "web/team.html not found", "expected_path": str(html_path)},
            )

    def _handle_sse_stream(self) -> None:
        self.send_response(HTTPStatus.OK)
        self._send_cors_headers()
        self.send_header("Content-Type", "text/event-stream; charset=utf-8")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Connection", "keep-alive")
        self.end_headers()

        q = self.teamd.bus.subscribe()
        try:
            self.wfile.write(b": connected\n\n")
            self.wfile.flush()
            while not self.teamd.stop_event.is_set():
                try:
                    frame = q.get(timeout=self.teamd.sse_keepalive_sec)
                except queue.Empty:
                    self.wfile.write(b": ping\n\n")
                    self.wfile.flush()
                    continue
                if frame is None:
                    break
                self.wfile.write(frame.encode("utf-8"))
                self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass
        finally:
            self.teamd.bus.unsubscribe(q)


class TeamdServer(ThreadingHTTPServer):
    allow_reuse_address = True
    daemon_threads = True

    def __init__(
        self,
        server_address: tuple[str, int],
        conn: sqlite3.Connection,
        web_dir: Path,
        quiet: bool = False,
        sse_keepalive_sec: float = 15.0,
        evidence_dir: Path | None = None,
        github_client: github_sync.GitHubClient | None = None,
        broker_client: broker_mod.BrokerClient | None = None,
        require_cross_device: bool = False,
        watchdog: state_machine.LeaseWatchdog | None = None,
    ) -> None:
        self.conn = conn
        self.db_lock = threading.RLock()
        self.web_dir = web_dir
        self.bus = EventBus()
        self.stop_event = threading.Event()
        self.quiet = quiet
        self.sse_keepalive_sec = sse_keepalive_sec
        self.evidence_dir = evidence_dir if evidence_dir is not None else Path("evidence")
        self.github_client = github_client
        self.broker_client = broker_client
        self.require_cross_device = require_cross_device
        self.watchdog = watchdog
        super().__init__(server_address, TeamdRequestHandler)

    def shutdown(self) -> None:
        self.stop_event.set()
        self.bus.close()
        super().shutdown()

    def server_close(self) -> None:
        self.stop_event.set()
        self.bus.close()
        watchdog = self.watchdog
        self.watchdog = None
        if watchdog is not None:
            watchdog.stop()
        try:
            super().server_close()
        finally:
            with self.db_lock:
                try:
                    self.conn.close()
                except sqlite3.Error:
                    pass


def create_server(
    db_path: str | Path,
    web_dir: str | Path | None = None,
    host: str = "127.0.0.1",
    port: int = 8765,
    seed: bool = False,
    quiet: bool = False,
    evidence_dir: str | Path | None = None,
    github_client: github_sync.GitHubClient | None = None,
    broker_client: broker_mod.BrokerClient | None = None,
    require_cross_device: bool = False,
    watchdog_interval: float = 0.0,
) -> TeamdServer:
    """Initialize SQLite DB (and optional demo seed) and return a TeamdServer."""
    conn = db.connect(db_path)
    db.init_db(conn)
    if seed:
        seed_demo_data(conn, force=False)
    resolved_web_dir = (
        Path(web_dir)
        if web_dir is not None
        else Path(__file__).resolve().parent.parent / "web"
    )
    resolved_evidence_dir = (
        Path(evidence_dir)
        if evidence_dir is not None
        else Path(db_path).parent / "evidence"
    )
    server = TeamdServer(
        (host, port),
        conn=conn,
        web_dir=resolved_web_dir,
        quiet=quiet,
        evidence_dir=resolved_evidence_dir,
        github_client=github_client,
        broker_client=broker_client,
        require_cross_device=require_cross_device,
    )
    if watchdog_interval and float(watchdog_interval) > 0:
        watchdog = state_machine.LeaseWatchdog(
            db_path=db_path,
            interval_sec=float(watchdog_interval),
            on_event=lambda events: server.bus.publish("lease_sweep", {"events": events}),
        )
        server.watchdog = watchdog
        watchdog.start()
    return server


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description=f"peers-team control plane daemon (teamd {__version__})"
    )
    parser.add_argument("--host", default="127.0.0.1", help="Bind host (default: 127.0.0.1)")
    parser.add_argument("--port", type=int, default=8765, help="Bind port (default: 8765)")
    parser.add_argument("--db", default="teamd.db", help="SQLite DB path (default: teamd.db)")
    parser.add_argument("--web-dir", default=None, help="Directory containing team.html")
    parser.add_argument("--seed", action="store_true", help="Seed demo data if DB is empty")
    parser.add_argument("--evidence-dir", default=None, help="Directory for persisted evidence bundles")
    parser.add_argument(
        "--github-token",
        default=os.environ.get("GITHUB_TOKEN", ""),
        help="GitHub REST API token (default: GITHUB_TOKEN env var)",
    )
    parser.add_argument("--broker-url", default="", help="peers-bridge broker base URL")
    parser.add_argument("--broker-token", default="", help="peers-bridge broker hub token")
    parser.add_argument(
        "--watchdog-sec",
        type=float,
        default=15.0,
        help="Lease watchdog interval in seconds (0 disables; default: 15.0)",
    )
    args = parser.parse_args(argv)

    gh_client = github_sync.GitHubClient(token=args.github_token) if args.github_token else None
    brk_client = (
        broker_mod.BrokerClient(base_url=args.broker_url, hub_token=args.broker_token)
        if args.broker_url
        else None
    )

    server = create_server(
        db_path=args.db,
        web_dir=args.web_dir,
        host=args.host,
        port=args.port,
        seed=args.seed,
        evidence_dir=args.evidence_dir,
        github_client=gh_client,
        broker_client=brk_client,
        watchdog_interval=args.watchdog_sec,
    )
    bound_host, bound_port = server.server_address[:2]
    print(f"teamd {__version__} listening on http://{bound_host}:{bound_port} (db={args.db})")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
