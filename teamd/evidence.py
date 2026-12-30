"""Evidence ingestion, 6-point verification, and atomic disk persistence."""

from __future__ import annotations

import hashlib
import json
import os
import re
import sqlite3
from pathlib import Path
from typing import Any

from .db import (
    ConflictError,
    downgrade_target_head_stage,
    lease_after_status_change,
    new_id,
    now_ms,
    transaction,
)
from .state_machine import TERMINAL_STATES

KNOWN_MODEL_FAMILIES = (
    "claude",
    "gemini",
    "gpt",
    "glm",
    "deepseek",
    "qwen",
    "llama",
    "mistral",
    "grok",
)
VALID_DECISIONS = frozenset({"pass", "rework", "fail", "human"})
VALID_DOORS = frozenset({"one-way", "two-way"})
MAX_REWORKS_BEFORE_BLOCK = 2
MIN_HEAD_PREFIX_LEN = 7
MAX_BLAST_RADIUS_LEN = 500


class EvidenceAuthError(PermissionError):
    """Raised when device token authentication or host binding fails."""

    def __init__(self, message: str, *, status_code: int = 401) -> None:
        super().__init__(message)
        self.status_code = status_code


def hash_token(raw_token: str) -> str:
    """Return the lowercase SHA-256 hex digest of a raw device token."""
    return hashlib.sha256(raw_token.encode("utf-8")).hexdigest()


def authenticate_device(conn: sqlite3.Connection, bearer_token: str) -> dict[str, Any] | None:
    """Look up an active device matching the given raw bearer token."""
    if not isinstance(bearer_token, str) or not bearer_token:
        return None
    token_digest = hash_token(bearer_token)
    row = conn.execute(
        """
        SELECT * FROM devices
        WHERE token_hash = ? AND status = 'active'
        LIMIT 1
        """,
        (token_digest,),
    ).fetchone()
    return dict(row) if row is not None else None


def normalize_model_family(model: str | None) -> str | None:
    """Normalize a model identifier into its model family (matches dgate verdict.rs:474)."""
    if model is None:
        return None
    cleaned = model.strip().lower()
    if not cleaned:
        return None

    for family in KNOWN_MODEL_FAMILIES:
        if family in cleaned:
            return family

    if "devin" in cleaned or "swe-" in cleaned or cleaned == "swe":
        return "swe"

    last_segment = cleaned.rsplit("/", 1)[-1]
    token = re.split(r"[-_:.]", last_segment)[0]
    return token or last_segment


def heads_match(doc_head: str | None, expected_head: str | None) -> bool:
    """Compare two git commit SHAs allowing full match or >=7-char prefix match."""
    if not doc_head or not expected_head:
        return False
    a = doc_head.strip().lower()
    b = expected_head.strip().lower()
    if not a or not b:
        return False
    if a == b:
        return True
    return min(len(a), len(b)) >= MIN_HEAD_PREFIX_LEN and (
        a.startswith(b) or b.startswith(a)
    )


def _canonical_verdict_sha256(verdict: dict[str, Any]) -> str:
    encoded = json.dumps(
        verdict,
        sort_keys=True,
        ensure_ascii=False,
        separators=(",", ":"),
    ).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def _write_payload_atomic(
    evidence_dir: str | Path,
    task_id: str,
    evidence_id: str,
    payload: dict[str, Any],
) -> str:
    """Write raw evidence JSON atomically (write -> flush -> fsync -> replace)."""
    task_dir = Path(evidence_dir) / task_id
    task_dir.mkdir(parents=True, exist_ok=True)
    target_path = task_dir / f"{evidence_id}.json"
    tmp_path = task_dir / f".{evidence_id}.{os.getpid()}.tmp"
    serialized = json.dumps(payload, ensure_ascii=False, indent=2)
    with open(tmp_path, "w", encoding="utf-8") as fh:
        fh.write(serialized)
        fh.flush()
        os.fsync(fh.fileno())
    os.replace(tmp_path, target_path)
    return str(target_path)


