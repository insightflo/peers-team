//! Threads, comments, interactions, agent-peer resolution, task comments, and inbox.

use super::*;
use teamd_invariants::TTL_VERIFYING_MS;

fn validate_waiting_on(raw: &str) -> Result<(), DbError> {
    if VALID_THREAD_WAITING_ON.contains(&raw) {
        Ok(())
    } else {
        Err(bad_request(format!(
            "Invalid waiting_on: {raw} (allowed: human|external|agent|none)"
        )))
    }
}

fn validate_thread_options(options: &[Value]) -> Result<(), DbError> {
    for (idx, item) in options.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(bad_request(format!(
                "options[{idx}] must be an object with id and label."
            )));
        };
        for key in ["id", "label"] {
            let valid = obj
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            if !valid {
                return Err(bad_request(format!(
                    "options[{idx}].{key} must be a non-empty string."
                )));
            }
        }
        if let Some(detail) = obj.get("detail") {
            if !detail.is_null() && detail.as_str().is_none() {
                return Err(bad_request(format!(
                    "options[{idx}].detail must be a string when present."
                )));
            }
        }
        if let Some(recommended) = obj.get("recommended") {
            if !recommended.is_null() && recommended.as_bool().is_none() {
                return Err(bad_request(format!(
                    "options[{idx}].recommended must be a boolean when present."
                )));
            }
        }
    }
    Ok(())
}

/// Normalize the `options` array or `options_json` string accepted by thread APIs.
/// Returns `None` for a missing/null value and a canonical JSON array string otherwise.
fn parse_thread_options_input(
    obj: &Map<String, Value>,
) -> Result<Option<String>, DbError> {
    let (value, source) = if obj.contains_key("options") {
        (obj.get("options"), "options")
    } else if obj.contains_key("options_json") {
        (obj.get("options_json"), "options_json")
    } else {
        return Ok(None);
    };
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            validate_thread_options(items)?;
            Ok(Some(
                serde_json::to_string(items).unwrap_or_else(|_| "[]".to_string()),
            ))
        }
        Some(Value::String(raw)) if source == "options_json" => {
            if raw.trim().is_empty() {
                return Ok(Some("[]".to_string()));
            }
            let parsed: Value = serde_json::from_str(raw).map_err(|e| {
                bad_request(format!("options_json must be a valid JSON array: {e}"))
            })?;
            let Some(items) = parsed.as_array() else {
                return Err(bad_request("options_json must be a valid JSON array."));
            };
            validate_thread_options(items)?;
            Ok(Some(
                serde_json::to_string(items).unwrap_or_else(|_| "[]".to_string()),
            ))
        }
        Some(_) => Err(bad_request(
            "options must be an array of {id,label,detail?,recommended?} objects.",
        )),
    }
}

fn parse_thread_options_output(raw: Option<&Value>) -> Value {
    match raw {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            serde_json::from_str(s).unwrap_or_else(|_| Value::Array(Vec::new()))
        }
        Some(Value::Array(_)) => raw.cloned().unwrap_or(Value::Array(Vec::new())),
        _ => Value::Array(Vec::new()),
    }
}

pub(super) fn push_sql_update(
    cols: &mut Vec<&'static str>,
    vals: &mut Vec<SqlValue>,
    col: &'static str,
    val: SqlValue,
) {
    if let Some(idx) = cols.iter().position(|existing| *existing == col) {
        vals[idx] = val;
    } else {
        cols.push(col);
        vals.push(val);
    }
}

fn effective_waiting_on(row: &Map<String, Value>) -> String {
    if let Some(waiting) = map_str(row, "waiting_on").filter(|s| !s.is_empty()) {
        return waiting.to_string();
    }
    if map_str(row, "status") == Some("needs_human") {
        "human".to_string()
    } else {
        "none".to_string()
    }
}

fn attach_thread_impact(
    mut row: Map<String, Value>,
    id_to_name: &HashMap<String, String>,
) -> Map<String, Value> {
    let related = parse_json_str(row.get("related_areas"), Value::Array(Vec::new()));
    let related_area_names: Vec<String> = match &related {
        Value::Array(arr) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .map(|aid| id_to_name.get(aid).cloned().unwrap_or_else(|| aid.to_string()))
            .collect(),
        _ => Vec::new(),
    };
    row.insert("related_areas".into(), related);
    row.insert(
        "related_area_names".into(),
        Value::from(related_area_names.clone()),
    );
    let options = parse_thread_options_output(row.get("options_json"));
    row.insert("options".into(), options);
    let waiting = effective_waiting_on(&row);
    row.insert("waiting_on".into(), Value::from(waiting));

    let impact_areas: Vec<String> = if !related_area_names.is_empty() {
        related_area_names
    } else if let Some(aname) = map_str(&row, "area_name").filter(|s| !s.is_empty()) {
        vec![aname.to_string()]
    } else {
        Vec::new()
    };

    let task_milestone_id = row.remove("_task_milestone_id").unwrap_or(Value::Null);
    let effective_milestone_id = match row.get("milestone_id") {
        Some(v) if !v.is_null() && v.as_str().map(|s| !s.is_empty()).unwrap_or(true) => v.clone(),
        _ => task_milestone_id,
    };

    let impact = json!({
        "milestone_id": effective_milestone_id,
        "milestone_title": row.get("milestone_title").cloned().unwrap_or(Value::Null),
        "areas": impact_areas,
        "task_id": row.get("task_id").cloned().unwrap_or(Value::Null),
        "task_title": row.get("task_title").cloned().unwrap_or(Value::Null),
        "task_status": row.get("task_status").cloned().unwrap_or(Value::Null),
        "pr_number": row.get("task_pr_number").cloned().unwrap_or(Value::Null),
    });
    row.insert("impact".into(), impact);
    row
}

fn load_area_name_map(conn: &Connection) -> Result<HashMap<String, String>, DbError> {
    let rows = query_maps(conn, "SELECT area_id, name FROM areas", &[])?;
    let mut map = HashMap::with_capacity(rows.len());
    for r in rows {
        if let (Some(aid), Some(name)) = (map_str(&r, "area_id"), map_str(&r, "name")) {
            map.insert(aid.to_string(), name.to_string());
        }
    }
    Ok(map)
}

pub fn list_threads(
    conn: &Connection,
    project_id: Option<&str>,
    area_id: Option<&str>,
    kind: Option<&str>,
    status: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<SqlValue> = Vec::new();
    if let Some(pid) = project_id.filter(|s| !s.is_empty()) {
        clauses.push("th.project_id = ?".to_string());
        params.push(SqlValue::Text(pid.to_string()));
    }
    if let Some(k) = kind.filter(|s| !s.is_empty()) {
        clauses.push("th.kind = ?".to_string());
        params.push(SqlValue::Text(k.to_string()));
    }
    if let Some(st) = status.filter(|s| !s.is_empty()) {
        clauses.push("th.status = ?".to_string());
        params.push(SqlValue::Text(st.to_string()));
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let rows = query_maps(
        conn,
        &format!(
            "SELECT
                th.*,
                a.name AS area_name,
                ms.title AS milestone_title,
                t.title AS task_title,
                t.status AS task_status,
                t.pr_number AS task_pr_number,
                t.milestone_id AS _task_milestone_id,
                (SELECT COUNT(*) FROM thread_comments tc WHERE tc.thread_id = th.thread_id) AS comment_count
            FROM threads th
            LEFT JOIN areas a ON a.area_id = th.area_id
            LEFT JOIN tasks t ON t.task_id = th.task_id
            LEFT JOIN milestones ms ON ms.milestone_id = COALESCE(th.milestone_id, t.milestone_id)
            {where_sql}
            ORDER BY th.updated_at DESC, th.created_at DESC"
        ),
        &params,
    )?;

    let id_to_name = load_area_name_map(conn)?;
    let mut result = Vec::with_capacity(rows.len());
    for r in rows {
        let d = attach_thread_impact(r, &id_to_name);
        if let Some(aid_filter) = area_id.filter(|s| !s.is_empty()) {
            if matches!(aid_filter, "common" | "null" | "none") {
                if d.get("area_id").map(|v| !v.is_null()).unwrap_or(false) {
                    continue;
                }
            } else {
                let matches_area = map_str(&d, "area_id") == Some(aid_filter)
                    || map_str(&d, "area_name") == Some(aid_filter)
                    || d.get("related_areas")
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().any(|x| x.as_str() == Some(aid_filter)))
                        .unwrap_or(false)
                    || d.get("related_area_names")
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().any(|x| x.as_str() == Some(aid_filter)))
                        .unwrap_or(false);
                if !matches_area {
                    continue;
                }
            }
        }
        result.push(Value::Object(d));
    }
    Ok(result)
}

pub fn get_thread_detail(conn: &Connection, thread_id: &str) -> Result<Value, DbError> {
    let row = query_one_map(
        conn,
        "SELECT
            th.*,
            a.name AS area_name,
            ms.title AS milestone_title,
            t.title AS task_title,
            t.status AS task_status,
            t.pr_number AS task_pr_number,
            t.milestone_id AS _task_milestone_id,
            (SELECT COUNT(*) FROM thread_comments tc WHERE tc.thread_id = th.thread_id) AS comment_count
        FROM threads th
        LEFT JOIN areas a ON a.area_id = th.area_id
        LEFT JOIN tasks t ON t.task_id = th.task_id
        LEFT JOIN milestones ms ON ms.milestone_id = COALESCE(th.milestone_id, t.milestone_id)
        WHERE th.thread_id = ?",
        &[SqlValue::Text(thread_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Thread not found: {thread_id}")))?;

    let id_to_name = load_area_name_map(conn)?;
    let thread = attach_thread_impact(row, &id_to_name);

    let c_rows = query_maps(
        conn,
        "SELECT * FROM thread_comments WHERE thread_id = ? ORDER BY created_at ASC",
        &[SqlValue::Text(thread_id.to_string())],
    )?;
    let comments: Vec<Value> = c_rows
        .into_iter()
        .map(|mut cr| {
            let mentions = parse_json_str(cr.get("mentions"), Value::Array(Vec::new()));
            cr.insert("mentions".into(), mentions);
            Value::Object(cr)
        })
        .collect();
    let interactions = list_thread_interactions(conn, Some(thread_id), None, now_ms())?;

    Ok(json!({
        "thread": Value::Object(thread),
        "comments": comments,
        "interactions": interactions,
    }))
}

pub fn create_thread(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let title = data_str_trimmed(obj, "title");
    if title.is_empty() {
        return Err(DbError::Validation("Thread title is required.".to_string()));
    }

    let project_id = match data_opt_str(obj, "project_id").filter(|s| !s.is_empty()) {
        Some(pid) => pid,
        None => default_project_id(conn)?
            .ok_or_else(|| DbError::Validation("project_id is required.".to_string()))?,
    };

    let kind = data_opt_str(obj, "kind")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "agreement".to_string());
    if !VALID_THREAD_KINDS.contains(&kind.as_str()) {
        return Err(DbError::Validation(format!("Invalid thread kind: {kind}")));
    }

    let severity = data_opt_str(obj, "severity")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "warn".to_string());
    if !VALID_THREAD_SEVERITIES.contains(&severity.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid thread severity: {severity}"
        )));
    }

    let explicit_status = data_opt_str(obj, "status").filter(|s| !s.is_empty());
    let mut status = explicit_status.clone().unwrap_or_else(|| "open".to_string());
    if !VALID_THREAD_STATUSES.contains(&status.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid thread status: {status}"
        )));
    }

    let supplied_waiting_on = data_opt_str(obj, "waiting_on").filter(|s| !s.is_empty());
    if let Some(waiting) = supplied_waiting_on.as_deref() {
        validate_waiting_on(waiting)?;
    }
    if matches!(supplied_waiting_on.as_deref(), Some("external" | "agent"))
        && explicit_status.as_deref() != Some("needs_human")
    {
        status = "open".to_string();
    }
    let waiting_on = supplied_waiting_on.unwrap_or_else(|| {
        if status == "needs_human" {
            "human".to_string()
        } else {
            "none".to_string()
        }
    });

    let area_id = match data_opt_str(obj, "area_id").filter(|s| !s.is_empty()) {
        Some(aid_ref) => {
            let arow = resolve_area_row(conn, &aid_ref, Some(&project_id))?
                .ok_or_else(|| DbError::Validation(format!("Unknown area_id: {aid_ref}")))?;
            Some(map_str(&arow, "area_id").unwrap_or("").to_string())
        }
        None => None,
    };

    let related_areas = match obj.get("related_areas") {
        None | Some(Value::Null) => match &area_id {
            Some(aid) => json!([aid]),
            None => Value::Array(Vec::new()),
        },
        Some(v @ Value::Array(_)) => v.clone(),
        _ => {
            return Err(DbError::Validation(
                "related_areas must be a list.".to_string(),
            ))
        }
    };

    let thread_id = data_opt_str(obj, "thread_id")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| new_id("THR-"));
    let created_by = data_opt_str(obj, "created_by")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "human".to_string());
    let ts = now_ms();
    let initial_body = data_str_trimmed(obj, "body");
    let milestone_id = data_opt_str(obj, "milestone_id").filter(|s| !s.is_empty());
    let task_id = data_opt_str(obj, "task_id").filter(|s| !s.is_empty());
    let resolution = data_opt_str(obj, "resolution");
    let decided_by = data_opt_str(obj, "decided_by");
    let decided_at = parse_optional_int(obj.get("decided_at"), "decided_at")?;
    let mentions_json = match obj.get("mentions") {
        Some(v @ Value::Array(_)) => serde_json::to_string(v).unwrap_or_else(|_| "[]".to_string()),
        _ => "[]".to_string(),
    };
    let evidence_ref = data_opt_str(obj, "evidence_ref");
    let related_json = serde_json::to_string(&related_areas).unwrap_or_else(|_| "[]".to_string());
    let decision_question = data_opt_str(obj, "decision_question").filter(|s| !s.is_empty());
    let context_summary = data_opt_str(obj, "context_summary").filter(|s| !s.is_empty());
    let options_json = parse_thread_options_input(obj)?;
    let recommendation = data_opt_str(obj, "recommendation").filter(|s| !s.is_empty());
    let approve_effect = data_opt_str(obj, "approve_effect").filter(|s| !s.is_empty());
    let reject_effect = data_opt_str(obj, "reject_effect").filter(|s| !s.is_empty());
    let waiting_reason = data_opt_str(obj, "waiting_reason").filter(|s| !s.is_empty());

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO threads (
                thread_id, project_id, area_id, related_areas, milestone_id,
                task_id, kind, severity, status, title, created_by,
                resolution, decision_question, context_summary, options_json,
                recommendation, approve_effect, reject_effect, waiting_on, waiting_reason,
                decided_by, decided_at, created_at, updated_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
                ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20,
                ?21, ?22, ?23, ?24
            )",
            rusqlite::params![
                thread_id,
                project_id,
                area_id,
                related_json,
                milestone_id,
                task_id,
                kind,
                severity,
                status,
                title,
                created_by,
                resolution,
                decision_question,
                context_summary,
                options_json,
                recommendation,
                approve_effect,
                reject_effect,
                waiting_on,
                waiting_reason,
                decided_by,
                decided_at,
                ts,
                ts,
            ],
        )?;
        if !initial_body.is_empty() {
            c.execute(
                "INSERT INTO thread_comments (
                    comment_id, thread_id, author, body, mentions, evidence_ref, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    new_id("CMT-"),
                    thread_id,
                    created_by,
                    initial_body,
                    mentions_json,
                    evidence_ref,
                    ts,
                ],
            )?;
        }
        Ok(())
    })?;

    let detail = get_thread_detail(conn, &thread_id)?;
    Ok(detail.get("thread").cloned().unwrap_or(Value::Null))
}

