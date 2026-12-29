//! Milestone CRUD, broadcasts, health derivation, and WBS (work breakdown structure) queries.

use super::*;

pub const HEALTH_AT_RISK_BLOCKED_DAYS: i64 = 7;
pub const HEALTH_AT_RISK_LOW_PROGRESS_DAYS: i64 = 3;
pub const HEALTH_AT_RISK_REMAINING_RATIO: f64 = 0.5;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneHealth {
    pub health: &'static str,
    pub health_reasons: Vec<String>,
    pub days_left: Option<i64>,
    pub days_overdue: Option<i64>,
}

/// Derive milestone health from human-set status, due timestamp, and countable task stats.
///
/// The human-set `status` column is never mutated; `health` is purely computed on read.
pub fn compute_milestone_health(
    status: &str,
    due_at: Option<i64>,
    total_count: usize,
    done_count: usize,
    blocked_count: usize,
    now: i64,
) -> MilestoneHealth {
    let remaining_count = total_count.saturating_sub(done_count);
    let remaining_ratio = if total_count > 0 {
        (remaining_count as f64) / (total_count as f64)
    } else {
        0.0
    };
    let remaining_pct = if total_count > 0 {
        (remaining_ratio * 100.0).round() as i64
    } else {
        0
    };
    let human_at_risk = status == "at_risk";
    let all_tasks_done = total_count > 0 && done_count == total_count;

    // 1. cancelled: explicitly cancelled by human (never counted as late or at_risk)
    if status == "cancelled" {
        return MilestoneHealth {
            health: "cancelled",
            health_reasons: vec!["취소됨".to_string()],
            days_left: None,
            days_overdue: None,
        };
    }

    // 2. done: explicitly marked done OR all countable tasks completed
    if status == "done" || all_tasks_done {
        let reason = if status == "done" {
            "완료 처리됨".to_string()
        } else {
            format!("모든 과제 완료 ({done_count}/{total_count})")
        };
        return MilestoneHealth {
            health: "done",
            health_reasons: vec![reason],
            days_left: None,
            days_overdue: None,
        };
    }

    // 3. no_date: missing due date (unless human explicitly flagged at_risk)
    let Some(due_ms) = due_at else {
        if human_at_risk {
            let mut reasons = vec!["담당자 위험 표시".to_string()];
            if blocked_count > 0 {
                reasons.push(format!("차단 과제 {blocked_count}건"));
            }
            return MilestoneHealth {
                health: "at_risk",
                health_reasons: reasons,
                days_left: None,
                days_overdue: None,
            };
        }
        return MilestoneHealth {
            health: "no_date",
            health_reasons: vec!["마감일 미설정".to_string()],
            days_left: None,
            days_overdue: None,
        };
    };

    let diff_ms = due_ms.saturating_sub(now);
    let is_past_due = due_ms < now;
    let (days_left, days_overdue) = if is_past_due {
        let overdue = now.saturating_sub(due_ms) / DAY_MS;
        (-overdue, overdue)
    } else if diff_ms == 0 {
        (0, 0)
    } else {
        // Ceil so `now + N * DAY_MS` evaluated a few milliseconds later stays `N`.
        let left = diff_ms.saturating_add(DAY_MS - 1) / DAY_MS;
        (left, 0)
    };

    // 4. late: due date passed AND (remaining countable tasks > 0 OR zero tasks)
    if is_past_due && (remaining_count > 0 || total_count == 0) {
        let mut reasons = if total_count == 0 {
            vec!["할일 없이 마감이 지남".to_string()]
        } else {
            vec![if days_overdue > 0 {
                format!("마감 {days_overdue}일 지남")
            } else {
                "마감 지남".to_string()
            }]
        };
        if blocked_count > 0 {
            reasons.push(format!("차단 과제 {blocked_count}건"));
        }
        if human_at_risk {
            reasons.push("담당자 위험 표시".to_string());
        }
        return MilestoneHealth {
            health: "late",
            health_reasons: reasons,
            days_left: Some(days_left),
            days_overdue: Some(days_overdue),
        };
    }

    // 5. at_risk: blocked near deadline, low progress near deadline, or human flag
    let mut risk_reasons = Vec::new();
    if days_left <= HEALTH_AT_RISK_BLOCKED_DAYS && blocked_count > 0 {
        risk_reasons.push(format!("차단 과제 {blocked_count}건"));
    }
    if days_left <= HEALTH_AT_RISK_LOW_PROGRESS_DAYS
        && total_count > 0
        && remaining_ratio > HEALTH_AT_RISK_REMAINING_RATIO
    {
        risk_reasons.push(format!("마감 {days_left}일 남음 · 잔여 {remaining_pct}%"));
    }
    if human_at_risk {
        risk_reasons.push("담당자 위험 표시".to_string());
    }
    if !risk_reasons.is_empty() {
        return MilestoneHealth {
            health: "at_risk",
            health_reasons: risk_reasons,
            days_left: Some(days_left),
            days_overdue: Some(days_overdue),
        };
    }

    // 5. on_track
    MilestoneHealth {
        health: "on_track",
        health_reasons: Vec::new(),
        days_left: Some(days_left),
        days_overdue: Some(days_overdue),
    }
}

