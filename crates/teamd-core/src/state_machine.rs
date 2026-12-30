//! Task state machine, assignment guards, heartbeat handling, and lease watchdog.
//!
//! Matches the Python reference implementation (`teamd/state_machine.py`)
//! in transition rules, lease TTLs, audit events, and error semantics.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rusqlite::{params, params_from_iter, types::Value as SqlValue, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::db::{
    check_not_a_proposal, check_not_human_assigned, connect, create_thread, get_task, now_ms,
    with_transaction, DbError, ACTIVE_TASK_STATUSES,
};

pub const TERMINAL_STATES: &[&str] = &["done", "cancelled", "human_closed"];

pub use teamd_invariants::{
    TTL_ACCEPTED_MS, TTL_DISPATCHED_MS, TTL_RUNNING_CODING_MS, TTL_RUNNING_EXPLORE_MS,
    TTL_VERIFYING_MS,
};

pub const MAX_ATTEMPTS: i64 = 3;
pub const MAX_REWORKS: i64 = 2;

/// Map a string task status into the formally verified `teamd_invariants` status code.
pub fn status_to_code(status: &str) -> u8 {
    match status {
        "queued" => teamd_invariants::STATUS_QUEUED,
        "dispatched" => teamd_invariants::STATUS_DISPATCHED,
        "accepted" => teamd_invariants::STATUS_ACCEPTED,
        "running" => teamd_invariants::STATUS_RUNNING,
        "verifying" => teamd_invariants::STATUS_VERIFYING,
        "verified" => teamd_invariants::STATUS_VERIFIED,
        "requeued" => teamd_invariants::STATUS_REQUEUED,
        "blocked" => teamd_invariants::STATUS_BLOCKED,
        "done" => teamd_invariants::STATUS_DONE,
        "cancelled" => teamd_invariants::STATUS_CANCELLED,
        "human_closed" => teamd_invariants::STATUS_HUMAN_CLOSED,
        _ => teamd_invariants::STATUS_UNKNOWN,
    }
}

pub type SweepEventCallback = Arc<dyn Fn(&[Value]) + Send + Sync>;
pub type NowFn = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Return the allowed destination statuses for a given source status.
pub fn allowed_transitions(src: &str) -> &'static [&'static str] {
    match src {
        "queued" => &["dispatched", "blocked", "cancelled", "human_closed"],
        "dispatched" => &[
            "accepted",
            "running",
            "requeued",
            "blocked",
            "cancelled",
            "human_closed",
        ],
        "accepted" => &["running", "requeued", "blocked", "cancelled", "human_closed"],
        "running" => &[
            "verifying",
            "requeued",
            "blocked",
            "cancelled",
            "human_closed",
        ],
        "verifying" => &[
            "verified",
            "running",
            "requeued",
            "blocked",
            "cancelled",
            "human_closed",
        ],
        "verified" => &["done", "requeued", "blocked", "cancelled", "human_closed"],
        "requeued" => &["queued", "blocked", "cancelled", "human_closed"],
        "blocked" => &["queued", "requeued", "cancelled", "human_closed"],
        "done" | "cancelled" | "human_closed" => &[],
        _ => &[],
    }
}

/// Return `true` if transitioning from `src` to `dst` is allowed.
///
/// Delegates to the Google Anneal-verified `teamd_invariants::can_transition_code` kernel.
pub fn can_transition(src: &str, dst: &str) -> bool {
    teamd_invariants::can_transition_code(status_to_code(src), status_to_code(dst))
}

/// Validate a transition, returning `DbError::Conflict` if disallowed.
pub fn assert_transition(src: &str, dst: &str) -> Result<(), DbError> {
    if !can_transition(src, dst) {
        return Err(DbError::Conflict(format!(
            "Transition not allowed: '{src}' -> '{dst}'"
        )));
    }
    Ok(())
}

/// Map a `DbError` to an HTTP status code (400 / 404 / 409 / 500).
pub fn db_error_status_code(err: &DbError) -> u16 {
    match err {
        DbError::Validation(_) => 400,
        DbError::NotFound(_) => 404,
        DbError::Conflict(_) => 409,
        DbError::Sqlite(_) => 500,
    }
}

/// Compute the lease expiration timestamp (epoch ms) for a given status.
///
/// Delegates TTL lookup to the Google Anneal-verified `teamd_invariants::lease_ttl_ms` kernel.
pub fn compute_lease_until(status: &str, now: i64, task_kind: &str) -> Option<i64> {
    let ttl = teamd_invariants::lease_ttl_ms(status_to_code(status), task_kind == "explore");
    if ttl > 0 {
        now.checked_add(ttl)
    } else {
        None
    }
}