pub fn update_thread(conn: &Connection, thread_id: &str, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let existing = query_one_map(
        conn,
        "SELECT * FROM threads WHERE thread_id = ?",
        &[SqlValue::Text(thread_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Thread not found: {thread_id}")))?;
    let current_status = map_str(&existing, "status").unwrap_or("").to_string();
    let current_waiting = effective_waiting_on(&existing);

    let mut cols: Vec<&'static str> = Vec::new();
    let mut vals: Vec<SqlValue> = Vec::new();

    if obj.contains_key("title") {
        let title = data_str_trimmed(obj, "title");
        if title.is_empty() {
            return Err(DbError::Validation("Thread title is required.".to_string()));
        }
        push_sql_update(&mut cols, &mut vals, "title", SqlValue::Text(title));
    }
    if obj.contains_key("kind") {
        let kind = data_opt_str(obj, "kind").unwrap_or_default();
        if !VALID_THREAD_KINDS.contains(&kind.as_str()) {
            return Err(DbError::Validation(format!("Invalid thread kind: {kind}")));
        }
        push_sql_update(&mut cols, &mut vals, "kind", SqlValue::Text(kind));
    }
    if obj.contains_key("severity") {
        let severity = data_opt_str(obj, "severity").unwrap_or_default();
        if !VALID_THREAD_SEVERITIES.contains(&severity.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid thread severity: {severity}"
            )));
        }
        push_sql_update(&mut cols, &mut vals, "severity", SqlValue::Text(severity));
    }

    let mut explicit_status: Option<String> = None;
    if obj.contains_key("status") {
        let status = data_opt_str(obj, "status").unwrap_or_default();
        if !VALID_THREAD_STATUSES.contains(&status.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid thread status: {status}"
            )));
        }
        push_sql_update(&mut cols, &mut vals, "status", SqlValue::Text(status.clone()));
        explicit_status = Some(status);
    }

    for key in [
        "decision_question",
        "context_summary",
        "recommendation",
        "approve_effect",
        "reject_effect",
        "waiting_reason",
    ] {
        if let Some(value) = nullable_text_input(obj, key) {
            push_sql_update(&mut cols, &mut vals, key, opt_text_sql(value));
        }
    }

    if obj.contains_key("options") || obj.contains_key("options_json") {
        let key = if obj.contains_key("options") {
            "options"
        } else {
            "options_json"
        };
        if obj.get(key).is_some_and(Value::is_null) {
            push_sql_update(&mut cols, &mut vals, "options_json", SqlValue::Null);
        } else if let Some(options_json) = parse_thread_options_input(obj)? {
            push_sql_update(
                &mut cols,
                &mut vals,
                "options_json",
                SqlValue::Text(options_json),
            );
        }
    }

    let mut explicit_waiting: Option<String> = None;
    if obj.contains_key("waiting_on") {
        let waiting = data_opt_str(obj, "waiting_on").unwrap_or_default();
        if waiting.is_empty() {
            return Err(bad_request(
                "Invalid waiting_on:  (allowed: human|external|agent|none)",
            ));
        }
        validate_waiting_on(&waiting)?;
        push_sql_update(
            &mut cols,
            &mut vals,
            "waiting_on",
            SqlValue::Text(waiting.clone()),
        );
        explicit_waiting = Some(waiting);
    }

    // Waiting/status consistency transitions. Terminal thread states always release the waiter.
    if matches!(explicit_status.as_deref(), Some("resolved" | "deferred")) {
        push_sql_update(
            &mut cols,
            &mut vals,
            "waiting_on",
            SqlValue::Text("none".to_string()),
        );
    } else if matches!(explicit_waiting.as_deref(), Some("external" | "agent"))
        && explicit_status.is_none()
        && current_status == "needs_human"
    {
        // Moving a decision out of the human queue makes it open unless the caller
        // explicitly preserved/overrode status in the same PATCH payload.
        push_sql_update(
            &mut cols,
            &mut vals,
            "status",
            SqlValue::Text("open".to_string()),
        );
    } else if explicit_status.as_deref() == Some("needs_human")
        && explicit_waiting.is_none()
        && current_waiting != "human"
    {
        push_sql_update(
            &mut cols,
            &mut vals,
            "waiting_on",
            SqlValue::Text("human".to_string()),
        );
    }

    cols.push("updated_at");
    vals.push(SqlValue::Integer(now_ms()));
    let assignments = cols
        .iter()
        .enumerate()
        .map(|(idx, col)| format!("{col} = ?{}", idx + 1))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("UPDATE threads SET {assignments} WHERE thread_id = ?{}", vals.len() + 1);
    vals.push(SqlValue::Text(thread_id.to_string()));
    conn.execute(&sql, rusqlite::params_from_iter(vals.iter()))?;

    let detail = get_thread_detail(conn, thread_id)?;
    Ok(detail.get("thread").cloned().unwrap_or(Value::Null))
}

pub fn add_thread_comment(
    conn: &Connection,
    thread_id: &str,
    author: &str,
    body: &str,
    mentions: Option<&[String]>,
    evidence_ref: Option<&str>,
) -> Result<Value, DbError> {
    let body_clean = body.trim();
    if body_clean.is_empty() {
        return Err(DbError::Validation("Comment body is required.".to_string()));
    }
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM threads WHERE thread_id = ?",
        &[SqlValue::Text(thread_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!("Thread not found: {thread_id}")));
    }

    let comment_id = new_id("CMT-");
    let mentions_list: Vec<String> = mentions.map(|s| s.to_vec()).unwrap_or_default();
    let mentions_json = serde_json::to_string(&mentions_list).unwrap_or_else(|_| "[]".to_string());
    let author_clean = {
        let s = author.trim();
        if s.is_empty() { "human" } else { s }
    };
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO thread_comments (
                comment_id, thread_id, author, body, mentions, evidence_ref, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                comment_id,
                thread_id,
                author_clean,
                body_clean,
                mentions_json,
                evidence_ref,
                ts,
            ],
        )?;
        c.execute(
            "UPDATE threads SET updated_at = ?1 WHERE thread_id = ?2",
            rusqlite::params![ts, thread_id],
        )?;
        Ok(())
    })?;

    Ok(json!({
        "comment_id": comment_id,
        "thread_id": thread_id,
        "author": author_clean,
        "body": body_clean,
        "mentions": mentions_list,
        "evidence_ref": evidence_ref,
        "created_at": ts,
    }))
}

