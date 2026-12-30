//! Area CRUD, approval, git context, and scope-glob drift helpers.

use super::*;

pub const INVALID_AREA_BRANCH_MSG: &str = "브랜치 이름에는 영어, 숫자, -, /만 쓸 수 있어요";

/// Canonical name of the auto-created catch-all default area for a project.
pub const DEFAULT_ALL_AREA_NAME: &str = "전체";

/// True when `row` represents the system default `"전체"` area (`scope_globs == ["**"]`).
pub fn is_default_all_area_map(row: &Map<String, Value>) -> bool {
    if map_str(row, "name") != Some(DEFAULT_ALL_AREA_NAME) {
        return false;
    }
    match parse_json_str(row.get("scope_globs"), Value::Array(Vec::new())) {
        Value::Array(arr) if arr.len() == 1 => {
            arr[0].as_str().map(str::trim) == Some("**")
        }
        _ => false,
    }
}

/// Insert the default approved `"전체"` area for `project_id` inside an existing transaction
/// if one does not already exist.
pub(crate) fn insert_default_all_area_if_missing(
    conn: &Connection,
    project_id: &str,
    default_branch: &str,
    ts: i64,
) -> Result<Map<String, Value>, DbError> {
    if let Some(existing) = query_one_map(
        conn,
        "SELECT * FROM areas WHERE project_id = ?1 AND name = ?2 LIMIT 1",
        &[
            SqlValue::Text(project_id.to_string()),
            SqlValue::Text(DEFAULT_ALL_AREA_NAME.to_string()),
        ],
    )? {
        return Ok(existing);
    }

    let candidate = format!("{project_id}-all");
    let area_id = if query_one_map(
        conn,
        "SELECT 1 AS x FROM areas WHERE area_id = ?1",
        &[SqlValue::Text(candidate.clone())],
    )?
    .is_some()
    {
        new_id("AREA-")
    } else {
        candidate
    };
    let branch = {
        let b = default_branch.trim();
        if b.is_empty() { "main" } else { b }
    };
    let base_commit_nullable = table_column_nullable(conn, "areas", "base_commit")?;
    let base_commit: Option<String> = if base_commit_nullable {
        None
    } else {
        Some(String::new())
    };
    let scope_json = serde_json::to_string(&vec!["**"]).unwrap_or_else(|_| "[\"**\"]".to_string());

    conn.execute(
        "INSERT INTO areas (
            area_id, project_id, name, description, scope_globs, branch, branch_mode,
            owner_host_id, base_commit, merge_order, branch_state,
            head_sha, ahead_by, behind_by, open_pr_number, ci_status,
            mergeable_state, area_violation, last_synced_at,
            approved_by, approved_at, created_at
        ) VALUES (
            ?1, ?2, ?3, '', ?4, ?5, 'direct',
            NULL, ?6, '[]', 'provisioned',
            NULL, 0, 0, NULL, NULL,
            NULL, 0, NULL,
            'system', ?7, ?7
        )",
        rusqlite::params![
            area_id,
            project_id,
            DEFAULT_ALL_AREA_NAME,
            scope_json,
            branch,
            base_commit,
            ts,
        ],
    )?;

    query_one_map(
        conn,
        "SELECT * FROM areas WHERE area_id = ?1",
        &[SqlValue::Text(area_id)],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Failed to retrieve default area for {project_id}")))
}

/// Ensure `project_id` has an approved default `"전체"` area, creating it lazily for legacy
/// projects that were created before default areas existed.
pub fn ensure_default_all_area(
    conn: &Connection,
    project_id: &str,
) -> Result<Map<String, Value>, DbError> {
    if let Some(existing) = query_one_map(
        conn,
        "SELECT * FROM areas WHERE project_id = ?1 AND name = ?2 LIMIT 1",
        &[
            SqlValue::Text(project_id.to_string()),
            SqlValue::Text(DEFAULT_ALL_AREA_NAME.to_string()),
        ],
    )? {
        return Ok(existing);
    }
    let proj = query_one_map(
        conn,
        "SELECT default_branch FROM projects WHERE project_id = ?1",
        &[SqlValue::Text(project_id.to_string())],
    )?
    .ok_or_else(|| DbError::Validation(format!("Unknown project_id: {project_id}")))?;
    let default_branch = map_str(&proj, "default_branch").unwrap_or("main").to_string();
    let ts = now_ms();
    insert_default_all_area_if_missing(conn, project_id, &default_branch, ts)
}

