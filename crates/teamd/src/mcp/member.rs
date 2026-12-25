//! Project-scoped MCP tool dispatcher for invited team members.
//!
//! Every tool call checks the member's currently shared projects before returning data.
//! Resources outside those projects return the same error as missing resources.

use super::helpers::*;
use super::*;
use crate::server::ServerState;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashSet;
use teamd_core::{db, evidence, state_machine};

const HIDDEN_DEP_LABEL: &str = "work outside your projects";
const MEMBER_DENIED_TOOLS: &[&str] = &[
    "gateway_list_connections",
    "gateway_call_tool",
    "list_area_commits",
    "update_area",
    "update_project",
    "assign_project_member",
];
const MEMBER_FORBIDDEN_STATUSES: &[&str] = &["verified", "done", "cancelled", "human_closed"];

pub(super) fn member_tool_definitions() -> Value {
    let tools = mcp_tool_definitions();
    let filtered: Vec<Value> = tools
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|t| {
            let name = t.get("name").and_then(Value::as_str).unwrap_or("");
            !MEMBER_DENIED_TOOLS.contains(&name)
        })
        .collect();
    Value::Array(filtered)
}

fn scope_overview_value(mut ov: Value, allowed: &HashSet<String>) -> Value {
    if let Some(obj) = ov.as_object_mut() {
        if let Some(Value::Array(projects)) = obj.get_mut("projects") {
            projects.retain(|p| {
                let pid = p.get("project_id").and_then(Value::as_str).unwrap_or("");
                allowed.contains(pid)
            });
        }
        if let Some(Value::Object(kpi)) = obj.get_mut("kpi") {
            kpi.remove("online_devices");
            kpi.remove("total_devices");
        }
    }
    ov
}

fn allowed_set(conn: &Connection, person_id: &str) -> Result<HashSet<String>, String> {
    db::person_allowed_projects(conn, person_id)
        .map(|v| v.into_iter().collect())
        .map_err(|e| e.to_string())
}

fn require_project(allowed: &HashSet<String>, project_id: &str) -> Result<(), String> {
    if allowed.contains(project_id) {
        Ok(())
    } else {
        Err(format!("Project not found: {project_id}"))
    }
}