fn parse_json_string_list(raw: Option<&str>) -> Vec<String> {
    let Some(s) = raw else {
        return Vec::new();
    };
    match serde_json::from_str::<Value>(s) {
        Ok(Value::Array(arr)) => arr
            .into_iter()
            .filter_map(|v| match v {
                Value::String(item) => Some(item),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn append_audit(
    conn: &Connection,
    task_id: &str,
    at: i64,
    actor: &str,
    event: &str,
    detail: &Value,
) -> Result<(), DbError> {
    let detail_str = serde_json::to_string(detail).unwrap_or_else(|_| "{}".to_string());
    conn.execute(
        "INSERT INTO task_audit (task_id, at, actor, event, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![task_id, at, actor, event, detail_str],
    )?;
    Ok(())
}

/// Assign a task to an active member with capacity, area approval, and dependency checks.
///
/// If `broker_msg_id` is provided, transitions the task to `dispatched` with a 10-minute lease.
/// Otherwise keeps status `queued` while recording the assignee.
pub fn assign_task(
    conn: &Connection,
    task_id: &str,
    assignee_id: &str,
    verifier_id: Option<&str>,
    actor: &str,
    broker_msg_id: Option<i64>,
    now: Option<i64>,
) -> Result<Value, DbError> {
    let ts = now.unwrap_or_else(now_ms);

    with_transaction(conn, |c| {
        let task_row: Option<(String, String, Option<String>, Option<String>, Option<i64>)> = c
            .query_row(
                "SELECT status, area_id, depends_on, verifier_id, broker_msg_id FROM tasks WHERE task_id = ?1",
                [task_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;

        let (cur_status, area_id, depends_on_raw, existing_verifier, existing_broker_msg_id) =
            task_row.ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;

        if TERMINAL_STATES.contains(&cur_status.as_str()) {
            return Err(DbError::Conflict(format!(
                "Cannot assign task {task_id} in terminal state '{cur_status}'."
            )));
        }

        let assignee_host: Option<String> = c
            .query_row(
                "SELECT host_id FROM members WHERE peer_id = ?1",
                [assignee_id],
                |r| r.get(0),
            )
            .optional()?;
        check_not_a_proposal(c, task_id, assignee_host.as_deref())?;
        check_not_human_assigned(c, task_id)?;

        let (new_status, lease_until) = if broker_msg_id.is_some() {
            assert_transition(&cur_status, "dispatched")?;
            ("dispatched", compute_lease_until("dispatched", ts, "coding"))
        } else {
            if cur_status != "queued" {
                return Err(DbError::Conflict(format!(
                    "Cannot assign task {task_id} without broker_msg_id from status '{cur_status}'."
                )));
            }
            ("queued", None)
        };

        // 1. Area must be approved
        let area_approved_by: Option<Option<String>> = c
            .query_row(
                "SELECT approved_by FROM areas WHERE area_id = ?1",
                [&area_id],
                |r| r.get(0),
            )
            .optional()?;
        if !matches!(area_approved_by, Some(Some(_))) {
            return Err(DbError::Validation(format!(
                "Area '{area_id}' is not approved (approved_by IS NULL)."
            )));
        }

        // 2. All depends_on tasks must be done
        let deps = parse_json_string_list(depends_on_raw.as_deref());
        if !deps.is_empty() {
            let placeholders = vec!["?"; deps.len()].join(",");
            let sql = format!(
                "SELECT task_id, status FROM tasks WHERE task_id IN ({placeholders})"
            );
            let mut stmt = c.prepare(&sql)?;
            let params_vec: Vec<SqlValue> = deps.iter().cloned().map(SqlValue::Text).collect();
            let mut rows = stmt.query(params_from_iter(params_vec))?;
            let mut dep_status_map: HashMap<String, String> = HashMap::new();
            while let Some(r) = rows.next()? {
                dep_status_map.insert(r.get::<_, String>(0)?, r.get::<_, String>(1)?);
            }
            let unfinished: Vec<String> = deps
                .into_iter()
                .filter(|dep_id| dep_status_map.get(dep_id).map(String::as_str) != Some("done"))
                .collect();
            if !unfinished.is_empty() {
                let cancelled: Vec<String> = unfinished
                    .iter()
                    .filter(|dep_id| {
                        dep_status_map.get(*dep_id).map(String::as_str) == Some("cancelled")
                    })
                    .cloned()
                    .collect();
                if !cancelled.is_empty() {
                    return Err(DbError::Validation(format!(
                        "Task {task_id} has cancelled dependencies ({}); update depends_on or cancel this task (unfinished: {}).",
                        cancelled.join(", "),
                        unfinished.join(", ")
                    )));
                }
                return Err(DbError::Validation(format!(
                    "Task {task_id} has unfinished dependencies: {}",
                    unfinished.join(", ")
                )));
            }
        }

        // 3. Assignee must be active and have available capacity
        let member_row: Option<(i64, i64)> = c
            .query_row(
                "SELECT active, capacity FROM members WHERE peer_id = ?1",
                [assignee_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (member_active, member_capacity) =
            member_row.ok_or_else(|| DbError::Validation(format!("Unknown member: {assignee_id}")))?;
        if member_active != 1 {
            return Err(DbError::Validation(format!(
                "Member '{assignee_id}' is not active."
            )));
        }

        let mut ordered_params: Vec<SqlValue> = vec![
            SqlValue::Text(assignee_id.to_string()),
            SqlValue::Text(task_id.to_string()),
        ];
        for s in ACTIVE_TASK_STATUSES {
            ordered_params.push(SqlValue::Text((*s).to_string()));
        }
        let indexed_placeholders: Vec<String> = (3..3 + ACTIVE_TASK_STATUSES.len())
            .map(|i| format!("?{i}"))
            .collect();
        let count_sql = format!(
            "SELECT COUNT(*) FROM tasks WHERE assignee_id = ?1 AND status IN ({}) AND task_id != ?2",
            indexed_placeholders.join(",")
        );
        let active_count: i64 = c.query_row(&count_sql, params_from_iter(ordered_params), |r| r.get(0))?;
        if active_count >= member_capacity {
            return Err(DbError::Validation(format!(
                "Member '{assignee_id}' capacity exceeded ({active_count}/{member_capacity})."
            )));
        }

        // Optional verifier check
        if let Some(vid) = verifier_id {
            let verifier_active: Option<i64> = c
                .query_row(
                    "SELECT active FROM members WHERE peer_id = ?1",
                    [vid],
                    |r| r.get(0),
                )
                .optional()?;
            if verifier_active != Some(1) {
                return Err(DbError::Validation(format!(
                    "Verifier '{vid}' does not exist or is inactive."
                )));
            }
        }

        let effective_verifier = verifier_id.map(str::to_string).or(existing_verifier);
        let effective_broker_msg_id = broker_msg_id.or(existing_broker_msg_id);

        c.execute(
            "UPDATE tasks
             SET assignee_id = ?1,
                 assignee_kind = 'agent',
                 assignee_person_id = NULL,
                 verifier_id = ?2,
                 status = ?3,
                 broker_msg_id = ?4,
                 lease_until = ?5,
                 last_progress_at = ?6,
                 updated_at = ?6,
                 version = version + 1
             WHERE task_id = ?7",
            params![
                assignee_id,
                effective_verifier,
                new_status,
                effective_broker_msg_id,
                lease_until,
                ts,
                task_id,
            ],
        )?;

        append_audit(
            c,
            task_id,
            ts,
            actor,
            if broker_msg_id.is_some() {
                "dispatched"
            } else {
                "assigned"
            },
            &json!({
                "from": cur_status,
                "to": new_status,
                "assignee_id": assignee_id,
                "verifier_id": effective_verifier,
                "broker_msg_id": broker_msg_id,
                "lease_until": lease_until,
            }),
        )?;

        Ok(())
    })?;

    get_task(conn, task_id)?.ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))
}

/// Process a reporter heartbeat for an active task.
///
/// - Transitions `dispatched`/`accepted` directly to `running` when `fork_id` is supplied.
/// - Rejects stale heartbeats from a mismatched `fork_id` or non-active task by
///   recording a `late_heartbeat` audit entry without mutating task state.
/// - Refreshes `last_heartbeat` and `lease_until` for active tasks.
#[allow(clippy::too_many_arguments)]
pub fn record_heartbeat(
    conn: &Connection,
    task_id: &str,
    host_id: &str,
    peer_id: &str,
    fork_id: Option<&str>,
    phase: Option<&str>,
    task_kind: &str,
    now: Option<i64>,
) -> Result<Value, DbError> {
    record_heartbeat_with_head(
        conn,
        task_id,
        host_id,
        peer_id,
        fork_id,
        phase,
        task_kind,
        None,
        Some(host_id),
        false,
        None,
        None,
        now,
    )
}

/// Process a reporter heartbeat and optionally record link metadata (`fork_id_host`, `target_head`).
#[allow(clippy::too_many_arguments)]
pub fn record_heartbeat_with_head(
    conn: &Connection,
    task_id: &str,
    host_id: &str,
    peer_id: &str,
    fork_id: Option<&str>,
    phase: Option<&str>,
    task_kind: &str,
    target_head: Option<&str>,
    fork_id_host: Option<&str>,
    is_human: bool,
    target_head_stage: Option<&str>,
    target_head_source: Option<&str>,
    now: Option<i64>,
) -> Result<Value, DbError> {
    let ts = now.unwrap_or_else(now_ms);
    let clean_fork_host = fork_id_host.map(str::trim).filter(|s| !s.is_empty());

    with_transaction(conn, |c| {
        let row: Option<(String, Option<String>)> = c
            .query_row(
                "SELECT status, fork_id FROM tasks WHERE task_id = ?1",
                [task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;

        let (cur_status, cur_fork_id) =
            row.ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;

        if !ACTIVE_TASK_STATUSES.contains(&cur_status.as_str()) {
            append_audit(
                c,
                task_id,
                ts,
                peer_id,
                "late_heartbeat",
                &json!({
                    "reason": "task_not_active",
                    "status": cur_status,
                    "host_id": host_id,
                    "peer_id": peer_id,
                    "fork_id": fork_id,
                    "current_fork_id": cur_fork_id,
                    "phase": phase,
                }),
            )?;
        } else if let (Some(incoming_fk), Some(existing_fk)) = (fork_id, cur_fork_id.as_deref()) {
            if incoming_fk != existing_fk {
                append_audit(
                    c,
                    task_id,
                    ts,
                    peer_id,
                    "late_heartbeat",
                    &json!({
                        "reason": "fork_id_mismatch",
                        "status": cur_status,
                        "host_id": host_id,
                        "peer_id": peer_id,
                        "fork_id": fork_id,
                        "current_fork_id": cur_fork_id,
                        "phase": phase,
                    }),
                )?;
                return Ok(());
            }
            apply_active_heartbeat(
                c,
                task_id,
                host_id,
                peer_id,
                &cur_status,
                cur_fork_id,
                fork_id,
                phase,
                task_kind,
                target_head,
                clean_fork_host,
                is_human,
                target_head_stage,
                target_head_source,
                ts,
            )?;
        } else {
            apply_active_heartbeat(
                c,
                task_id,
                host_id,
                peer_id,
                &cur_status,
                cur_fork_id,
                fork_id,
                phase,
                task_kind,
                target_head,
                clean_fork_host,
                is_human,
                target_head_stage,
                target_head_source,
                ts,
            )?;
        }

        Ok(())
    })?;

    get_task(conn, task_id)?.ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))
}

#[allow(clippy::too_many_arguments)]
fn apply_active_heartbeat(
    c: &Connection,
    task_id: &str,
    host_id: &str,
    peer_id: &str,
    cur_status: &str,
    cur_fork_id: Option<String>,
    fork_id: Option<&str>,
    phase: Option<&str>,
    task_kind: &str,
    target_head: Option<&str>,
    fork_id_host: Option<&str>,
    is_human: bool,
    target_head_stage: Option<&str>,
    target_head_source: Option<&str>,
    ts: i64,
) -> Result<(), DbError> {
    let (new_status, new_fork_id, fork_id_written) =
        if matches!(cur_status, "dispatched" | "accepted") && fork_id.is_some() {
            assert_transition(cur_status, "running")?;
            let changed = cur_fork_id.as_deref() != fork_id;
            (
                "running".to_string(),
                fork_id.map(str::to_string),
                changed || cur_fork_id.is_none(),
            )
        } else if cur_fork_id.is_none() && fork_id.is_some() {
            (cur_status.to_string(), fork_id.map(str::to_string), true)
        } else {
            (cur_status.to_string(), cur_fork_id, false)
        };

    let new_lease = compute_lease_until(&new_status, ts, task_kind);
    let made_progress = fork_id_written || new_status != cur_status;
    if fork_id_written {
        c.execute(
            "UPDATE tasks
             SET status = ?1,
                 fork_id = ?2,
                 fork_id_host = ?3,
                 fork_id_at = ?4,
                 last_heartbeat = ?5,
                 last_progress_at = ?5,
                 lease_until = ?6,
                 updated_at = ?7
             WHERE task_id = ?8",
            params![new_status, new_fork_id, fork_id_host, ts, ts, new_lease, ts, task_id],
        )?;
    } else if made_progress {
        c.execute(
            "UPDATE tasks
             SET status = ?1,
                 fork_id = ?2,
                 last_heartbeat = ?3,
                 last_progress_at = ?3,
                 lease_until = ?4,
                 updated_at = ?5
             WHERE task_id = ?6",
            params![new_status, new_fork_id, ts, new_lease, ts, task_id],
        )?;
    } else {
        // Keep-alive heartbeat: NEVER overwrite last_progress_at.
        c.execute(
            "UPDATE tasks
             SET status = ?1,
                 fork_id = ?2,
                 last_heartbeat = ?3,
                 lease_until = ?4,
                 updated_at = ?5
             WHERE task_id = ?6",
            params![new_status, new_fork_id, ts, new_lease, ts, task_id],
        )?;
    }
    if let Some(head) = target_head {
        crate::db::set_task_target_head(
            c,
            task_id,
            head,
            peer_id,
            fork_id_host,
            is_human,
            target_head_stage,
            target_head_source,
            ts,
        )?;
    }
    c.execute(
        "UPDATE devices SET last_seen_at = ?1 WHERE host_id = ?2",
        params![ts, host_id],
    )?;

    append_audit(
        c,
        task_id,
        ts,
        peer_id,
        "heartbeat",
        &json!({
            "from": cur_status,
            "to": new_status,
            "host_id": host_id,
            "peer_id": peer_id,
            "fork_id": new_fork_id,
            "phase": phase,
            "task_kind": task_kind,
            "lease_until": new_lease,
        }),
    )?;
    Ok(())
}

struct ExpiredTaskRow {
    task_id: String,
    project_id: String,
    area_id: String,
    milestone_id: Option<String>,
    title: String,
    status: String,
    attempt: i64,
    assignee_id: Option<String>,
    fork_id: Option<String>,
    lease_until: Option<i64>,
}

/// Statuses whose expired lease means that an agent went silent before finishing.
///
/// `verifying` is left out: the work exists and only its check is missing, so handing the
/// task on would have it done again. It stays, and the inbox shows the check as overdue.
const REQUEUED_ON_EXPIRY: &[&str] = &["dispatched", "accepted", "running"];

/// Sweep tasks whose active lease has expired.
///
/// - If `attempt + 1 < MAX_ATTEMPTS`: transitions through `requeued` back to `queued`,
///   incrementing `attempt` and clearing `lease_until`, `fork_id`, `assignee_id`, and `broker_msg_id`.
/// - If `attempt + 1 >= MAX_ATTEMPTS`: transitions to `blocked`, logs `attempts_exhausted`,
///   and opens a critical `needs_human` blocker thread if none is already open.
pub fn sweep_expired_leases(
    conn: &Connection,
    now: Option<i64>,
    on_event: Option<&dyn Fn(&[Value])>,
) -> Result<Vec<Value>, DbError> {
    let ts = now.unwrap_or_else(now_ms);
    let mut events: Vec<Value> = Vec::new();

    with_transaction(conn, |c| {
        let placeholders: Vec<String> = (2..2 + REQUEUED_ON_EXPIRY.len())
            .map(|i| format!("?{i}"))
            .collect();
        let sql = format!(
            "SELECT task_id, project_id, area_id, milestone_id, title, status, attempt, assignee_id, fork_id, lease_until
             FROM tasks
             WHERE status IN ({})
               AND (assignee_kind IS NULL OR assignee_kind != 'human')
               AND lease_until IS NOT NULL
               AND lease_until <= ?1
             ORDER BY lease_until ASC, task_id ASC",
            placeholders.join(",")
        );
        let mut query_params: Vec<SqlValue> = Vec::with_capacity(REQUEUED_ON_EXPIRY.len() + 1);
        query_params.push(SqlValue::Integer(ts));
        for s in REQUEUED_ON_EXPIRY {
            query_params.push(SqlValue::Text((*s).to_string()));
        }

        let mut stmt = c.prepare(&sql)?;
        let expired_rows: Vec<ExpiredTaskRow> = stmt
            .query_map(params_from_iter(query_params), |r| {
                Ok(ExpiredTaskRow {
                    task_id: r.get(0)?,
                    project_id: r.get(1)?,
                    area_id: r.get(2)?,
                    milestone_id: r.get(3)?,
                    title: r.get(4)?,
                    status: r.get(5)?,
                    attempt: r.get(6)?,
                    assignee_id: r.get(7)?,
                    fork_id: r.get(8)?,
                    lease_until: r.get(9)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        for row in expired_rows {
            let next_attempt = row.attempt + 1;

            append_audit(
                c,
                &row.task_id,
                ts,
                "teamd",
                "lease_expired",
                &json!({
                    "from": row.status,
                    "attempt": row.attempt,
                    "assignee_id": row.assignee_id,
                    "fork_id": row.fork_id,
                    "lease_until": row.lease_until,
                }),
            )?;

            if next_attempt < MAX_ATTEMPTS {
                assert_transition(&row.status, "requeued")?;
                assert_transition("requeued", "queued")?;

                c.execute(
                    "UPDATE tasks
                     SET status = 'queued',
                         attempt = ?1,
                         lease_until = NULL,
                         fork_id = NULL,
                         fork_id_host = NULL,
                         fork_id_at = NULL,
                         target_head = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head END,
                         target_head_source = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head_source END,
                         target_head_host = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head_host END,
                         target_head_at = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head_at END,
                         target_head_stage = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head_stage END,
                         assignee_id = NULL,
                         broker_msg_id = NULL,
                         updated_at = ?2,
                         version = version + 1
                     WHERE task_id = ?3",
                    params![next_attempt, ts, row.task_id],
                )?;

                append_audit(
                    c,
                    &row.task_id,
                    ts,
                    "teamd",
                    "requeued",
                    &json!({
                        "from": row.status,
                        "via": "requeued",
                        "to": "queued",
                        "attempt": next_attempt,
                        "previous_assignee_id": row.assignee_id,
                        "previous_fork_id": row.fork_id,
                    }),
                )?;

                events.push(json!({
                    "type": "task_requeued",
                    "task_id": row.task_id,
                    "from_status": row.status,
                    "to_status": "queued",
                    "attempt": next_attempt,
                    "previous_assignee_id": row.assignee_id,
                    "previous_fork_id": row.fork_id,
                    "at": ts,
                }));
            } else {
                assert_transition(&row.status, "blocked")?;

                c.execute(
                    "UPDATE tasks
                     SET status = 'blocked',
                         attempt = ?1,
                         lease_until = NULL,
                         updated_at = ?2,
                         version = version + 1
                     WHERE task_id = ?3",
                    params![next_attempt, ts, row.task_id],
                )?;

                append_audit(
                    c,
                    &row.task_id,
                    ts,
                    "teamd",
                    "attempts_exhausted",
                    &json!({
                        "from": row.status,
                        "to": "blocked",
                        "attempt": next_attempt,
                        "max_attempts": MAX_ATTEMPTS,
                        "assignee_id": row.assignee_id,
                        "fork_id": row.fork_id,
                    }),
                )?;

                let open_blocker: Option<String> = c
                    .query_row(
                        "SELECT thread_id FROM threads
                         WHERE task_id = ?1
                           AND kind = 'blocker'
                           AND status IN ('open', 'needs_human')
                         LIMIT 1",
                        [&row.task_id],
                        |r| r.get(0),
                    )
                    .optional()?;

                let thread_id = if let Some(tid) = open_blocker {
                    tid
                } else {
                    let created = create_thread(
                        c,
                        &json!({
                            "project_id": row.project_id,
                            "area_id": row.area_id,
                            "related_areas": [row.area_id],
                            "milestone_id": row.milestone_id,
                            "task_id": row.task_id,
                            "kind": "blocker",
                            "severity": "critical",
                            "status": "needs_human",
                            "title": format!("[blocked] {} (attempts {next_attempt}/{MAX_ATTEMPTS})", row.title),
                            "created_by": "teamd",
                            "body": format!(
                                "과제 {}가 임대 만료로 최대 시도 횟수({}회)에 도달해 '{}'에서 'blocked'로 전이되었습니다.",
                                row.task_id, MAX_ATTEMPTS, row.status
                            ),
                            "evidence_ref": format!("task:{}", row.task_id),
                        }),
                    )?;
                    created
                        .get("thread_id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                };

                events.push(json!({
                    "type": "task_blocked",
                    "task_id": row.task_id,
                    "from_status": row.status,
                    "to_status": "blocked",
                    "attempt": next_attempt,
                    "thread_id": thread_id,
                    "at": ts,
                }));
            }
        }

        Ok(())
    })?;

    if !events.is_empty() {
        if let Some(cb) = on_event {
            cb(&events);
        }
    }

    Ok(events)
}

/// Background thread that periodically sweeps expired task leases.
pub struct LeaseWatchdog {
    db_path: PathBuf,
    interval: Duration,
    on_event: Option<SweepEventCallback>,
    now_fn: Option<NowFn>,
    stop_pair: Arc<(Mutex<bool>, Condvar)>,
    running: Arc<AtomicBool>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl LeaseWatchdog {
    pub fn new(
        db_path: impl Into<PathBuf>,
        interval: Duration,
        on_event: Option<SweepEventCallback>,
        now_fn: Option<NowFn>,
    ) -> Self {
        Self {
            db_path: db_path.into(),
            interval,
            on_event,
            now_fn,
            stop_pair: Arc::new((Mutex::new(false), Condvar::new())),
            running: Arc::new(AtomicBool::new(false)),
            handle: Mutex::new(None),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn start(&self) {
        let mut guard = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() && self.running.load(Ordering::SeqCst) {
            return;
        }
        {
            let (lock, _) = &*self.stop_pair;
            let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
            *stopped = false;
        }
        self.running.store(true, Ordering::SeqCst);

        let db_path = self.db_path.clone();
        let interval = self.interval;
        let on_event = self.on_event.clone();
        let now_fn = self.now_fn.clone();
        let stop_pair = self.stop_pair.clone();
        let running = self.running.clone();

        let thread = thread::Builder::new()
            .name("teamd-lease-watchdog".to_string())
            .spawn(move || {
                if let Ok(conn) = connect(&db_path) {
                    loop {
                        {
                            let (lock, _) = &*stop_pair;
                            let stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
                            if *stopped {
                                break;
                            }
                        }
                        let now = now_fn.as_ref().map(|f| f());
                        let cb_ref = on_event
                            .as_ref()
                            .map(|cb| cb.as_ref() as &dyn Fn(&[Value]));
                        let _ = sweep_expired_leases(&conn, now, cb_ref);

                        let (lock, cvar) = &*stop_pair;
                        let stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if *stopped {
                            break;
                        }
                        let (stopped_after, _) = cvar
                            .wait_timeout(stopped, interval)
                            .unwrap_or_else(|e| e.into_inner());
                        if *stopped_after {
                            break;
                        }
                    }
                }
                running.store(false, Ordering::SeqCst);
            })
            .expect("spawn teamd-lease-watchdog thread");

        *guard = Some(thread);
    }

    pub fn stop(&self) {
        {
            let (lock, cvar) = &*self.stop_pair;
            let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
            *stopped = true;
            cvar.notify_all();
        }
        let handle = {
            let mut guard = self.handle.lock().unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(h) = handle {
            let _ = h.join();
        }
        self.running.store(false, Ordering::SeqCst);
    }
}

impl Drop for LeaseWatchdog {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{init_db, list_task_audit, VALID_TASK_STATUSES};
    use std::collections::HashSet;
    use std::path::Path;
    use std::sync::mpsc;

    const BASE_TS: i64 = 1_700_000_000_000;

    fn setup_fixture_db(conn: &Connection, base_ts: i64) {
        init_db(conn).expect("init_db");
        with_transaction(conn, |c| {
            c.execute(
                "INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at)
                 VALUES ('proj-1', 'owner/repo', 'main', 1, 20, ?1)",
                [base_ts],
            )?;
            c.execute(
                "INSERT INTO milestones (milestone_id, project_id, title, goal_criteria, due_at, status, created_at, updated_at)
                 VALUES ('M1', 'proj-1', 'Milestone 1', 'All green', ?1, 'active', ?2, ?2)",
                params![base_ts + 86_400_000, base_ts],
            )?;
            c.execute(
                "INSERT INTO devices (host_id, display_name, tailscale_ip, token_hash, status, last_seen_at, created_at)
                 VALUES ('host-a1', 'A1', '100.64.0.1', 'hash-a1', 'active', ?1, ?1)",
                [base_ts],
            )?;
            for (peer_id, agent_id, display_name, role, capacity, active) in [
                ("coder-1", "agent-c1", "Coder 1", "coder", 1_i64, 1_i64),
                ("coder-2", "agent-c2", "Coder 2", "coder", 2_i64, 1_i64),
                ("coder-inactive", "agent-c3", "Inactive", "coder", 2_i64, 0_i64),
                ("verifier-1", "agent-v1", "Verifier 1", "verifier", 2_i64, 1_i64),
            ] {
                c.execute(
                    "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
                     VALUES (?1, 'host-a1', ?2, ?3, ?4, '[]', ?5, ?6, ?7)",
                    params![peer_id, agent_id, display_name, role, capacity, active, base_ts],
                )?;
            }
            c.execute(
                "INSERT INTO areas (
                    area_id, project_id, name, scope_globs, branch, branch_mode,
                    owner_host_id, base_commit, merge_order, branch_state,
                    approved_by, approved_at, created_at
                ) VALUES ('area-api', 'proj-1', 'api', '[\"src/api/**\"]', 'area/api', 'two_tier', 'host-a1', 'abc1234', '[]', 'active', 'human', ?1, ?1)",
                [base_ts],
            )?;
            c.execute(
                "INSERT INTO areas (
                    area_id, project_id, name, scope_globs, branch, branch_mode,
                    owner_host_id, base_commit, merge_order, branch_state,
                    approved_by, approved_at, created_at
                ) VALUES ('area-unapproved', 'proj-1', 'infra', '[\"infra/**\"]', 'area/infra', 'two_tier', 'host-a1', 'abc1234', '[]', 'active', NULL, NULL, ?1)",
                [base_ts],
            )?;
            Ok(())
        })
        .expect("setup fixture");
    }

    fn insert_task(
        conn: &Connection,
        task_id: &str,
        area_id: &str,
        status: &str,
        depends_on: &[&str],
        assignee_id: Option<&str>,
        attempt: i64,
        fork_id: Option<&str>,
        lease_until: Option<i64>,
        ts: i64,
    ) {
        let deps_json = serde_json::to_string(depends_on).unwrap();
        let title = format!("Task {task_id}");
        with_transaction(conn, |c| {
            c.execute(
                "INSERT INTO tasks (
                    task_id, project_id, milestone_id, area_id, title, priority,
                    depends_on, assignee_id, status, attempt, fork_id, lease_until,
                    created_by, created_at, updated_at
                ) VALUES (?1, 'proj-1', 'M1', ?2, ?3, 'P1', ?4, ?5, ?6, ?7, ?8, ?9, 'human', ?10, ?10)",
                params![
                    task_id,
                    area_id,
                    title,
                    deps_json,
                    assignee_id,
                    status,
                    attempt,
                    fork_id,
                    lease_until,
                    ts
                ],
            )?;
            Ok(())
        })
        .expect("insert task");
    }

    #[test]
    fn test_allowed_and_disallowed_transitions() {
        let terminal: HashSet<&str> = TERMINAL_STATES.iter().copied().collect();
        let expected_terminal: HashSet<&str> =
            ["done", "cancelled", "human_closed"].into_iter().collect();
        assert_eq!(terminal, expected_terminal);
        assert_eq!(MAX_ATTEMPTS, 3);
        assert_eq!(MAX_REWORKS, 2);

        for s in VALID_TASK_STATUSES {
            if !terminal.contains(s) {
                assert!(!allowed_transitions(s).is_empty(), "Missing transitions for {s}");
            }
        }

        let valid_pairs = [
            ("queued", "dispatched"),
            ("dispatched", "accepted"),
            ("dispatched", "running"),
            ("accepted", "running"),
            ("running", "verifying"),
            ("verifying", "verified"),
            ("verified", "done"),
            ("running", "requeued"),
            ("requeued", "queued"),
            ("verifying", "blocked"),
            ("blocked", "queued"),
            ("queued", "cancelled"),
            ("running", "human_closed"),
        ];
        for (src, dst) in valid_pairs {
            assert!(can_transition(src, dst), "Expected {src} -> {dst} allowed");
            assert!(assert_transition(src, dst).is_ok());
        }

        let invalid_pairs = [
            ("queued", "running"),
            ("queued", "done"),
            ("dispatched", "done"),
            ("running", "done"),
            ("verifying", "done"),
            ("queued", "verified"),
            ("unknown_state", "queued"),
        ];
        for (src, dst) in invalid_pairs {
            assert!(!can_transition(src, dst), "Expected {src} -> {dst} disallowed");
            let err = assert_transition(src, dst).unwrap_err();
            assert_eq!(db_error_status_code(&err), 409);
        }
    }

    #[test]
    fn test_invariants_kernel_lockstep_with_string_table() {
        let mut all_statuses: Vec<&str> = VALID_TASK_STATUSES.to_vec();
        all_statuses.push("unknown_status");
        for &src in &all_statuses {
            assert_eq!(
                teamd_invariants::is_terminal_code(status_to_code(src)),
                TERMINAL_STATES.contains(&src),
                "terminal lockstep mismatch for {src}"
            );
            for &dst in &all_statuses {
                let expected = !TERMINAL_STATES.contains(&src)
                    && allowed_transitions(src).contains(&dst);
                assert_eq!(
                    can_transition(src, dst),
                    expected,
                    "transition lockstep mismatch for {src} -> {dst}"
                );
            }
        }
    }

    #[test]
    fn test_terminal_states_are_immutable() {
        for terminal in TERMINAL_STATES {
            for dst in VALID_TASK_STATUSES {
                assert!(
                    !can_transition(terminal, dst),
                    "Terminal state {terminal} must not transition to {dst}"
                );
                assert!(matches!(
                    assert_transition(terminal, dst),
                    Err(DbError::Conflict(_))
                ));
            }
        }
    }

    #[test]
    fn test_compute_lease_until() {
        let now = BASE_TS;
        assert_eq!(
            compute_lease_until("dispatched", now, "coding"),
            Some(now + TTL_DISPATCHED_MS)
        );
        assert_eq!(
            compute_lease_until("accepted", now, "coding"),
            Some(now + TTL_ACCEPTED_MS)
        );
        assert_eq!(
            compute_lease_until("running", now, "explore"),
            Some(now + TTL_RUNNING_EXPLORE_MS)
        );
        assert_eq!(
            compute_lease_until("running", now, "coding"),
            Some(now + TTL_RUNNING_CODING_MS)
        );
        assert_eq!(
            compute_lease_until("verifying", now, "coding"),
            Some(now + TTL_VERIFYING_MS)
        );

        for non_lease in [
            "queued",
            "verified",
            "done",
            "blocked",
            "requeued",
            "cancelled",
            "human_closed",
        ] {
            assert_eq!(compute_lease_until(non_lease, now, "coding"), None);
        }
    }

    #[test]
    fn test_assign_task_queued_and_dispatched() {
        let conn = connect(Path::new(":memory:")).unwrap();
        setup_fixture_db(&conn, BASE_TS);
        insert_task(&conn, "T-1", "area-api", "queued", &[], None, 0, None, None, BASE_TS);

        let t_assigned = assign_task(
            &conn,
            "T-1",
            "coder-1",
            Some("verifier-1"),
            "human",
            None,
            Some(BASE_TS + 1000),
        )
        .unwrap();
        assert_eq!(t_assigned["status"], "queued");
        assert_eq!(t_assigned["assignee_id"], "coder-1");
        assert_eq!(t_assigned["verifier_id"], "verifier-1");
        assert!(t_assigned["lease_until"].is_null());

        let t_disp = assign_task(
            &conn,
            "T-1",
            "coder-1",
            None,
            "teamd",
            Some(501),
            Some(BASE_TS + 2000),
        )
        .unwrap();
        assert_eq!(t_disp["status"], "dispatched");
        assert_eq!(t_disp["broker_msg_id"], 501);
        assert_eq!(
            t_disp["lease_until"],
            BASE_TS + 2000 + TTL_DISPATCHED_MS
        );

        let audits = list_task_audit(&conn, "T-1").unwrap();
        let events: Vec<&str> = audits
            .iter()
            .filter_map(|a| a.get("event").and_then(Value::as_str))
            .collect();
        assert_eq!(events, vec!["assigned", "dispatched"]);
    }

    #[test]
    fn test_assign_task_guards() {
        let conn = connect(Path::new(":memory:")).unwrap();
        setup_fixture_db(&conn, BASE_TS);

        // 1. Unapproved area rejected
        insert_task(
            &conn,
            "T-UNAPP",
            "area-unapproved",
            "queued",
            &[],
            None,
            0,
            None,
            None,
            BASE_TS,
        );
        let err = assign_task(&conn, "T-UNAPP", "coder-2", None, "human", Some(10), Some(BASE_TS))
            .unwrap_err();
        assert_eq!(db_error_status_code(&err), 400);

        // 2. Unfinished depends_on rejected
        insert_task(&conn, "T-DEP", "area-api", "running", &[], None, 0, None, None, BASE_TS);
        insert_task(
            &conn,
            "T-CHILD",
            "area-api",
            "queued",
            &["T-DEP"],
            None,
            0,
            None,
            None,
            BASE_TS,
        );
        assert!(matches!(
            assign_task(&conn, "T-CHILD", "coder-2", None, "human", Some(11), Some(BASE_TS)),
            Err(DbError::Validation(_))
        ));

        // Once dependency is done, assignment succeeds
        conn.execute("UPDATE tasks SET status = 'done' WHERE task_id = 'T-DEP'", [])
            .unwrap();
        let assigned =
            assign_task(&conn, "T-CHILD", "coder-2", None, "human", Some(12), Some(BASE_TS))
                .unwrap();
        assert_eq!(assigned["status"], "dispatched");

        // 3. Inactive member rejected
        insert_task(&conn, "T-INACT", "area-api", "queued", &[], None, 0, None, None, BASE_TS);
        assert!(matches!(
            assign_task(
                &conn,
                "T-INACT",
                "coder-inactive",
                None,
                "human",
                Some(13),
                Some(BASE_TS)
            ),
            Err(DbError::Validation(_))
        ));

        // 4. Capacity exceeded rejected (coder-1 has capacity=1)
        insert_task(&conn, "T-CAP1", "area-api", "queued", &[], None, 0, None, None, BASE_TS);
        insert_task(&conn, "T-CAP2", "area-api", "queued", &[], None, 0, None, None, BASE_TS);
        assign_task(&conn, "T-CAP1", "coder-1", None, "human", Some(14), Some(BASE_TS)).unwrap();
        assert!(matches!(
            assign_task(&conn, "T-CAP2", "coder-1", None, "human", Some(15), Some(BASE_TS)),
            Err(DbError::Validation(_))
        ));

        // 5. Terminal task assignment rejected with Conflict
        insert_task(&conn, "T-DONE", "area-api", "done", &[], None, 0, None, None, BASE_TS);
        let err = assign_task(&conn, "T-DONE", "coder-2", None, "human", Some(16), Some(BASE_TS))
            .unwrap_err();
        assert_eq!(db_error_status_code(&err), 409);

        // 6. Cancelled dependency produces explicit diagnostic message
        insert_task(&conn, "T-CDEP", "area-api", "cancelled", &[], None, 0, None, None, BASE_TS);
        insert_task(
            &conn,
            "T-CCHILD",
            "area-api",
            "queued",
            &["T-CDEP"],
            None,
            0,
            None,
            None,
            BASE_TS,
        );
        let err = assign_task(&conn, "T-CCHILD", "coder-2", None, "human", Some(17), Some(BASE_TS))
            .unwrap_err();
        assert_eq!(db_error_status_code(&err), 400);
        assert!(
            err.to_string().contains("cancelled dependencies (T-CDEP)"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_heartbeat_dispatched_to_running_and_late_fork_ignored() {
        let conn = connect(Path::new(":memory:")).unwrap();
        setup_fixture_db(&conn, BASE_TS);
        insert_task(&conn, "T-HB", "area-api", "queued", &[], None, 0, None, None, BASE_TS);
        assign_task(&conn, "T-HB", "coder-1", None, "human", Some(200), Some(BASE_TS)).unwrap();

        let t_run = record_heartbeat(
            &conn,
            "T-HB",
            "host-a1",
            "coder-1",
            Some("fk_new_01"),
            Some("exec"),
            "coding",
            Some(BASE_TS + 5_000),
        )
        .unwrap();
        assert_eq!(t_run["status"], "running");
        assert_eq!(t_run["fork_id"], "fk_new_01");
        assert_eq!(t_run["last_heartbeat"], BASE_TS + 5_000);
        assert_eq!(
            t_run["lease_until"],
            BASE_TS + 5_000 + TTL_RUNNING_CODING_MS
        );

        let t_refresh = record_heartbeat(
            &conn,
            "T-HB",
            "host-a1",
            "coder-1",
            Some("fk_new_01"),
            Some("exec"),
            "explore",
            Some(BASE_TS + 10_000),
        )
        .unwrap();
        assert_eq!(t_refresh["status"], "running");
        assert_eq!(t_refresh["last_heartbeat"], BASE_TS + 10_000);
        assert_eq!(
            t_refresh["lease_until"],
            BASE_TS + 10_000 + TTL_RUNNING_EXPLORE_MS
        );

        let t_late = record_heartbeat(
            &conn,
            "T-HB",
            "host-a1",
            "coder-2",
            Some("fk_old_99"),
            Some("exec"),
            "coding",
            Some(BASE_TS + 20_000),
        )
        .unwrap();
        assert_eq!(t_late["status"], "running");
        assert_eq!(t_late["fork_id"], "fk_new_01");
        assert_eq!(t_late["last_heartbeat"], BASE_TS + 10_000);
        assert_eq!(
            t_late["lease_until"],
            BASE_TS + 10_000 + TTL_RUNNING_EXPLORE_MS
        );

        let audits = list_task_audit(&conn, "T-HB").unwrap();
        let last = audits.last().unwrap();
        assert_eq!(last["event"], "late_heartbeat");
        assert_eq!(last["detail"]["reason"], "fork_id_mismatch");
        assert_eq!(last["detail"]["fork_id"], "fk_old_99");
        assert_eq!(last["detail"]["current_fork_id"], "fk_new_01");
    }

    #[test]
    fn test_lease_expiry_requeue_progression_then_blocked_with_blocker_thread() {
        let conn = connect(Path::new(":memory:")).unwrap();
        setup_fixture_db(&conn, BASE_TS);
        insert_task(&conn, "T-EXP", "area-api", "queued", &[], None, 1, None, None, BASE_TS);

        assign_task(&conn, "T-EXP", "coder-1", None, "human", Some(301), Some(BASE_TS)).unwrap();
        record_heartbeat(
            &conn,
            "T-EXP",
            "host-a1",
            "coder-1",
            Some("fk_attempt_1"),
            Some("exec"),
            "explore",
            Some(BASE_TS + 1_000),
        )
        .unwrap();

        assert!(sweep_expired_leases(&conn, Some(BASE_TS + 2_000), None)
            .unwrap()
            .is_empty());

        let emitted: Arc<Mutex<Vec<Vec<Value>>>> = Arc::new(Mutex::new(Vec::new()));
        let emitted_cb = emitted.clone();
        let exp_ts_1 = BASE_TS + 1_000 + TTL_RUNNING_EXPLORE_MS;
        let events_1 = sweep_expired_leases(
            &conn,
            Some(exp_ts_1),
            Some(&move |evts| {
                emitted_cb.lock().unwrap().push(evts.to_vec());
            }),
        )
        .unwrap();
        assert_eq!(events_1.len(), 1);
        assert_eq!(events_1[0]["type"], "task_requeued");
        assert_eq!(events_1[0]["attempt"], 2);
        assert_eq!(emitted.lock().unwrap().len(), 1);

        let after_1 = get_task(&conn, "T-EXP").unwrap().unwrap();
        assert_eq!(after_1["status"], "queued");
        assert_eq!(after_1["attempt"], 2);
        assert!(after_1["lease_until"].is_null());
        assert!(after_1["fork_id"].is_null());
        assert!(after_1["assignee_id"].is_null());

        assign_task(
            &conn,
            "T-EXP",
            "coder-1",
            None,
            "human",
            Some(302),
            Some(exp_ts_1 + 1_000),
        )
        .unwrap();
        let exp_ts_2 = exp_ts_1 + 1_000 + TTL_DISPATCHED_MS;
        let emitted_cb2 = emitted.clone();
        let events_2 = sweep_expired_leases(
            &conn,
            Some(exp_ts_2),
            Some(&move |evts| {
                emitted_cb2.lock().unwrap().push(evts.to_vec());
            }),
        )
        .unwrap();
        assert_eq!(events_2.len(), 1);
        assert_eq!(events_2[0]["type"], "task_blocked");
        assert_eq!(events_2[0]["attempt"], 3);
        assert!(events_2[0].get("thread_id").and_then(Value::as_str).is_some());

        let after_2 = get_task(&conn, "T-EXP").unwrap().unwrap();
        assert_eq!(after_2["status"], "blocked");
        assert_eq!(after_2["attempt"], 3);
        assert!(after_2["lease_until"].is_null());

        let mut stmt = conn
            .prepare("SELECT severity, status FROM threads WHERE task_id = 'T-EXP' AND kind = 'blocker'")
            .unwrap();
        let threads: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0], ("critical".to_string(), "needs_human".to_string()));
        drop(stmt);

        let audit_events: Vec<String> = list_task_audit(&conn, "T-EXP")
            .unwrap()
            .into_iter()
            .filter_map(|a| a.get("event").and_then(Value::as_str).map(String::from))
            .collect();
        assert!(audit_events.contains(&"lease_expired".to_string()));
        assert!(audit_events.contains(&"requeued".to_string()));
        assert!(audit_events.contains(&"attempts_exhausted".to_string()));

        // Verify duplicate blocker thread is NOT created if one is already open
        conn.execute(
            "UPDATE tasks SET status = 'dispatched', attempt = 2, lease_until = ?1 WHERE task_id = 'T-EXP'",
            [exp_ts_2 + 500],
        )
        .unwrap();
        sweep_expired_leases(&conn, Some(exp_ts_2 + 1_000), None).unwrap();
        let count_after: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM threads WHERE task_id = 'T-EXP' AND kind = 'blocker'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count_after, 1);
    }

    #[test]
    fn test_lease_watchdog_start_sweep_and_stop() {
        let db_path =
            std::env::temp_dir().join(format!("teamd_watchdog_{}.db", crate::db::new_id("")));
        {
            let conn = connect(&db_path).unwrap();
            setup_fixture_db(&conn, BASE_TS);
            insert_task(
                &conn,
                "T-WD",
                "area-api",
                "dispatched",
                &[],
                Some("coder-1"),
                0,
                None,
                Some(BASE_TS + 1_000),
                BASE_TS,
            );
        }

        let (tx, rx) = mpsc::channel::<Vec<Value>>();
        let tx = Arc::new(Mutex::new(tx));
        let on_event: SweepEventCallback = Arc::new(move |evts| {
            let _ = tx.lock().unwrap().send(evts.to_vec());
        });
        let now_fn: NowFn = Arc::new(|| BASE_TS + 5_000);

        let watchdog = LeaseWatchdog::new(
            &db_path,
            Duration::from_millis(50),
            Some(on_event),
            Some(now_fn),
        );
        watchdog.start();
        assert!(watchdog.is_running());

        let seen = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("Watchdog did not sweep expired lease in time");
        watchdog.stop();
        assert!(!watchdog.is_running());
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0]["task_id"], "T-WD");
        assert_eq!(seen[0]["type"], "task_requeued");

        let check_conn = connect(&db_path).unwrap();
        let task = get_task(&check_conn, "T-WD").unwrap().unwrap();
        assert_eq!(task["status"], "queued");
        assert_eq!(task["attempt"], 1);

        drop(check_conn);
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
    }
}