fn derive_area_branch(name: &str, area_id: &str, existing_branches: &HashSet<String>) -> String {
    let direct = format!("area/{name}");
    if is_safe_git_branch_ref(&direct) && !existing_branches.contains(&direct) {
        return direct;
    }
    if name.is_ascii() {
        let mut slug = String::with_capacity(name.len());
        let mut prev_sep = false;
        for ch in name.chars() {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '/') {
                slug.push(ch);
                prev_sep = false;
            } else if !prev_sep && !slug.is_empty() {
                slug.push('-');
                prev_sep = true;
            }
        }
        let slug = slug.trim_matches(|c| matches!(c, '-' | '.' | '/'));
        if !slug.is_empty() {
            let candidate = format!("area/{slug}");
            if is_safe_git_branch_ref(&candidate) && !existing_branches.contains(&candidate) {
                return candidate;
            }
        }
    }
    let fallback = format!("area/{}", area_id.to_ascii_lowercase());
    if is_safe_git_branch_ref(&fallback) && !existing_branches.contains(&fallback) {
        return fallback;
    }
    format!("area/{}", new_id("AREA-").to_ascii_lowercase())
}

fn normalize_glob(pattern: &str) -> String {
    let mut p = pattern.trim().replace('\\', "/");
    while let Some(stripped) = p.strip_prefix("./") {
        p = stripped.to_string();
    }
    let mut collapsed = String::with_capacity(p.len());
    let mut prev_slash = false;
    for ch in p.chars() {
        if ch == '/' {
            if !prev_slash {
                collapsed.push(ch);
            }
            prev_slash = true;
        } else {
            collapsed.push(ch);
            prev_slash = false;
        }
    }
    if collapsed.len() > 1 && collapsed.ends_with('/') {
        while collapsed.len() > 1 && collapsed.ends_with('/') {
            collapsed.pop();
        }
    }
    collapsed
}

fn static_prefix(pattern: &str) -> String {
    let mut idx = pattern.len();
    for ch in ['*', '?', '['] {
        if let Some(pos) = pattern.find(ch) {
            if pos < idx {
                idx = pos;
            }
        }
    }
    let mut prefix = &pattern[..idx];
    if idx < pattern.len() {
        if let Some(pos) = prefix.rfind('/') {
            prefix = &prefix[..pos];
        } else {
            prefix = "";
        }
    }
    prefix.trim_end_matches('/').to_string()
}

fn is_dir_prefix(parent: &str, child: &str) -> bool {
    if parent.is_empty() {
        return true;
    }
    child == parent || child.starts_with(&format!("{parent}/"))
}

/// Conservative static overlap check between two path glob patterns.
pub fn globs_overlap(glob_a: &str, glob_b: &str) -> bool {
    let a = normalize_glob(glob_a);
    let b = normalize_glob(glob_b);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    if matches!(a.as_str(), "*" | "**" | "**/*") || matches!(b.as_str(), "*" | "**" | "**/*") {
        return true;
    }
    let pa = static_prefix(&a);
    let pb = static_prefix(&b);
    let a_has_wild = a.contains('*') || a.contains('?') || a.contains('[');
    let b_has_wild = b.contains('*') || b.contains('?') || b.contains('[');
    if a_has_wild && is_dir_prefix(&pa, &pb) {
        return true;
    }
    if b_has_wild && is_dir_prefix(&pb, &pa) {
        return true;
    }
    false
}