fn task_project_id(conn: &Connection, task_id: &str) -> Option<String> {
    conn.query_row(
        "SELECT project_id FROM tasks WHERE task_id = ?1",
        [task_id],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn require_task(
    conn: &Connection,
    allowed: &HashSet<String>,
    task_id: &str,
) -> Result<Value, String> {
    let err = format!("Task not found: {task_id}");
    let Some(task) = db::get_task(conn, task_id).map_err(|e| e.to_string())? else {
        return Err(err);
    };
    let pid = task.get("project_id").and_then(Value::as_str).unwrap_or("");
    if !allowed.contains(pid) {
        return Err(err);
    }
    Ok(task)
}

fn task_visible_to_member(task: &Value, person_id: &str) -> bool {
    if !db::is_unapproved_proposal(task) {
        return true;
    }
    task.get("proposed_by_person_id").and_then(Value::as_str) == Some(person_id)
}

fn mask_hidden_deps(conn: &Connection, allowed: &HashSet<String>, mut task: Value) -> Value {
    if let Some(deps) = task.get("depends_on").and_then(Value::as_array).cloned() {
        let masked: Vec<Value> = deps
            .into_iter()
            .map(|dep| {
                let Some(dep_id) = dep.as_str() else {
                    return dep;
                };
                match task_project_id(conn, dep_id) {
                    Some(pid) if allowed.contains(&pid) => Value::String(dep_id.to_string()),
                    _ => Value::String(HIDDEN_DEP_LABEL.to_string()),
                }
            })
            .collect();
        if let Some(obj) = task.as_object_mut() {
            obj.insert("depends_on".into(), Value::Array(masked));
        }
    }
    task
}

fn is_own_host(task: &Value, host_id: &str) -> bool {
    task.get("assignee_id").and_then(Value::as_str) == Some(host_id)
        || task.get("assignee_host").and_then(Value::as_str) == Some(host_id)
}

fn member_waiting_deps(conn: &Connection, allowed: &HashSet<String>, task: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for dep in task.get("depends_on").and_then(Value::as_array).into_iter().flatten() {
        let Some(dep_id) = dep.as_str() else { continue };
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT project_id, status FROM tasks WHERE task_id = ?1",
                [dep_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        match row {
            Some((_, status)) if status == "done" => {}
            Some((pid, status)) if allowed.contains(&pid) => {
                out.push(format!("{dep_id} ({status})"));
            }
            _ => out.push(HIDDEN_DEP_LABEL.to_string()),
        }
    }
    out
}

pub(super) fn execute_member_tool(
    name: &str,
    args: &Value,
    caller: &McpCaller,
    person_id: &str,
    state: &ServerState,
) -> Value {
    if MEMBER_DENIED_TOOLS.contains(&name) {
        return tool_result_err(format!("Tool '{name}' is not available to invited members."));
    }
    let host_id = caller.device_host_id.as_deref().unwrap_or("");
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    let allowed = match allowed_set(&conn, person_id) {
        Ok(set) => set,
        Err(e) => return tool_result_err(e),
    };
    if allowed.is_empty() {
        return tool_result_err("No projects are shared with your account.");
    }

    match name {
        "team_overview" => {
            if let Some(pid) = opt_nonempty(args, "project_id") {
                if let Err(e) = require_project(&allowed, pid) {
                    return tool_result_err(e);
                }
                return match db::get_overview(&conn, Some(pid), opt_nonempty(args, "milestone_id")) {
                    Ok(v) => tool_result_ok(scope_overview_value(v, &allowed)),
                    Err(e) => tool_result_err(e.to_string()),
                };
            }
            let mut projects = Vec::new();
            for pid in &allowed {
                if let Ok(ov) = db::get_overview(&conn, Some(pid), None) {
                    projects.push(scope_overview_value(ov, &allowed));
                }
            }
            tool_result_ok(json!({ "projects": projects }))
        }
        "list_tasks" => {
            let pid = opt_nonempty(args, "project_id");
            if let Some(p) = pid {
                if let Err(e) = require_project(&allowed, p) {
                    return tool_result_err(e);
                }
            }
            let all = match db::list_tasks(
                &conn,
                pid,
                opt_nonempty(args, "milestone_id"),
                opt_nonempty(args, "status"),
                opt_nonempty(args, "area_id"),
            ) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e.to_string()),
            };
            let tasks: Vec<Value> = all
                .into_iter()
                .filter(|t| {
                    let tp = t.get("project_id").and_then(Value::as_str).unwrap_or("");
                    allowed.contains(tp) && task_visible_to_member(t, person_id)
                })
                .map(|t| mask_hidden_deps(&conn, &allowed, t))
                .collect();
            tool_result_ok(json!({ "tasks": tasks }))
        }
        "next_task" => {
            let pid = opt_nonempty(args, "project_id");
            if let Some(p) = pid {
                if let Err(e) = require_project(&allowed, p) {
                    return tool_result_err(e);
                }
            }
            let all = match db::list_tasks(&conn, pid, None, None, None) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e.to_string()),
            };
            let mut ready = Vec::new();
            let mut waiting = Vec::new();
            for t in all {
                let tp = t.get("project_id").and_then(Value::as_str).unwrap_or("");
                if !allowed.contains(tp) || !task_visible_to_member(&t, person_id) {
                    continue;
                }
                let status = t.get("status").and_then(Value::as_str).unwrap_or("");
                if !matches!(status, "queued" | "requeued" | "dispatched" | "accepted" | "running") {
                    continue;
                }
                let own = is_own_host(&t, host_id);
                if matches!(status, "dispatched" | "accepted" | "running") && !own {
                    continue;
                }
                let blockers = member_waiting_deps(&conn, &allowed, &t);
                if !blockers.is_empty() && !own {
                    waiting.push(json!({
                        "task_id": t["task_id"],
                        "title": t["title"],
                        "waiting_for": blockers,
                    }));
                    continue;
                }
                ready.push(mask_hidden_deps(&conn, &allowed, t));
            }
            let total = ready.len();
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| n.clamp(1, 50) as usize)
                .unwrap_or(10);
            ready.truncate(limit);
            waiting.truncate(limit);
            // Invited members are never asked to verify tasks.
            tool_result_ok(json!({
                "actionable_tasks": ready,
                "actionable_total": total,
                "tasks_to_check": [],
                "waiting_tasks": waiting,
            }))
        }
        "claim_task" => {
            let Some(task_id) = opt_nonempty(args, "task_id") else {
                return tool_result_err("task_id is required.");
            };
            let new_status = opt_nonempty(args, "status").unwrap_or("running");
            if MEMBER_FORBIDDEN_STATUSES.contains(&new_status) {
                return tool_result_err(format!(
                    "Invited members cannot set status '{new_status}'. Move work to 'verifying' and wait for owner review."
                ));
            }
            let task = match require_task(&conn, &allowed, task_id) {
                Ok(t) => t,
                Err(e) => return tool_result_err(e),
            };
            if !task_visible_to_member(&task, person_id) {
                return tool_result_err(format!("Task not found: {task_id}"));
            }
            let cur = task.get("status").and_then(Value::as_str).unwrap_or("");
            if matches!(cur, "verified" | "done" | "cancelled" | "human_closed") {
                return tool_result_err(format!("Task {task_id} is closed ({cur})."));
            }
            if !is_own_host(&task, host_id)
                && matches!(cur, "dispatched" | "accepted" | "running" | "verifying" | "blocked")
            {
                return tool_result_err(format!("Task {task_id} belongs to another member."));
            }
            let blockers = member_waiting_deps(&conn, &allowed, &task);
            if !blockers.is_empty() && matches!(new_status, "dispatched" | "accepted" | "running") {
                return tool_result_err(format!(
                    "Task {task_id} has to wait for {}.",
                    blockers.join(", ")
                ));
            }
            let new_assignee = if new_status == "queued" {
                None
            } else {
                Some(host_id)
            };
            match db::transition_task(&conn, task_id, new_status, host_id, None, new_assignee, None) {
                Ok(updated) => {
                    if new_status == "queued" {
                        let _ = conn.execute(
                            "UPDATE tasks SET assignee_id = NULL, lease_until = NULL WHERE task_id = ?1",
                            [task_id],
                        );
                    }
                    let refreshed = db::get_task(&conn, task_id).ok().flatten().unwrap_or(updated);
                    drop(conn);
                    state.publish("task_updated", Some(json!({"task_id": task_id})));
                    tool_result_ok(mask_hidden_deps(
                        &state.db.lock().unwrap_or_else(|e| e.into_inner()),
                        &allowed,
                        refreshed,
                    ))
                }
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        "heartbeat" => {
            let Some(task_id) = opt_nonempty(args, "task_id") else {
                return tool_result_err("task_id is required.");
            };
            let task = match require_task(&conn, &allowed, task_id) {
                Ok(t) => t,
                Err(e) => return tool_result_err(e),
            };
            if !task_visible_to_member(&task, person_id) {
                return tool_result_err(format!("Task not found: {task_id}"));
            }
            if !is_own_host(&task, host_id) {
                return tool_result_err(format!("Task {task_id} belongs to another member."));
            }
            let phase = opt_nonempty(args, "phase");
            let fork_id = opt_nonempty(args, "fork_id");
            let task_kind = opt_nonempty(args, "task_kind").unwrap_or("coding");
            match state_machine::record_heartbeat(
                &conn, task_id, host_id, host_id, fork_id, phase, task_kind, None,
            ) {
                Ok(v) => tool_result_ok(v),
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        "submit_evidence" => {
            let payload = super::verdict::evidence_payload(args);
            let task_id = payload.get("task_id").and_then(Value::as_str).unwrap_or("");
            if let Err(e) = require_task(&conn, &allowed, task_id) {
                return tool_result_err(e);
            }
            let raw_tok = caller.raw_device_token.as_deref().unwrap_or("");
            match evidence::ingest_evidence(
                &conn,
                &payload,
                raw_tok,
                &state.evidence_dir,
                false,
                None,
            ) {
                Ok(res) => {
                    drop(conn);
                    state.publish("evidence_submitted", Some(json!({"task_id": task_id})));
                    tool_result_ok(res)
                }
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        "create_task" => {
            let Some(pid) = opt_nonempty(args, "project_id") else {
                return tool_result_err("project_id is required.");
            };
            if let Err(e) = require_project(&allowed, pid) {
                return tool_result_err(e);
            }
            let mut body = args.as_object().cloned().unwrap_or_default();
            body.insert("status".into(), Value::String("queued".to_string()));
            body.insert("created_by".into(), Value::String(host_id.to_string()));
            body.remove("assignee_id");
            body.remove("verifier_id");
            let created = match db::create_task(&conn, &Value::Object(body)) {
                Ok(t) => t,
                Err(e) => return tool_result_err(e.to_string()),
            };
            let tid = created.get("task_id").and_then(Value::as_str).unwrap_or("").to_string();
            let _ = conn.execute(
                "UPDATE tasks SET proposed_by_person_id = ?1, approved_at = NULL WHERE task_id = ?2",
                params![person_id, tid],
            );
            let out = db::get_task(&conn, &tid).ok().flatten().unwrap_or(created);
            drop(conn);
            state.publish("task_created", Some(json!({"task_id": tid})));
            tool_result_ok(out)
        }
        "update_task" => {
            let Some(task_id) = opt_nonempty(args, "task_id") else {
                return tool_result_err("task_id is required.");
            };
            let task = match require_task(&conn, &allowed, task_id) {
                Ok(t) => t,
                Err(e) => return tool_result_err(e),
            };
            if !task_visible_to_member(&task, person_id) {
                return tool_result_err(format!("Task not found: {task_id}"));
            }
            let own_proposal = task.get("proposed_by_person_id").and_then(Value::as_str)
                == Some(person_id)
                && task.get("approved_at").is_none_or(Value::is_null);
            let own_assigned = is_own_host(&task, host_id);
            if !own_proposal && !own_assigned {
                return tool_result_err("You can only edit your own unapproved proposal or check off your own task.");
            }
            let mut filtered = serde_json::Map::new();
            if own_proposal {
                for key in ["title", "description", "acceptance_criteria"] {
                    if let Some(v) = args.get(key) {
                        filtered.insert(key.to_string(), v.clone());
                    }
                }
            } else if let Some(v) = args.get("acceptance_criteria") {
                filtered.insert("acceptance_criteria".to_string(), v.clone());
            } else {
                return tool_result_err(
                    "Only acceptance_criteria checklist updates are allowed on an approved task.",
                );
            }
            match db::update_task(&conn, task_id, &Value::Object(filtered), host_id) {
                Ok(u) => {
                    drop(conn);
                    state.publish("task_updated", Some(json!({"task_id": task_id})));
                    tool_result_ok(u)
                }
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        "log_task_entry" => {
            let Some(task_id) = opt_nonempty(args, "task_id") else {
                return tool_result_err("task_id is required.");
            };
            let task = match require_task(&conn, &allowed, task_id) {
                Ok(t) => t,
                Err(e) => return tool_result_err(e),
            };
            if !task_visible_to_member(&task, person_id) {
                return tool_result_err(format!("Task not found: {task_id}"));
            }
            let body = opt_nonempty(args, "body")
                .or_else(|| opt_nonempty(args, "text"))
                .unwrap_or("");
            let entry_kind = opt_nonempty(args, "entry_kind").unwrap_or("worklog");
            match db::add_task_comment(&conn, task_id, host_id, body, None, None, Some(entry_kind)) {
                Ok(v) => tool_result_ok(v),
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        "get_task_timeline" => {
            let Some(task_id) = opt_nonempty(args, "task_id") else {
                return tool_result_err("task_id is required.");
            };
            let task = match require_task(&conn, &allowed, task_id) {
                Ok(t) => t,
                Err(e) => return tool_result_err(e),
            };
            if !task_visible_to_member(&task, person_id) {
                return tool_result_err(format!("Task not found: {task_id}"));
            }
            let audit = db::list_task_audit(&conn, task_id).unwrap_or_default();
            let comments: Vec<Value> = conn
                .prepare(
                    "SELECT comment_id, task_id, author, body, entry_kind, created_at
                     FROM task_comments
                     WHERE task_id = ?1
                     ORDER BY created_at ASC",
                )
                .and_then(|mut stmt| {
                    let rows = stmt.query_map([task_id], |r| {
                        Ok(json!({
                            "comment_id": r.get::<_, String>(0)?,
                            "task_id": r.get::<_, String>(1)?,
                            "author": r.get::<_, String>(2)?,
                            "body": r.get::<_, String>(3)?,
                            "entry_kind": r.get::<_, String>(4)?,
                            "created_at": r.get::<_, i64>(5)?,
                        }))
                    })?;
                    rows.collect::<Result<Vec<_>, _>>()
                })
                .unwrap_or_default();
            let ev = evidence::list_task_evidence(&conn, task_id).unwrap_or_default();
            tool_result_ok(json!({
                "task": mask_hidden_deps(&conn, &allowed, task),
                "audit": audit,
                "comments": comments,
                "evidence": ev,
            }))
        }
        "open_decision" | "ask_user_question" => {
            let Some(pid) = opt_nonempty(args, "project_id") else {
                return tool_result_err("project_id is required.");
            };
            if let Err(e) = require_project(&allowed, pid) {
                return tool_result_err(e);
            }
            let mut body = args.as_object().cloned().unwrap_or_default();
            body.insert("created_by".into(), Value::String(host_id.to_string()));
            if name == "ask_user_question" {
                body.entry("kind").or_insert_with(|| Value::String("decision".into()));
                body.entry("waiting_on").or_insert_with(|| Value::String("human".into()));
            }
            match db::create_thread(&conn, &Value::Object(body)) {
                Ok(t) => {
                    let tid = t["thread_id"].as_str().unwrap_or("").to_string();
                    drop(conn);
                    state.publish("thread_created", Some(json!({"thread_id": tid})));
                    tool_result_ok(t)
                }
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        "update_decision" => {
            let Some(thread_id) = opt_nonempty(args, "thread_id") else {
                return tool_result_err("thread_id is required.");
            };
            let detail = match db::get_thread_detail(&conn, thread_id) {
                Ok(d) => d,
                Err(_) => return tool_result_err(format!("Thread not found: {thread_id}")),
            };
            let thread = detail.get("thread").unwrap_or(&detail);
            let pid = thread.get("project_id").and_then(Value::as_str).unwrap_or("");
            if !allowed.contains(pid) {
                return tool_result_err(format!("Thread not found: {thread_id}"));
            }
            if thread.get("created_by").and_then(Value::as_str) != Some(host_id) {
                return tool_result_err("You can only update your own decisions.");
            }
            if thread.get("status").and_then(Value::as_str) == Some("resolved")
                || thread.get("decided_at").is_some_and(|v| !v.is_null())
            {
                return tool_result_err("Cannot modify a decision that the owner already decided.");
            }
            let mut filtered = args.as_object().cloned().unwrap_or_default();
            filtered.remove("status");
            filtered.remove("resolution");
            filtered.remove("decided_by");
            match db::update_thread(&conn, thread_id, &Value::Object(filtered)) {
                Ok(t) => tool_result_ok(t),
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        "check_decisions" => {
            let pid = opt_nonempty(args, "project_id");
            if let Some(p) = pid {
                if let Err(e) = require_project(&allowed, p) {
                    return tool_result_err(e);
                }
            }
            let threads = db::list_threads(&conn, pid, None, None, None).unwrap_or_default();
            let scoped: Vec<Value> = threads
                .into_iter()
                .filter(|t| {
                    let tp = t.get("project_id").and_then(Value::as_str).unwrap_or("");
                    allowed.contains(tp)
                })
                .collect();
            tool_result_ok(json!({ "threads": scoped }))
        }
        "list_project_members" => {
            let Some(pid) = opt_nonempty(args, "project_id") else {
                return tool_result_err("project_id is required.");
            };
            if let Err(e) = require_project(&allowed, pid) {
                return tool_result_err(e);
            }
            match db::list_project_members(&conn, pid) {
                Ok(members) => tool_result_ok(json!({ "members": members })),
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        _ => tool_result_err(format!("Unknown or restricted tool: {name}")),
    }
}
