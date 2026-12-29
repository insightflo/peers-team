"""Inflight PR and deployment timeline engine for peers-team."""

from __future__ import annotations

import json
import sqlite3
from typing import Any

from .db import (
    _task_device_presence_info,
    now_ms as _db_now_ms,
)

MIN_MS = 60 * 1000
SHIPPING_WINDOW_MS = 30 * MIN_MS

INFLIGHT_SECTIONS: tuple[tuple[str, str], ...] = (
    ("shipping", "Shipping"),
    ("merge_queue", "Merge Queue"),
    ("ready_review", "Ready for Review"),
    ("verifying", "Verifying"),
    ("failing", "Failing"),
    ("agent_working", "Agent Working"),
    ("shipped", "Shipped"),
)

_STEP_DEFS: tuple[tuple[str, str], ...] = (
    ("agent_exec", "Agent Work"),
    ("pr_checks", "PR Checks"),
    ("verifier_pass", "Verifier Pass"),
    ("human_review", "Human Review"),
    ("merge_train", "Merge Train"),
    ("live_deploy", "Live Deploy"),
)

_TIME_BUCKETS = ("agent_work", "verifying", "ready_wait", "failing", "shipping")

_KIND_TO_BUCKET = {
    "agent_work": "agent_work",
    "checks": "verifying",
    "verifying": "verifying",
    "ready_wait": "ready_wait",
    "merge_queue": "ready_wait",
    "failed": "failing",
    "deploying": "shipping",
}


def _parse_json(raw: Any, default: Any) -> Any:
    if raw is None:
        return default
    if isinstance(raw, (list, dict)):
        return raw
    try:
        return json.loads(raw)
    except (TypeError, ValueError):
        return default


def _table_exists(conn: sqlite3.Connection, table_name: str) -> bool:
    row = conn.execute(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
        (table_name,),
    ).fetchone()
    return row is not None


def _load_areas(conn: sqlite3.Connection, project_id: str | None) -> dict[str, dict[str, Any]]:
    sql = "SELECT * FROM areas"
    params: list[Any] = []
    if project_id is not None:
        sql += " WHERE project_id = ?"
        params.append(project_id)
    rows = conn.execute(sql, params).fetchall()
    areas: dict[str, dict[str, Any]] = {}
    for row in rows:
        d = dict(row)
        d["merge_order"] = _parse_json(d.get("merge_order"), [])
        areas[d["area_id"]] = d
    return areas


def _load_members(conn: sqlite3.Connection) -> dict[str, dict[str, Any]]:
    rows = conn.execute("SELECT * FROM members").fetchall()
    return {row["peer_id"]: dict(row) for row in rows}


def _load_devices(conn: sqlite3.Connection) -> dict[str, dict[str, Any]]:
    if not _table_exists(conn, "devices"):
        return {}
    rows = conn.execute("SELECT host_id, status, last_seen_at FROM devices").fetchall()
    return {row["host_id"]: dict(row) for row in rows}


def _load_latest_evidence(conn: sqlite3.Connection, task_ids: list[str]) -> dict[str, dict[str, Any]]:
    if not task_ids or not _table_exists(conn, "evidence"):
        return {}
    placeholders = ",".join("?" for _ in task_ids)
    rows = conn.execute(
        f"""
        SELECT * FROM evidence
        WHERE task_id IN ({placeholders}) AND valid = 1
        ORDER BY reported_at DESC, received_at DESC
        """,
        task_ids,
    ).fetchall()
    latest: dict[str, dict[str, Any]] = {}
    for row in rows:
        tid = row["task_id"]
        if tid not in latest:
            latest[tid] = dict(row)
    return latest


def _load_audits(conn: sqlite3.Connection, task_ids: list[str]) -> dict[str, list[dict[str, Any]]]:
    if not task_ids or not _table_exists(conn, "task_audit"):
        return {}
    placeholders = ",".join("?" for _ in task_ids)
    rows = conn.execute(
        f"""
        SELECT seq, task_id, at, actor, event, detail
        FROM task_audit
        WHERE task_id IN ({placeholders})
        ORDER BY at ASC, seq ASC
        """,
        task_ids,
    ).fetchall()
    grouped: dict[str, list[dict[str, Any]]] = {tid: [] for tid in task_ids}
    for row in rows:
        d = dict(row)
        d["detail"] = _parse_json(d.get("detail"), {})
        grouped.setdefault(d["task_id"], []).append(d)
    return grouped


