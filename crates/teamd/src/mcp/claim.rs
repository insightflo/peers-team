//! Taking work over MCP: which tasks an agent may take, and what taking one records.
//!
//! A zero-install agent has no reporter and no broker peer, so its device token is its
//! only identity. The hub turns that device into a team member, which lets the board
//! show who is working and keeps two agents from working on the same task.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use teamd_core::db::{self, DbError};
use teamd_core::evidence::{self, EvidenceError};
use teamd_core::{completion, state_machine};

/// Statuses that mean "I am taking this on", as opposed to reporting progress.
const CLAIM_STATUSES: &[&str] = &["dispatched", "accepted", "running"];
/// Heartbeat phase that marks a claim in the audit log.
const CLAIM_PHASE: &str = "claimed";
/// Heartbeat `via` marker for unauthenticated MCP calls (e.g. recording `fork_id` only).
pub(crate) const UNAUTHENTICATED_HEARTBEAT_VIA: &str = "unauthenticated";

pub(super) const DEFAULT_NEXT_TASKS: usize = 10;
pub(super) const MAX_NEXT_TASKS: usize = 50;

fn text<'a>(task: &'a Value, key: &str) -> Option<&'a str> {
    task.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn is_in_progress(status: &str) -> bool {
    db::ACTIVE_TASK_STATUSES.contains(&status)
}

fn has_live_lease(task: &Value, now: i64) -> bool {
    task.get("lease_until").and_then(Value::as_i64).is_some_and(|until| until > now)
}

/// Return the team member that stands for the device `host_id`, creating it if needed.
///
/// A device enrolled by the installer or synced from the broker already has members. With
/// exactly one there is nothing to guess; otherwise the device gets a member of its own.
pub(super) fn ensure_device_member(conn: &Connection, host_id: &str) -> Result<String, DbError> {
    let mut stmt =
        conn.prepare("SELECT peer_id FROM members WHERE host_id = ?1 AND active = 1 LIMIT 2")?;
    let existing: Vec<String> =
        stmt.query_map([host_id], |r| r.get(0))?.collect::<Result<_, _>>()?;
    if let [only] = existing.as_slice() {
        return Ok(only.clone());
    }
    conn.execute(
        "INSERT INTO members (
            peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at
         )
         SELECT host_id, host_id, host_id, display_name, 'coder', '[]', 1, 1, ?2
         FROM devices WHERE host_id = ?1
         ON CONFLICT(peer_id) DO UPDATE SET active = 1 WHERE members.host_id = excluded.host_id",
        params![host_id, db::now_ms()],
    )?;
    let owner: Option<String> = conn
        .query_row("SELECT host_id FROM members WHERE peer_id = ?1", [host_id], |r| r.get(0))
        .optional()?;
    if owner.as_deref() == Some(host_id) {
        Ok(host_id.to_string())
    } else {
        Err(DbError::Conflict(format!("The name '{host_id}' belongs to another team member.")))
    }
}

/// Device behind `peer_id` when that member is a zero-install agent.
///
/// Broker peers and reporters are left out on purpose: the same person's agent may reach
/// the hub under both identities, so a different device does not prove a different agent.
pub(crate) fn zero_install_device(conn: &Connection, peer_id: &str) -> Result<Option<String>, DbError> {
    Ok(conn
        .query_row(
            "SELECT m.host_id
             FROM members m
             LEFT JOIN devices d ON d.host_id = m.host_id
             WHERE m.peer_id = ?1
               AND (m.peer_id = m.host_id OR d.person_id IS NOT NULL)",
            [peer_id],
            |r| r.get(0),
        )
        .optional()?)
}

/// Return the host_id when `assignee_id` names a registered device/host, an installed
/// `<name>-reporter` member/device, or a zero-install member.
///
/// Broker peer aliases (non-reporter members whose `peer_id` differs from `host_id`) are
/// left out so shared broker assignments keep working as before.
fn assigned_computer(conn: &Connection, assignee_id: &str) -> Result<Option<String>, DbError> {
    if let Some(host_id) = zero_install_device(conn, assignee_id)? {
        return Ok(Some(host_id));
    }
    let trimmed = assignee_id.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if let Some(host_id) = conn
        .query_row(
            "SELECT host_id FROM members
             WHERE peer_id = ?1
               AND (role = 'reporter' OR peer_id = host_id || '-reporter')",
            [trimmed],
            |r| r.get(0),
        )
        .optional()?
    {
        return Ok(Some(host_id));
    }
    if let Some(host_id) = conn
        .query_row(
            "SELECT host_id FROM devices WHERE host_id = ?1",
            [trimmed],
            |r| r.get(0),
        )
        .optional()?
    {
        return Ok(Some(host_id));
    }
    let alt = match trimmed.strip_suffix("-reporter") {
        Some(base) if !base.is_empty() => base.to_string(),
        _ => format!("{trimmed}-reporter"),
    };
    Ok(conn
        .query_row(
            "SELECT host_id FROM devices WHERE host_id = ?1",
            [alt],
            |r| r.get(0),
        )
        .optional()?)
}

/// Record the transport that produced the most recent heartbeat audit row for `task_id`/`host_id`.
pub(crate) fn stamp_heartbeat_via(
    conn: &Connection,
    task_id: &str,
    host_id: &str,
    via: &str,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE task_audit
         SET detail = json_set(COALESCE(detail, '{}'), '$.via', ?1)
         WHERE seq = (SELECT MAX(seq) FROM task_audit WHERE task_id = ?2)
           AND event = 'heartbeat'
           AND json_extract(detail, '$.host_id') = ?3",
        params![via, task_id, host_id],
    )?;
    Ok(())
}