pub fn list_milestones(
    conn: &Connection,
    project_id: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    let (where_sql, params) = match project_id.filter(|s| !s.is_empty()) {
        Some(pid) => ("WHERE project_id = ?", vec![SqlValue::Text(pid.to_string())]),
        None => ("", Vec::new()),
    };

    let ms_rows = query_maps(
        conn,
        &format!("SELECT * FROM milestones {where_sql} ORDER BY sort_order ASC, created_at ASC"),
        &params,
    )?;

    let task_where = if params.is_empty() {
        ""
    } else {
        "WHERE t.project_id = ?"
    };
    let task_rows = query_maps(
        conn,
        &format!(
            "SELECT t.*, a.name AS area_name
             FROM tasks t
             LEFT JOIN areas a ON a.area_id = t.area_id
             {task_where}"
        ),
        &params,
    )?;

    let mut dependents_map: HashMap<String, Vec<String>> = HashMap::new();
    for tr in &task_rows {
        let st = map_str(tr, "status").unwrap_or("");
        if CLOSED_TASK_STATUSES.contains(&st) {
            continue;
        }
        let tid = map_str(tr, "task_id").unwrap_or("").to_string();
        if let Value::Array(deps) = parse_json_str(tr.get("depends_on"), Value::Array(Vec::new())) {
            for dep in deps {
                if let Some(dep_id) = dep.as_str() {
                    dependents_map
                        .entry(dep_id.to_string())
                        .or_default()
                        .push(tid.clone());
                }
            }
        }
    }

    let mut tasks_by_ms: HashMap<String, Vec<&Map<String, Value>>> = HashMap::new();
    for tr in &task_rows {
        if let Some(mid) = map_str(tr, "milestone_id") {
            if !mid.is_empty() {
                tasks_by_ms.entry(mid.to_string()).or_default().push(tr);
            }
        }
    }

    let mut due_changes_by_ms: HashMap<String, Vec<Value>> = HashMap::new();
    if !ms_rows.is_empty() {
        let placeholders = vec!["?"; ms_rows.len()].join(", ");
        let ms_id_params: Vec<SqlValue> = ms_rows
            .iter()
            .map(|r| SqlValue::Text(map_str(r, "milestone_id").unwrap_or("").to_string()))
            .collect();
        let audit_rows = query_maps(
            conn,
            &format!(
                "SELECT milestone_id, field, old_value, new_value, actor, at
                 FROM milestone_audit
                 WHERE field = 'due_at' AND milestone_id IN ({placeholders})
                 ORDER BY id ASC"
            ),
            &ms_id_params,
        )?;
        for ar in audit_rows {
            let amid = map_str(&ar, "milestone_id").unwrap_or("").to_string();
            let old_val = ar.get("old_value").cloned().unwrap_or(Value::Null);
            let new_val = ar.get("new_value").cloned().unwrap_or(Value::Null);
            let actor = ar
                .get("actor")
                .cloned()
                .unwrap_or_else(|| Value::from("human"));
            let at = ar.get("at").cloned().unwrap_or(Value::Null);
            due_changes_by_ms.entry(amid).or_default().push(json!({
                "field": "due_at",
                "old_value": old_val,
                "new_value": new_val,
                "actor": actor,
                "at": at,
            }));
        }
    }

    let now = now_ms();
    let mut results = Vec::with_capacity(ms_rows.len());
    for mut ms in ms_rows {
        let mid = map_str(&ms, "milestone_id").unwrap_or("").to_string();
        let m_tasks = tasks_by_ms.get(&mid).map(|v| v.as_slice()).unwrap_or(&[]);

        let countable_tasks: Vec<&&Map<String, Value>> = m_tasks
            .iter()
            .filter(|t| is_countable_progress_task_map(t))
            .collect();
        let total_count = countable_tasks.len();
        let done_count = countable_tasks
            .iter()
            .filter(|t| is_done_progress_task_map(t))
            .count();
        let blocked_count = countable_tasks
            .iter()
            .filter(|t| map_str(t, "status") == Some("blocked"))
            .count();
        let running_count = countable_tasks
            .iter()
            .filter(|t| {
                map_str(t, "status")
                    .map(|s| ACTIVE_TASK_STATUSES.contains(&s))
                    .unwrap_or(false)
            })
            .count();
        let queued_count = countable_tasks
            .iter()
            .filter(|t| matches!(map_str(t, "status"), Some("queued") | Some("requeued")))
            .count();
        let verified_count = countable_tasks
            .iter()
            .filter(|t| map_str(t, "status") == Some("verified"))
            .count();
        let pct = round_pct(done_count, total_count);

        // Preserve insertion order for area_progress
        let mut area_order: Vec<String> = Vec::new();
        let mut area_stats: HashMap<String, (String, usize, usize, usize)> = HashMap::new();
        for t in &countable_tasks {
            let aid = map_str(t, "area_id").unwrap_or("").to_string();
            let aname = map_str(t, "area_name")
                .filter(|s| !s.is_empty())
                .unwrap_or(&aid)
                .to_string();
            if !area_stats.contains_key(&aname) {
                area_order.push(aname.clone());
                area_stats.insert(aname.clone(), (aid, 0, 0, 0));
            }
            let entry = area_stats.get_mut(&aname).unwrap();
            entry.2 += 1; // total
            let st = map_str(t, "status").unwrap_or("");
            if PROGRESS_DONE_STATUSES.contains(&st) {
                entry.1 += 1; // done
            }
            if st == "blocked" {
                entry.3 += 1; // blocked
            }
        }
        let area_progress: Vec<Value> = area_order
            .into_iter()
            .map(|aname| {
                let (aid, done, total, blocked) = &area_stats[&aname];
                json!({
                    "area_id": aid,
                    "area_name": aname,
                    "done": done,
                    "total": total,
                    "blocked": blocked,
                })
            })
            .collect();

        let mut bottlenecks: Vec<Value> = Vec::new();
        for t in m_tasks {
            let st = map_str(t, "status").unwrap_or("");
            let prio = map_str(t, "priority").unwrap_or("P1");
            if st == "blocked" || (prio == "P0" && !CLOSED_TASK_STATUSES.contains(&st)) {
                let tid = map_str(t, "task_id").unwrap_or("");
                let aid = map_str(t, "area_id").unwrap_or("");
                let aname = map_str(t, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
                let waiting_ids = dependents_map.get(tid).cloned().unwrap_or_default();
                bottlenecks.push(json!({
                    "task_id": tid,
                    "title": map_str(t, "title").unwrap_or(""),
                    "priority": prio,
                    "status": st,
                    "area_id": aid,
                    "area_name": aname,
                    "waiting_task_ids": waiting_ids,
                    "waiting_tasks": waiting_ids,
                }));
            }
        }

        if !ms.contains_key("start_at") {
            ms.insert("start_at".into(), Value::Null);
        }
        let sort_order = map_i64(&ms, "sort_order").unwrap_or(0);
        if !ms.contains_key("last_broadcast_at") {
            ms.insert("last_broadcast_at".into(), Value::Null);
        }
        let notified_count = map_i64(&ms, "notified_count").unwrap_or(0);

        let status_str = map_str(&ms, "status").unwrap_or("planned");
        let due_at = map_i64(&ms, "due_at");
        let health = compute_milestone_health(
            status_str,
            due_at,
            total_count,
            done_count,
            blocked_count,
            now,
        );

        ms.insert("sort_order".into(), Value::from(sort_order));
        ms.insert("notified_count".into(), Value::from(notified_count));
        ms.insert("done_count".into(), Value::from(done_count));
        ms.insert("total_count".into(), Value::from(total_count));
        ms.insert("blocked_count".into(), Value::from(blocked_count));
        ms.insert("running_count".into(), Value::from(running_count));
        ms.insert("queued_count".into(), Value::from(queued_count));
        ms.insert("verified_count".into(), Value::from(verified_count));
        ms.insert("pct".into(), Value::from(pct));
        ms.insert("health".into(), Value::from(health.health));
        ms.insert("health_reasons".into(), json!(health.health_reasons));
        ms.insert(
            "days_left".into(),
            health.days_left.map(Value::from).unwrap_or(Value::Null),
        );
        ms.insert(
            "days_overdue".into(),
            health.days_overdue.map(Value::from).unwrap_or(Value::Null),
        );
        ms.insert("area_progress".into(), Value::Array(area_progress));
        ms.insert("bottlenecks".into(), Value::Array(bottlenecks));
        let due_changes = due_changes_by_ms.remove(&mid).unwrap_or_default();
        let first_due_at = due_changes
            .first()
            .and_then(|c| c.get("old_value"))
            .cloned()
            .unwrap_or(Value::Null);
        ms.insert("due_changes".into(), Value::Array(due_changes));
        ms.insert("first_due_at".into(), first_due_at);

        results.push(Value::Object(ms));
    }

    Ok(results)
}

pub fn create_milestone(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let title = data_str_trimmed(obj, "title");
    if title.is_empty() {
        return Err(DbError::Validation(
            "Milestone title is required.".to_string(),
        ));
    }

    let project_id = match data_opt_str(obj, "project_id").filter(|s| !s.is_empty()) {
        Some(pid) => pid,
        None => default_project_id(conn)?
            .ok_or_else(|| DbError::Validation("project_id is required.".to_string()))?,
    };

    if query_one_map(
        conn,
        "SELECT 1 AS x FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.clone())],
    )?
    .is_none()
    {
        return Err(DbError::Validation(format!(
            "Unknown project_id: {project_id}"
        )));
    }

    let status = data_opt_str(obj, "status")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "planned".to_string());
    if !VALID_MILESTONE_STATUSES.contains(&status.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid milestone status: {status}"
        )));
    }

    let milestone_id = data_opt_str(obj, "milestone_id")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| new_id("M-"));
    let goal_criteria = data_str_trimmed(obj, "goal_criteria");
    let start_at = parse_optional_int(obj.get("start_at"), "start_at")?;
    let due_at = parse_optional_int(obj.get("due_at"), "due_at")?;
    validate_date_range(start_at, due_at)?;
    let sort_order = parse_sort_order(obj.get("sort_order"), 0)?;
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO milestones (
                milestone_id, project_id, title, goal_criteria, start_at, due_at,
                status, sort_order, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                milestone_id,
                project_id,
                title,
                goal_criteria,
                start_at,
                due_at,
                status,
                sort_order,
                ts,
                ts,
            ],
        )?;
        Ok(())
    })?;

    for m in list_milestones(conn, Some(&project_id))? {
        if m.get("milestone_id").and_then(|v| v.as_str()) == Some(milestone_id.as_str()) {
            return Ok(m);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve created milestone: {milestone_id}"
    )))
}