def _compute_stack_map(areas: dict[str, dict[str, Any]]) -> dict[str, dict[str, Any]]:
    dependents: dict[str, list[str]] = {aid: [] for aid in areas}
    for aid, area in areas.items():
        for dep in area.get("merge_order") or []:
            if dep in dependents:
                dependents[dep].append(aid)

    def _root_for(aid: str) -> str | None:
        order = areas[aid].get("merge_order") or []
        if order:
            return str(order[0])
        if dependents.get(aid):
            return aid
        return None

    group_totals: dict[str, int] = {}
    for aid, area in areas.items():
        root = _root_for(aid)
        if root is not None:
            pos = len(area.get("merge_order") or []) + 1
            group_totals[root] = max(group_totals.get(root, 1), pos)

    stack_map: dict[str, dict[str, Any]] = {}
    for aid, area in areas.items():
        order = list(area.get("merge_order") or [])
        root = _root_for(aid)
        position = len(order) + 1 if root is not None else 1
        total = group_totals.get(root, 1) if root is not None else 1
        blocked_by = [
            dep
            for dep in order
            if dep in areas and areas[dep].get("branch_state") != "merged"
        ]
        stack_map[aid] = {
            "group_id": root,
            "position": position,
            "total": total,
            "blocked_by_areas": blocked_by,
        }
    return stack_map


def _find_done_at(task: dict[str, Any], audits: list[dict[str, Any]]) -> int:
    for entry in reversed(audits):
        ev = entry.get("event")
        detail = entry.get("detail") if isinstance(entry.get("detail"), dict) else {}
        if ev == "transition" and detail.get("to") == "done":
            return int(entry["at"])
        if ev in ("merged", "done"):
            return int(entry["at"])
    return int(task.get("updated_at") or task.get("created_at") or 0)


def _classify_section(
    task: dict[str, Any],
    area: dict[str, Any],
    merge_danger_door: str | None,
    done_at: int,
    now_ms: int,
) -> str:
    status = task.get("status")
    merge_sha = task.get("merge_sha")
    ci_status = area.get("ci_status")
    mergeable_state = area.get("mergeable_state")
    area_violation = int(area.get("area_violation") or 0)

    if status == "done":
        if merge_sha and (now_ms - done_at) <= SHIPPING_WINDOW_MS:
            return "shipping"
        return "shipped"

    if (
        status == "blocked"
        or area_violation == 1
        or ci_status == "failing"
        or mergeable_state == "dirty"
    ):
        return "failing"

    if status == "verified":
        if merge_danger_door == "one-way":
            return "ready_review"
        if ci_status == "passing" and mergeable_state == "clean" and area_violation == 0:
            return "merge_queue"
        return "ready_review"

    if status == "verifying":
        return "verifying"

    return "agent_working"


def _compute_need_you(
    section: str,
    area_violation: int,
    merge_danger_door: str | None,
) -> tuple[bool, str | None]:
    if area_violation == 1:
        return True, "영역 위반(shared 분리)"
    if section == "failing":
        return True, "CI/검증 실패 — 수정 담당자 없음"
    if section == "ready_review":
        if merge_danger_door == "one-way":
            return True, "one-way 리스크 확인"
        return True, "머지 승인 대기"
    return False, None