pub fn list_areas(conn: &Connection, project_id: Option<&str>) -> Result<Vec<Value>, DbError> {
    let (where_sql, params) = match project_id.filter(|s| !s.is_empty()) {
        Some(pid) => ("WHERE project_id = ?", vec![SqlValue::Text(pid.to_string())]),
        None => ("", Vec::new()),
    };

    let rows = query_maps(
        conn,
        &format!("SELECT * FROM areas {where_sql} ORDER BY created_at ASC"),
        &params,
    )?;

    let mut id_to_name: HashMap<String, String> = HashMap::new();
    for r in &rows {
        if let (Some(aid), Some(name)) = (map_str(r, "area_id"), map_str(r, "name")) {
            id_to_name.insert(aid.to_string(), name.to_string());
        }
    }

    let task_where = if params.is_empty() {
        ""
    } else {
        "WHERE t.project_id = ?"
    };
    let task_rows = query_maps(
        conn,
        &format!(
            "SELECT t.task_id, t.area_id, t.title, t.branch, t.status, t.priority,
                    t.pr_number, t.assignee_id, m.display_name AS assignee_name,
                    t.proposed_by_person_id, t.approved_at
             FROM tasks t
             LEFT JOIN members m ON m.peer_id = t.assignee_id
             {task_where}
             ORDER BY t.created_at DESC"
        ),
        &params,
    )?;

    let mut sub_by_area: HashMap<String, Vec<Value>> = HashMap::new();
    let mut counts_by_area: HashMap<String, (usize, usize, usize, usize)> = HashMap::new();

    for tr in &task_rows {
        let aid = map_str(tr, "area_id").unwrap_or("").to_string();
        let st = map_str(tr, "status").unwrap_or("");
        if is_countable_progress_task_map(tr) {
            let entry = counts_by_area.entry(aid.clone()).or_insert((0, 0, 0, 0));
            entry.0 += 1; // total
            if PROGRESS_DONE_STATUSES.contains(&st) {
                entry.1 += 1; // done
            }
            if ACTIVE_TASK_STATUSES.contains(&st) {
                entry.2 += 1; // active
            }
            if st == "blocked" {
                entry.3 += 1; // blocked
            }
        }

        let branch = map_str(tr, "branch").unwrap_or("");
        if branch.starts_with("task/") || !CLOSED_TASK_STATUSES.contains(&st) {
            sub_by_area.entry(aid).or_default().push(json!({
                "task_id": map_str(tr, "task_id").unwrap_or(""),
                "title": map_str(tr, "title").unwrap_or(""),
                "branch": branch,
                "status": st,
                "priority": map_str(tr, "priority").unwrap_or("P1"),
                "pr_number": tr.get("pr_number").cloned().unwrap_or(Value::Null),
                "assignee_id": tr.get("assignee_id").cloned().unwrap_or(Value::Null),
                "assignee_name": tr.get("assignee_name").cloned().unwrap_or(Value::Null),
            }));
        }
    }

    let mut result = Vec::with_capacity(rows.len());
    for mut r in rows {
        let aid = map_str(&r, "area_id").unwrap_or("").to_string();
        let scope_globs = parse_json_str(r.get("scope_globs"), Value::Array(Vec::new()));
        let merge_order = parse_json_str(r.get("merge_order"), Value::Array(Vec::new()));
        let merge_order_names: Vec<Value> = match &merge_order {
            Value::Array(arr) => arr
                .iter()
                .map(|v| {
                    let s = v.as_str().unwrap_or("");
                    Value::from(id_to_name.get(s).map(|x| x.as_str()).unwrap_or(s))
                })
                .collect(),
            _ => Vec::new(),
        };
        let subs = sub_by_area.remove(&aid).unwrap_or_default();
        let (total, done, active, blocked) = counts_by_area.get(&aid).copied().unwrap_or((0, 0, 0, 0));

        let recent_commits =
            parse_json_str(r.get("recent_commits_json"), Value::Array(Vec::new()));
        r.remove("recent_commits_json");
        r.insert("recent_commits".into(), recent_commits);
        let pr_files = parse_json_str(r.get("pr_files_json"), Value::Array(Vec::new()));
        r.remove("pr_files_json");
        r.insert("pr_files".into(), pr_files);
        let ci_checks = parse_json_str(r.get("ci_checks_json"), Value::Array(Vec::new()));
        r.remove("ci_checks_json");
        r.insert("ci_checks".into(), ci_checks);

        r.insert("scope_globs".into(), scope_globs);
        r.insert("merge_order".into(), merge_order);
        r.insert("merge_order_names".into(), Value::Array(merge_order_names));
        r.insert("sub_branches".into(), Value::Array(subs));
        r.insert(
            "task_counts".into(),
            json!({
                "total": total,
                "done": done,
                "active": active,
                "blocked": blocked,
            }),
        );
        result.push(Value::Object(r));
    }

    Ok(result)
}

