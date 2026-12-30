//! Project-scoped MCP tool dispatcher for invited team members.
//!
//! Every tool call checks the member's currently shared projects before returning data.
//! Resources outside those projects return the same error as missing resources.

use super::helpers::*;
use super::*;
use crate::server::ServerState;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use teamd_core::{db, evidence, state_machine};

const MEMBER_NOTIFY_WINDOW: Duration = Duration::from_secs(600);
const MEMBER_NOTIFY_MAX_PER_WINDOW: usize = 5;
const MEMBER_NOTIFY_SUMMARY_MSG: &str = "추가 팀원 알림이 있습니다 — 콘솔에서 확인해 주세요.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberNotifyDecision {
    Send,
    SendSummary,
    Suppress,
}

#[derive(Default)]
struct MemberNotifyWindowState {
    sent_at: Vec<Instant>,
    summary_sent_at: Option<Instant>,
}

fn decide_member_notify_at(
    history: &mut HashMap<String, MemberNotifyWindowState>,
    person_id: &str,
    now: Instant,
    window: Duration,
    limit: usize,
) -> MemberNotifyDecision {
    let state = history.entry(person_id.to_string()).or_default();
    state
        .sent_at
        .retain(|t| now.saturating_duration_since(*t) < window);
    if state
        .summary_sent_at
        .is_some_and(|t| now.saturating_duration_since(t) >= window)
    {
        state.summary_sent_at = None;
    }
    if state.sent_at.len() < limit {
        state.sent_at.push(now);
        return MemberNotifyDecision::Send;
    }
    if state.summary_sent_at.is_none() {
        state.summary_sent_at = Some(now);
        return MemberNotifyDecision::SendSummary;
    }
    MemberNotifyDecision::Suppress
}

fn check_member_notify_rate_limit(person_id: &str) -> MemberNotifyDecision {
    static LIMITER: OnceLock<Mutex<HashMap<String, MemberNotifyWindowState>>> = OnceLock::new();
    let mutex = LIMITER.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
    decide_member_notify_at(
        &mut guard,
        person_id,
        Instant::now(),
        MEMBER_NOTIFY_WINDOW,
        MEMBER_NOTIFY_MAX_PER_WINDOW,
    )
}

fn format_member_notify_title(title: &str) -> String {
    format!("[팀원] {title}")
}

