//! Project CRUD, telemetry summary, remote TODOs, and archive flows.

use super::*;

pub fn get_telemetry_summary(
    conn: &Connection,
    project_id: Option<&str>,
) -> Result<Value, DbError> {
    let row: (i64, i64, i64, f64, i64, i64) =
        if let Some(pid) = project_id.filter(|s| !s.is_empty()) {
            conn.query_row(
                "SELECT
                    COALESCE(SUM(e.input_tokens), 0),
                    COALESCE(SUM(e.output_tokens), 0),
                    COALESCE(SUM(e.cache_read_tokens + e.cache_write_tokens), 0),
                    COALESCE(SUM(e.cost_usd), 0.0),
                    COUNT(*),
                    COALESCE(SUM(CASE
                        WHEN LOWER(TRIM(COALESCE(e.cost_status, 'unknown'))) NOT IN ('', 'unknown')
                        THEN 1 ELSE 0 END), 0)
                 FROM evidence e
                 INNER JOIN tasks t ON t.task_id = e.task_id
                 WHERE t.project_id = ?1",
                [pid],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?
        } else {
            conn.query_row(
                "SELECT
                    COALESCE(SUM(e.input_tokens), 0),
                    COALESCE(SUM(e.output_tokens), 0),
                    COALESCE(SUM(e.cache_read_tokens + e.cache_write_tokens), 0),
                    COALESCE(SUM(e.cost_usd), 0.0),
                    COUNT(*),
                    COALESCE(SUM(CASE
                        WHEN LOWER(TRIM(COALESCE(e.cost_status, 'unknown'))) NOT IN ('', 'unknown')
                        THEN 1 ELSE 0 END), 0)
                 FROM evidence e",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?
        };

    Ok(json!({
        "total_input_tokens": row.0,
        "total_output_tokens": row.1,
        "total_cache_tokens": row.2,
        "total_cost_usd": row.3,
        "evidence_count": row.4,
        "cost_known_count": row.5,
    }))
}

fn project_summary(
    conn: &Connection,
    project_id: &str,
    local_path: &str,
    remote_todos_json: &str,
) -> Result<Value, DbError> {
    let milestone_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM milestones WHERE project_id = ?",
        [project_id],
        |row| row.get(0),
    )?;

    let area_rows = query_maps(
        conn,
        "SELECT branch_state, area_violation, open_pr_number FROM areas WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?;
    let area_count = area_rows.len();
    let drift_count = area_rows
        .iter()
        .filter(|a| {
            map_str(a, "branch_state") == Some("drift_warn")
                || map_i64(a, "area_violation").unwrap_or(0) != 0
        })
        .count();

    let task_rows = query_maps(
        conn,
        "SELECT t.status, t.pr_number, t.lease_until, t.last_heartbeat, t.updated_at,
                t.proposed_by_person_id, t.approved_at,
                t.assignee_kind, t.assignee_person_id,
                ad.status AS assignee_device_status,
                ad.last_seen_at AS assignee_device_last_seen_at
         FROM tasks t
         LEFT JOIN members m ON m.peer_id = t.assignee_id
         LEFT JOIN devices ad ON ad.host_id = m.host_id
         WHERE t.project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?;
    let countable_tasks: Vec<&Map<String, Value>> = task_rows
        .iter()
        .filter(|t| is_countable_progress_task_map(t))
        .collect();
    let task_total = countable_tasks.len();
    let task_done = countable_tasks
        .iter()
        .filter(|t| is_done_progress_task_map(t))
        .count();
    let task_running = countable_tasks
        .iter()
        .filter(|t| {
            map_str(t, "status")
                .map(|s| ACTIVE_TASK_STATUSES.contains(&s))
                .unwrap_or(false)
        })
        .count();
    let task_blocked = countable_tasks
        .iter()
        .filter(|t| map_str(t, "status") == Some("blocked"))
        .count();

    let now = now_ms();
    let max_valid_ts = now.saturating_add(MAX_CLOCK_SKEW_MS);
    let mut task_live_running = 0usize;
    let mut task_live_verifying = 0usize;
    let mut task_stale_active = 0usize;
    let mut task_quiet_device = 0usize;
    let mut task_assigned_waiting = 0usize;
    let mut task_queued = 0usize;
    let mut live_lease_until: Option<i64> = None;
    let mut last_active_at: Option<i64> = None;
    for task in &countable_tasks {
        let status = map_str(task, "status").unwrap_or("");
        let is_human = is_human_assignee_map(task);
        let device_quiet = !is_human
            && map_str(task, "assignee_device_status").is_some_and(|dev_status| {
                compute_device_presence(
                    dev_status,
                    map_i64(task, "assignee_device_last_seen_at"),
                    now,
                )
                .is_quiet()
            });
        let is_quiet_stuck = STUCK_ELIGIBLE_TASK_STATUSES.contains(&status) && device_quiet;
        if is_quiet_stuck {
            task_quiet_device += 1;
        }
        if matches!(status, "dispatched" | "accepted") {
            task_assigned_waiting += 1;
        }
        if status == "queued" {
            task_queued += 1;
        }
        if status != "running" && status != "verifying" {
            continue;
        }

        let lease_until = map_i64(task, "lease_until");
        let lease_live = lease_until.map(|lease| lease > now).unwrap_or(false);
        let heartbeat_live = map_i64(task, "last_heartbeat")
            .map(|heartbeat| is_fresh_liveness_ts(heartbeat, now))
            .unwrap_or(false);
        let updated_live = map_i64(task, "updated_at")
            .map(|updated| is_fresh_liveness_ts(updated, now))
            .unwrap_or(false);
        if !is_quiet_stuck && (lease_live || heartbeat_live || updated_live) {
            if status == "running" {
                task_live_running += 1;
            } else {
                task_live_verifying += 1;
            }
        } else {
            task_stale_active += 1;
        }

        if let Some(lease) = lease_until.filter(|lease| *lease > now) {
            live_lease_until = Some(live_lease_until.map_or(lease, |current| current.max(lease)));
        }
        for active_at in [map_i64(task, "last_heartbeat"), map_i64(task, "updated_at")]
            .into_iter()
            .flatten()
            .filter(|active_at| *active_at > 0 && *active_at <= max_valid_ts)
        {
            last_active_at = Some(last_active_at.map_or(active_at, |current| current.max(active_at)));
        }
    }
    let task_live_working = task_live_running + task_live_verifying;

    let mut open_prs: HashSet<i64> = HashSet::new();
    for a in &area_rows {
        if let Some(pr) = map_i64(a, "open_pr_number") {
            if map_str(a, "branch_state") != Some("merged") {
                open_prs.insert(pr);
            }
        }
    }
    for t in &task_rows {
        if let Some(pr) = map_i64(t, "pr_number") {
            let st = map_str(t, "status").unwrap_or("");
            if !CLOSED_TASK_STATUSES.contains(&st) {
                open_prs.insert(pr);
            }
        }
    }

    let inbox_count = list_inbox(conn, Some(project_id))?.len();
    let pct = round_pct(task_done, task_total);
    let telemetry = get_telemetry_summary(conn, Some(project_id))?;

    let mut summary = Map::new();
    summary.insert("milestone_count".into(), json!(milestone_count));
    summary.insert("area_count".into(), json!(area_count));
    summary.insert("task_total".into(), json!(task_total));
    summary.insert("task_done".into(), json!(task_done));
    summary.insert("task_running".into(), json!(task_running));
    summary.insert("task_blocked".into(), json!(task_blocked));
    summary.insert("task_live_running".into(), json!(task_live_running));
    summary.insert("task_live_verifying".into(), json!(task_live_verifying));
    summary.insert("task_live_working".into(), json!(task_live_working));
    summary.insert("task_stale_active".into(), json!(task_stale_active));
    summary.insert("task_quiet_device".into(), json!(task_quiet_device));
    summary.insert("task_assigned_waiting".into(), json!(task_assigned_waiting));
    summary.insert("task_queued".into(), json!(task_queued));
    summary.insert("live_lease_until".into(), json!(live_lease_until));
    summary.insert("last_active_at".into(), json!(last_active_at));
    summary.insert("open_pr_count".into(), json!(open_prs.len()));
    summary.insert("inbox_count".into(), json!(inbox_count));
    summary.insert("drift_count".into(), json!(drift_count));
    summary.insert("pct".into(), json!(pct));
    summary.insert("telemetry".into(), telemetry);

    let trimmed_path = local_path.trim();
    let mut repo_todos_value: Option<Value> = None;
    if !trimmed_path.is_empty() {
        if let Some(local_todos) = crate::todo_scan::scan_repo_todos(Path::new(trimmed_path)) {
            if let Ok(mut val) = serde_json::to_value(local_todos) {
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("source".into(), Value::from("local"));
                }
                repo_todos_value = Some(val);
            }
        }
    }

    if repo_todos_value.is_none() && !remote_todos_json.trim().is_empty() {
        if let Ok(mut val) = serde_json::from_str::<Value>(remote_todos_json) {
            if let Some(obj) = val.as_object_mut() {
                obj.insert("source".into(), Value::from("github"));
                repo_todos_value = Some(val);
            }
        }
    }

    if let Some(val) = repo_todos_value {
        summary.insert("repo_todos".into(), val);
    }

    Ok(Value::Object(summary))
}

fn enrich_project_row(conn: &Connection, mut row: Map<String, Value>) -> Result<Value, DbError> {
    let pid = map_str(&row, "project_id").unwrap_or("").to_string();
    let name_trimmed = map_str(&row, "name").unwrap_or("").trim().to_string();
    let name = if name_trimmed.is_empty() {
        pid.clone()
    } else {
        name_trimmed
    };
    let description = map_str(&row, "description").unwrap_or("").to_string();
    let status = match map_str(&row, "status") {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => "active".to_string(),
    };
    let deploy_env = map_str(&row, "deploy_env").unwrap_or("").to_string();
    let deploy_url = map_str(&row, "deploy_url").unwrap_or("").to_string();
    let ci_ready = map_i64(&row, "ci_ready").unwrap_or(0);
    let ruleset_ready = map_i64(&row, "ruleset_ready").unwrap_or(0);
    let drift_warn_n = match map_i64(&row, "drift_warn_n") {
        Some(n) if n > 0 => n,
        _ => 20,
    };
    let merge_strategy = match map_str(&row, "merge_strategy") {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => "squash".to_string(),
    };
    let local_path = map_str(&row, "local_path").unwrap_or("").to_string();
    let remote_todos_json = map_str(&row, "remote_todos_json").unwrap_or("").to_string();

    row.insert("name".into(), Value::from(name));
    row.insert("description".into(), Value::from(description));
    row.insert("status".into(), Value::from(status));
    row.insert("deploy_env".into(), Value::from(deploy_env));
    row.insert("deploy_url".into(), Value::from(deploy_url));
    row.insert("ci_ready".into(), Value::from(ci_ready));
    row.insert("ruleset_ready".into(), Value::from(ruleset_ready));
    row.insert("drift_warn_n".into(), Value::from(drift_warn_n));
    row.insert("merge_strategy".into(), Value::from(merge_strategy));
    row.insert("local_path".into(), Value::from(local_path.clone()));
    row.insert(
        "summary".into(),
        project_summary(conn, &pid, &local_path, &remote_todos_json)?,
    );
    Ok(Value::Object(row))
}

pub fn list_projects(conn: &Connection, include_archived: bool) -> Result<Vec<Value>, DbError> {
    let sql = if include_archived {
        "SELECT * FROM projects ORDER BY created_at ASC"
    } else {
        "SELECT * FROM projects WHERE status != 'archived' ORDER BY created_at ASC"
    };
    let rows = query_maps(conn, sql, &[])?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(enrich_project_row(conn, r)?);
    }
    Ok(out)
}

pub fn get_project(conn: &Connection, project_id: &str) -> Result<Option<Value>, DbError> {
    let row = query_one_map(
        conn,
        "SELECT * FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?;
    match row {
        Some(r) => Ok(Some(enrich_project_row(conn, r)?)),
        None => Ok(None),
    }
}

/// Persist the latest remotely synchronized repository TODO summary for a project.
pub fn save_project_remote_todos(
    conn: &Connection,
    project_id: &str,
    summary_json: &str,
    synced_at_ms: i64,
) -> Result<(), DbError> {
    let project_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM projects WHERE project_id = ?1",
        [project_id],
        |row| row.get(0),
    )?;
    if project_count == 0 {
        return Err(DbError::NotFound(format!(
            "Project not found: {project_id}"
        )));
    }

    conn.execute(
        "UPDATE projects
         SET remote_todos_json = ?1,
             remote_todos_synced_at = ?2
         WHERE project_id = ?3",
        rusqlite::params![summary_json, synced_at_ms, project_id],
    )?;
    Ok(())
}

/// Return the parsed remote TODO summary and sync timestamp when stored JSON is non-empty and valid.
pub fn get_project_remote_todos(
    conn: &Connection,
    project_id: &str,
) -> Result<Option<(Value, i64)>, DbError> {
    let row = conn.query_row(
        "SELECT remote_todos_json, remote_todos_synced_at FROM projects WHERE project_id = ?1",
        [project_id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
    );

    let (raw_json, synced_at_ms) = match row {
        Ok(values) => values,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    if raw_json.trim().is_empty() {
        return Ok(None);
    }

    match serde_json::from_str::<Value>(&raw_json) {
        Ok(value) => Ok(Some((value, synced_at_ms))),
        Err(_) => Ok(None),
    }
}

pub fn create_project(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let repo = validate_repo(obj.get("repo"))?;

    let raw_pid = data_str_trimmed(obj, "project_id");
    let project_id = if !raw_pid.is_empty() {
        if !is_valid_id_segment(&raw_pid) {
            return Err(DbError::Validation(format!("Invalid project_id: {raw_pid}")));
        }
        raw_pid
    } else {
        slugify_project_id(&repo)?
    };

    if query_one_map(
        conn,
        "SELECT 1 AS x FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.clone())],
    )?
    .is_some()
    {
        return Err(DbError::Conflict(format!(
            "Project already exists: {project_id}"
        )));
    }
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM projects WHERE repo = ?",
        &[SqlValue::Text(repo.clone())],
    )?
    .is_some()
    {
        return Err(DbError::Conflict(format!(
            "Repository already registered: {repo}"
        )));
    }

    let name_raw = data_str_trimmed(obj, "name");
    let name = if name_raw.is_empty() {
        project_id.clone()
    } else {
        name_raw
    };
    let description = data_str_trimmed(obj, "description");
    let default_branch = match obj.get("default_branch") {
        None | Some(Value::Null) => "main".to_string(),
        _ => {
            let s = data_str_trimmed(obj, "default_branch");
            if s.is_empty() {
                "main".to_string()
            } else {
                s
            }
        }
    };
    if default_branch.is_empty() {
        return Err(DbError::Validation(
            "default_branch cannot be empty.".to_string(),
        ));
    }

    let status_raw = data_str_trimmed(obj, "status");
    let status = if status_raw.is_empty() {
        "active".to_string()
    } else {
        status_raw
    };
    if !VALID_PROJECT_STATUSES.contains(&status.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid project status: {status}"
        )));
    }

    let deploy_env = data_str_trimmed(obj, "deploy_env");
    let deploy_url = data_str_trimmed(obj, "deploy_url");
    let ci_ready = parse_bool_flag(obj.get("ci_ready"), "ci_ready", 0)?;
    let ruleset_ready = parse_bool_flag(obj.get("ruleset_ready"), "ruleset_ready", 0)?;
    let drift_warn_n = parse_drift_warn_n(obj.get("drift_warn_n"), 20)?;

    let merge_strategy_raw = data_str_trimmed(obj, "merge_strategy");
    let merge_strategy = if merge_strategy_raw.is_empty() {
        "squash".to_string()
    } else {
        merge_strategy_raw
    };
    if !VALID_MERGE_STRATEGIES.contains(&merge_strategy.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid merge_strategy: {merge_strategy}"
        )));
    }

    let local_path = data_str_trimmed(obj, "local_path");

    let ts = now_ms();
    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO projects (
                project_id, name, description, repo, default_branch, status,
                deploy_env, deploy_url, ci_ready, ruleset_ready, drift_warn_n,
                merge_strategy, local_path, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            rusqlite::params![
                project_id,
                name,
                description,
                repo,
                default_branch,
                status,
                deploy_env,
                deploy_url,
                ci_ready,
                ruleset_ready,
                drift_warn_n,
                merge_strategy,
                local_path,
                ts,
                ts,
            ],
        )?;
        insert_default_all_area_if_missing(c, &project_id, &default_branch, ts)?;
        Ok(())
    })?;

    get_project(conn, &project_id)?
        .ok_or_else(|| DbError::NotFound(format!("Project not found: {project_id}")))
}