pub fn create_area(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let name = data_str_trimmed(obj, "name");
    if name.is_empty() {
        return Err(DbError::Validation("Area name is required.".to_string()));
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

    let scope_globs: Vec<String> = match obj.get("scope_globs") {
        Some(Value::String(s)) => s
            .split(',')
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
            .collect(),
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|v| match v {
                Value::String(s) => s.trim().to_string(),
                other => other.to_string().trim().to_string(),
            })
            .filter(|g| !g.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    if scope_globs.is_empty() {
        return Err(DbError::Validation(
            "scope_globs must contain at least one glob pattern.".to_string(),
        ));
    }

    for ng in &scope_globs {
        let norm_ng = normalize_glob(ng);
        if matches!(norm_ng.as_str(), "*" | "**" | "**/*") {
            return Err(DbError::Validation(format!(
                "Overly broad scope glob rejected: {ng}"
            )));
        }
    }

    let branch_mode = data_opt_str(obj, "branch_mode")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "two_tier".to_string());
    if !VALID_BRANCH_MODES.contains(&branch_mode.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid branch_mode: {branch_mode}"
        )));
    }

    let existing_areas = query_maps(
        conn,
        "SELECT area_id, name, scope_globs, branch FROM areas WHERE project_id = ?",
        &[SqlValue::Text(project_id.clone())],
    )?;
    let mut existing_branches: HashSet<String> = HashSet::new();
    for ex in &existing_areas {
        if let Some(ex_branch) = map_str(ex, "branch") {
            existing_branches.insert(ex_branch.to_string());
        }
        let ex_name = map_str(ex, "name").unwrap_or("");
        if ex_name == name {
            return Err(DbError::Validation(format!(
                "Area '{name}' already exists in project '{project_id}'."
            )));
        }
        if is_default_all_area_map(ex) {
            continue;
        }
        if let Value::Array(ex_globs) = parse_json_str(ex.get("scope_globs"), Value::Array(Vec::new()))
        {
            for ng in &scope_globs {
                for eg in &ex_globs {
                    if let Some(eg_str) = eg.as_str() {
                        if globs_overlap(ng, eg_str) {
                            return Err(DbError::Validation(format!(
                                "Scope glob overlap: '{ng}' overlaps with area '{ex_name}' ('{eg_str}')."
                            )));
                        }
                    }
                }
            }
        }
    }

    let area_id = data_opt_str(obj, "area_id")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| new_id("AREA-"));
    let branch = match data_opt_str(obj, "branch").filter(|s| !s.is_empty()) {
        Some(explicit) => {
            if !is_safe_git_branch_ref(&explicit) {
                return Err(DbError::Validation(INVALID_AREA_BRANCH_MSG.to_string()));
            }
            explicit
        }
        None => derive_area_branch(&name, &area_id, &existing_branches),
    };
    let base_commit_nullable = table_column_nullable(conn, "areas", "base_commit")?;
    let base_commit = match data_opt_str(obj, "base_commit").filter(|s| !s.is_empty()) {
        Some(commit) => Some(commit),
        None if base_commit_nullable => None,
        None => Some(String::new()),
    };
    let merge_order = match obj.get("merge_order") {
        None | Some(Value::Null) => Value::Array(Vec::new()),
        Some(v @ Value::Array(_)) => v.clone(),
        _ => {
            return Err(DbError::Validation(
                "merge_order must be a list.".to_string(),
            ))
        }
    };
    let owner_host_id = data_opt_str(obj, "owner_host_id").filter(|s| !s.is_empty());
    let head_sha = data_opt_str(obj, "head_sha").filter(|s| !s.is_empty());
    let description = data_opt_str(obj, "description").unwrap_or_default();

    let scope_json = serde_json::to_string(&scope_globs).unwrap_or_else(|_| "[]".to_string());
    let merge_json = serde_json::to_string(&merge_order).unwrap_or_else(|_| "[]".to_string());
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO areas (
                area_id, project_id, name, description, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                head_sha, ahead_by, behind_by, open_pr_number, ci_status,
                mergeable_state, area_violation, last_synced_at,
                approved_by, approved_at, created_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, 'provisioned',
                ?11, 0, 0, NULL, NULL,
                NULL, 0, NULL,
                NULL, NULL, ?12
            )",
            rusqlite::params![
                area_id,
                project_id,
                name,
                description,
                scope_json,
                branch,
                branch_mode,
                owner_host_id,
                base_commit,
                merge_json,
                head_sha,
                ts,
            ],
        )?;
        Ok(())
    })?;

    for a in list_areas(conn, Some(&project_id))? {
        if a.get("area_id").and_then(|v| v.as_str()) == Some(area_id.as_str()) {
            return Ok(a);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve created area: {area_id}"
    )))
}