pub fn update_milestone(
    conn: &Connection,
    milestone_id: &str,
    data: &Value,
) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let existing = query_one_map(
        conn,
        "SELECT * FROM milestones WHERE milestone_id = ?",
        &[SqlValue::Text(milestone_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Milestone not found: {milestone_id}")))?;
    let existing_project_id = map_str(&existing, "project_id").unwrap_or("").to_string();

    let mut cols: Vec<&str> = Vec::new();
    let mut vals: Vec<SqlValue> = Vec::new();
    let mut audit_entries: Vec<(&str, Option<String>, Option<String>)> = Vec::new();
    let actor = obj
        .get("actor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("human")
        .to_string();
    let old_status = map_str(&existing, "status").unwrap_or("").to_string();
    let old_start = map_i64(&existing, "start_at");
    let old_due = map_i64(&existing, "due_at");

    if obj.contains_key("title") {
        let title = data_str_trimmed(obj, "title");
        if title.is_empty() {
            return Err(DbError::Validation(
                "Milestone title cannot be empty.".to_string(),
            ));
        }
        cols.push("title");
        vals.push(SqlValue::Text(title));
    }
    if obj.contains_key("goal_criteria") {
        cols.push("goal_criteria");
        vals.push(SqlValue::Text(data_str_trimmed(obj, "goal_criteria")));
    }
    if obj.contains_key("status") {
        let status = data_opt_str(obj, "status").unwrap_or_default();
        if !VALID_MILESTONE_STATUSES.contains(&status.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid milestone status: {status}"
            )));
        }
        if status != old_status {
            audit_entries.push(("status", Some(old_status.clone()), Some(status.clone())));
        }
        cols.push("status");
        vals.push(SqlValue::Text(status));
    }

    let mut eff_start = old_start;
    let mut eff_due = old_due;
    if obj.contains_key("start_at") {
        eff_start = parse_optional_int(obj.get("start_at"), "start_at")?;
        if eff_start != old_start {
            audit_entries.push((
                "start_at",
                old_start.map(|v| v.to_string()),
                eff_start.map(|v| v.to_string()),
            ));
        }
        cols.push("start_at");
        vals.push(opt_int_sql(eff_start));
    }
    if obj.contains_key("due_at") {
        eff_due = parse_optional_int(obj.get("due_at"), "due_at")?;
        if eff_due != old_due {
            audit_entries.push((
                "due_at",
                old_due.map(|v| v.to_string()),
                eff_due.map(|v| v.to_string()),
            ));
        }
        cols.push("due_at");
        vals.push(opt_int_sql(eff_due));
    }
    validate_date_range(eff_start, eff_due)?;

    if obj.contains_key("sort_order") {
        match obj.get("sort_order") {
            None | Some(Value::Null) => {
                return Err(DbError::Validation(
                    "sort_order must be an integer.".to_string(),
                ));
            }
            Some(Value::String(s)) if s.is_empty() => {
                return Err(DbError::Validation(
                    "sort_order must be an integer.".to_string(),
                ));
            }
            raw => {
                let v = parse_sort_order(raw, 0)?;
                cols.push("sort_order");
                vals.push(SqlValue::Integer(v));
            }
        }
    }

    if !cols.is_empty() {
        let ts = now_ms();
        let mut set_clauses: Vec<String> = cols.iter().map(|c| format!("{c} = ?")).collect();
        set_clauses.push("updated_at = ?".to_string());
        vals.push(SqlValue::Integer(ts));
        vals.push(SqlValue::Text(milestone_id.to_string()));
        let sql = format!(
            "UPDATE milestones SET {} WHERE milestone_id = ?",
            set_clauses.join(", ")
        );
        with_transaction(conn, |c| {
            c.execute(&sql, params_from_iter(vals.iter()))?;
            for (field, old_val, new_val) in &audit_entries {
                c.execute(
                    "INSERT INTO milestone_audit (milestone_id, field, old_value, new_value, actor, at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![milestone_id, field, old_val, new_val, actor, ts],
                )?;
            }
            Ok(())
        })?;
    }

    for m in list_milestones(conn, Some(&existing_project_id))? {
        if m.get("milestone_id").and_then(|v| v.as_str()) == Some(milestone_id) {
            return Ok(m);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve updated milestone: {milestone_id}"
    )))
}