def _build_rail_and_activity(
    task: dict[str, Any],
    section: str,
    audits: list[dict[str, Any]],
    done_at: int,
    now_ms: int,
) -> tuple[list[dict[str, Any]], dict[str, Any], int | None]:
    created_at = int(task.get("created_at") or now_ms)
    segments: list[dict[str, Any]] = []

    def _add_seg(kind: str, label: str, start_ms: int, end_ms: int, seg_status: str, forecast: bool) -> None:
        s = int(start_ms)
        e = max(s, int(end_ms))
        segments.append(
            {
                "kind": kind,
                "label": label,
                "start_ms": s,
                "end_ms": e,
                "duration_ms": e - s,
                "status": seg_status,
                "forecast": forecast,
            }
        )

    # Extract key milestone timestamps from task_audit
    work_start: int | None = None
    verify_start: int | None = None
    verified_at: int | None = None
    failed_at: int | None = None

    for entry in audits:
        at = min(int(entry["at"]), now_ms)
        ev = entry.get("event")
        detail = entry.get("detail") if isinstance(entry.get("detail"), dict) else {}
        to_state = detail.get("to")
        if ev == "transition":
            if to_state in ("running", "accepted", "dispatched") and work_start is None:
                work_start = at
            elif to_state == "verifying":
                verify_start = at
            elif to_state == "verified":
                verified_at = at
            elif to_state == "blocked":
                failed_at = at
        elif ev == "evidence_verified" and verified_at is None:
            verified_at = at
        elif ev in ("rework_requested", "area_violation_detected") and failed_at is None:
            failed_at = at

    if work_start is None:
        work_start = min(created_at, now_ms)

    # Actual elapsed segments (forecast=False)
    cursor = work_start
    if verify_start is not None and verify_start >= cursor:
        _add_seg("agent_work", "Agent Work", cursor, verify_start, "done", False)
        cursor = verify_start
    elif verified_at is not None and verified_at >= cursor:
        _add_seg("agent_work", "Agent Work", cursor, verified_at, "done", False)
        cursor = verified_at
    elif failed_at is not None and failed_at >= cursor:
        _add_seg("agent_work", "Agent Work", cursor, failed_at, "done", False)
        cursor = failed_at
    elif section == "agent_working":
        _add_seg("agent_work", "Agent Work", cursor, now_ms, "active", False)
        cursor = now_ms
    elif section in ("shipping", "shipped"):
        end_work = min(done_at, now_ms)
        _add_seg("agent_work", "Agent Work", cursor, end_work, "done", False)
        cursor = end_work

    if verify_start is not None:
        if verified_at is not None and verified_at >= cursor:
            _add_seg("verifying", "Verifying", cursor, verified_at, "done", False)
            cursor = verified_at
        elif failed_at is not None and failed_at >= cursor:
            _add_seg("verifying", "Verifying", cursor, failed_at, "failed", False)
            cursor = failed_at
        elif section == "verifying":
            _add_seg("verifying", "Verifying", cursor, now_ms, "active", False)
            cursor = now_ms

    if verified_at is not None:
        if section in ("shipping", "shipped"):
            end_wait = min(done_at, now_ms)
            if end_wait > cursor:
                _add_seg("ready_wait", "Ready Wait", cursor, end_wait, "done", False)
                cursor = end_wait
        elif section == "merge_queue":
            _add_seg("merge_queue", "Merge Queue", cursor, now_ms, "active", False)
            cursor = now_ms
        elif section == "ready_review":
            _add_seg("ready_wait", "Ready Wait", cursor, now_ms, "active", False)
            cursor = now_ms

    if section == "failing":
        fail_start = failed_at if (failed_at is not None and failed_at >= cursor) else cursor
        if fail_start > cursor:
            _add_seg("agent_work", "Agent Work", cursor, fail_start, "done", False)
            cursor = fail_start
        _add_seg("failed", "Failed", cursor, now_ms, "failed", False)
        cursor = now_ms
    elif section == "shipping":
        deploy_start = min(done_at, now_ms)
        _add_seg("deploying", "Deploying", deploy_start, now_ms, "active", False)
        cursor = now_ms
    elif section == "shipped":
        deploy_start = min(done_at, now_ms)
        deploy_end = min(deploy_start + 15 * MIN_MS, now_ms)
        _add_seg("deploying", "Deployed", deploy_start, deploy_end, "done", False)
        cursor = deploy_end

    if not segments:
        _add_seg("agent_work", "Agent Work", work_start, now_ms, "active", False)
        cursor = now_ms

    # Forecast segments after `now_ms` (forecast=True)
    forecast_cursor = max(cursor, now_ms)
    forecast_live_in_min: int | None = None

    if section == "agent_working":
        for kind, label, mins in (
            ("agent_work", "Est. Agent Work", 15),
            ("checks", "Est. PR Checks", 5),
            ("verifying", "Est. Verifying", 5),
            ("merge_queue", "Est. Merge Queue", 8),
            ("build_deploy", "Est. Build & Deploy", 15),
        ):
            nxt = forecast_cursor + mins * MIN_MS
            _add_seg(kind, label, forecast_cursor, nxt, "pending", True)
            forecast_cursor = nxt
    elif section == "verifying":
        for kind, label, mins in (
            ("verifying", "Est. Verifying", 5),
            ("merge_queue", "Est. Merge Queue", 8),
            ("build_deploy", "Est. Build & Deploy", 15),
        ):
            nxt = forecast_cursor + mins * MIN_MS
            _add_seg(kind, label, forecast_cursor, nxt, "pending", True)
            forecast_cursor = nxt
    elif section == "ready_review":
        for kind, label, mins in (
            ("ready_wait", "Est. Review", 10),
            ("merge_queue", "Est. Merge Queue", 8),
            ("build_deploy", "Est. Build & Deploy", 15),
        ):
            nxt = forecast_cursor + mins * MIN_MS
            _add_seg(kind, label, forecast_cursor, nxt, "pending", True)
            forecast_cursor = nxt
    elif section == "merge_queue":
        for kind, label, mins in (
            ("merge_queue", "Est. Merge Queue", 8),
            ("build_deploy", "Est. Build & Deploy", 15),
        ):
            nxt = forecast_cursor + mins * MIN_MS
            _add_seg(kind, label, forecast_cursor, nxt, "pending", True)
            forecast_cursor = nxt
    elif section == "shipping":
        remaining_ms = max(MIN_MS, min(15 * MIN_MS, SHIPPING_WINDOW_MS - max(0, now_ms - done_at)))
        nxt = forecast_cursor + remaining_ms
        _add_seg("build_deploy", "Est. Deploy Complete", forecast_cursor, nxt, "active", True)
        forecast_cursor = nxt

    if section not in ("failing", "shipped") and forecast_cursor > now_ms:
        forecast_live_in_min = max(1, round((forecast_cursor - now_ms) / MIN_MS))

    is_active = section == "agent_working" or task.get("status") in ("running", "accepted", "dispatched")
    act_end = now_ms if is_active else int(task.get("last_heartbeat") or (audits[-1]["at"] if audits else work_start))
    act_end = max(work_start, min(act_end, now_ms))
    last_event = audits[-1]["event"] if audits else None

    activity = {
        "start_ms": work_start,
        "end_ms": act_end,
        "active": bool(is_active),
        "last_event": last_event,
    }
    return segments, activity, forecast_live_in_min


