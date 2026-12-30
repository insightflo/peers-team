"""Task state machine, assignment guards, heartbeat handling, and lease watchdog."""

from __future__ import annotations

import json
import logging
import sqlite3
import threading
from pathlib import Path
from typing import Any, Callable

from teamd.db import (
    ACTIVE_TASK_STATUSES,
    FORK_ID_SKIP_NOTICE,
    TARGET_HEAD_HINT,
    TARGET_HEAD_SKIP_NOTICE,
    _cleared_link_fields,
    _non_empty_trimmed,
    check_not_human_assigned,
    connect,
    create_thread,
    get_task,
    is_meaningful_target_head,
    needs_target_head_hint,
    now_ms,
    resolve_target_head_update,
    transaction,
)

logger = logging.getLogger(__name__)


class InvalidTransitionError(ValueError):
    """Raised when a requested task status transition is not permitted."""


TERMINAL_STATES: frozenset[str] = frozenset({"done", "cancelled", "human_closed"})

ALLOWED_TRANSITIONS: dict[str, frozenset[str]] = {
    "queued": frozenset({"dispatched", "blocked", "cancelled", "human_closed"}),
    "dispatched": frozenset(
        {"accepted", "running", "requeued", "blocked", "cancelled", "human_closed"}
    ),
    "accepted": frozenset(
        {"running", "requeued", "blocked", "cancelled", "human_closed"}
    ),
    "running": frozenset(
        {"verifying", "requeued", "blocked", "cancelled", "human_closed"}
    ),
    "verifying": frozenset(
        {"verified", "running", "requeued", "blocked", "cancelled", "human_closed"}
    ),
    "verified": frozenset(
        {"done", "requeued", "blocked", "cancelled", "human_closed"}
    ),
    "requeued": frozenset({"queued", "blocked", "cancelled", "human_closed"}),
    "blocked": frozenset({"queued", "requeued", "cancelled", "human_closed"}),
    "done": frozenset(),
    "cancelled": frozenset(),
    "human_closed": frozenset(),
}

TTL_DISPATCHED_MS = 10 * 60 * 1000
TTL_ACCEPTED_MS = 10 * 60 * 1000
TTL_RUNNING_EXPLORE_MS = 10 * 60 * 1000
TTL_RUNNING_CODING_MS = 60 * 60 * 1000
TTL_VERIFYING_MS = 30 * 60 * 1000

MAX_ATTEMPTS = 3
MAX_REWORKS = 2

_LEASE_STATUSES = frozenset(ACTIVE_TASK_STATUSES)


def can_transition(src: str, dst: str) -> bool:
    """Return True if transitioning from src to dst is allowed."""
    if src in TERMINAL_STATES:
        return False
    return dst in ALLOWED_TRANSITIONS.get(src, frozenset())


def assert_transition(src: str, dst: str) -> None:
    """Validate a transition, raising InvalidTransitionError if disallowed."""
    if not can_transition(src, dst):
        raise InvalidTransitionError(f"Transition not allowed: {src!r} -> {dst!r}")


def compute_lease_until(
    status: str, now: int, task_kind: str = "coding"
) -> int | None:
    """Compute the lease expiration timestamp (epoch ms) for a given status."""
    if status == "dispatched":
        return now + TTL_DISPATCHED_MS
    if status == "accepted":
        return now + TTL_ACCEPTED_MS
    if status == "running":
        ttl = (
            TTL_RUNNING_EXPLORE_MS
            if task_kind == "explore"
            else TTL_RUNNING_CODING_MS
        )
        return now + ttl
    if status == "verifying":
        return now + TTL_VERIFYING_MS
    return None


def _parse_json_list(raw: Any) -> list[Any]:
    if raw is None:
        return []
    if isinstance(raw, list):
        return raw
    try:
        parsed = json.loads(raw)
        return parsed if isinstance(parsed, list) else []
    except (TypeError, ValueError):
        return []


def _append_audit(
    conn: sqlite3.Connection,
    task_id: str,
    at: int,
    actor: str,
    event: str,
    detail: dict[str, Any],
) -> None:
    conn.execute(
        """
        INSERT INTO task_audit (task_id, at, actor, event, detail)
        VALUES (?, ?, ?, ?, ?)
        """,
        (
            task_id,
            at,
            actor,
            event,
            json.dumps(detail, ensure_ascii=False),
        ),
    )