/// Latest worker heartbeat `(host_id, via)` for `task_id` since the last queue/assignment reset.
/// When `claimed_only` is true, only MCP claim heartbeats (`phase = 'claimed'`) count.
fn active_heartbeat_record(
    conn: &Connection,
    task_id: &str,
    claimed_only: bool,
) -> Result<Option<(String, Option<String>)>, DbError> {
    let status: Option<String> = conn
        .query_row("SELECT status FROM tasks WHERE task_id = ?1", [task_id], |r| r.get(0))
        .optional()?;
    if matches!(status.as_deref(), Some("queued" | "requeued")) {
        return Ok(None);
    }
    let last: Option<(String, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT event, json_extract(detail, '$.host_id'), json_extract(detail, '$.via')
             FROM task_audit
             WHERE task_id = ?1
               AND (event IN (
                        'requeued', 'lease_expired', 'dispatched', 'assigned',
                        'unshared_requeued', 'person_removed_requeued',
                        'released', 'unassigned'
                    )
                    OR json_extract(detail, '$.to') IN ('queued', 'requeued')
                    OR (
                        event = 'heartbeat'
                        AND COALESCE(json_extract(detail, '$.via'), '') != ?4
                        AND (
                            ?2 = 0
                            OR (
                                json_extract(detail, '$.phase') = ?3
                                AND COALESCE(json_extract(detail, '$.via'), '') != 'handover'
                            )
                        )
                    ))
             ORDER BY seq DESC LIMIT 1",
            params![
                task_id,
                i32::from(claimed_only),
                CLAIM_PHASE,
                UNAUTHENTICATED_HEARTBEAT_VIA
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(last.and_then(|(event, host, via)| {
        host.filter(|h| event == "heartbeat" && !h.trim().is_empty())
            .map(|h| (h, via))
    }))
}

/// Return true when a non-MCP heartbeat from the assigned reporter host matches `reporter_host_id`.
fn has_assigned_reporter_heartbeat(
    conn: &Connection,
    task: &Value,
    reporter_host_id: Option<&str>,
) -> Result<bool, DbError> {
    let Some(reporter_host) = reporter_host_id.filter(|h| !h.trim().is_empty()) else {
        return Ok(false);
    };
    let Some(assignee_id) = text(task, "assignee_id") else {
        return Ok(false);
    };
    if zero_install_device(conn, assignee_id)?.is_some() {
        return Ok(false);
    }
    let Some(assignee_host) = text(task, "assignee_host") else {
        return Ok(false);
    };
    if assignee_host != reporter_host {
        return Ok(false);
    }
    let task_id = text(task, "task_id").unwrap_or("");
    let Some((hb_host, via)) = active_heartbeat_record(conn, task_id, false)? else {
        return Ok(false);
    };
    Ok(hb_host == assignee_host && !matches!(via.as_deref(), Some("mcp" | "rest_device")))
}

/// Device that holds the current active claim for `task_id`, if any.
fn claimed_by(conn: &Connection, task_id: &str) -> Result<Option<String>, DbError> {
    Ok(active_heartbeat_record(conn, task_id, true)?.map(|(host, _)| host))
}

/// Tasks this one still waits for, as `T-04 (blocked)`.
fn unfinished_dependencies(conn: &Connection, task: &Value) -> Result<Vec<String>, DbError> {
    let mut waiting = Vec::new();
    for dep in task.get("depends_on").and_then(Value::as_array).into_iter().flatten() {
        let Some(dep_id) = dep.as_str() else { continue };
        let status: Option<String> = conn
            .query_row("SELECT status FROM tasks WHERE task_id = ?1", [dep_id], |r| r.get(0))
            .optional()?;
        if status.as_deref() != Some("done") {
            waiting.push(format!("{dep_id} ({})", status.as_deref().unwrap_or("missing")));
        }
    }
    Ok(waiting)
}

/// Return true when the task has an active explicit assignment/dispatch event since its last
/// queue/release reset.
fn has_active_assignment_event(conn: &Connection, task_id: &str) -> Result<bool, DbError> {
    let assigned: bool = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM task_audit
             WHERE task_id = ?1
               AND event IN ('assigned', 'dispatched')
               AND seq > COALESCE((
                   SELECT MAX(seq) FROM task_audit
                   WHERE task_id = ?1
                     AND (event IN (
                              'requeued', 'released', 'unassigned',
                              'unshared_requeued', 'person_removed_requeued'
                          )
                          OR (
                              event = 'transition'
                              AND json_extract(detail, '$.to') IN ('queued', 'requeued')
                          ))
               ), 0)
         )",
        [task_id],
        |r| r.get(0),
    )?;
    Ok(assigned)
}

/// Refuse a claim that would put a second agent on the task or start it too early.
fn check_claimable(
    conn: &Connection,
    task: &Value,
    host_id: Option<&str>,
    now: i64,
) -> Result<(), DbError> {
    let task_id = text(task, "task_id").unwrap_or("");
    let status = text(task, "status").unwrap_or("");
    let is_other = |device: &Option<String>| device.is_some() && device.as_deref() != host_id;

    if state_machine::TERMINAL_STATES.contains(&status) {
        return Err(DbError::Conflict(format!(
            "Task {task_id} is closed ({status}). Call next_task for open work."
        )));
    }
    if db::is_unapproved_proposal(task) {
        return Err(DbError::Conflict(format!(
            "Task {task_id} is a proposal awaiting owner approval."
        )));
    }
    if db::is_human_assignee(task) {
        db::check_not_human_assigned(conn, task_id)?;
    }
    let reserved_for = match text(task, "assignee_id") {
        Some(assignee) => assigned_computer(conn, assignee)?,
        None => None,
    };
    if is_in_progress(status) {
        let claim_holder = claimed_by(conn, task_id)?;
        let is_others_assigned_computer = is_other(&reserved_for);
        let is_others_claim = is_other(&claim_holder);
        let is_others_work = is_others_assigned_computer || is_others_claim;
        if is_others_work && status == "verifying" {
            // Finished work must not be done a second time while its check is missing.
            return Err(DbError::Conflict(format!(
                "Task {task_id} is finished and waits for its check, which needs no claim. Look \
                 at the result and call submit_evidence, or call next_task for other work."
            )));
        }
        if is_others_claim && has_live_lease(task, now) {
            let who = text(task, "assignee_name")
                .or_else(|| text(task, "assignee_id"))
                .unwrap_or("another agent");
            return Err(DbError::Conflict(format!(
                "Task {task_id} is already being worked on by {who}. Call next_task for other work."
            )));
        }
        if is_others_assigned_computer
            && (claim_holder.is_none() || has_active_assignment_event(conn, task_id)?)
        {
            let who = text(task, "assignee_name")
                .or_else(|| text(task, "assignee_id"))
                .unwrap_or("another computer");
            return Err(DbError::Conflict(format!(
                "Task {task_id} is assigned to {who}. Call next_task for other work."
            )));
        }
        return Ok(());
    }
    if !matches!(status, "queued" | "requeued") {
        return Ok(());
    }
    if is_other(&reserved_for) {
        return Err(DbError::Conflict(format!(
            "Task {task_id} is assigned to {}. Call next_task for other work.",
            text(task, "assignee_name").unwrap_or("another agent")
        )));
    }
    let waiting = unfinished_dependencies(conn, task)?;
    if !waiting.is_empty() {
        return Err(DbError::Conflict(format!(
            "Task {task_id} has to wait for {}.",
            waiting.join(", ")
        )));
    }
    let approved: Option<Option<String>> = conn
        .query_row(
            "SELECT approved_by FROM areas WHERE area_id = ?1",
            [text(task, "area_id").unwrap_or("")],
            |r| r.get(0),
        )
        .optional()?;
    if !matches!(approved, Some(Some(_))) {
        return Err(DbError::Conflict(format!(
            "The area of task {task_id} is not approved yet. A person has to approve it first."
        )));
    }
    Ok(())
}