pub fn update_area(conn: &Connection, area_id: &str, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let row = resolve_area_row(conn, area_id, None)?
        .ok_or_else(|| DbError::NotFound(format!("Area not found: {area_id}")))?;
    let resolved_id = map_str(&row, "area_id").unwrap_or("").to_string();
    let project_id = map_str(&row, "project_id").unwrap_or("").to_string();

    let mut cols: Vec<&'static str> = Vec::new();
    let mut vals: Vec<SqlValue> = Vec::new();

    if obj.contains_key("name") {
        let name = data_str_trimmed(obj, "name");
        if name.is_empty() {
            return Err(DbError::Validation("Area name cannot be empty.".to_string()));
        }
        let dup = query_one_map(
            conn,
            "SELECT area_id FROM areas WHERE project_id = ? AND name = ? AND area_id != ?",
            &[
                SqlValue::Text(project_id.clone()),
                SqlValue::Text(name.clone()),
                SqlValue::Text(resolved_id.clone()),
            ],
        )?;
        if dup.is_some() {
            return Err(DbError::Validation(format!(
                "Area '{name}' already exists in project '{project_id}'."
            )));
        }
        push_sql_update(&mut cols, &mut vals, "name", SqlValue::Text(name));
    }

    if let Some(description) = nullable_text_input(obj, "description") {
        push_sql_update(
            &mut cols,
            &mut vals,
            "description",
            SqlValue::Text(description.unwrap_or_default()),
        );
    }

    if obj.contains_key("scope_globs") {
        let scope_globs: Vec<String> = match obj.get("scope_globs") {
            Some(Value::String(s)) => s
                .split(',')
                .map(|g| g.trim().to_string())
                .filter(|g| !g.is_empty())
                .collect(),
            Some(Value::Array(arr)) => arr
                .iter()
                .map(|v| match v {
                    Value::String(s) => s.trim().to_string(),
                    other => other.to_string().trim().to_string(),
                })
                .filter(|g| !g.is_empty())
                .collect(),
            _ => Vec::new(),
        };
        if scope_globs.is_empty() {
            return Err(DbError::Validation(
                "scope_globs must contain at least one glob pattern.".to_string(),
            ));
        }
        for ng in &scope_globs {
            let norm_ng = normalize_glob(ng);
            if matches!(norm_ng.as_str(), "*" | "**" | "**/*") {
                return Err(DbError::Validation(format!(
                    "Overly broad scope glob rejected: {ng}"
                )));
            }
        }
        let existing_areas = query_maps(
            conn,
            "SELECT area_id, name, scope_globs FROM areas WHERE project_id = ? AND area_id != ?",
            &[
                SqlValue::Text(project_id.clone()),
                SqlValue::Text(resolved_id.clone()),
            ],
        )?;
        for ex in &existing_areas {
            if is_default_all_area_map(ex) {
                continue;
            }
            let ex_name = map_str(ex, "name").unwrap_or("");
            if let Value::Array(ex_globs) =
                parse_json_str(ex.get("scope_globs"), Value::Array(Vec::new()))
            {
                for ng in &scope_globs {
                    for eg in &ex_globs {
                        if let Some(eg_str) = eg.as_str() {
                            if globs_overlap(ng, eg_str) {
                                return Err(DbError::Validation(format!(
                                    "Scope glob overlap: '{ng}' overlaps with area '{ex_name}' ('{eg_str}')."
                                )));
                            }
                        }
                    }
                }
            }
        }
        push_sql_update(
            &mut cols,
            &mut vals,
            "scope_globs",
            SqlValue::Text(serde_json::to_string(&scope_globs).unwrap_or_else(|_| "[]".to_string())),
        );
    }

    if obj.contains_key("branch") {
        let branch = data_str_trimmed(obj, "branch");
        if branch.is_empty() || !is_safe_git_branch_ref(&branch) {
            return Err(DbError::Validation(INVALID_AREA_BRANCH_MSG.to_string()));
        }
        push_sql_update(&mut cols, &mut vals, "branch", SqlValue::Text(branch));
    }
    if obj.contains_key("branch_mode") {
        let branch_mode = data_opt_str(obj, "branch_mode").unwrap_or_default();
        if !VALID_BRANCH_MODES.contains(&branch_mode.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid branch_mode: {branch_mode}"
            )));
        }
        push_sql_update(
            &mut cols,
            &mut vals,
            "branch_mode",
            SqlValue::Text(branch_mode),
        );
    }
    if let Some(owner_host_id) = nullable_text_input(obj, "owner_host_id") {
        push_sql_update(
            &mut cols,
            &mut vals,
            "owner_host_id",
            opt_text_sql(owner_host_id),
        );
    }
    if let Some(base_commit) = nullable_text_input(obj, "base_commit") {
        push_sql_update(
            &mut cols,
            &mut vals,
            "base_commit",
            opt_text_sql(base_commit),
        );
    }
    if let Some(head_sha) = nullable_text_input(obj, "head_sha") {
        push_sql_update(&mut cols, &mut vals, "head_sha", opt_text_sql(head_sha));
    }
    if obj.contains_key("merge_order") {
        let merge_order = match obj.get("merge_order") {
            None | Some(Value::Null) => Value::Array(Vec::new()),
            Some(v @ Value::Array(_)) => v.clone(),
            _ => {
                return Err(DbError::Validation(
                    "merge_order must be a list.".to_string(),
                ))
            }
        };
        push_sql_update(
            &mut cols,
            &mut vals,
            "merge_order",
            SqlValue::Text(serde_json::to_string(&merge_order).unwrap_or_else(|_| "[]".to_string())),
        );
    }

    if !cols.is_empty() {
        let assignments = cols
            .iter()
            .enumerate()
            .map(|(idx, col)| format!("{col} = ?{}", idx + 1))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!("UPDATE areas SET {assignments} WHERE area_id = ?{}", vals.len() + 1);
        vals.push(SqlValue::Text(resolved_id.clone()));
        conn.execute(&sql, rusqlite::params_from_iter(vals.iter()))?;
    }

    for a in list_areas(conn, Some(&project_id))? {
        if a.get("area_id").and_then(|v| v.as_str()) == Some(resolved_id.as_str()) {
            return Ok(a);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve updated area: {resolved_id}"
    )))
}