pub fn update_project(
    conn: &Connection,
    project_id: &str,
    data: &Value,
) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    if query_one_map(
        conn,
        "SELECT * FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!("Project not found: {project_id}")));
    }

    let mut cols: Vec<&str> = Vec::new();
    let mut vals: Vec<SqlValue> = Vec::new();

    if obj.contains_key("name") {
        let s = data_str_trimmed(obj, "name");
        let name = if s.is_empty() {
            project_id.to_string()
        } else {
            s
        };
        cols.push("name");
        vals.push(SqlValue::Text(name));
    }
    if obj.contains_key("description") {
        cols.push("description");
        vals.push(SqlValue::Text(data_str_trimmed(obj, "description")));
    }
    if obj.contains_key("repo") {
        let repo = validate_repo(obj.get("repo"))?;
        if query_one_map(
            conn,
            "SELECT project_id FROM projects WHERE repo = ? AND project_id != ?",
            &[
                SqlValue::Text(repo.clone()),
                SqlValue::Text(project_id.to_string()),
            ],
        )?
        .is_some()
        {
            return Err(DbError::Conflict(format!(
                "Repository already registered: {repo}"
            )));
        }
        cols.push("repo");
        vals.push(SqlValue::Text(repo));
    }
    if obj.contains_key("default_branch") {
        let db = data_str_trimmed(obj, "default_branch");
        if db.is_empty() {
            return Err(DbError::Validation(
                "default_branch cannot be empty.".to_string(),
            ));
        }
        cols.push("default_branch");
        vals.push(SqlValue::Text(db));
    }
    if obj.contains_key("status") {
        let status = data_str_trimmed(obj, "status");
        if !VALID_PROJECT_STATUSES.contains(&status.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid project status: {status}"
            )));
        }
        cols.push("status");
        vals.push(SqlValue::Text(status));
    }
    if obj.contains_key("deploy_env") {
        cols.push("deploy_env");
        vals.push(SqlValue::Text(data_str_trimmed(obj, "deploy_env")));
    }
    if obj.contains_key("deploy_url") {
        cols.push("deploy_url");
        vals.push(SqlValue::Text(data_str_trimmed(obj, "deploy_url")));
    }
    if obj.contains_key("ci_ready") {
        let v = parse_bool_flag(obj.get("ci_ready"), "ci_ready", 0)?;
        cols.push("ci_ready");
        vals.push(SqlValue::Integer(v));
    }
    if obj.contains_key("ruleset_ready") {
        let v = parse_bool_flag(obj.get("ruleset_ready"), "ruleset_ready", 0)?;
        cols.push("ruleset_ready");
        vals.push(SqlValue::Integer(v));
    }
    if obj.contains_key("drift_warn_n") {
        match obj.get("drift_warn_n") {
            None | Some(Value::Null) => {
                return Err(DbError::Validation("drift_warn_n must be >= 1.".to_string()));
            }
            Some(Value::String(s)) if s.is_empty() => {
                return Err(DbError::Validation("drift_warn_n must be >= 1.".to_string()));
            }
            raw => {
                let v = parse_drift_warn_n(raw, 20)?;
                cols.push("drift_warn_n");
                vals.push(SqlValue::Integer(v));
            }
        }
    }
    if obj.contains_key("merge_strategy") {
        let ms = data_str_trimmed(obj, "merge_strategy");
        if !VALID_MERGE_STRATEGIES.contains(&ms.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid merge_strategy: {ms}"
            )));
        }
        cols.push("merge_strategy");
        vals.push(SqlValue::Text(ms));
    }
    if obj.contains_key("local_path") {
        cols.push("local_path");
        vals.push(SqlValue::Text(data_str_trimmed(obj, "local_path")));
    }

    let ts = now_ms();
    cols.push("updated_at");
    vals.push(SqlValue::Integer(ts));
    vals.push(SqlValue::Text(project_id.to_string()));

    let set_clause = cols
        .iter()
        .map(|c| format!("{c} = ?"))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("UPDATE projects SET {set_clause} WHERE project_id = ?");

    with_transaction(conn, |c| {
        c.execute(&sql, params_from_iter(vals.iter()))?;
        Ok(())
    })?;

    get_project(conn, project_id)?
        .ok_or_else(|| DbError::NotFound(format!("Project not found: {project_id}")))
}