pub fn record_milestone_broadcast(
    conn: &Connection,
    milestone_id: &str,
    notified_count: i64,
    now: Option<i64>,
) -> Result<Value, DbError> {
    let existing = query_one_map(
        conn,
        "SELECT project_id FROM milestones WHERE milestone_id = ?",
        &[SqlValue::Text(milestone_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Milestone not found: {milestone_id}")))?;
    let existing_project_id = map_str(&existing, "project_id").unwrap_or("").to_string();

    let ts = now.unwrap_or_else(now_ms);
    let count = notified_count.max(0);

    with_transaction(conn, |c| {
        c.execute(
            "UPDATE milestones
             SET last_broadcast_at = ?1,
                 notified_count = ?2,
                 updated_at = ?3
             WHERE milestone_id = ?4",
            rusqlite::params![ts, count, ts, milestone_id],
        )?;
        Ok(())
    })?;

    for m in list_milestones(conn, Some(&existing_project_id))? {
        if m.get("milestone_id").and_then(|v| v.as_str()) == Some(milestone_id) {
            return Ok(m);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve updated milestone: {milestone_id}"
    )))
}

fn build_task_tree(tasks: &[Value]) -> Vec<Value> {
    let mut ordered_ids: Vec<String> = Vec::with_capacity(tasks.len());
    let mut nodes: HashMap<String, Map<String, Value>> = HashMap::with_capacity(tasks.len());
    let mut children_by_parent: HashMap<String, Vec<String>> = HashMap::new();

    for t in tasks {
        if let Some(obj) = t.as_object() {
            let tid = map_str(obj, "task_id").unwrap_or("").to_string();
            let mut node = obj.clone();
            node.insert("children".into(), Value::Array(Vec::new()));
            ordered_ids.push(tid.clone());
            nodes.insert(tid, node);
        }
    }

    let mut root_ids: Vec<String> = Vec::new();
    for tid in &ordered_ids {
        let pid = nodes
            .get(tid)
            .and_then(|n| map_str(n, "parent_task_id"))
            .map(|s| s.to_string());
        if let Some(p) = pid {
            if !p.is_empty() && nodes.contains_key(&p) && p != *tid {
                children_by_parent.entry(p).or_default().push(tid.clone());
                continue;
            }
        }
        root_ids.push(tid.clone());
    }

    fn materialize(
        tid: &str,
        nodes: &HashMap<String, Map<String, Value>>,
        children_by_parent: &HashMap<String, Vec<String>>,
        visiting: &mut HashSet<String>,
    ) -> Value {
        let mut node = nodes.get(tid).cloned().unwrap_or_default();
        visiting.insert(tid.to_string());
        let mut kids = Vec::new();
        if let Some(child_ids) = children_by_parent.get(tid) {
            for cid in child_ids {
                if !visiting.contains(cid) {
                    kids.push(materialize(cid, nodes, children_by_parent, visiting));
                }
            }
        }
        visiting.remove(tid);
        node.insert("children".into(), Value::Array(kids));
        Value::Object(node)
    }

    let mut visiting = HashSet::new();
    root_ids
        .into_iter()
        .map(|rid| materialize(&rid, &nodes, &children_by_parent, &mut visiting))
        .collect()
}

pub fn get_wbs(conn: &Connection, project_id: Option<&str>) -> Result<Value, DbError> {
    let milestones = list_milestones(conn, project_id)?;
    let tasks = list_tasks(conn, project_id, None, None, None)?;

    let mut tasks_by_ms: HashMap<String, Vec<Value>> = HashMap::new();
    for m in &milestones {
        if let Some(mid) = m.get("milestone_id").and_then(|v| v.as_str()) {
            tasks_by_ms.insert(mid.to_string(), Vec::new());
        }
    }

    let mut unscheduled_flat: Vec<Value> = Vec::new();
    let mut edges: Vec<Value> = Vec::new();
    let mut timestamps: Vec<i64> = Vec::new();

    for m in &milestones {
        if let Some(v) = m.get("start_at").and_then(|v| v.as_i64()) {
            timestamps.push(v);
        }
        if let Some(v) = m.get("due_at").and_then(|v| v.as_i64()) {
            timestamps.push(v);
        }
    }

    for t in &tasks {
        if let Some(v) = t.get("start_at").and_then(|v| v.as_i64()) {
            timestamps.push(v);
        }
        if let Some(v) = t.get("due_at").and_then(|v| v.as_i64()) {
            timestamps.push(v);
        }
        let tid = t.get("task_id").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(deps) = t.get("depends_on").and_then(|v| v.as_array()) {
            for dep in deps {
                if let Some(dep_str) = dep.as_str() {
                    edges.push(json!({
                        "from_task_id": dep_str,
                        "to_task_id": tid,
                    }));
                }
            }
        }
        let mid = t.get("milestone_id").and_then(|v| v.as_str());
        if let Some(m_id) = mid {
            if let Some(bucket) = tasks_by_ms.get_mut(m_id) {
                bucket.push(t.clone());
                continue;
            }
        }
        unscheduled_flat.push(t.clone());
    }

    let mut wbs_milestones: Vec<Value> = Vec::with_capacity(milestones.len());
    for m in milestones {
        if let Some(mut obj) = m.as_object().cloned() {
            let mid = map_str(&obj, "milestone_id").unwrap_or("").to_string();
            let bucket = tasks_by_ms.get(&mid).map(|v| v.as_slice()).unwrap_or(&[]);
            obj.insert("tasks".into(), Value::Array(build_task_tree(bucket)));
            wbs_milestones.push(Value::Object(obj));
        }
    }

    let min_start_at = timestamps.iter().copied().min();
    let max_due_at = timestamps.iter().copied().max();
    let eff_pid = match project_id.filter(|s| !s.is_empty()) {
        Some(p) => Some(p.to_string()),
        None => default_project_id(conn)?,
    };

    Ok(json!({
        "project_id": eff_pid,
        "milestones": wbs_milestones,
        "unscheduled_tasks": build_task_tree(&unscheduled_flat),
        "edges": edges,
        "range": {
            "min_start_at": min_start_at,
            "max_due_at": max_due_at,
        },
    }))
}

// ---------------------------------------------------------------------------
// Areas
// ---------------------------------------------------------------------------