const HIDDEN_DEP_LABEL: &str = "work outside your projects";
const NEUTRAL_CANCELLED_DEP_BODY: &str =
    "선행 과제 1건이 취소되었습니다. 이 과제의 의존성(depends_on)을 조정하거나 함께 취소해 주세요.";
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
        .map(|mut t| {
            let name = t.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            let req_field = match name.as_str() {
                "ask_user_question" => Some("project_id"),
                "create_task" => Some("area_id"),
                _ => None,
            };
            if let Some(field) = req_field {
                if let Some(req) = t
                    .pointer_mut("/inputSchema/required")
                    .and_then(Value::as_array_mut)
                {
                    if !req.iter().any(|v| v.as_str() == Some(field)) {
                        req.push(Value::String(field.to_string()));
                    }
                }
            }
            t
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

fn task_row_visible_to_member(
    allowed: &HashSet<String>,
    person_id: &str,
    project_id: &str,
    proposed_by_person_id: Option<&str>,
    approved_at: Option<i64>,
) -> bool {
    if !allowed.contains(project_id) {
        return false;
    }
    let is_unapproved =
        proposed_by_person_id.is_some_and(|s| !s.is_empty()) && approved_at.is_none();
    if is_unapproved {
        proposed_by_person_id == Some(person_id)
    } else {
        true
    }
}

fn visible_task_status(
    conn: &Connection,
    allowed: &HashSet<String>,
    person_id: &str,
    task_id: &str,
) -> Option<String> {
    let row: Option<(String, String, Option<String>, Option<i64>)> = conn
        .query_row(
            "SELECT project_id, status, proposed_by_person_id, approved_at FROM tasks WHERE task_id = ?1",
            [task_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .ok()
        .flatten();
    let (pid, status, proposer, approved_at) = row?;
    task_row_visible_to_member(allowed, person_id, &pid, proposer.as_deref(), approved_at)
        .then_some(status)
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

pub(crate) fn task_visible_to_member(task: &Value, person_id: &str) -> bool {
    if !db::is_unapproved_proposal(task) {
        return true;
    }
    task.get("proposed_by_person_id").and_then(Value::as_str) == Some(person_id)
}

fn area_project_id(conn: &Connection, area_id: &str) -> Option<String> {
    conn.query_row(
        "SELECT project_id FROM areas WHERE area_id = ?1",
        [area_id],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn milestone_project_id(conn: &Connection, milestone_id: &str) -> Option<String> {
    conn.query_row(
        "SELECT project_id FROM milestones WHERE milestone_id = ?1",
        [milestone_id],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn require_area(
    conn: &Connection,
    allowed: &HashSet<String>,
    area_id: &str,
) -> Result<(), String> {
    match area_project_id(conn, area_id) {
        Some(pid) if allowed.contains(&pid) => Ok(()),
        _ => Err(format!("Area not found: {area_id}")),
    }
}

fn require_milestone(
    conn: &Connection,
    allowed: &HashSet<String>,
    milestone_id: &str,
) -> Result<(), String> {
    match milestone_project_id(conn, milestone_id) {
        Some(pid) if allowed.contains(&pid) => Ok(()),
        _ => Err(format!("Milestone not found: {milestone_id}")),
    }
}

fn is_safe_http_url(url: &str) -> bool {
    let trimmed = url.trim().to_ascii_lowercase();
    trimmed.starts_with("http://") || trimmed.starts_with("https://")
}

pub(crate) fn mask_hidden_deps(
    conn: &Connection,
    allowed: &HashSet<String>,
    person_id: &str,
    mut task: Value,
) -> Value {
    let mask_id_array = |task: &mut Value, key: &str| {
        if let Some(deps) = task.get(key).and_then(Value::as_array).cloned() {
            let masked: Vec<Value> = deps
                .into_iter()
                .map(|dep| {
                    let Some(dep_id) = dep.as_str() else {
                        return dep;
                    };
                    if visible_task_status(conn, allowed, person_id, dep_id).is_some() {
                        Value::String(dep_id.to_string())
                    } else {
                        Value::String(HIDDEN_DEP_LABEL.to_string())
                    }
                })
                .collect();
            if let Some(obj) = task.as_object_mut() {
                obj.insert(key.into(), Value::Array(masked));
            }
        }
    };
    mask_id_array(&mut task, "depends_on");
    mask_id_array(&mut task, "cancelled_dependencies");
    if let Some(parent_id) = task
        .get("parent_task_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        let visible = visible_task_status(conn, allowed, person_id, parent_id).is_some();
        if !visible {
            if let Some(obj) = task.as_object_mut() {
                obj.insert(
                    "parent_task_id".into(),
                    Value::String(HIDDEN_DEP_LABEL.to_string()),
                );
            }
        }
    }
    task
}

fn collect_hidden_dep_ids(
    conn: &Connection,
    allowed: &HashSet<String>,
    person_id: &str,
    task: &Value,
) -> HashSet<String> {
    let mut hidden = HashSet::new();
    for key in ["depends_on", "cancelled_dependencies"] {
        for dep in task.get(key).and_then(Value::as_array).into_iter().flatten() {
            if let Some(dep_id) = dep.as_str().filter(|s| !s.is_empty()) {
                if visible_task_status(conn, allowed, person_id, dep_id).is_none() {
                    hidden.insert(dep_id.to_string());
                }
            }
        }
    }
    if let Some(parent_id) = task
        .get("parent_task_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        if visible_task_status(conn, allowed, person_id, parent_id).is_none() {
            hidden.insert(parent_id.to_string());
        }
    }
    hidden
}

fn sanitize_member_audit_event(
    conn: &Connection,
    allowed: &HashSet<String>,
    person_id: &str,
    mut ev: Value,
) -> Value {
    if ev.get("event").and_then(Value::as_str) != Some("dependency_cancelled") {
        return ev;
    }
    let visible = ev
        .get("detail")
        .and_then(|d| d.get("dependency_task_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .is_some_and(|dep_id| visible_task_status(conn, allowed, person_id, dep_id).is_some());
    if !visible {
        if let Some(obj) = ev.as_object_mut() {
            obj.insert("detail".into(), json!({ "hidden": true }));
        }
    }
    ev
}

fn hidden_task_ref_id(
    conn: &Connection,
    allowed: &HashSet<String>,
    person_id: &str,
    evidence_ref: Option<&str>,
) -> Option<bool> {
    let rest = evidence_ref?.trim().strip_prefix("task:")?.trim();
    if rest.is_empty() {
        return None;
    }
    Some(visible_task_status(conn, allowed, person_id, rest).is_none())
}

fn cancelled_dep_body_references_hidden(
    conn: &Connection,
    allowed: &HashSet<String>,
    person_id: &str,
    body: &str,
    hidden_dep_ids: &HashSet<String>,
) -> bool {
    if body == NEUTRAL_CANCELLED_DEP_BODY {
        return false;
    }
    if hidden_dep_ids.iter().any(|id| body.contains(id.as_str())) {
        return true;
    }
    if let Some(rest) = body.strip_prefix("선행 과제 ") {
        if let Some((dep_id, _)) = rest.split_once("가 취소되었습니다") {
            let dep_id = dep_id.trim();
            if !dep_id.is_empty()
                && dep_id != "1건이"
                && visible_task_status(conn, allowed, person_id, dep_id).is_none()
            {
                return true;
            }
        }
    }
    false
}

fn task_ref_visible_to_member(
    conn: &Connection,
    allowed: &HashSet<String>,
    person_id: &str,
    task_id: &str,
) -> bool {
    let Some(task) = db::get_task(conn, task_id).ok().flatten() else {
        return false;
    };
    let pid = task.get("project_id").and_then(Value::as_str).unwrap_or("");
    allowed.contains(pid) && task_visible_to_member(&task, person_id)
}

fn mask_task_id_value(
    conn: &Connection,
    allowed: &HashSet<String>,
    person_id: &str,
    value: &mut Value,
) {
    let Some(tid) = value.as_str().filter(|s| !s.is_empty()) else {
        return;
    };
    if !task_ref_visible_to_member(conn, allowed, person_id, tid) {
        *value = Value::String(HIDDEN_DEP_LABEL.to_string());
    }
}

/// Filter non-visible task references from `schedule_updated` audit entries.
fn mask_schedule_updated_audit(
    conn: &Connection,
    allowed: &HashSet<String>,
    person_id: &str,
    mut entry: Value,
) -> Value {
    if entry.get("event").and_then(Value::as_str) != Some("schedule_updated") {
        return entry;
    }
    let Some(changes) = entry
        .get_mut("detail")
        .and_then(|d| d.get_mut("changes"))
        .and_then(Value::as_object_mut)
    else {
        return entry;
    };
    if let Some(deps_change) = changes.get_mut("depends_on").and_then(Value::as_object_mut) {
        for side in ["from", "to"] {
            if let Some(arr) = deps_change.get_mut(side).and_then(Value::as_array_mut) {
                for item in arr.iter_mut() {
                    mask_task_id_value(conn, allowed, person_id, item);
                }
            }
        }
    }
    if let Some(parent_change) = changes
        .get_mut("parent_task_id")
        .and_then(Value::as_object_mut)
    {
        for side in ["from", "to"] {
            if let Some(val) = parent_change.get_mut(side) {
                mask_task_id_value(conn, allowed, person_id, val);
            }
        }
    }
    entry
}

fn check_only_criteria_toggles(existing: &Value, incoming: &Value) -> Result<(), String> {
    let parsed_existing;
    let old_arr = match existing {
        Value::Array(arr) => arr,
        Value::String(s) => {
            parsed_existing = serde_json::from_str::<Value>(s).unwrap_or(Value::Null);
            match parsed_existing.as_array() {
                Some(arr) => arr,
                None => {
                    return Err(
                        "Only toggling existing acceptance_criteria checkboxes is allowed."
                            .to_string(),
                    );
                }
            }
        }
        _ => {
            return Err(
                "Only toggling existing acceptance_criteria checkboxes is allowed.".to_string(),
            );
        }
    };
    let Some(new_arr) = incoming.as_array() else {
        return Err("acceptance_criteria must be an array.".to_string());
    };
    if old_arr.len() != new_arr.len() {
        return Err("Cannot add or remove acceptance_criteria items on an approved task.".to_string());
    }
    for (old_item, new_item) in old_arr.iter().zip(new_arr.iter()) {
        match (old_item, new_item) {
            (Value::Object(o), Value::Object(n)) => {
                let old_text = o.get("text").and_then(Value::as_str).map(str::trim);
                let new_text = n.get("text").and_then(Value::as_str).map(str::trim);
                if old_text != new_text {
                    return Err(
                        "Cannot change acceptance_criteria text on an approved task; only toggle done/checked.".to_string(),
                    );
                }
                if let Some(new_id) = n.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    if o.get("id").and_then(Value::as_str) != Some(new_id) {
                        return Err(
                            "Cannot change acceptance_criteria item id on an approved task."
                                .to_string(),
                        );
                    }
                }
                for key in n.keys() {
                    if !matches!(key.as_str(), "id" | "text" | "done" | "checked") {
                        return Err(
                            "Cannot add extra fields to acceptance_criteria on an approved task."
                                .to_string(),
                        );
                    }
                }
            }
            (o, n) if o == n => {}
            _ => {
                return Err(
                    "Cannot change acceptance_criteria text on an approved task; only toggle done/checked.".to_string(),
                );
            }
        }
    }
    Ok(())
}

/// Build a masked task timeline payload shared by member MCP `get_task_timeline`
/// and `/api/me/tasks/{id}`. Returns `None` when the task does not exist or is
/// outside the member's visible scope (unshared project or another person's unapproved proposal).
pub(crate) fn build_member_task_timeline(
    conn: &Connection,
    evidence_dir: &std::path::Path,
    allowed: &HashSet<String>,
    person_id: &str,
    task_id: &str,
    limit: usize,
    offset: Option<usize>,
) -> Option<Value> {
    let task = db::get_task(conn, task_id).ok().flatten()?;
    let pid = task.get("project_id").and_then(Value::as_str).unwrap_or("");
    if !allowed.contains(pid) || !task_visible_to_member(&task, person_id) {
        return None;
    }
    let hidden_dep_ids = collect_hidden_dep_ids(conn, allowed, person_id, &task);
    let audit: Vec<Value> = db::list_task_audit(conn, task_id)
        .unwrap_or_default()
        .into_iter()
        .map(|ev| {
            let ev = sanitize_member_audit_event(conn, allowed, person_id, ev);
            let ev = mask_schedule_updated_audit(conn, allowed, person_id, ev);
            rework::enrich_audit_event(conn, evidence_dir, task_id, ev)
        })
        .collect();
    let comments: Vec<Value> = conn
        .prepare(
            "SELECT comment_id, task_id, author, body, entry_kind, created_at, evidence_ref
             FROM task_comments
             WHERE task_id = ?1
             ORDER BY created_at ASC",
        )
        .and_then(|mut stmt| {
            let rows = stmt.query_map([task_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default()
        .into_iter()
        .filter_map(
            |(comment_id, task_id, author, body, entry_kind, created_at, evidence_ref)| {
                let ref_is_hidden =
                    hidden_task_ref_id(conn, allowed, person_id, evidence_ref.as_deref())
                        == Some(true);
                let is_system_blocker = author == "teamd" && entry_kind == "blocker";
                let body = if is_system_blocker
                    && (ref_is_hidden
                        || cancelled_dep_body_references_hidden(
                            conn,
                            allowed,
                            person_id,
                            &body,
                            &hidden_dep_ids,
                        )) {
                    NEUTRAL_CANCELLED_DEP_BODY.to_string()
                } else if ref_is_hidden {
                    return None;
                } else {
                    body
                };
                Some(json!({
                    "comment_id": comment_id,
                    "task_id": task_id,
                    "author": author,
                    "body": body,
                    "entry_kind": entry_kind,
                    "created_at": created_at,
                }))
            },
        )
        .collect();
    let ev: Vec<Value> = evidence::list_task_evidence(conn, task_id)
        .unwrap_or_default()
        .into_iter()
        .map(|item| {
            let enriched = rework::enrich_evidence_entry(conn, evidence_dir, task_id, item);
            strip_sensitive_evidence(enriched)
        })
        .collect();
    let (audit_page, comments_page, ev_page) = match offset {
        Some(off) => (
            crate::server::limits::paginate_vec(audit, limit, off),
            crate::server::limits::paginate_vec(comments, limit, off),
            crate::server::limits::paginate_vec(ev, limit, off),
        ),
        None => (
            crate::server::limits::paginate_tail(audit, limit),
            crate::server::limits::paginate_tail(comments, limit),
            crate::server::limits::paginate_tail(ev, limit),
        ),
    };
    let returned_offset = offset.unwrap_or_else(|| {
        audit_page
            .offset
            .max(comments_page.offset)
            .max(ev_page.offset)
    });
    let total = audit_page.total + comments_page.total + ev_page.total;
    let has_more = audit_page.has_more || comments_page.has_more || ev_page.has_more;
    Some(json!({
        "task": mask_hidden_deps(conn, allowed, person_id, task),
        "audit": audit_page.items,
        "comments": comments_page.items,
        "evidence": ev_page.items,
        "limit": limit,
        "offset": returned_offset,
        "total": total,
        "has_more": has_more,
    }))
}

fn strip_sensitive_evidence(mut ev: Value) -> Value {
    if let Some(obj) = ev.as_object_mut() {
        for key in [
            "payload_path",
            "telemetry",
            "input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "cost_usd",
            "cost_status",
        ] {
            obj.remove(key);
        }
    }
    ev
}

fn thread_visible_to_member(
    conn: &Connection,
    allowed: &HashSet<String>,
    person_id: &str,
    thread: &Value,
) -> bool {
    let pid = thread.get("project_id").and_then(Value::as_str).unwrap_or("");
    if !allowed.contains(pid) {
        return false;
    }
    if let Some(tid) = thread.get("task_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        match db::get_task(conn, tid).ok().flatten() {
            Some(t) => {
                let tpid = t.get("project_id").and_then(Value::as_str).unwrap_or("");
                if !allowed.contains(tpid) || !task_visible_to_member(&t, person_id) {
                    return false;
                }
            }
            None => return false,
        }
    }
    if let Some(aid) = thread.get("area_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        if !matches!(area_project_id(conn, aid), Some(apid) if allowed.contains(&apid)) {
            return false;
        }
    }
    if let Some(mid) = thread.get("milestone_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        if !matches!(milestone_project_id(conn, mid), Some(mpid) if allowed.contains(&mpid)) {
            return false;
        }
    }
    true
}

fn sanitize_thread_related_areas(
    conn: &Connection,
    allowed: &HashSet<String>,
    mut thread: Value,
) -> Value {
    let area_name_if_allowed = |aid: &str| -> Option<String> {
        let (pid, name): (String, String) = conn
            .query_row(
                "SELECT project_id, name FROM areas WHERE area_id = ?1",
                [aid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten()?;
        allowed.contains(&pid).then_some(name)
    };
    let mut kept_ids = Vec::new();
    let mut kept_names = Vec::new();
    if let Some(Value::Array(rel)) = thread.get("related_areas").cloned() {
        for v in rel {
            if let Some(aid) = v.as_str() {
                if let Some(name) = area_name_if_allowed(aid) {
                    kept_ids.push(Value::String(aid.to_string()));
                    kept_names.push(Value::String(name));
                }
            }
        }
    }
    let fallback_name = thread
        .get("area_id")
        .and_then(Value::as_str)
        .and_then(area_name_if_allowed);
    if let Some(obj) = thread.as_object_mut() {
        if obj.contains_key("related_areas") {
            obj.insert("related_areas".into(), Value::Array(kept_ids));
        }
        if obj.contains_key("related_area_names") {
            obj.insert("related_area_names".into(), Value::Array(kept_names.clone()));
        }
        if let Some(Value::Object(mut impact)) = obj.get("impact").cloned() {
            let safe_areas = if !kept_names.is_empty() {
                kept_names
            } else if let Some(n) = fallback_name {
                vec![Value::String(n)]
            } else {
                Vec::new()
            };
            impact.insert("areas".into(), Value::Array(safe_areas));
            obj.insert("impact".into(), Value::Object(impact));
        }
    }
    thread
}

fn notify_owner_member_thread(
    state: &ServerState,
    person_id: &str,
    title: &str,
    kind: &str,
    severity: &str,
    area_id: Option<&str>,
    body: &str,
    thread_id: &str,
) {
    let Some(client) = state.broker_client.clone() else {
        return;
    };
    match check_member_notify_rate_limit(person_id) {
        MemberNotifyDecision::Send => {
            let tagged_title = format_member_notify_title(title);
            let (push_text, choices) = crate::broker_client::format_need_you_push_message(
                &tagged_title, kind, severity, area_id, body, thread_id, None,
            );
            std::thread::spawn(move || {
                let _ = client.notify_human(&push_text, &choices);
            });
        }
        MemberNotifyDecision::SendSummary => {
            let summary_text = format_member_notify_title(MEMBER_NOTIFY_SUMMARY_MSG);
            std::thread::spawn(move || {
                let _ = client.notify_human(&summary_text, &[]);
            });
        }
        MemberNotifyDecision::Suppress => {}
    }
}

fn is_own_host(task: &Value, host_id: &str) -> bool {
    task.get("assignee_id").and_then(Value::as_str) == Some(host_id)
        || task.get("assignee_host").and_then(Value::as_str) == Some(host_id)
}

fn member_waiting_deps(
    conn: &Connection,
    allowed: &HashSet<String>,
    person_id: &str,
    task: &Value,
) -> Vec<String> {
    let mut out = Vec::new();
    for dep in task.get("depends_on").and_then(Value::as_array).into_iter().flatten() {
        let Some(dep_id) = dep.as_str() else { continue };
        let row: Option<(String, String, Option<String>, Option<i64>)> = conn
            .query_row(
                "SELECT project_id, status, proposed_by_person_id, approved_at FROM tasks WHERE task_id = ?1",
                [dep_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .ok()
            .flatten();
        match row {
            Some((_, status, _, _)) if status == "done" => {}
            Some((pid, status, proposer, approved_at))
                if task_row_visible_to_member(
                    allowed,
                    person_id,
                    &pid,
                    proposer.as_deref(),
                    approved_at,
                ) =>
            {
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
            let mine = args.get("mine").and_then(Value::as_bool).unwrap_or(false);
            let assignee_person_id = opt_nonempty(args, "assignee_person_id")
                .or_else(|| mine.then_some(person_id));
            let assignee_kind = opt_nonempty(args, "assignee_kind")
                .or_else(|| mine.then_some("human"));
            let all = match db::list_tasks_filtered(
                &conn,
                &db::TaskFilter {
                    project_id: pid,
                    milestone_id: opt_nonempty(args, "milestone_id"),
                    status: opt_nonempty(args, "status"),
                    area_id: opt_nonempty(args, "area_id"),
                    assignee_kind,
                    assignee_person_id,
                    ..Default::default()
                },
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
                .map(|t| mask_hidden_deps(&conn, &allowed, person_id, t))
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
            let mut ready: Vec<(bool, Value)> = Vec::new();
            let mut waiting = Vec::new();
            for t in all {
                let tp = t.get("project_id").and_then(Value::as_str).unwrap_or("");
                // Unapproved proposals stay visible to their proposer in list_tasks,
                // but are excluded from actionable recommendations until approved.
                if !allowed.contains(tp)
                    || db::is_unapproved_proposal(&t)
                    || db::is_human_assignee(&t)
                    || !task_visible_to_member(&t, person_id)
                {
                    continue;
                }
                let task_id = t.get("task_id").and_then(Value::as_str).unwrap_or("");
                let status = t.get("status").and_then(Value::as_str).unwrap_or("");
                let own = is_own_host(&t, host_id);
                let blocked_rework = if status == "blocked" && own {
                    rework::find_blocking_rework_evidence(&conn, &state.evidence_dir, task_id)
                } else {
                    None
                };
                if let Some(info) = blocked_rework {
                    let mut task = mask_hidden_deps(&conn, &allowed, person_id, t);
                    rework::annotate_member_rework_task(&mut task, &info, true);
                    ready.push((true, task));
                    continue;
                }
                if !matches!(status, "queued" | "requeued" | "dispatched" | "accepted" | "running") {
                    continue;
                }
                let assigned_to_other = t
                    .get("assignee_id")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty() && !own);
                if assigned_to_other {
                    continue;
                }
                if matches!(status, "dispatched" | "accepted" | "running") && !own {
                    continue;
                }
                let blockers = member_waiting_deps(&conn, &allowed, person_id, &t);
                if !blockers.is_empty() && !own {
                    waiting.push(json!({
                        "task_id": t["task_id"],
                        "title": t["title"],
                        "waiting_for": blockers,
                    }));
                    continue;
                }
                let active_rework = if own {
                    rework::find_active_rework_evidence(&conn, &state.evidence_dir, task_id)
                } else {
                    None
                };
                let mut task = mask_hidden_deps(&conn, &allowed, person_id, t);
                let is_rework = if let Some(info) = &active_rework {
                    rework::annotate_member_rework_task(&mut task, info, false);
                    true
                } else {
                    false
                };
                ready.push((is_rework, task));
            }
            ready.sort_by_key(|(is_rework, _)| !*is_rework);
            let total = ready.len();
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| n.clamp(1, 50) as usize)
                .unwrap_or(10);
            let ready: Vec<Value> = ready.into_iter().take(limit).map(|(_, t)| t).collect();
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
            if db::is_unapproved_proposal(&task) {
                return tool_result_err(format!(
                    "Task {task_id} is a proposal awaiting owner approval before it can be claimed or transitioned."
                ));
            }
            if let Err(e) = db::check_not_human_assigned(&conn, task_id) {
                return tool_result_err(e.to_string());
            }
            if cur == "blocked" && new_status != "blocked" {
                return tool_result_err(format!(
                    "Task {task_id} is blocked and waits for the owner to unblock it."
                ));
            }
            if matches!(cur, "queued" | "requeued")
                && matches!(new_status, "verifying" | "blocked")
                && !is_own_host(&task, host_id)
            {
                return tool_result_err(format!(
                    "Claim task {task_id} first before moving it to '{new_status}'."
                ));
            }
            let assigned_to_other = task
                .get("assignee_id")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty() && !is_own_host(&task, host_id));
            if assigned_to_other && matches!(cur, "queued" | "requeued") {
                return tool_result_err(format!(
                    "Task {task_id} is already assigned to another agent."
                ));
            }
            if !is_own_host(&task, host_id)
                && matches!(cur, "dispatched" | "accepted" | "running" | "verifying" | "blocked")
            {
                return tool_result_err(format!("Task {task_id} belongs to another member."));
            }
            let blockers = member_waiting_deps(&conn, &allowed, person_id, &task);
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
            let target_head = opt_nonempty(args, "target_head");
            match db::transition_task(&conn, task_id, new_status, host_id, None, new_assignee, None) {
                Ok(updated) => {
                    if new_status == "queued" {
                        let _ = conn.execute(
                            "UPDATE tasks SET assignee_id = NULL, lease_until = NULL WHERE task_id = ?1",
                            [task_id],
                        );
                    } else if matches!(new_status, "dispatched" | "accepted" | "running") {
                        let _ = state_machine::record_heartbeat(
                            &conn,
                            task_id,
                            host_id,
                            host_id,
                            None,
                            Some("claimed"),
                            "coding",
                            None,
                        );
                    }
                    if let Some(head) = target_head {
                        let head_stage = if new_status == "verifying"
                            || updated.get("status").and_then(Value::as_str) == Some("verifying")
                        {
                            Some("verifying")
                        } else {
                            Some("work")
                        };
                        let _ = db::set_task_target_head(
                            &conn,
                            task_id,
                            head,
                            host_id,
                            (!host_id.is_empty()).then_some(host_id),
                            false,
                            head_stage,
                            Some("agent"),
                            db::now_ms(),
                        );
                    }
                    let mut refreshed = db::get_task(&conn, task_id).ok().flatten().unwrap_or(updated);
                    let scope = super::claim::OverlapScope {
                        allowed_projects: &allowed,
                        person_id,
                    };
                    refreshed = mask_hidden_deps(&conn, &allowed, person_id, refreshed);
                    let task_snapshot = refreshed.clone();
                    super::claim::attach_overlaps(
                        &mut refreshed,
                        &conn,
                        &task_snapshot,
                        (!host_id.is_empty()).then_some(host_id),
                        Some(&scope),
                    );
                    super::claim::attach_target_head_hint(&mut refreshed, &task_snapshot);
                    drop(conn);
                    state.publish("task_updated", Some(json!({"task_id": task_id})));
                    tool_result_ok(refreshed)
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
            let task_kind = opt_nonempty(args, "task_kind").unwrap_or("coding");
            let target_head = opt_nonempty(args, "target_head");
            let head_stage = if task.get("status").and_then(Value::as_str) == Some("verifying") {
                Some("verifying")
            } else {
                Some("work")
            };
            match state_machine::record_heartbeat_with_head(
                &conn,
                task_id,
                host_id,
                host_id,
                None,
                phase,
                task_kind,
                target_head,
                (!host_id.is_empty()).then_some(host_id),
                false,
                head_stage,
                Some("agent"),
                None,
            ) {
                Ok(mut v) => {
                    let _ = super::claim::stamp_heartbeat_via(&conn, task_id, host_id, "mcp");
                    let scope = super::claim::OverlapScope {
                        allowed_projects: &allowed,
                        person_id,
                    };
                    let task_snapshot = v.clone();
                    super::claim::attach_overlaps(
                        &mut v,
                        &conn,
                        &task_snapshot,
                        (!host_id.is_empty()).then_some(host_id),
                        Some(&scope),
                    );
                    super::claim::attach_target_head_hint(&mut v, &task_snapshot);
                    let ack_ids_input =
                        super::claim::parse_ack_comment_ids(args.get("ack_comment_ids"));
                    let acked_note_ids =
                        super::claim::ack_notes_quietly(&conn, task_id, host_id, &ack_ids_input);
                    let delivered_note_ids = super::claim::deliver_and_attach_pending_notes(
                        &conn, task_id, host_id, &mut v,
                    );
                    if !acked_note_ids.is_empty() {
                        state.publish(
                            "task_notes_acked",
                            Some(json!({
                                "task_id": task_id,
                                "host_id": host_id,
                                "comment_ids": acked_note_ids,
                            })),
                        );
                    }
                    if !delivered_note_ids.is_empty() {
                        state.publish(
                            "task_notes_delivered",
                            Some(json!({
                                "task_id": task_id,
                                "host_id": host_id,
                                "comment_ids": delivered_note_ids,
                            })),
                        );
                    }
                    tool_result_ok(v)
                }
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        "submit_evidence" => {
            let mut payload = super::verdict::evidence_payload(args);
            if let Err(msg) = crate::server::limits::validate_evidence_payload_json(&payload) {
                return tool_result_err(msg);
            }
            let task_id = payload
                .get("task_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let task = match require_task(&conn, &allowed, &task_id) {
                Ok(t) => t,
                Err(e) => return tool_result_err(e),
            };
            if !task_visible_to_member(&task, person_id) {
                return tool_result_err(format!("Task not found: {task_id}"));
            }
            let cur = task.get("status").and_then(Value::as_str).unwrap_or("");
            if matches!(cur, "verified" | "done" | "cancelled" | "human_closed") {
                return tool_result_err(format!("Task {task_id} is closed or already verified ({cur})."));
            }
            if db::is_unapproved_proposal(&task) {
                return tool_result_err(format!(
                    "Task {task_id} is an unapproved proposal. Approve it via /api/tasks/{task_id}/approve-proposal before submitting evidence."
                ));
            }
            if !is_own_host(&task, host_id) {
                return tool_result_err(format!("Task {task_id} is not assigned to your device."));
            }
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("task_id".into(), Value::String(task_id.clone()));
                obj.insert("reporter_peer_id".into(), Value::String(host_id.to_string()));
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
                    tool_result_ok(strip_sensitive_evidence(res))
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
            if let Some(aid) = opt_nonempty(args, "area_id") {
                if let Err(e) = require_area(&conn, &allowed, aid) {
                    return tool_result_err(e);
                }
            }
            if let Some(mid) = opt_nonempty(args, "milestone_id") {
                if let Err(e) = require_milestone(&conn, &allowed, mid) {
                    return tool_result_err(e);
                }
            }
            if let Some(parent_id) = opt_nonempty(args, "parent_task_id") {
                let parent = match require_task(&conn, &allowed, parent_id) {
                    Ok(t) => t,
                    Err(e) => return tool_result_err(e),
                };
                if !task_visible_to_member(&parent, person_id) {
                    return tool_result_err(format!("Task not found: {parent_id}"));
                }
            }
            for url_key in ["spec_url", "issue_url"] {
                if let Some(u) = opt_nonempty(args, url_key) {
                    if !is_safe_http_url(u) {
                        return tool_result_err(format!("{url_key} must use http:// or https://."));
                    }
                }
            }
            let mut body = serde_json::Map::new();
            for key in [
                "project_id",
                "area_id",
                "milestone_id",
                "parent_task_id",
                "title",
                "description",
                "priority",
                "acceptance_criteria",
                "spec_path",
                "spec_url",
                "issue_url",
                "issue_number",
            ] {
                if let Some(v) = args.get(key) {
                    body.insert(key.to_string(), v.clone());
                }
            }
            let raw_kind = opt_nonempty(args, "assignee_kind").map(|s| s.to_ascii_lowercase());
            let raw_person = opt_nonempty(args, "assignee_person_id");
            if let Some(ref k) = raw_kind {
                if !db::VALID_ASSIGNEE_KINDS.contains(&k.as_str()) {
                    return tool_result_err(format!(
                        "Invalid assignee_kind: {k} (expected 'agent' or 'human')."
                    ));
                }
            }
            if raw_kind.as_deref() == Some("human") || raw_person.is_some() {
                if raw_kind.as_deref() == Some("agent") {
                    return tool_result_err(
                        "assignee_kind='agent'일 때 assignee_person_id를 함께 지정할 수 없습니다.",
                    );
                }
                let target_pid = raw_person.unwrap_or(person_id);
                if target_pid != person_id {
                    return tool_result_err(
                        "Invited members can only assign proposed tasks to themselves.",
                    );
                }
                body.insert("assignee_kind".into(), Value::String("human".to_string()));
                body.insert(
                    "assignee_person_id".into(),
                    Value::String(target_pid.to_string()),
                );
            } else if raw_kind.as_deref() == Some("agent") {
                body.insert("assignee_kind".into(), Value::String("agent".to_string()));
            }
            if let Some(raw_deps) = args.get("depends_on").filter(|v| !v.is_null()) {
                match db::validate_and_resolve_depends_on(
                    &conn,
                    "",
                    raw_deps,
                    Some(&allowed),
                    Some(person_id),
                ) {
                    Ok(resolved) => {
                        body.insert("depends_on".into(), Value::from(resolved));
                    }
                    Err(e) => return tool_result_err(e.to_string()),
                }
            }
            body.insert("status".into(), Value::String("queued".to_string()));
            body.insert("created_by".into(), Value::String(host_id.to_string()));
            let body_obj = Value::Object(body);
            if let Err(msg) = crate::server::limits::validate_json_str_size(
                &body_obj,
                "description",
                "task description",
                crate::server::limits::MAX_TASK_DESCRIPTION_BYTES,
            ) {
                return tool_result_err(msg);
            }
            let created = match db::create_task(&conn, &body_obj) {
                Ok(t) => t,
                Err(e) => return tool_result_err(e.to_string()),
            };
            let tid = created.get("task_id").and_then(Value::as_str).unwrap_or("").to_string();
            let _ = conn.execute(
                "UPDATE tasks SET proposed_by_person_id = ?1, approved_at = NULL WHERE task_id = ?2",
                params![person_id, tid],
            );
            let out = db::get_task(&conn, &tid).ok().flatten().unwrap_or(created);
            let safe = mask_hidden_deps(&conn, &allowed, person_id, out);
            drop(conn);
            state.publish("task_created", Some(json!({"task_id": tid})));
            tool_result_ok(safe)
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
            if let Some(v) = args.get("expected_version") {
                filtered.insert("expected_version".to_string(), v.clone());
            }
            if own_proposal {
                for key in ["title", "description", "acceptance_criteria"] {
                    if let Some(v) = args.get(key) {
                        filtered.insert(key.to_string(), v.clone());
                    }
                }
                if args.get("assignee_kind").is_some() || args.get("assignee_person_id").is_some() {
                    let raw_kind = args
                        .get("assignee_kind")
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_ascii_lowercase());
                    let raw_person = args
                        .get("assignee_person_id")
                        .and_then(Value::as_str)
                        .map(str::trim);
                    if let Some(ref k) = raw_kind {
                        if !k.is_empty() && !db::VALID_ASSIGNEE_KINDS.contains(&k.as_str()) {
                            return tool_result_err(format!(
                                "Invalid assignee_kind: {k} (expected 'agent' or 'human')."
                            ));
                        }
                    }
                    if let Some(pid) = raw_person.filter(|s| !s.is_empty()) {
                        if pid != person_id {
                            return tool_result_err(
                                "Invited members can only assign proposed tasks to themselves.",
                            );
                        }
                    }
                    if let Some(v) = args.get("assignee_kind") {
                        filtered.insert("assignee_kind".to_string(), v.clone());
                    }
                    if let Some(v) = args.get("assignee_person_id") {
                        filtered.insert("assignee_person_id".to_string(), v.clone());
                    } else if raw_kind.as_deref() == Some("human") {
                        filtered.insert(
                            "assignee_person_id".to_string(),
                            Value::String(person_id.to_string()),
                        );
                    }
                }
                if let Some(raw_deps) = args.get("depends_on") {
                    let existing_deps: Vec<String> = task
                        .get("depends_on")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .filter(|dep_id| {
                            visible_task_status(&conn, &allowed, person_id, dep_id).is_some()
                        })
                        .map(str::to_string)
                        .collect();
                    match db::validate_and_resolve_depends_on_update(
                        &conn,
                        task_id,
                        raw_deps,
                        &existing_deps,
                        Some(&allowed),
                        Some(person_id),
                    ) {
                        Ok(resolved) => {
                            filtered.insert("depends_on".to_string(), Value::from(resolved));
                        }
                        Err(e) => return tool_result_err(e.to_string()),
                    }
                }
            } else if let Some(v) = args.get("acceptance_criteria") {
                let existing = task.get("acceptance_criteria").unwrap_or(&Value::Null);
                if let Err(e) = check_only_criteria_toggles(existing, v) {
                    return tool_result_err(e);
                }
                filtered.insert("acceptance_criteria".to_string(), v.clone());
            } else {
                return tool_result_err(
                    "Only acceptance_criteria checklist updates are allowed on an approved task.",
                );
            }
            let filtered_obj = Value::Object(filtered);
            if let Err(msg) = crate::server::limits::validate_json_str_size(
                &filtered_obj,
                "description",
                "task description",
                crate::server::limits::MAX_TASK_DESCRIPTION_BYTES,
            ) {
                return tool_result_err(msg);
            }
            match db::update_task(&conn, task_id, &filtered_obj, host_id) {
                Ok(u) => {
                    let safe = mask_hidden_deps(&conn, &allowed, person_id, u);
                    drop(conn);
                    state.publish("task_updated", Some(json!({"task_id": task_id})));
                    tool_result_ok(safe)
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
            if let Err(msg) = crate::server::limits::validate_byte_size(
                "comment body",
                body.len(),
                crate::server::limits::MAX_COMMENT_BODY_BYTES,
            ) {
                return tool_result_err(msg);
            }
            let requested_kind = opt_nonempty(args, "entry_kind").unwrap_or("worklog");
            let entry_kind = if matches!(requested_kind, "worklog" | "decision")
                && !is_own_host(&task, host_id)
            {
                "comment"
            } else {
                requested_kind
            };
            match db::add_task_comment(&conn, task_id, host_id, body, None, None, Some(entry_kind)) {
                Ok(v) => tool_result_ok(v),
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        "get_task_timeline" => {
            let Some(task_id) = opt_nonempty(args, "task_id") else {
                return tool_result_err("task_id is required.");
            };
            let limit = match optional_integer_arg(args, "limit") {
                Ok(v) => v
                    .map(|n| n.clamp(1, crate::server::limits::MAX_TIMELINE_LIMIT as i64) as usize)
                    .unwrap_or(crate::server::limits::DEFAULT_TIMELINE_LIMIT),
                Err(e) => return tool_result_err(e),
            };
            let offset = match optional_integer_arg(args, "offset") {
                Ok(Some(n)) if n < 0 => {
                    return tool_result_err("offset must be a non-negative integer.");
                }
                Ok(v) => v.map(|n| n as usize),
                Err(e) => return tool_result_err(e),
            };
            match build_member_task_timeline(
                &conn,
                &state.evidence_dir,
                &allowed,
                person_id,
                task_id,
                limit,
                offset,
            ) {
                Some(payload) => tool_result_ok(payload),
                None => tool_result_err(format!("Task not found: {task_id}")),
            }
        }
        "open_decision" => {
            let Some(pid) = opt_nonempty(args, "project_id") else {
                return tool_result_err("project_id is required.");
            };
            if let Err(e) = require_project(&allowed, pid) {
                return tool_result_err(e);
            }
            let Some(title) = opt_nonempty(args, "title") else {
                return tool_result_err("title is required.");
            };
            if let Some(aid) = opt_nonempty(args, "area_id") {
                if let Err(e) = require_area(&conn, &allowed, aid) {
                    return tool_result_err(e);
                }
            }
            if let Some(mid) = opt_nonempty(args, "milestone_id") {
                if let Err(e) = require_milestone(&conn, &allowed, mid) {
                    return tool_result_err(e);
                }
            }
            if let Some(tid) = opt_nonempty(args, "task_id") {
                let t = match require_task(&conn, &allowed, tid) {
                    Ok(t) => t,
                    Err(e) => return tool_result_err(e),
                };
                if !task_visible_to_member(&t, person_id) {
                    return tool_result_err(format!("Task not found: {tid}"));
                }
            }
            if let Some(rel) = args.get("related_areas").and_then(Value::as_array) {
                for aid in rel.iter().filter_map(Value::as_str) {
                    if let Err(e) = require_area(&conn, &allowed, aid) {
                        return tool_result_err(e);
                    }
                }
            }
            let needs_human = args
                .get("needs_human")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let mut body = serde_json::Map::new();
            for key in [
                "project_id",
                "area_id",
                "milestone_id",
                "task_id",
                "related_areas",
                "body",
                "kind",
                "severity",
                "decision_question",
                "context_summary",
                "options",
                "recommendation",
                "approve_effect",
                "reject_effect",
                "waiting_on",
                "waiting_reason",
            ] {
                if let Some(v) = args.get(key) {
                    body.insert(key.to_string(), v.clone());
                }
            }
            body.insert("title".into(), Value::String(title.to_string()));
            body.insert(
                "status".into(),
                Value::String(if needs_human { "needs_human" } else { "open" }.to_string()),
            );
            body.insert("created_by".into(), Value::String(host_id.to_string()));
            if needs_human {
                body.entry("waiting_on")
                    .or_insert_with(|| Value::String("human".to_string()));
            }
            match db::create_thread(&conn, &Value::Object(body)) {
                Ok(t) => {
                    let tid = t["thread_id"].as_str().unwrap_or("").to_string();
                    let safe = sanitize_thread_related_areas(&conn, &allowed, t);
                    let notify_kind = safe["kind"].as_str().unwrap_or("decision").to_string();
                    let notify_sev = safe["severity"].as_str().unwrap_or("warn").to_string();
                    let notify_area = safe["area_id"].as_str().map(String::from);
                    let notify_body = safe["body"].as_str().unwrap_or("").to_string();
                    drop(conn);
                    state.publish("thread_created", Some(json!({"thread_id": tid})));
                    if needs_human {
                        notify_owner_member_thread(
                            state,
                            person_id,
                            title,
                            &notify_kind,
                            &notify_sev,
                            notify_area.as_deref(),
                            &notify_body,
                            &tid,
                        );
                    }
                    tool_result_ok(safe)
                }
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        "ask_user_question" => {
            let questions = args.get("questions").cloned().unwrap_or(Value::Null);
            if let Err(e) = db::validate_interaction_questions(&questions) {
                return tool_result_err(e.to_string());
            }
            let questions_arr = match questions {
                Value::Array(items) if !items.is_empty() => items,
                _ => return tool_result_err("questions must be a non-empty array."),
            };
            let Some(pid) = opt_nonempty(args, "project_id") else {
                return tool_result_err("project_id is required.");
            };
            if let Err(e) = require_project(&allowed, pid) {
                return tool_result_err(e);
            }
            let task_id = opt_nonempty(args, "task_id");
            if let Some(tid) = task_id {
                let t = match require_task(&conn, &allowed, tid) {
                    Ok(t) => t,
                    Err(e) => return tool_result_err(e),
                };
                if !task_visible_to_member(&t, person_id) {
                    return tool_result_err(format!("Task not found: {tid}"));
                }
            }
            if let Some(aid) = opt_nonempty(args, "area_id") {
                if let Err(e) = require_area(&conn, &allowed, aid) {
                    return tool_result_err(e);
                }
            }
            if let Some(mid) = opt_nonempty(args, "milestone_id") {
                if let Err(e) = require_milestone(&conn, &allowed, mid) {
                    return tool_result_err(e);
                }
            }
            let timeout_sec = args
                .get("timeout_sec")
                .and_then(Value::as_i64)
                .unwrap_or(db::INTERACTION_TIMEOUT_DEFAULT_SEC);

            let (thread_id, created_thread) = match opt_nonempty(args, "thread_id") {
                Some(existing) => {
                    let detail = match db::get_thread_detail(&conn, existing) {
                        Ok(d) => d,
                        Err(_) => return tool_result_err(format!("Thread not found: {existing}")),
                    };
                    let th = detail.get("thread").unwrap_or(&detail);
                    if !thread_visible_to_member(&conn, &allowed, person_id, th) {
                        return tool_result_err(format!("Thread not found: {existing}"));
                    }
                    if th.get("created_by").and_then(Value::as_str) != Some(host_id) {
                        return tool_result_err("You can only attach questions to your own decisions.");
                    }
                    if th.get("status").and_then(Value::as_str) == Some("resolved")
                        || th.get("decided_at").is_some_and(|v| !v.is_null())
                    {
                        return tool_result_err("Cannot attach questions to a resolved decision.");
                    }
                    (existing.to_string(), None)
                }
                None => {
                    let fallback_title = questions_arr
                        .first()
                        .and_then(|q| q.get("header").and_then(Value::as_str))
                        .unwrap_or("팀원 질문");
                    let title = opt_nonempty(args, "title").unwrap_or(fallback_title);
                    let body_summary = questions_arr
                        .iter()
                        .filter_map(|q| q.get("prompt").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let mut create_obj = json!({
                        "project_id": pid,
                        "title": title,
                        "body": body_summary,
                        "kind": "decision",
                        "severity": "warn",
                        "status": "needs_human",
                        "waiting_on": "human",
                        "created_by": host_id,
                    });
                    if let Some(tk) = task_id {
                        create_obj["task_id"] = json!(tk);
                    }
                    if let Some(aid) = opt_nonempty(args, "area_id") {
                        create_obj["area_id"] = json!(aid);
                    }
                    if let Some(mid) = opt_nonempty(args, "milestone_id") {
                        create_obj["milestone_id"] = json!(mid);
                    }
                    let created = match db::create_thread(&conn, &create_obj) {
                        Ok(t) => t,
                        Err(e) => return tool_result_err(e.to_string()),
                    };
                    let tid = created["thread_id"].as_str().unwrap_or("").to_string();
                    (tid, Some(created))
                }
            };
            let payload_json = serde_json::to_string(&json!({ "questions": questions_arr }))
                .unwrap_or_else(|_| "{\"questions\":[]}".to_string());
            let interaction = match db::create_thread_interaction(
                &conn,
                &thread_id,
                task_id,
                None,
                &payload_json,
                Some(host_id),
                timeout_sec,
            ) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e.to_string()),
            };
            let created_thread = created_thread.map(|t| sanitize_thread_related_areas(&conn, &allowed, t));
            let notify_title = created_thread
                .as_ref()
                .and_then(|t| t.get("title").and_then(Value::as_str))
                .or_else(|| opt_nonempty(args, "title"))
                .unwrap_or("팀원 질문")
                .to_string();
            let notify_area = opt_nonempty(args, "area_id").map(String::from);
            let notify_body = questions_arr
                .iter()
                .filter_map(|q| q.get("prompt").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            drop(conn);
            state.publish(
                "thread_created",
                Some(json!({"thread_id": thread_id, "reason": "ask_user_question"})),
            );
            notify_owner_member_thread(
                state,
                person_id,
                &notify_title,
                "decision",
                "warn",
                notify_area.as_deref(),
                &notify_body,
                &thread_id,
            );
            tool_result_ok(json!({
                "thread_id": thread_id,
                "thread": created_thread,
                "interaction": interaction,
            }))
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
            if !thread_visible_to_member(&conn, &allowed, person_id, thread) {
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
            let mut filtered = serde_json::Map::new();
            for key in [
                "title",
                "body",
                "decision_question",
                "context_summary",
                "options",
                "recommendation",
                "approve_effect",
                "reject_effect",
                "waiting_reason",
            ] {
                if let Some(v) = args.get(key) {
                    filtered.insert(key.to_string(), v.clone());
                }
            }
            match db::update_thread(&conn, thread_id, &Value::Object(filtered)) {
                Ok(t) => tool_result_ok(sanitize_thread_related_areas(&conn, &allowed, t)),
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
                .filter(|t| thread_visible_to_member(&conn, &allowed, person_id, t))
                .map(|t| sanitize_thread_related_areas(&conn, &allowed, t))
                .collect();
            let allowed_tids: HashSet<String> = scoped
                .iter()
                .filter_map(|t| t.get("thread_id").and_then(Value::as_str).map(String::from))
                .collect();
            let answered_interactions: Vec<Value> =
                db::list_thread_interactions(&conn, None, Some("answered"), db::now_ms())
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|i| {
                        i.get("thread_id")
                            .and_then(Value::as_str)
                            .is_some_and(|tid| allowed_tids.contains(tid))
                    })
                    .collect();
            tool_result_ok(json!({
                "threads": scoped,
                "answered_interactions": answered_interactions,
            }))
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

#[cfg(test)]
mod notify_rate_tests {
    use super::*;

    #[test]
    fn member_notify_title_is_tagged_and_rate_capped_per_person() {
        assert_eq!(format_member_notify_title("Need review"), "[팀원] Need review");
        let mut history = HashMap::new();
        let t0 = Instant::now();
        let win = Duration::from_secs(600);
        for _ in 0..5 {
            assert_eq!(
                decide_member_notify_at(&mut history, "per-a", t0, win, 5),
                MemberNotifyDecision::Send
            );
        }
        assert_eq!(
            decide_member_notify_at(&mut history, "per-a", t0, win, 5),
            MemberNotifyDecision::SendSummary
        );
        assert_eq!(
            decide_member_notify_at(&mut history, "per-a", t0, win, 5),
            MemberNotifyDecision::Suppress
        );
        assert_eq!(
            decide_member_notify_at(&mut history, "per-b", t0, win, 5),
            MemberNotifyDecision::Send
        );
        for _ in 0..5 {
            assert_eq!(
                decide_member_notify_at(&mut history, "per-a", t0 + win, win, 5),
                MemberNotifyDecision::Send
            );
        }
        assert_eq!(
            decide_member_notify_at(&mut history, "per-a", t0 + win, win, 5),
            MemberNotifyDecision::SendSummary
        );
        assert_eq!(
            decide_member_notify_at(&mut history, "per-a", t0 + win, win, 5),
            MemberNotifyDecision::Suppress
        );
    }

    #[test]
    fn mask_hidden_deps_covers_cancelled_dependencies_and_proposals() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks (
                task_id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                status TEXT NOT NULL,
                proposed_by_person_id TEXT,
                approved_at INTEGER
            );
            INSERT INTO tasks VALUES ('T-VIS', 'shared', 'cancelled', NULL, NULL);
            INSERT INTO tasks VALUES ('T-HID-PROJ', 'other', 'cancelled', NULL, NULL);
            INSERT INTO tasks VALUES ('T-PROP-A', 'shared', 'cancelled', 'per-a', NULL);
            INSERT INTO tasks VALUES ('T-PROP-APP', 'shared', 'cancelled', 'per-a', 123);",
        )
        .unwrap();
        let allowed: HashSet<String> = ["shared".to_string()].into_iter().collect();
        let task = json!({
            "depends_on": ["T-VIS", "T-HID-PROJ", "T-PROP-A", "T-PROP-APP"],
            "cancelled_dependencies": ["T-VIS", "T-HID-PROJ", "T-PROP-A", "T-PROP-APP"],
            "parent_task_id": "T-PROP-A",
        });

        let for_b = mask_hidden_deps(&conn, &allowed, "per-b", task.clone());
        assert_eq!(
            for_b["depends_on"],
            json!(["T-VIS", HIDDEN_DEP_LABEL, HIDDEN_DEP_LABEL, "T-PROP-APP"])
        );
        assert_eq!(
            for_b["cancelled_dependencies"],
            json!(["T-VIS", HIDDEN_DEP_LABEL, HIDDEN_DEP_LABEL, "T-PROP-APP"])
        );
        assert_eq!(for_b["parent_task_id"], json!(HIDDEN_DEP_LABEL));

        let for_a = mask_hidden_deps(&conn, &allowed, "per-a", task);
        assert_eq!(
            for_a["depends_on"],
            json!(["T-VIS", HIDDEN_DEP_LABEL, "T-PROP-A", "T-PROP-APP"])
        );
        assert_eq!(
            for_a["cancelled_dependencies"],
            json!(["T-VIS", HIDDEN_DEP_LABEL, "T-PROP-A", "T-PROP-APP"])
        );
        assert_eq!(for_a["parent_task_id"], json!("T-PROP-A"));

        let waiting_b = member_waiting_deps(
            &conn,
            &allowed,
            "per-b",
            &json!({"depends_on": ["T-VIS", "T-HID-PROJ", "T-PROP-A"]}),
        );
        assert_eq!(
            waiting_b,
            vec!["T-VIS (cancelled)", HIDDEN_DEP_LABEL, HIDDEN_DEP_LABEL]
        );
        let waiting_a = member_waiting_deps(
            &conn,
            &allowed,
            "per-a",
            &json!({"depends_on": ["T-PROP-A"]}),
        );
        assert_eq!(waiting_a, vec!["T-PROP-A (cancelled)"]);
    }
}
