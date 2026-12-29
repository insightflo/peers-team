//! Inflight PR and deployment timeline engine for `teamd-core`.
//!
//! Matches the Python reference implementation (`teamd/inflight.py`) in
//! section classification, stack grouping, truthful `need_you` rules, actual
//! rail segments (without fabricated ETA forecasts), 6-step
//! `path_to_production`, and summary KPIs.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use rusqlite::{params_from_iter, types::Value as SqlValue, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::db::{now_ms as db_now_ms, DbError};

pub const MIN_MS: i64 = 60 * 1000;
pub const SHIPPING_WINDOW_MS: i64 = 30 * MIN_MS;

/// Section order is **Action-First** (UXI-R02): the sections a human must act
/// on (failures, reviews) come before passive work, coding, and completions.
pub const INFLIGHT_SECTIONS: &[(&str, &str)] = &[
    ("failing", "확인 필요 · 실패"),
    ("ready_review", "리뷰 대기"),
    ("verifying", "검증 중"),
    ("merge_queue", "병합 대기"),
    ("coding", "작성 중"),
    ("shipping", "배포 중"),
    ("landed", "완료"),
];

const STEP_DEFS: &[(&str, &str)] = &[
    ("agent_exec", "Agent Work"),
    ("pr_checks", "PR Checks"),
    ("verifier_pass", "Verifier Pass"),
    ("human_review", "Human Review"),
    ("merge_train", "Merge Train"),
    ("live_deploy", "Live Deploy"),
];

const TIME_BUCKETS: &[&str] = &[
    "agent_work",
    "verifying",
    "ready_wait",
    "failing",
    "blocked",
    "shipping",
];

fn kind_to_bucket(kind: &str) -> Option<&'static str> {
    match kind {
        "agent_work" => Some("agent_work"),
        "checks" | "verifying" => Some("verifying"),
        "ready_wait" | "merge_queue" => Some("ready_wait"),
        "failed" => Some("failing"),
        "blocked" => Some("blocked"),
        "deploying" => Some("shipping"),
        _ => None,
    }
}

fn has_failure_evidence(
    task: &TaskRow,
    area: &AreaRow,
    accepted_ev: Option<&AcceptedEvidence>,
    audits: &[AuditRow],
) -> bool {
    if area.ci_status.as_deref() == Some("failing") {
        return true;
    }
    if task.reworks > 0 {
        return true;
    }
    if accepted_ev
        .and_then(|e| e.decision.as_deref())
        .is_some_and(|d| d != "pass")
    {
        return true;
    }
    audits.iter().any(|a| a.event == "rework_requested")
}

#[derive(Debug, Clone)]
struct TaskRow {
    task_id: String,
    project_id: String,
    area_id: String,
    title: String,
    assignee_id: Option<String>,
    status: String,
    attempt: i64,
    branch: Option<String>,
    pr_number: Option<i64>,
    merge_sha: Option<String>,
    last_heartbeat: Option<i64>,
    reworks: i64,
    created_at: i64,
    updated_at: i64,
    // UXI-R02 enrichment: task detail fields
    description: String,
    spec_url: Option<String>,
    spec_path: Option<String>,
    issue_url: Option<String>,
    issue_number: Option<i64>,
    acceptance_criteria: Value,
}

#[derive(Debug, Clone, Default)]
struct AreaRow {
    area_id: String,
    name: String,
    branch: Option<String>,
    merge_order: Vec<String>,
    branch_state: Option<String>,
    ci_status: Option<String>,
    mergeable_state: Option<String>,
    area_violation: i64,
    last_synced_at: Option<i64>,
    // UXI-R02 enrichment: GitHub/local git context
    recent_commits: Value,
    pr_title: Option<String>,
    pr_summary: Option<String>,
    pr_additions: i64,
    pr_deletions: i64,
    pr_changed_files: i64,
    pr_files: Value,
    ci_checks: Value,
}

#[derive(Debug, Clone)]
struct MemberRow {
    peer_id: String,
    display_name: String,
    host_id: String,
    active: i64,
}

#[derive(Debug, Clone)]
struct AuditRow {
    seq: i64,
    task_id: String,
    at: i64,
    actor: String,
    event: String,
    detail: Value,
}

#[derive(Debug, Clone)]
struct StackInfo {
    group_id: Option<String>,
    position: usize,
    total: usize,
    blocked_by_areas: Vec<String>,
}

impl StackInfo {
    fn to_value(&self) -> Value {
        json!({
            "group_id": self.group_id,
            "position": self.position,
            "total": self.total,
            "blocked_by_areas": self.blocked_by_areas,
        })
    }
}

fn parse_json_or(raw: Option<&str>, default: Value) -> Value {
    let Some(s) = raw else {
        return default;
    };
    serde_json::from_str::<Value>(s).unwrap_or(default)
}

/// Parse a raw `acceptance_criteria_json` string into a JSON array value.
fn parse_acceptance_or(raw: Option<&str>) -> Value {
    let Some(s) = raw else {
        return Value::Array(Vec::new());
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Value::Array(Vec::new());
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(v @ Value::Array(_)) => v,
        _ => Value::Array(Vec::new()),
    }
}

fn parse_string_vec(raw: Option<&str>) -> Vec<String> {
    let val = parse_json_or(raw, Value::Array(Vec::new()));
    match val {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn table_exists(conn: &Connection, table_name: &str) -> Result<bool, DbError> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table_name],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

fn load_areas(conn: &Connection, project_id: Option<&str>) -> Result<HashMap<String, AreaRow>, DbError> {
    let mut sql = String::from(
        "SELECT area_id, name, branch, merge_order, branch_state, ci_status, mergeable_state, area_violation, last_synced_at, \
         recent_commits_json, pr_title, pr_summary, pr_additions, pr_deletions, pr_changed_files, pr_files_json, ci_checks_json FROM areas",
    );
    let mut params: Vec<SqlValue> = Vec::new();
    if let Some(pid) = project_id {
        sql.push_str(" WHERE project_id = ?1");
        params.push(SqlValue::Text(pid.to_string()));
    }

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |row| {
        let merge_order_raw: Option<String> = row.get(3)?;
        let area_violation: Option<i64> = row.get(7)?;
        Ok(AreaRow {
            area_id: row.get(0)?,
            name: row.get(1)?,
            branch: row.get(2)?,
            merge_order: parse_string_vec(merge_order_raw.as_deref()),
            branch_state: row.get(4)?,
            ci_status: row.get(5)?,
            mergeable_state: row.get(6)?,
            area_violation: area_violation.unwrap_or(0),
            last_synced_at: row.get(8)?,
            recent_commits: parse_json_or(row.get::<_, Option<String>>(9)?.as_deref(), Value::Array(Vec::new())),
            pr_title: row.get(10)?,
            pr_summary: row.get(11)?,
            pr_additions: row.get::<_, Option<i64>>(12)?.unwrap_or(0),
            pr_deletions: row.get::<_, Option<i64>>(13)?.unwrap_or(0),
            pr_changed_files: row.get::<_, Option<i64>>(14)?.unwrap_or(0),
            pr_files: parse_json_or(row.get::<_, Option<String>>(15)?.as_deref(), Value::Array(Vec::new())),
            ci_checks: parse_json_or(row.get::<_, Option<String>>(16)?.as_deref(), Value::Array(Vec::new())),
        })
    })?;

    let mut areas = HashMap::new();
    for row in rows {
        let area = row?;
        areas.insert(area.area_id.clone(), area);
    }
    Ok(areas)
}

fn load_members(conn: &Connection) -> Result<HashMap<String, MemberRow>, DbError> {
    let mut stmt = conn.prepare("SELECT peer_id, display_name, host_id, active FROM members")?;
    let rows = stmt.query_map([], |row| {
        Ok(MemberRow {
            peer_id: row.get(0)?,
            display_name: row.get(1)?,
            host_id: row.get(2)?,
            active: row.get::<_, Option<i64>>(3)?.unwrap_or(0),
        })
    })?;

    let mut members = HashMap::new();
    for row in rows {
        let m = row?;
        members.insert(m.peer_id.clone(), m);
    }
    Ok(members)
}

#[derive(Debug, Clone, Default)]
struct AcceptedEvidence {
    merge_danger_door: Option<String>,
    verifier_id: Option<String>,
    verifier_model: Option<String>,
    decision: Option<String>,
    reported_at: Option<i64>,
}

fn non_empty_trimmed(val: Option<String>) -> Option<String> {
    val.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn load_latest_evidence(
    conn: &Connection,
    task_ids: &[String],
) -> Result<HashMap<String, AcceptedEvidence>, DbError> {
    if task_ids.is_empty() || !table_exists(conn, "evidence")? {
        return Ok(HashMap::new());
    }
    let placeholders = vec!["?"; task_ids.len()].join(",");
    let sql = format!(
        "SELECT task_id, merge_danger_door, reporter_peer_id, producer_model, decision, reported_at \
         FROM evidence \
         WHERE task_id IN ({placeholders}) AND valid = 1 \
         ORDER BY reported_at DESC, received_at DESC"
    );
    let params: Vec<SqlValue> = task_ids.iter().map(|id| SqlValue::Text(id.clone())).collect();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |row| {
        Ok((
            row.get::<_, String>(0)?,
            AcceptedEvidence {
                merge_danger_door: non_empty_trimmed(row.get::<_, Option<String>>(1)?),
                verifier_id: non_empty_trimmed(row.get::<_, Option<String>>(2)?),
                verifier_model: non_empty_trimmed(row.get::<_, Option<String>>(3)?),
                decision: non_empty_trimmed(row.get::<_, Option<String>>(4)?),
                reported_at: row.get::<_, Option<i64>>(5)?,
            },
        ))
    })?;

    let mut latest = HashMap::new();
    for row in rows {
        let (tid, ev) = row?;
        latest.entry(tid).or_insert(ev);
    }
    Ok(latest)
}