/// Device holding the current active claim for `task`, when one exists.
fn worker(conn: &Connection, task: &Value) -> Result<Option<String>, DbError> {
    claimed_by(conn, text(task, "task_id").unwrap_or(""))
}

fn trimmed_text<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn is_already_ingested(conn: &Connection, task_id: &str, evidence: &Value) -> bool {
    let Ok(resolved_key) = teamd_core::evidence::resolve_idempotency_key(conn, task_id, evidence)
    else {
        return false;
    };
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM evidence WHERE task_id = ?1 AND idempotency_key = ?2)",
        params![task_id, resolved_key],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

fn has_worked_on_task(conn: &Connection, task_id: &str, host_id: &str) -> Result<bool, DbError> {
    let worked: bool = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM task_audit
             WHERE task_id = ?1
               AND event = 'heartbeat'
               AND json_extract(detail, '$.host_id') = ?2
               AND COALESCE(json_extract(detail, '$.via'), '') != ?4
               AND (json_extract(detail, '$.phase') = ?3
                    OR json_extract(detail, '$.via') IN ('mcp', 'rest_device'))
         )",
        params![task_id, host_id, CLAIM_PHASE, UNAUTHENTICATED_HEARTBEAT_VIA],
        |r| r.get(0),
    )?;
    Ok(worked)
}

fn has_any_claim_or_work_heartbeat(conn: &Connection, task_id: &str) -> Result<bool, DbError> {
    let found: bool = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM task_audit
             WHERE task_id = ?1
               AND event = 'heartbeat'
               AND json_extract(detail, '$.host_id') IS NOT NULL
               AND TRIM(json_extract(detail, '$.host_id')) != ''
               AND COALESCE(json_extract(detail, '$.via'), '') != ?3
               AND (json_extract(detail, '$.phase') = ?2
                    OR COALESCE(json_extract(detail, '$.via'), '') IN ('mcp', 'rest_device'))
         )",
        params![task_id, CLAIM_PHASE, UNAUTHENTICATED_HEARTBEAT_VIA],
        |r| r.get(0),
    )?;
    Ok(found)
}

/// Record the authenticated device `host_id` on the latest verifying transition audit row.
pub(crate) fn stamp_verifying_handover_host(
    conn: &Connection,
    task_id: &str,
    host_id: &str,
    via: &str,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE task_audit
         SET detail = json_set(COALESCE(detail, '{}'), '$.host_id', ?1, '$.via', ?2)
         WHERE seq = (
             SELECT seq FROM task_audit
             WHERE task_id = ?3 AND event = 'transition'
               AND json_extract(detail, '$.to') = 'verifying'
             ORDER BY seq DESC LIMIT 1
         )",
        params![host_id, via, task_id],
    )?;
    Ok(())
}

/// Record the source/transport on the latest verifying transition audit row without binding
/// a device `host_id` (used for console, owner, and dedicated-reporter handovers).
pub(crate) fn stamp_verifying_handover_via(
    conn: &Connection,
    task_id: &str,
    via: &str,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE task_audit
         SET detail = json_set(COALESCE(detail, '{}'), '$.via', ?1)
         WHERE seq = (
             SELECT seq FROM task_audit
             WHERE task_id = ?2 AND event = 'transition'
               AND json_extract(detail, '$.to') = 'verifying'
             ORDER BY seq DESC LIMIT 1
         )",
        params![via, task_id],
    )?;
    Ok(())
}

/// Record human-person attribution on the latest verifying transition audit row so any
/// device belonging to `person_id` cannot later self-approve that work.
pub(crate) fn stamp_verifying_handover_person(
    conn: &Connection,
    task_id: &str,
    person_id: &str,
    via: &str,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE task_audit
         SET detail = json_set(COALESCE(detail, '{}'), '$.person_id', ?1, '$.via', ?2)
         WHERE seq = (
             SELECT seq FROM task_audit
             WHERE task_id = ?3 AND event = 'transition'
               AND json_extract(detail, '$.to') = 'verifying'
             ORDER BY seq DESC LIMIT 1
         )",
        params![person_id, via, task_id],
    )?;
    Ok(())
}