def _build_path_to_production(
    task: dict[str, Any],
    area: dict[str, Any],
    section: str,
    merge_danger_door: str | None,
    audits: list[dict[str, Any]],
    done_at: int,
) -> list[dict[str, Any]]:
    status = task.get("status")
    pr_number = task.get("pr_number")
    ci_status = area.get("ci_status")
    mergeable_state = area.get("mergeable_state")
    area_violation = int(area.get("area_violation") or 0)

    # Timestamps lookup
    work_at = task.get("created_at")
    verify_at = None
    verified_at = None
    for entry in audits:
        ev = entry.get("event")
        detail = entry.get("detail") if isinstance(entry.get("detail"), dict) else {}
        to_state = detail.get("to")
        if ev == "transition":
            if to_state in ("running", "accepted", "dispatched") and work_at is None:
                work_at = entry["at"]
            elif to_state == "verifying":
                verify_at = entry["at"]
            elif to_state == "verified":
                verified_at = entry["at"]
        elif ev == "evidence_verified" and verified_at is None:
            verified_at = entry["at"]

    # 1. agent_exec
    if status in ("verifying", "verified", "done") or (status == "blocked" and pr_number is not None):
        s1 = "done"
    elif status in ("running", "accepted", "dispatched"):
        s1 = "active"
    elif status == "blocked":
        s1 = "failed"
    else:
        s1 = "pending"

    # 2. pr_checks
    if ci_status == "failing" or mergeable_state == "dirty" or area_violation == 1:
        s2 = "failed"
    elif ci_status == "passing" and mergeable_state == "clean" and area_violation == 0:
        s2 = "done"
    elif status == "verifying" or ci_status == "pending":
        s2 = "active"
    else:
        s2 = "pending"

    # 3. verifier_pass
    if status in ("verified", "done"):
        s3 = "done"
    elif status == "blocked":
        s3 = "failed"
    elif status == "verifying":
        s3 = "active"
    else:
        s3 = "pending"

    # 4. human_review
    if section in ("merge_queue", "shipping", "shipped"):
        s4 = "done"
    elif section == "ready_review":
        s4 = "active"
    elif section == "failing" and status == "blocked":
        s4 = "failed"
    else:
        s4 = "pending"

    # 5. merge_train
    if section in ("shipping", "shipped"):
        s5 = "done"
    elif section == "merge_queue":
        s5 = "active"
    else:
        s5 = "pending"

    # 6. live_deploy
    if section == "shipped":
        s6 = "done"
    elif section == "shipping":
        s6 = "active"
    else:
        s6 = "pending"

    states = [
        (s1, work_at, f"branch={task.get('branch') or area.get('branch')}"),
        (s2, area.get("last_synced_at"), f"ci={ci_status or 'unknown'}, mergeable={mergeable_state or 'unknown'}"),
        (s3, verified_at or verify_at, f"door={merge_danger_door or 'unknown'}"),
        (s4, verified_at, "one-way risk check" if merge_danger_door == "one-way" else "approval"),
        (s5, done_at if section in ("shipping", "shipped") else None, f"pr=#{pr_number}" if pr_number else "no pr"),
        (s6, done_at if section in ("shipping", "shipped") else None, f"sha={task.get('merge_sha') or '-'}"),
    ]

    steps: list[dict[str, Any]] = []
    for idx, (step_key, label) in enumerate(_STEP_DEFS):
        st, at_ms, detail = states[idx]
        steps.append(
            {
                "step": step_key,
                "label": label,
                "state": st,
                "at_ms": at_ms,
                "duration_ms": None,
                "detail": detail,
            }
        )
    return steps