fn load_audits(
    conn: &Connection,
    task_ids: &[String],
) -> Result<HashMap<String, Vec<AuditRow>>, DbError> {
    if task_ids.is_empty() || !table_exists(conn, "task_audit")? {
        return Ok(HashMap::new());
    }
    let placeholders = vec!["?"; task_ids.len()].join(",");
    let sql = format!(
        "SELECT seq, task_id, at, actor, event, detail FROM task_audit \
         WHERE task_id IN ({placeholders}) ORDER BY at ASC, seq ASC"
    );
    let params: Vec<SqlValue> = task_ids.iter().map(|id| SqlValue::Text(id.clone())).collect();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |row| {
        let detail_raw: Option<String> = row.get(5)?;
        Ok(AuditRow {
            seq: row.get(0)?,
            task_id: row.get(1)?,
            at: row.get(2)?,
            actor: row.get(3)?,
            event: row.get(4)?,
            detail: parse_json_or(detail_raw.as_deref(), json!({})),
        })
    })?;

    let mut grouped: HashMap<String, Vec<AuditRow>> =
        task_ids.iter().map(|id| (id.clone(), Vec::new())).collect();
    for row in rows {
        let entry = row?;
        grouped.entry(entry.task_id.clone()).or_default().push(entry);
    }
    Ok(grouped)
}

fn compute_stack_map(areas: &HashMap<String, AreaRow>) -> HashMap<String, StackInfo> {
    let mut dependents: HashMap<&str, Vec<&str>> =
        areas.keys().map(|aid| (aid.as_str(), Vec::new())).collect();
    for (aid, area) in areas {
        for dep in &area.merge_order {
            if let Some(list) = dependents.get_mut(dep.as_str()) {
                list.push(aid.as_str());
            }
        }
    }

    let root_for = |aid: &str| -> Option<String> {
        let order = &areas[aid].merge_order;
        if let Some(first) = order.first() {
            return Some(first.clone());
        }
        if dependents.get(aid).is_some_and(|d| !d.is_empty()) {
            return Some(aid.to_string());
        }
        None
    };

    let mut group_totals: HashMap<String, usize> = HashMap::new();
    for (aid, area) in areas {
        if let Some(root) = root_for(aid) {
            let pos = area.merge_order.len() + 1;
            let entry = group_totals.entry(root).or_insert(1);
            if pos > *entry {
                *entry = pos;
            }
        }
    }

    let mut stack_map = HashMap::new();
    for (aid, area) in areas {
        let root = root_for(aid);
        let position = if root.is_some() {
            area.merge_order.len() + 1
        } else {
            1
        };
        let total = root
            .as_ref()
            .and_then(|r| group_totals.get(r).copied())
            .unwrap_or(1);
        let blocked_by = area
            .merge_order
            .iter()
            .filter(|dep| {
                areas
                    .get(dep.as_str())
                    .is_some_and(|a| a.branch_state.as_deref() != Some("merged"))
            })
            .cloned()
            .collect();

        stack_map.insert(
            aid.clone(),
            StackInfo {
                group_id: root,
                position,
                total,
                blocked_by_areas: blocked_by,
            },
        );
    }
    stack_map
}

fn find_done_at(task: &TaskRow, audits: &[AuditRow]) -> i64 {
    for entry in audits.iter().rev() {
        let ev = entry.event.as_str();
        let to_state = entry.detail.get("to").and_then(Value::as_str);
        if ev == "transition" && to_state == Some("done") {
            return entry.at;
        }
        if ev == "merged" || ev == "done" {
            return entry.at;
        }
    }
    if task.updated_at != 0 {
        task.updated_at
    } else {
        task.created_at
    }
}

fn classify_section(
    task: &TaskRow,
    area: &AreaRow,
    merge_danger_door: Option<&str>,
    done_at: i64,
    now_ms: i64,
) -> &'static str {
    let status = task.status.as_str();
    let has_merge_sha = task.merge_sha.as_deref().is_some_and(|s| !s.is_empty());
    let ci_status = area.ci_status.as_deref();
    let mergeable_state = area.mergeable_state.as_deref();
    let area_violation = area.area_violation;

    if status == "done" {
        if has_merge_sha && (now_ms - done_at) <= SHIPPING_WINDOW_MS {
            return "shipping";
        }
        return "landed";
    }

    if status == "blocked"
        || area_violation == 1
        || ci_status == Some("failing")
        || mergeable_state == Some("dirty")
    {
        return "failing";
    }

    if status == "verified" {
        if merge_danger_door == Some("one-way") {
            return "ready_review";
        }
        if ci_status == Some("passing") && mergeable_state == Some("clean") && area_violation == 0 {
            return "merge_queue";
        }
        return "ready_review";
    }

    if status == "verifying" {
        return "verifying";
    }

    "coding"
}

fn compute_need_you(
    section: &str,
    area_violation: i64,
    merge_danger_door: Option<&str>,
    task_status: &str,
    ci_status: Option<&str>,
    mergeable_state: Option<&str>,
    has_assignee: bool,
) -> (bool, Option<&'static str>) {
    if area_violation == 1 {
        return (true, Some("영역 위반(shared 분리)"));
    }
    if section == "failing" {
        if ci_status == Some("failing") {
            return if has_assignee {
                (true, Some("CI 실패 — 확인 필요"))
            } else {
                (true, Some("CI 실패 — 수정 담당자 없음"))
            };
        }
        if mergeable_state == Some("dirty") {
            return (true, Some("병합 충돌 — 확인 필요"));
        }
        if task_status == "blocked" {
            return if has_assignee {
                (true, Some("작업 차단됨 — 확인 필요"))
            } else {
                (true, Some("작업 차단됨 — 담당자 미배정"))
            };
        }
        return (true, Some("확인 필요"));
    }
    if section == "ready_review" {
        if merge_danger_door == Some("one-way") {
            return (true, Some("one-way 리스크 확인"));
        }
        return (true, Some("머지 승인 대기"));
    }
    (false, None)
}

fn make_segment(
    kind: &str,
    label: &str,
    start_ms: i64,
    end_ms: i64,
    seg_status: &str,
    forecast: bool,
) -> Value {
    let e = end_ms.max(start_ms);
    json!({
        "kind": kind,
        "label": label,
        "start_ms": start_ms,
        "end_ms": e,
        "duration_ms": e - start_ms,
        "status": seg_status,
        "forecast": forecast,
    })
}

fn build_rail_and_activity(
    task: &TaskRow,
    section: &str,
    is_failure: bool,
    audits: &[AuditRow],
    done_at: i64,
    now_ms: i64,
) -> (Vec<Value>, Value, Option<i64>) {
    let created_at = if task.created_at != 0 {
        task.created_at
    } else {
        now_ms
    };
    let mut segments: Vec<Value> = Vec::new();

    let mut work_start: Option<i64> = None;
    let mut verify_start: Option<i64> = None;
    let mut verified_at: Option<i64> = None;
    let mut failed_at: Option<i64> = None;

    for entry in audits {
        let at = entry.at.min(now_ms);
        let ev = entry.event.as_str();
        let to_state = entry.detail.get("to").and_then(Value::as_str);
        if ev == "transition" {
            if matches!(to_state, Some("running" | "accepted" | "dispatched"))
                && work_start.is_none()
            {
                work_start = Some(at);
            } else if to_state == Some("verifying") {
                verify_start = Some(at);
            } else if to_state == Some("verified") {
                verified_at = Some(at);
            } else if to_state == Some("blocked") {
                failed_at = Some(at);
            }
        } else if ev == "evidence_verified" && verified_at.is_none() {
            verified_at = Some(at);
        } else if matches!(ev, "rework_requested" | "area_violation_detected")
            && failed_at.is_none()
        {
            failed_at = Some(at);
        }
    }

    let work_start = work_start.unwrap_or_else(|| created_at.min(now_ms));

    // Actual elapsed segments (forecast=false)
    let mut cursor = work_start;
    if let Some(vs) = verify_start.filter(|&v| v >= cursor) {
        segments.push(make_segment("agent_work", "Agent Work", cursor, vs, "done", false));
        cursor = vs;
    } else if let Some(va) = verified_at.filter(|&v| v >= cursor) {
        segments.push(make_segment("agent_work", "Agent Work", cursor, va, "done", false));
        cursor = va;
    } else if let Some(fa) = failed_at.filter(|&v| v >= cursor) {
        segments.push(make_segment("agent_work", "Agent Work", cursor, fa, "done", false));
        cursor = fa;
    } else if section == "coding" {
        segments.push(make_segment("agent_work", "Agent Work", cursor, now_ms, "active", false));
        cursor = now_ms;
    } else if matches!(section, "shipping" | "landed") {
        let end_work = done_at.min(now_ms);
        segments.push(make_segment("agent_work", "Agent Work", cursor, end_work, "done", false));
        cursor = end_work;
    }

    if verify_start.is_some() {
        if let Some(va) = verified_at.filter(|&v| v >= cursor) {
            segments.push(make_segment("verifying", "Verifying", cursor, va, "done", false));
            cursor = va;
        } else if let Some(fa) = failed_at.filter(|&v| v >= cursor) {
            let st = if is_failure { "failed" } else { "blocked" };
            segments.push(make_segment("verifying", "Verifying", cursor, fa, st, false));
            cursor = fa;
        } else if section == "verifying" {
            segments.push(make_segment("verifying", "Verifying", cursor, now_ms, "active", false));
            cursor = now_ms;
        }
    }

    if verified_at.is_some() {
        if matches!(section, "shipping" | "landed") {
            let end_wait = done_at.min(now_ms);
            if end_wait > cursor {
                segments.push(make_segment("ready_wait", "Ready Wait", cursor, end_wait, "done", false));
                cursor = end_wait;
            }
        } else if section == "merge_queue" {
            segments.push(make_segment("merge_queue", "Merge Queue", cursor, now_ms, "active", false));
            cursor = now_ms;
        } else if section == "ready_review" {
            segments.push(make_segment("ready_wait", "Ready Wait", cursor, now_ms, "active", false));
            cursor = now_ms;
        }
    }

    if section == "failing" {
        let fail_start = failed_at.filter(|&f| f >= cursor).unwrap_or(cursor);
        if fail_start > cursor {
            segments.push(make_segment("agent_work", "Agent Work", cursor, fail_start, "done", false));
            cursor = fail_start;
        }
        if is_failure {
            segments.push(make_segment("failed", "Failed", cursor, now_ms, "failed", false));
        } else {
            segments.push(make_segment("blocked", "Blocked", cursor, now_ms, "blocked", false));
        }
    } else if section == "shipping" {
        let deploy_start = done_at.min(now_ms);
        segments.push(make_segment("deploying", "Deploying", deploy_start, now_ms, "active", false));
    } else if section == "landed" {
        let deploy_start = done_at.min(now_ms);
        segments.push(make_segment("deploying", "Deployed", deploy_start, deploy_start, "done", false));
    }

    if segments.is_empty() {
        segments.push(make_segment("agent_work", "Agent Work", work_start, now_ms, "active", false));
    }

    // Do not invent ETA forecasts or hardcoded future segment durations when
    // no historical stage-duration data exists.
    let forecast_live_in_min: Option<i64> = None;

    let is_active = section == "coding"
        || matches!(task.status.as_str(), "running" | "accepted" | "dispatched");
    let raw_act_end = if is_active {
        now_ms
    } else {
        task.last_heartbeat
            .filter(|&hb| hb != 0)
            .unwrap_or_else(|| audits.last().map(|a| a.at).unwrap_or(work_start))
    };
    let act_end = raw_act_end.min(now_ms).max(work_start);
    let last_event = audits.last().map(|a| a.event.clone());

    let activity = json!({
        "start_ms": work_start,
        "end_ms": act_end,
        "active": is_active,
        "last_event": last_event,
    });

    (segments, activity, forecast_live_in_min)
}

