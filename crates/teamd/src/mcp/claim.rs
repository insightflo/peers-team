//! Taking work over MCP: which tasks an agent may take, and what taking one records.
//!
//! A zero-install agent has no reporter and no broker peer, so its device token is its
//! only identity. The hub turns that device into a team member, which lets the board
//! show who is working and keeps two agents from working on the same task.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use teamd_core::db::{self, DbError};
use teamd_core::{completion, state_machine};

/// Statuses that mean "I am taking this on", as opposed to reporting progress.
const CLAIM_STATUSES: &[&str] = &["dispatched", "accepted", "running"];
/// Heartbeat phase that marks a claim in the audit log.
const CLAIM_PHASE: &str = "claimed";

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
fn zero_install_device(conn: &Connection, peer_id: &str) -> Result<Option<String>, DbError> {
    Ok(conn
        .query_row(
            "SELECT host_id FROM members WHERE peer_id = ?1 AND peer_id = host_id",
            [peer_id],
            |r| r.get(0),
        )
        .optional()?)
}

/// Device that claimed the task over MCP, unless the task changed hands since.
fn claimed_by(conn: &Connection, task_id: &str) -> Result<Option<String>, DbError> {
    let last: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT event, json_extract(detail, '$.host_id') FROM task_audit
             WHERE task_id = ?1
               AND (event IN ('requeued', 'lease_expired', 'dispatched', 'assigned')
                    OR (event = 'heartbeat' AND json_extract(detail, '$.phase') = ?2))
             ORDER BY seq DESC LIMIT 1",
            params![task_id, CLAIM_PHASE],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(last.and_then(|(event, host)| host.filter(|_| event == "heartbeat")))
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
    let reserved_for = match text(task, "assignee_id") {
        Some(assignee) => zero_install_device(conn, assignee)?,
        None => None,
    };
    if is_in_progress(status) {
        let is_others_work = is_other(&reserved_for) || is_other(&claimed_by(conn, task_id)?);
        if is_others_work && status == "verifying" {
            // Finished work must not be done a second time while its check is missing.
            return Err(DbError::Conflict(format!(
                "Task {task_id} is finished and waits for its check, which needs no claim. Look \
                 at the result and call submit_evidence, or call next_task for other work."
            )));
        }
        if is_others_work && has_live_lease(task, now) {
            let who = text(task, "assignee_name")
                .or_else(|| text(task, "assignee_id"))
                .unwrap_or("another agent");
            return Err(DbError::Conflict(format!(
                "Task {task_id} is already being worked on by {who}. Call next_task for other work."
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

/// Zero-install device that does or did the work of `task`, when the hub knows it.
fn worker(conn: &Connection, task: &Value) -> Result<Option<String>, DbError> {
    if let Some(host) = claimed_by(conn, text(task, "task_id").unwrap_or(""))? {
        return Ok(Some(host));
    }
    match text(task, "assignee_id") {
        Some(assignee) => zero_install_device(conn, assignee),
        None => Ok(None),
    }
}

fn trimmed_text<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn is_already_ingested(conn: &Connection, task_id: &str, evidence: &Value) -> bool {
    let verdict = &evidence["verdict"];
    if let Some(key) = trimmed_text(evidence, "idempotency_key") {
        let prefixed = format!("{task_id}:{key}");
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM evidence WHERE task_id = ?1 AND idempotency_key IN (?2, ?3))",
                params![task_id, key, prefixed],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if exists {
            return true;
        }
        return false;
    }
    let fork_id = trimmed_text(verdict, "fork_id")
        .or_else(|| trimmed_text(evidence, "fork_id"))
        .unwrap_or("");
    let target_head = trimmed_text(verdict, "target_head")
        .or_else(|| trimmed_text(evidence, "target_head"))
        .or_else(|| trimmed_text(evidence, "head"))
        .unwrap_or("");
    let verdict_sha = teamd_core::evidence::canonical_verdict_sha256(verdict);
    let derived_key = format!("{fork_id}:{target_head}:{verdict_sha}");
    let prefixed = format!("{task_id}:{derived_key}");
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM evidence WHERE task_id = ?1 AND idempotency_key IN (?2, ?3))",
        params![task_id, derived_key, prefixed],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

fn is_task_author_or_submitter(conn: &Connection, task: &Value, host_id: &str) -> Result<bool, DbError> {
    if text(task, "created_by") == Some(host_id) {
        return Ok(true);
    }
    let task_id = text(task, "task_id").unwrap_or("");
    let verifier_handover: Option<String> = conn
        .query_row(
            "SELECT actor FROM task_audit
             WHERE task_id = ?1 AND event = 'transition'
               AND json_extract(detail, '$.to') = 'verifying'
             ORDER BY seq DESC LIMIT 1",
            [task_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(verifier_handover.as_deref() == Some(host_id))
}

/// Refuse a passing check that cannot prove an independent verifier on a different model.
pub(crate) fn check_independent(
    conn: &Connection,
    evidence: &Value,
    host_id: Option<&str>,
) -> Result<(), DbError> {
    let verdict = &evidence["verdict"];
    let decision = trimmed_text(verdict, "decision")
        .or_else(|| trimmed_text(evidence, "decision"))
        .unwrap_or("");
    if decision != "pass" {
        return Ok(());
    }
    let task_id = trimmed_text(evidence, "task_id").unwrap_or("");
    let task = match db::get_task(conn, task_id)? {
        Some(task) => task,
        None => return Ok(()),
    };
    if is_already_ingested(conn, task_id, evidence) {
        return Ok(());
    }
    let worker = worker(conn, &task)?;
    // When another agent actually worked on the task, only that worker is barred from passing it.
    // The author/submitter guard applies only when no worker device is recorded.
    let same_host = match (host_id, &worker) {
        (Some(h), Some(w)) => w == h,
        (Some(h), None) => is_task_author_or_submitter(conn, &task, h)?,
        (None, _) => false,
    };
    if same_host {
        return Err(DbError::Conflict(format!(
            "You did the work of task {task_id}, so you cannot pass it yourself. Set it to \
             `verifying` and leave it there; another agent, with its own token and on a \
             different model, checks it and calls submit_evidence."
        )));
    }
    let status = text(&task, "status").unwrap_or("");
    if worker.is_none() && text(&task, "assignee_id").is_none() && status != "verifying" {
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
    if names_model {
        return Ok(());
    }
    Err(DbError::Validation(format!(
        "Say in coder_model which model did the work of task {task_id}. It has to be a \
         different model than yours, because an agent cannot pass its own work."
    )))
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
    let hands_over = status == "verifying"
        && text(&task, "status") != Some("verifying")
        && worker(conn, &task)?.is_none();
    if !hands_over && !CLAIM_STATUSES.contains(&status) {
        return db::transition_task(conn, task_id, status, actor, close_reason, None, None);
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
    state_machine::record_heartbeat(
        conn,
        task_id,
        host_id,
        &me,
        None,
        Some(CLAIM_PHASE),
        "coding",
        None,
    )
}

/// Pick what the caller can work on now: its own open tasks first, then free ones by
/// priority. Finished work of other agents that still needs a check, and tasks that only
/// wait for others, are returned separately.
pub(super) fn next_tasks(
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
        let status = text(&task, "status").unwrap_or("").to_string();
        if status == "verifying" {
            if host_id.is_none() || worker(conn, &task)?.as_deref() != host_id {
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
        let mine = host_id.is_some()
            && (text(&task, "assignee_host") == host_id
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
        if check_claimable(conn, &task, host_id, now).is_ok() {
            ready.push((mine, task));
        } else if !in_progress {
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
        (!mine, text(task, "priority").unwrap_or("P9").to_string())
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