def _compute_time_breakdown_pct(items: list[dict[str, Any]]) -> dict[str, int]:
    totals = {b: 0 for b in _TIME_BUCKETS}
    for item in items:
        for seg in item.get("rail") or []:
            if seg.get("forecast"):
                continue
            bucket = _KIND_TO_BUCKET.get(seg.get("kind", ""))
            if bucket:
                totals[bucket] += max(0, int(seg.get("duration_ms") or 0))

    grand_total = sum(totals.values())
    if grand_total <= 0:
        return {b: 0 for b in _TIME_BUCKETS}

    raw = {b: (totals[b] * 100.0) / grand_total for b in _TIME_BUCKETS}
    floored = {b: int(raw[b]) for b in _TIME_BUCKETS}
    remainder = 100 - sum(floored.values())
    if remainder > 0:
        order = sorted(_TIME_BUCKETS, key=lambda b: raw[b] - floored[b], reverse=True)
        for b in order[:remainder]:
            floored[b] += 1
    return floored


def build_inflight_board(
    conn: sqlite3.Connection,
    project_id: str | None = None,
    now: int | None = None,
) -> dict[str, Any]:
    """Build deterministic inflight PR/deployment timeline board from SQLite state."""
    current_ms = int(now) if now is not None else _db_now_ms()

    sql = """
        SELECT * FROM tasks
        WHERE (pr_number IS NOT NULL OR status IN ('running', 'verifying', 'blocked'))
    """
    params: list[Any] = []
    if project_id is not None:
        sql += " AND project_id = ?"
        params.append(project_id)
    sql += " ORDER BY sort_order ASC, created_at ASC"

    task_rows = [dict(r) for r in conn.execute(sql, params).fetchall()]
    task_ids = [t["task_id"] for t in task_rows]

    areas = _load_areas(conn, project_id)
    members = _load_members(conn)
    devices = _load_devices(conn)
    latest_evidence = _load_latest_evidence(conn, task_ids)
    audits_by_task = _load_audits(conn, task_ids)
    stack_map = _compute_stack_map(areas)

    section_buckets: dict[str, list[dict[str, Any]]] = {key: [] for key, _ in INFLIGHT_SECTIONS}
    all_items: list[dict[str, Any]] = []

    for task in task_rows:
        tid = task["task_id"]
        aid = task["area_id"]
        area = areas.get(aid, {})
        audits = audits_by_task.get(tid, [])
        ev = latest_evidence.get(tid)
        merge_danger_door = ev.get("merge_danger_door") if ev else None
        done_at = _find_done_at(task, audits)

        section = _classify_section(task, area, merge_danger_door, done_at, current_ms)
        area_violation = int(area.get("area_violation") or 0)
        need_you, need_you_reason = _compute_need_you(section, area_violation, merge_danger_door)
        rail, agent_activity, forecast_live_in_min = _build_rail_and_activity(
            task, section, audits, done_at, current_ms
        )
        path_to_production = _build_path_to_production(
            task, area, section, merge_danger_door, audits, done_at
        )

        assignee_id = task.get("assignee_id")
        member = members.get(assignee_id) if assignee_id else None
        dev = devices.get(member["host_id"]) if member and member.get("host_id") else None
        pres_info = _task_device_presence_info(
            task.get("status"),
            assignee_id,
            dev.get("last_seen_at") if dev else None,
            dev.get("status") if dev else None,
            current_ms,
        )
        device_silent = pres_info["device_silent"]
        device_silent_minutes = pres_info["device_silent_minutes"]
        assignee = {
            "peer_id": member["peer_id"] if member else assignee_id,
            "display_name": member["display_name"] if member else None,
            "host_id": member["host_id"] if member else None,
            "active_now": bool(
                member
                and member.get("active")
                and task.get("status") in ("running", "accepted", "dispatched")
                and not device_silent
            ),
        }

        recent_events = [
            {
                "seq": e["seq"],
                "at": e["at"],
                "actor": e["actor"],
                "event": e["event"],
                "detail": e["detail"],
            }
            for e in audits[-5:][::-1]
        ]

        item = {
            "id": tid,
            "project_id": task["project_id"],
            "pr_number": task.get("pr_number"),
            "title": task["title"],
            "branch": task.get("branch") or area.get("branch"),
            "area_id": aid,
            "area_name": area.get("name", aid),
            "section": section,
            "assignee": assignee,
            "stack": stack_map.get(
                aid,
                {"group_id": None, "position": 1, "total": 1, "blocked_by_areas": []},
            ),
            "ci_status": area.get("ci_status"),
            "mergeable_state": area.get("mergeable_state"),
            "area_violation": area_violation,
            "merge_danger_door": merge_danger_door,
            "device_presence": pres_info["device_presence"],
            "device_silent": device_silent,
            "device_silent_minutes": device_silent_minutes,
            "maybe_stuck": pres_info["maybe_stuck"],
            "stuck_reason": pres_info["stuck_reason"],
            "reworks": int(task.get("reworks") or 0),
            "attempt": int(task.get("attempt") or 0),
            "need_you": need_you,
            "need_you_reason": need_you_reason,
            "rail": rail,
            "agent_activity": agent_activity,
            "forecast_live_in_min": forecast_live_in_min,
            "path_to_production": path_to_production,
            "recent_events": recent_events,
        }
        section_buckets[section].append(item)
        all_items.append(item)

    need_you_items = [it for it in all_items if it["need_you"]]
    breakdown = {
        "to_approve": sum(1 for it in need_you_items if it["need_you_reason"] == "머지 승인 대기"),
        "review_risk": sum(1 for it in need_you_items if it["need_you_reason"] == "one-way 리스크 확인"),
        "failing": sum(
            1
            for it in need_you_items
            if it["need_you_reason"] in ("영역 위반(shared 분리)", "CI/검증 실패 — 수정 담당자 없음")
        ),
    }

    live_candidates = [it for it in all_items if it["forecast_live_in_min"] is not None]
    next_live = None
    if live_candidates:
        best = min(live_candidates, key=lambda it: (it["forecast_live_in_min"], it["id"]))
        next_live = {
            "task_id": best["id"],
            "pr_number": best["pr_number"],
            "title": best["title"],
            "live_in_min": best["forecast_live_in_min"],
        }

    all_starts = [seg["start_ms"] for it in all_items for seg in it["rail"]]
    all_ends = [seg["end_ms"] for it in all_items for seg in it["rail"]]
    min_ms = min(all_starts) if all_starts else current_ms - 60 * MIN_MS
    max_ms = max(all_ends) if all_ends else current_ms + 60 * MIN_MS

    summary = {
        "need_you_count": len(need_you_items),
        "need_you_breakdown": breakdown,
        "next_live": next_live,
        "landed_count": len(section_buckets["shipping"]) + len(section_buckets["shipped"]),
        "time_breakdown_pct": _compute_time_breakdown_pct(all_items),
        "now_ms": current_ms,
        "range": {"min_ms": min_ms, "max_ms": max_ms},
    }

    sections = [
        {
            "key": key,
            "label": label,
            "count": len(section_buckets[key]),
            "items": section_buckets[key],
        }
        for key, label in INFLIGHT_SECTIONS
    ]

    return {
        "summary": summary,
        "sections": sections,
    }