def assign_task(
    conn: sqlite3.Connection,
    task_id: str,
    assignee_id: str,
    verifier_id: str | None = None,
    actor: str = "human",
    broker_msg_id: int | None = None,
    now: int | None = None,
) -> dict[str, Any]:
    """Assign a task to an active member with capacity, area approval, and dependency checks.

    If broker_msg_id is provided, transitions the task to 'dispatched' with a 10-minute lease.
    Otherwise keeps status 'queued' while recording the assignee.
    """
    ts = now if now is not None else now_ms()

    with transaction(conn):
        task = conn.execute(
            "SELECT * FROM tasks WHERE task_id = ?", (task_id,)
        ).fetchone()
        if task is None:
            raise LookupError(f"Task not found: {task_id}")

        cur_status = task["status"]
        if cur_status in TERMINAL_STATES:
            raise InvalidTransitionError(
                f"Cannot assign task {task_id} in terminal state {cur_status!r}."
            )

        check_not_human_assigned(conn, task_id)

        if broker_msg_id is not None:
            assert_transition(cur_status, "dispatched")
            new_status = "dispatched"
            lease_until = compute_lease_until("dispatched", ts)
        else:
            if cur_status != "queued":
                raise InvalidTransitionError(
                    f"Cannot assign task {task_id} without broker_msg_id from status {cur_status!r}."
                )
            new_status = "queued"
            lease_until = None

        # 1. Area must be approved
        area = conn.execute(
            "SELECT area_id, name, approved_by FROM areas WHERE area_id = ?",
            (task["area_id"],),
        ).fetchone()
        if area is None or area["approved_by"] is None:
            raise ValueError(
                f"Area {task['area_id']!r} is not approved (approved_by IS NULL)."
            )

        # 2. All depends_on tasks must be done
        deps = _parse_json_list(task["depends_on"])
        if deps:
            placeholders = ",".join("?" for _ in deps)
            dep_rows = conn.execute(
                f"SELECT task_id, status FROM tasks WHERE task_id IN ({placeholders})",
                deps,
            ).fetchall()
            dep_status_map = {r["task_id"]: r["status"] for r in dep_rows}
            unfinished = [
                dep_id for dep_id in deps if dep_status_map.get(dep_id) != "done"
            ]
            if unfinished:
                raise ValueError(
                    f"Task {task_id} has unfinished dependencies: {', '.join(unfinished)}"
                )

        # 3. Assignee must be active and have available capacity
        member = conn.execute(
            "SELECT peer_id, active, capacity FROM members WHERE peer_id = ?",
            (assignee_id,),
        ).fetchone()
        if member is None:
            raise ValueError(f"Unknown member: {assignee_id}")
        if int(member["active"]) != 1:
            raise ValueError(f"Member {assignee_id!r} is not active.")

        active_placeholders = ",".join("?" for _ in ACTIVE_TASK_STATUSES)
        active_count = conn.execute(
            f"""
            SELECT COUNT(*) FROM tasks
            WHERE assignee_id = ?
              AND status IN ({active_placeholders})
              AND task_id != ?
            """,
            (assignee_id, *ACTIVE_TASK_STATUSES, task_id),
        ).fetchone()[0]
        if int(active_count) >= int(member["capacity"]):
            raise ValueError(
                f"Member {assignee_id!r} capacity exceeded ({active_count}/{member['capacity']})."
            )

        # Optional verifier check
        if verifier_id is not None:
            verifier = conn.execute(
                "SELECT peer_id, active FROM members WHERE peer_id = ?",
                (verifier_id,),
            ).fetchone()
            if verifier is None or int(verifier["active"]) != 1:
                raise ValueError(f"Verifier {verifier_id!r} does not exist or is inactive.")

        effective_verifier = (
            verifier_id if verifier_id is not None else task["verifier_id"]
        )
        effective_broker_msg_id = (
            broker_msg_id if broker_msg_id is not None else task["broker_msg_id"]
        )

        effective_fork_id = task["fork_id"]
        effective_fork_id_host = task["fork_id_host"]
        effective_fork_id_at = task["fork_id_at"]
        effective_target_head = task["target_head"]
        effective_target_head_source = task["target_head_source"]
        effective_target_head_host = task["target_head_host"]
        effective_target_head_at = task["target_head_at"]
        effective_target_head_stage = task["target_head_stage"]
        if (
            task["assignee_id"] is not None
            and task["assignee_id"] != assignee_id
            and task["fork_id"] is not None
        ):
            (
                effective_fork_id,
                effective_fork_id_host,
                effective_fork_id_at,
                effective_target_head,
                effective_target_head_source,
                effective_target_head_host,
                effective_target_head_at,
                effective_target_head_stage,
            ) = _cleared_link_fields(
                effective_target_head,
                effective_target_head_source,
                effective_target_head_host,
                effective_target_head_at,
                effective_target_head_stage,
            )

        conn.execute(
            """
            UPDATE tasks
            SET assignee_id = ?,
                assignee_kind = 'agent',
                assignee_person_id = NULL,
                verifier_id = ?,
                status = ?,
                broker_msg_id = ?,
                lease_until = ?,
                fork_id = ?,
                fork_id_host = ?,
                fork_id_at = ?,
                target_head = ?,
                target_head_source = ?,
                target_head_host = ?,
                target_head_at = ?,
                target_head_stage = ?,
                last_progress_at = ?,
                version = version + 1,
                updated_at = ?
            WHERE task_id = ?
            """,
            (
                assignee_id,
                effective_verifier,
                new_status,
                effective_broker_msg_id,
                lease_until,
                effective_fork_id,
                effective_fork_id_host,
                effective_fork_id_at,
                effective_target_head,
                effective_target_head_source,
                effective_target_head_host,
                effective_target_head_at,
                effective_target_head_stage,
                ts,
                ts,
                task_id,
            ),
        )

        _append_audit(
            conn,
            task_id=task_id,
            at=ts,
            actor=actor,
            event="dispatched" if broker_msg_id is not None else "assigned",
            detail={
                "from": cur_status,
                "to": new_status,
                "assignee_id": assignee_id,
                "verifier_id": effective_verifier,
                "broker_msg_id": broker_msg_id,
                "lease_until": lease_until,
            },
        )

    updated = get_task(conn, task_id)
    assert updated is not None
    if needs_target_head_hint(updated):
        updated["target_head_hint"] = TARGET_HEAD_HINT
    return updated