fn build_path_to_production(
    task: &TaskRow,
    area: &AreaRow,
    section: &str,
    is_failure: bool,
    accepted_evidence: Option<&AcceptedEvidence>,
    audits: &[AuditRow],
    done_at: i64,
) -> Vec<Value> {
    let merge_danger_door = accepted_evidence.and_then(|e| e.merge_danger_door.as_deref());
    let status = task.status.as_str();
    let pr_number = task.pr_number;
    let ci_status = area.ci_status.as_deref();
    let mergeable_state = area.mergeable_state.as_deref();
    let area_violation = area.area_violation;

    let work_at = Some(task.created_at);
    let mut verify_at: Option<i64> = None;
    let mut verified_at: Option<i64> = None;

    for entry in audits {
        let ev = entry.event.as_str();
        let to_state = entry.detail.get("to").and_then(Value::as_str);
        if ev == "transition" {
            if to_state == Some("verifying") {
                verify_at = Some(entry.at);
            } else if to_state == Some("verified") {
                verified_at = Some(entry.at);
            }
        } else if ev == "evidence_verified" && verified_at.is_none() {
            verified_at = Some(entry.at);
        }
    }

    // 1. agent_exec
    let s1 = if matches!(status, "verifying" | "verified" | "done")
        || (status == "blocked" && pr_number.is_some())
    {
        "done"
    } else if matches!(status, "running" | "accepted" | "dispatched") {
        "active"
    } else if status == "blocked" {
        if is_failure { "failed" } else { "blocked" }
    } else {
        "pending"
    };

    // 2. pr_checks
    let s2 = if ci_status == Some("failing") || mergeable_state == Some("dirty") || area_violation == 1 {
        "failed"
    } else if ci_status == Some("passing") && mergeable_state == Some("clean") && area_violation == 0 {
        "done"
    } else if ci_status == Some("pending") {
        "active"
    } else {
        "pending"
    };

    // 3. verifier_pass
    let s3 = if matches!(status, "verified" | "done") {
        "done"
    } else if status == "blocked"
        && accepted_evidence
            .and_then(|e| e.decision.as_deref())
            .is_some_and(|d| d != "pass")
    {
        "failed"
    } else if status == "verifying" {
        "active"
    } else {
        "pending"
    };

    // 4. human_review
    let s4 = if matches!(section, "merge_queue" | "shipping" | "landed") {
        "done"
    } else if section == "ready_review" {
        "active"
    } else {
        "pending"
    };

    // 5. merge_train
    let s5 = if matches!(section, "shipping" | "landed") {
        "done"
    } else if section == "merge_queue" {
        "active"
    } else {
        "pending"
    };

    // 6. live_deploy
    let s6 = if section == "landed" {
        "done"
    } else if section == "shipping" {
        "active"
    } else {
        "pending"
    };

    let branch_label = task
        .branch
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| area.branch.as_deref().filter(|s| !s.is_empty()))
        .unwrap_or("None");

    let shipped_at = if matches!(section, "shipping" | "landed") {
        Some(done_at)
    } else {
        None
    };

    let states: [(&str, Option<i64>, String); 6] = [
        (s1, work_at, format!("branch={branch_label}")),
        (
            s2,
            area.last_synced_at,
            format!(
                "ci={}, mergeable={}",
                ci_status.unwrap_or("unknown"),
                mergeable_state.unwrap_or("unknown")
            ),
        ),
        (
            s3,
            verified_at.or(verify_at),
            format!("door={}", merge_danger_door.unwrap_or("unknown")),
        ),
        (
            s4,
            verified_at,
            if merge_danger_door == Some("one-way") {
                "one-way risk check".to_string()
            } else {
                "approval".to_string()
            },
        ),
        (
            s5,
            shipped_at,
            match pr_number {
                Some(pr) => format!("pr=#{pr}"),
                None => "no pr".to_string(),
            },
        ),
        (
            s6,
            shipped_at,
            format!(
                "sha={}",
                task.merge_sha
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("-")
            ),
        ),
    ];

    STEP_DEFS
        .iter()
        .enumerate()
        .map(|(idx, (step_key, label))| {
            let (st, at_ms, ref detail) = states[idx];
            json!({
                "step": step_key,
                "label": label,
                "state": st,
                "at_ms": at_ms,
                "duration_ms": Value::Null,
                "detail": detail,
            })
        })
        .collect()
}

fn compute_time_breakdown_pct(items: &[Value]) -> Value {
    let mut totals: HashMap<&str, i64> = TIME_BUCKETS.iter().map(|&b| (b, 0)).collect();
    for item in items {
        if let Some(rail) = item.get("rail").and_then(Value::as_array) {
            for seg in rail {
                if seg.get("forecast").and_then(Value::as_bool).unwrap_or(false) {
                    continue;
                }
                let kind = seg.get("kind").and_then(Value::as_str).unwrap_or("");
                if let Some(bucket) = kind_to_bucket(kind) {
                    let dur = seg
                        .get("duration_ms")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                        .max(0);
                    *totals.entry(bucket).or_insert(0) += dur;
                }
            }
        }
    }

    let grand_total: i64 = totals.values().sum();
    if grand_total <= 0 {
        let mut map = Map::new();
        for &b in TIME_BUCKETS {
            map.insert(b.to_string(), json!(0));
        }
        return Value::Object(map);
    }

    let mut raw: HashMap<&str, f64> = HashMap::new();
    let mut floored: HashMap<&str, i64> = HashMap::new();
    for &b in TIME_BUCKETS {
        let r = (totals[b] as f64 * 100.0) / grand_total as f64;
        raw.insert(b, r);
        floored.insert(b, r.floor() as i64);
    }

    let remainder = 100 - floored.values().sum::<i64>();
    if remainder > 0 {
        let mut order: Vec<&str> = TIME_BUCKETS.to_vec();
        order.sort_by(|a, b| {
            let fa = raw[a] - floored[a] as f64;
            let fb = raw[b] - floored[b] as f64;
            fb.partial_cmp(&fa).unwrap_or(Ordering::Equal)
        });
        for &b in order.iter().take(remainder as usize) {
            *floored.entry(b).or_insert(0) += 1;
        }
    }

    let mut map = Map::new();
    for &b in TIME_BUCKETS {
        map.insert(b.to_string(), json!(floored[b]));
    }
    Value::Object(map)
}