fn last_verifying_person(conn: &Connection, task_id: &str) -> Result<Option<String>, DbError> {
    Ok(conn
        .query_row(
            "SELECT json_extract(detail, '$.person_id') FROM task_audit
             WHERE task_id = ?1 AND event = 'transition'
               AND json_extract(detail, '$.to') = 'verifying'
             ORDER BY seq DESC LIMIT 1",
            [task_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
        .filter(|p| !p.trim().is_empty()))
}

fn device_person_id(conn: &Connection, host_id: &str) -> Result<Option<String>, DbError> {
    Ok(conn
        .query_row(
            "SELECT person_id FROM devices WHERE host_id = ?1",
            [host_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
        .filter(|p| !p.trim().is_empty()))
}

/// Return true when `host_id` represents a dedicated broker/reporter computer rather than
/// a zero-install or member device credential.
pub(crate) fn is_dedicated_reporter_device(
    conn: &Connection,
    host_id: &str,
    person_id: Option<&str>,
) -> Result<bool, DbError> {
    if person_id.is_some_and(|p| !p.is_empty()) {
        return Ok(false);
    }
    let has_broker_member: bool = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM members
             WHERE host_id = ?1 AND peer_id != ?1 AND active = 1
         )",
        [host_id],
        |r| r.get(0),
    )?;
    Ok(has_broker_member)
}

fn last_verifying_host(conn: &Connection, task_id: &str) -> Result<Option<String>, DbError> {
    // Only authenticated MCP/device handovers record detail.host_id; unauthenticated CLI/REST
    // actor strings must not collide with a computer's host_id.
    Ok(conn
        .query_row(
            "SELECT json_extract(detail, '$.host_id') FROM task_audit
             WHERE task_id = ?1 AND event = 'transition'
               AND json_extract(detail, '$.to') = 'verifying'
             ORDER BY seq DESC LIMIT 1",
            [task_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
        .filter(|h| !h.trim().is_empty()))
}

/// Return `Some(trusted)` for the latest transition to `verifying`, or `None` when the task
/// has no verifying transition audit row.
fn latest_verifying_transition_trusted(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<bool>, DbError> {
    let row: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT json_extract(detail, '$.host_id'), json_extract(detail, '$.via')
             FROM task_audit
             WHERE task_id = ?1 AND event = 'transition'
               AND json_extract(detail, '$.to') = 'verifying'
             ORDER BY seq DESC LIMIT 1",
            [task_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.map(|(host_id, via)| {
        host_id.is_some_and(|h| !h.trim().is_empty())
            || matches!(
                via.as_deref(),
                Some("mcp" | "rest_device" | "rest_reporter" | "console" | "owner" | "me_web")
            )
    }))
}

fn is_last_verifying_actor(conn: &Connection, task_id: &str, host_id: &str) -> Result<bool, DbError> {
    Ok(last_verifying_host(conn, task_id)?.as_deref() == Some(host_id))
}

/// Return true when a task was transitioned to `verifying` without an authenticated key or
/// console handover, and has no claim record, work heartbeat, or assignee_id.
pub(crate) fn is_unattributed_verifying(
    conn: &Connection,
    task: &Value,
) -> Result<bool, DbError> {
    if text(task, "status") != Some("verifying") {
        return Ok(false);
    }
    if text(task, "assignee_id").is_some() {
        return Ok(false);
    }
    let task_id = text(task, "task_id").unwrap_or("");
    if claimed_by(conn, task_id)?.is_some() {
        return Ok(false);
    }
    if active_heartbeat_record(conn, task_id, false)?.is_some() {
        return Ok(false);
    }
    if has_any_claim_or_work_heartbeat(conn, task_id)? {
        return Ok(false);
    }
    Ok(latest_verifying_transition_trusted(conn, task_id)? == Some(false))
}

/// Attach `needs_human_review` and `review_reason` on unattributed `verifying` tasks.
pub(crate) fn annotate_human_review_task(conn: &Connection, task: &mut Value) -> Result<(), DbError> {
    if is_unattributed_verifying(conn, task)? {
        if let Some(obj) = task.as_object_mut() {
            obj.insert("needs_human_review".to_string(), json!(true));
            obj.insert("review_reason".to_string(), json!("no_authenticated_worker"));
        }
    }
    Ok(())
}

/// Append inbox items for unattributed `verifying` tasks so reviewers see them clearly.
pub(crate) fn merge_unattributed_review_inbox(
    conn: &Connection,
    project_id: Option<&str>,
    inbox: &mut Vec<Value>,
) -> Result<(), DbError> {
    let verifying = db::list_tasks(conn, project_id, None, Some("verifying"), None)?;
    for task in verifying {
        if !is_unattributed_verifying(conn, &task)? {
            continue;
        }
        let tid = text(&task, "task_id").unwrap_or("");
        if tid.is_empty() {
            continue;
        }
        inbox.retain(|item| {
            !(item.get("kind").and_then(Value::as_str) == Some("check_task")
                && item.get("ref_id").and_then(Value::as_str) == Some(tid))
        });
        let aid = text(&task, "area_id").unwrap_or("");
        let area_label = text(&task, "area_name").unwrap_or(aid);
        let title = text(&task, "title").unwrap_or(tid);
        let assignee = text(&task, "assignee_name").unwrap_or("미배정");
        let created_at = task
            .get("updated_at")
            .and_then(Value::as_i64)
            .or_else(|| task.get("created_at").and_then(Value::as_i64));
        let affected = if area_label.is_empty() {
            Vec::new()
        } else {
            vec![area_label]
        };
        inbox.push(json!({
            "id": format!("inbox-unattributed-review-{tid}"),
            "kind": "unattributed_check",
            "severity": "warn",
            "title": format!("사람 검토 필요 (작업자 미확인): {title}"),
            "subtitle": format!("영역: {area_label} · 담당: {assignee} · 인증된 작업자 기록이 없어 사람 검토가 필요합니다"),
            "ref_id": tid,
            "area_id": aid,
            "area_name": area_label,
            "created_at": created_at,
            "needs_human_review": true,
            "reason": "no_authenticated_worker",
            "meta": {
                "milestone_id": task.get("milestone_id").cloned().unwrap_or(Value::Null),
                "milestone_title": task.get("milestone_title").cloned().unwrap_or(Value::Null),
                "affected_areas": affected,
                "task_id": tid,
                "task_title": title,
                "pr_number": task.get("pr_number").cloned().unwrap_or(Value::Null),
                "branch": task.get("branch").cloned().unwrap_or(Value::Null),
                "needs_human_review": true,
                "reason": "no_authenticated_worker",
            },
        }));
    }
    Ok(())
}

fn is_assigned_computer_match(
    conn: &Connection,
    task: &Value,
    host_id: &str,
) -> Result<bool, DbError> {
    let Some(assignee) = text(task, "assignee_id") else {
        return Ok(false);
    };
    Ok(assigned_computer(conn, assignee)?.as_deref() == Some(host_id))
}

fn is_disqualified_verifier(
    conn: &Connection,
    task: &Value,
    host_id: &str,
) -> Result<bool, DbError> {
    let task_id = text(task, "task_id").unwrap_or("");
    let worker = worker(conn, task)?;
    let same_person_verifying = match last_verifying_person(conn, task_id)? {
        Some(verifying_person) => {
            device_person_id(conn, host_id)?.as_deref() == Some(verifying_person.as_str())
        }
        None => false,
    };
    Ok(same_person_verifying
        || worker.as_deref() == Some(host_id)
        || is_last_verifying_actor(conn, task_id, host_id)?
        || (worker.is_none()
            && (has_worked_on_task(conn, task_id, host_id)?
                || text(task, "created_by") == Some(host_id))))
}

fn truthy_string(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::Null | Value::Bool(false) => None,
        Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Value::Number(n) if n.as_i64() == Some(0) => None,
        other => Some(other.to_string()),
    }
}

fn value_string(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn resolve_evidence_task_id(
    conn: &Connection,
    evidence: &Value,
) -> Result<Option<String>, DbError> {
    let raw_task_id = evidence
        .get("task_id")
        .map(value_string)
        .unwrap_or_default()
        .trim()
        .to_string();
    if !raw_task_id.is_empty() {
        return Ok(Some(raw_task_id));
    }
    let verdict = evidence.get("verdict").filter(|v| v.is_object());
    let Some(fork_id) = truthy_string(verdict.and_then(|v| v.get("fork_id")))
        .or_else(|| truthy_string(evidence.get("fork_id")))
    else {
        return Ok(None);
    };
    match evidence::resolve_task_id_by_fork(conn, &fork_id) {
        Ok(task_id) => Ok(Some(task_id)),
        Err(EvidenceError::Db(err)) => Err(err),
        Err(EvidenceError::NotFound(msg)) => Err(DbError::NotFound(msg)),
        Err(EvidenceError::Validation(msg)) => Err(DbError::Validation(msg)),
        Err(err) => Err(DbError::Conflict(err.to_string())),
    }
}

/// Reject evidence submissions on unapproved member proposals until the owner approves them.
pub(crate) fn check_not_unapproved_proposal(
    conn: &Connection,
    task_id: &str,
) -> Result<(), DbError> {
    if task_id.is_empty() {
        return Ok(());
    }
    let Some(task) = db::get_task(conn, task_id)? else {
        return Ok(());
    };
    if db::is_unapproved_proposal(&task) {
        return Err(DbError::Conflict(format!(
            "Task {task_id} is an unapproved proposal. Approve it via /api/tasks/{task_id}/approve-proposal before submitting evidence."
        )));
    }
    Ok(())
}

/// Refuse a passing check that cannot prove an independent verifier on a different model.
pub(crate) fn check_independent(
    conn: &Connection,
    evidence: &Value,
    host_id: Option<&str>,
    allow_reporter_fallback: bool,
) -> Result<(), DbError> {
    check_independent_inner(conn, evidence, host_id, allow_reporter_fallback, false)
}

/// Same checks as [`check_independent`], optionally skipping the idempotency short-circuit
/// when re-evaluating an already stored `link_unconfirmed` evidence record.
pub(crate) fn check_independent_without_idempotency(
    conn: &Connection,
    evidence: &Value,
    host_id: Option<&str>,
    allow_reporter_fallback: bool,
) -> Result<(), DbError> {
    check_independent_inner(conn, evidence, host_id, allow_reporter_fallback, true)
}

fn check_independent_inner(
    conn: &Connection,
    evidence: &Value,
    host_id: Option<&str>,
    allow_reporter_fallback: bool,
    skip_idempotency_check: bool,
) -> Result<(), DbError> {
    let resolved = resolve_evidence_task_id(conn, evidence)?;
    if let Some(id) = resolved.as_deref() {
        check_not_unapproved_proposal(conn, id)?;
    }
    let verdict = &evidence["verdict"];
    let decision = trimmed_text(verdict, "decision")
        .or_else(|| trimmed_text(evidence, "decision"))
        .unwrap_or("");
    if decision != "pass" {
        return Ok(());
    }
    let Some(task_id) = resolved.as_deref() else {
        return Ok(());
    };
    let task = match db::get_task(conn, task_id)? {
        Some(task) => task,
        None => return Ok(()),
    };
    if !skip_idempotency_check && is_already_ingested(conn, task_id, evidence) {
        return Ok(());
    }
    let worker = worker(conn, &task)?;
    let is_dedicated_reporter = match host_id {
        Some(h) => is_dedicated_reporter_device(conn, h, None)?,
        None => false,
    };
    let same_host = match host_id {
        Some(h) => {
            is_disqualified_verifier(conn, &task, h)?
                || (!allow_reporter_fallback
                    && !is_dedicated_reporter
                    && worker.is_none()
                    && is_assigned_computer_match(conn, &task, h)?)
        }
        None => false,
    };
    if same_host {
        return Err(DbError::Conflict(format!(
            "You did the work of task {task_id}, so you cannot pass it yourself. Set it to \
             `verifying` and leave it there; another agent, with its own token and on a \
             different model, checks it and calls submit_evidence."
        )));
    }
    let status = text(&task, "status").unwrap_or("");
    if worker.is_none()
        && status != "verifying"
        && !has_assigned_reporter_heartbeat(conn, &task, host_id)?
    {
        return Err(DbError::Conflict(format!(
            "Task {task_id} has no recorded worker yet ({status}). Claim it or move it to \
             `verifying` before submitting a passing check."
        )));
    }
    let names_model = trimmed_text(evidence, "assignee_model")
        .or_else(|| trimmed_text(verdict, "assignee_model"))
        .or_else(|| trimmed_text(evidence, "coder_model"))
        .or_else(|| trimmed_text(verdict, "coder_model"))
        .is_some();
    if !names_model {
        return Err(DbError::Validation(format!(
            "Say in coder_model which model did the work of task {task_id}. It has to be a \
             different model than yours, because an agent cannot pass its own work."
        )));
    }
    if !allow_reporter_fallback && !is_dedicated_reporter {
        if let Some(_h) = host_id {
            if is_unattributed_verifying(conn, &task)? {
                return Err(DbError::Conflict(format!(
                    "Task {task_id} is in `verifying` with no authenticated recorded worker. \
                     Request human review instead of submitting a passing check."
                )));
            }
        }
    }
    Ok(())
}

/// Move a task to `status`; for a claim, also make the calling device its owner and start
/// the lease that lets the watchdog hand the task on if the agent goes silent. Handing over
/// work that nobody claimed counts as a claim, so that the hub knows who did it.
pub(super) fn claim_or_transition(
    conn: &Connection,
    task_id: &str,
    status: &str,
    actor: &str,
    close_reason: Option<&str>,
    host_id: Option<&str>,
    github_connected: bool,
) -> Result<Value, DbError> {
    let task = db::get_task(conn, task_id)?
        .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;
    if let Some(refusal) = completion::agent_refusal(&task, status, github_connected) {
        return Err(DbError::Conflict(refusal));
    }
    if db::is_human_assignee(&task) {
        db::check_not_human_assigned(conn, task_id)?;
    }
    if status == "verifying" && text(&task, "status") == Some("verifying") {
        // Already verifying; preserve the existing handover marker.
        return Ok(task);
    }
    if matches!(status, "queued" | "requeued") {
        let cur_status = text(&task, "status").unwrap_or("");
        if state_machine::TERMINAL_STATES.contains(&cur_status) {
            return Err(DbError::Conflict(format!(
                "Task {task_id} is closed ({cur_status}). Call next_task for open work."
            )));
        }
        // Only the currently assigned or claiming device may return a task to the queue.
        let holder = claimed_by(conn, task_id)?;
        let assignee_host = text(&task, "assignee_host");
        let caller_owns = match host_id {
            Some(h) => match (&holder, assignee_host) {
                (Some(owner), _) => owner == h,
                (None, Some(ah)) => ah == h,
                (None, None) => false,
            },
            None => false,
        };
        if !caller_owns {
            return Err(DbError::Conflict(format!(
                "Task {task_id} can only be returned to `{status}` by its assigned or claiming agent."
            )));
        }
    }
    let hands_over = status == "verifying"
        && text(&task, "status") != Some("verifying")
        && worker(conn, &task)?.is_none();
    if !hands_over && !CLAIM_STATUSES.contains(&status) {
        let updated = db::transition_task(conn, task_id, status, actor, close_reason, None, None)?;
        if status == "verifying" {
            if let Some(host_id) = host_id {
                stamp_verifying_handover_host(conn, task_id, host_id, "mcp")?;
            }
        }
        if matches!(status, "queued" | "requeued") {
            // Returning a task to the queue releases its claim so another agent can take it.
            conn.execute(
                "UPDATE tasks SET assignee_id = NULL, lease_until = NULL, fork_id = NULL WHERE task_id = ?1",
                [task_id],
            )?;
            return db::get_task(conn, task_id)?
                .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")));
        }
        return Ok(updated);
    }
    check_claimable(conn, &task, host_id, db::now_ms())?;

    let Some(host_id) = host_id else {
        return db::transition_task(conn, task_id, status, actor, close_reason, None, None);
    };
    let me = ensure_device_member(conn, host_id)?;
    // Work a person or the broker gave to a named peer stays with that peer.
    let keeps_assignee = match text(&task, "assignee_id") {
        Some(assignee) => zero_install_device(conn, assignee)?.is_none(),
        None => false,
    };
    let new_assignee = (!keeps_assignee).then_some(me.as_str());
    db::transition_task(conn, task_id, status, actor, close_reason, new_assignee, None)?;
    if status == "verifying" {
        stamp_verifying_handover_host(conn, task_id, host_id, "mcp")?;
    }
    let updated = state_machine::record_heartbeat(
        conn,
        task_id,
        host_id,
        &me,
        None,
        Some(CLAIM_PHASE),
        "coding",
        None,
    )?;
    if hands_over {
        stamp_heartbeat_via(conn, task_id, host_id, "handover")?;
    }
    Ok(updated)
}

/// Pick what the caller can work on now: its own open tasks first, then free ones by
/// priority. Finished work of other agents that still needs a check, and tasks that only
/// wait for others, are returned separately.
pub(crate) fn next_tasks(
    conn: &Connection,
    tasks: Vec<Value>,
    host_id: Option<&str>,
    limit: usize,
) -> Result<Value, DbError> {
    let now = db::now_ms();
    let mut ready: Vec<(bool, Value)> = Vec::new();
    let mut to_check: Vec<Value> = Vec::new();
    let mut waiting: Vec<Value> = Vec::new();
    for task in tasks {
        if db::is_unapproved_proposal(&task) || db::is_human_assignee(&task) {
            continue;
        }
        let status = text(&task, "status").unwrap_or("").to_string();
        if status == "verifying" {
            let excluded = match host_id {
                Some(h) => {
                    let is_dedicated = is_dedicated_reporter_device(conn, h, None)?;
                    let worker_missing = worker(conn, &task)?.is_none();
                    is_disqualified_verifier(conn, &task, h)?
                        || (!is_dedicated
                            && worker_missing
                            && is_assigned_computer_match(conn, &task, h)?)
                        || (!is_dedicated && is_unattributed_verifying(conn, &task)?)
                }
                None => false,
            };
            if !excluded {
                to_check.push(task);
            }
            continue;
        }
        if !matches!(
            status.as_str(),
            "queued" | "requeued" | "dispatched" | "accepted" | "running"
        ) {
            continue;
        }
        let in_progress = is_in_progress(&status);
        let assigned_comp = match text(&task, "assignee_id") {
            Some(assignee) => assigned_computer(conn, assignee)?,
            None => None,
        };
        let mine = host_id.is_some()
            && (text(&task, "assignee_host") == host_id
                || assigned_comp.as_deref() == host_id
                || (in_progress
                    && claimed_by(conn, text(&task, "task_id").unwrap_or(""))?.as_deref()
                        == host_id));
        // Another device's running task is only of interest once its lease ran out.
        let elsewhere = status == "running"
            && host_id.is_some()
            && !mine
            && text(&task, "assignee_host").is_some()
            && has_live_lease(&task, now);
        if elsewhere {
            continue;
        }
        let assigned_to_other = assigned_comp.is_some() && assigned_comp.as_deref() != host_id;
        if check_claimable(conn, &task, host_id, now).is_ok() {
            ready.push((mine, task));
        } else if !in_progress && !assigned_to_other {
            let blockers = unfinished_dependencies(conn, &task)?;
            if !blockers.is_empty() {
                waiting.push(json!({
                    "task_id": task["task_id"],
                    "title": task["title"],
                    "waiting_for": blockers,
                }));
            }
        }
    }
    ready.sort_by_key(|(mine, task)| {
        let prio_rank = match text(task, "priority").unwrap_or("") {
            "P0" => 0u8,
            "P1" => 1,
            "P2" => 2,
            "P3" => 3,
            _ => 9,
        };
        let sort_order = task.get("sort_order").and_then(Value::as_i64).unwrap_or(0);
        let has_manual_sort = if sort_order > 0 { 0u8 } else { 1u8 };
        let due_at = task.get("due_at").and_then(Value::as_i64).unwrap_or(i64::MAX);
        let created_at = task.get("created_at").and_then(Value::as_i64).unwrap_or(i64::MAX);
        (
            !mine,
            prio_rank,
            has_manual_sort,
            sort_order,
            due_at,
            created_at,
        )
    });
    let total = ready.len();
    let shown: Vec<Value> = ready.into_iter().take(limit).map(|(_, task)| task).collect();
    to_check.truncate(limit);
    waiting.truncate(limit);
    Ok(json!({
        "actionable_tasks": shown,
        "actionable_total": total,
        "tasks_to_check": to_check,
        "waiting_tasks": waiting,
    }))
}

/// Visibility restriction applied when computing overlaps for an invited member.
pub(super) struct OverlapScope<'a> {
    pub(super) allowed_projects: &'a std::collections::HashSet<String>,
    pub(super) person_id: &'a str,
}

fn assignee_identity_key(
    assignee_kind: Option<&str>,
    assignee_id: Option<&str>,
    assignee_person_id: Option<&str>,
    fallback_host_id: Option<&str>,
) -> Option<String> {
    let kind = assignee_kind.map(str::trim).unwrap_or("");
    let pid = assignee_person_id.map(str::trim).filter(|s| !s.is_empty());
    let aid = assignee_id.map(str::trim).filter(|s| !s.is_empty());
    if kind.eq_ignore_ascii_case("human") || pid.is_some() {
        let id = pid.or(aid)?;
        return Some(format!("human:{id}"));
    }
    if let Some(id) = aid {
        return Some(format!("agent:{id}"));
    }
    fallback_host_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|h| format!("agent:{h}"))
}

pub(super) fn format_overlap_notice(overlaps: &[Value]) -> Option<String> {
    let first = overlaps.first()?;
    let assignee_name = first
        .get("assignee_name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("다른 담당자");
    let title = first
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| first.get("task_id").and_then(Value::as_str))
        .unwrap_or("다른 작업");
    if overlaps.len() == 1 {
        Some(format!(
            "{assignee_name}가 같은 영역에서 '{title}'를 하고 있어요. 고칠 파일이 겹치지 않는지 먼저 확인하세요."
        ))
    } else {
        let extra = overlaps.len() - 1;
        Some(format!(
            "{assignee_name}가 같은 영역에서 '{title}' 외 {extra}건을 하고 있어요. 고칠 파일이 겹치지 않는지 먼저 확인하세요."
        ))
    }
}

/// Non-blocking check for other active tasks (`dispatched`/`accepted`/`running`) in the
/// same `area_id` assigned to someone else — matching the home screen's "겹칠 수 있어요" rule.
pub(super) fn find_area_overlaps(
    conn: &Connection,
    task: &Value,
    fallback_host_id: Option<&str>,
    member_scope: Option<&OverlapScope<'_>>,
) -> Vec<Value> {
    let Some(task_id) = text(task, "task_id").map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let status = text(task, "status").map(str::trim).unwrap_or("");
    if !CLAIM_STATUSES.contains(&status) {
        return Vec::new();
    }
    let Some(area_id) = text(task, "area_id").map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    if let Some(scope) = member_scope {
        if scope.allowed_projects.is_empty() {
            return Vec::new();
        }
    }
    let caller_key = assignee_identity_key(
        text(task, "assignee_kind"),
        text(task, "assignee_id"),
        text(task, "assignee_person_id"),
        fallback_host_id,
    );
    let sql = "SELECT
            t.task_id,
            t.title,
            t.project_id,
            t.branch,
            t.assignee_kind,
            t.assignee_id,
            t.assignee_person_id,
            t.proposed_by_person_id,
            t.approved_at,
            CASE
                WHEN t.assignee_kind = 'human' AND t.assignee_person_id = 'owner' THEN '대표'
                WHEN t.assignee_kind = 'human' AND t.assignee_person_id IS NOT NULL AND TRIM(t.assignee_person_id) != ''
                    THEN COALESCE(NULLIF(TRIM(hp.display_name), ''), t.assignee_person_id)
                WHEN t.assignee_person_id IS NOT NULL AND TRIM(t.assignee_person_id) != ''
                    THEN COALESCE(NULLIF(TRIM(hp.display_name), ''), t.assignee_person_id)
                ELSE COALESCE(
                    NULLIF(TRIM(m.display_name), ''),
                    NULLIF(TRIM(d.display_name), ''),
                    NULLIF(TRIM(t.assignee_id), '')
                )
            END AS assignee_name
        FROM tasks t
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        LEFT JOIN devices d ON d.host_id = COALESCE(NULLIF(TRIM(m.host_id), ''), t.assignee_id)
        LEFT JOIN people hp ON hp.person_id = t.assignee_person_id
        WHERE TRIM(COALESCE(t.area_id, '')) = ?1
          AND t.task_id != ?2
          AND t.status IN ('dispatched', 'accepted', 'running')
        ORDER BY t.updated_at DESC, t.created_at ASC";
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![area_id, task_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, Option<String>>(5)?,
            r.get::<_, Option<String>>(6)?,
            r.get::<_, Option<String>>(7)?,
            r.get::<_, Option<i64>>(8)?,
            r.get::<_, Option<String>>(9)?,
        ))
    }) else {
        return Vec::new();
    };
    let mut overlaps = Vec::new();
    for row in rows.flatten() {
        let (
            other_id,
            other_title,
            other_project_id,
            other_branch,
            other_kind,
            other_assignee_id,
            other_person_id,
            proposed_by,
            approved_at,
            resolved_name,
        ) = row;
        if let Some(scope) = member_scope {
            if !scope.allowed_projects.contains(other_project_id.as_str()) {
                continue;
            }
            let is_unapproved =
                proposed_by.as_deref().is_some_and(|s| !s.is_empty()) && approved_at.is_none();
            if is_unapproved && proposed_by.as_deref() != Some(scope.person_id) {
                continue;
            }
        }
        let Some(other_key) = assignee_identity_key(
            other_kind.as_deref(),
            other_assignee_id.as_deref(),
            other_person_id.as_deref(),
            None,
        ) else {
            continue;
        };
        if caller_key.as_deref() == Some(other_key.as_str()) {
            continue;
        }
        let assignee_name = resolved_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                other_person_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|pid| {
                        if pid == "owner" {
                            "대표".to_string()
                        } else {
                            pid.to_string()
                        }
                    })
            })
            .or_else(|| {
                other_assignee_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "다른 담당자".to_string());
        let branch = other_branch
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        overlaps.push(json!({
            "task_id": other_id,
            "title": other_title,
            "assignee_name": assignee_name,
            "branch": branch,
        }));
    }
    overlaps
}