pub fn approve_area(
    conn: &Connection,
    area_id: &str,
    approved_by: &str,
) -> Result<Value, DbError> {
    let row = resolve_area_row(conn, area_id, None)?
        .ok_or_else(|| DbError::NotFound(format!("Area not found: {area_id}")))?;
    let resolved_id = map_str(&row, "area_id").unwrap_or("").to_string();
    let project_id = map_str(&row, "project_id").unwrap_or("").to_string();
    let approver = {
        let s = approved_by.trim();
        if s.is_empty() { "human" } else { s }
    };
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "UPDATE areas
             SET approved_by = ?1, approved_at = ?2,
                 rejected_by = NULL, rejected_at = NULL, rejected_reason = NULL
             WHERE area_id = ?3",
            rusqlite::params![approver, ts, resolved_id],
        )?;
        Ok(())
    })?;

    for a in list_areas(conn, Some(&project_id))? {
        if a.get("area_id").and_then(|v| v.as_str()) == Some(resolved_id.as_str()) {
            return Ok(a);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve approved area: {resolved_id}"
    )))
}

/// Reject an unapproved proposed area, persisting actor, timestamp, and optional reason.
pub fn reject_area(
    conn: &Connection,
    area_id: &str,
    rejected_by: &str,
    reason: Option<&str>,
) -> Result<Value, DbError> {
    let row = resolve_area_row(conn, area_id, None)?
        .ok_or_else(|| DbError::NotFound(format!("Area not found: {area_id}")))?;
    let resolved_id = map_str(&row, "area_id").unwrap_or("").to_string();
    let project_id = map_str(&row, "project_id").unwrap_or("").to_string();
    if map_str(&row, "approved_by")
        .filter(|s| !s.trim().is_empty())
        .is_some()
    {
        return Err(DbError::Conflict(format!(
            "Cannot reject an already approved area: {resolved_id}"
        )));
    }
    let actor = {
        let s = rejected_by.trim();
        if s.is_empty() { "human" } else { s }
    };
    let clean_reason = reason.map(str::trim).filter(|s| !s.is_empty());
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "UPDATE areas
             SET rejected_by = ?1, rejected_at = ?2, rejected_reason = ?3
             WHERE area_id = ?4",
            rusqlite::params![actor, ts, clean_reason, resolved_id],
        )?;
        Ok(())
    })?;

    for a in list_areas(conn, Some(&project_id))? {
        if a.get("area_id").and_then(|v| v.as_str()) == Some(resolved_id.as_str()) {
            return Ok(a);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve rejected area: {resolved_id}"
    )))
}

