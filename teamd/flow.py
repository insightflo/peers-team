"""Cumulative daily task flow aggregation for teamd.

Computes ``GET /api/team/flow`` via a single tasks query, a single
``task_audit`` query, and an O(tasks + audits + days) delta/prefix sweep.
"""

from __future__ import annotations

import json
import sqlite3
from datetime import date
from typing import Any

from .db import DONE_PROGRESS_STATUSES, now_ms

DEFAULT_DAYS = 14
MIN_DAYS = 1
MAX_DAYS = 90
DEFAULT_TZ_OFFSET_MIN = 540
MIN_TZ_OFFSET_MIN = -840
MAX_TZ_OFFSET_MIN = 840

_DAY_MS = 24 * 60 * 60 * 1000
_MIN_MS = 60 * 1000
_EPOCH_ORDINAL = date(1970, 1, 1).toordinal()
_LAST7_DAYS = 7


def _clamp_int(
    value: Any,
    *,
    default: int,
    minimum: int,
    maximum: int,
    name: str,
) -> int:
    if value is None or value == "":
        return default
    if isinstance(value, bool):
        raise ValueError(f"{name} must be an integer.")
    try:
        parsed = int(value)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{name} must be an integer.") from exc
    if parsed < minimum:
        return minimum
    if parsed > maximum:
        return maximum
    return parsed


def _table_exists(conn: sqlite3.Connection, table_name: str) -> bool:
    row = conn.execute(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ? LIMIT 1",
        (table_name,),
    ).fetchone()
    return row is not None


def _day_index(ts_ms: int, tz_offset_ms: int) -> int:
    return (ts_ms + tz_offset_ms) // _DAY_MS


def _day_iso(day_idx: int) -> str:
    return date.fromordinal(_EPOCH_ORDINAL + day_idx).isoformat()