def _validate_merge_danger(verdict: dict[str, Any]) -> tuple[bool, str | None, str | None]:
    """Validate strict merge_danger contract. Returns (ok, door, blast_radius)."""
    md = verdict.get("merge_danger")
    if not isinstance(md, dict):
        return False, None, None
    door = md.get("door")
    blast_radius = md.get("blast_radius")
    if door not in VALID_DOORS:
        return False, door if isinstance(door, str) else None, None
    if not isinstance(blast_radius, str):
        return False, door, None
    stripped = blast_radius.strip()
    if not (1 <= len(stripped) <= MAX_BLAST_RADIUS_LEN):
        return False, door, stripped[:MAX_BLAST_RADIUS_LEN] if stripped else None
    return True, door, stripped


def _open_auto_thread(
    conn: sqlite3.Connection,
    *,
    task: sqlite3.Row,
    kind: str,
    severity: str,
    title: str,
    body: str,
    evidence_id: str,
    actor: str,
    ts: int,
) -> str:
    """Create an automated risk/blocker thread (deduplicating open blockers per task)."""
    if kind == "blocker":
        existing = conn.execute(
            """
            SELECT thread_id FROM threads
            WHERE task_id = ?
              AND kind = 'blocker'
              AND status IN ('open', 'needs_human')
            LIMIT 1
            """,
            (task["task_id"],),
        ).fetchone()
        if existing is not None:
            thread_id = existing["thread_id"]
            conn.execute(
                """
                INSERT INTO thread_comments (
                    comment_id, thread_id, author, body, mentions, evidence_ref, created_at
                ) VALUES (?, ?, ?, ?, '[]', ?, ?)
                """,
                (new_id("CMT-"), thread_id, actor, body, evidence_id, ts),
            )
            conn.execute(
                "UPDATE threads SET updated_at = ? WHERE thread_id = ?",
                (ts, thread_id),
            )
            return thread_id

    thread_id = new_id("THR-")
    conn.execute(
        """
        INSERT INTO threads (
            thread_id, project_id, area_id, related_areas, milestone_id,
            task_id, kind, severity, status, title, created_by,
            created_at, updated_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'needs_human', ?, 'teamd', ?, ?)
        """,
        (
            thread_id,
            task["project_id"],
            task["area_id"],
            json.dumps([task["area_id"]], ensure_ascii=False),
            task["milestone_id"],
            task["task_id"],
            kind,
            severity,
            title,
            ts,
            ts,
        ),
    )
    conn.execute(
        """
        INSERT INTO thread_comments (
            comment_id, thread_id, author, body, mentions, evidence_ref, created_at
        ) VALUES (?, ?, ?, ?, '[]', ?, ?)
        """,
        (new_id("CMT-"), thread_id, actor, body, evidence_id, ts),
    )
    return thread_id


def _format_findings(verdict: dict[str, Any]) -> str:
    """Build a human-readable summary of verdict reason and findings."""
    parts: list[str] = []
    reason = verdict.get("reason")
    if isinstance(reason, str) and reason.strip():
        parts.append(reason.strip())
    findings = verdict.get("findings")
    if isinstance(findings, list) and findings:
        rendered = []
        for item in findings:
            if isinstance(item, dict):
                rendered.append(json.dumps(item, ensure_ascii=False))
            else:
                rendered.append(str(item))
        parts.append("Findings: " + "; ".join(rendered))
    return "\n".join(parts) if parts else "Automated verification triggered human review."