def record_heartbeat(
    conn: sqlite3.Connection,
    task_id: str,
    host_id: str,
    peer_id: str,
    fork_id: str | None = None,
    phase: str | None = None,
    task_kind: str = "coding",
    now: int | None = None,
    target_head: str | None = None,
    is_human: bool = False,
) -> dict[str, Any]:
    """Process a reporter heartbeat for an active task.

    - Transitions dispatched/accepted directly to running when fork_id is supplied.
    - Rejects stale heartbeats from a mismatched fork_id or non-active task by
      recording a 'late_heartbeat' audit entry without mutating task state.
    - Refreshes last_heartbeat and lease_until for active tasks.
    """
    ts = now if now is not None else now_ms()

    with transaction(conn):
        task = conn.execute(
            "SELECT * FROM tasks WHERE task_id = ?", (task_id,)
        ).fetchone()
        if task is None:
            raise LookupError(f"Task not found: {task_id}")

        cur_status = task["status"]
        cur_fork_id = task["fork_id"]
        clean_fork_id = _non_empty_trimmed(fork_id)
        raw_target_head = _non_empty_trimmed(target_head)

        cur_assignee = _non_empty_trimmed(task["assignee_id"])
        assignee_host: str | None = None
        if cur_assignee is not None:
            member_row = conn.execute(
                "SELECT host_id FROM members WHERE peer_id = ?", (cur_assignee,)
            ).fetchone()
            if member_row is not None:
                assignee_host = _non_empty_trimmed(member_row["host_id"])
        is_assigned_to_caller = cur_assignee is not None and (
            cur_assignee == peer_id
            or (assignee_host is not None and assignee_host == host_id)
            or (assignee_host is None and cur_assignee == host_id)
        )
        unassigned_agent = (not is_human) and (not is_assigned_to_caller)
        skipped_fork_id = (
            unassigned_agent
            and clean_fork_id is not None
            and clean_fork_id != cur_fork_id
        )
        skipped_target_head = unassigned_agent and raw_target_head is not None

        # Reject heartbeats for non-active tasks or mismatched fork_id
        if cur_status not in _LEASE_STATUSES:
            _append_audit(
                conn,
                task_id=task_id,
                at=ts,
                actor=peer_id,
                event="late_heartbeat",
                detail={
                    "reason": "task_not_active",
                    "status": cur_status,
                    "host_id": host_id,
                    "peer_id": peer_id,
                    "fork_id": fork_id,
                    "current_fork_id": cur_fork_id,
                    "phase": phase,
                },
            )
        elif (
            fork_id is not None
            and cur_fork_id is not None
            and fork_id != cur_fork_id
        ):
            _append_audit(
                conn,
                task_id=task_id,
                at=ts,
                actor=peer_id,
                event="late_heartbeat",
                detail={
                    "reason": "fork_id_mismatch",
                    "status": cur_status,
                    "host_id": host_id,
                    "peer_id": peer_id,
                    "fork_id": fork_id,
                    "current_fork_id": cur_fork_id,
                    "phase": phase,
                },
            )
        else:
            effective_fork_arg = None if unassigned_agent else fork_id
            effective_target_head_arg = None if unassigned_agent else target_head

            if cur_status in ("dispatched", "accepted") and effective_fork_arg is not None:
                assert_transition(cur_status, "running")
                new_status = "running"
                new_fork_id = effective_fork_arg
            else:
                new_status = cur_status
                new_fork_id = (
                    cur_fork_id if cur_fork_id is not None else effective_fork_arg
                )

            if new_fork_id is not None and new_fork_id != cur_fork_id:
                new_fork_id_host = host_id
                new_fork_id_at = ts
            else:
                new_fork_id_host = task["fork_id_host"]
                new_fork_id_at = task["fork_id_at"]

            new_head = task["target_head"]
            cur_head = new_head
            new_head_source = task["target_head_source"]
            new_head_host = task["target_head_host"]
            new_head_at = task["target_head_at"]
            new_head_stage = task["target_head_stage"]
            target_head_audit: dict[str, Any] | None = None
            if effective_target_head_arg is not None:
                (
                    new_head,
                    new_head_source,
                    new_head_host,
                    new_head_at,
                    new_head_stage,
                    target_head_audit,
                ) = resolve_target_head_update(
                    existing_head=new_head,
                    existing_source=new_head_source,
                    existing_host=new_head_host,
                    existing_at=new_head_at,
                    existing_stage=new_head_stage,
                    existing_status=cur_status,
                    target_status=new_status,
                    incoming_target_head=effective_target_head_arg,
                    is_human=is_human,
                    host_id=host_id,
                    ts=ts,
                    allow_human_clear=False,
                )

            new_lease = compute_lease_until(new_status, ts, task_kind=task_kind)
            # Only advance last_progress_at on real status transition or target_head change,
            # NOT on keep-alive heartbeats.
            made_progress = (new_status != cur_status) or (new_head != cur_head)
            conn.execute(
                """
                UPDATE tasks
                SET status = ?,
                    fork_id = ?,
                    fork_id_host = ?,
                    fork_id_at = ?,
                    target_head = ?,
                    target_head_source = ?,
                    target_head_host = ?,
                    target_head_at = ?,
                    target_head_stage = ?,
                    last_heartbeat = ?,
                    last_progress_at = CASE WHEN ? THEN ? ELSE last_progress_at END,
                    lease_until = ?,
                    updated_at = ?
                WHERE task_id = ?
                """,
                (
                    new_status,
                    new_fork_id,
                    new_fork_id_host,
                    new_fork_id_at,
                    new_head,
                    new_head_source,
                    new_head_host,
                    new_head_at,
                    new_head_stage,
                    ts,
                    1 if made_progress else 0,
                    ts,
                    new_lease,
                    ts,
                    task_id,
                ),
            )
            conn.execute(
                "UPDATE devices SET last_seen_at = ? WHERE host_id = ?",
                (ts, host_id),
            )

            _append_audit(
                conn,
                task_id=task_id,
                at=ts,
                actor=peer_id,
                event="heartbeat",
                detail={
                    "from": cur_status,
                    "to": new_status,
                    "host_id": host_id,
                    "peer_id": peer_id,
                    "fork_id": new_fork_id,
                    "phase": phase,
                    "task_kind": task_kind,
                    "lease_until": new_lease,
                },
            )
            if target_head_audit is not None:
                _append_audit(
                    conn,
                    task_id=task_id,
                    at=ts,
                    actor=peer_id,
                    event="target_head_updated",
                    detail=target_head_audit,
                )

    updated = get_task(conn, task_id)
    assert updated is not None
    if skipped_fork_id or skipped_target_head:
        updated["link_metadata_skipped"] = True
        if skipped_fork_id:
            updated["fork_id_notice"] = FORK_ID_SKIP_NOTICE
        if skipped_target_head:
            updated["target_head_notice"] = TARGET_HEAD_SKIP_NOTICE
    if needs_target_head_hint(updated):
        updated["target_head_hint"] = TARGET_HEAD_HINT
    return updated