pub(super) fn attach_overlaps(
    target: &mut Value,
    conn: &Connection,
    task: &Value,
    fallback_host_id: Option<&str>,
    member_scope: Option<&OverlapScope<'_>>,
) {
    let overlaps = find_area_overlaps(conn, task, fallback_host_id, member_scope);
    let notice = format_overlap_notice(&overlaps);
    if let Some(obj) = target.as_object_mut() {
        obj.insert("overlaps".to_string(), Value::Array(overlaps));
        if let Some(msg) = notice {
            obj.insert("overlap_notice".to_string(), Value::String(msg));
        } else {
            obj.remove("overlap_notice");
        }
    }
}

/// Return `true` when the caller may record `fork_id` or `target_head` on `task`
/// for evidence linking: a human caller, the assigned computer/host, or the active claim holder.
pub(crate) fn can_write_task_link_metadata(
    conn: &Connection,
    task: &Value,
    host_id: Option<&str>,
    is_human: bool,
) -> Result<bool, DbError> {
    if is_human {
        return Ok(true);
    }
    let Some(host) = host_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(false);
    };
    let task_id = text(task, "task_id").unwrap_or("");
    if !task_id.is_empty() && claimed_by(conn, task_id)?.as_deref() == Some(host) {
        return Ok(true);
    }
    if text(task, "assignee_host") == Some(host) {
        return Ok(true);
    }
    is_assigned_computer_match(conn, task, host)
}