def ingest_evidence(
    conn: sqlite3.Connection,
    payload: dict[str, Any],
    *,
    bearer_token: str,
    evidence_dir: str | Path,
    require_cross_device: bool = False,
    now: int | None = None,
) -> dict[str, Any]:
    """Authenticate, persist, verify (6-point rules), and commit an evidence bundle."""
    # 0) Device token authentication & host_id binding
    device = authenticate_device(conn, bearer_token)
    if device is None:
        raise EvidenceAuthError("Invalid or revoked device token.", status_code=401)

    payload_host_id = payload.get("reporter_host_id")
    if payload_host_id is not None and payload_host_id != device["host_id"]:
        raise EvidenceAuthError(
            f"reporter_host_id mismatch: expected {device['host_id']}, got {payload_host_id}",
            status_code=403,
        )
    reporter_host_id = str(device["host_id"])

    ts = now if now is not None else now_ms()
    task_id = str(payload.get("task_id") or "").strip()
    if not task_id:
        raise ValueError("task_id is required.")

    verdict_raw = payload.get("verdict")
    verdict: dict[str, Any] = verdict_raw if isinstance(verdict_raw, dict) else {}

    fork_id = str(verdict.get("fork_id") or payload.get("fork_id") or "")
    fork_status = str(payload.get("fork_status") or "ok")
    target_head = str(
        verdict.get("target_head")
        or payload.get("target_head")
        or payload.get("head")
        or ""
    )
    decision = str(verdict.get("decision") or "").strip()
    producer_model = (
        str(verdict["producer_model"]).strip() or None
        if verdict.get("producer_model") is not None
        else None
    )
    assignee_model = None
    for candidate in (
        payload.get("assignee_model"),
        verdict.get("assignee_model"),
        payload.get("coder_model"),
        verdict.get("coder_model"),
    ):
        if isinstance(candidate, str) and candidate.strip():
            assignee_model = candidate.strip()
            break
    reporter_peer_id = str(payload.get("reporter_peer_id") or reporter_host_id)
    reported_at = int(payload.get("reported_at") or ts)

    verdict_sha256 = _canonical_verdict_sha256(verdict)
    idempotency_key = str(
        payload.get("idempotency_key")
        or f"{fork_id}:{target_head}:{verdict_sha256}"
    )
    is_taken = conn.execute(
        "SELECT 1 FROM evidence WHERE idempotency_key = ? AND task_id != ?",
        (idempotency_key, task_id),
    ).fetchone()
    if is_taken:
        # Two tasks can share a commit and a verdict; each still needs its own evidence.
        idempotency_key = f"{task_id}:{idempotency_key}"

    # Idempotency check (return cached result with zero duplicate audit/writes)
    existing_ev = conn.execute(
        """
        SELECT evidence_id, task_id, valid, reject_reason
        FROM evidence
        WHERE idempotency_key = ?
        LIMIT 1
        """,
        (idempotency_key,),
    ).fetchone()
    if existing_ev is not None:
        task_row = conn.execute(
            "SELECT status FROM tasks WHERE task_id = ?",
            (existing_ev["task_id"],),
        ).fetchone()
        return {
            "ok": True,
            "idempotent": True,
            "evidence_id": existing_ev["evidence_id"],
            "task_id": existing_ev["task_id"],
            "task_status": task_row["status"] if task_row is not None else None,
            "valid": bool(existing_ev["valid"]),
            "reject_reason": existing_ev["reject_reason"],
        }

    # 1) Task existence check
    task = conn.execute(
        "SELECT * FROM tasks WHERE task_id = ?",
        (task_id,),
    ).fetchone()
    if task is None:
        raise LookupError(f"Task not found: {task_id}")

    # 1b) Independent-verifier check on passing verdicts for active, matching-fork tasks
    # (late evidence for an old fork or closed task is archived as invalid below without mutating state)
    fork_mismatch = bool(task["fork_id"]) and fork_id != task["fork_id"]
    if decision == "pass" and not fork_mismatch and task["status"] not in TERMINAL_STATES:
        created_by = str(task["created_by"] or "")
        handover_row = conn.execute(
            """
            SELECT actor FROM task_audit
            WHERE task_id = ? AND event = 'transition'
              AND json_extract(detail, '$.to') = 'verifying'
            ORDER BY seq DESC LIMIT 1
            """,
            (task_id,),
        ).fetchone()
        claimed_host = None
        if str(task["status"] or "") not in ("queued", "requeued"):
            claim_row = conn.execute(
                """
                SELECT event, json_extract(detail, '$.host_id') AS host_id FROM task_audit
                WHERE task_id = ?
                  AND (event IN (
                           'requeued', 'lease_expired', 'dispatched', 'assigned',
                           'unshared_requeued', 'person_removed_requeued',
                           'released', 'unassigned'
                       )
                       OR json_extract(detail, '$.to') IN ('queued', 'requeued')
                       OR (event = 'heartbeat' AND json_extract(detail, '$.phase') = 'claimed'))
                ORDER BY seq DESC LIMIT 1
                """,
                (task_id,),
            ).fetchone()
            if claim_row is not None and claim_row["event"] == "heartbeat":
                claimed_host = claim_row["host_id"]
        worker_hosts = {h for h in (claimed_host,) if h}
        prior_worker_row = conn.execute(
            """
            SELECT 1 FROM task_audit
            WHERE task_id = ?
              AND event = 'heartbeat'
              AND json_extract(detail, '$.phase') = 'claimed'
              AND json_extract(detail, '$.host_id') = ?
            LIMIT 1
            """,
            (task_id, reporter_host_id),
        ).fetchone()
        is_handover_actor = (
            handover_row is not None and handover_row["actor"] == reporter_host_id
        )
        is_self = (
            reporter_host_id in worker_hosts
            or is_handover_actor
            or (
                not worker_hosts
                and (prior_worker_row is not None or reporter_host_id == created_by)
            )
        )
        if is_self:
            raise ConflictError(
                f"You did the work of task {task_id}, so you cannot pass it yourself. "
                "Set it to `verifying` and leave it there; another agent checks it."
            )
        if not worker_hosts and str(task["status"] or "") != "verifying":
            raise ConflictError(
                f"Task {task_id} has no recorded worker yet ({task['status']}). "
                "Claim it or move it to `verifying` before submitting a passing check."
            )
        if not assignee_model:
            raise ValueError(
                f"Say in coder_model which model did the work of task {task_id}. "
                "It has to be a different model than yours."
            )

    evidence_id = new_id("EV-")
    payload_path = _write_payload_atomic(evidence_dir, task_id, evidence_id, payload)

    # 2) Task & commit binding: late evidence (old fork or closed task) must not mutate task
    fork_mismatch = bool(task["fork_id"]) and fork_id != task["fork_id"]
    if fork_mismatch or task["status"] in TERMINAL_STATES:
        with transaction(conn):
            conn.execute(
                """
                INSERT INTO evidence (
                    evidence_id, idempotency_key, task_id, fork_id, fork_status,
                    target_head, decision, producer_model, merge_danger_door,
                    merge_danger_rad, reporter_host_id, reporter_peer_id,
                    verdict_sha256, payload_path, valid, reject_reason,
                    reported_at, received_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, 'late_evidence', ?, ?)
                """,
                (
                    evidence_id,
                    idempotency_key,
                    task_id,
                    fork_id,
                    fork_status,
                    target_head,
                    decision,
                    producer_model,
                    None,
                    None,
                    reporter_host_id,
                    reporter_peer_id,
                    verdict_sha256,
                    payload_path,
                    reported_at,
                    ts,
                ),
            )
            conn.execute(
                """
                INSERT INTO task_audit (task_id, at, actor, event, detail)
                VALUES (?, ?, ?, 'late_evidence', ?)
                """,
                (
                    task_id,
                    ts,
                    reporter_peer_id,
                    json.dumps(
                        {
                            "evidence_id": evidence_id,
                            "expected_fork_id": task["fork_id"],
                            "got_fork_id": fork_id,
                            "task_status": task["status"],
                        },
                        ensure_ascii=False,
                    ),
                ),
            )
        return {
            "ok": False,
            "idempotent": False,
            "late": True,
            "evidence_id": evidence_id,
            "task_id": task_id,
            "task_status": task["status"],
            "valid": False,
            "reject_reason": "late_evidence",
            "payload_path": payload_path,
        }

    # Evaluate remaining verification rules (Rules 2b, 3, 4, 5)
    md_ok, md_door, md_rad = _validate_merge_danger(verdict)
    reject_reason: str | None = None

    if task["target_head"] and not heads_match(target_head, task["target_head"]):
        reject_reason = "target_head_mismatch"
    elif not md_ok:
        reject_reason = "missing_or_invalid_merge_danger"
    else:
        producer_family = normalize_model_family(producer_model)
        assignee_family = normalize_model_family(
            str(assignee_model) if assignee_model is not None else None
        )
        if not producer_family:
            reject_reason = "missing_producer_model"
        elif assignee_family is not None and producer_family == assignee_family:
            reject_reason = "same_model_family"
        elif require_cross_device and task["assignee_id"]:
            assignee_row = conn.execute(
                "SELECT host_id FROM members WHERE peer_id = ?",
                (task["assignee_id"],),
            ).fetchone()
            if (
                assignee_row is not None
                and reporter_host_id == assignee_row["host_id"]
            ):
                reject_reason = "same_device_verifier"

    if reject_reason is None and decision not in VALID_DECISIONS:
        reject_reason = "invalid_decision"

    if reject_reason is None and decision == "pass":
        cmds = verdict.get("checked_commands")
        arts = verdict.get("artifacts")
        if (
            not isinstance(cmds, list)
            or len(cmds) == 0
            or not isinstance(arts, list)
            or len(arts) == 0
        ):
            reject_reason = "missing_pass_evidence"

    # Determine state transition, audit event, and auto-threads
    valid = 1 if reject_reason is None else 0
    new_status = task["status"]
    new_reworks = int(task["reworks"])
    audit_event = "evidence_rejected"
    audit_detail: dict[str, Any] = {
        "evidence_id": evidence_id,
        "decision": decision,
        "from": task["status"],
    }
    thread_spec: dict[str, Any] | None = None

    soft_target_head_mismatch = (
        reject_reason == "target_head_mismatch"
        and decision == "pass"
        and task["status"] == "verifying"
        and task["target_head_source"] != "human"
    )
    mismatch_message: str | None = None

    if not valid:
        if soft_target_head_mismatch:
            expected_head = str(task["target_head"])
            got_head = target_head.strip() or "(없음)"
            mismatch_message = (
                f"넘긴 커밋은 {expected_head}인데 {got_head}를 확인했어요. "
                f"{expected_head}를 확인하거나, 맡은 에이전트에게 새 커밋을 target_head로 알려 달라고 하세요."
            )
            new_status = task["status"]
            audit_event = "evidence_rejected"
            audit_detail["to"] = task["status"]
            audit_detail["reason"] = reject_reason
            audit_detail["expected_target_head"] = expected_head
            audit_detail["got_target_head"] = target_head
            thread_spec = None
        else:
            new_status = "blocked"
            audit_event = "evidence_rejected"
            audit_detail["to"] = "blocked"
            audit_detail["reason"] = reject_reason
            thread_spec = {
                "kind": "blocker",
                "severity": "critical",
                "title": f"[evidence_rejected:{reject_reason}] {task['title']}",
                "body": f"증거 검증 거부({reject_reason}). {_format_findings(verdict)}",
            }
    elif decision == "pass":
        new_status = "verified"
        audit_event = "evidence_verified"
        audit_detail["to"] = "verified"
        audit_detail["door"] = md_door
        if md_door == "one-way":
            thread_spec = {
                "kind": "risk",
                "severity": "warn",
                "title": f"[one-way] {task['title']}",
                "body": f"one-way 변경 확인 필요: {md_rad}",
            }
    elif decision == "rework":
        new_reworks += 1
        audit_event = "rework"
        audit_detail["reworks"] = new_reworks
        if new_reworks >= MAX_REWORKS_BEFORE_BLOCK:
            new_status = "blocked"
            audit_detail["to"] = "blocked"
            thread_spec = {
                "kind": "blocker",
                "severity": "critical",
                "title": f"[rework>={MAX_REWORKS_BEFORE_BLOCK}] {task['title']}",
                "body": f"재작업 {new_reworks}회 도달로 차단됨.\n{_format_findings(verdict)}",
            }
        else:
            new_status = "running"
            audit_detail["to"] = "running"
    else:  # decision in ('fail', 'human')
        new_status = "blocked"
        audit_event = "evidence_blocked"
        audit_detail["to"] = "blocked"
        thread_spec = {
            "kind": "blocker",
            "severity": "critical",
            "title": f"[{decision}] {task['title']}",
            "body": _format_findings(verdict),
        }

    auto_thread_id: str | None = None
    new_lease = lease_after_status_change(
        task["status"], new_status, task["lease_until"], ts
    )
    new_head_stage = downgrade_target_head_stage(
        task["status"],
        new_status,
        task["target_head_stage"],
        task["target_head_source"],
    )

    # 6) Single atomic SQLite transaction
    with transaction(conn):
        conn.execute(
            """
            INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status,
                target_head, decision, producer_model, merge_danger_door,
                merge_danger_rad, reporter_host_id, reporter_peer_id,
                verdict_sha256, payload_path, valid, reject_reason,
                reported_at, received_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            (
                evidence_id,
                idempotency_key,
                task_id,
                fork_id,
                fork_status,
                target_head,
                decision,
                producer_model,
                md_door,
                md_rad,
                reporter_host_id,
                reporter_peer_id,
                verdict_sha256,
                payload_path,
                valid,
                reject_reason,
                reported_at,
                ts,
            ),
        )
        if not soft_target_head_mismatch:
            conn.execute(
                """
                UPDATE tasks
                SET status = ?,
                    reworks = ?,
                    lease_until = ?,
                    target_head_stage = ?,
                    last_progress_at = ?,
                    version = version + 1,
                    updated_at = ?
                WHERE task_id = ?
                """,
                (new_status, new_reworks, new_lease, new_head_stage, ts, ts, task_id),
            )
        conn.execute(
            """
            INSERT INTO task_audit (task_id, at, actor, event, detail)
            VALUES (?, ?, ?, ?, ?)
            """,
            (
                task_id,
                ts,
                reporter_peer_id,
                audit_event,
                json.dumps(audit_detail, ensure_ascii=False),
            ),
        )
        if thread_spec is not None:
            auto_thread_id = _open_auto_thread(
                conn,
                task=task,
                kind=thread_spec["kind"],
                severity=thread_spec["severity"],
                title=thread_spec["title"],
                body=thread_spec["body"],
                evidence_id=evidence_id,
                actor="teamd",
                ts=ts,
            )

    result: dict[str, Any] = {
        "ok": bool(valid),
        "idempotent": False,
        "late": False,
        "evidence_id": evidence_id,
        "task_id": task_id,
        "task_status": new_status,
        "valid": bool(valid),
        "reject_reason": reject_reason,
        "payload_path": payload_path,
        "auto_thread_id": auto_thread_id,
        "reworks": new_reworks,
    }
    if mismatch_message is not None:
        result["message"] = mismatch_message
    return result


def list_task_evidence(conn: sqlite3.Connection, task_id: str) -> list[dict[str, Any]]:
    """Return all submitted evidence records for a given task, newest first."""
    rows = conn.execute(
        """
        SELECT * FROM evidence
        WHERE task_id = ?
        ORDER BY received_at DESC, evidence_id DESC
        """,
        (task_id,),
    ).fetchall()
    result: list[dict[str, Any]] = []
    for row in rows:
        item = dict(row)
        item["valid"] = bool(item["valid"])
        result.append(item)
    return result