/// Return an area view whose PR/CI/diff fields are cleared when a task has no `pr_number`,
/// while keeping structural area metadata (`area_id`, `name`, `branch`, `merge_order`, `branch_state`).
fn area_for_task(area: &AreaRow, has_pr: bool) -> AreaRow {
    if has_pr {
        return area.clone();
    }
    AreaRow {
        area_id: area.area_id.clone(),
        name: area.name.clone(),
        branch: area.branch.clone(),
        merge_order: area.merge_order.clone(),
        branch_state: area.branch_state.clone(),
        ci_status: None,
        mergeable_state: None,
        area_violation: 0,
        last_synced_at: None,
        recent_commits: Value::Array(Vec::new()),
        pr_title: None,
        pr_summary: None,
        pr_additions: 0,
        pr_deletions: 0,
        pr_changed_files: 0,
        pr_files: Value::Array(Vec::new()),
        ci_checks: Value::Array(Vec::new()),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_inflight_item(
    task: &TaskRow,
    area: &AreaRow,
    members: &HashMap<String, MemberRow>,
    accepted_ev: Option<&AcceptedEvidence>,
    audits: &[AuditRow],
    stack_map: &HashMap<String, StackInfo>,
    current_ms: i64,
) -> (&'static str, Value) {
    let tid = &task.task_id;
    let aid = &task.area_id;
    let effective_area = area_for_task(area, task.pr_number.is_some());
    let merge_danger_door = accepted_ev.and_then(|e| e.merge_danger_door.as_deref());
    let verifier_id = accepted_ev.and_then(|e| e.verifier_id.as_deref());
    let verifier_model = accepted_ev.and_then(|e| e.verifier_model.as_deref());
    let verified_at = accepted_ev.and_then(|e| e.reported_at);
    let done_at = find_done_at(task, audits);

    let has_assignee = task
        .assignee_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let section = classify_section(task, &effective_area, merge_danger_door, done_at, current_ms);
    let is_failure = has_failure_evidence(task, &effective_area, accepted_ev, audits);
    let area_violation = effective_area.area_violation;
    let (need_you, need_you_reason) = compute_need_you(
        section,
        area_violation,
        merge_danger_door,
        task.status.as_str(),
        effective_area.ci_status.as_deref(),
        effective_area.mergeable_state.as_deref(),
        has_assignee,
    );
    let (rail, agent_activity, forecast_live_in_min) =
        build_rail_and_activity(task, section, is_failure, audits, done_at, current_ms);
    let path_to_production = build_path_to_production(
        task,
        &effective_area,
        section,
        is_failure,
        accepted_ev,
        audits,
        done_at,
    );

    let member = task.assignee_id.as_deref().and_then(|id| members.get(id));
    let assignee = json!({
        "peer_id": member.map(|m| m.peer_id.as_str()).or(task.assignee_id.as_deref()),
        "display_name": member.map(|m| m.display_name.as_str()),
        "host_id": member.map(|m| m.host_id.as_str()),
        "active_now": member.is_some_and(|m| m.active != 0)
            && matches!(task.status.as_str(), "running" | "accepted" | "dispatched"),
    });

    let recent_events: Vec<Value> = audits
        .iter()
        .rev()
        .take(5)
        .map(|e| {
            json!({
                "seq": e.seq,
                "at": e.at,
                "actor": e.actor,
                "event": e.event,
                "detail": e.detail,
            })
        })
        .collect();

    let stack_val = stack_map
        .get(aid)
        .map(StackInfo::to_value)
        .unwrap_or_else(|| {
            json!({
                "group_id": Value::Null,
                "position": 1,
                "total": 1,
                "blocked_by_areas": [],
            })
        });

    let area_name = if effective_area.area_id.is_empty() {
        aid.as_str()
    } else {
        effective_area.name.as_str()
    };

    let branch_val = task
        .branch
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| effective_area.branch.as_deref().filter(|s| !s.is_empty()));

    let item = json!({
        "id": tid,
        "project_id": task.project_id,
        "pr_number": task.pr_number,
        "title": task.title,
        "branch": branch_val,
        "area_id": aid,
        "area_name": area_name,
        "section": section,
        "status": task.status,
        "assignee": assignee,
        "verifier_id": verifier_id,
        "verifier_model": verifier_model,
        "verified_at": verified_at,
        "stack": stack_val,
        "ci_status": effective_area.ci_status,
        "mergeable_state": effective_area.mergeable_state,
        "area_violation": area_violation,
        "merge_danger_door": merge_danger_door,
        "reworks": task.reworks,
        "attempt": task.attempt,
        "need_you": need_you,
        "need_you_reason": need_you_reason,
        "rail": rail,
        "agent_activity": agent_activity,
        "forecast_live_in_min": forecast_live_in_min,
        "path_to_production": path_to_production,
        "recent_events": recent_events,
        // UXI-R02: linked-area PR / commit / CI context (only when task has a PR)
        "pr_title": effective_area.pr_title,
        "pr_summary": effective_area.pr_summary,
        "pr_additions": effective_area.pr_additions,
        "pr_deletions": effective_area.pr_deletions,
        "pr_changed_files": effective_area.pr_changed_files,
        "pr_files": effective_area.pr_files,
        "ci_checks": effective_area.ci_checks,
        "recent_commits": effective_area.recent_commits,
        // UXI-R02: linked-task detail fields
        "task_description": task.description,
        "spec_path": task.spec_path,
        "spec_url": task.spec_url,
        "issue_number": task.issue_number,
        "issue_url": task.issue_url,
        "acceptance_criteria": task.acceptance_criteria,
    });

    (section, item)
}

/// Build deterministic inflight PR/deployment timeline board from SQLite state.
///
/// Only tasks with a `pr_number` are emitted as PR board rows; active tasks
/// without a PR are counted separately under `summary.non_pr_active_count` and
/// `summary.non_pr_breakdown`.
pub fn build_inflight_board(
    conn: &Connection,
    project_id: Option<&str>,
    now: Option<i64>,
) -> Result<Value, DbError> {
    let current_ms = now.unwrap_or_else(db_now_ms);

    let mut sql = String::from(
        "SELECT task_id, project_id, area_id, title, assignee_id, status, attempt, branch, pr_number, merge_sha, last_heartbeat, reworks, created_at, updated_at, \
         description, spec_url, spec_path, issue_url, issue_number, acceptance_criteria_json \
         FROM tasks \
         WHERE pr_number IS NOT NULL",
    );
    let mut params: Vec<SqlValue> = Vec::new();
    if let Some(pid) = project_id {
        sql.push_str(" AND project_id = ?1");
        params.push(SqlValue::Text(pid.to_string()));
    }
    sql.push_str(" ORDER BY sort_order ASC, created_at ASC");

    let mut non_pr_sql = String::from(
        "SELECT \
            COUNT(*), \
            COALESCE(SUM(CASE WHEN status = 'running' THEN 1 ELSE 0 END), 0), \
            COALESCE(SUM(CASE WHEN status = 'verifying' THEN 1 ELSE 0 END), 0), \
            COALESCE(SUM(CASE WHEN status = 'blocked' THEN 1 ELSE 0 END), 0) \
         FROM tasks \
         WHERE pr_number IS NULL AND status IN ('running', 'verifying', 'blocked')",
    );
    let mut non_pr_params: Vec<SqlValue> = Vec::new();
    if let Some(pid) = project_id {
        non_pr_sql.push_str(" AND project_id = ?1");
        non_pr_params.push(SqlValue::Text(pid.to_string()));
    }
    let (non_pr_active_count, non_pr_running_count, non_pr_verifying_count, non_pr_blocked_count): (i64, i64, i64, i64) =
        conn.query_row(&non_pr_sql, params_from_iter(non_pr_params), |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;

    let mut stmt = conn.prepare(&sql)?;
    let task_rows: Vec<TaskRow> = stmt
        .query_map(params_from_iter(params), |row| {
            Ok(TaskRow {
                task_id: row.get(0)?,
                project_id: row.get(1)?,
                area_id: row.get(2)?,
                title: row.get(3)?,
                assignee_id: row.get(4)?,
                status: row.get(5)?,
                attempt: row.get::<_, Option<i64>>(6)?.unwrap_or(0),
                branch: row.get(7)?,
                pr_number: row.get(8)?,
                merge_sha: row.get(9)?,
                last_heartbeat: row.get(10)?,
                reworks: row.get::<_, Option<i64>>(11)?.unwrap_or(0),
                created_at: row.get(12)?,
                updated_at: row.get(13)?,
                description: row.get::<_, Option<String>>(14)?.unwrap_or_default(),
                spec_url: row.get(15)?,
                spec_path: row.get(16)?,
                issue_url: row.get(17)?,
                issue_number: row.get(18)?,
                acceptance_criteria: parse_acceptance_or(
                    row.get::<_, Option<String>>(19)?.as_deref(),
                ),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let task_ids: Vec<String> = task_rows.iter().map(|t| t.task_id.clone()).collect();
    let areas = load_areas(conn, project_id)?;
    let members = load_members(conn)?;
    let latest_evidence = load_latest_evidence(conn, &task_ids)?;
    let audits_by_task = load_audits(conn, &task_ids)?;
    let stack_map = compute_stack_map(&areas);

    let mut section_buckets: BTreeMap<&'static str, Vec<Value>> = INFLIGHT_SECTIONS
        .iter()
        .map(|&(key, _)| (key, Vec::new()))
        .collect();
    let mut all_items: Vec<Value> = Vec::new();
    let default_area = AreaRow::default();

    for task in &task_rows {
        let tid = &task.task_id;
        let area = areas.get(&task.area_id).unwrap_or(&default_area);
        let audits = audits_by_task.get(tid).map(Vec::as_slice).unwrap_or(&[]);
        let accepted_ev = latest_evidence.get(tid);
        let (section, item) = build_inflight_item(
            task,
            area,
            &members,
            accepted_ev,
            audits,
            &stack_map,
            current_ms,
        );

        if let Some(bucket) = section_buckets.get_mut(section) {
            bucket.push(item.clone());
        }
        all_items.push(item);
    }

    let need_you_items: Vec<&Value> = all_items
        .iter()
        .filter(|it| it.get("need_you").and_then(Value::as_bool).unwrap_or(false))
        .collect();

    let to_approve = need_you_items
        .iter()
        .filter(|it| it.get("need_you_reason").and_then(Value::as_str) == Some("머지 승인 대기"))
        .count();
    let review_risk = need_you_items
        .iter()
        .filter(|it| it.get("need_you_reason").and_then(Value::as_str) == Some("one-way 리스크 확인"))
        .count();
    let item_has_failed_rail = |it: &Value| -> bool {
        it.get("rail")
            .and_then(Value::as_array)
            .is_some_and(|r| {
                r.iter()
                    .any(|s| s.get("kind").and_then(Value::as_str) == Some("failed"))
            })
    };
    let failing = need_you_items
        .iter()
        .filter(|it| item_has_failed_rail(it))
        .count();
    let blocked = need_you_items
        .iter()
        .filter(|it| {
            !item_has_failed_rail(it)
                && (it.get("section").and_then(Value::as_str) == Some("failing")
                    || it.get("area_violation").and_then(Value::as_i64) == Some(1))
        })
        .count();

    let next_live = all_items
        .iter()
        .filter_map(|it| {
            let mins = it.get("forecast_live_in_min").and_then(Value::as_i64)?;
            let id = it.get("id").and_then(Value::as_str).unwrap_or("");
            Some((mins, id, it))
        })
        .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)))
        .map(|(mins, id, best)| {
            json!({
                "task_id": id,
                "pr_number": best.get("pr_number").cloned().unwrap_or(Value::Null),
                "title": best.get("title").cloned().unwrap_or(Value::Null),
                "live_in_min": mins,
            })
        });

    let mut min_start: Option<i64> = None;
    let mut max_end: Option<i64> = None;
    for it in &all_items {
        if let Some(rail) = it.get("rail").and_then(Value::as_array) {
            for seg in rail {
                if let Some(s) = seg.get("start_ms").and_then(Value::as_i64) {
                    min_start = Some(min_start.map_or(s, |cur| cur.min(s)));
                }
                if let Some(e) = seg.get("end_ms").and_then(Value::as_i64) {
                    max_end = Some(max_end.map_or(e, |cur| cur.max(e)));
                }
            }
        }
    }
    let min_ms = min_start.unwrap_or(current_ms - 60 * MIN_MS);
    let max_ms = max_end.unwrap_or(current_ms + 60 * MIN_MS);

    let landed_count = section_buckets["shipping"].len() + section_buckets["landed"].len();

    let summary = json!({
        "need_you_count": need_you_items.len(),
        "need_you_breakdown": {
            "to_approve": to_approve,
            "review_risk": review_risk,
            "failing": failing,
            "blocked": blocked,
        },
        "non_pr_active_count": non_pr_active_count,
        "non_pr_breakdown": {
            "running": non_pr_running_count,
            "verifying": non_pr_verifying_count,
            "blocked": non_pr_blocked_count,
        },
        "next_live": next_live,
        "landed_count": landed_count,
        "time_breakdown_pct": compute_time_breakdown_pct(&all_items),
        "now_ms": current_ms,
        "range": {
            "min_ms": min_ms,
            "max_ms": max_ms,
        },
    });

    let sections: Vec<Value> = INFLIGHT_SECTIONS
        .iter()
        .map(|&(key, label)| {
            let items = section_buckets.remove(key).unwrap_or_default();
            json!({
                "key": key,
                "label": label,
                "count": items.len(),
                "items": items,
            })
        })
        .collect();

    Ok(json!({
        "summary": summary,
        "sections": sections,
    }))
}

/// Alias for `build_inflight_board` matching the timeline naming convention.
pub fn build_inflight_timeline(
    conn: &Connection,
    project_id: Option<&str>,
    now_ms_opt: Option<i64>,
) -> Result<Value, DbError> {
    build_inflight_board(conn, project_id, now_ms_opt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{init_db, now_ms};
    use crate::seed::seed_demo_data;
    use rusqlite::params;

    const HOUR_MS: i64 = 60 * MIN_MS;

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory sqlite");
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        init_db(&conn).expect("init_db");
        conn
    }

    fn find_item<'a>(board: &'a Value, task_id: &str) -> &'a Value {
        for sec in board["sections"].as_array().expect("sections array") {
            for item in sec["items"].as_array().expect("items array") {
                if item["id"].as_str() == Some(task_id) {
                    return item;
                }
            }
        }
        panic!("Task {task_id} not found in inflight board");
    }

    #[test]
    fn test_seed_data_board_sections_summary_and_need_you() {
        let conn = setup_db();
        seed_demo_data(&conn, true).unwrap();
        let now = now_ms() + 1000;
        let board = build_inflight_board(&conn, Some("peers-bridge"), Some(now)).unwrap();

        let section_keys: Vec<&str> = board["sections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["key"].as_str().unwrap())
            .collect();
        assert_eq!(
            section_keys,
            vec![
                "failing",
                "ready_review",
                "verifying",
                "merge_queue",
                "coding",
                "shipping",
                "landed",
            ]
        );
        // Action-First: the first section is `failing` (확인 필요 · 실패)
        assert_eq!(board["sections"][0]["label"].as_str().unwrap(), "확인 필요 · 실패");

        let by_key: HashMap<&str, &Value> = board["sections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| (s["key"].as_str().unwrap(), s))
            .collect();

        let item_ids = |key: &str| -> Vec<&str> {
            by_key[key]["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["id"].as_str().unwrap())
                .collect()
        };

        assert_eq!(item_ids("landed"), vec!["T-01", "T-02"]);
        assert_eq!(item_ids("merge_queue"), vec!["T-03"]);
        assert_eq!(item_ids("verifying"), vec!["T-05"]);
        assert_eq!(item_ids("failing"), vec!["T-04", "T-06"]);
        assert_eq!(by_key["shipping"]["count"].as_i64(), Some(0));
        assert_eq!(by_key["ready_review"]["count"].as_i64(), Some(0));
        assert_eq!(by_key["coding"]["count"].as_i64(), Some(0));

        let summary = &board["summary"];
        assert_eq!(summary["need_you_count"].as_i64(), Some(2));
        assert_eq!(
            summary["need_you_breakdown"],
            json!({"to_approve": 0, "review_risk": 0, "failing": 2, "blocked": 0})
        );
        assert_eq!(summary["landed_count"].as_i64(), Some(2));
        assert_eq!(summary["now_ms"].as_i64(), Some(now));
        assert!(
            summary["range"]["min_ms"].as_i64().unwrap()
                < summary["range"]["max_ms"].as_i64().unwrap()
        );
        let pct_sum: i64 = summary["time_breakdown_pct"]
            .as_object()
            .unwrap()
            .values()
            .map(|v| v.as_i64().unwrap())
            .sum();
        assert_eq!(pct_sum, 100);

        assert!(summary["next_live"].is_null());

        let t05 = find_item(&board, "T-05");
        assert_eq!(t05["stack"]["group_id"].as_str(), Some("shared"));
        assert_eq!(t05["stack"]["position"].as_i64(), Some(2));
        assert_eq!(t05["stack"]["total"].as_i64(), Some(3));
        assert_eq!(t05["stack"]["blocked_by_areas"], json!(["shared"]));
    }

    #[test]
    fn test_verified_one_way_risk_goes_to_ready_review_with_need_you() {
        let conn = setup_db();
        seed_demo_data(&conn, true).unwrap();
        let now = now_ms();

        conn.execute(
            "INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status,
                target_head, decision, producer_model, merge_danger_door,
                merge_danger_rad, reporter_host_id, reporter_peer_id,
                verdict_sha256, payload_path, valid, reject_reason,
                reported_at, received_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            params![
                "EV-03",
                "idem-ev-03",
                "T-03",
                "fk_shared_03",
                "pass",
                "aabbccddeeff00112233445566778899aabbccdd",
                "pass",
                "claude-sonnet",
                "one-way",
                "high",
                "mac",
                "mac-verifier",
                "0".repeat(64),
                "/tmp/ev03.json",
                1,
                Option::<String>::None,
                now - 5 * MIN_MS,
                now - 4 * MIN_MS,
            ],
        )
        .unwrap();

        let board = build_inflight_board(&conn, Some("peers-bridge"), Some(now)).unwrap();
        let t03 = find_item(&board, "T-03");
        assert_eq!(t03["section"].as_str(), Some("ready_review"));
        assert_eq!(t03["need_you"].as_bool(), Some(true));
        assert_eq!(
            t03["need_you_reason"].as_str(),
            Some("one-way 리스크 확인")
        );
        assert_eq!(t03["merge_danger_door"].as_str(), Some("one-way"));
        assert_eq!(
            board["summary"]["need_you_breakdown"]["review_risk"].as_i64(),
            Some(1)
        );
    }

    #[test]
    fn test_area_violation_and_blocked_classify_as_failing_with_need_you() {
        let conn = setup_db();
        seed_demo_data(&conn, true).unwrap();
        let now = now_ms();
        let board = build_inflight_board(&conn, Some("peers-bridge"), Some(now)).unwrap();

        let t04 = find_item(&board, "T-04");
        assert_eq!(t04["section"].as_str(), Some("failing"));
        assert_eq!(t04["need_you"].as_bool(), Some(true));
        assert_eq!(
            t04["need_you_reason"].as_str(),
            Some("작업 차단됨 — 확인 필요")
        );
        assert_eq!(t04["ci_status"].as_str(), Some("pending"));

        let t06 = find_item(&board, "T-06");
        assert_eq!(t06["section"].as_str(), Some("failing"));
        assert_eq!(t06["need_you"].as_bool(), Some(true));
        assert_eq!(t06["area_violation"].as_i64(), Some(1));
        assert_eq!(
            t06["need_you_reason"].as_str(),
            Some("영역 위반(shared 분리)")
        );
    }

    #[test]
    fn test_done_with_merge_sha_transitions_shipping_to_shipped() {
        let conn = setup_db();
        seed_demo_data(&conn, true).unwrap();
        let now = now_ms();
        let merge_time = now - 10 * MIN_MS;

        conn.execute(
            "UPDATE tasks SET status = 'done', merge_sha = 'deadbeef1', updated_at = ?1 WHERE task_id = 'T-03'",
            params![merge_time],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail) VALUES (?1, ?2, 'teamd', 'transition', ?3)",
            params![
                "T-03",
                merge_time,
                json!({"from": "verified", "to": "done", "merge_sha": "deadbeef1"}).to_string(),
            ],
        )
        .unwrap();

        let board_shipping = build_inflight_board(&conn, Some("peers-bridge"), Some(now)).unwrap();
        let t03_shipping = find_item(&board_shipping, "T-03");
        assert_eq!(t03_shipping["section"].as_str(), Some("shipping"));
        assert_eq!(t03_shipping["need_you"].as_bool(), Some(false));
        assert!(t03_shipping["forecast_live_in_min"].is_null());

        let later = merge_time + SHIPPING_WINDOW_MS + 60_000;
        let board_shipped =
            build_inflight_board(&conn, Some("peers-bridge"), Some(later)).unwrap();
        let t03_shipped = find_item(&board_shipped, "T-03");
        assert_eq!(t03_shipped["section"].as_str(), Some("landed"));
        assert!(t03_shipped["forecast_live_in_min"].is_null());
    }

    #[test]
    fn test_rail_actual_and_forecast_and_path_to_production() {
        let conn = setup_db();
        seed_demo_data(&conn, true).unwrap();
        let now = now_ms();
        let board = build_inflight_board(&conn, Some("peers-bridge"), Some(now)).unwrap();

        let t05 = find_item(&board, "T-05");
        let rail = t05["rail"].as_array().unwrap();
        let actual: Vec<&Value> = rail
            .iter()
            .filter(|s| !s["forecast"].as_bool().unwrap())
            .collect();
        let forecast: Vec<&Value> = rail
            .iter()
            .filter(|s| s["forecast"].as_bool().unwrap())
            .collect();
        assert!(!actual.is_empty());
        assert!(forecast.is_empty());
        assert!(actual.iter().all(|s| s["end_ms"].as_i64().unwrap() <= now));
        assert!(t05["forecast_live_in_min"].is_null());

        let steps = t05["path_to_production"].as_array().unwrap();
        let step_names: Vec<&str> = steps
            .iter()
            .map(|s| s["step"].as_str().unwrap())
            .collect();
        assert_eq!(
            step_names,
            vec![
                "agent_exec",
                "pr_checks",
                "verifier_pass",
                "human_review",
                "merge_train",
                "live_deploy",
            ]
        );
        let step_map: HashMap<&str, &str> = steps
            .iter()
            .map(|s| (s["step"].as_str().unwrap(), s["state"].as_str().unwrap()))
            .collect();
        assert_eq!(step_map["agent_exec"], "done");
        assert_eq!(step_map["verifier_pass"], "active");
        assert_eq!(step_map["live_deploy"], "pending");
        assert!(t05["recent_events"].as_array().unwrap().len() <= 5);
    }

    #[test]
    fn test_project_id_filtering() {
        let conn = setup_db();
        seed_demo_data(&conn, true).unwrap();
        let now = now_ms();

        conn.execute(
            "INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at) VALUES (?1, ?2, 'main', 1, 20, ?3)",
            params!["other-proj", "insightflo/other-proj", now - HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                ci_status, mergeable_state, area_violation, approved_by, approved_at, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, 'direct', 'mac', 'abc', '[]', 'provisioned', 'passing', 'clean', 0, 'human', ?6, ?7)",
            params![
                "other-core",
                "other-proj",
                "core",
                "[\"src/**\"]",
                "area/core",
                now - HOUR_MS,
                now - HOUR_MS,
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (
                task_id, project_id, milestone_id, area_id, parent_task_id,
                title, priority, depends_on, sort_order, assignee_id,
                status, attempt, branch, pr_number, reworks,
                created_by, created_at, updated_at
            ) VALUES (?1, ?2, NULL, ?3, NULL, ?4, 'P1', '[]', 1, 'mac-coder', 'running', 1, 'task/O-01', 99, 0, 'human', ?5, ?6)",
            params![
                "O-01",
                "other-proj",
                "other-core",
                "Other project task",
                now - 30 * MIN_MS,
                now - 5 * MIN_MS,
            ],
        )
        .unwrap();

        let board_other = build_inflight_board(&conn, Some("other-proj"), Some(now)).unwrap();
        let other_ids: Vec<&str> = board_other["sections"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|s| s["items"].as_array().unwrap().iter())
            .map(|it| it["id"].as_str().unwrap())
            .collect();
        assert_eq!(other_ids, vec!["O-01"]);

        let board_peers = build_inflight_board(&conn, Some("peers-bridge"), Some(now)).unwrap();
        let peers_ids: Vec<&str> = board_peers["sections"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|s| s["items"].as_array().unwrap().iter())
            .map(|it| it["id"].as_str().unwrap())
            .collect();
        assert!(!peers_ids.contains(&"O-01"));
        assert!(peers_ids.contains(&"T-05"));
    }

    #[test]
    fn test_empty_project_defaults() {
        let conn = setup_db();
        let now = 1_700_000_000_000_i64;
        let board = build_inflight_timeline(&conn, Some("nonexistent"), Some(now)).unwrap();

        assert_eq!(board["summary"]["need_you_count"].as_i64(), Some(0));
        assert_eq!(board["summary"]["landed_count"].as_i64(), Some(0));
        assert!(board["summary"]["next_live"].is_null());
        assert_eq!(board["summary"]["now_ms"].as_i64(), Some(now));
        assert_eq!(
            board["summary"]["range"],
            json!({"min_ms": now - 60 * MIN_MS, "max_ms": now + 60 * MIN_MS})
        );
        assert_eq!(board["sections"].as_array().unwrap().len(), 7);
    }

    #[test]
    fn test_missing_ci_status_stays_null_and_blocked_reports_blocked_reason() {
        let conn = setup_db();
        let now = 1_700_000_000_000_i64;
        conn.execute(
            "INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at) VALUES (?1, ?2, 'main', 0, 20, ?3)",
            params!["truth-proj", "insightflo/truth-proj", now - HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at) VALUES ('mac', 'Mac', 'tok-mac', 'active', ?1, ?1)",
            params![now - HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, active, created_at) VALUES ('mac-coder', 'mac', 'ag-mac', 'Mac Coder', 'coder', 1, ?1)",
            params![now - HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                ci_status, mergeable_state, area_violation, created_at
            ) VALUES ('core-no-ci', 'truth-proj', 'core', '[\"crates/**\"]', 'area/core', 'direct', 'mac', 'abc', '[]', 'provisioned', NULL, NULL, 0, ?1)",
            params![now - HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (
                task_id, project_id, area_id, title, priority, depends_on, sort_order,
                assignee_id, status, attempt, pr_number, reworks, created_by, created_at, updated_at
            ) VALUES
                ('TR-RUN', 'truth-proj', 'core-no-ci', 'Running without CI', 'P1', '[]', 1, 'mac-coder', 'running', 1, 101, 0, 'human', ?1, ?2),
                ('TR-BLK', 'truth-proj', 'core-no-ci', 'Blocked without CI', 'P1', '[]', 2, 'mac-coder', 'blocked', 1, 102, 0, 'human', ?1, ?2),
                ('TR-BLK-UN', 'truth-proj', 'core-no-ci', 'Blocked unassigned without CI', 'P1', '[]', 3, NULL, 'blocked', 1, 103, 0, 'human', ?1, ?2)",
            params![now - 30 * MIN_MS, now - 5 * MIN_MS],
        )
        .unwrap();

        let board = build_inflight_board(&conn, Some("truth-proj"), Some(now)).unwrap();

        let tr_run = find_item(&board, "TR-RUN");
        assert!(tr_run["ci_status"].is_null());
        assert!(tr_run["mergeable_state"].is_null());
        assert_eq!(tr_run["section"].as_str(), Some("coding"));
        assert_eq!(tr_run["need_you"].as_bool(), Some(false));
        let run_pr_checks = tr_run["path_to_production"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step"] == "pr_checks")
            .unwrap();
        assert_eq!(run_pr_checks["state"].as_str(), Some("pending"));

        let tr_blk = find_item(&board, "TR-BLK");
        assert!(tr_blk["ci_status"].is_null());
        assert_eq!(tr_blk["section"].as_str(), Some("failing"));
        assert_eq!(tr_blk["status"].as_str(), Some("blocked"));
        assert_eq!(tr_blk["need_you"].as_bool(), Some(true));
        let blk_reason = tr_blk["need_you_reason"].as_str().unwrap();
        assert_eq!(blk_reason, "작업 차단됨 — 확인 필요");
        assert!(!blk_reason.contains("CI"));
        let blk_steps: HashMap<&str, &str> = tr_blk["path_to_production"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| (s["step"].as_str().unwrap(), s["state"].as_str().unwrap()))
            .collect();
        assert_eq!(blk_steps["pr_checks"], "pending");
        assert_eq!(blk_steps["verifier_pass"], "pending");
        assert_eq!(blk_steps["human_review"], "pending");

        let tr_blk_un = find_item(&board, "TR-BLK-UN");
        assert_eq!(
            tr_blk_un["need_you_reason"].as_str(),
            Some("작업 차단됨 — 담당자 미배정")
        );
        assert_eq!(
            board["summary"]["need_you_breakdown"]["failing"].as_i64(),
            Some(0)
        );
        assert_eq!(
            board["summary"]["need_you_breakdown"]["blocked"].as_i64(),
            Some(2)
        );
        assert_eq!(
            board["summary"]["time_breakdown_pct"]["failing"].as_i64(),
            Some(0)
        );
        assert!(
            board["summary"]["time_breakdown_pct"]["blocked"].as_i64().unwrap() > 0
        );
        for id in ["TR-BLK", "TR-BLK-UN"] {
            let item = find_item(&board, id);
            let rail = item["rail"].as_array().unwrap();
            assert!(
                rail.iter().all(|s| s["kind"] != "failed" && s["label"] != "Failed"),
                "{id} without CI/rework failure must not show Failed segment"
            );
            assert!(
                rail.iter().any(|s| s["kind"] == "blocked" && s["label"] == "Blocked" && s["status"] == "blocked"),
                "{id} without CI/rework failure must show Blocked segment"
            );
        }
    }

    #[test]
    fn test_blocked_without_ci_vs_real_failure_evidence() {
        let conn = setup_db();
        let now = 1_700_000_000_000_i64;
        conn.execute(
            "INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at) VALUES ('fail-ev', 'insightflo/fail-ev', 'main', 0, 20, ?1)",
            params![now - HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at) VALUES
                ('mac', 'Mac', 'tok-mac', 'active', ?1, ?1),
                ('win', 'Win', 'tok-win', 'active', ?1, ?1)",
            params![now - HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                ci_status, mergeable_state, area_violation, created_at
            ) VALUES
                ('area-no-ci', 'fail-ev', 'no-ci', '[\"a/**\"]', 'area/no-ci', 'direct', 'mac', 'abc', '[]', 'active', NULL, NULL, 0, ?1),
                ('area-ci-fail', 'fail-ev', 'ci-fail', '[\"b/**\"]', 'area/ci-fail', 'direct', 'mac', 'abc', '[]', 'active', 'failing', 'clean', 0, ?1)",
            params![now - HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (
                task_id, project_id, area_id, title, priority, depends_on, sort_order,
                status, attempt, pr_number, reworks, created_by, created_at, updated_at
            ) VALUES
                ('BLK-PLAIN', 'fail-ev', 'area-no-ci', 'Plain blocked no CI', 'P1', '[]', 1, 'blocked', 1, NULL, 0, 'human', ?1, ?2),
                ('BLK-PLAIN-PR', 'fail-ev', 'area-no-ci', 'Plain blocked PR no CI', 'P1', '[]', 2, 'blocked', 1, 400, 0, 'human', ?1, ?2),
                ('BLK-CI', 'fail-ev', 'area-ci-fail', 'Blocked with CI failing', 'P1', '[]', 3, 'blocked', 1, 401, 0, 'human', ?1, ?2),
                ('BLK-REWORK', 'fail-ev', 'area-no-ci', 'Blocked with rework', 'P1', '[]', 4, 'blocked', 2, 402, 1, 'human', ?1, ?2),
                ('BLK-EVFAIL', 'fail-ev', 'area-no-ci', 'Blocked with failing evidence', 'P1', '[]', 5, 'blocked', 1, 403, 0, 'human', ?1, ?2)",
            params![now - 30 * MIN_MS, now - 5 * MIN_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status,
                target_head, decision, producer_model, merge_danger_door,
                merge_danger_rad, reporter_host_id, reporter_peer_id,
                verdict_sha256, payload_path, valid, reject_reason,
                reported_at, received_at
            ) VALUES ('EV-FAIL', 'idem-ev-fail', 'BLK-EVFAIL', 'fk1', 'fail', 'aaa', 'fail', 'claude', 'two-way', 'low', 'win', 'win-ver', '0000', '/tmp/f.json', 1, NULL, ?1, ?1)",
            params![now - 5 * MIN_MS],
        )
        .unwrap();

        let board = build_inflight_board(&conn, Some("fail-ev"), Some(now)).unwrap();

        // PR-less blocked task is excluded from PR board rows and counted separately.
        let board_ids: Vec<&str> = board["sections"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|s| s["items"].as_array().unwrap().iter())
            .map(|it| it["id"].as_str().unwrap())
            .collect();
        assert!(!board_ids.contains(&"BLK-PLAIN"));
        assert_eq!(board["summary"]["non_pr_active_count"].as_i64(), Some(1));
        assert_eq!(board["summary"]["non_pr_breakdown"]["blocked"].as_i64(), Some(1));

        // Direct item build for plain blocked PR-less task: blocked, NOT failed, agent_exec blocked
        let areas = load_areas(&conn, Some("fail-ev")).unwrap();
        let no_ci_area = areas.get("area-no-ci").unwrap();
        let plain_task = TaskRow {
            task_id: "BLK-PLAIN".to_string(),
            project_id: "fail-ev".to_string(),
            area_id: "area-no-ci".to_string(),
            title: "Plain blocked no CI".to_string(),
            assignee_id: None,
            status: "blocked".to_string(),
            attempt: 1,
            branch: None,
            pr_number: None,
            merge_sha: None,
            last_heartbeat: None,
            reworks: 0,
            created_at: now - 30 * MIN_MS,
            updated_at: now - 5 * MIN_MS,
            description: String::new(),
            spec_url: None,
            spec_path: None,
            issue_url: None,
            issue_number: None,
            acceptance_criteria: Value::Array(Vec::new()),
        };
        let (_, plain) = build_inflight_item(
            &plain_task,
            no_ci_area,
            &HashMap::new(),
            None,
            &[],
            &HashMap::new(),
            now,
        );
        let plain_rail = plain["rail"].as_array().unwrap();
        assert_eq!(plain_rail[0]["kind"].as_str(), Some("blocked"));
        assert_eq!(plain_rail[0]["label"].as_str(), Some("Blocked"));
        assert_eq!(plain_rail[0]["status"].as_str(), Some("blocked"));
        let plain_agent_exec = plain["path_to_production"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step"] == "agent_exec")
            .unwrap();
        assert_eq!(plain_agent_exec["state"].as_str(), Some("blocked"));

        // Plain blocked PR with no CI and no rework/fail evidence -> blocked, NOT failed
        let plain_pr = find_item(&board, "BLK-PLAIN-PR");
        let plain_pr_rail = plain_pr["rail"].as_array().unwrap();
        assert_eq!(plain_pr_rail[0]["kind"].as_str(), Some("blocked"));
        assert_eq!(plain_pr_rail[0]["label"].as_str(), Some("Blocked"));
        assert_eq!(plain_pr_rail[0]["status"].as_str(), Some("blocked"));

        // Tasks with CI failing, reworks > 0, or valid fail evidence -> Failed
        for id in ["BLK-CI", "BLK-REWORK", "BLK-EVFAIL"] {
            let item = find_item(&board, id);
            let rail = item["rail"].as_array().unwrap();
            assert!(
                rail.iter().any(|s| s["kind"] == "failed" && s["label"] == "Failed" && s["status"] == "failed"),
                "{id} with failure evidence must produce Failed segment"
            );
        }

        assert_eq!(board["summary"]["need_you_breakdown"]["failing"].as_i64(), Some(3));
        assert_eq!(board["summary"]["need_you_breakdown"]["blocked"].as_i64(), Some(1));
        assert!(board["summary"]["time_breakdown_pct"]["failing"].as_i64().unwrap() > 0);
        assert!(board["summary"]["time_breakdown_pct"]["blocked"].as_i64().unwrap() > 0);
    }

    #[test]
    fn test_verifier_only_from_accepted_evidence_never_assignee() {
        let conn = setup_db();
        let now = 1_700_000_000_000_i64;
        conn.execute(
            "INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at) VALUES ('ev-proj', 'insightflo/ev-proj', 'main', 1, 20, ?1)",
            params![now - HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at) VALUES
                ('mac', 'Mac', 'tok-mac', 'active', ?1, ?1),
                ('win', 'Win', 'tok-win', 'active', ?1, ?1)",
            params![now - HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, active, created_at) VALUES
                ('mac-coder', 'mac', 'ag-mac', 'Mac Coder', 'coder', 1, ?1),
                ('win-verifier', 'win', 'ag-win', 'Win Verifier', 'verifier', 1, ?1)",
            params![now - HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                ci_status, mergeable_state, area_violation, created_at
            ) VALUES ('ev-core', 'ev-proj', 'core', '[\"crates/**\"]', 'area/core', 'direct', 'mac', 'abc', '[]', 'active', NULL, NULL, 0, ?1)",
            params![now - HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (
                task_id, project_id, area_id, title, priority, depends_on, sort_order,
                assignee_id, verifier_id, status, attempt, pr_number, reworks, created_by, created_at, updated_at
            ) VALUES ('EV-TASK', 'ev-proj', 'ev-core', 'Verify me', 'P1', '[]', 1, 'mac-coder', 'win-verifier', 'verifying', 1, 201, 0, 'human', ?1, ?2)",
            params![now - 30 * MIN_MS, now - 5 * MIN_MS],
        )
        .unwrap();

        // No evidence at all -> verifier fields MUST remain null (never assignee or planned verifier_id)
        let board_none = build_inflight_board(&conn, Some("ev-proj"), Some(now)).unwrap();
        let item_none = find_item(&board_none, "EV-TASK");
        assert!(item_none["verifier_id"].is_null());
        assert!(item_none["verifier_model"].is_null());
        assert!(item_none["verified_at"].is_null());

        // Rejected evidence (valid = 0) -> verifier fields MUST still remain null
        conn.execute(
            "INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status,
                target_head, decision, producer_model, merge_danger_door,
                merge_danger_rad, reporter_host_id, reporter_peer_id,
                verdict_sha256, payload_path, valid, reject_reason,
                reported_at, received_at
            ) VALUES ('EV-REJ', 'idem-rej', 'EV-TASK', 'fk1', 'pass', 'aaa', 'pass', 'bad-model', 'two-way', 'low', 'mac', 'mac-coder', '0000', '/tmp/rej.json', 0, 'same_device_verifier', ?1, ?1)",
            params![now - 10 * MIN_MS],
        )
        .unwrap();
        let board_rej = build_inflight_board(&conn, Some("ev-proj"), Some(now)).unwrap();
        let item_rej = find_item(&board_rej, "EV-TASK");
        assert!(item_rej["verifier_id"].is_null());
        assert!(item_rej["verifier_model"].is_null());
        assert!(item_rej["verified_at"].is_null());

        // Accepted evidence (valid = 1) -> verifier fields reflect the accepted evidence record
        let reported_at = now - 3 * MIN_MS;
        conn.execute(
            "INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status,
                target_head, decision, producer_model, merge_danger_door,
                merge_danger_rad, reporter_host_id, reporter_peer_id,
                verdict_sha256, payload_path, valid, reject_reason,
                reported_at, received_at
            ) VALUES ('EV-OK', 'idem-ok', 'EV-TASK', 'fk2', 'pass', 'bbb', 'pass', 'claude-sonnet', 'two-way', 'low', 'win', 'win-verifier', '1111', '/tmp/ok.json', 1, NULL, ?1, ?1)",
            params![reported_at],
        )
        .unwrap();
        let board_ok = build_inflight_board(&conn, Some("ev-proj"), Some(now)).unwrap();
        let item_ok = find_item(&board_ok, "EV-TASK");
        assert_eq!(item_ok["verifier_id"].as_str(), Some("win-verifier"));
        assert_eq!(item_ok["verifier_model"].as_str(), Some("claude-sonnet"));
        assert_eq!(item_ok["verified_at"].as_i64(), Some(reported_at));
    }

    #[test]
    fn test_no_invented_eta_or_forecast_segments_without_history() {
        let conn = setup_db();
        let now = 1_700_000_000_000_i64;
        conn.execute(
            "INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at) VALUES ('eta-proj', 'insightflo/eta-proj', 'main', 1, 20, ?1)",
            params![now - 2 * HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at) VALUES ('mac', 'Mac', 'tok-mac', 'active', ?1, ?1)",
            params![now - 2 * HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                ci_status, mergeable_state, area_violation, created_at
            ) VALUES ('eta-core', 'eta-proj', 'core', '[\"crates/**\"]', 'area/core', 'direct', 'mac', 'abc', '[]', 'active', 'passing', 'clean', 0, ?1)",
            params![now - 2 * HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (
                task_id, project_id, area_id, title, priority, depends_on, sort_order,
                status, attempt, pr_number, merge_sha, reworks, created_by, created_at, updated_at
            ) VALUES
                ('ETA-CODE', 'eta-proj', 'eta-core', 'Coding task', 'P1', '[]', 1, 'running', 1, 301, NULL, 0, 'human', ?1, ?2),
                ('ETA-VER', 'eta-proj', 'eta-core', 'Verifying task', 'P1', '[]', 2, 'verifying', 1, 302, NULL, 0, 'human', ?1, ?2),
                ('ETA-MQ', 'eta-proj', 'eta-core', 'Merge queue task', 'P1', '[]', 3, 'verified', 1, 303, NULL, 0, 'human', ?1, ?2),
                ('ETA-SHIP', 'eta-proj', 'eta-core', 'Shipping task', 'P1', '[]', 4, 'done', 1, 304, 'abc1234', 0, 'human', ?1, ?2),
                ('ETA-LAND', 'eta-proj', 'eta-core', 'Landed task', 'P1', '[]', 5, 'done', 1, 305, 'def5678', 0, 'human', ?3, ?4)",
            params![now - 30 * MIN_MS, now - 5 * MIN_MS, now - 3 * HOUR_MS, now - 2 * HOUR_MS],
        )
        .unwrap();

        let board = build_inflight_board(&conn, Some("eta-proj"), Some(now)).unwrap();
        assert!(board["summary"]["next_live"].is_null());

        for id in ["ETA-CODE", "ETA-VER", "ETA-MQ", "ETA-SHIP", "ETA-LAND"] {
            let item = find_item(&board, id);
            assert!(
                item["forecast_live_in_min"].is_null(),
                "{id} must not invent forecast_live_in_min"
            );
            let rail = item["rail"].as_array().unwrap();
            assert!(
                rail.iter()
                    .all(|seg| !seg["forecast"].as_bool().unwrap_or(false)),
                "{id} must not contain fabricated forecast segments"
            );
        }

        let landed = find_item(&board, "ETA-LAND");
        let deploy_seg = landed["rail"]
            .as_array()
            .unwrap()
            .iter()
            .find(|seg| seg["kind"] == "deploying")
            .unwrap();
        assert_eq!(deploy_seg["duration_ms"].as_i64(), Some(0));
    }

    #[test]
    fn test_tasks_without_pr_excluded_from_board_and_never_inherit_area_pr_metrics() {
        let conn = setup_db();
        let now = 1_700_000_000_000_i64;
        conn.execute(
            "INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at) VALUES ('pr-only', 'insightflo/pr-only', 'main', 1, 20, ?1)",
            params![now - 2 * HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at) VALUES ('mac', 'Mac', 'tok-mac', 'active', ?1, ?1)",
            params![now - 2 * HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, active, created_at) VALUES ('mac-coder', 'mac', 'ag-mac', 'Mac Coder', 'coder', 1, ?1)",
            params![now - 2 * HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state, open_pr_number,
                ci_status, mergeable_state, area_violation, last_synced_at,
                recent_commits_json, pr_title, pr_summary,
                pr_additions, pr_deletions, pr_changed_files,
                pr_files_json, ci_checks_json, created_at
            ) VALUES (
                'core-with-pr', 'pr-only', 'core', '[\"crates/**\"]', 'area/core', 'direct',
                'mac', 'abc', '[]', 'active', 77,
                'passing', 'clean', 1, ?1,
                '[{\"sha\":\"deadbeef\",\"message\":\"area commit\"}]',
                'feat(core): real PR #77',
                'Actual area PR summary',
                120, 14, 6,
                '[{\"filename\":\"crates/teamd-core/src/lib.rs\",\"additions\":120,\"deletions\":14}]',
                '[{\"name\":\"cargo test\",\"conclusion\":\"success\"}]',
                ?2
            )",
            params![now - 5 * MIN_MS, now - 2 * HOUR_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (
                task_id, project_id, area_id, title, priority, depends_on, sort_order,
                assignee_id, status, attempt, pr_number, reworks, created_by, created_at, updated_at
            ) VALUES
                ('NO-PR-RUN', 'pr-only', 'core-with-pr', 'Running without PR', 'P1', '[]', 1, 'mac-coder', 'running', 1, NULL, 0, 'human', ?1, ?2),
                ('NO-PR-VER', 'pr-only', 'core-with-pr', 'Verifying without PR', 'P1', '[]', 2, 'mac-coder', 'verifying', 1, NULL, 0, 'human', ?1, ?2),
                ('NO-PR-BLK', 'pr-only', 'core-with-pr', 'Blocked without PR', 'P1', '[]', 3, 'mac-coder', 'blocked', 1, NULL, 0, 'human', ?1, ?2),
                ('WITH-PR-77', 'pr-only', 'core-with-pr', 'Real PR 77 task', 'P1', '[]', 4, 'mac-coder', 'verifying', 1, 77, 0, 'human', ?1, ?2)",
            params![now - 30 * MIN_MS, now - 5 * MIN_MS],
        )
        .unwrap();

        let board = build_inflight_board(&conn, Some("pr-only"), Some(now)).unwrap();
        let all_ids: Vec<&str> = board["sections"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|s| s["items"].as_array().unwrap().iter())
            .map(|it| it["id"].as_str().unwrap())
            .collect();

        // Only the task with a real pr_number appears as a PR row.
        assert_eq!(all_ids, vec!["WITH-PR-77"]);

        // Non-PR active tasks are preserved in summary counts separately.
        assert_eq!(board["summary"]["non_pr_active_count"].as_i64(), Some(3));
        assert_eq!(
            board["summary"]["non_pr_breakdown"],
            json!({"running": 1, "verifying": 1, "blocked": 1})
        );

        // The task with a real PR keeps its real PR metrics and area checks.
        let with_pr = find_item(&board, "WITH-PR-77");
        assert_eq!(with_pr["pr_number"].as_i64(), Some(77));
        assert_eq!(with_pr["pr_title"].as_str(), Some("feat(core): real PR #77"));
        assert_eq!(with_pr["pr_summary"].as_str(), Some("Actual area PR summary"));
        assert_eq!(with_pr["pr_additions"].as_i64(), Some(120));
        assert_eq!(with_pr["pr_deletions"].as_i64(), Some(14));
        assert_eq!(with_pr["pr_changed_files"].as_i64(), Some(6));
        assert_eq!(with_pr["pr_files"].as_array().unwrap().len(), 1);
        assert_eq!(with_pr["ci_checks"].as_array().unwrap().len(), 1);
        assert_eq!(with_pr["recent_commits"].as_array().unwrap().len(), 1);
        assert_eq!(with_pr["ci_status"].as_str(), Some("passing"));
        assert_eq!(with_pr["mergeable_state"].as_str(), Some("clean"));
        assert_eq!(with_pr["area_violation"].as_i64(), Some(1));

        // Defense in depth: building an item for a task with no pr_number MUST NOT borrow area PR metrics.
        let areas = load_areas(&conn, Some("pr-only")).unwrap();
        let members = load_members(&conn).unwrap();
        let area = areas.get("core-with-pr").unwrap();
        let no_pr_task = TaskRow {
            task_id: "NO-PR-RUN".to_string(),
            project_id: "pr-only".to_string(),
            area_id: "core-with-pr".to_string(),
            title: "Running without PR".to_string(),
            assignee_id: Some("mac-coder".to_string()),
            status: "running".to_string(),
            attempt: 1,
            branch: Some("task/NO-PR-RUN".to_string()),
            pr_number: None,
            merge_sha: None,
            last_heartbeat: None,
            reworks: 0,
            created_at: now - 30 * MIN_MS,
            updated_at: now - 5 * MIN_MS,
            description: String::new(),
            spec_url: None,
            spec_path: None,
            issue_url: None,
            issue_number: None,
            acceptance_criteria: Value::Array(Vec::new()),
        };
        let (sec, no_pr_item) =
            build_inflight_item(&no_pr_task, area, &members, None, &[], &HashMap::new(), now);
        assert_eq!(sec, "coding");
        assert!(no_pr_item["pr_number"].is_null());
        assert!(no_pr_item["ci_status"].is_null());
        assert!(no_pr_item["mergeable_state"].is_null());
        assert_eq!(no_pr_item["area_violation"].as_i64(), Some(0));
        assert_eq!(no_pr_item["need_you"].as_bool(), Some(false));
        assert!(no_pr_item["need_you_reason"].is_null());
        assert!(no_pr_item["pr_title"].is_null());
        assert!(no_pr_item["pr_summary"].is_null());
        assert_eq!(no_pr_item["pr_additions"].as_i64(), Some(0));
        assert_eq!(no_pr_item["pr_deletions"].as_i64(), Some(0));
        assert_eq!(no_pr_item["pr_changed_files"].as_i64(), Some(0));
        assert_eq!(no_pr_item["pr_files"], json!([]));
        assert_eq!(no_pr_item["ci_checks"], json!([]));
        assert_eq!(no_pr_item["recent_commits"], json!([]));
        let pr_checks_step = no_pr_item["path_to_production"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step"] == "pr_checks")
            .unwrap();
        assert_eq!(pr_checks_step["state"].as_str(), Some("pending"));
        assert!(pr_checks_step["at_ms"].is_null());
    }
}