pub fn resolve_thread(
    conn: &Connection,
    thread_id: &str,
    resolution: &str,
    decided_by: &str,
    create_followup_task: bool,
    followup_title: Option<&str>,
    followup_area_id: Option<&str>,
) -> Result<Value, DbError> {
    resolve_thread_with_options(
        conn,
        thread_id,
        resolution,
        decided_by,
        create_followup_task,
        followup_title,
        followup_area_id,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_thread_with_options(
    conn: &Connection,
    thread_id: &str,
    resolution: &str,
    decided_by: &str,
    create_followup_task: bool,
    followup_title: Option<&str>,
    followup_area_id: Option<&str>,
    selected_option_id: Option<&str>,
    selected_option_label: Option<&str>,
) -> Result<Value, DbError> {
    let row = query_one_map(
        conn,
        "SELECT * FROM threads WHERE thread_id = ?",
        &[SqlValue::Text(thread_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Thread not found: {thread_id}")))?;

    let mut selected_label = selected_option_label.unwrap_or("").trim().to_string();
    let selected_id = selected_option_id.unwrap_or("").trim();
    if selected_label.is_empty() && !selected_id.is_empty() {
        if let Some(Value::Array(options)) = row
            .get("options_json")
            .and_then(Value::as_str)
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        {
            selected_label = options
                .iter()
                .find(|opt| {
                    opt.as_object()
                        .and_then(|obj| obj.get("id"))
                        .and_then(Value::as_str)
                        == Some(selected_id)
                })
                .and_then(|opt| opt.as_object().and_then(|obj| obj.get("label")).cloned())
                .and_then(|label| label.as_str().map(str::to_string))
                .unwrap_or_default();
        }
    }

    let resolution_input = resolution.trim();
    let res_clean = if !selected_label.is_empty() {
        if resolution_input.is_empty() {
            format!("[선택 확정] {selected_label}")
        } else if !resolution_input.contains(&selected_label) {
            format!("[선택: {selected_label}] {resolution_input}")
        } else {
            resolution_input.to_string()
        }
    } else {
        resolution_input.to_string()
    };
    if res_clean.is_empty() {
        return Err(DbError::Validation(
            "Resolution summary is required.".to_string(),
        ));
    }

    let row_project_id = map_str(&row, "project_id").unwrap_or("").to_string();
    let row_milestone_id = map_str(&row, "milestone_id").map(|s| s.to_string());
    let row_area_id = map_str(&row, "area_id").map(|s| s.to_string());
    let row_title = map_str(&row, "title").unwrap_or("").to_string();

    let decider = {
        let s = decided_by.trim();
        if s.is_empty() { "human" } else { s }
    };
    let ts = now_ms();
    let mut followup_task: Option<Value> = None;

    with_transaction(conn, |c| {
        c.execute(
            "UPDATE threads
             SET status = 'resolved',
                 resolution = ?1,
                 decided_by = ?2,
                 decided_at = ?3,
                 waiting_on = 'none',
                 updated_at = ?4
             WHERE thread_id = ?5",
            rusqlite::params![res_clean, decider, ts, ts, thread_id],
        )?;

        if create_followup_task {
            let target_area_id = match followup_area_id
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .or(row_area_id.clone())
            {
                Some(aid) => aid,
                None => {
                    let approved = query_one_map(
                        c,
                        "SELECT area_id FROM areas WHERE project_id = ? AND approved_by IS NOT NULL ORDER BY created_at ASC LIMIT 1",
                        &[SqlValue::Text(row_project_id.clone())],
                    )?
                    .ok_or_else(|| {
                        DbError::Validation(
                            "No approved area available for follow-up task.".to_string(),
                        )
                    })?;
                    map_str(&approved, "area_id").unwrap_or("").to_string()
                }
            };
            let title = followup_title
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("[후속] {row_title}"));

            let task_payload = json!({
                "project_id": row_project_id,
                "milestone_id": row_milestone_id,
                "area_id": target_area_id,
                "title": title,
                "priority": "P1",
                "status": "queued",
                "created_by": decider,
            });
            followup_task = Some(create_task(c, &task_payload)?);
        }
        Ok(())
    })?;

    let detail = get_thread_detail(conn, thread_id)?;
    Ok(json!({
        "thread": detail.get("thread").cloned().unwrap_or(Value::Null),
        "followup_task": followup_task,
    }))
}

// ---------------------------------------------------------------------------
// Thread Interactions (BB-05) & Task Comments
// ---------------------------------------------------------------------------

/// Return true when `author` names a human-side actor rather than an agent peer.
fn is_human_author(author: &str) -> bool {
    matches!(
        author.trim().to_ascii_lowercase().as_str(),
        "human" | "user" | "pm" | "owner" | "system"
    )
}

/// Generate an opaque `int-<hex>` interaction identifier.
fn new_interaction_id() -> String {
    let mut bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("int-{}", hex::encode(bytes))
}

/// Decode a raw `thread_interactions` row into its public JSON shape:
/// `payload_json`/`answers_json` are replaced by decoded `payload`/`answers`
/// objects plus a convenience `questions` array from the payload.
fn decode_interaction_row(mut row: Map<String, Value>) -> Value {
    let payload_raw = row
        .remove("payload_json")
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default();
    let answers_raw = row
        .remove("answers_json")
        .and_then(|v| v.as_str().map(String::from));
    let payload: Value = serde_json::from_str(&payload_raw).unwrap_or(Value::Null);
    let questions = payload
        .get("questions")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let answers = match answers_raw {
        None => Value::Null,
        Some(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
    };
    row.insert("payload".into(), payload);
    row.insert("questions".into(), questions);
    row.insert("answers".into(), answers);
    Value::Object(row)
}

/// Validate the `questions` array of a thread interaction payload.
///
/// Strict BB-05 rules:
/// - `questions`: 1..=10 items; each question must be an object with
///   `id` (non-empty, unique), `header` (trimmed, <= 32 chars), `prompt`
///   (trimmed non-empty, <= 2000 chars), optional booleans `multi_select`
///   (default false) / `allow_free_text` (default true), and `options`
///   with 2..=4 items each carrying non-empty unique `value`, non-empty
///   `label`, optional `description` string and optional `preview` string
///   (<= 4096 bytes).
pub fn validate_interaction_questions(questions: &Value) -> Result<(), DbError> {
    let Some(items) = questions.as_array() else {
        return Err(DbError::Validation(
            "questions must be a JSON array.".to_string(),
        ));
    };
    if items.is_empty() || items.len() > 10 {
        return Err(DbError::Validation(
            "questions must contain 1..=10 items.".to_string(),
        ));
    }

    let mut seen_question_ids: HashSet<String> = HashSet::new();
    for (qi, item) in items.iter().enumerate() {
        let Some(q) = item.as_object() else {
            return Err(DbError::Validation(format!(
                "questions[{qi}] must be a JSON object."
            )));
        };
        let qid = map_str(q, "id").map(str::trim).unwrap_or_default().to_string();
        if qid.is_empty() {
            return Err(DbError::Validation(format!(
                "questions[{qi}].id must be a non-empty string."
            )));
        }
        if !seen_question_ids.insert(qid.clone()) {
            return Err(DbError::Validation(format!(
                "questions[{qi}].id is duplicated: {qid}"
            )));
        }
        let header = map_str(q, "header").map(str::trim).unwrap_or_default().to_string();
        if header.is_empty() {
            return Err(DbError::Validation(format!(
                "questions[{qi}].header must be a non-empty string."
            )));
        }
        if header.chars().count() > 32 {
            return Err(DbError::Validation(format!(
                "questions[{qi}].header must be <= 32 characters (recommended <= 12)."
            )));
        }
        let prompt = map_str(q, "prompt").map(str::trim).unwrap_or_default().to_string();
        if prompt.is_empty() {
            return Err(DbError::Validation(format!(
                "questions[{qi}].prompt must be a non-empty string."
            )));
        }
        if prompt.chars().count() > 2000 {
            return Err(DbError::Validation(format!(
                "questions[{qi}].prompt must be <= 2000 characters."
            )));
        }
        for bool_key in ["multi_select", "allow_free_text"] {
            if let Some(v) = q.get(bool_key) {
                if !v.is_boolean() {
                    return Err(DbError::Validation(format!(
                        "questions[{qi}].{bool_key} must be a boolean."
                    )));
                }
            }
        }
        let Some(options) = q.get("options").and_then(Value::as_array) else {
            return Err(DbError::Validation(format!(
                "questions[{qi}].options must be a JSON array."
            )));
        };
        if options.len() < 2 || options.len() > 4 {
            return Err(DbError::Validation(format!(
                "questions[{qi}].options must contain 2..=4 items."
            )));
        }
        let mut seen_values: HashSet<String> = HashSet::new();
        for (oi, opt) in options.iter().enumerate() {
            let Some(o) = opt.as_object() else {
                return Err(DbError::Validation(format!(
                    "questions[{qi}].options[{oi}] must be a JSON object."
                )));
            };
            let value = map_str(o, "value").map(str::trim).unwrap_or_default().to_string();
            if value.is_empty() {
                return Err(DbError::Validation(format!(
                    "questions[{qi}].options[{oi}].value must be a non-empty string."
                )));
            }
            if !seen_values.insert(value.clone()) {
                return Err(DbError::Validation(format!(
                    "questions[{qi}].options[{oi}].value is duplicated: {value}"
                )));
            }
            let label = map_str(o, "label").map(str::trim).unwrap_or_default().to_string();
            if label.is_empty() {
                return Err(DbError::Validation(format!(
                    "questions[{qi}].options[{oi}].label must be a non-empty string."
                )));
            }
            for text_key in ["description", "preview"] {
                if let Some(v) = o.get(text_key) {
                    let Some(s) = v.as_str() else {
                        return Err(DbError::Validation(format!(
                            "questions[{qi}].options[{oi}].{text_key} must be a string."
                        )));
                    };
                    if text_key == "preview" && s.len() > 4096 {
                        return Err(DbError::Validation(format!(
                            "questions[{qi}].options[{oi}].preview must be <= 4096 bytes."
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Validate human `answers` against an interaction payload's `questions`.
///
/// Rules: every required question must be answered (non-empty `selected`
/// with valid option values, or trimmed non-empty `other_text` <= 4096
/// bytes); unknown question ids, unknown option values, duplicate answers,
/// non-array `selected`, and free-text on `allow_free_text: false` questions
/// are all rejected.
pub fn validate_interaction_answers(payload: &Value, answers: &Value) -> Result<(), DbError> {
    let questions: Vec<Value> = payload
        .get("questions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let Some(answer_items) = answers.as_array() else {
        return Err(DbError::Validation(
            "answers must be a JSON array.".to_string(),
        ));
    };

    let mut answered_ids: HashSet<String> = HashSet::new();
    for (ai, item) in answer_items.iter().enumerate() {
        let Some(a) = item.as_object() else {
            return Err(DbError::Validation(format!(
                "answers[{ai}] must be a JSON object."
            )));
        };
        let qid = map_str(a, "question_id")
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if qid.is_empty() {
            return Err(DbError::Validation(format!(
                "answers[{ai}].question_id must be a non-empty string."
            )));
        }
        let Some(question) = questions.iter().find(|q| {
            q.get("id")
                .and_then(Value::as_str)
                .map(|s| s.trim() == qid)
                .unwrap_or(false)
        }) else {
            return Err(DbError::Validation(format!(
                "answers[{ai}] references unknown question_id: {qid}"
            )));
        };
        if !answered_ids.insert(qid.clone()) {
            return Err(DbError::Validation(format!(
                "duplicate answer for question_id: {qid}"
            )));
        }

        let mut selected: Vec<String> = Vec::new();
        match a.get("selected") {
            None | Some(Value::Null) => {}
            Some(Value::Array(arr)) => {
                for v in arr {
                    let Some(s) = v.as_str() else {
                        return Err(DbError::Validation(format!(
                            "answers[{ai}].selected must be an array of strings."
                        )));
                    };
                    selected.push(s.trim().to_string());
                }
            }
            Some(_) => {
                return Err(DbError::Validation(format!(
                    "answers[{ai}].selected must be an array of strings."
                )));
            }
        }

        let allowed_values: Vec<String> = question
            .get("options")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|o| o.get("value").and_then(Value::as_str))
                    .map(str::trim)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        for sel in &selected {
            if !allowed_values.contains(sel) {
                return Err(DbError::Validation(format!(
                    "answers[{ai}] selects unknown option value '{sel}' for question '{qid}'."
                )));
            }
        }

        let other_text = match a.get("other_text") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(_) => {
                return Err(DbError::Validation(format!(
                    "answers[{ai}].other_text must be a string."
                )));
            }
        };
        if other_text.len() > 4096 {
            return Err(DbError::Validation(format!(
                "answers[{ai}].other_text must be <= 4096 bytes."
            )));
        }

        let has_selection = selected.iter().any(|s| !s.is_empty());
        let has_free_text = !other_text.trim().is_empty();
        if !has_selection && !has_free_text {
            return Err(DbError::Validation(format!(
                "question '{qid}' requires a non-empty selection or other_text."
            )));
        }
        let allow_free_text = question
            .get("allow_free_text")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if !has_selection && !allow_free_text {
            return Err(DbError::Validation(format!(
                "question '{qid}' does not allow free-text answers."
            )));
        }
        let multi_select = question
            .get("multi_select")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let distinct: HashSet<&String> = selected.iter().collect();
        if !multi_select && distinct.len() > 1 {
            return Err(DbError::Validation(format!(
                "question '{qid}' is single-select but received multiple values."
            )));
        }
    }

    for q in &questions {
        let qid = q
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if !qid.is_empty() && !answered_ids.contains(qid) {
            return Err(DbError::Validation(format!(
                "question '{qid}' is required but not answered."
            )));
        }
    }
    Ok(())
}

/// Create a `thread_interactions` row on `thread_id`.
///
/// Validates the thread exists, the payload's `questions` schema, the kind,
/// and (when provided) the task; generates an `int-<hex>` id, clamps
/// `timeout_sec` into `60..=604800`, and returns the decoded row JSON.
pub fn create_thread_interaction(
    conn: &Connection,
    thread_id: &str,
    task_id: Option<&str>,
    kind: Option<&str>,
    payload_json: &str,
    created_by: Option<&str>,
    timeout_sec: i64,
) -> Result<Value, DbError> {
    let thread_row = query_one_map(
        conn,
        "SELECT thread_id, task_id FROM threads WHERE thread_id = ?1",
        &[SqlValue::Text(thread_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Thread not found: {thread_id}")))?;

    let payload: Value = serde_json::from_str(payload_json)
        .map_err(|e| DbError::Validation(format!("payload_json is not valid JSON: {e}")))?;
    if !payload.is_object() {
        return Err(DbError::Validation(
            "payload_json must be a JSON object.".to_string(),
        ));
    }
    validate_interaction_questions(payload.get("questions").unwrap_or(&Value::Null))?;

    let kind_clean = kind
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("question_card");
    if !VALID_INTERACTION_KINDS.contains(&kind_clean) {
        return Err(DbError::Validation(format!(
            "Invalid interaction kind: {kind_clean}"
        )));
    }

    // Explicit task_id wins; otherwise inherit the thread's linked task.
    let effective_task_id: Option<String> =
        match task_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => {
                let exists = query_one_map(
                    conn,
                    "SELECT 1 AS x FROM tasks WHERE task_id = ?1",
                    &[SqlValue::Text(explicit.to_string())],
                )?;
                if exists.is_none() {
                    return Err(DbError::Validation(format!(
                        "Unknown task_id: {explicit}"
                    )));
                }
                Some(explicit.to_string())
            }
            None => map_str(&thread_row, "task_id")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        };

    let timeout_clamped =
        timeout_sec.clamp(INTERACTION_TIMEOUT_MIN_SEC, INTERACTION_TIMEOUT_MAX_SEC);
    let interaction_id = new_interaction_id();
    let creator = created_by
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("agent");
    let ts = now_ms();
    let expires_at = ts + timeout_clamped.saturating_mul(1000);
    let canonical_payload = serde_json::to_string(&payload)
        .map_err(|e| DbError::Validation(format!("payload encode failed: {e}")))?;

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO thread_interactions (
                interaction_id, thread_id, task_id, kind, payload_json,
                answers_json, status, created_by, created_at, expires_at,
                answered_by, answered_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, 'open', ?6, ?7, ?8, NULL, NULL)",
            rusqlite::params![
                interaction_id,
                thread_id,
                effective_task_id,
                kind_clean,
                canonical_payload,
                creator,
                ts,
                expires_at,
            ],
        )?;
        // Surface question cards as recent thread activity.
        c.execute(
            "UPDATE threads SET updated_at = ?1 WHERE thread_id = ?2",
            rusqlite::params![ts, thread_id],
        )?;
        Ok(())
    })?;

    get_thread_interaction(conn, &interaction_id, ts)?
        .ok_or_else(|| DbError::Conflict(format!("Interaction disappeared: {interaction_id}")))
}

/// List interactions filtered by project/thread/task and status, auto-marking
/// open rows whose `expires_at` deadline has passed as `expired` first.
pub fn list_interactions_scoped(
    conn: &Connection,
    project_id: Option<&str>,
    thread_id: Option<&str>,
    task_id: Option<&str>,
    status: Option<&str>,
    now_ms: i64,
) -> Result<Vec<Value>, DbError> {
    conn.execute(
        "UPDATE thread_interactions SET status = 'expired'
         WHERE status = 'open' AND expires_at <= ?1",
        rusqlite::params![now_ms],
    )?;

    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<SqlValue> = Vec::new();
    if let Some(pid) = project_id.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("th.project_id = ?".to_string());
        params.push(SqlValue::Text(pid.to_string()));
    }
    if let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("ti.thread_id = ?".to_string());
        params.push(SqlValue::Text(tid.to_string()));
    }
    if let Some(tkid) = task_id.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("(ti.task_id = ? OR th.task_id = ?)".to_string());
        params.push(SqlValue::Text(tkid.to_string()));
        params.push(SqlValue::Text(tkid.to_string()));
    }
    if let Some(st) = status.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("ti.status = ?".to_string());
        params.push(SqlValue::Text(st.to_string()));
    }
    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };

    let rows = query_maps(
        conn,
        &format!(
            "SELECT ti.* FROM thread_interactions ti
             LEFT JOIN threads th ON th.thread_id = ti.thread_id
             {where_sql}
             ORDER BY ti.created_at DESC, ti.interaction_id DESC"
        ),
        &params,
    )?;
    Ok(rows.into_iter().map(decode_interaction_row).collect())
}

/// List interactions for a thread (or all threads) with optional status filter.
pub fn list_thread_interactions(
    conn: &Connection,
    thread_id: Option<&str>,
    status: Option<&str>,
    now_ms: i64,
) -> Result<Vec<Value>, DbError> {
    list_interactions_scoped(conn, None, thread_id, None, status, now_ms)
}

/// Fetch a single interaction, auto-expiring it when its deadline has passed.
pub fn get_thread_interaction(
    conn: &Connection,
    interaction_id: &str,
    now_ms: i64,
) -> Result<Option<Value>, DbError> {
    conn.execute(
        "UPDATE thread_interactions SET status = 'expired'
         WHERE interaction_id = ?1 AND status = 'open' AND expires_at <= ?2",
        rusqlite::params![interaction_id, now_ms],
    )?;
    let row = query_one_map(
        conn,
        "SELECT * FROM thread_interactions WHERE interaction_id = ?1",
        &[SqlValue::Text(interaction_id.to_string())],
    )?;
    Ok(row.map(decode_interaction_row))
}

fn load_interaction_row(
    conn: &Connection,
    interaction_id: &str,
) -> Result<Option<Map<String, Value>>, DbError> {
    query_one_map(
        conn,
        "SELECT * FROM thread_interactions WHERE interaction_id = ?1",
        &[SqlValue::Text(interaction_id.to_string())],
    )
}

/// Reject transitions on missing / already-terminal / expired interactions.
fn ensure_interaction_open(
    conn: &Connection,
    row: &Map<String, Value>,
    interaction_id: &str,
    now_ms: i64,
) -> Result<(), DbError> {
    let status = map_str(row, "status").unwrap_or("");
    if status == "open" {
        let expires_at = map_i64(row, "expires_at").unwrap_or(0);
        if expires_at <= now_ms {
            let _ = conn.execute(
                "UPDATE thread_interactions SET status = 'expired' WHERE interaction_id = ?1",
                rusqlite::params![interaction_id],
            );
            return Err(DbError::Conflict(format!(
                "Interaction {interaction_id} expired at {expires_at}."
            )));
        }
        return Ok(());
    }
    Err(DbError::Conflict(format!(
        "Interaction {interaction_id} is already {status} (only open interactions can transition)."
    )))
}

/// Transition `open -> answered`, storing validated human answers.
/// Returns `NotFound` for missing ids and `Conflict` for terminal/expired rows.
pub fn answer_thread_interaction(
    conn: &Connection,
    interaction_id: &str,
    answers_json: &str,
    answered_by: &str,
    now_ms: i64,
) -> Result<Value, DbError> {
    let answers: Value = serde_json::from_str(answers_json)
        .map_err(|e| DbError::Validation(format!("answers_json is not valid JSON: {e}")))?;

    let row = load_interaction_row(conn, interaction_id)?
        .ok_or_else(|| DbError::NotFound(format!("Interaction not found: {interaction_id}")))?;
    ensure_interaction_open(conn, &row, interaction_id, now_ms)?;

    let payload: Value =
        serde_json::from_str(map_str(&row, "payload_json").unwrap_or("")).unwrap_or(Value::Null);
    validate_interaction_answers(&payload, &answers)?;

    let who = {
        let s = answered_by.trim();
        if s.is_empty() { "human" } else { s }
    };
    let thread_id = map_str(&row, "thread_id").unwrap_or("").to_string();
    let ts = now_ms;
    let canonical_answers = serde_json::to_string(&answers)
        .map_err(|e| DbError::Validation(format!("answers encode failed: {e}")))?;

    let changed = with_transaction(conn, |c| {
        let n = c.execute(
            "UPDATE thread_interactions
             SET status = 'answered', answers_json = ?1, answered_by = ?2, answered_at = ?3
             WHERE interaction_id = ?4 AND status = 'open'",
            rusqlite::params![canonical_answers, who, ts, interaction_id],
        )?;
        let _ = c.execute(
            "UPDATE threads SET updated_at = ?1 WHERE thread_id = ?2",
            rusqlite::params![ts, thread_id],
        );
        Ok(n)
    })?;
    if changed == 0 {
        return Err(DbError::Conflict(format!(
            "Interaction {interaction_id} is no longer open."
        )));
    }

    get_thread_interaction(conn, interaction_id, ts)?
        .ok_or_else(|| DbError::NotFound(format!("Interaction not found: {interaction_id}")))
}

/// Transition `open -> dismissed` (dismiss actor is recorded in the terminal
/// `answered_by`/`answered_at` columns).
pub fn dismiss_thread_interaction(
    conn: &Connection,
    interaction_id: &str,
    dismissed_by: &str,
    now_ms: i64,
) -> Result<Value, DbError> {
    let row = load_interaction_row(conn, interaction_id)?
        .ok_or_else(|| DbError::NotFound(format!("Interaction not found: {interaction_id}")))?;
    ensure_interaction_open(conn, &row, interaction_id, now_ms)?;

    let who = {
        let s = dismissed_by.trim();
        if s.is_empty() { "human" } else { s }
    };
    let thread_id = map_str(&row, "thread_id").unwrap_or("").to_string();
    let ts = now_ms;

    let changed = with_transaction(conn, |c| {
        let n = c.execute(
            "UPDATE thread_interactions
             SET status = 'dismissed', answered_by = ?1, answered_at = ?2
             WHERE interaction_id = ?3 AND status = 'open'",
            rusqlite::params![who, ts, interaction_id],
        )?;
        let _ = c.execute(
            "UPDATE threads SET updated_at = ?1 WHERE thread_id = ?2",
            rusqlite::params![ts, thread_id],
        );
        Ok(n)
    })?;
    if changed == 0 {
        return Err(DbError::Conflict(format!(
            "Interaction {interaction_id} is no longer open."
        )));
    }

    get_thread_interaction(conn, interaction_id, ts)?
        .ok_or_else(|| DbError::NotFound(format!("Interaction not found: {interaction_id}")))
}

fn task_assignee_peer(conn: &Connection, task_id: &str) -> Result<Option<String>, DbError> {
    let row = query_one_map(
        conn,
        "SELECT assignee_id FROM tasks WHERE task_id = ?1",
        &[SqlValue::Text(task_id.to_string())],
    )?;
    Ok(row
        .and_then(|r| map_str(&r, "assignee_id").map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty()))
}

fn push_candidate(raw_candidates: &mut Vec<String>, candidate: &str) {
    let candidate = candidate.trim();
    if !candidate.is_empty() && !raw_candidates.iter().any(|existing| existing == candidate) {
        raw_candidates.push(candidate.to_string());
    }
}

fn human_name_sql_list() -> String {
    HUMAN_THREAD_AUTHOR_NAMES
        .iter()
        .map(|name| format!("'{}'", name.replace("'", "''")))
        .collect::<Vec<_>>()
        .join(",")
}

fn resolve_registered_member_peer(
    conn: &Connection,
    candidate: &str,
) -> Result<Option<String>, DbError> {
    let candidate = candidate.trim();
    if candidate.is_empty() {
        return Ok(None);
    }
    let human_names = human_name_sql_list();
    let sql = format!(
        "SELECT peer_id FROM members
         WHERE active = 1
           AND lower(trim(role)) != 'reporter'
           AND lower(trim(peer_id)) NOT IN ({human_names})
           AND lower(trim(role)) NOT IN ({human_names})
           AND (
             lower(trim(peer_id)) = lower(?1)
             OR lower(trim(agent_id)) = lower(?1)
             OR lower(trim(display_name)) = lower(?1)
           )
         ORDER BY CASE
           WHEN lower(trim(peer_id)) = lower(?1) THEN 0
           WHEN lower(trim(agent_id)) = lower(?1) THEN 1
           ELSE 2
         END, created_at DESC
         LIMIT 1"
    );
    let row = query_one_map(conn, &sql, &[SqlValue::Text(candidate.to_string())])?;
    Ok(row.and_then(|r| map_str(&r, "peer_id").map(str::to_string)))
}

fn is_known_member_identity(conn: &Connection, candidate: &str) -> Result<bool, DbError> {
    let row = query_one_map(
        conn,
        "SELECT 1 AS x FROM members
         WHERE lower(trim(peer_id)) = lower(?1)
           OR lower(trim(agent_id)) = lower(?1)
           OR lower(trim(display_name)) = lower(?1)
         LIMIT 1",
        &[SqlValue::Text(candidate.trim().to_string())],
    )?;
    Ok(row.is_some())
}

fn find_project_active_agent_peer(
    conn: &Connection,
    project_id: &str,
) -> Result<Option<String>, DbError> {
    let project_id = project_id.trim();
    if project_id.is_empty() {
        return Ok(None);
    }
    let params = [SqlValue::Text(project_id.to_string())];
    let human_names = human_name_sql_list();
    let task_sql = format!(
        "SELECT m.peer_id
         FROM tasks t
         JOIN members m ON m.active = 1
           AND lower(trim(m.role)) != 'reporter'
           AND lower(trim(m.peer_id)) NOT IN ({human_names})
           AND lower(trim(m.role)) NOT IN ({human_names})
           AND (
             lower(trim(m.peer_id)) = lower(trim(t.assignee_id))
             OR lower(trim(m.agent_id)) = lower(trim(t.assignee_id))
             OR lower(trim(m.display_name)) = lower(trim(t.assignee_id))
           )
         WHERE t.project_id = ?1
           AND t.assignee_id IS NOT NULL
           AND trim(t.assignee_id) != ''
           AND t.status IN ('running', 'verifying', 'dispatched', 'accepted', 'queued')
         ORDER BY CASE t.status
           WHEN 'running' THEN 0
           WHEN 'verifying' THEN 1
           WHEN 'dispatched' THEN 2
           WHEN 'accepted' THEN 3
           ELSE 4
         END,
         t.updated_at DESC,
         t.task_id DESC,
         CASE
           WHEN lower(trim(m.peer_id)) = lower(trim(t.assignee_id)) THEN 0
           WHEN lower(trim(m.agent_id)) = lower(trim(t.assignee_id)) THEN 1
           ELSE 2
         END,
         m.created_at DESC
         LIMIT 1"
    );
    let task_row = query_one_map(conn, &task_sql, &params)?;
    if let Some(peer_id) = task_row.and_then(|r| map_str(&r, "peer_id").map(str::to_string)) {
        return Ok(Some(peer_id));
    }

    let project_sql = format!(
        "SELECT m.peer_id
         FROM project_members pm
         JOIN members m ON m.peer_id = pm.peer_id
           AND m.active = 1
           AND lower(trim(m.role)) != 'reporter'
           AND lower(trim(m.peer_id)) NOT IN ({human_names})
           AND lower(trim(m.role)) NOT IN ({human_names})
         WHERE pm.project_id = ?1
         ORDER BY pm.assigned_at DESC
         LIMIT 1"
    );
    let project_row = query_one_map(conn, &project_sql, &params)?;
    Ok(project_row.and_then(|r| map_str(&r, "peer_id").map(str::to_string)))
}

/// Resolve the most recent non-human peer on a thread for idle-agent wake:
/// registered active members win, then the project's active assignee/member,
/// then the first raw legacy candidate that is not a known blocked member.
pub fn find_last_agent_peer_for_thread(
    conn: &Connection,
    thread_id: &str,
) -> Result<Option<String>, DbError> {
    let thread = query_one_map(
        conn,
        "SELECT project_id, created_by, task_id FROM threads WHERE thread_id = ?1",
        &[SqlValue::Text(thread_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Thread not found: {thread_id}")))?;
    let project_id = map_str(&thread, "project_id").unwrap_or("").to_string();

    let placeholders = HUMAN_THREAD_AUTHOR_NAMES
        .iter()
        .map(|_| "?")
        .collect::<Vec<_>>()
        .join(",");
    let mut comment_params: Vec<SqlValue> = vec![SqlValue::Text(thread_id.to_string())];
    for name in HUMAN_THREAD_AUTHOR_NAMES {
        comment_params.push(SqlValue::Text(name.to_string()));
    }
    let comment_rows = query_maps(
        conn,
        &format!(
            "SELECT author FROM thread_comments
             WHERE thread_id = ? AND lower(trim(author)) NOT IN ({placeholders})
             ORDER BY created_at DESC, comment_id DESC"
        ),
        &comment_params,
    )?;

    let mut raw_candidates: Vec<String> = Vec::new();
    for row in &comment_rows {
        if let Some(author) = map_str(row, "author") {
            push_candidate(&mut raw_candidates, author);
        }
    }
    if let Some(creator) = map_str(&thread, "created_by")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        if !is_human_author(&creator) {
            push_candidate(&mut raw_candidates, &creator);
        }
    }
    if let Some(task_id) = map_str(&thread, "task_id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        if let Some(assignee) = task_assignee_peer(conn, &task_id)? {
            if !is_human_author(&assignee) {
                push_candidate(&mut raw_candidates, &assignee);
            }
        }
    }

    for candidate in &raw_candidates {
        if let Some(peer_id) = resolve_registered_member_peer(conn, candidate)? {
            return Ok(Some(peer_id));
        }
    }
    if let Some(peer_id) = find_project_active_agent_peer(conn, &project_id)? {
        return Ok(Some(peer_id));
    }
    for candidate in &raw_candidates {
        if !is_human_author(candidate) && !is_known_member_identity(conn, candidate)? {
            return Ok(Some(candidate.clone()));
        }
    }
    Ok(None)
}

/// Resolve the most recent non-human peer on a task for idle-agent wake:
/// registered active members win, then the project's active assignee/member,
/// then the first raw legacy candidate that is not a known blocked member.
pub fn find_last_agent_peer_for_task(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<String>, DbError> {
    let task_row = query_one_map(
        conn,
        "SELECT task_id, project_id FROM tasks WHERE task_id = ?1",
        &[SqlValue::Text(task_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;
    let project_id = map_str(&task_row, "project_id").unwrap_or("").to_string();

    let placeholders = HUMAN_THREAD_AUTHOR_NAMES
        .iter()
        .map(|_| "?")
        .collect::<Vec<_>>()
        .join(",");
    let mut comment_params: Vec<SqlValue> = vec![SqlValue::Text(task_id.to_string())];
    for name in HUMAN_THREAD_AUTHOR_NAMES {
        comment_params.push(SqlValue::Text(name.to_string()));
    }
    let comment_rows = query_maps(
        conn,
        &format!(
            "SELECT author FROM task_comments
             WHERE task_id = ? AND lower(trim(author)) NOT IN ({placeholders})
             ORDER BY created_at DESC, comment_id DESC"
        ),
        &comment_params,
    )?;

    let mut raw_candidates: Vec<String> = Vec::new();
    for row in &comment_rows {
        if let Some(author) = map_str(row, "author") {
            push_candidate(&mut raw_candidates, author);
        }
    }
    if let Some(assignee) = task_assignee_peer(conn, task_id)? {
        if !is_human_author(&assignee) {
            push_candidate(&mut raw_candidates, &assignee);
        }
    }

    for candidate in &raw_candidates {
        if let Some(peer_id) = resolve_registered_member_peer(conn, candidate)? {
            return Ok(Some(peer_id));
        }
    }
    if let Some(peer_id) = find_project_active_agent_peer(conn, &project_id)? {
        return Ok(Some(peer_id));
    }
    for candidate in &raw_candidates {
        if !is_human_author(candidate) && !is_known_member_identity(conn, candidate)? {
            return Ok(Some(candidate.clone()));
        }
    }
    Ok(None)
}

/// Insert a comment on a task (BB-06 task-comment surface).
pub fn add_task_comment(
    conn: &Connection,
    task_id: &str,
    author: &str,
    body: &str,
    mentions: Option<&[String]>,
    evidence_ref: Option<&str>,
    entry_kind: Option<&str>,
) -> Result<Value, DbError> {
    let body_clean = body.trim();
    if body_clean.is_empty() {
        return Err(DbError::Validation("Comment body is required.".to_string()));
    }
    let kind = match entry_kind {
        None | Some("") => "comment",
        Some(k) => {
            let k = k.trim();
            if k.is_empty() {
                "comment"
            } else if VALID_TASK_COMMENT_KINDS.contains(&k) {
                k
            } else {
                return Err(DbError::Validation(format!(
                    "Invalid entry_kind: {k} (allowed: worklog|comment|blocker|decision)"
                )));
            }
        }
    };
    let task_exists = query_one_map(
        conn,
        "SELECT 1 AS x FROM tasks WHERE task_id = ?1",
        &[SqlValue::Text(task_id.to_string())],
    )?;
    if task_exists.is_none() {
        return Err(DbError::NotFound(format!("Task not found: {task_id}")));
    }

    let comment_id = new_id("CMT-");
    let mentions_list: Vec<String> = mentions.map(|s| s.to_vec()).unwrap_or_default();
    let mentions_json = serde_json::to_string(&mentions_list).unwrap_or_else(|_| "[]".to_string());
    let author_clean = {
        let s = author.trim();
        if s.is_empty() { "human" } else { s }
    };
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO task_comments (
                comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                comment_id,
                task_id,
                author_clean,
                body_clean,
                mentions_json,
                evidence_ref,
                ts,
                kind,
            ],
        )?;
        if kind == "worklog" {
            c.execute(
                "UPDATE tasks
                    SET last_heartbeat = ?1,
                        last_progress_at = ?1,
                        updated_at = ?1
                  WHERE task_id = ?2
                    AND status IN ('running', 'verifying')",
                rusqlite::params![ts, task_id],
            )?;
        }
        c.execute(
            "UPDATE tasks
                SET last_progress_at = ?1
              WHERE task_id = ?2",
            rusqlite::params![ts, task_id],
        )?;
        Ok(())
    })?;

    Ok(json!({
        "comment_id": comment_id,
        "task_id": task_id,
        "author": author_clean,
        "body": body_clean,
        "mentions": mentions_list,
        "evidence_ref": evidence_ref,
        "created_at": ts,
        "entry_kind": kind,
        "delivered_at": Value::Null,
        "delivered_to": Value::Null,
        "read_at": Value::Null,
        "read_by": Value::Null,
        "delivery_status": "pending",
    }))
}

/// Canonical delivery state for a `task_comments` row (`pending` -> `delivered` -> `read`).
pub fn comment_delivery_status(delivered_at: Option<i64>, read_at: Option<i64>) -> &'static str {
    if read_at.is_some() {
        "read"
    } else if delivered_at.is_some() {
        "delivered"
    } else {
        "pending"
    }
}

/// Atomically claim and mark undelivered direct notes on `task_id` for delivery to
/// `recipient_host_id` (intended to be attached to a heartbeat response).
///
/// Eligible rows are non-`worklog` entries (`comment`, `decision`, `blocker`) that have not
/// yet been delivered and were not authored by `recipient_host_id` itself (to prevent echo).
/// Notes are returned in FIFO order (`created_at ASC, comment_id ASC`), capped at `1..=50`.
pub fn deliver_pending_task_notes(
    conn: &Connection,
    task_id: &str,
    recipient_host_id: &str,
    limit: usize,
) -> Result<Vec<Value>, DbError> {
    let task_clean = task_id.trim();
    let recipient_clean = recipient_host_id.trim();
    if task_clean.is_empty() || recipient_clean.is_empty() {
        return Ok(Vec::new());
    }
    let cap = limit.clamp(1, 50) as i64;
    let ts = now_ms();

    with_transaction(conn, |c| {
        let rows = query_maps(
            c,
            "SELECT comment_id, task_id, author, body, mentions, evidence_ref,
                    created_at, entry_kind, delivered_at, delivered_to, read_at, read_by
               FROM task_comments
              WHERE task_id = ?1
                AND delivered_at IS NULL
                AND entry_kind != 'worklog'
                AND lower(trim(author)) != lower(trim(?2))
              ORDER BY created_at ASC, comment_id ASC
              LIMIT ?3",
            &[
                SqlValue::Text(task_clean.to_string()),
                SqlValue::Text(recipient_clean.to_string()),
                SqlValue::Integer(cap),
            ],
        )?;

        let mut delivered = Vec::with_capacity(rows.len());
        for mut row in rows {
            let Some(comment_id) = map_str(&row, "comment_id").map(str::to_string) else {
                continue;
            };
            let updated = c.execute(
                "UPDATE task_comments
                    SET delivered_at = ?1,
                        delivered_to = ?2
                  WHERE comment_id = ?3
                    AND delivered_at IS NULL",
                rusqlite::params![ts, recipient_clean, comment_id],
            )?;
            if updated == 0 {
                continue;
            }
            let mentions = parse_json_str(row.get("mentions"), Value::Array(Vec::new()));
            let read_at = map_i64(&row, "read_at");
            row.insert("mentions".into(), mentions);
            row.insert("delivered_at".into(), Value::from(ts));
            row.insert("delivered_to".into(), Value::from(recipient_clean));
            row.insert(
                "delivery_status".into(),
                Value::from(comment_delivery_status(Some(ts), read_at)),
            );
            delivered.push(Value::Object(row));
        }
        Ok(delivered)
    })
}

/// Mark one or more task notes as read by `reader_host_id`.
///
/// Preserves monotonicity: existing `delivered_at` / `read_at` timestamps are never overwritten,
/// and acknowledging an undelivered note also stamps `delivered_at` so `read` always implies
/// `delivered`.
pub fn ack_task_notes(
    conn: &Connection,
    task_id: &str,
    reader_host_id: &str,
    comment_ids: &[String],
) -> Result<Vec<Value>, DbError> {
    let task_clean = task_id.trim();
    let reader_clean = reader_host_id.trim();
    if task_clean.is_empty() {
        return Err(DbError::Validation("task_id is required.".to_string()));
    }
    if reader_clean.is_empty() {
        return Err(DbError::Validation("reader_host_id is required.".to_string()));
    }
    let task_exists = query_one_map(
        conn,
        "SELECT 1 AS x FROM tasks WHERE task_id = ?1",
        &[SqlValue::Text(task_clean.to_string())],
    )?;
    if task_exists.is_none() {
        return Err(DbError::NotFound(format!("Task not found: {task_clean}")));
    }

    let cleaned_ids: Vec<String> = comment_ids
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if cleaned_ids.is_empty() {
        return Ok(Vec::new());
    }

    let ts = now_ms();
    with_transaction(conn, |c| {
        let mut results = Vec::new();
        for cid in &cleaned_ids {
            let changed = c.execute(
                "UPDATE task_comments
                    SET delivered_at = COALESCE(delivered_at, ?1),
                        delivered_to = COALESCE(delivered_to, ?2),
                        read_at      = COALESCE(read_at, ?1),
                        read_by      = COALESCE(read_by, ?2)
                  WHERE task_id = ?3
                    AND comment_id = ?4",
                rusqlite::params![ts, reader_clean, task_clean, cid],
            )?;
            if changed == 0 {
                continue;
            }
            if let Some(row) = query_one_map(
                c,
                "SELECT comment_id, task_id, delivered_at, delivered_to, read_at, read_by
                   FROM task_comments
                  WHERE task_id = ?1 AND comment_id = ?2",
                &[
                    SqlValue::Text(task_clean.to_string()),
                    SqlValue::Text(cid.clone()),
                ],
            )? {
                let delivered_at = map_i64(&row, "delivered_at");
                let read_at = map_i64(&row, "read_at");
                results.push(json!({
                    "comment_id": row.get("comment_id").cloned().unwrap_or(Value::Null),
                    "task_id": row.get("task_id").cloned().unwrap_or(Value::Null),
                    "delivered_at": delivered_at,
                    "delivered_to": row.get("delivered_to").cloned().unwrap_or(Value::Null),
                    "read_at": read_at,
                    "read_by": row.get("read_by").cloned().unwrap_or(Value::Null),
                    "delivery_status": comment_delivery_status(delivered_at, read_at),
                }));
            }
        }
        Ok(results)
    })
}

fn format_blocked_subtitle(
    block_reason: Option<&str>,
    assignee: &str,
    attempt: i64,
    reworks: i64,
) -> String {
    let base = format!("담당: {assignee} · attempt {attempt} · reworks {reworks}");
    let Some(reason) = block_reason.map(str::trim).filter(|s| !s.is_empty()) else {
        return base;
    };
    let single_line = reason.lines().next().unwrap_or(reason).trim();
    let preview: String = if single_line.chars().count() > 120 {
        let mut s: String = single_line.chars().take(120).collect();
        s.push('…');
        s
    } else {
        single_line.to_string()
    };
    format!("{preview} · {base}")
}

fn resolve_inbox_assignee<'a>(row: &'a Map<String, Value>) -> &'a str {
    let person_id = map_str(row, "assignee_person_id")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if map_str(row, "assignee_kind") == Some("human") || person_id.is_some() {
        return match person_id {
            Some(OWNER_PERSON_ID) => OWNER_DISPLAY_NAME,
            Some(pid) => map_str(row, "assignee_person_name")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(pid),
            None => "미배정",
        };
    }
    map_str(row, "assignee_name")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("미배정")
}

/// Duration after which an unstarted agent-assigned task on a silent/never-seen
/// device is surfaced in the inbox as `stalled_assignment`.
pub const STALLED_ASSIGNMENT_MS: i64 = 60 * 60 * 1000;

pub fn list_inbox(conn: &Connection, project_id: Option<&str>) -> Result<Vec<Value>, DbError> {
    list_inbox_at(conn, project_id, now_ms())
}

pub fn list_inbox_at(
    conn: &Connection,
    project_id: Option<&str>,
    now: i64,
) -> Result<Vec<Value>, DbError> {
    let mut items: Vec<Value> = Vec::new();
    let params: Vec<SqlValue> = match project_id.filter(|s| !s.is_empty()) {
        Some(pid) => vec![SqlValue::Text(pid.to_string())],
        None => Vec::new(),
    };
    let proj_filter_a = if params.is_empty() { "" } else { "AND a.project_id = ?" };
    let proj_filter_th = if params.is_empty() { "" } else { "AND th.project_id = ?" };
    let proj_filter_t = if params.is_empty() { "" } else { "AND t.project_id = ?" };

    let id_to_name = load_area_name_map(conn)?;

    // 1. area_approval
    let area_rows = query_maps(
        conn,
        &format!("SELECT a.* FROM areas a WHERE a.approved_by IS NULL {proj_filter_a}"),
        &params,
    )?;
    for a in area_rows {
        let globs_val = parse_json_str(a.get("scope_globs"), Value::Array(Vec::new()));
        let globs_joined = match &globs_val {
            Value::Array(arr) => arr
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            _ => String::new(),
        };
        let aid = map_str(&a, "area_id").unwrap_or("");
        let name = map_str(&a, "name").unwrap_or("");
        let branch = map_str(&a, "branch").unwrap_or("");
        let branch_mode = map_str(&a, "branch_mode").unwrap_or("");
        items.push(json!({
            "id": format!("inbox-area-{aid}"),
            "kind": "area_approval",
            "severity": "warn",
            "title": format!("영역 승인 대기: {name} ({branch})"),
            "subtitle": format!("scope: {globs_joined} · mode: {branch_mode}"),
            "ref_id": aid,
            "area_id": aid,
            "area_name": name,
            "created_at": a.get("created_at").cloned().unwrap_or(Value::Null),
            "meta": {
                "branch": branch,
                "branch_mode": branch_mode,
                "scope_globs": globs_val,
                "milestone_id": Value::Null,
                "milestone_title": Value::Null,
                "affected_areas": [name],
                "task_id": Value::Null,
                "task_title": Value::Null,
                "pr_number": Value::Null,
            },
        }));
    }

    // Load blocked tasks first so linked `blocker` threads and any duplicate task/PR
    // entries collapse into one canonical `blocked_task` inbox item per task.
    let blk_rows = query_maps(
        conn,
        &format!(
            "SELECT t.*,
                    a.name AS area_name,
                    m.display_name AS assignee_name,
                    hp.display_name AS assignee_person_name,
                    ms.title AS milestone_title
             FROM tasks t
             LEFT JOIN areas a ON a.area_id = t.area_id
             LEFT JOIN members m ON m.peer_id = t.assignee_id
             LEFT JOIN people hp ON hp.person_id = t.assignee_person_id
             LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
             WHERE t.status = 'blocked' {proj_filter_t}"
        ),
        &params,
    )?;
    let blocked_task_ids: HashSet<String> = blk_rows
        .iter()
        .filter_map(|t| map_str(t, "task_id").filter(|s| !s.is_empty()).map(str::to_string))
        .collect();
    let blocked_id_list: Vec<String> = blocked_task_ids.iter().cloned().collect();
    let block_reasons = load_block_reasons(conn, &blocked_id_list)?;
    let mut linked_blocker_threads: HashMap<String, Vec<String>> = HashMap::new();
    let mut critical_blocker_tasks: HashSet<String> = HashSet::new();

    // 2. thread (needs_human)
    let th_rows = query_maps(
        conn,
        &format!(
            "SELECT th.*,
                    a.name AS area_name,
                    ms.title AS milestone_title,
                    t.title AS task_title,
                    t.pr_number AS task_pr_number,
                    t.milestone_id AS task_milestone_id,
                    (SELECT COUNT(*) FROM thread_comments tc WHERE tc.thread_id = th.thread_id) AS comment_count
             FROM threads th
             LEFT JOIN areas a ON a.area_id = th.area_id
             LEFT JOIN tasks t ON t.task_id = th.task_id
             LEFT JOIN milestones ms ON ms.milestone_id = COALESCE(th.milestone_id, t.milestone_id)
             WHERE th.status = 'needs_human'
               AND COALESCE(th.waiting_on, '') != 'external' {proj_filter_th}
             ORDER BY COALESCE(th.updated_at, th.created_at) DESC, th.thread_id DESC"
        ),
        &params,
    )?;
    for th in th_rows {
        let tid = map_str(&th, "thread_id").unwrap_or("");
        let kind = map_str(&th, "kind").unwrap_or("");
        let severity = map_str(&th, "severity").filter(|s| !s.is_empty()).unwrap_or("warn");
        let created_by = map_str(&th, "created_by").unwrap_or("");
        if kind == "blocker" && created_by == "teamd" {
            if let Some(task_id) = map_str(&th, "task_id").filter(|s| blocked_task_ids.contains(*s)) {
                if !tid.is_empty() {
                    linked_blocker_threads
                        .entry(task_id.to_string())
                        .or_default()
                        .push(tid.to_string());
                }
                if severity == "critical" {
                    critical_blocker_tasks.insert(task_id.to_string());
                }
                continue;
            }
        }
        let related = parse_json_str(th.get("related_areas"), Value::Array(Vec::new()));
        let related_names: Vec<String> = match &related {
            Value::Array(arr) => arr
                .iter()
                .filter_map(|v| v.as_str())
                .map(|aid| id_to_name.get(aid).cloned().unwrap_or_else(|| aid.to_string()))
                .collect(),
            _ => Vec::new(),
        };
        let affected_areas: Vec<String> = if !related_names.is_empty() {
            related_names
        } else if let Some(aname) = map_str(&th, "area_name").filter(|s| !s.is_empty()) {
            vec![aname.to_string()]
        } else {
            Vec::new()
        };
        let comment_count = map_i64(&th, "comment_count").unwrap_or(0);
        let area_name = map_str(&th, "area_name").filter(|s| !s.is_empty()).unwrap_or("공용");
        let created_at = map_i64(&th, "updated_at").or_else(|| map_i64(&th, "created_at"));
        let eff_ms_id = match th.get("milestone_id") {
            Some(v) if !v.is_null() => v.clone(),
            _ => th.get("task_milestone_id").cloned().unwrap_or(Value::Null),
        };
        items.push(json!({
            "id": format!("inbox-thread-{tid}"),
            "kind": "thread",
            "severity": severity,
            "title": map_str(&th, "title").unwrap_or(""),
            "subtitle": format!("{kind} · 코멘트 {comment_count}건 · 작성: {created_by}"),
            "ref_id": tid,
            "area_id": th.get("area_id").cloned().unwrap_or(Value::Null),
            "area_name": area_name,
            "created_at": created_at,
            "meta": {
                "thread_kind": kind,
                "milestone_id": eff_ms_id,
                "milestone_title": th.get("milestone_title").cloned().unwrap_or(Value::Null),
                "affected_areas": affected_areas,
                "task_id": th.get("task_id").cloned().unwrap_or(Value::Null),
                "task_title": th.get("task_title").cloned().unwrap_or(Value::Null),
                "pr_number": th.get("task_pr_number").cloned().unwrap_or(Value::Null),
                "comment_count": comment_count,
            },
        }));
    }

    // 3. blocked_task
    for t in blk_rows {
        let prio = map_str(&t, "priority").unwrap_or("P1");
        let tid = map_str(&t, "task_id").unwrap_or("");
        let sev = if prio == "P0" || critical_blocker_tasks.contains(tid) {
            "critical"
        } else {
            "warn"
        };
        let aid = map_str(&t, "area_id").unwrap_or("");
        let area_label = map_str(&t, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
        let title = map_str(&t, "title").unwrap_or("");
        let assignee = resolve_inbox_assignee(&t);
        let attempt = map_i64(&t, "attempt").unwrap_or(0);
        let reworks = map_i64(&t, "reworks").unwrap_or(0);
        let created_at = map_i64(&t, "updated_at").or_else(|| map_i64(&t, "created_at"));
        let affected = if area_label.is_empty() {
            Vec::new()
        } else {
            vec![area_label]
        };
        let block_reason = block_reasons.get(tid).cloned();
        let linked_threads = linked_blocker_threads.remove(tid).unwrap_or_default();
        let primary_thread_id = linked_threads.first().cloned();
        let subtitle = format_blocked_subtitle(block_reason.as_deref(), assignee, attempt, reworks);
        items.push(json!({
            "id": format!("inbox-blocked-{tid}"),
            "kind": "blocked_task",
            "severity": sev,
            "title": format!("[{prio}] 막힘: {title}"),
            "subtitle": subtitle,
            "ref_id": tid,
            "area_id": aid,
            "area_name": area_label,
            "created_at": created_at,
            "task_id": tid,
            "thread_id": primary_thread_id,
            "linked_thread_ids": linked_threads,
            "block_reason": block_reason,
            "meta": {
                "priority": prio,
                "attempt": attempt,
                "reworks": reworks,
                "milestone_id": t.get("milestone_id").cloned().unwrap_or(Value::Null),
                "milestone_title": t.get("milestone_title").cloned().unwrap_or(Value::Null),
                "affected_areas": affected,
                "task_id": tid,
                "task_title": title,
                "thread_id": primary_thread_id,
                "linked_thread_ids": linked_threads,
                "block_reason": block_reason,
                "pr_number": t.get("pr_number").cloned().unwrap_or(Value::Null),
            },
        }));
    }

    // 4. merge_pr (verified tasks awaiting their merge, or a person when there is no PR)
    let ver_rows = query_maps(
        conn,
        &format!(
            "SELECT t.*,
                    a.name AS area_name,
                    m.display_name AS assignee_name,
                    hp.display_name AS assignee_person_name,
                    ms.title AS milestone_title
             FROM tasks t
             LEFT JOIN areas a ON a.area_id = t.area_id
             LEFT JOIN members m ON m.peer_id = t.assignee_id
             LEFT JOIN people hp ON hp.person_id = t.assignee_person_id
             LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
             WHERE t.status = 'verified' {proj_filter_t}"
        ),
        &params,
    )?;
    let cutoff_24h = now - 24 * 3600 * 1000;
    for t in ver_rows {
        let updated_or_created = map_i64(&t, "updated_at")
            .or_else(|| map_i64(&t, "created_at"))
            .unwrap_or(0);
        let sla_breached = updated_or_created < cutoff_24h;
        let pr = map_i64(&t, "pr_number").filter(|&pr| pr != 0);
        let tid = map_str(&t, "task_id").unwrap_or("");
        if blocked_task_ids.contains(tid) {
            continue;
        }
        let aid = map_str(&t, "area_id").unwrap_or("");
        let area_label = map_str(&t, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
        let title = map_str(&t, "title").unwrap_or("");
        let assignee = resolve_inbox_assignee(&t);
        let affected = if area_label.is_empty() {
            Vec::new()
        } else {
            vec![area_label]
        };
        items.push(json!({
            "id": format!("inbox-merge-{tid}"),
            "kind": "merge_pr",
            "severity": if sla_breached { "warn" } else { "info" },
            "title": match pr {
                Some(pr) => format!("머지 승인 대기: {title} (PR #{pr})"),
                None => format!("완료 확인 대기: {title} (연결된 PR 없음)"),
            },
            "subtitle": format!("영역: {area_label} · 담당: {assignee}"),
            "ref_id": tid,
            "area_id": aid,
            "area_name": area_label,
            "created_at": updated_or_created,
            "meta": {
                "milestone_id": t.get("milestone_id").cloned().unwrap_or(Value::Null),
                "milestone_title": t.get("milestone_title").cloned().unwrap_or(Value::Null),
                "affected_areas": affected,
                "task_id": tid,
                "task_title": title,
                "pr_number": t.get("pr_number").cloned().unwrap_or(Value::Null),
                "branch": t.get("branch").cloned().unwrap_or(Value::Null),
                "sla_breached": sla_breached,
            },
        }));
    }

    // 5. member_check (verifying tasks carrying evidence from an invited member device,
    // or marked done by an invited member via /me web "다 했어요")
    const HAS_MEMBER_CHECK_EVIDENCE_SQL: &str = "EXISTS (
        SELECT 1 FROM evidence e
        JOIN devices d ON d.host_id = e.reporter_host_id
        WHERE e.task_id = t.task_id
          AND e.reject_reason = 'member_check_pending'
          AND d.person_id IS NOT NULL
    )";
    const LATEST_VERIFYING_IS_ME_WEB_SQL: &str = "COALESCE((
        SELECT json_extract(ta.detail, '$.via')
        FROM task_audit ta
        WHERE ta.task_id = t.task_id
          AND ta.event = 'transition'
          AND json_extract(ta.detail, '$.to') = 'verifying'
        ORDER BY ta.seq DESC
        LIMIT 1
    ), '') = 'me_web'";

    let member_check_rows = query_maps(
        conn,
        &format!(
            "SELECT t.*,
                    a.name AS area_name,
                    m.display_name AS assignee_name,
                    hp.display_name AS assignee_person_name,
                    ms.title AS milestone_title,
                    CASE WHEN {HAS_MEMBER_CHECK_EVIDENCE_SQL} THEN 1 ELSE 0 END AS has_member_evidence,
                    (
                        SELECT p.display_name
                        FROM task_audit ta
                        JOIN people p ON p.person_id = json_extract(ta.detail, '$.person_id')
                        WHERE ta.task_id = t.task_id
                          AND ta.event = 'transition'
                          AND json_extract(ta.detail, '$.to') = 'verifying'
                        ORDER BY ta.seq DESC
                        LIMIT 1
                    ) AS me_web_person_name
             FROM tasks t
             LEFT JOIN areas a ON a.area_id = t.area_id
             LEFT JOIN members m ON m.peer_id = t.assignee_id
             LEFT JOIN people hp ON hp.person_id = t.assignee_person_id
             LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
             WHERE t.status = 'verifying'
               AND ({HAS_MEMBER_CHECK_EVIDENCE_SQL} OR {LATEST_VERIFYING_IS_ME_WEB_SQL}) {proj_filter_t}",
        ),
        &params,
    )?;
    for t in member_check_rows {
        let tid = map_str(&t, "task_id").unwrap_or("");
        if blocked_task_ids.contains(tid) {
            continue;
        }
        let aid = map_str(&t, "area_id").unwrap_or("");
        let area_label = map_str(&t, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
        let title = map_str(&t, "title").unwrap_or("");
        let assignee = resolve_inbox_assignee(&t);
        let has_member_evidence = map_i64(&t, "has_member_evidence").unwrap_or(0) != 0;
        let member_name = map_str(&t, "me_web_person_name")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                if assignee != "미배정" && !assignee.trim().is_empty() {
                    Some(assignee)
                } else {
                    None
                }
            })
            .unwrap_or("팀원");
        let subtitle = if has_member_evidence {
            format!("영역: {area_label} · 담당: {assignee} · 주인 컴퓨터의 검증 또는 확인이 필요합니다")
        } else {
            format!("영역: {area_label} · 담당: {assignee} · {member_name}님이 다 했대요")
        };
        let mut meta = json!({
            "milestone_id": t.get("milestone_id").cloned().unwrap_or(Value::Null),
            "milestone_title": t.get("milestone_title").cloned().unwrap_or(Value::Null),
            "affected_areas": if area_label.is_empty() { Vec::new() } else { vec![area_label] },
            "task_id": tid,
            "task_title": title,
            "pr_number": t.get("pr_number").cloned().unwrap_or(Value::Null),
            "branch": t.get("branch").cloned().unwrap_or(Value::Null),
        });
        if !has_member_evidence {
            if let Some(mobj) = meta.as_object_mut() {
                mobj.insert("me_done".into(), Value::Bool(true));
                mobj.insert("member_name".into(), Value::String(member_name.to_string()));
            }
        }
        items.push(json!({
            "id": format!("inbox-member-check-{tid}"),
            "kind": "member_check",
            "severity": "warn",
            "title": format!("팀원 검증 확인 대기: {title}"),
            "subtitle": subtitle,
            "ref_id": tid,
            "area_id": aid,
            "area_name": area_label,
            "created_at": map_i64(&t, "updated_at").or_else(|| map_i64(&t, "created_at")),
            "meta": meta,
        }));
    }

    // 6. task_proposal (unapproved tasks proposed by invited people)
    let proposal_rows = query_maps(
        conn,
        &format!(
            "SELECT t.*,
                    a.name AS area_name,
                    p.display_name AS proposer_name,
                    ms.title AS milestone_title
             FROM tasks t
             LEFT JOIN areas a ON a.area_id = t.area_id
             LEFT JOIN people p ON p.person_id = t.proposed_by_person_id
             LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
             WHERE t.proposed_by_person_id IS NOT NULL
               AND t.approved_at IS NULL
               AND t.status NOT IN ('done', 'cancelled', 'human_closed') {proj_filter_t}",
        ),
        &params,
    )?;
    for t in proposal_rows {
        let tid = map_str(&t, "task_id").unwrap_or("");
        if blocked_task_ids.contains(tid) {
            continue;
        }
        let aid = map_str(&t, "area_id").unwrap_or("");
        let area_label = map_str(&t, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
        let title = map_str(&t, "title").unwrap_or("");
        let proposer = map_str(&t, "proposer_name")
            .filter(|s| !s.is_empty())
            .unwrap_or("팀원");
        items.push(json!({
            "id": format!("inbox-proposal-{tid}"),
            "kind": "task_proposal",
            "severity": "info",
            "title": format!("작업 제안 승인 대기: {title}"),
            "subtitle": format!("제안: {proposer} · 영역: {area_label}"),
            "ref_id": tid,
            "area_id": aid,
            "area_name": area_label,
            "created_at": map_i64(&t, "created_at"),
            "meta": {
                "milestone_id": t.get("milestone_id").cloned().unwrap_or(Value::Null),
                "milestone_title": t.get("milestone_title").cloned().unwrap_or(Value::Null),
                "affected_areas": if area_label.is_empty() { Vec::new() } else { vec![area_label] },
                "task_id": tid,
                "task_title": title,
                "proposed_by_person_id": t.get("proposed_by_person_id").cloned().unwrap_or(Value::Null),
            },
        }));
    }

    // 7. check_task (finished work whose check is overdue, excluding member_check items)
    let overdue_rows = query_maps(
        conn,
        &format!(
            "SELECT t.*,
                    a.name AS area_name,
                    m.display_name AS assignee_name,
                    hp.display_name AS assignee_person_name,
                    ms.title AS milestone_title
             FROM tasks t
             LEFT JOIN areas a ON a.area_id = t.area_id
             LEFT JOIN members m ON m.peer_id = t.assignee_id
             LEFT JOIN people hp ON hp.person_id = t.assignee_person_id
             LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
             WHERE t.status = 'verifying'
               AND NOT ({HAS_MEMBER_CHECK_EVIDENCE_SQL} OR {LATEST_VERIFYING_IS_ME_WEB_SQL})
               AND COALESCE(t.lease_until, t.updated_at + {TTL_VERIFYING_MS}) <= {now} {proj_filter_t}",
            now = now,
        ),
        &params,
    )?;
    for t in overdue_rows {
        let tid = map_str(&t, "task_id").unwrap_or("");
        if blocked_task_ids.contains(tid) {
            continue;
        }
        let aid = map_str(&t, "area_id").unwrap_or("");
        let area_label = map_str(&t, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
        let title = map_str(&t, "title").unwrap_or("");
        let assignee = resolve_inbox_assignee(&t);
        items.push(json!({
            "id": format!("inbox-check-{tid}"),
            "kind": "check_task",
            "severity": "warn",
            "title": format!("검증 기다림: {title}"),
            "subtitle": format!("영역: {area_label} · 담당: {assignee} · 다른 에이전트의 검증이 필요합니다"),
            "ref_id": tid,
            "area_id": aid,
            "area_name": area_label,
            "created_at": map_i64(&t, "updated_at").or_else(|| map_i64(&t, "created_at")),
            "meta": {
                "milestone_id": t.get("milestone_id").cloned().unwrap_or(Value::Null),
                "milestone_title": t.get("milestone_title").cloned().unwrap_or(Value::Null),
                "affected_areas": if area_label.is_empty() { Vec::new() } else { vec![area_label] },
                "task_id": tid,
                "task_title": title,
                "pr_number": t.get("pr_number").cloned().unwrap_or(Value::Null),
                "branch": t.get("branch").cloned().unwrap_or(Value::Null),
            },
        }));
    }

    // 8. stalled_assignment (queued/requeued agent task on silent/never device for >= 60 min)
    let stalled_rows = query_maps(
        conn,
        &format!(
            "SELECT t.*,
                    a.name AS area_name,
                    m.display_name AS member_name,
                    d.host_id AS assignee_device_host_id,
                    d.display_name AS assignee_device_name,
                    d.status AS assignee_device_status,
                    d.last_seen_at AS assignee_device_last_seen_at,
                    ms.title AS milestone_title,
                    (
                        SELECT MAX(ta.at) FROM task_audit ta
                        WHERE ta.task_id = t.task_id
                          AND (
                              ta.event IN ('assigned', 'dispatched')
                              OR (
                                  ta.event IN ('created', 'updated', 'transition')
                                  AND json_extract(ta.detail, '$.assignee_id') IS NOT NULL
                                  AND TRIM(CAST(json_extract(ta.detail, '$.assignee_id') AS TEXT)) != ''
                              )
                          )
                    ) AS assigned_at_audit
             FROM tasks t
             LEFT JOIN areas a ON a.area_id = t.area_id
             LEFT JOIN members m ON m.peer_id = t.assignee_id
             LEFT JOIN devices d ON d.host_id = COALESCE(m.host_id, t.assignee_id)
             LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
             WHERE t.status IN ('queued', 'requeued')
               AND t.assignee_id IS NOT NULL
               AND TRIM(t.assignee_id) != ''
               AND COALESCE(t.assignee_kind, 'agent') != 'human'
               AND (t.assignee_person_id IS NULL OR TRIM(t.assignee_person_id) = '')
               AND (t.proposed_by_person_id IS NULL OR t.approved_at IS NOT NULL)
               {proj_filter_t}"
        ),
        &params,
    )?;
    if !stalled_rows.is_empty() {
        let mut status_by_task: HashMap<String, String> = HashMap::new();
        for srow in query_maps(conn, "SELECT task_id, status FROM tasks", &[])? {
            if let (Some(k), Some(v)) = (map_str(&srow, "task_id"), map_str(&srow, "status")) {
                status_by_task.insert(k.to_string(), v.to_string());
            }
        }
        let mut seen_stalled_ids: HashSet<String> = HashSet::new();
        for t in stalled_rows {
            let tid = map_str(&t, "task_id").unwrap_or("");
            if tid.is_empty()
                || blocked_task_ids.contains(tid)
                || !seen_stalled_ids.insert(tid.to_string())
            {
                continue;
            }
            if map_str(&t, "assignee_device_host_id").is_none() {
                continue;
            }
            let dev_status = map_str(&t, "assignee_device_status").unwrap_or("");
            let dev_last_seen = map_i64(&t, "assignee_device_last_seen_at");
            let pres = compute_device_presence(dev_status, dev_last_seen, now);
            if pres.presence != "silent" && pres.presence != "never" {
                continue;
            }
            let deps = parse_json_str(t.get("depends_on"), Value::Array(Vec::new()));
            let blocked_by_dep = deps.as_array().is_some_and(|arr| {
                arr.iter().filter_map(Value::as_str).any(|dep_id| {
                    let dep_id = dep_id.trim();
                    !dep_id.is_empty()
                        && !status_by_task
                            .get(dep_id)
                            .is_some_and(|st| PROGRESS_DONE_STATUSES.contains(&st.as_str()))
                })
            });
            if blocked_by_dep {
                continue;
            }
            let assigned_at = map_i64(&t, "assigned_at_audit")
                .or_else(|| map_i64(&t, "updated_at"))
                .or_else(|| map_i64(&t, "created_at"))
                .unwrap_or(0);
            let last_seen_effective = dev_last_seen.filter(|&v| v > 0).unwrap_or(0);
            let reference_ts = assigned_at.max(last_seen_effective);
            if reference_ts <= 0 {
                continue;
            }
            let elapsed_ms = now.saturating_sub(reference_ts);
            if elapsed_ms < STALLED_ASSIGNMENT_MS {
                continue;
            }
            let wait_minutes = elapsed_ms / 60_000;
            let assignee_id = map_str(&t, "assignee_id").unwrap_or("");
            let assignee_name = map_str(&t, "member_name")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    map_str(&t, "assignee_device_name")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or(assignee_id);
            let aid = map_str(&t, "area_id").unwrap_or("");
            let area_label = map_str(&t, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
            let title = map_str(&t, "title").unwrap_or("");
            items.push(json!({
                "id": format!("inbox-stalled-{tid}"),
                "kind": "stalled_assignment",
                "severity": "warn",
                "title": format!("{assignee_name}에게 맡긴 할일이 시작되지 않았어요"),
                "subtitle": format!("{title} · 영역: {area_label} · {wait_minutes}분째 대기"),
                "ref_id": tid,
                "area_id": aid,
                "area_name": area_label,
                "created_at": reference_ts,
                "task_id": tid,
                "meta": {
                    "milestone_id": t.get("milestone_id").cloned().unwrap_or(Value::Null),
                    "milestone_title": t.get("milestone_title").cloned().unwrap_or(Value::Null),
                    "affected_areas": if area_label.is_empty() { Vec::new() } else { vec![area_label] },
                    "task_id": tid,
                    "task_title": title,
                    "assignee_id": assignee_id,
                    "assignee_name": assignee_name,
                    "device_presence": pres.presence,
                    "wait_minutes": wait_minutes,
                    "pr_number": t.get("pr_number").cloned().unwrap_or(Value::Null),
                    "branch": t.get("branch").cloned().unwrap_or(Value::Null),
                },
            }));
        }
    }

    // 8b. no_progress (active agent task with no progress >= NO_PROGRESS_INBOX_MS, default 120m)
    let no_progress_threshold_ms = no_progress_inbox_ms();
    let stuck_placeholders = STUCK_ELIGIBLE_TASK_STATUSES
        .iter()
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let no_progress_rows = query_maps(
        conn,
        &format!(
            "SELECT t.*,
                    a.name AS area_name,
                    m.display_name AS assignee_name,
                    hp.display_name AS assignee_person_name,
                    ms.title AS milestone_title
             FROM tasks t
             LEFT JOIN areas a ON a.area_id = t.area_id
             LEFT JOIN members m ON m.peer_id = t.assignee_id
             LEFT JOIN people hp ON hp.person_id = t.assignee_person_id
             LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
             WHERE t.status IN ({stuck_placeholders})
               AND COALESCE(t.assignee_kind, 'agent') != 'human'
               AND (t.assignee_person_id IS NULL OR TRIM(t.assignee_person_id) = '')
               AND (t.proposed_by_person_id IS NULL OR t.approved_at IS NOT NULL)
               {proj_filter_t}"
        ),
        &params,
    )?;
    for t in no_progress_rows {
        let tid = map_str(&t, "task_id").unwrap_or("");
        if tid.is_empty() || blocked_task_ids.contains(tid) {
            continue;
        }
        let ref_ts = map_i64(&t, "last_progress_at")
            .or_else(|| map_i64(&t, "created_at"))
            .unwrap_or(0);
        if ref_ts <= 0 {
            continue;
        }
        let elapsed_ms = now.saturating_sub(ref_ts).max(0);
        if elapsed_ms < no_progress_threshold_ms {
            continue;
        }
        let no_progress_minutes = elapsed_ms / 60_000;
        let aid = map_str(&t, "area_id").unwrap_or("");
        let area_label = map_str(&t, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
        let title = map_str(&t, "title").unwrap_or("");
        let assignee = resolve_inbox_assignee(&t);
        let affected = if area_label.is_empty() {
            Vec::new()
        } else {
            vec![area_label]
        };
        items.push(json!({
            "id": format!("inbox-no-progress-{tid}"),
            "kind": "no_progress",
            "severity": "warn",
            "title": format!("{no_progress_minutes}분째 소식 없음: {title}"),
            "subtitle": format!("영역: {area_label} · 담당: {assignee} · {no_progress_minutes}분째 소식 없음"),
            "ref_id": tid,
            "area_id": aid,
            "area_name": area_label,
            "created_at": ref_ts,
            "task_id": tid,
            "meta": {
                "milestone_id": t.get("milestone_id").cloned().unwrap_or(Value::Null),
                "milestone_title": t.get("milestone_title").cloned().unwrap_or(Value::Null),
                "affected_areas": affected,
                "task_id": tid,
                "task_title": title,
                "no_progress_minutes": no_progress_minutes,
                "last_progress_at": ref_ts,
                "actions": ["ask", "reassign"],
                "pr_number": t.get("pr_number").cloned().unwrap_or(Value::Null),
                "branch": t.get("branch").cloned().unwrap_or(Value::Null),
            },
        }));
    }

    // 9. link_unconfirmed (pending evidence link confirmation while task is verifying)
    let link_unconfirmed_rows = query_maps(
        conn,
        &format!(
            "SELECT e.evidence_id,
                    e.task_id,
                    e.reporter_host_id,
                    e.target_head,
                    e.fork_id,
                    e.received_at,
                    t.title AS task_title,
                    t.area_id,
                    t.milestone_id,
                    a.name AS area_name,
                    ms.title AS milestone_title
             FROM evidence e
             JOIN tasks t ON t.task_id = e.task_id
             LEFT JOIN areas a ON a.area_id = t.area_id
             LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
             WHERE e.valid = 0
               AND e.reject_reason = 'link_unconfirmed'
               AND t.status = 'verifying' {proj_filter_t}
             ORDER BY e.received_at DESC, e.evidence_id DESC"
        ),
        &params,
    )?;
    let mut seen_link_unconfirmed: HashSet<(String, String)> = HashSet::new();
    let mut link_unconfirmed_task_ids: HashSet<String> = HashSet::new();
    for row in link_unconfirmed_rows {
        let eid = map_str(&row, "evidence_id").unwrap_or("");
        let tid = map_str(&row, "task_id").unwrap_or("");
        let fork_id = map_str(&row, "fork_id").unwrap_or("").trim();
        if !seen_link_unconfirmed.insert((tid.to_string(), fork_id.to_string())) {
            continue;
        }
        link_unconfirmed_task_ids.insert(tid.to_string());
        let aid = map_str(&row, "area_id").unwrap_or("");
        let area_label = map_str(&row, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
        let task_title = map_str(&row, "task_title").unwrap_or("");
        items.push(json!({
            "id": format!("inbox-link-unconfirmed-{eid}"),
            "kind": "link_unconfirmed",
            "severity": "warn",
            "title": "통과가 왔는데 이 할일의 것인지 확실하지 않아요",
            "subtitle": format!("영역: {area_label} · {task_title}"),
            "ref_id": eid,
            "area_id": aid,
            "area_name": area_label,
            "created_at": map_i64(&row, "received_at"),
            "task_id": tid,
            "meta": {
                "task_id": tid,
                "task_title": task_title,
                "evidence_id": eid,
                "reporter_host_id": map_str(&row, "reporter_host_id").unwrap_or(""),
                "target_head": map_str(&row, "target_head").unwrap_or(""),
                "fork_id": fork_id,
                "area_label": area_label,
                "milestone_id": row.get("milestone_id").cloned().unwrap_or(Value::Null),
                "milestone_title": row.get("milestone_title").cloned().unwrap_or(Value::Null),
                "affected_areas": if area_label.is_empty() { Vec::new() } else { vec![area_label] },
            },
        }));
    }
    if !link_unconfirmed_task_ids.is_empty() {
        items.retain(|item| {
            if item.get("kind").and_then(Value::as_str) != Some("check_task") {
                return true;
            }
            let tid = item
                .get("ref_id")
                .and_then(Value::as_str)
                .or_else(|| item.pointer("/meta/task_id").and_then(Value::as_str))
                .unwrap_or("");
            !link_unconfirmed_task_ids.contains(tid)
        });
    }

    // 10. link_conflict (>=2 active/verifying tasks in the same owner scope sharing fork_id)
    let conflict_rows = query_maps(
        conn,
        "SELECT t.task_id,
                t.project_id,
                t.area_id,
                t.milestone_id,
                t.title AS task_title,
                TRIM(t.fork_id) AS fork_id,
                t.updated_at,
                t.created_at,
                a.name AS area_name,
                ms.title AS milestone_title,
                CASE
                    WHEN t.assignee_kind = 'human'
                         AND t.assignee_person_id IS NOT NULL
                         AND TRIM(t.assignee_person_id) != ''
                         AND t.assignee_person_id != 'owner'
                        THEN t.assignee_person_id
                    WHEN fd.person_id IS NOT NULL AND TRIM(fd.person_id) != ''
                        THEN fd.person_id
                    WHEN ad.person_id IS NOT NULL AND TRIM(ad.person_id) != ''
                        THEN ad.person_id
                    ELSE ''
                END AS owner_scope
         FROM tasks t
         LEFT JOIN areas a ON a.area_id = t.area_id
         LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
         LEFT JOIN members m ON m.peer_id = t.assignee_id
         LEFT JOIN devices ad ON ad.host_id = COALESCE(m.host_id, t.assignee_id)
         LEFT JOIN devices fd ON fd.host_id = t.fork_id_host
         WHERE t.status NOT IN ('verified', 'done', 'cancelled', 'human_closed')
           AND t.fork_id IS NOT NULL
           AND TRIM(t.fork_id) != ''
         ORDER BY t.updated_at DESC, t.task_id ASC",
        &[],
    )?;
    let mut conflict_groups: BTreeMap<(String, String), Vec<Map<String, Value>>> = BTreeMap::new();
    for row in conflict_rows {
        let scope = map_str(&row, "owner_scope").unwrap_or("").to_string();
        let fk = map_str(&row, "fork_id").unwrap_or("").to_string();
        if !fk.is_empty() {
            conflict_groups.entry((scope, fk)).or_default().push(row);
        }
    }
    let filter_proj = project_id.map(str::trim).filter(|s| !s.is_empty());
    for ((scope, fk), group) in conflict_groups {
        if group.len() < 2 {
            continue;
        }
        if let Some(pid) = filter_proj {
            if !group.iter().any(|r| map_str(r, "project_id") == Some(pid)) {
                continue;
            }
        }
        let mut conflicting_ids: Vec<String> = group
            .iter()
            .filter_map(|r| map_str(r, "task_id").map(str::to_string))
            .collect();
        conflicting_ids.sort();
        let primary = &group[0];
        let first_tid = conflicting_ids.first().map(String::as_str).unwrap_or("");
        let aid = map_str(primary, "area_id").unwrap_or("");
        let area_label = map_str(primary, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
        let created_at = group
            .iter()
            .filter_map(|r| map_i64(r, "updated_at").or_else(|| map_i64(r, "created_at")))
            .max();
        let scope_tag = if scope.is_empty() { "owner" } else { scope.as_str() };
        items.push(json!({
            "id": format!("inbox-link-conflict-{scope_tag}-{fk}"),
            "kind": "link_conflict",
            "severity": "warn",
            "title": "같은 fork_id가 여러 할일에 적혀 있어요",
            "subtitle": format!("fork_id: {fk} · 할일 {}개 ({})", conflicting_ids.len(), conflicting_ids.join(", ")),
            "ref_id": fk,
            "area_id": aid,
            "area_name": area_label,
            "created_at": created_at,
            "task_id": first_tid,
            "meta": {
                "task_id": first_tid,
                "fork_id": fk,
                "conflicting_task_ids": conflicting_ids,
                "milestone_id": primary.get("milestone_id").cloned().unwrap_or(Value::Null),
                "milestone_title": primary.get("milestone_title").cloned().unwrap_or(Value::Null),
                "affected_areas": if area_label.is_empty() { Vec::new() } else { vec![area_label] },
            },
        }));
    }

    items.sort_by(|a, b| {
        let sa = severity_rank(a.get("severity").and_then(|v| v.as_str()).unwrap_or(""));
        let sb = severity_rank(b.get("severity").and_then(|v| v.as_str()).unwrap_or(""));
        let ta = a.get("created_at").and_then(|v| v.as_i64()).unwrap_or(0);
        let tb = b.get("created_at").and_then(|v| v.as_i64()).unwrap_or(0);
        sa.cmp(&sb).then_with(|| tb.cmp(&ta))
    });

    Ok(items)
}

// ---------------------------------------------------------------------------
// Devices & Overview
// ---------------------------------------------------------------------------