/// Attach `target_head_hint` when `task` carries a `fork_id` without a meaningful `target_head`.
pub(crate) fn attach_target_head_hint(target: &mut Value, task: &Value) {
    if db::needs_target_head_hint(task) {
        if let Some(obj) = target.as_object_mut() {
            obj.insert(
                "target_head_hint".to_string(),
                Value::String(db::TARGET_HEAD_HINT.to_string()),
            );
        }
    }
}

pub(crate) const FORK_ID_SKIPPED_NOTICE: &str =
    "fork_id를 적지 않았어요. claim_task로 이 할일을 먼저 맡아 주세요";
pub(crate) const TARGET_HEAD_SKIPPED_NOTICE: &str =
    "target_head를 적지 않았어요. claim_task로 이 할일을 먼저 맡아 주세요";

/// Attach Korean notices when an unassigned agent sent `fork_id` and/or `target_head`
/// in a heartbeat and the server skipped saving them.
pub(crate) fn attach_skipped_link_metadata_notice(
    target: &mut Value,
    skipped_fork_id: bool,
    skipped_target_head: bool,
) {
    if !skipped_fork_id && !skipped_target_head {
        return;
    }
    if let Some(obj) = target.as_object_mut() {
        obj.insert("link_metadata_skipped".to_string(), Value::Bool(true));
        if skipped_fork_id {
            obj.insert(
                "fork_id_notice".to_string(),
                Value::String(FORK_ID_SKIPPED_NOTICE.to_string()),
            );
        }
        if skipped_target_head {
            obj.insert(
                "target_head_notice".to_string(),
                Value::String(TARGET_HEAD_SKIPPED_NOTICE.to_string()),
            );
        }
    }
}