def get_team_flow(
    conn: sqlite3.Connection,
    project_id: str | None = None,
    days: int = DEFAULT_DAYS,
    tz_offset_min: int = DEFAULT_TZ_OFFSET_MIN,
    now: int | None = None,
) -> dict[str, Any]:
    """Compute daily cumulative task flow and 7-day summary counts.

    Semantics:
    - ``days`` is clamped to ``1..=90`` (default ``14``).
    - ``tz_offset_min`` is clamped to ``-840..=840`` (default ``540``).
    - When ``project_id`` is empty/``None``, tasks in archived projects are excluded.
      When ``project_id`` is explicitly provided, tasks in that project are kept.
    - Unapproved member proposals (non-empty ``proposed_by_person_id`` and
      ``approved_at IS NULL``) are excluded entirely. Approved proposals count
      starting from ``approved_at``; non-proposal tasks count from ``created_at``.
    - Status transitions are traced chronologically via ``task_audit.detail`` JSON
      top-level ``"to"`` (ordered by ``at ASC, seq ASC``):
        * Done states: ``DONE_PROGRESS_STATUSES`` (``"done"``, ``"human_closed"``).
        * Cancelled state: ``"cancelled"`` (subtracts from ``total``, and from
          ``done`` if previously done, starting on the cancel day).
        * Reopened after done (transition to any non-done state) subtracts from
          ``done`` starting on the reopen day.
    - Each task is reconciled against its current ``tasks.status`` so the final
      day (``days[-1]``) always matches ``get_overview`` ``total`` and ``done``.
    - ``last7`` covers the 7 calendar days ending today in ``tz_offset_min``
      (``[today - 6 days, today]``, independent of ``days``):
        * ``last7.done``: count of countable, currently done (``done`` /
          ``human_closed``) tasks whose latest entry into the done set falls in
          that window (reopened-then-redone counts as ``1``; reopened-and-still-open
          counts as ``0``).
        * ``last7.created``: count of countable (non-unapproved, non-cancelled)
          tasks whose effective start (``approved_at`` for proposals,
          ``created_at`` otherwise) falls in that window.
    """
    pid = project_id.strip() if isinstance(project_id, str) else None
    if not pid:
        pid = None

    clamped_days = _clamp_int(
        days,
        default=DEFAULT_DAYS,
        minimum=MIN_DAYS,
        maximum=MAX_DAYS,
        name="days",
    )
    clamped_tz_min = _clamp_int(
        tz_offset_min,
        default=DEFAULT_TZ_OFFSET_MIN,
        minimum=MIN_TZ_OFFSET_MIN,
        maximum=MAX_TZ_OFFSET_MIN,
        name="tz_offset_min",
    )

    current_ms = now_ms() if now is None else int(now)
    tz_offset_ms = clamped_tz_min * _MIN_MS
    today_idx = _day_index(current_ms, tz_offset_ms)
    window_start_idx = today_idx - (clamped_days - 1)
    last7_start_idx = today_idx - (_LAST7_DAYS - 1)

    task_cols = {
        r["name"] for r in conn.execute("PRAGMA table_info(tasks)").fetchall()
    }
    has_proposed_by = "proposed_by_person_id" in task_cols
    has_approved_at = "approved_at" in task_cols
    has_projects = _table_exists(conn, "projects")
    has_audit = _table_exists(conn, "task_audit")

    proposed_expr = "t.proposed_by_person_id" if has_proposed_by else "NULL"
    approved_expr = "t.approved_at" if has_approved_at else "NULL"

    if pid is not None:
        join_sql = ""
        where_sql = "WHERE t.project_id = ?"
        query_params: tuple[Any, ...] = (pid,)
    elif has_projects:
        join_sql = "JOIN projects p ON p.project_id = t.project_id"
        where_sql = "WHERE p.status != 'archived'"
        query_params = ()
    else:
        join_sql = ""
        where_sql = ""
        query_params = ()

    # Query 1: single fetch of tasks in scope.
    task_rows = conn.execute(
        f"""
        SELECT t.task_id, t.status, t.created_at, t.updated_at,
               {proposed_expr} AS proposed_by_person_id,
               {approved_expr} AS approved_at
        FROM tasks t
        {join_sql}
        {where_sql}
        """,
        query_params,
    ).fetchall()

    # Per-task compact state list:
    # [0] start_day: int
    # [1] fallback_day: int (clamped to [start_day, today_idx])
    # [2] current_status: str
    # [3] cur_total: int (0 or 1 while active)
    # [4] cur_done: int (0 or 1 while active)
    # [5] activated: bool
    # [6] pre_start_status: str | None
    # [7] last_done_entry_day: int | None
    states: dict[str, list[Any]] = {}
    for row in task_rows:
        proposed_by = row[4]
        approved_at = row[5]
        is_proposal = bool(proposed_by and str(proposed_by).strip())
        if is_proposal:
            if approved_at is None:
                continue
            start_ms = int(approved_at)
        else:
            raw_created = row[2]
            start_ms = current_ms if raw_created is None else int(raw_created)

        start_day = _day_index(start_ms, tz_offset_ms)
        raw_updated = row[3]
        updated_ms = start_ms if raw_updated is None else int(raw_updated)
        fallback_day = _day_index(updated_ms, tz_offset_ms)
        if fallback_day < start_day:
            fallback_day = start_day
        if fallback_day > today_idx:
            fallback_day = today_idx

        states[row[0]] = [
            start_day,
            fallback_day,
            row[1],
            0,
            0,
            False,
            None,
            None,
        ]

    total_delta = [0] * clamped_days
    done_delta = [0] * clamped_days
    base_total = 0
    base_done = 0
    done_statuses = DONE_PROGRESS_STATUSES
    json_loads = json.loads

    # Query 2: single chronological fetch of task_audit rows in scope.
    if states and has_audit:
        audit_rows = conn.execute(
            f"""
            SELECT a.task_id, a.at, a.detail
            FROM task_audit a
            JOIN tasks t ON t.task_id = a.task_id
            {join_sql}
            {where_sql}
            ORDER BY a.at ASC, a.seq ASC
            """,
            query_params,
        ).fetchall()

        for task_id, at_raw, detail in audit_rows:
            if detail is None or '"to"' not in detail or at_raw is None:
                continue
            st = states.get(task_id)
            if st is None:
                continue
            event_day = (int(at_raw) + tz_offset_ms) // _DAY_MS
            if event_day > today_idx:
                continue
            try:
                parsed = json_loads(detail)
            except (TypeError, ValueError):
                continue
            if not isinstance(parsed, dict):
                continue
            to_status = parsed.get("to")
            if not isinstance(to_status, str) or not to_status:
                continue

            start_day = st[0]
            if event_day < start_day:
                st[6] = to_status
                continue

            if not st[5]:
                pre_status = st[6]
                init_total = 0 if pre_status == "cancelled" else 1
                init_done = 1 if pre_status in done_statuses else 0
                if init_total or init_done:
                    if start_day < window_start_idx:
                        base_total += init_total
                        base_done += init_done
                    elif start_day <= today_idx:
                        widx = start_day - window_start_idx
                        total_delta[widx] += init_total
                        done_delta[widx] += init_done
                if init_done:
                    st[7] = start_day
                st[3] = init_total
                st[4] = init_done
                st[5] = True

            next_total = 0 if to_status == "cancelled" else 1
            next_done = 1 if to_status in done_statuses else 0
            cur_total = st[3]
            cur_done = st[4]
            dt = next_total - cur_total
            dd = next_done - cur_done
            if dt or dd:
                if event_day < window_start_idx:
                    base_total += dt
                    base_done += dd
                else:
                    widx = event_day - window_start_idx
                    total_delta[widx] += dt
                    done_delta[widx] += dd
                if cur_done == 0 and next_done == 1:
                    st[7] = event_day
                elif cur_done == 1 and next_done == 0:
                    st[7] = None
                st[3] = next_total
                st[4] = next_done

    last7_done = 0
    last7_created = 0

    for st in states.values():
        start_day = st[0]
        if not st[5]:
            pre_status = st[6]
            init_total = 0 if pre_status == "cancelled" else 1
            init_done = 1 if pre_status in done_statuses else 0
            if init_total or init_done:
                if start_day < window_start_idx:
                    base_total += init_total
                    base_done += init_done
                elif start_day <= today_idx:
                    widx = start_day - window_start_idx
                    total_delta[widx] += init_total
                    done_delta[widx] += init_done
            if init_done:
                st[7] = start_day
            st[3] = init_total
            st[4] = init_done
            st[5] = True

        current_status = st[2]
        want_total = 0 if current_status == "cancelled" else 1
        want_done = 1 if current_status in done_statuses else 0
        dt = want_total - st[3]
        dd = want_done - st[4]
        if dt or dd:
            fallback_day = st[1]
            if fallback_day < window_start_idx:
                base_total += dt
                base_done += dd
            else:
                widx = fallback_day - window_start_idx
                total_delta[widx] += dt
                done_delta[widx] += dd
            if st[4] == 0 and want_done == 1:
                st[7] = fallback_day
            elif st[4] == 1 and want_done == 0:
                st[7] = None

        if want_total == 1:
            if last7_start_idx <= start_day <= today_idx:
                last7_created += 1
            if want_done == 1:
                last_done_day = st[7]
                if (
                    last_done_day is not None
                    and last7_start_idx <= last_done_day <= today_idx
                ):
                    last7_done += 1

    series: list[dict[str, Any]] = []
    running_total = base_total
    running_done = base_done
    for i in range(clamped_days):
        running_total += total_delta[i]
        running_done += done_delta[i]
        series.append(
            {
                "date": _day_iso(window_start_idx + i),
                "total": running_total,
                "done": running_done,
            }
        )

    return {
        "days": series,
        "last7": {
            "done": last7_done,
            "created": last7_created,
        },
    }