# Statuses whose expired lease means that an agent went silent before finishing.
# ``verifying`` is left out: the work exists and only its check is missing, so handing the
# task on would have it done again. It stays, and the inbox shows the check as overdue.
REQUEUED_ON_EXPIRY = ("dispatched", "accepted", "running")


def sweep_expired_leases(
    conn: sqlite3.Connection,
    now: int | None = None,
    on_event: Callable[[list[dict[str, Any]]], Any] | None = None,
) -> list[dict[str, Any]]:
    """Sweep tasks whose active lease has expired.

    - If attempt + 1 < MAX_ATTEMPTS: transitions through requeued back to queued,
      incrementing attempt and clearing lease_until, fork_id, and assignee_id.
    - If attempt + 1 >= MAX_ATTEMPTS: transitions to blocked, logs attempts_exhausted,
      and opens a critical needs_human blocker thread if none is already open.
    """
    ts = now if now is not None else now_ms()
    events: list[dict[str, Any]] = []
    placeholders = ",".join("?" for _ in REQUEUED_ON_EXPIRY)

    with transaction(conn):
        expired_rows = conn.execute(
            f"""
            SELECT * FROM tasks
            WHERE status IN ({placeholders})
              AND COALESCE(assignee_kind, 'agent') != 'human'
              AND lease_until IS NOT NULL
              AND lease_until <= ?
            ORDER BY lease_until ASC, task_id ASC
            """,
            (*REQUEUED_ON_EXPIRY, ts),
        ).fetchall()

        for row in expired_rows:
            task_id = row["task_id"]
            old_status = row["status"]
            old_attempt = int(row["attempt"])
            next_attempt = old_attempt + 1
            old_assignee = row["assignee_id"]
            old_fork_id = row["fork_id"]
            old_lease_until = row["lease_until"]

            _append_audit(
                conn,
                task_id=task_id,
                at=ts,
                actor="teamd",
                event="lease_expired",
                detail={
                    "from": old_status,
                    "attempt": old_attempt,
                    "assignee_id": old_assignee,
                    "fork_id": old_fork_id,
                    "lease_until": old_lease_until,
                },
            )

            if next_attempt < MAX_ATTEMPTS:
                assert_transition(old_status, "requeued")
                assert_transition("requeued", "queued")
                conn.execute(
                    """
                    UPDATE tasks
                    SET status = 'queued',
                        attempt = ?,
                        lease_until = NULL,
                        fork_id = NULL,
                        fork_id_host = NULL,
                        fork_id_at = NULL,
                        target_head = CASE WHEN COALESCE(target_head_source, '') = 'human' THEN target_head ELSE NULL END,
                        target_head_source = CASE WHEN COALESCE(target_head_source, '') = 'human' THEN target_head_source ELSE NULL END,
                        target_head_host = CASE WHEN COALESCE(target_head_source, '') = 'human' THEN target_head_host ELSE NULL END,
                        target_head_at = CASE WHEN COALESCE(target_head_source, '') = 'human' THEN target_head_at ELSE NULL END,
                        target_head_stage = CASE WHEN COALESCE(target_head_source, '') = 'human' THEN target_head_stage ELSE NULL END,
                        assignee_id = NULL,
                        broker_msg_id = NULL,
                        version = version + 1,
                        updated_at = ?
                    WHERE task_id = ?
                    """,
                    (next_attempt, ts, task_id),
                )
                _append_audit(
                    conn,
                    task_id=task_id,
                    at=ts,
                    actor="teamd",
                    event="requeued",
                    detail={
                        "from": old_status,
                        "via": "requeued",
                        "to": "queued",
                        "attempt": next_attempt,
                        "previous_assignee_id": old_assignee,
                        "previous_fork_id": old_fork_id,
                    },
                )
                events.append(
                    {
                        "type": "task_requeued",
                        "task_id": task_id,
                        "from_status": old_status,
                        "to_status": "queued",
                        "attempt": next_attempt,
                        "previous_assignee_id": old_assignee,
                        "previous_fork_id": old_fork_id,
                        "at": ts,
                    }
                )
            else:
                assert_transition(old_status, "blocked")
                conn.execute(
                    """
                    UPDATE tasks
                    SET status = 'blocked',
                        attempt = ?,
                        lease_until = NULL,
                        version = version + 1,
                        updated_at = ?
                    WHERE task_id = ?
                    """,
                    (next_attempt, ts, task_id),
                )
                _append_audit(
                    conn,
                    task_id=task_id,
                    at=ts,
                    actor="teamd",
                    event="attempts_exhausted",
                    detail={
                        "from": old_status,
                        "to": "blocked",
                        "attempt": next_attempt,
                        "max_attempts": MAX_ATTEMPTS,
                        "assignee_id": old_assignee,
                        "fork_id": old_fork_id,
                    },
                )

                open_blocker = conn.execute(
                    """
                    SELECT thread_id FROM threads
                    WHERE task_id = ?
                      AND kind = 'blocker'
                      AND status IN ('open', 'needs_human')
                    LIMIT 1
                    """,
                    (task_id,),
                ).fetchone()

                if open_blocker is None:
                    created_thread = create_thread(
                        conn,
                        {
                            "project_id": row["project_id"],
                            "area_id": row["area_id"],
                            "related_areas": [row["area_id"]],
                            "milestone_id": row["milestone_id"],
                            "task_id": task_id,
                            "kind": "blocker",
                            "severity": "critical",
                            "status": "needs_human",
                            "title": f"[blocked] {row['title']} (attempts {next_attempt}/{MAX_ATTEMPTS})",
                            "created_by": "teamd",
                            "body": (
                                f"과제 {task_id}가 임대 만료로 최대 시도 횟수({MAX_ATTEMPTS}회)에 도달해 "
                                f"'{old_status}'에서 'blocked'로 전이되었습니다."
                            ),
                            "evidence_ref": f"task:{task_id}",
                        },
                    )
                    thread_id = created_thread["thread_id"]
                else:
                    thread_id = open_blocker["thread_id"]

                events.append(
                    {
                        "type": "task_blocked",
                        "task_id": task_id,
                        "from_status": old_status,
                        "to_status": "blocked",
                        "attempt": next_attempt,
                        "thread_id": thread_id,
                        "at": ts,
                    }
                )

    if events and on_event is not None:
        on_event(events)

    return events