/// Default batch size for pending task notes attached to a heartbeat response.
pub(crate) const DEFAULT_PENDING_NOTES_LIMIT: usize = 20;

/// Extract trimmed, non-empty string IDs from a JSON array field (e.g. `ack_comment_ids`).
pub(crate) fn parse_ack_comment_ids(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Claim and attach undelivered direct task notes (`pending_notes`) to a heartbeat response,
/// returning the delivered `comment_id`s for SSE publication.
pub(crate) fn deliver_and_attach_pending_notes(
    conn: &Connection,
    task_id: &str,
    recipient_host_id: &str,
    target: &mut Value,
) -> Vec<String> {
    let notes = db::deliver_pending_task_notes(
        conn,
        task_id,
        recipient_host_id,
        DEFAULT_PENDING_NOTES_LIMIT,
    )
    .unwrap_or_default();
    let delivered_ids: Vec<String> = notes
        .iter()
        .filter_map(|n| n.get("comment_id").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    if let Some(obj) = target.as_object_mut() {
        obj.insert("pending_notes".to_string(), Value::Array(notes));
    }
    delivered_ids
}

/// Acknowledge task notes passed via a heartbeat's optional `ack_comment_ids` field,
/// returning the acknowledged `comment_id`s for SSE publication.
pub(crate) fn ack_notes_quietly(
    conn: &Connection,
    task_id: &str,
    reader_host_id: &str,
    comment_ids: &[String],
) -> Vec<String> {
    if comment_ids.is_empty() {
        return Vec::new();
    }
    db::ack_task_notes(conn, task_id, reader_host_id, comment_ids)
        .unwrap_or_default()
        .iter()
        .filter_map(|row| row.get("comment_id").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}