pub fn archive_project(
    conn: &Connection,
    project_id: &str,
    hard: bool,
) -> Result<Value, DbError> {
    if query_one_map(
        conn,
        "SELECT * FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!("Project not found: {project_id}")));
    }

    if !hard {
        let ts = now_ms();
        with_transaction(conn, |c| {
            c.execute(
                "UPDATE projects SET status = 'archived', updated_at = ?1 WHERE project_id = ?2",
                rusqlite::params![ts, project_id],
            )?;
            Ok(())
        })?;
        let proj = get_project(conn, project_id)?;
        return Ok(json!({
            "ok": true,
            "project_id": project_id,
            "archived": true,
            "deleted": false,
            "project": proj,
        }));
    }

    let task_cnt: i64 = conn.query_row(
        "SELECT COUNT(*) FROM tasks WHERE project_id = ?",
        [project_id],
        |row| row.get(0),
    )?;
    if task_cnt > 0 {
        return Err(DbError::Validation(format!(
            "Cannot hard-delete project '{project_id}' while {task_cnt} task(s) exist."
        )));
    }

    with_transaction(conn, |c| {
        c.execute(
            "DELETE FROM thread_comments WHERE thread_id IN (SELECT thread_id FROM threads WHERE project_id = ?1)",
            [project_id],
        )?;
        c.execute("DELETE FROM threads WHERE project_id = ?1", [project_id])?;
        c.execute("DELETE FROM areas WHERE project_id = ?1", [project_id])?;
        c.execute(
            "DELETE FROM milestone_audit WHERE milestone_id IN (SELECT milestone_id FROM milestones WHERE project_id = ?1)",
            [project_id],
        )?;
        c.execute("DELETE FROM milestones WHERE project_id = ?1", [project_id])?;
        // A later project with the same id must not inherit prior shares.
        c.execute("DELETE FROM person_projects WHERE project_id = ?1", [project_id])?;
        c.execute("DELETE FROM projects WHERE project_id = ?1", [project_id])?;
        Ok(())
    })?;

    Ok(json!({
        "ok": true,
        "project_id": project_id,
        "archived": false,
        "deleted": true,
    }))
}

// ---------------------------------------------------------------------------
// Tasks
// ---------------------------------------------------------------------------