class LeaseWatchdog:
    """Background daemon thread that periodically sweeps expired task leases."""

    def __init__(
        self,
        db_path: str | Path,
        interval_sec: float = 15.0,
        on_event: Callable[[list[dict[str, Any]]], Any] | None = None,
        now_fn: Callable[[], int] | None = None,
    ) -> None:
        self.db_path = Path(db_path) if str(db_path) != ":memory:" else db_path
        self.interval_sec = float(interval_sec)
        self.on_event = on_event
        self._now_fn = now_fn
        self._stop_event = threading.Event()
        self._thread: threading.Thread | None = None
        self._lock = threading.Lock()

    @property
    def is_running(self) -> bool:
        with self._lock:
            return self._thread is not None and self._thread.is_alive()

    def start(self) -> None:
        with self._lock:
            if self._thread is not None and self._thread.is_alive():
                return
            self._stop_event.clear()
            self._thread = threading.Thread(
                target=self._run,
                name="teamd-lease-watchdog",
                daemon=True,
            )
            self._thread.start()

    def stop(self, timeout: float = 5.0) -> None:
        with self._lock:
            thread = self._thread
            self._stop_event.set()
        if thread is not None:
            thread.join(timeout=timeout)
        with self._lock:
            if self._thread is thread and not thread.is_alive():
                self._thread = None

    def _run(self) -> None:
        conn = connect(self.db_path)
        try:
            while not self._stop_event.is_set():
                try:
                    now = self._now_fn() if self._now_fn is not None else None
                    sweep_expired_leases(conn, now=now, on_event=self.on_event)
                except Exception:
                    logger.exception("LeaseWatchdog sweep failed")
                self._stop_event.wait(self.interval_sec)
        finally:
            conn.close()