/// Clear a rejection on an area so it returns to pending approval candidates.
pub fn restore_area(conn: &Connection, area_id: &str) -> Result<Value, DbError> {
    let row = resolve_area_row(conn, area_id, None)?
        .ok_or_else(|| DbError::NotFound(format!("Area not found: {area_id}")))?;
    let resolved_id = map_str(&row, "area_id").unwrap_or("").to_string();
    let project_id = map_str(&row, "project_id").unwrap_or("").to_string();

    with_transaction(conn, |c| {
        c.execute(
            "UPDATE areas
             SET rejected_by = NULL, rejected_at = NULL, rejected_reason = NULL
             WHERE area_id = ?1",
            rusqlite::params![resolved_id],
        )?;
        Ok(())
    })?;

    for a in list_areas(conn, Some(&project_id))? {
        if a.get("area_id").and_then(|v| v.as_str()) == Some(resolved_id.as_str()) {
            return Ok(a);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve restored area: {resolved_id}"
    )))
}

/// Persist GitHub/local-git context on an area (UXI-R01).
///
/// Each `Option` argument is `Some(...)` only when that field should be
/// updated; `None` leaves the stored value untouched.
#[allow(clippy::too_many_arguments)]
pub fn update_area_git_context(
    conn: &Connection,
    area_id: &str,
    recent_commits: Option<&[Value]>,
    pr_title: Option<&str>,
    pr_summary: Option<&str>,
    pr_additions: Option<i64>,
    pr_deletions: Option<i64>,
    pr_changed_files: Option<i64>,
    pr_files: Option<&[Value]>,
    ci_checks: Option<&[Value]>,
) -> Result<(), DbError> {
    let row = resolve_area_row(conn, area_id, None)?
        .ok_or_else(|| DbError::NotFound(format!("Area not found: {area_id}")))?;
    let resolved_id = map_str(&row, "area_id").unwrap_or("").to_string();

    let mut sets: Vec<String> = Vec::new();
    let mut vals: Vec<SqlValue> = Vec::new();
    let mut push = |col: &str, val: SqlValue| {
        sets.push(format!("{col} = ?"));
        vals.push(val);
    };
    if let Some(commits) = recent_commits {
        push(
            "recent_commits_json",
            SqlValue::Text(serde_json::to_string(commits).unwrap_or_else(|_| "[]".to_string())),
        );
    }
    if let Some(title) = pr_title {
        push("pr_title", SqlValue::Text(title.to_string()));
    }
    if let Some(summary) = pr_summary {
        push("pr_summary", SqlValue::Text(summary.to_string()));
    }
    if let Some(adds) = pr_additions {
        push("pr_additions", SqlValue::Integer(adds));
    }
    if let Some(dels) = pr_deletions {
        push("pr_deletions", SqlValue::Integer(dels));
    }
    if let Some(changed) = pr_changed_files {
        push("pr_changed_files", SqlValue::Integer(changed));
    }
    if let Some(files) = pr_files {
        push(
            "pr_files_json",
            SqlValue::Text(serde_json::to_string(files).unwrap_or_else(|_| "[]".to_string())),
        );
    }
    if let Some(checks) = ci_checks {
        push(
            "ci_checks_json",
            SqlValue::Text(serde_json::to_string(checks).unwrap_or_else(|_| "[]".to_string())),
        );
    }
    if sets.is_empty() {
        return Ok(());
    }

    let sql = format!("UPDATE areas SET {} WHERE area_id = ?", sets.join(", "));
    vals.push(SqlValue::Text(resolved_id));
    with_transaction(conn, |c| {
        c.execute(&sql, params_from_iter(vals.iter()))?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Threads & Inbox
// ---------------------------------------------------------------------------
