//! Task CRUD, status transitions, audit log, and timeline queries.

use super::*;
use rusqlite::OptionalExtension;

/// Parse and normalize an acceptance-criteria payload.
///
/// Accepts `None`/null (no criteria), a JSON array of objects, or a JSON string
/// encoding such an array. Each item is normalized to
/// `{"id": "ac-N", "text": "...", "done": false}`.
fn parse_acceptance_criteria(raw: Option<&Value>) -> Result<Option<Vec<Value>>, DbError> {
    let value = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v.clone(),
    };
    let value = match value {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            serde_json::from_str::<Value>(trimmed).map_err(|e| {
                DbError::Validation(format!(
                    "acceptance_criteria must be a JSON array of objects: {e}"
                ))
            })?
        }
        other => other,
    };
    let arr = match value {
        Value::Array(arr) => arr,
        _ => {
            return Err(DbError::Validation(
                "acceptance_criteria must be a JSON array of objects.".to_string(),
            ))
        }
    };
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.into_iter().enumerate() {
        let obj = match item {
            Value::Object(map) => map,
            _ => {
                return Err(DbError::Validation(
                    "acceptance_criteria items must be objects with a 'text' field.".to_string(),
                ))
            }
        };
        let text = match obj.get("text").and_then(Value::as_str) {
            Some(t) if !t.trim().is_empty() => t.trim().to_string(),
            _ => {
                return Err(DbError::Validation(
                    "acceptance_criteria items must have a non-empty 'text' field.".to_string(),
                ))
            }
        };
        let done = obj.get("done").and_then(Value::as_bool).unwrap_or(false);
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| format!("ac-{}", idx + 1));
        out.push(json!({ "id": id, "text": text, "done": done }));
    }
    Ok(Some(out))
}

fn enrich_task_row(mut row: Map<String, Value>) -> Value {
    let deps = parse_json_str(row.get("depends_on"), Value::Array(Vec::new()));
    row.insert("depends_on".into(), deps);
    if !row.contains_key("start_at") {
        row.insert("start_at".into(), Value::Null);
    }
    let sort_order = map_i64(&row, "sort_order").unwrap_or(0);
    row.insert("sort_order".into(), Value::from(sort_order));
    let version = map_i64(&row, "version").unwrap_or(1);
    row.insert("version".into(), Value::from(version));

    // Normalized assignee_kind JSON field: "human" | "agent" | null
    let raw_kind = map_str(&row, "assignee_kind").unwrap_or("agent");
    let has_person = map_str(&row, "assignee_person_id").is_some_and(|s| !s.trim().is_empty());
    let has_agent = map_str(&row, "assignee_id").is_some_and(|s| !s.trim().is_empty());
    let norm_kind = if raw_kind == "human" || has_person {
        Value::from("human")
    } else if has_agent {
        Value::from("agent")
    } else {
        Value::Null
    };
    row.insert("assignee_kind".into(), norm_kind);
    if !row.contains_key("assignee_person_id") {
        row.insert("assignee_person_id".into(), Value::Null);
    }

    // Parsed acceptance criteria + derived checklist counts
    let criteria = match parse_acceptance_criteria(row.get("acceptance_criteria_json")) {
        Ok(opt) => opt.unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let done_cnt = criteria
        .iter()
        .filter(|it| it.get("done").and_then(Value::as_bool).unwrap_or(false))
        .count();
    let total_cnt = criteria.len();
    row.remove("acceptance_criteria_json");
    row.insert("acceptance_criteria".into(), Value::Array(criteria));
    row.insert("checklist_done".into(), Value::from(done_cnt));
    row.insert("checklist_total".into(), Value::from(total_cnt));

    Value::Object(row)
}

fn load_cancelled_task_ids(conn: &Connection) -> Result<HashSet<String>, DbError> {
    let mut stmt = conn.prepare("SELECT task_id FROM tasks WHERE status = 'cancelled'")?;
    let ids = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<HashSet<String>, _>>()?;
    Ok(ids)
}

fn attach_cancelled_dependencies(task: &mut Value, cancelled_ids: &HashSet<String>) {
    let Some(obj) = task.as_object_mut() else {
        return;
    };
    let mut cancelled = Vec::new();
    let mut seen = HashSet::new();
    if let Some(Value::Array(deps)) = obj.get("depends_on") {
        for dep in deps {
            if let Some(dep_id) = dep.as_str() {
                if cancelled_ids.contains(dep_id) && seen.insert(dep_id.to_string()) {
                    cancelled.push(Value::from(dep_id.to_string()));
                }
            }
        }
    }
    obj.insert("cancelled_dependencies".into(), Value::Array(cancelled));
}

fn attach_device_presence(task: &mut Value, now: i64) {
    let is_human = is_human_assignee(task);
    let Some(obj) = task.as_object_mut() else {
        return;
    };
    let dev_status = obj
        .remove("assignee_device_status")
        .and_then(|v| v.as_str().map(str::to_string));
    let dev_last_seen = obj
        .remove("assignee_device_last_seen_at")
        .and_then(|v| v.as_i64());
    let is_stuck_eligible = obj
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|s| STUCK_ELIGIBLE_TASK_STATUSES.contains(&s));

    // Signal-alive but no-progress detection (`last_progress_at` is distinct from `last_heartbeat`).
    let last_progress_at = obj.get("last_progress_at").and_then(Value::as_i64);
    let created_at = obj.get("created_at").and_then(Value::as_i64);
    if !obj.contains_key("last_progress_at") {
        obj.insert("last_progress_at".into(), Value::Null);
    }
    if !is_human && is_stuck_eligible {
        if let Some(ref_ts) = last_progress_at.or(created_at).filter(|&v| v > 0) {
            let elapsed_ms = now.saturating_sub(ref_ts).max(0);
            let mins = elapsed_ms / 60_000;
            let is_no_progress = elapsed_ms >= no_progress_warn_ms();
            obj.insert("no_progress".into(), Value::from(is_no_progress));
            obj.insert(
                "no_progress_minutes".into(),
                if is_no_progress {
                    Value::from(mins)
                } else {
                    Value::Null
                },
            );
            obj.insert(
                "no_progress_reason".into(),
                if is_no_progress {
                    Value::from(format!("{mins}분째 소식 없음"))
                } else {
                    Value::Null
                },
            );
        } else {
            obj.insert("no_progress".into(), Value::from(false));
            obj.insert("no_progress_minutes".into(), Value::Null);
            obj.insert("no_progress_reason".into(), Value::Null);
        }
    } else {
        obj.insert("no_progress".into(), Value::from(false));
        obj.insert("no_progress_minutes".into(), Value::Null);
        obj.insert("no_progress_reason".into(), Value::Null);
    }

    if is_human || dev_status.is_none() {
        obj.insert("device_presence".into(), Value::Null);
        obj.insert("device_silent".into(), Value::from(false));
        obj.insert("device_silent_minutes".into(), Value::Null);
        obj.insert("maybe_stuck".into(), Value::from(false));
        obj.insert("stuck_reason".into(), Value::Null);
        return;
    }
    let status = dev_status.unwrap();

    let p = compute_device_presence(&status, dev_last_seen, now);
    let is_quiet_active = is_stuck_eligible && p.is_quiet();
    let (silent_minutes, stuck_reason) = if is_quiet_active {
        let mins = p.silent_minutes;
        let reason = mins
            .map(|m| format!("{m}분째 신호 없음"))
            .unwrap_or_else(|| "신호 없음".to_string());
        (
            mins.map(Value::from).unwrap_or(Value::Null),
            Value::from(reason),
        )
    } else {
        (Value::Null, Value::Null)
    };

    obj.insert("device_presence".into(), Value::from(p.presence));
    obj.insert("device_silent".into(), Value::from(is_quiet_active));
    obj.insert("device_silent_minutes".into(), silent_minutes);
    obj.insert("maybe_stuck".into(), Value::from(is_quiet_active));
    obj.insert("stuck_reason".into(), stuck_reason);
}

fn task_row_visible_for_dep(
    allowed_projects: Option<&HashSet<String>>,
    person_id: Option<&str>,
    project_id: &str,
    proposed_by_person_id: Option<&str>,
    approved_at: Option<i64>,
) -> bool {
    let Some(allowed) = allowed_projects else {
        return true;
    };
    if !allowed.contains(project_id) {
        return false;
    }
    let is_unapproved =
        proposed_by_person_id.is_some_and(|s| !s.is_empty()) && approved_at.is_none();
    if is_unapproved {
        person_id.is_some() && proposed_by_person_id == person_id
    } else {
        true
    }
}

fn escape_sql_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn resolve_dependency_task_id(
    conn: &Connection,
    raw_entry: &str,
    allowed_projects: Option<&HashSet<String>>,
    person_id: Option<&str>,
) -> Result<String, DbError> {
    // 1. Exact canonical task_id match first.
    let exact: Option<(String, String, Option<String>, Option<i64>)> = query_one_map(
        conn,
        "SELECT task_id, project_id, proposed_by_person_id, approved_at
         FROM tasks
         WHERE task_id = ?",
        &[SqlValue::Text(raw_entry.to_string())],
    )?
    .and_then(|row| {
        let tid = map_str(&row, "task_id")?.to_string();
        let pid = map_str(&row, "project_id").unwrap_or("").to_string();
        let proposer = map_str(&row, "proposed_by_person_id").map(|s| s.to_string());
        let approved_at = map_i64(&row, "approved_at");
        Some((tid, pid, proposer, approved_at))
    });
    if let Some((tid, pid, proposer, approved_at)) = exact {
        if task_row_visible_for_dep(
            allowed_projects,
            person_id,
            &pid,
            proposer.as_deref(),
            approved_at,
        ) {
            return Ok(tid);
        }
        // Fail identically to a missing task so non-visible IDs are not leaked.
        return Err(DbError::Validation(format!(
            "Unknown depends_on task_id: {raw_entry}"
        )));
    }

    // 2. Short ID / suffix match (optional single leading '#', min 4 chars).
    const MIN_SHORT_ID_SUFFIX_LEN: usize = 4;
    let suffix = raw_entry.strip_prefix('#').unwrap_or(raw_entry);
    if suffix.chars().count() < MIN_SHORT_ID_SUFFIX_LEN || suffix.chars().any(char::is_whitespace)
    {
        return Err(DbError::Validation(format!(
            "Unknown depends_on task_id: {raw_entry}"
        )));
    }
    let suffix_lower = suffix.to_ascii_lowercase();
    let like_pattern = format!("%{}", escape_sql_like(suffix));
    let candidates = query_maps(
        conn,
        "SELECT task_id, project_id, proposed_by_person_id, approved_at
         FROM tasks
         WHERE task_id LIKE ? ESCAPE '\\'
         ORDER BY task_id ASC",
        &[SqlValue::Text(like_pattern)],
    )?;
    let mut matches: Vec<String> = Vec::new();
    for row in candidates {
        let Some(tid) = map_str(&row, "task_id") else {
            continue;
        };
        if !tid.to_ascii_lowercase().ends_with(&suffix_lower) {
            continue;
        }
        let pid = map_str(&row, "project_id").unwrap_or("");
        let proposer = map_str(&row, "proposed_by_person_id");
        let approved_at = map_i64(&row, "approved_at");
        if task_row_visible_for_dep(allowed_projects, person_id, pid, proposer, approved_at) {
            matches.push(tid.to_string());
        }
    }

    match matches.len() {
        1 => Ok(matches.into_iter().next().unwrap()),
        0 => Err(DbError::Validation(format!(
            "Unknown depends_on task_id: {raw_entry}"
        ))),
        n => Err(DbError::Validation(format!(
            "Ambiguous depends_on task_id '{raw_entry}': matches {n} tasks; use the full task_id."
        ))),
    }
}

fn find_dependency_cycle(
    conn: &Connection,
    start_task_id: &str,
    dep_id: &str,
) -> Result<Option<Vec<String>>, DbError> {
    let mut visited: HashSet<String> = HashSet::new();
    let mut stack: Vec<(String, Vec<String>)> =
        vec![(dep_id.to_string(), vec![start_task_id.to_string(), dep_id.to_string()])];
    while let Some((cur_id, path)) = stack.pop() {
        if !visited.insert(cur_id.clone()) {
            continue;
        }
        let Some(row) = query_one_map(
            conn,
            "SELECT depends_on FROM tasks WHERE task_id = ?",
            &[SqlValue::Text(cur_id)],
        )?
        else {
            continue;
        };
        let deps = parse_json_str(row.get("depends_on"), Value::Array(Vec::new()));
        let Some(arr) = deps.as_array() else {
            continue;
        };
        for next in arr.iter().filter_map(Value::as_str).map(str::trim) {
            if next.is_empty() {
                continue;
            }
            if next == start_task_id {
                let mut cycle = path;
                cycle.push(start_task_id.to_string());
                return Ok(Some(cycle));
            }
            if !visited.contains(next) {
                let mut next_path = path.clone();
                next_path.push(next.to_string());
                stack.push((next.to_string(), next_path));
            }
        }
    }
    Ok(None)
}

/// Resolve and validate a `depends_on` JSON array against existing tasks.
///
/// - Rejects non-array inputs and non-string entries with `DbError::Validation`.
/// - Resolves exact canonical `task_id` first; otherwise resolves a short ID
///   (optional single leading `#`, e.g. `#8666`, minimum 4 characters) matching
///   **exactly one** visible existing task ID as a suffix (case-insensitive
///   ASCII). Fails closed on 0, >1 matches, or suffixes shorter than 4 chars.
/// - When `allowed_projects` is `Some(set)`, visibility matches member scope
///   (`project_id` in `set`, and unapproved proposals visible only when
///   `proposed_by_person_id == person_id`). Missing and non-visible IDs produce
///   the exact same `DbError::Validation` message to avoid existence leaks.
/// - Rejects self-dependencies and any reachable cycle (`A -> B -> A`,
///   `A -> B -> C -> A`, ...) without leaking hidden intermediate task IDs
///   when `allowed_projects` is set.
/// - Deduplicates resolved canonical IDs while preserving input order.
pub fn validate_and_resolve_depends_on(
    conn: &Connection,
    task_id: &str,
    raw_depends_on: &Value,
    allowed_projects: Option<&HashSet<String>>,
    person_id: Option<&str>,
) -> Result<Vec<String>, DbError> {
    validate_and_resolve_depends_on_update(conn, task_id, raw_depends_on, &[], allowed_projects, person_id)
}

/// Like [`validate_and_resolve_depends_on`], but preserves already-stored
/// `existing_depends_on` entries unchanged (so legacy invalid IDs or
/// pre-existing cycles do not block title-only updates, resending unchanged
/// values, or removing invalid entries). Only newly added entries are resolved
/// and validated.
pub fn validate_and_resolve_depends_on_update(
    conn: &Connection,
    task_id: &str,
    raw_depends_on: &Value,
    existing_depends_on: &[String],
    allowed_projects: Option<&HashSet<String>>,
    person_id: Option<&str>,
) -> Result<Vec<String>, DbError> {
    let raw_deps = raw_depends_on.as_array().ok_or_else(|| {
        DbError::Validation("depends_on must be a list of task IDs.".to_string())
    })?;
    let existing_set: HashSet<&str> = existing_depends_on
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let mut resolved: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item in raw_deps {
        let Some(s) = item.as_str() else {
            return Err(DbError::Validation(
                "depends_on entries must be task ID strings.".to_string(),
            ));
        };
        let trimmed = s.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Preserve already-stored unchanged entries verbatim (legacy support).
        if existing_set.contains(trimmed) {
            if seen.insert(trimmed.to_string()) {
                resolved.push(trimmed.to_string());
            }
            continue;
        }
        let canonical = resolve_dependency_task_id(conn, trimmed, allowed_projects, person_id)?;
        if canonical == task_id {
            return Err(DbError::Validation(format!(
                "Task '{task_id}' cannot depend on itself."
            )));
        }
        if let Some(cycle) = find_dependency_cycle(conn, task_id, &canonical)? {
            let msg = if allowed_projects.is_some() {
                format!(
                    "Cyclic depends_on detected: '{task_id}' -> '{canonical}' creates a dependency cycle."
                )
            } else {
                format!("Cyclic depends_on detected: {}.", cycle.join(" -> "))
            };
            return Err(DbError::Validation(msg));
        }
        if seen.insert(canonical.clone()) {
            resolved.push(canonical);
        }
    }
    Ok(resolved)
}

fn has_any_dependencies(tasks: &[Value]) -> bool {
    tasks.iter().any(|t| {
        t.get("depends_on")
            .and_then(Value::as_array)
            .is_some_and(|deps| !deps.is_empty())
    })
}

fn non_empty_trimmed(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn extract_block_reason_from_audit(event: &str, detail_raw: Option<&Value>) -> Option<String> {
    let detail = parse_json_str(detail_raw, Value::Null);
    if detail.get("to").and_then(Value::as_str) != Some("blocked") {
        return None;
    }
    if let Some(reason) = non_empty_trimmed(detail.get("close_reason"))
        .or_else(|| non_empty_trimmed(detail.get("reason")))
    {
        return Some(reason);
    }
    if event == "attempts_exhausted" {
        if let (Some(attempt), Some(max_attempts)) = (
            detail.get("attempt").and_then(Value::as_i64),
            detail.get("max_attempts").and_then(Value::as_i64),
        ) {
            return Some(format!(
                "임대 만료로 최대 시도 횟수({attempt}/{max_attempts}회)에 도달해 차단되었습니다."
            ));
        }
    }
    None
}

fn is_auto_generated_block_text(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.starts_with("[blocked] ")
        || (trimmed.starts_with("과제 ")
            && trimmed.ends_with("전이되어 자동 개설되었습니다."))
        || trimmed.starts_with("Blocked 전이:")
}

/// Resolve the active `block_reason` for each blocked task ID strictly from
/// the reason supplied for the current block or blocker records created after
/// entering the current `blocked` state. Returns no entry (`None` on JSON)
/// when none exists, never surfacing auto-generated boilerplate or reasons
/// from previous blocks.
pub(crate) fn load_block_reasons(
    conn: &Connection,
    task_ids: &[String],
) -> Result<HashMap<String, String>, DbError> {
    let mut reasons = HashMap::new();
    let mut seen = HashSet::new();
    for task_id in task_ids {
        if task_id.is_empty() || !seen.insert(task_id.as_str()) {
            continue;
        }
        let audit_rows = query_maps(
            conn,
            "SELECT at, event, detail
             FROM task_audit
             WHERE task_id = ?
               AND event IN ('transition', 'evidence_rejected', 'rework', 'evidence_blocked', 'attempts_exhausted')
             ORDER BY seq DESC",
            &[SqlValue::Text(task_id.clone())],
        )?;
        let mut found = None;
        let mut blocked_at: Option<i64> = None;
        for row in audit_rows {
            let ev = map_str(&row, "event").unwrap_or("");
            let detail_val = row.get("detail");
            let parsed = parse_json_str(detail_val, Value::Null);
            if parsed.get("to").and_then(Value::as_str) == Some("blocked") {
                blocked_at = map_i64(&row, "at");
                found = extract_block_reason_from_audit(ev, detail_val);
                break;
            }
        }
        if found.is_none() {
            let comment = if let Some(since_ms) = blocked_at {
                query_one_map(
                    conn,
                    "SELECT body
                     FROM task_comments
                     WHERE task_id = ?
                       AND entry_kind = 'blocker'
                       AND created_at > ?
                     ORDER BY created_at DESC, comment_id DESC
                     LIMIT 1",
                    &[SqlValue::Text(task_id.clone()), SqlValue::Integer(since_ms)],
                )?
            } else {
                query_one_map(
                    conn,
                    "SELECT body
                     FROM task_comments
                     WHERE task_id = ?
                       AND entry_kind = 'blocker'
                     ORDER BY created_at DESC, comment_id DESC
                     LIMIT 1",
                    &[SqlValue::Text(task_id.clone())],
                )?
            };
            if let Some(comment) = comment {
                found = non_empty_trimmed(comment.get("body"))
                    .filter(|s| !is_auto_generated_block_text(s));
            }
        }
        if found.is_none() {
            let thr_rows = if let Some(since_ms) = blocked_at {
                query_maps(
                    conn,
                    "SELECT tc.body AS body, tc.created_at AS comment_created_at,
                            th.title AS title, th.created_by AS created_by, th.created_at AS thread_created_at
                     FROM threads th
                     LEFT JOIN thread_comments tc
                       ON tc.thread_id = th.thread_id
                      AND tc.created_at > ?
                     WHERE th.task_id = ?
                       AND th.kind = 'blocker'
                       AND th.status IN ('open', 'needs_human')
                     ORDER BY COALESCE(tc.created_at, th.updated_at, th.created_at) DESC, th.thread_id DESC",
                    &[SqlValue::Integer(since_ms), SqlValue::Text(task_id.clone())],
                )?
            } else {
                query_maps(
                    conn,
                    "SELECT tc.body AS body, tc.created_at AS comment_created_at,
                            th.title AS title, th.created_by AS created_by, th.created_at AS thread_created_at
                     FROM threads th
                     LEFT JOIN thread_comments tc ON tc.thread_id = th.thread_id
                     WHERE th.task_id = ?
                       AND th.kind = 'blocker'
                       AND th.status IN ('open', 'needs_human')
                     ORDER BY COALESCE(tc.created_at, th.updated_at, th.created_at) DESC, th.thread_id DESC",
                    &[SqlValue::Text(task_id.clone())],
                )?
            };
            for thr in thr_rows {
                let body = non_empty_trimmed(thr.get("body"))
                    .filter(|s| !is_auto_generated_block_text(s));
                if let Some(b) = body {
                    found = Some(b);
                    break;
                }
                let created_by = map_str(&thr, "created_by").unwrap_or("");
                let thread_created_at = map_i64(&thr, "thread_created_at").unwrap_or(0);
                let after_block = blocked_at.is_none_or(|since_ms| thread_created_at > since_ms);
                if created_by != "teamd" && after_block {
                    if let Some(title) = non_empty_trimmed(thr.get("title"))
                        .filter(|s| !is_auto_generated_block_text(s))
                    {
                        found = Some(title);
                        break;
                    }
                }
            }
        }
        if let Some(reason) = found {
            reasons.insert(task_id.clone(), reason);
        }
    }
    Ok(reasons)
}

fn attach_block_reasons(conn: &Connection, tasks: &mut [Value]) -> Result<(), DbError> {
    let blocked_ids: Vec<String> = tasks
        .iter()
        .filter(|t| t.get("status").and_then(Value::as_str) == Some("blocked"))
        .filter_map(|t| t.get("task_id").and_then(Value::as_str).map(str::to_string))
        .collect();
    let reasons = load_block_reasons(conn, &blocked_ids)?;
    for task in tasks {
        let Some(obj) = task.as_object_mut() else {
            continue;
        };
        let is_blocked = obj.get("status").and_then(Value::as_str) == Some("blocked");
        let reason_val = if is_blocked {
            obj.get("task_id")
                .and_then(Value::as_str)
                .and_then(|id| reasons.get(id))
                .cloned()
                .map(Value::String)
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        obj.insert("block_reason".into(), reason_val);
    }
    Ok(())
}

fn notify_cancelled_dependency_dependents(
    conn: &Connection,
    cancelled_task_id: &str,
    cancelled_project_id: &str,
    cancelled_is_unapproved: bool,
    actor: &str,
    close_reason: Option<&str>,
    ts: i64,
) -> Result<(), DbError> {
    let open_rows = query_maps(
        conn,
        "SELECT task_id, project_id, depends_on
         FROM tasks
         WHERE task_id != ?
           AND status NOT IN ('done', 'cancelled', 'human_closed')
         ORDER BY task_id ASC",
        &[SqlValue::Text(cancelled_task_id.to_string())],
    )?;

    let reason_clean = close_reason.map(str::trim).filter(|s| !s.is_empty());
    let neutral_body =
        "선행 과제 1건이 취소되었습니다. 이 과제의 의존성(depends_on)을 조정하거나 함께 취소해 주세요."
            .to_string();
    let neutral_audit_detail = json!({ "hidden": true }).to_string();
    let full_body = match reason_clean {
        Some(reason) => format!(
            "선행 과제 {cancelled_task_id}가 취소되었습니다(사유: {reason}). 이 과제의 의존성(depends_on)을 조정하거나 함께 취소해 주세요."
        ),
        None => format!(
            "선행 과제 {cancelled_task_id}가 취소되었습니다. 이 과제의 의존성(depends_on)을 조정하거나 함께 취소해 주세요."
        ),
    };
    let full_evidence_ref = format!("task:{cancelled_task_id}");
    let full_audit_detail = json!({
        "dependency_task_id": cancelled_task_id,
        "cancelled_by": actor,
        "close_reason": reason_clean,
    })
    .to_string();

    for row in open_rows {
        let Some(dep_task_id) = map_str(&row, "task_id") else {
            continue;
        };
        let deps = parse_json_str(row.get("depends_on"), Value::Array(Vec::new()));
        let depends_on_cancelled = deps
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(cancelled_task_id)));
        if !depends_on_cancelled {
            continue;
        }
        let dep_project_id = map_str(&row, "project_id").unwrap_or("");
        let omit_dep_details = cancelled_is_unapproved || dep_project_id != cancelled_project_id;
        let (body, evidence_ref, audit_detail) = if omit_dep_details {
            (neutral_body.as_str(), None, neutral_audit_detail.as_str())
        } else {
            (
                full_body.as_str(),
                Some(full_evidence_ref.as_str()),
                full_audit_detail.as_str(),
            )
        };
        conn.execute(
            "INSERT INTO task_comments (
                comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind
            ) VALUES (?1, ?2, 'teamd', ?3, '[]', ?4, ?5, 'blocker')",
            rusqlite::params![new_id("CMT-"), dep_task_id, body, evidence_ref, ts],
        )?;
        conn.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, 'teamd', 'dependency_cancelled', ?3)",
            rusqlite::params![dep_task_id, ts, audit_detail],
        )?;
    }

    Ok(())
}

/// Return true when a task JSON object is assigned to a human (owner or invited person).
pub fn is_human_assignee(task: &Value) -> bool {
    if task.get("assignee_kind").and_then(Value::as_str) == Some("human") {
        return true;
    }
    task.get("assignee_person_id")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

pub(crate) fn is_human_assignee_map(task: &Map<String, Value>) -> bool {
    if map_str(task, "assignee_kind") == Some("human") {
        return true;
    }
    map_str(task, "assignee_person_id").is_some_and(|s| !s.trim().is_empty())
}

fn is_human_actor(actor: &str) -> bool {
    let lower = actor.trim().to_ascii_lowercase();
    HUMAN_THREAD_AUTHOR_NAMES
        .iter()
        .any(|name| *name == lower.as_str())
}

/// Return true when the given task row in SQLite is currently assigned to a human.
pub fn is_task_human_assigned(conn: &Connection, task_id: &str) -> Result<bool, DbError> {
    let row: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT assignee_kind, assignee_person_id FROM tasks WHERE task_id = ?1",
            [task_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(matches!(
        row,
        Some((kind, person))
            if kind.as_deref() == Some("human")
                || person.as_deref().is_some_and(|s| !s.trim().is_empty())
    ))
}

/// Validate a human assignee ID (`OWNER_PERSON_ID` or an active invited person with project access).
pub(crate) fn validate_human_person_id(
    conn: &Connection,
    person_id: &str,
    project_id: &str,
) -> Result<String, DbError> {
    let pid = person_id.trim();
    if pid.is_empty() {
        return Err(DbError::Validation(
            "사람 담당자 ID(assignee_person_id)를 입력해 주세요.".to_string(),
        ));
    }
    if pid == OWNER_PERSON_ID {
        return Ok(OWNER_PERSON_ID.to_string());
    }
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM people WHERE person_id = ?1",
            [pid],
            |r| r.get(0),
        )
        .optional()?;
    match status.as_deref() {
        None => {
            return Err(DbError::Validation(format!(
                "등록되지 않은 사람입니다: {pid}"
            )));
        }
        Some("active") => {}
        Some(_) => {
            return Err(DbError::Validation(format!(
                "제외된 사람에게는 할일을 맡길 수 없습니다: {pid}"
            )));
        }
    }
    if !person_can_access_project(conn, pid, project_id)? {
        return Err(DbError::Validation(format!(
            "이 프로젝트에 접근할 수 없는 사람입니다: {pid}"
        )));
    }
    Ok(pid.to_string())
}

/// Return a conflict error when a task is assigned to a human (owner or invited person).
///
/// Used by `state_machine::assign_task` and server MCP `claim_task` / `next_task` guards
/// so agents never claim or take over human-assigned work until it is explicitly released.
pub fn check_not_human_assigned(conn: &Connection, task_id: &str) -> Result<(), DbError> {
    let row: Option<(Option<String>, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT t.assignee_kind, t.assignee_person_id, hp.display_name
             FROM tasks t
             LEFT JOIN people hp ON hp.person_id = t.assignee_person_id
             WHERE t.task_id = ?1",
            [task_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((kind, person_id, person_name)) = row else {
        return Ok(());
    };
    let is_human = kind.as_deref() == Some("human")
        || person_id.as_deref().is_some_and(|s| !s.trim().is_empty());
    if !is_human {
        return Ok(());
    }
    let who = match (person_id.as_deref(), person_name.as_deref()) {
        (Some(OWNER_PERSON_ID), _) => OWNER_DISPLAY_NAME.to_string(),
        (_, Some(name)) if !name.trim().is_empty() => name.trim().to_string(),
        (Some(pid), _) if !pid.trim().is_empty() => pid.trim().to_string(),
        _ => "사람".to_string(),
    };
    Err(DbError::Conflict(format!(
        "Task {task_id} is assigned to a human ({who}); agents cannot claim it. Call next_task for other work. (사람 담당자 '{who}'에게 맡겨진 할일은 에이전트가 가져갈 수 없습니다. 다른 할일은 next_task로 받으세요.)"
    )))
}

/// Validate that moving `task_id` to `running` has an assignee (either already assigned
/// on the task as an agent or human, or supplied on this transition).
///
/// Legacy `transition_task` stays permissive for internal/legacy callers; human-originated
/// transitions call this guard before moving a task to `"running"` (`"하는 중"`).
pub fn require_assignee_for_running(
    conn: &Connection,
    task_id: &str,
    incoming_assignee_id: Option<&str>,
    incoming_assignee_person_id: Option<&str>,
) -> Result<(), DbError> {
    if incoming_assignee_id.is_some_and(|s| !s.trim().is_empty())
        || incoming_assignee_person_id.is_some_and(|s| !s.trim().is_empty())
    {
        return Ok(());
    }
    let row: Option<(Option<String>, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT assignee_id, assignee_kind, assignee_person_id FROM tasks WHERE task_id = ?1",
            [task_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((agent_id, kind, person_id)) = row else {
        return Err(DbError::NotFound(format!("Task not found: {task_id}")));
    };
    let has_agent = agent_id.as_deref().is_some_and(|s| !s.trim().is_empty());
    let has_human = kind.as_deref() == Some("human")
        && person_id.as_deref().is_some_and(|s| !s.trim().is_empty());
    if has_agent || has_human {
        return Ok(());
    }
    Err(DbError::Validation(
        "누가 할지 먼저 정해 주세요. 담당자를 지정한 뒤 '하는 중'으로 옮길 수 있습니다.".to_string(),
    ))
}

/// Filter options for [`list_tasks_filtered`], including human `"내 할일"` queries.
#[derive(Debug, Default, Clone)]
pub struct TaskFilter<'a> {
    pub project_id: Option<&'a str>,
    pub milestone_id: Option<&'a str>,
    pub status: Option<&'a str>,
    pub area_id: Option<&'a str>,
    /// Filter by normalized assignee kind: `"human"`, `"agent"`, or `"none"`/`"unassigned"`.
    pub assignee_kind: Option<&'a str>,
    /// Filter by human assignee ID (`OWNER_PERSON_ID` = `"owner"` or `people.person_id`).
    pub assignee_person_id: Option<&'a str>,
    /// Filter by agent peer ID (`members.peer_id`).
    pub assignee_id: Option<&'a str>,
}

/// List tasks matching optional project, milestone, status, area, and assignee filters.
pub fn list_tasks_filtered(
    conn: &Connection,
    filter: &TaskFilter<'_>,
) -> Result<Vec<Value>, DbError> {
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<SqlValue> = Vec::new();

    if let Some(pid) = filter.project_id.filter(|s| !s.is_empty()) {
        clauses.push("t.project_id = ?".to_string());
        params.push(SqlValue::Text(pid.to_string()));
    }
    if let Some(mid) = filter.milestone_id.filter(|s| !s.is_empty()) {
        clauses.push("t.milestone_id = ?".to_string());
        params.push(SqlValue::Text(mid.to_string()));
    }
    if let Some(aid) = filter.area_id.filter(|s| !s.is_empty()) {
        clauses.push("t.area_id = ?".to_string());
        params.push(SqlValue::Text(aid.to_string()));
    }
    if let Some(kind) = filter.assignee_kind.map(str::trim).filter(|s| !s.is_empty()) {
        match kind {
            "human" => {
                clauses.push(
                    "(t.assignee_kind = 'human' OR (t.assignee_person_id IS NOT NULL AND t.assignee_person_id != ''))"
                        .to_string(),
                );
            }
            "agent" => {
                clauses.push(
                    "(t.assignee_kind != 'human' AND t.assignee_id IS NOT NULL AND t.assignee_id != '')"
                        .to_string(),
                );
            }
            "none" | "unassigned" => {
                clauses.push(
                    "((t.assignee_id IS NULL OR t.assignee_id = '') AND (t.assignee_person_id IS NULL OR t.assignee_person_id = '') AND t.assignee_kind != 'human')"
                        .to_string(),
                );
            }
            other => {
                return Err(DbError::Validation(format!(
                    "Invalid assignee_kind filter: {other}"
                )));
            }
        }
    }
    if let Some(person_id) = filter
        .assignee_person_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        clauses.push("t.assignee_kind = 'human' AND t.assignee_person_id = ?".to_string());
        params.push(SqlValue::Text(person_id.to_string()));
    }
    if let Some(agent_id) = filter.assignee_id.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("t.assignee_kind != 'human' AND t.assignee_id = ?".to_string());
        params.push(SqlValue::Text(agent_id.to_string()));
    }
    if let Some(st) = filter.status.filter(|s| !s.is_empty()) {
        let statuses: Vec<String> = st
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if statuses.len() == 1 {
            clauses.push("t.status = ?".to_string());
            params.push(SqlValue::Text(statuses[0].clone()));
        } else if !statuses.is_empty() {
            let placeholders = vec!["?"; statuses.len()].join(",");
            clauses.push(format!("t.status IN ({placeholders})"));
            for s in statuses {
                params.push(SqlValue::Text(s));
            }
        }
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let sql = format!(
        "SELECT
            t.*,
            a.name AS area_name,
            CASE
                WHEN t.assignee_kind = 'human' AND t.assignee_person_id = 'owner' THEN '대표'
                WHEN t.assignee_kind = 'human' AND t.assignee_person_id IS NOT NULL THEN COALESCE(hp.display_name, t.assignee_person_id)
                ELSE m.display_name
            END AS assignee_name,
            m.host_id AS assignee_host,
            CASE
                WHEN t.assignee_kind = 'human' THEN NULL
                ELSE ad.status
            END AS assignee_device_status,
            CASE
                WHEN t.assignee_kind = 'human' THEN NULL
                ELSE ad.last_seen_at
            END AS assignee_device_last_seen_at,
            COALESCE(ms.title, t.milestone_id) AS milestone_title,
            (SELECT COUNT(*) FROM threads th WHERE th.task_id = t.task_id) AS thread_count,
            (SELECT COUNT(*) FROM task_comments tc WHERE tc.task_id = t.task_id) AS comment_count,
            pr.display_name AS proposed_by_name,
            CASE
                WHEN t.assignee_kind = 'human' AND t.assignee_person_id = 'owner' THEN '대표'
                WHEN t.assignee_kind = 'human' AND t.assignee_person_id IS NOT NULL THEN COALESCE(hp.display_name, t.assignee_person_id)
                ELSE ap.display_name
            END AS assignee_person
        FROM tasks t
        LEFT JOIN areas a ON a.area_id = t.area_id
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        LEFT JOIN devices ad ON ad.host_id = m.host_id
        LEFT JOIN people ap ON ap.person_id = ad.person_id
        LEFT JOIN people hp ON hp.person_id = t.assignee_person_id
        LEFT JOIN people pr ON pr.person_id = t.proposed_by_person_id
        LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
        {where_sql}
        ORDER BY
            t.sort_order ASC,
            t.created_at ASC"
    );
    let now = now_ms();
    let rows = query_maps(conn, &sql, &params)?;
    let mut tasks: Vec<Value> = rows.into_iter().map(enrich_task_row).collect();
    let cancelled_ids = if has_any_dependencies(&tasks) {
        load_cancelled_task_ids(conn)?
    } else {
        HashSet::new()
    };
    for task in &mut tasks {
        attach_cancelled_dependencies(task, &cancelled_ids);
        attach_device_presence(task, now);
    }
    attach_block_reasons(conn, &mut tasks)?;
    Ok(tasks)
}

/// Convenience helper for `"내 할일"` queries scoped to a human (`OWNER_PERSON_ID` or `person_id`).
pub fn list_human_tasks(
    conn: &Connection,
    person_id: &str,
    project_id: Option<&str>,
    status: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    list_tasks_filtered(
        conn,
        &TaskFilter {
            project_id,
            status,
            assignee_kind: Some("human"),
            assignee_person_id: Some(person_id),
            ..Default::default()
        },
    )
}

/// Assign a task directly to a human (`OWNER_PERSON_ID` or an active invited person with
/// access to the task's project). Increments `tasks.version` (supporting `expected_version` CAS)
/// and clears agent-only `assignee_id`, `lease_until`, and `broker_msg_id`.
pub fn assign_task_to_human(
    conn: &Connection,
    task_id: &str,
    person_id: &str,
    actor: &str,
    expected_version: Option<i64>,
) -> Result<Value, DbError> {
    if let Some(v) = expected_version {
        if v < 1 {
            return Err(DbError::Validation(
                "expected_version must be an integer >= 1.".to_string(),
            ));
        }
    }
    with_transaction(conn, |c| {
        let existing = query_one_map(
            c,
            "SELECT project_id, status, assignee_id, assignee_kind, assignee_person_id, version
             FROM tasks WHERE task_id = ?",
            &[SqlValue::Text(task_id.to_string())],
        )?
        .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;

        let cur_status = map_str(&existing, "status").unwrap_or("");
        if CLOSED_TASK_STATUSES.contains(&cur_status) {
            return Err(DbError::Conflict(format!(
                "Cannot assign closed task {task_id} (status '{cur_status}')."
            )));
        }

        let current_version = map_i64(&existing, "version").unwrap_or(1);
        let cas_version = expected_version.unwrap_or(current_version);
        if current_version != cas_version {
            return Err(DbError::Conflict(format!(
                "Task was updated concurrently (expected version {cas_version}, current {current_version}); please re-read and retry."
            )));
        }

        let project_id = map_str(&existing, "project_id").unwrap_or("");
        let valid_person_id = validate_human_person_id(c, person_id, project_id)?;

        let ts = now_ms();
        let actor_clean = {
            let s = actor.trim();
            if s.is_empty() { "human" } else { s }
        };
        let affected = c.execute(
            "UPDATE tasks
             SET assignee_kind = 'human',
                 assignee_person_id = ?1,
                 assignee_id = NULL,
                 lease_until = NULL,
                 broker_msg_id = NULL,
                 updated_at = ?2,
                 version = version + 1
             WHERE task_id = ?3 AND version = ?4",
            rusqlite::params![valid_person_id, ts, task_id, cas_version],
        )?;
        if affected != 1 {
            return Err(DbError::Conflict(format!(
                "Task was updated concurrently (expected version {cas_version}); please re-read and retry."
            )));
        }
        let detail = json!({
            "from_assignee_kind": map_str(&existing, "assignee_kind"),
            "from_assignee_id": map_str(&existing, "assignee_id"),
            "from_assignee_person_id": map_str(&existing, "assignee_person_id"),
            "assignee_kind": "human",
            "assignee_person_id": valid_person_id,
        })
        .to_string();
        c.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, ?3, 'assigned_human', ?4)",
            rusqlite::params![task_id, ts, actor_clean, detail],
        )?;

        get_task(c, task_id)?.ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))
    })
}

pub fn list_tasks(
    conn: &Connection,
    project_id: Option<&str>,
    milestone_id: Option<&str>,
    status: Option<&str>,
    area_id: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    list_tasks_filtered(
        conn,
        &TaskFilter {
            project_id,
            milestone_id,
            status,
            area_id,
            ..Default::default()
        },
    )
}

pub fn get_task(conn: &Connection, task_id: &str) -> Result<Option<Value>, DbError> {
    let sql = "SELECT
            t.*,
            a.name AS area_name,
            CASE
                WHEN t.assignee_kind = 'human' AND t.assignee_person_id = 'owner' THEN '대표'
                WHEN t.assignee_kind = 'human' AND t.assignee_person_id IS NOT NULL THEN COALESCE(hp.display_name, t.assignee_person_id)
                ELSE m.display_name
            END AS assignee_name,
            m.host_id AS assignee_host,
            CASE
                WHEN t.assignee_kind = 'human' THEN NULL
                ELSE ad.status
            END AS assignee_device_status,
            CASE
                WHEN t.assignee_kind = 'human' THEN NULL
                ELSE ad.last_seen_at
            END AS assignee_device_last_seen_at,
            COALESCE(ms.title, t.milestone_id) AS milestone_title,
            (SELECT COUNT(*) FROM threads th WHERE th.task_id = t.task_id) AS thread_count,
            (SELECT COUNT(*) FROM task_comments tc WHERE tc.task_id = t.task_id) AS comment_count,
            pr.display_name AS proposed_by_name,
            CASE
                WHEN t.assignee_kind = 'human' AND t.assignee_person_id = 'owner' THEN '대표'
                WHEN t.assignee_kind = 'human' AND t.assignee_person_id IS NOT NULL THEN COALESCE(hp.display_name, t.assignee_person_id)
                ELSE ap.display_name
            END AS assignee_person
        FROM tasks t
        LEFT JOIN areas a ON a.area_id = t.area_id
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        LEFT JOIN devices ad ON ad.host_id = m.host_id
        LEFT JOIN people ap ON ap.person_id = ad.person_id
        LEFT JOIN people hp ON hp.person_id = t.assignee_person_id
        LEFT JOIN people pr ON pr.person_id = t.proposed_by_person_id
        LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
        WHERE t.task_id = ?";
    let row = query_one_map(conn, sql, &[SqlValue::Text(task_id.to_string())])?;
    let Some(mut task) = row.map(enrich_task_row) else {
        return Ok(None);
    };
    let cancelled_ids = if task
        .get("depends_on")
        .and_then(Value::as_array)
        .is_some_and(|deps| !deps.is_empty())
    {
        load_cancelled_task_ids(conn)?
    } else {
        HashSet::new()
    };
    attach_cancelled_dependencies(&mut task, &cancelled_ids);
    attach_device_presence(&mut task, now_ms());
    attach_block_reasons(conn, std::slice::from_mut(&mut task))?;
    Ok(Some(task))
}

pub fn create_task(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let title = data_str_trimmed(obj, "title");
    if title.is_empty() {
        return Err(DbError::Validation("Task title is required.".to_string()));
    }

    let req_project_id = data_opt_str(obj, "project_id").filter(|s| !s.is_empty());
    let area_ref = data_str_trimmed(obj, "area_id");
    let area = if area_ref.is_empty() {
        let target_pid = match req_project_id.clone() {
            Some(pid) => pid,
            None => default_project_id(conn)?.ok_or_else(|| {
                DbError::Validation("area_id or project_id is required.".to_string())
            })?,
        };
        ensure_default_all_area(conn, &target_pid)?
    } else {
        resolve_area_row(conn, &area_ref, req_project_id.as_deref())?
            .ok_or_else(|| DbError::Validation(format!("Unknown area: {area_ref}")))?
    };

    let area_name = map_str(&area, "name").unwrap_or("").to_string();
    let area_id = map_str(&area, "area_id").unwrap_or("").to_string();
    let area_project_id = map_str(&area, "project_id").unwrap_or("").to_string();
    let area_branch = map_str(&area, "branch").unwrap_or("").to_string();
    let area_branch_mode = map_str(&area, "branch_mode").unwrap_or("two_tier").to_string();

    if area.get("approved_by").map(|v| v.is_null()).unwrap_or(true) {
        return Err(DbError::Validation(format!(
            "Area '{area_name}' is not approved yet (approved_by IS NULL)."
        )));
    }

    let project_id = req_project_id.unwrap_or_else(|| area_project_id.clone());
    if project_id != area_project_id {
        return Err(DbError::Validation(
            "area_id does not belong to the specified project_id.".to_string(),
        ));
    }

    let priority = data_opt_str(obj, "priority")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "P1".to_string());
    if !VALID_PRIORITIES.contains(&priority.as_str()) {
        return Err(DbError::Validation(format!("Invalid priority: {priority}")));
    }

    let status = data_opt_str(obj, "status")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "queued".to_string());
    if !VALID_TASK_STATUSES.contains(&status.as_str()) {
        return Err(DbError::Validation(format!("Invalid task status: {status}")));
    }

    let task_id = data_opt_str(obj, "task_id")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| new_id("T-"));

    let depends_on = match obj.get("depends_on") {
        None | Some(Value::Null) => Vec::new(),
        Some(raw) => validate_and_resolve_depends_on(conn, &task_id, raw, None, None)?,
    };

    let start_at = parse_optional_int(obj.get("start_at"), "start_at")?;
    let due_at = parse_optional_int(obj.get("due_at"), "due_at")?;
    validate_date_range(start_at, due_at)?;
    let sort_order = parse_sort_order(obj.get("sort_order"), 0)?;

    let parent_task_id = data_opt_str(obj, "parent_task_id").filter(|s| !s.is_empty());
    if parent_task_id.as_deref() == Some(task_id.as_str()) {
        return Err(DbError::Validation(
            "parent_task_id cannot reference the task itself.".to_string(),
        ));
    }

    let ts = now_ms();
    let created_by = data_opt_str(obj, "created_by")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "human".to_string());
    let branch = match data_opt_str(obj, "branch") {
        Some(b) => b,
        None => {
            if area_branch_mode == "direct" {
                area_branch
            } else {
                format!("task/{task_id}")
            }
        }
    };

    let milestone_id = data_opt_str(obj, "milestone_id").filter(|s| !s.is_empty());
    if let Some(mid) = milestone_id.as_deref() {
        let ms_row = query_one_map(
            conn,
            "SELECT project_id FROM milestones WHERE milestone_id = ?",
            &[SqlValue::Text(mid.to_string())],
        )?
        .ok_or_else(|| DbError::Validation(format!("Unknown milestone_id: {mid}")))?;
        if map_str(&ms_row, "project_id").unwrap_or("") != project_id {
            return Err(DbError::BadRequest(
                "milestone_id does not belong to the task's project".to_string(),
            ));
        }
    }
    let raw_assignee_id = data_opt_str(obj, "assignee_id").filter(|s| !s.trim().is_empty());
    let raw_assignee_kind = data_opt_str(obj, "assignee_kind").map(|s| s.trim().to_string());
    let raw_assignee_person_id =
        data_opt_str(obj, "assignee_person_id").filter(|s| !s.trim().is_empty());
    if let Some(ref kind) = raw_assignee_kind {
        if !kind.is_empty() && !VALID_ASSIGNEE_KINDS.contains(&kind.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid assignee_kind: {kind} (expected 'agent' or 'human')."
            )));
        }
    }
    let (assignee_id, assignee_kind, assignee_person_id) =
        if raw_assignee_kind.as_deref() == Some("human") || raw_assignee_person_id.is_some() {
            if raw_assignee_id.is_some() {
                return Err(DbError::Validation(
                    "에이전트 담당자(assignee_id)와 사람 담당자(assignee_person_id)를 동시에 지정할 수 없습니다."
                        .to_string(),
                ));
            }
            if raw_assignee_kind.as_deref() == Some("agent") {
                return Err(DbError::Validation(
                    "assignee_kind='agent'일 때는 assignee_person_id를 지정할 수 없습니다."
                        .to_string(),
                ));
            }
            let pid = raw_assignee_person_id.ok_or_else(|| {
                DbError::Validation(
                    "사람 담당자(assignee_person_id)를 선택해 주세요.".to_string(),
                )
            })?;
            let valid_pid = validate_human_person_id(conn, &pid, &project_id)?;
            (None, "human".to_string(), Some(valid_pid))
        } else {
            (raw_assignee_id, "agent".to_string(), None)
        };
    let verifier_id = data_opt_str(obj, "verifier_id").filter(|s| !s.is_empty());
    let attempt = parse_optional_int(obj.get("attempt"), "attempt")?.unwrap_or(0);
    let broker_msg_id = parse_optional_int(obj.get("broker_msg_id"), "broker_msg_id")?;
    let fork_id = data_opt_str(obj, "fork_id");
    let target_head = data_opt_str(obj, "target_head");
    let (target_head_source, target_head_at, target_head_stage) =
        if is_meaningful_target_head(target_head.as_deref()).is_some() {
            let src = if is_human_assignment_actor(&created_by) {
                "human"
            } else if created_by.trim().eq_ignore_ascii_case("pt") {
                "pt"
            } else {
                "agent"
            };
            (Some(src), Some(ts), Some("work"))
        } else {
            (None, None, None)
        };
    let pr_number = parse_optional_int(obj.get("pr_number"), "pr_number")?;
    let merge_sha = data_opt_str(obj, "merge_sha");
    let lease_until = parse_optional_int(obj.get("lease_until"), "lease_until")?;
    let last_heartbeat = parse_optional_int(obj.get("last_heartbeat"), "last_heartbeat")?;
    let reworks = parse_optional_int(obj.get("reworks"), "reworks")?.unwrap_or(0);
    let close_reason = data_opt_str(obj, "close_reason");

    // UXI-R01: task detail fields (description / spec / issue / acceptance criteria)
    let description = data_opt_str(obj, "description").unwrap_or_default();
    let spec_url = data_opt_str(obj, "spec_url");
    let spec_path = data_opt_str(obj, "spec_path");
    let issue_url = data_opt_str(obj, "issue_url");
    let issue_number = parse_optional_int(obj.get("issue_number"), "issue_number")?;
    let acceptance_criteria = parse_acceptance_criteria(obj.get("acceptance_criteria"))?;
    let ac_json = acceptance_criteria
        .as_ref()
        .map(|arr| serde_json::to_string(arr).unwrap_or_else(|_| "[]".to_string()));

    let deps_json = serde_json::to_string(&depends_on).unwrap_or_else(|_| "[]".to_string());
    let audit_detail = json!({
        "title": title,
        "area_id": area_id,
        "milestone_id": milestone_id,
        "priority": priority,
        "status": status,
        "description": description,
        "spec_path": spec_path,
        "spec_url": spec_url,
        "issue_number": issue_number,
        "issue_url": issue_url,
        "acceptance_criteria": acceptance_criteria.clone().unwrap_or_default(),
    })
    .to_string();

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO tasks (
                task_id, project_id, milestone_id, area_id, parent_task_id,
                title, priority, start_at, due_at, depends_on, sort_order,
                assignee_id, assignee_kind, assignee_person_id, verifier_id,
                status, attempt, broker_msg_id, fork_id, target_head, branch,
                pr_number, merge_sha, lease_until, last_heartbeat, last_progress_at, reworks,
                close_reason, created_by, created_at, updated_at,
                description, spec_url, spec_path, issue_url, issue_number,
                acceptance_criteria_json,
                target_head_source, target_head_at, target_head_stage
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9, ?10, ?11,
                ?12, ?13, ?14, ?15,
                ?16, ?17, ?18, ?19, ?20, ?21,
                ?22, ?23, ?24, ?25, ?26, ?27,
                ?28, ?29, ?30, ?31,
                ?32, ?33, ?34, ?35, ?36,
                ?37,
                ?38, ?39, ?40
            )",
            rusqlite::params![
                task_id,
                project_id,
                milestone_id,
                area_id,
                parent_task_id,
                title,
                priority,
                start_at,
                due_at,
                deps_json,
                sort_order,
                assignee_id,
                assignee_kind,
                assignee_person_id,
                verifier_id,
                status,
                attempt,
                broker_msg_id,
                fork_id,
                target_head,
                branch,
                pr_number,
                merge_sha,
                lease_until,
                last_heartbeat,
                ts,
                reworks,
                close_reason,
                created_by,
                ts,
                ts,
                description,
                spec_url,
                spec_path,
                issue_url,
                issue_number,
                ac_json,
                target_head_source,
                target_head_at,
                target_head_stage,
            ],
        )?;
        c.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![task_id, ts, created_by, "created", audit_detail],
        )?;
        Ok(())
    })?;

    get_task(conn, &task_id)?.ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))
}

pub fn update_task(
    conn: &Connection,
    task_id: &str,
    data: &Value,
    actor: &str,
) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let expected_version = parse_optional_int(obj.get("expected_version"), "expected_version")?;
    if let Some(v) = expected_version {
        if v < 1 {
            return Err(DbError::Validation(
                "expected_version must be an integer >= 1.".to_string(),
            ));
        }
    }

    with_transaction(conn, |conn| {
        let existing = query_one_map(
            conn,
            "SELECT * FROM tasks WHERE task_id = ?",
            &[SqlValue::Text(task_id.to_string())],
        )?
        .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;

        let current_version = map_i64(&existing, "version").unwrap_or(1);
        if let Some(expected) = expected_version {
            if current_version != expected {
                return Err(DbError::Conflict(format!(
                    "Task was updated concurrently (expected version {expected}, current {current_version}); please re-read and retry."
                )));
            }
        }

        let existing_project_id = map_str(&existing, "project_id").unwrap_or("").to_string();

        let mut update_cols: Vec<&str> = Vec::new();
        let mut update_vals: Vec<SqlValue> = Vec::new();
        let mut changes: Map<String, Value> = Map::new();

        if obj.contains_key("title") {
            let title = data_str_trimmed(obj, "title");
            if title.is_empty() {
                return Err(DbError::Validation("Task title cannot be empty.".to_string()));
            }
            let old = map_str(&existing, "title").unwrap_or("");
            if title != old {
                changes.insert("title".into(), json!({"from": old, "to": title}));
            }
            update_cols.push("title");
            update_vals.push(SqlValue::Text(title));
        }

        if obj.contains_key("milestone_id") {
            let raw_ms = data_str_trimmed(obj, "milestone_id");
            let ms_id = if raw_ms.is_empty() {
                None
            } else {
                let ms_row = query_one_map(
                    conn,
                    "SELECT project_id FROM milestones WHERE milestone_id = ?",
                    &[SqlValue::Text(raw_ms.clone())],
                )?
                .ok_or_else(|| DbError::Validation(format!("Unknown milestone_id: {raw_ms}")))?;
                if map_str(&ms_row, "project_id").unwrap_or("") != existing_project_id {
                    return Err(DbError::BadRequest(
                        "milestone_id does not belong to the task's project".to_string(),
                    ));
                }
                Some(raw_ms)
            };
            let old = map_str(&existing, "milestone_id").map(|s| s.to_string());
            if ms_id != old {
                changes.insert("milestone_id".into(), json!({"from": old, "to": ms_id}));
            }
            update_cols.push("milestone_id");
            update_vals.push(opt_text_sql(ms_id));
        }

        if obj.contains_key("parent_task_id") {
            let raw_parent = data_str_trimmed(obj, "parent_task_id");
            let parent_id = if raw_parent.is_empty() {
                None
            } else {
                if raw_parent == task_id {
                    return Err(DbError::Validation(
                        "parent_task_id cannot reference the task itself.".to_string(),
                    ));
                }
                let mut cur: Option<String> = Some(raw_parent.clone());
                let mut visited: HashSet<String> = HashSet::new();
                visited.insert(task_id.to_string());
                while let Some(c_id) = cur {
                    if visited.contains(&c_id) {
                        return Err(DbError::Validation(
                            "Cyclic parent_task_id relationship is not allowed.".to_string(),
                        ));
                    }
                    visited.insert(c_id.clone());
                    let p_row = query_one_map(
                        conn,
                        "SELECT parent_task_id, project_id FROM tasks WHERE task_id = ?",
                        &[SqlValue::Text(c_id.clone())],
                    )?;
                    match p_row {
                        None => {
                            if c_id == raw_parent {
                                return Err(DbError::Validation(format!(
                                    "Unknown parent_task_id: {raw_parent}"
                                )));
                            }
                            break;
                        }
                        Some(pr) => {
                            if c_id == raw_parent
                                && map_str(&pr, "project_id").unwrap_or("") != existing_project_id
                            {
                                return Err(DbError::Validation(
                                    "parent_task_id must belong to the same project.".to_string(),
                                ));
                            }
                            cur = map_str(&pr, "parent_task_id").map(|s| s.to_string());
                        }
                    }
                }
                Some(raw_parent)
            };
            let old = map_str(&existing, "parent_task_id").map(|s| s.to_string());
            if parent_id != old {
                changes.insert("parent_task_id".into(), json!({"from": old, "to": parent_id}));
            }
            update_cols.push("parent_task_id");
            update_vals.push(opt_text_sql(parent_id));
        }

        if obj.contains_key("area_id") {
            let area_ref = data_str_trimmed(obj, "area_id");
            if area_ref.is_empty() {
                return Err(DbError::Validation("area_id cannot be empty.".to_string()));
            }
            let area = resolve_area_row(conn, &area_ref, Some(&existing_project_id))?
                .ok_or_else(|| DbError::Validation(format!("Unknown area: {area_ref}")))?;
            let area_name = map_str(&area, "name").unwrap_or("").to_string();
            if area.get("approved_by").map(|v| v.is_null()).unwrap_or(true) {
                return Err(DbError::Validation(format!(
                    "Area '{area_name}' is not approved yet (approved_by IS NULL)."
                )));
            }
            if map_str(&area, "project_id").unwrap_or("") != existing_project_id {
                return Err(DbError::Validation(
                    "area_id does not belong to the task's project.".to_string(),
                ));
            }
            let new_aid = map_str(&area, "area_id").unwrap_or("").to_string();
            let old = map_str(&existing, "area_id").unwrap_or("");
            if new_aid != old {
                changes.insert("area_id".into(), json!({"from": old, "to": new_aid}));
            }
            update_cols.push("area_id");
            update_vals.push(SqlValue::Text(new_aid));
        }

        if obj.contains_key("assignee_id")
            || obj.contains_key("assignee_kind")
            || obj.contains_key("assignee_person_id")
        {
            let old_assignee = map_str(&existing, "assignee_id").map(|s| s.to_string());
            let old_kind = map_str(&existing, "assignee_kind")
                .unwrap_or("agent")
                .to_string();
            let old_person = map_str(&existing, "assignee_person_id").map(|s| s.to_string());

            let has_kind = obj.contains_key("assignee_kind");
            let has_person = obj.contains_key("assignee_person_id");
            let has_agent = obj.contains_key("assignee_id");

            let req_kind_raw = if has_kind {
                Some(data_str_trimmed(obj, "assignee_kind"))
            } else {
                None
            };
            if let Some(ref k) = req_kind_raw {
                if !k.is_empty() && !VALID_ASSIGNEE_KINDS.contains(&k.as_str()) {
                    return Err(DbError::Validation(format!(
                        "Invalid assignee_kind: {k} (expected 'agent' or 'human')."
                    )));
                }
            }
            let req_agent_opt = if has_agent {
                let s = data_str_trimmed(obj, "assignee_id");
                Some(if s.is_empty() { None } else { Some(s) })
            } else {
                None
            };
            let req_person_opt = if has_person {
                let s = data_str_trimmed(obj, "assignee_person_id");
                Some(if s.is_empty() { None } else { Some(s) })
            } else {
                None
            };

            let req_agent_nonempty = matches!(&req_agent_opt, Some(Some(_)));
            let req_person_nonempty = matches!(&req_person_opt, Some(Some(_)));
            if req_agent_nonempty && req_person_nonempty {
                return Err(DbError::Validation(
                    "에이전트 담당자(assignee_id)와 사람 담당자(assignee_person_id)를 동시에 지정할 수 없습니다."
                        .to_string(),
                ));
            }
            if req_kind_raw.as_deref() == Some("human") && req_agent_nonempty {
                return Err(DbError::Validation(
                    "assignee_kind='human'일 때는 assignee_id를 지정할 수 없습니다.".to_string(),
                ));
            }
            if req_kind_raw.as_deref() == Some("agent") && req_person_nonempty {
                return Err(DbError::Validation(
                    "assignee_kind='agent'일 때는 assignee_person_id를 지정할 수 없습니다."
                        .to_string(),
                ));
            }

            let (new_assignee, new_kind, new_person, clear_agent_lease) =
                if req_kind_raw.as_deref() == Some("human") || req_person_nonempty {
                    let target_person = match req_person_opt {
                        Some(Some(p)) => p,
                        Some(None) => {
                            return Err(DbError::Validation(
                                "사람 담당자(assignee_person_id)를 선택해 주세요.".to_string(),
                            ));
                        }
                        None => old_person.clone().ok_or_else(|| {
                            DbError::Validation(
                                "사람 담당자(assignee_person_id)를 선택해 주세요.".to_string(),
                            )
                        })?,
                    };
                    let valid_person =
                        validate_human_person_id(conn, &target_person, &existing_project_id)?;
                    (None, "human".to_string(), Some(valid_person), true)
                } else if req_agent_nonempty {
                    let raw_assignee = req_agent_opt.flatten().unwrap();
                    if query_one_map(
                        conn,
                        "SELECT 1 AS x FROM members WHERE peer_id = ?",
                        &[SqlValue::Text(raw_assignee.clone())],
                    )?
                    .is_none()
                    {
                        return Err(DbError::Validation(format!(
                            "Unknown assignee_id: {raw_assignee}"
                        )));
                    }
                    (Some(raw_assignee), "agent".to_string(), None, false)
                } else if matches!(req_kind_raw.as_deref(), Some(""))
                    || matches!(req_agent_opt, Some(None))
                    || matches!(req_person_opt, Some(None))
                {
                    (None, "agent".to_string(), None, old_kind == "human")
                } else {
                    // e.g. assignee_kind = "agent" with no assignee_id supplied
                    (old_assignee.clone(), "agent".to_string(), None, false)
                };

            if new_assignee != old_assignee {
                changes.insert(
                    "assignee_id".into(),
                    json!({"from": old_assignee, "to": new_assignee}),
                );
            }
            if new_kind != old_kind {
                changes.insert(
                    "assignee_kind".into(),
                    json!({"from": old_kind, "to": new_kind}),
                );
            }
            if new_person != old_person {
                changes.insert(
                    "assignee_person_id".into(),
                    json!({"from": old_person, "to": new_person}),
                );
            }
            update_cols.push("assignee_id");
            update_vals.push(opt_text_sql(new_assignee));
            update_cols.push("assignee_kind");
            update_vals.push(SqlValue::Text(new_kind));
            update_cols.push("assignee_person_id");
            update_vals.push(opt_text_sql(new_person));
            if clear_agent_lease {
                update_cols.push("lease_until");
                update_vals.push(SqlValue::Null);
                update_cols.push("broker_msg_id");
                update_vals.push(SqlValue::Null);
            }
        }

        if obj.contains_key("priority") {
            let priority = data_opt_str(obj, "priority").unwrap_or_default();
            if !VALID_PRIORITIES.contains(&priority.as_str()) {
                return Err(DbError::Validation(format!("Invalid priority: {priority}")));
            }
            let old = map_str(&existing, "priority").unwrap_or("");
            if priority != old {
                changes.insert("priority".into(), json!({"from": old, "to": priority}));
            }
            update_cols.push("priority");
            update_vals.push(SqlValue::Text(priority));
        }

        let old_start = map_i64(&existing, "start_at");
        let old_due = map_i64(&existing, "due_at");
        let mut eff_start = old_start;
        let mut eff_due = old_due;

        if obj.contains_key("start_at") {
            eff_start = parse_optional_int(obj.get("start_at"), "start_at")?;
            if eff_start != old_start {
                changes.insert("start_at".into(), json!({"from": old_start, "to": eff_start}));
            }
            update_cols.push("start_at");
            update_vals.push(opt_int_sql(eff_start));
        }
        if obj.contains_key("due_at") {
            eff_due = parse_optional_int(obj.get("due_at"), "due_at")?;
            if eff_due != old_due {
                changes.insert("due_at".into(), json!({"from": old_due, "to": eff_due}));
            }
            update_cols.push("due_at");
            update_vals.push(opt_int_sql(eff_due));
        }
        validate_date_range(eff_start, eff_due)?;

        if let Some(raw_deps) = obj.get("depends_on") {
            let old_deps = parse_json_str(existing.get("depends_on"), Value::Array(Vec::new()));
            let existing_deps: Vec<String> = old_deps
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            let deps = validate_and_resolve_depends_on_update(
                conn,
                task_id,
                raw_deps,
                &existing_deps,
                None,
                None,
            )?;
            let new_deps_val = Value::from(deps.clone());
            if new_deps_val != old_deps {
                changes.insert(
                    "depends_on".into(),
                    json!({"from": old_deps, "to": new_deps_val}),
                );
            }
            update_cols.push("depends_on");
            update_vals.push(SqlValue::Text(
                serde_json::to_string(&deps).unwrap_or_else(|_| "[]".to_string()),
            ));
        }

        if obj.contains_key("sort_order") {
            let raw_sort = obj.get("sort_order");
            match raw_sort {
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
                _ => {}
            }
            let sort_order = parse_sort_order(raw_sort, 0)?;
            let old_sort = map_i64(&existing, "sort_order").unwrap_or(0);
            if sort_order != old_sort {
                changes.insert(
                    "sort_order".into(),
                    json!({"from": old_sort, "to": sort_order}),
                );
            }
            update_cols.push("sort_order");
            update_vals.push(SqlValue::Integer(sort_order));
        }

        // UXI-R01: description / spec / issue / acceptance_criteria updates
        if obj.contains_key("description") {
            let description = data_opt_str(obj, "description").unwrap_or_default();
            let old = map_str(&existing, "description").unwrap_or("");
            if description != old {
                changes.insert("description".into(), json!({"from": old, "to": description}));
            }
            update_cols.push("description");
            update_vals.push(SqlValue::Text(description));
        }

        for (key, col) in [("spec_url", "spec_url"), ("spec_path", "spec_path"), ("issue_url", "issue_url")] {
            if obj.contains_key(key) {
                let new_val = data_opt_str(obj, key);
                let old = map_str(&existing, col).map(|s| s.to_string());
                if new_val != old {
                    changes.insert(key.into(), json!({"from": old, "to": new_val}));
                }
                update_cols.push(col);
                update_vals.push(opt_text_sql(new_val));
            }
        }

        if obj.contains_key("issue_number") {
            let new_num = parse_optional_int(obj.get("issue_number"), "issue_number")?;
            let old = map_i64(&existing, "issue_number");
            if new_num != old {
                changes.insert("issue_number".into(), json!({"from": old, "to": new_num}));
            }
            update_cols.push("issue_number");
            update_vals.push(opt_int_sql(new_num));
        }

        if obj.contains_key("acceptance_criteria") {
            let new_criteria = parse_acceptance_criteria(obj.get("acceptance_criteria"))?
                .unwrap_or_default();
            let old_criteria =
                parse_acceptance_criteria(existing.get("acceptance_criteria_json"))?
                    .unwrap_or_default();
            if new_criteria != old_criteria {
                changes.insert(
                    "acceptance_criteria".into(),
                    json!({"from": old_criteria, "to": new_criteria}),
                );
            }
            update_cols.push("acceptance_criteria_json");
            update_vals.push(SqlValue::Text(
                serde_json::to_string(&new_criteria).unwrap_or_else(|_| "[]".to_string()),
            ));
        }

        if !update_cols.is_empty() {
            let ts = now_ms();
            let actor_clean = {
                let s = actor.trim();
                if s.is_empty() { "human" } else { s }
            };
            let schedule_fields = [
                "start_at",
                "due_at",
                "sort_order",
                "parent_task_id",
                "depends_on",
                "milestone_id",
            ];
            let is_schedule = if !changes.is_empty() {
                changes.keys().any(|k| schedule_fields.contains(&k.as_str()))
            } else {
                update_cols.iter().any(|k| schedule_fields.contains(k))
            };
            let event_name = if is_schedule {
                "schedule_updated"
            } else {
                "updated"
            };

            let cas_version = expected_version.unwrap_or(current_version);
            let mut set_clauses: Vec<String> =
                update_cols.iter().map(|c| format!("{c} = ?")).collect();
            set_clauses.push("updated_at = ?".to_string());
            set_clauses.push("version = version + 1".to_string());
            update_vals.push(SqlValue::Integer(ts));
            update_vals.push(SqlValue::Text(task_id.to_string()));
            update_vals.push(SqlValue::Integer(cas_version));
            let sql = format!(
                "UPDATE tasks SET {} WHERE task_id = ? AND version = ?",
                set_clauses.join(", ")
            );

            let affected = conn.execute(&sql, params_from_iter(update_vals.iter()))?;
            if affected != 1 {
                let actual = query_one_map(
                    conn,
                    "SELECT version FROM tasks WHERE task_id = ?",
                    &[SqlValue::Text(task_id.to_string())],
                )?;
                return match actual {
                    Some(row) => {
                        let cur = map_i64(&row, "version").unwrap_or(1);
                        Err(DbError::Conflict(format!(
                            "Task was updated concurrently (expected version {cas_version}, current {cur}); please re-read and retry."
                        )))
                    }
                    None => Err(DbError::NotFound(format!("Task not found: {task_id}"))),
                };
            }
            if !changes.is_empty() {
                let detail = json!({"changes": changes}).to_string();
                conn.execute(
                    "INSERT INTO task_audit (task_id, at, actor, event, detail)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![task_id, ts, actor_clean, event_name, detail],
                )?;
            }
        }

        get_task(conn, task_id)?.ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))
    })
}

/// Return the lease a task should carry after moving to `new_status`.
///
/// A lease belongs to the status it was issued for. Carrying it over would let the
/// watchdog requeue a task that a human or a rework verdict has just restarted.
/// Tasks without a lease (never picked up by an agent) stay without one.
pub(crate) fn lease_after_status_change(
    old_status: &str,
    new_status: &str,
    lease_until: Option<i64>,
    now: i64,
) -> Option<i64> {
    if old_status == new_status {
        return lease_until;
    }
    lease_until
        .and_then(|_| crate::state_machine::compute_lease_until(new_status, now, "coding"))
}

/// Return whether moving a task from `old_status` to `new_status` should lower a
/// verifying-stage non-human `target_head_stage` back to `'work'`.
///
/// Leaving `verifying` or `verified` to return to a working/blocked state keeps `target_head`
/// while marking it pre-verifying so the next round can submit a new commit cleanly.
/// Queue transitions (`queued`/`requeued`) are excluded because they use the existing clear rule,
/// and terminal states are excluded because the task is finished.
pub(crate) fn should_lower_target_head_stage(old_status: &str, new_status: &str) -> bool {
    matches!(old_status, "verifying" | "verified")
        && !matches!(new_status, "verifying" | "verified")
        && !crate::state_machine::TERMINAL_STATES.contains(&new_status)
        && !matches!(new_status, "queued" | "requeued")
}

pub fn transition_task(
    conn: &Connection,
    task_id: &str,
    new_status: &str,
    actor: &str,
    close_reason: Option<&str>,
    assignee_id: Option<&str>,
    priority: Option<&str>,
) -> Result<Value, DbError> {
    if !VALID_TASK_STATUSES.contains(&new_status) {
        return Err(DbError::Validation(format!(
            "Invalid task status: {new_status}"
        )));
    }
    if let Some(p) = priority {
        if !VALID_PRIORITIES.contains(&p) {
            return Err(DbError::Validation(format!("Invalid priority: {p}")));
        }
    }

    let existing = query_one_map(
        conn,
        "SELECT * FROM tasks WHERE task_id = ?",
        &[SqlValue::Text(task_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;

    let old_status = map_str(&existing, "status").unwrap_or("").to_string();
    let existing_attempt = map_i64(&existing, "attempt").unwrap_or(0);
    let existing_close_reason = map_str(&existing, "close_reason").map(|s| s.to_string());
    let existing_assignee = map_str(&existing, "assignee_id").map(|s| s.to_string());
    let existing_assignee_kind = map_str(&existing, "assignee_kind")
        .unwrap_or("agent")
        .to_string();
    let existing_assignee_person = map_str(&existing, "assignee_person_id").map(|s| s.to_string());
    let existing_is_human = is_human_assignee_map(&existing);
    let existing_priority = map_str(&existing, "priority").unwrap_or("P1").to_string();
    let existing_project_id = map_str(&existing, "project_id").unwrap_or("").to_string();
    let existing_area_id = map_str(&existing, "area_id").unwrap_or("").to_string();
    let existing_milestone_id = map_str(&existing, "milestone_id").map(|s| s.to_string());
    let existing_title = map_str(&existing, "title").unwrap_or("").to_string();
    let existing_is_unapproved = is_unapproved_proposal(&Value::Object(existing.clone()));

    // Prevent non-human actors (agents) from taking over a human-assigned task via transition_task.
    if assignee_id.is_some_and(|a| !a.trim().is_empty())
        && existing_is_human
        && !is_human_actor(actor)
    {
        check_not_human_assigned(conn, task_id)?;
    }

    // Back in the queue, or restarted after a block, the task gets a new run; evidence of
    // the old one comes too late.
    let ends_run = matches!(new_status, "queued" | "requeued")
        || (old_status == "blocked" && matches!(new_status, "dispatched" | "accepted" | "running"));
    let lowers_target_head_stage =
        should_lower_target_head_stage(&old_status, new_status) && !ends_run;
    let ended_fork_id = map_str(&existing, "fork_id").filter(|_| ends_run);

    let ts = now_ms();
    let new_attempt = existing_attempt + if new_status == "requeued" { 1 } else { 0 };
    let effective_close_reason = if matches!(new_status, "cancelled" | "human_closed") {
        close_reason.map(|s| s.to_string())
    } else {
        existing_close_reason
    };
    let explicit_new_assignee = assignee_id.map(str::trim).filter(|a| !a.is_empty());
    let clears_agent_assignee = matches!(new_status, "queued" | "requeued")
        && matches!(
            old_status.as_str(),
            "dispatched" | "accepted" | "running" | "verifying" | "verified"
        )
        && explicit_new_assignee.is_none()
        && !existing_is_human;
    let (effective_assignee, effective_assignee_kind, effective_assignee_person, effective_is_human) =
        match explicit_new_assignee {
            Some(a) => (Some(a.to_string()), "agent".to_string(), None, false),
            None if clears_agent_assignee => (None, "agent".to_string(), None, false),
            None => (
                existing_assignee.clone(),
                existing_assignee_kind,
                existing_assignee_person,
                existing_is_human,
            ),
        };
    let effective_priority = priority
        .map(|s| s.to_string())
        .unwrap_or_else(|| existing_priority.clone());
    let effective_lease = if effective_is_human {
        None
    } else {
        lease_after_status_change(&old_status, new_status, map_i64(&existing, "lease_until"), ts)
    };

    let mut audit_detail = Map::new();
    audit_detail.insert("from".into(), Value::from(old_status.clone()));
    audit_detail.insert("to".into(), Value::from(new_status));
    if let Some(cr) = close_reason {
        audit_detail.insert("close_reason".into(), Value::from(cr));
    }
    if effective_assignee != existing_assignee {
        if let Some(prev) = existing_assignee.as_deref().filter(|s| !s.is_empty()) {
            audit_detail.insert("previous_assignee_id".into(), Value::from(prev));
        }
        audit_detail.insert(
            "assignee_id".into(),
            effective_assignee
                .as_deref()
                .map(Value::from)
                .unwrap_or(Value::Null),
        );
    }
    if let Some(p) = priority {
        if existing_priority != p {
            audit_detail.insert("priority".into(), Value::from(p));
        }
    }
    if let Some(fork_id) = ended_fork_id {
        audit_detail.insert("previous_fork_id".into(), Value::from(fork_id));
    }
    let audit_detail_str = Value::Object(audit_detail).to_string();

    let mut auto_thread_id: Option<String> = None;

    with_transaction(conn, |c| {
        c.execute(
            "UPDATE tasks
             SET status = ?1,
                 attempt = ?2,
                 close_reason = ?3,
                 assignee_id = ?4,
                 assignee_kind = ?5,
                 assignee_person_id = ?6,
                 priority = ?7,
                 lease_until = ?8,
                 fork_id = CASE WHEN ?9 THEN NULL ELSE fork_id END,
                 fork_id_host = CASE WHEN ?9 THEN NULL ELSE fork_id_host END,
                 fork_id_at = CASE WHEN ?9 THEN NULL ELSE fork_id_at END,
                 target_head = CASE WHEN ?9 AND (target_head_source IS NULL OR target_head_source != 'human') THEN NULL ELSE target_head END,
                 target_head_source = CASE WHEN ?9 AND (target_head_source IS NULL OR target_head_source != 'human') THEN NULL ELSE target_head_source END,
                 target_head_host = CASE WHEN ?9 AND (target_head_source IS NULL OR target_head_source != 'human') THEN NULL ELSE target_head_host END,
                 target_head_at = CASE WHEN ?9 AND (target_head_source IS NULL OR target_head_source != 'human') THEN NULL ELSE target_head_at END,
                 target_head_stage = CASE
                     WHEN ?9 AND (target_head_source IS NULL OR target_head_source != 'human') THEN NULL
                     WHEN ?12 AND (target_head_source IS NULL OR target_head_source != 'human') AND target_head_stage = 'verifying' THEN 'work'
                     ELSE target_head_stage
                 END,
                 updated_at = ?10,
                 last_progress_at = ?10,
                 version = version + 1
             WHERE task_id = ?11",
            rusqlite::params![
                new_status,
                new_attempt,
                effective_close_reason,
                effective_assignee,
                effective_assignee_kind,
                effective_assignee_person,
                effective_priority,
                effective_lease,
                ends_run,
                ts,
                task_id,
                lowers_target_head_stage,
            ],
        )?;
        c.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, ?3, 'transition', ?4)",
            rusqlite::params![task_id, ts, actor, audit_detail_str],
        )?;

        if new_status == "blocked" {
            let open_blocker = query_one_map(
                c,
                "SELECT thread_id FROM threads
                 WHERE task_id = ?
                   AND kind = 'blocker'
                   AND status IN ('open', 'needs_human')
                 LIMIT 1",
                &[SqlValue::Text(task_id.to_string())],
            )?;
            if open_blocker.is_none() {
                let tid = new_id("THR-");
                let related_json = json!([existing_area_id]).to_string();
                let thr_title = format!("[blocked] {existing_title}");
                c.execute(
                    "INSERT INTO threads (
                        thread_id, project_id, area_id, related_areas, milestone_id,
                        task_id, kind, severity, status, title, created_by,
                        waiting_on, created_at, updated_at
                    ) VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6, 'blocker', 'critical', 'needs_human', ?7, 'teamd',
                        'human', ?8, ?9
                    )",
                    rusqlite::params![
                        tid,
                        existing_project_id,
                        existing_area_id,
                        related_json,
                        existing_milestone_id,
                        task_id,
                        thr_title,
                        ts,
                        ts,
                    ],
                )?;
                let reason_text = close_reason.map(|s| s.to_string()).unwrap_or_else(|| {
                    format!(
                        "과제 {task_id}가 '{old_status}'에서 'blocked'로 전이되어 자동 개설되었습니다."
                    )
                });
                let evidence_ref = format!("task:{task_id}");
                c.execute(
                    "INSERT INTO thread_comments (
                        comment_id, thread_id, author, body, mentions, evidence_ref, created_at
                    ) VALUES (?1, ?2, ?3, ?4, '[]', ?5, ?6)",
                    rusqlite::params![new_id("CMT-"), tid, actor, reason_text, evidence_ref, ts],
                )?;
                auto_thread_id = Some(tid);
            }

            let reason_text = close_reason.map(str::trim).filter(|s| !s.is_empty());
            let worklog_body = match reason_text {
                Some(reason) => format!("Blocked 전이: {reason}"),
                None => format!("Blocked 전이: '{old_status}' 상태에서 blocked로 변경되었습니다."),
            };
            c.execute(
                "INSERT INTO task_comments (
                    comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind
                ) VALUES (?1, ?2, ?3, ?4, '[]', NULL, ?5, 'worklog')",
                rusqlite::params![new_id("CMT-"), task_id, actor, worklog_body, ts],
            )?;
        } else if old_status == "blocked" {
            let unblock_resolution = match close_reason.map(str::trim).filter(|s| !s.is_empty()) {
                Some(reason) => format!("차단 해제({new_status}): {reason}"),
                None => format!(
                    "과제 {task_id}가 'blocked'에서 '{new_status}'로 전이되어 차단 해제되었습니다."
                ),
            };
            c.execute(
                "UPDATE threads
                 SET status = 'resolved',
                     resolution = ?1,
                     decided_by = ?2,
                     decided_at = ?3,
                     waiting_on = 'none',
                     updated_at = ?4
                 WHERE task_id = ?5
                   AND kind = 'blocker'
                   AND created_by = 'teamd'
                   AND status IN ('open', 'needs_human')",
                rusqlite::params![unblock_resolution, actor, ts, ts, task_id],
            )?;
        }
        if new_status == "cancelled" && old_status != "cancelled" {
            notify_cancelled_dependency_dependents(
                c,
                task_id,
                &existing_project_id,
                existing_is_unapproved,
                actor,
                close_reason,
                ts,
            )?;
        }
        Ok(())
    })?;

    let mut updated = get_task(conn, task_id)?
        .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;
    if let Some(tid) = auto_thread_id {
        if let Some(map) = updated.as_object_mut() {
            map.insert("auto_thread_id".into(), Value::from(tid));
        }
    }
    Ok(updated)
}

/// Return the latest owner return feedback for a task currently back in `running` status
/// after a `verifying` handover (`member_check_return` comment / `owner_return` transition).
///
/// Returns `Ok(None)` when the task is not `running`, or when no return feedback occurred
/// after the latest transition into `verifying`.
pub fn latest_member_return_feedback(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<Value>, DbError> {
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM tasks WHERE task_id = ?1",
            [task_id],
            |r| r.get(0),
        )
        .optional()?;
    if status.as_deref() != Some("running") {
        return Ok(None);
    }

    let last_verifying: Option<(i64, i64)> = conn
        .query_row(
            "SELECT seq, at FROM task_audit
             WHERE task_id = ?1
               AND event = 'transition'
               AND json_extract(detail, '$.to') = 'verifying'
             ORDER BY seq DESC
             LIMIT 1",
            [task_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (last_verifying_seq, last_verifying_at) = last_verifying.unwrap_or((0, 0));

    let owner_return: Option<(String, i64, Option<String>)> = conn
        .query_row(
            "SELECT actor, at, json_extract(detail, '$.reason')
             FROM task_audit
             WHERE task_id = ?1
               AND seq > ?2
               AND event = 'transition'
               AND json_extract(detail, '$.to') = 'running'
               AND json_extract(detail, '$.via') = 'owner_return'
             ORDER BY seq DESC
             LIMIT 1",
            rusqlite::params![task_id, last_verifying_seq],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    if let Some((by, at, reason_opt)) = owner_return {
        if let Some(note) = reason_opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            return Ok(Some(json!({
                "note": note,
                "by": by,
                "at": at,
            })));
        }
        let comment: Option<(String, String, i64)> = conn
            .query_row(
                "SELECT body, author, created_at FROM task_comments
                 WHERE task_id = ?1
                   AND evidence_ref = 'member_check_return'
                   AND created_at >= ?2
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT 1",
                rusqlite::params![task_id, last_verifying_at],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((body, author, created_at)) = comment {
            let note = body.trim();
            if !note.is_empty() {
                return Ok(Some(json!({
                    "note": note,
                    "by": author,
                    "at": created_at,
                })));
            }
        }
        return Ok(None);
    }

    let comment: Option<(String, String, i64)> = conn
        .query_row(
            "SELECT body, author, created_at FROM task_comments
             WHERE task_id = ?1
               AND evidence_ref = 'member_check_return'
               AND created_at > ?2
             ORDER BY created_at DESC, rowid DESC
             LIMIT 1",
            rusqlite::params![task_id, last_verifying_at],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(comment.and_then(|(body, author, created_at)| {
        let note = body.trim();
        if note.is_empty() {
            None
        } else {
            Some(json!({
                "note": note,
                "by": author,
                "at": created_at,
            }))
        }
    }))
}

/// Hint shown when a task has a `fork_id` but no meaningful commit hash in `target_head`.
pub const TARGET_HEAD_HINT: &str = "git rev-parse HEAD의 커밋을 target_head로 알려 주세요";

/// Normalize a candidate `target_head` value.
///
/// Returns `None` when absent, blank, or equal (case-insensitive) to `"no-code"`.
pub fn is_meaningful_target_head(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("no-code") {
        return None;
    }
    Some(trimmed.to_string())
}

/// Return `true` when `task` carries a non-empty `fork_id` without a verifying-stage or
/// human-authored meaningful `target_head` (or without any meaningful `target_head` at all).
pub fn needs_target_head_hint(task: &Value) -> bool {
    let has_fork = task
        .get("fork_id")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if !has_fork {
        return false;
    }
    if is_meaningful_target_head(task.get("target_head").and_then(Value::as_str)).is_none() {
        return true;
    }
    let is_verifying = task.get("status").and_then(Value::as_str) == Some("verifying");
    let stage_verifying =
        task.get("target_head_stage").and_then(Value::as_str) == Some("verifying");
    let source_human = task.get("target_head_source").and_then(Value::as_str) == Some("human");
    is_verifying && !stage_verifying && !source_human
}

/// Record or update `target_head` and its source/stage metadata on a task.
///
/// - `stage`: optional explicit stage (`"work"` or `"verifying"`). When `None`, derived from the
///   task's current status (`"verifying"` if `status == "verifying"`, otherwise `"work"`).
/// - `source`: optional explicit source (`"pt"` or `"agent"` when `is_human == false`; `None`
///   defaults to `"agent"`). When `is_human == true`, `"human"` is always stored.
///
/// Returns `Ok(true)` if the row was updated, or `Ok(false)` if skipped (blank/`no-code`,
/// non-human call against a human-set value, non-human call on a `verified`/closed task, or unchanged).
#[allow(clippy::too_many_arguments)]
pub fn set_task_target_head(
    conn: &Connection,
    task_id: &str,
    target_head: &str,
    actor: &str,
    host_id: Option<&str>,
    is_human: bool,
    stage: Option<&str>,
    source: Option<&str>,
    ts: i64,
) -> Result<bool, DbError> {
    let Some(normalized) = is_meaningful_target_head(Some(target_head)) else {
        return Ok(false);
    };

    let effective_source = if is_human {
        "human"
    } else {
        match source.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            None | Some("") | Some("agent") => "agent",
            Some("pt") => "pt",
            Some(other) => {
                return Err(DbError::BadRequest(format!(
                    "Invalid target_head source: {other}"
                )));
            }
        }
    };

    let row = query_one_map(
        conn,
        "SELECT status, target_head, target_head_source, target_head_host, target_head_stage
         FROM tasks WHERE task_id = ?",
        &[SqlValue::Text(task_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;

    let status = map_str(&row, "status").unwrap_or("");
    let existing_head = map_str(&row, "target_head").map(str::to_string);
    let existing_source = map_str(&row, "target_head_source").map(str::to_string);
    let existing_host = map_str(&row, "target_head_host").map(str::to_string);
    let existing_stage = map_str(&row, "target_head_stage").map(str::to_string);

    let effective_stage = match stage.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("verifying") => "verifying",
        Some("work") => "work",
        None | Some("") => {
            if status == "verifying" {
                "verifying"
            } else {
                "work"
            }
        }
        Some(other) => {
            return Err(DbError::BadRequest(format!(
                "Invalid target_head stage: {other}"
            )));
        }
    };

    if !is_human {
        if existing_source.as_deref() == Some("human") {
            return Ok(false);
        }
        if status == "verified" || CLOSED_TASK_STATUSES.contains(&status) {
            return Ok(false);
        }
    }

    let clean_host = host_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let existing_meaningful = is_meaningful_target_head(existing_head.as_deref());
    if existing_meaningful.as_deref() == Some(normalized.as_str())
        && existing_source.as_deref() == Some(effective_source)
        && existing_host == clean_host
        && existing_stage.as_deref() == Some(effective_stage)
    {
        return Ok(false);
    }

    conn.execute(
        "UPDATE tasks
         SET target_head = ?1,
             target_head_source = ?2,
             target_head_host = ?3,
             target_head_at = ?4,
             target_head_stage = ?5,
             last_progress_at = ?6,
             updated_at = ?6
         WHERE task_id = ?7",
        rusqlite::params![
            normalized,
            effective_source,
            clean_host,
            ts,
            effective_stage,
            ts,
            task_id
        ],
    )?;

    if let Some(prev) = existing_meaningful {
        if prev != normalized {
            let detail = json!({
                "previous": prev,
                "next": normalized,
                "source": effective_source,
                "stage": effective_stage,
                "host_id": clean_host,
            })
            .to_string();
            conn.execute(
                "INSERT INTO task_audit (task_id, at, actor, event, detail)
                 VALUES (?1, ?2, ?3, 'target_head_updated', ?4)",
                rusqlite::params![task_id, ts, actor, detail],
            )?;
        }
    }

    Ok(true)
}

/// Find tasks matching `fork_id` within the reporter's owner scope.
///
/// - Active tasks (`queued`, `requeued`, `dispatched`, `accepted`, `running`, `blocked`,
///   `verifying`) are queried first. If one or more match, those active tasks are returned
///   (callers return `409` only when two or more active tasks match).
/// - When no active task matches, the most recently updated single finished task
///   (`verified`, `done`, `cancelled`, `human_closed`) in the same owner scope is returned
///   so idempotent/rework/late result handling continues to work.
/// - When `reporter_person_id` is `Some(pid)`, only tasks belonging to `pid` are returned.
/// - When `reporter_person_id` is `None` (owner reporter), only tasks not belonging to any
///   invited person are returned.
pub fn find_tasks_by_fork_id_for_reporter(
    conn: &Connection,
    fork_id: &str,
    reporter_person_id: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    let trimmed_fork = fork_id.trim();
    if trimmed_fork.is_empty() {
        return Ok(Vec::new());
    }
    let scoped_person = reporter_person_id
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (scope_sql, params) = match scoped_person {
        Some(pid) => (
            "(
                (t.assignee_kind = 'human' AND t.assignee_person_id = ?2)
                OR ad.person_id = ?2
                OR fd.person_id = ?2
            )",
            vec![
                SqlValue::Text(trimmed_fork.to_string()),
                SqlValue::Text(pid.to_string()),
            ],
        ),
        None => (
            "(
                (t.assignee_person_id IS NULL OR t.assignee_person_id = '' OR t.assignee_person_id = 'owner')
                AND ad.person_id IS NULL
                AND fd.person_id IS NULL
            )",
            vec![SqlValue::Text(trimmed_fork.to_string())],
        ),
    };

    let active_sql = format!(
        "SELECT t.*,
                a.name AS area_name,
                m.host_id AS assignee_host,
                ms.title AS milestone_title
         FROM tasks t
         LEFT JOIN areas a ON a.area_id = t.area_id
         LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
         LEFT JOIN members m ON m.peer_id = t.assignee_id
         LEFT JOIN devices ad ON ad.host_id = COALESCE(m.host_id, t.assignee_id)
         LEFT JOIN devices fd ON fd.host_id = t.fork_id_host
         WHERE TRIM(COALESCE(t.fork_id, '')) = ?1
           AND t.status IN ('queued', 'requeued', 'dispatched', 'accepted', 'running', 'blocked', 'verifying')
           AND {scope_sql}
         ORDER BY
           CASE
             WHEN t.status = 'verifying' THEN 0
             WHEN t.status = 'running' THEN 1
             ELSE 2
           END,
           t.updated_at DESC,
           t.task_id ASC"
    );

    let active_rows = query_maps(conn, &active_sql, &params)?;
    if !active_rows.is_empty() {
        return Ok(active_rows.into_iter().map(enrich_task_row).collect());
    }

    let finished_sql = format!(
        "SELECT t.*,
                a.name AS area_name,
                m.host_id AS assignee_host,
                ms.title AS milestone_title
         FROM tasks t
         LEFT JOIN areas a ON a.area_id = t.area_id
         LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
         LEFT JOIN members m ON m.peer_id = t.assignee_id
         LEFT JOIN devices ad ON ad.host_id = COALESCE(m.host_id, t.assignee_id)
         LEFT JOIN devices fd ON fd.host_id = t.fork_id_host
         WHERE TRIM(COALESCE(t.fork_id, '')) = ?1
           AND t.status IN ('verified', 'done', 'cancelled', 'human_closed')
           AND {scope_sql}
         ORDER BY t.updated_at DESC, t.task_id DESC
         LIMIT 1"
    );

    let finished_rows = query_maps(conn, &finished_sql, &params)?;
    Ok(finished_rows.into_iter().map(enrich_task_row).collect())
}

fn is_human_assignment_actor(actor: &str) -> bool {
    let lower = actor.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "human" | "user" | "pm" | "owner")
}

fn branch_contains_task_id(branch: &str, task_id: &str) -> bool {
    let bytes = branch.as_bytes();
    let tid_len = task_id.len();
    let mut start = 0;
    while let Some(rel) = branch[start..].find(task_id) {
        let abs = start + rel;
        let end = abs + tid_len;
        let left_ok = abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

fn latest_human_assignment_matches_host(
    conn: &Connection,
    task_id: &str,
    reporter_host_id: &str,
    fork_id_at: i64,
) -> Result<bool, DbError> {
    let row = query_one_map(
        conn,
        "SELECT at, actor, event, detail
         FROM task_audit
         WHERE task_id = ?
           AND (
             (event IN ('assigned', 'dispatched', 'transition')
              AND json_extract(detail, '$.assignee_id') IS NOT NULL
              AND TRIM(CAST(json_extract(detail, '$.assignee_id') AS TEXT)) != '')
             OR
             (event = 'updated'
              AND json_extract(detail, '$.changes.assignee_id.to') IS NOT NULL
              AND TRIM(CAST(json_extract(detail, '$.changes.assignee_id.to') AS TEXT)) != '')
           )
         ORDER BY seq DESC
         LIMIT 1",
        &[SqlValue::Text(task_id.to_string())],
    )?;

    let Some(row) = row else {
        return Ok(false);
    };
    let assigned_at = match map_i64(&row, "at") {
        Some(ts) => ts,
        None => return Ok(false),
    };
    let actor = map_str(&row, "actor").unwrap_or("");
    if !is_human_assignment_actor(actor) || fork_id_at < assigned_at {
        return Ok(false);
    }

    let detail = parse_json_str(row.get("detail"), Value::Null);
    let event = map_str(&row, "event").unwrap_or("");
    let assignee_id = if event == "updated" {
        detail
            .pointer("/changes/assignee_id/to")
            .and_then(Value::as_str)
    } else {
        detail.get("assignee_id").and_then(Value::as_str)
    }
    .map(str::trim)
    .filter(|s| !s.is_empty());

    let Some(assignee_id) = assignee_id else {
        return Ok(false);
    };
    if assignee_id == reporter_host_id {
        return Ok(true);
    }
    let member_host = query_one_map(
        conn,
        "SELECT host_id FROM members WHERE peer_id = ?",
        &[SqlValue::Text(assignee_id.to_string())],
    )?;
    Ok(member_host
        .as_ref()
        .and_then(|m| map_str(m, "host_id"))
        .is_some_and(|h| h == reporter_host_id))
}

/// Evaluate whether evidence matched by `fork_id` can be linked directly to `task`.
///
/// Rules are evaluated in top-down order (`가`–`바`):
/// - `가`: task has a meaningful verifying-stage `target_head` and it does not match `evidence_target_head` -> `false`
/// - `나`: task has a meaningful `target_head` and it matches `evidence_target_head` -> `true`
/// - `다`: `task.fork_id_host` equals `reporter_host_id` -> `true`
/// - `라`: latest human assignment assigned `task` to `reporter_host_id` with `fork_id_at >= assigned_at` -> `true`
/// - `마`: `evidence_branch` contains the full `task_id` on alphanumeric boundaries -> `true`
/// - `바`: otherwise -> `false`
///
/// When `task.target_head` is from an earlier stage (`'work'` or `NULL`, including create-time
/// human commits) and does not match `evidence_target_head`, it is treated as unset and
/// evaluation continues with `다`–`바`. (Human-authored commits remain protected from agent overwrite.)
pub fn evaluate_fork_id_link_rule(
    conn: &Connection,
    task: &Value,
    reporter_host_id: &str,
    evidence_target_head: &str,
    evidence_branch: Option<&str>,
) -> Result<bool, DbError> {
    let task_head = is_meaningful_target_head(task.get("target_head").and_then(Value::as_str));
    let ev_head = is_meaningful_target_head(Some(evidence_target_head));
    let stage_is_verifying =
        task.get("target_head_stage").and_then(Value::as_str) == Some("verifying");

    // 가 / 나
    if let Some(expected_head) = task_head.as_deref() {
        let matches = ev_head
            .as_deref()
            .is_some_and(|got| crate::evidence::heads_match(Some(got), Some(expected_head)));
        if matches {
            return Ok(true);
        }
        if stage_is_verifying {
            return Ok(false);
        }
    }

    let clean_reporter_host = reporter_host_id.trim();

    // 다
    if !clean_reporter_host.is_empty() {
        let task_fork_host = task
            .get("fork_id_host")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if task_fork_host == Some(clean_reporter_host) {
            return Ok(true);
        }
    }

    // 라
    let task_id = task
        .get("task_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let fork_id_at = task.get("fork_id_at").and_then(Value::as_i64);
    if !task_id.is_empty() && !clean_reporter_host.is_empty() {
        if let Some(fk_at) = fork_id_at {
            if latest_human_assignment_matches_host(conn, task_id, clean_reporter_host, fk_at)? {
                return Ok(true);
            }
        }
    }

    // 마
    if !task_id.is_empty() {
        if let Some(branch) = evidence_branch.map(str::trim).filter(|s| !s.is_empty()) {
            if branch_contains_task_id(branch, task_id) {
                return Ok(true);
            }
        }
    }

    // 바
    Ok(false)
}

pub fn list_task_audit(conn: &Connection, task_id: &str) -> Result<Vec<Value>, DbError> {
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM tasks WHERE task_id = ?",
        &[SqlValue::Text(task_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!("Task not found: {task_id}")));
    }
    let rows = query_maps(
        conn,
        "SELECT seq, task_id, at, actor, event, detail FROM task_audit WHERE task_id = ? ORDER BY seq ASC",
        &[SqlValue::Text(task_id.to_string())],
    )?;
    let mut out = Vec::with_capacity(rows.len());
    for mut r in rows {
        let fallback = r.get("detail").cloned().unwrap_or(Value::Null);
        let parsed = parse_json_str(r.get("detail"), fallback);
        r.insert("detail".into(), parsed);
        out.push(Value::Object(r));
    }
    Ok(out)
}

/// Unified chronological task timeline (UXI-R01): comments (typed by
/// `entry_kind`), audit events, and evidence records, sorted by `at` ascending.
pub fn get_task_timeline(conn: &Connection, task_id: &str) -> Result<Vec<Value>, DbError> {
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM tasks WHERE task_id = ?",
        &[SqlValue::Text(task_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!("Task not found: {task_id}")));
    }

    let mut entries: Vec<(i64, Value)> = Vec::new();

    // 1. Task comments (worklog / comment / blocker / decision)
    let comment_rows = query_maps(
        conn,
        "SELECT comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind,
                delivered_at, delivered_to, read_at, read_by
         FROM task_comments WHERE task_id = ? ORDER BY created_at ASC, comment_id ASC",
        &[SqlValue::Text(task_id.to_string())],
    )?;
    for mut r in comment_rows {
        let at = map_i64(&r, "created_at").unwrap_or(0);
        let mentions = parse_json_str(r.get("mentions"), Value::Array(Vec::new()));
        let kind = map_str(&r, "entry_kind").unwrap_or("comment").to_string();
        let delivered_at = map_i64(&r, "delivered_at");
        let read_at = map_i64(&r, "read_at");
        r.insert("mentions".into(), mentions);
        r.insert("type".into(), Value::from(kind));
        r.insert("at".into(), Value::from(at));
        r.insert(
            "delivery_status".into(),
            Value::from(comment_delivery_status(delivered_at, read_at)),
        );
        entries.push((at, Value::Object(r)));
    }

    // 2. Audit events
    for mut r in list_task_audit(conn, task_id)? {
        let at = r.get("at").and_then(Value::as_i64).unwrap_or(0);
        if let Some(obj) = r.as_object_mut() {
            obj.insert("type".into(), Value::from("audit"));
            obj.insert("at".into(), Value::from(at));
        }
        entries.push((at, r));
    }

    // 3. Evidence records
    let evidence_items = match crate::evidence::list_task_evidence(conn, task_id) {
        Ok(items) => items,
        Err(crate::evidence::EvidenceError::Db(e)) => return Err(e),
        Err(other) => return Err(DbError::Validation(other.to_string())),
    };
    for ev in evidence_items {
        let at = ev.get("reported_at").and_then(Value::as_i64).unwrap_or(0);
        let mut obj = match ev {
            Value::Object(map) => map,
            _ => continue,
        };
        obj.insert("type".into(), Value::from("evidence"));
        obj.insert("at".into(), Value::from(at));
        entries.push((at, Value::Object(obj)));
    }

    // Stable sort by timestamp (insertion order preserved for equal `at`)
    entries.sort_by_key(|(at, _)| *at);
    Ok(entries.into_iter().map(|(_, v)| v).collect())
}

// ---------------------------------------------------------------------------
// Milestones & WBS
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seed::seed_demo_data;

    fn setup() -> Connection {
        let conn = connect(Path::new(":memory:")).unwrap();
        init_db(&conn).unwrap();
        seed_demo_data(&conn, false).unwrap();
        conn
    }

    #[test]
    fn cancelling_dependency_notifies_open_dependents_and_surfaces_cancelled_dependencies() {
        let conn = setup();

        let dep = create_task(
            &conn,
            &json!({"project_id": "peers-bridge", "area_id": "api", "title": "선행 과제"}),
        )
        .unwrap();
        let dep_id = dep["task_id"].as_str().unwrap().to_string();

        let child = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "후속 과제",
                "depends_on": [dep_id]
            }),
        )
        .unwrap();
        let child_id = child["task_id"].as_str().unwrap().to_string();

        let closed_child = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "종료된 후속 과제",
                "depends_on": [dep_id]
            }),
        )
        .unwrap();
        let closed_child_id = closed_child["task_id"].as_str().unwrap().to_string();
        transition_task(&conn, &closed_child_id, "done", "human", None, None, None).unwrap();

        let other_dep = create_task(
            &conn,
            &json!({
                "task_id": format!("{dep_id}-2"),
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "접두사만 같은 선행 과제"
            }),
        )
        .unwrap();
        let other_dep_id = other_dep["task_id"].as_str().unwrap().to_string();

        let prefix_unrelated = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "다른 선행 과제",
                "depends_on": [other_dep_id]
            }),
        )
        .unwrap();
        let unrelated_id = prefix_unrelated["task_id"].as_str().unwrap().to_string();

        assert_eq!(get_task(&conn, &child_id).unwrap().unwrap()["cancelled_dependencies"], json!([]));

        transition_task(
            &conn,
            &dep_id,
            "cancelled",
            "human",
            Some("범위 축소"),
            None,
            None,
        )
        .unwrap();

        // Repeated cancel transition should not duplicate alerts.
        transition_task(
            &conn,
            &dep_id,
            "cancelled",
            "human",
            Some("범위 축소"),
            None,
            None,
        )
        .unwrap();

        // Open dependent receives one Korean blocker comment and one audit event.
        let comments = query_maps(
            &conn,
            "SELECT author, body, evidence_ref, entry_kind FROM task_comments WHERE task_id = ?",
            &[SqlValue::Text(child_id.clone())],
        )
        .unwrap();
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0]["author"], "teamd");
        assert_eq!(comments[0]["entry_kind"], "blocker");
        assert_eq!(comments[0]["evidence_ref"], format!("task:{dep_id}"));
        let body = comments[0]["body"].as_str().unwrap();
        assert!(body.contains(&dep_id) && body.contains("취소") && body.contains("범위 축소"), "{body}");

        let audits = list_task_audit(&conn, &child_id).unwrap();
        let dep_cancel_audits: Vec<&Value> = audits
            .iter()
            .filter(|a| a.get("event").and_then(Value::as_str) == Some("dependency_cancelled"))
            .collect();
        assert_eq!(dep_cancel_audits.len(), 1);
        assert_eq!(dep_cancel_audits[0]["detail"]["dependency_task_id"], dep_id);
        assert_eq!(dep_cancel_audits[0]["detail"]["close_reason"], "범위 축소");
        assert!(dep_cancel_audits[0]["detail"].get("dependency_title").is_none());

        // Closed and prefix-only unrelated tasks receive no comment.
        for skip_id in [&closed_child_id, &unrelated_id] {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM task_comments WHERE task_id = ?1",
                    [skip_id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "unexpected comment on {skip_id}");
        }

        // get_task and list_tasks both surface cancelled_dependencies.
        let child_after = get_task(&conn, &child_id).unwrap().unwrap();
        assert_eq!(child_after["cancelled_dependencies"], json!([dep_id]));
        let listed = list_tasks(&conn, Some("peers-bridge"), None, None, None).unwrap();
        let listed_child = listed
            .iter()
            .find(|t| t["task_id"] == child_id)
            .expect("child task in list_tasks");
        assert_eq!(listed_child["cancelled_dependencies"], json!([dep_id]));
        let listed_unrelated = listed
            .iter()
            .find(|t| t["task_id"] == unrelated_id)
            .expect("unrelated task in list_tasks");
        assert_eq!(listed_unrelated["cancelled_dependencies"], json!([]));
    }

    #[test]
    fn cancelling_cross_project_dependency_records_neutral_notice() {
        let conn = setup();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at)
             VALUES ('other-proj', 'Other Project', 'acme/other', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, approved_by, approved_at, created_at)
             VALUES ('other-api', 'other-proj', 'api', '[]', 'area/api', 'human', 1, 1)",
            [],
        )
        .unwrap();

        let dep_title = "내부 일정 검토";
        let dep_reason = "우선순위 조정";
        let dep = create_task(
            &conn,
            &json!({"project_id": "other-proj", "area_id": "other-api", "title": dep_title}),
        )
        .unwrap();
        let dep_id = dep["task_id"].as_str().unwrap().to_string();

        let child = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "공유 과제",
                "depends_on": [dep_id]
            }),
        )
        .unwrap();
        let child_id = child["task_id"].as_str().unwrap().to_string();

        transition_task(&conn, &dep_id, "cancelled", "human", Some(dep_reason), None, None)
            .unwrap();

        let comments = query_maps(
            &conn,
            "SELECT author, body, evidence_ref, entry_kind FROM task_comments WHERE task_id = ?",
            &[SqlValue::Text(child_id.clone())],
        )
        .unwrap();
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0]["entry_kind"], "blocker");
        assert_eq!(comments[0]["evidence_ref"], Value::Null);
        let body = comments[0]["body"].as_str().unwrap();
        assert!(body.contains("선행 과제 1건이 취소되었습니다"), "{body}");
        assert!(!body.contains(&dep_id) && !body.contains(dep_title) && !body.contains(dep_reason));

        let audits = list_task_audit(&conn, &child_id).unwrap();
        let dep_cancel_audits: Vec<&Value> = audits
            .iter()
            .filter(|a| a.get("event").and_then(Value::as_str) == Some("dependency_cancelled"))
            .collect();
        assert_eq!(dep_cancel_audits.len(), 1);
        assert_eq!(dep_cancel_audits[0]["detail"], json!({ "hidden": true }));

        let timeline_json = serde_json::to_string(&get_task_timeline(&conn, &child_id).unwrap()).unwrap();
        assert!(!timeline_json.contains(&dep_id));
        assert!(!timeline_json.contains(dep_title));
        assert!(!timeline_json.contains(dep_reason));
        assert!(!timeline_json.contains("dependency_title"));
    }

    #[test]
    fn cancelling_unapproved_proposal_dependency_records_neutral_notice() {
        let conn = setup();
        let person =
            create_person_and_invite(&conn, "Alice", &["peers-bridge".into()], Some(10)).unwrap();
        let person_id = person["person_id"].as_str().unwrap().to_string();

        let prop_title = "초안 과제 제목";
        let prop_reason = "제안 철회";
        let prop = create_task(
            &conn,
            &json!({"project_id": "peers-bridge", "area_id": "api", "title": prop_title}),
        )
        .unwrap();
        let prop_id = prop["task_id"].as_str().unwrap().to_string();
        conn.execute(
            "UPDATE tasks SET proposed_by_person_id = ?1, approved_at = NULL WHERE task_id = ?2",
            rusqlite::params![person_id, prop_id],
        )
        .unwrap();

        let shared = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "공유 과제",
                "depends_on": [prop_id]
            }),
        )
        .unwrap();
        let shared_id = shared["task_id"].as_str().unwrap().to_string();

        transition_task(
            &conn,
            &prop_id,
            "cancelled",
            "human",
            Some(prop_reason),
            None,
            None,
        )
        .unwrap();

        let comments = query_maps(
            &conn,
            "SELECT author, body, evidence_ref, entry_kind FROM task_comments WHERE task_id = ?",
            &[SqlValue::Text(shared_id.clone())],
        )
        .unwrap();
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0]["entry_kind"], "blocker");
        assert_eq!(comments[0]["evidence_ref"], Value::Null);
        let body = comments[0]["body"].as_str().unwrap();
        assert!(body.contains("선행 과제 1건이 취소되었습니다"), "{body}");
        assert!(!body.contains(&prop_id) && !body.contains(prop_title) && !body.contains(prop_reason));

        let audits = list_task_audit(&conn, &shared_id).unwrap();
        let dep_cancel_audits: Vec<&Value> = audits
            .iter()
            .filter(|a| a.get("event").and_then(Value::as_str) == Some("dependency_cancelled"))
            .collect();
        assert_eq!(dep_cancel_audits.len(), 1);
        assert_eq!(dep_cancel_audits[0]["detail"], json!({ "hidden": true }));

        let timeline_json =
            serde_json::to_string(&get_task_timeline(&conn, &shared_id).unwrap()).unwrap();
        assert!(!timeline_json.contains(&prop_id));
        assert!(!timeline_json.contains(prop_title));
        assert!(!timeline_json.contains(prop_reason));
        assert!(!timeline_json.contains("dependency_title"));
    }

    #[test]
    fn depends_on_rejects_missing_and_non_string_entries_on_create_and_update() {
        let conn = setup();

        let err = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "missing dep create",
                "depends_on": ["T-DOES-NOT-EXIST"]
            }),
        )
        .unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("T-DOES-NOT-EXIST"), "{err}");

        let err = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "bad type create",
                "depends_on": [123]
            }),
        )
        .unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");

        let task = create_task(
            &conn,
            &json!({"project_id": "peers-bridge", "area_id": "api", "title": "base task"}),
        )
        .unwrap();
        let tid = task["task_id"].as_str().unwrap();

        let err = update_task(
            &conn,
            tid,
            &json!({"depends_on": ["T-MISSING-UPDATE"]}),
            "human",
        )
        .unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("T-MISSING-UPDATE"), "{err}");

        let err = update_task(&conn, tid, &json!({"depends_on": Value::Null}), "human")
            .unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");
    }

    #[test]
    fn depends_on_resolves_unique_short_id_and_rejects_missing_or_ambiguous() {
        let conn = setup();
        let target = create_task(
            &conn,
            &json!({
                "task_id": "T-01JABC000000000000866A",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "short id target"
            }),
        )
        .unwrap();
        let target_id = target["task_id"].as_str().unwrap().to_string();

        // Unique short ID with '#' resolves to canonical ID on create (and deduplicates).
        let created = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "created with short id",
                "depends_on": ["#866A", target_id.clone()]
            }),
        )
        .unwrap();
        assert_eq!(created["depends_on"], json!([target_id.clone()]));

        // Unique short ID (bare lowercase suffix) resolves to canonical ID on update.
        let other = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "updated with short id"
            }),
        )
        .unwrap();
        let other_id = other["task_id"].as_str().unwrap();
        let updated = update_task(
            &conn,
            other_id,
            &json!({"depends_on": ["866a"]}),
            "human",
        )
        .unwrap();
        assert_eq!(updated["depends_on"], json!([target_id.clone()]));

        // Nonexistent short ID and lone '#' fail closed with 400.
        for bad in ["#9999", "#"] {
            let err = create_task(
                &conn,
                &json!({
                    "project_id": "peers-bridge",
                    "area_id": "api",
                    "title": "bad short id",
                    "depends_on": [bad]
                }),
            )
            .unwrap_err();
            assert!(matches!(err, DbError::Validation(_)), "{bad}: {err:?}");
            assert!(err.to_string().contains(bad), "{bad}: {err}");
        }

        // LIKE wildcard characters must not match arbitrary tasks.
        let err = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "wildcard short id",
                "depends_on": ["%"]
            }),
        )
        .unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");

        // Second task with same suffix makes '#866a' ambiguous -> 400 on create & update.
        create_task(
            &conn,
            &json!({
                "task_id": "T-01JXYZ000000000000866a",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "ambiguous twin"
            }),
        )
        .unwrap();
        let err = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "ambiguous create",
                "depends_on": ["#866a"]
            }),
        )
        .unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("#866a"), "{err}");

        let err = update_task(&conn, other_id, &json!({"depends_on": ["#866a"]}), "human")
            .unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("#866a"), "{err}");
    }

    #[test]
    fn depends_on_rejects_self_two_node_and_three_node_cycles() {
        let conn = setup();

        // Self-dependency on create.
        let err = create_task(
            &conn,
            &json!({
                "task_id": "T-SELF-CREATE",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "self create",
                "depends_on": ["T-SELF-CREATE"]
            }),
        )
        .unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("T-SELF-CREATE"), "{err}");

        let a = create_task(
            &conn,
            &json!({"task_id": "T-CYC-A", "project_id": "peers-bridge", "area_id": "api", "title": "A"}),
        )
        .unwrap();
        let a_id = a["task_id"].as_str().unwrap();
        let b = create_task(
            &conn,
            &json!({"task_id": "T-CYC-B", "project_id": "peers-bridge", "area_id": "api", "title": "B", "depends_on": [a_id]}),
        )
        .unwrap();
        let b_id = b["task_id"].as_str().unwrap();
        let c = create_task(
            &conn,
            &json!({"task_id": "T-CYC-C", "project_id": "peers-bridge", "area_id": "api", "title": "C", "depends_on": [b_id]}),
        )
        .unwrap();
        let c_id = c["task_id"].as_str().unwrap();

        // Self-dependency on update.
        let err = update_task(&conn, a_id, &json!({"depends_on": [a_id]}), "human").unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains(a_id), "{err}");

        // 2-node cycle on update: A -> B -> A.
        let err = update_task(&conn, a_id, &json!({"depends_on": [b_id]}), "human").unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains(a_id) && err.to_string().contains(b_id), "{err}");

        // 3-node cycle on update: A -> C -> B -> A.
        let err = update_task(&conn, a_id, &json!({"depends_on": [c_id]}), "human").unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains(a_id) && err.to_string().contains(c_id), "{err}");

        // 2-node cycle on create when a legacy row already points to the new task ID.
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, depends_on, status, created_by, created_at, updated_at)
             VALUES ('T-LEGACY-PTR', 'peers-bridge', 'api', 'legacy ptr', '[\"T-NEW-CYC\"]', 'queued', 'human', 1, 1)",
            [],
        )
        .unwrap();
        let err = create_task(
            &conn,
            &json!({
                "task_id": "T-NEW-CYC",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "new cyc",
                "depends_on": ["T-LEGACY-PTR"]
            }),
        )
        .unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");
        assert!(
            err.to_string().contains("T-NEW-CYC") && err.to_string().contains("T-LEGACY-PTR"),
            "{err}"
        );
    }

    #[test]
    fn depends_on_scope_prevents_leaking_hidden_tasks_and_detects_hidden_cycles() {
        let conn = setup();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at)
             VALUES ('secret-proj', 'Secret', 'acme/secret', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, approved_by, approved_at, created_at)
             VALUES ('secret-api', 'secret-proj', 'api', '[]', 'area/api', 'human', 1, 1)",
            [],
        )
        .unwrap();

        let person =
            create_person_and_invite(&conn, "Bob", &["peers-bridge".into()], Some(10)).unwrap();
        let bob_id = person["person_id"].as_str().unwrap().to_string();
        let allowed: HashSet<String> = ["peers-bridge".to_string()].into_iter().collect();

        create_task(
            &conn,
            &json!({
                "task_id": "T-PUB-7777",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "Public"
            }),
        )
        .unwrap();
        create_task(
            &conn,
            &json!({
                "task_id": "T-SEC-7777",
                "project_id": "secret-proj",
                "area_id": "secret-api",
                "title": "SecretTitle"
            }),
        )
        .unwrap();

        // Scoped caller cannot reference hidden task by full ID (same error as missing).
        let err_hidden = validate_and_resolve_depends_on(
            &conn,
            "T-CALLER",
            &json!(["T-SEC-7777"]),
            Some(&allowed),
            Some(&bob_id),
        )
        .unwrap_err();
        let err_missing = validate_and_resolve_depends_on(
            &conn,
            "T-CALLER",
            &json!(["T-NOPE-7777"]),
            Some(&allowed),
            Some(&bob_id),
        )
        .unwrap_err();
        assert_eq!(
            err_hidden.to_string().replace("T-SEC-7777", "X"),
            err_missing.to_string().replace("T-NOPE-7777", "X")
        );
        assert!(!err_hidden.to_string().contains("SecretTitle"), "{err_hidden}");

        // Scoped short ID resolves to the single visible task without ambiguity oracle leak.
        let resolved = validate_and_resolve_depends_on(
            &conn,
            "T-CALLER",
            &json!(["#7777"]),
            Some(&allowed),
            Some(&bob_id),
        )
        .unwrap();
        assert_eq!(resolved, vec!["T-PUB-7777".to_string()]);

        // Cycle through a hidden task is still rejected without leaking the hidden task ID.
        update_task(&conn, "T-SEC-7777", &json!({"depends_on": ["T-PUB-7777"]}), "human").unwrap();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, depends_on, status, created_by, created_at, updated_at)
             VALUES ('T-PUB-BRIDGE', 'peers-bridge', 'api', 'bridge', '[\"T-SEC-7777\"]', 'queued', 'human', 1, 1)",
            [],
        )
        .unwrap();
        let err_cyc = validate_and_resolve_depends_on(
            &conn,
            "T-PUB-7777",
            &json!(["T-PUB-BRIDGE"]),
            Some(&allowed),
            Some(&bob_id),
        )
        .unwrap_err();
        assert!(matches!(err_cyc, DbError::Validation(_)), "{err_cyc:?}");
        assert!(!err_cyc.to_string().contains("T-SEC-7777"), "{err_cyc}");
    }

    #[test]
    fn legacy_invalid_and_cyclic_depends_on_rows_load_cleanly() {
        let conn = setup();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, depends_on, status, created_by, created_at, updated_at)
             VALUES
               ('T-LEG-A', 'peers-bridge', 'api', 'legacy A', '[\"T-LEG-B\", \"#8666\", \"T-GHOST\"]', 'queued', 'human', 1, 1),
               ('T-LEG-B', 'peers-bridge', 'api', 'legacy B', '[\"T-LEG-A\"]', 'queued', 'human', 2, 2)",
            [],
        )
        .unwrap();

        let got_a = get_task(&conn, "T-LEG-A").unwrap().unwrap();
        assert_eq!(got_a["depends_on"], json!(["T-LEG-B", "#8666", "T-GHOST"]));
        let got_b = get_task(&conn, "T-LEG-B").unwrap().unwrap();
        assert_eq!(got_b["depends_on"], json!(["T-LEG-A"]));

        let listed = list_tasks(&conn, Some("peers-bridge"), None, None, None).unwrap();
        assert!(listed.iter().any(|t| t["task_id"] == "T-LEG-A"));
        assert!(listed.iter().any(|t| t["task_id"] == "T-LEG-B"));
    }

    #[test]
    fn legacy_invalid_and_cyclic_depends_on_allow_title_update_resend_and_removal() {
        let conn = setup();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, depends_on, status, created_by, created_at, updated_at)
             VALUES
               ('T-LEG-A', 'peers-bridge', 'api', 'legacy A', '[\"T-LEG-B\", \"#8666\", \"T-GHOST\"]', 'queued', 'human', 1, 1),
               ('T-LEG-B', 'peers-bridge', 'api', 'legacy B', '[\"T-LEG-A\"]', 'queued', 'human', 2, 2),
               ('T-LEG-OK', 'peers-bridge', 'api', 'ok dep', '[]', 'queued', 'human', 3, 3)",
            [],
        )
        .unwrap();

        // Title-only update succeeds even with legacy invalid & cyclic depends_on.
        let updated = update_task(&conn, "T-LEG-A", &json!({"title": "renamed A"}), "human").unwrap();
        assert_eq!(updated["title"], json!("renamed A"));
        assert_eq!(updated["depends_on"], json!(["T-LEG-B", "#8666", "T-GHOST"]));

        // Resending already-stored unchanged values alongside a title edit succeeds.
        let updated = update_task(
            &conn,
            "T-LEG-A",
            &json!({"title": "renamed A2", "depends_on": ["T-LEG-B", "#8666", "T-GHOST"]}),
            "human",
        )
        .unwrap();
        assert_eq!(updated["title"], json!("renamed A2"));
        assert_eq!(updated["depends_on"], json!(["T-LEG-B", "#8666", "T-GHOST"]));

        // Adding a valid new dependency while preserving legacy entries succeeds.
        let updated = update_task(
            &conn,
            "T-LEG-A",
            &json!({"depends_on": ["T-LEG-B", "#8666", "T-GHOST", "T-LEG-OK"]}),
            "human",
        )
        .unwrap();
        assert_eq!(
            updated["depends_on"],
            json!(["T-LEG-B", "#8666", "T-GHOST", "T-LEG-OK"])
        );

        // Adding a NEW invalid entry must still be rejected.
        let err = update_task(
            &conn,
            "T-LEG-A",
            &json!({"depends_on": ["T-LEG-B", "#8666", "T-GHOST", "T-NEW-INVALID"]}),
            "human",
        )
        .unwrap_err();
        assert!(matches!(err, DbError::Validation(_)), "{err:?}");
        assert!(err.to_string().contains("T-NEW-INVALID"), "{err}");

        // Removing invalid values succeeds.
        let cleaned = update_task(&conn, "T-LEG-A", &json!({"depends_on": ["T-LEG-OK"]}), "human").unwrap();
        assert_eq!(cleaned["depends_on"], json!(["T-LEG-OK"]));
    }

    #[test]
    fn depends_on_suffix_match_requires_at_least_4_chars() {
        let conn = setup();
        create_task(
            &conn,
            &json!({
                "task_id": "T-UNIQUE-XYZ9",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "unique ending"
            }),
        )
        .unwrap();

        // Short suffixes (< 4 chars) must be rejected even when unique.
        for short_ref in ["9", "N", "#9", "#N", "Z9", "#Z9", "YZ9", "#YZ9"] {
            let err = create_task(
                &conn,
                &json!({
                    "project_id": "peers-bridge",
                    "area_id": "api",
                    "title": "too short suffix",
                    "depends_on": [short_ref]
                }),
            )
            .unwrap_err();
            assert!(
                matches!(err, DbError::Validation(_)),
                "expected Validation error for '{short_ref}', got {err:?}"
            );
        }

        // Exact 4-char suffix resolves cleanly.
        let ok = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "valid 4-char suffix",
                "depends_on": ["#xyz9"]
            }),
        )
        .unwrap();
        assert_eq!(ok["depends_on"], json!(["T-UNIQUE-XYZ9"]));

        // Exact canonical ID still matches even if shorter than 4 chars.
        create_task(
            &conn,
            &json!({
                "task_id": "T1",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "short canonical"
            }),
        )
        .unwrap();
        let exact_ok = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "exact canonical ref",
                "depends_on": ["T1"]
            }),
        )
        .unwrap();
        assert_eq!(exact_ok["depends_on"], json!(["T1"]));
    }

    #[test]
    fn depends_on_scoped_caller_never_leaks_unapproved_proposal_or_hidden_ids() {
        let conn = setup();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at)
             VALUES ('hidden-p', 'Hidden', 'acme/hidden', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, approved_by, approved_at, created_at)
             VALUES ('hidden-a', 'hidden-p', 'api', '[]', 'area/api', 'human', 1, 1)",
            [],
        )
        .unwrap();
        let alice =
            create_person_and_invite(&conn, "Alice", &["peers-bridge".into()], Some(10)).unwrap();
        let alice_id = alice["person_id"].as_str().unwrap().to_string();
        let bob =
            create_person_and_invite(&conn, "Bob", &["peers-bridge".into()], Some(10)).unwrap();
        let bob_id = bob["person_id"].as_str().unwrap().to_string();
        let allowed: HashSet<String> = ["peers-bridge".to_string()].into_iter().collect();

        // Only a hidden task and Alice's unapproved proposal match suffix 5555.
        create_task(
            &conn,
            &json!({
                "task_id": "T-HID-5555",
                "project_id": "hidden-p",
                "area_id": "hidden-a",
                "title": "Hidden task"
            }),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, depends_on, status, proposed_by_person_id, approved_at, created_by, created_at, updated_at)
             VALUES ('T-ALICE-PROP-5555', 'peers-bridge', 'api', 'Alice prop', '[]', 'queued', ?1, NULL, 'alice', 1, 1)",
            [&alice_id],
        )
        .unwrap();

        // Bob sees neither -> fails with neutral unknown error leaking neither ID.
        let err = validate_and_resolve_depends_on(
            &conn,
            "T-BOB",
            &json!(["#5555"]),
            Some(&allowed),
            Some(&bob_id),
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(!msg.contains("T-HID-5555"), "{msg}");
        assert!(!msg.contains("T-ALICE-PROP-5555"), "{msg}");
        assert!(!msg.contains("Ambiguous"), "{msg}");

        // Alice sees only her own unapproved proposal -> resolves to it cleanly.
        let resolved = validate_and_resolve_depends_on(
            &conn,
            "T-ALICE",
            &json!(["#5555"]),
            Some(&allowed),
            Some(&alice_id),
        )
        .unwrap();
        assert_eq!(resolved, vec!["T-ALICE-PROP-5555".to_string()]);
    }

    #[test]
    fn update_task_expected_version_conflict_preserves_first_write() {
        let conn = setup();
        let created = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "CAS conflict task",
                "description": "- [ ] item A\n- [ ] item B"
            }),
        )
        .unwrap();
        let tid = created["task_id"].as_str().unwrap();
        assert_eq!(created["version"], 1);
        assert_eq!(get_task(&conn, tid).unwrap().unwrap()["version"], 1);
        let listed = list_tasks(&conn, Some("peers-bridge"), None, None, None).unwrap();
        assert_eq!(
            listed.iter().find(|t| t["task_id"] == tid).unwrap()["version"],
            1
        );

        // Agent 1 updates based on version 1 -> succeeds and bumps to 2.
        let after_first = update_task(
            &conn,
            tid,
            &json!({
                "expected_version": 1,
                "description": "- [x] item A\n- [ ] item B"
            }),
            "agent-1",
        )
        .unwrap();
        assert_eq!(after_first["version"], 2);
        assert_eq!(after_first["description"], "- [x] item A\n- [ ] item B");

        // Agent 2 writes with stale expected_version=1 -> 409 Conflict, does not overwrite.
        let err = update_task(
            &conn,
            tid,
            &json!({
                "expected_version": 1,
                "description": "- [ ] item A\n- [x] item B"
            }),
            "agent-2",
        )
        .unwrap_err();
        assert!(matches!(err, DbError::Conflict(_)), "{err:?}");
        let msg = err.to_string();
        assert!(msg.contains("expected version 1") && msg.contains("current 2"), "{msg}");
        assert!(msg.contains("re-read") && msg.contains("retry"), "{msg}");

        let still_first = get_task(&conn, tid).unwrap().unwrap();
        assert_eq!(still_first["version"], 2);
        assert_eq!(still_first["description"], "- [x] item A\n- [ ] item B");
    }

    #[test]
    fn update_task_fresh_versions_preserve_both_changes_and_increment_monotonically() {
        let conn = setup();
        let created = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "CAS retry task",
                "description": "- [ ] item A\n- [ ] item B"
            }),
        )
        .unwrap();
        let tid = created["task_id"].as_str().unwrap();
        assert_eq!(created["version"], 1);

        let v2 = update_task(
            &conn,
            tid,
            &json!({
                "expected_version": 1,
                "description": "- [x] item A\n- [ ] item B"
            }),
            "agent-1",
        )
        .unwrap();
        assert_eq!(v2["version"], 2);

        // Agent 2 re-reads version 2 and merges its toggle -> succeeds at version 3.
        let current = get_task(&conn, tid).unwrap().unwrap();
        assert_eq!(current["version"], 2);
        let merged = current["description"]
            .as_str()
            .unwrap()
            .replace("- [ ] item B", "- [x] item B");
        let v3 = update_task(
            &conn,
            tid,
            &json!({
                "expected_version": 2,
                "description": merged
            }),
            "agent-2",
        )
        .unwrap();
        assert_eq!(v3["version"], 3);
        assert_eq!(v3["description"], "- [x] item A\n- [x] item B");

        // No-op field write (empty fields) with matching expected_version does not bump.
        let same = update_task(&conn, tid, &json!({"expected_version": 3}), "agent-2").unwrap();
        assert_eq!(same["version"], 3);

        // Stale expected_version with no other fields still returns Conflict.
        let err = update_task(&conn, tid, &json!({"expected_version": 2}), "agent-2").unwrap_err();
        assert!(matches!(err, DbError::Conflict(_)), "{err:?}");

        // Invalid expected_version values return Validation.
        for bad in [json!(0), json!(-1), json!("not-a-number"), json!(true)] {
            let err = update_task(&conn, tid, &json!({"expected_version": bad}), "human")
                .unwrap_err();
            assert!(matches!(err, DbError::Validation(_)), "{bad}: {err:?}");
        }
    }

    #[test]
    fn update_task_without_expected_version_stays_backwards_compatible() {
        let conn = setup();
        let created = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "Legacy update task"
            }),
        )
        .unwrap();
        let tid = created["task_id"].as_str().unwrap();
        assert_eq!(created["version"], 1);

        let v2 = update_task(&conn, tid, &json!({"title": "Updated legacy"}), "human").unwrap();
        assert_eq!(v2["version"], 2);
        assert_eq!(v2["title"], "Updated legacy");

        let v3 = update_task(
            &conn,
            tid,
            &json!({"expected_version": Value::Null, "title": "Updated again"}),
            "human",
        )
        .unwrap();
        assert_eq!(v3["version"], 3);
        assert_eq!(v3["title"], "Updated again");
    }

    #[test]
    fn migrate_legacy_tasks_adds_version_defaulting_to_one() {
        let conn = connect(Path::new(":memory:")).unwrap();
        conn.execute_batch(
            "CREATE TABLE projects (
               project_id TEXT PRIMARY KEY,
               repo TEXT NOT NULL UNIQUE,
               default_branch TEXT NOT NULL DEFAULT 'main',
               ci_ready INTEGER NOT NULL DEFAULT 0,
               drift_warn_n INTEGER NOT NULL DEFAULT 20,
               created_at INTEGER NOT NULL
             );
             CREATE TABLE areas (
               area_id TEXT PRIMARY KEY,
               project_id TEXT NOT NULL,
               name TEXT NOT NULL,
               scope_globs TEXT NOT NULL,
               branch TEXT NOT NULL,
               branch_mode TEXT NOT NULL DEFAULT 'two_tier',
               created_at INTEGER NOT NULL,
               UNIQUE(project_id, name)
             );
             CREATE TABLE tasks (
               task_id TEXT PRIMARY KEY,
               project_id TEXT NOT NULL,
               milestone_id TEXT,
               area_id TEXT NOT NULL,
               title TEXT NOT NULL,
               priority TEXT NOT NULL DEFAULT 'P1',
               depends_on TEXT NOT NULL DEFAULT '[]',
               assignee_id TEXT,
               status TEXT NOT NULL DEFAULT 'queued',
               attempt INTEGER NOT NULL DEFAULT 0,
               reworks INTEGER NOT NULL DEFAULT 0,
               created_by TEXT NOT NULL,
               created_at INTEGER NOT NULL,
               updated_at INTEGER NOT NULL
             );
             INSERT INTO projects (project_id, repo, created_at)
             VALUES ('p1', 'acme/p1', 1);
             INSERT INTO areas (area_id, project_id, name, scope_globs, branch, created_at)
             VALUES ('a1', 'p1', 'core', '[]', 'area/core', 1);
             INSERT INTO tasks (task_id, project_id, area_id, title, created_by, created_at, updated_at)
             VALUES ('T-OLD', 'p1', 'a1', 'pre-migration task', 'human', 1, 1);",
        )
        .unwrap();

        init_db(&conn).unwrap();
        // Idempotent when called a second time.
        init_db(&conn).unwrap();

        let task = get_task(&conn, "T-OLD").unwrap().unwrap();
        assert_eq!(task["version"], 1);
        let listed = list_tasks(&conn, Some("p1"), None, None, None).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["version"], 1);

        let updated = update_task(&conn, "T-OLD", &json!({"expected_version": 1, "title": "migrated"}), "human").unwrap();
        assert_eq!(updated["version"], 2);
    }

    #[test]
    fn detail_open_agent_claim_then_stale_title_save_returns_409_and_preserves_assignee() {
        let conn = setup();
        let created = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "Original title",
                "status": "queued"
            }),
        )
        .unwrap();
        let tid = created["task_id"].as_str().unwrap();

        // 1. User opens detail panel -> observes version 1, unassigned.
        let opened = get_task(&conn, tid).unwrap().unwrap();
        assert_eq!(opened["version"], 1);
        assert!(opened["assignee_id"].is_null());

        // 2. Agent claims the task via transition_task (sets assignee + running).
        let claimed = transition_task(
            &conn,
            tid,
            "running",
            "mac-coder",
            None,
            Some("mac-coder"),
            None,
        )
        .unwrap();
        assert_eq!(claimed["assignee_id"], "mac-coder");
        assert_eq!(claimed["status"], "running");
        assert_eq!(claimed["version"], 2);

        // 3. User clicks save on detail panel with stale expected_version=1 (even title-only).
        let err = update_task(
            &conn,
            tid,
            &json!({"expected_version": 1, "title": "Edited title"}),
            "human",
        )
        .unwrap_err();
        assert!(matches!(err, DbError::Conflict(_)), "{err:?}");

        // Assignee and original title are preserved untouched.
        let after = get_task(&conn, tid).unwrap().unwrap();
        assert_eq!(after["version"], 2);
        assert_eq!(after["assignee_id"], "mac-coder");
        assert_eq!(after["title"], "Original title");
    }

    #[test]
    fn version_increments_on_assign_transition_lease_expiry_revocation_not_heartbeat() {
        let conn = setup();
        let created = create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "Version path task",
                "status": "queued"
            }),
        )
        .unwrap();
        let tid = created["task_id"].as_str().unwrap();
        assert_eq!(created["version"], 1);

        // 1. assign_task increments version (1 -> 2).
        let assigned = crate::state_machine::assign_task(
            &conn,
            tid,
            "mac-coder",
            None,
            "human",
            None,
            Some(1_000),
        )
        .unwrap();
        assert_eq!(assigned["version"], 2);

        // 2. record_heartbeat MUST NOT increment version (stays 2).
        let hb = crate::state_machine::record_heartbeat(
            &conn,
            tid,
            "mac",
            "mac-coder",
            Some("fk-1"),
            Some("coding"),
            "short",
            Some(2_000),
        )
        .unwrap();
        assert_eq!(hb["version"], 2);
        assert_eq!(get_task(&conn, tid).unwrap().unwrap()["version"], 2);

        // 3. transition_task (status/priority change) increments version (2 -> 3).
        let bumped = transition_task(
            &conn,
            tid,
            "running",
            "human",
            None,
            None,
            Some("P0"),
        )
        .unwrap();
        assert_eq!(bumped["version"], 3);

        // 4. sweep_expired_leases (requeue) increments version (3 -> 4).
        conn.execute(
            "UPDATE tasks SET lease_until = 500 WHERE task_id = ?1",
            [tid],
        )
        .unwrap();
        let events = crate::state_machine::sweep_expired_leases(&conn, Some(10_000), None).unwrap();
        assert!(events.iter().any(|e| e["type"] == "task_requeued"));
        assert_eq!(get_task(&conn, tid).unwrap().unwrap()["version"], 4);

        // 5. sweep_expired_leases (attempts_exhausted -> blocked) increments version (4 -> 5).
        conn.execute(
            "UPDATE tasks SET status = 'running', assignee_id = 'mac-coder', attempt = 2, lease_until = 500 WHERE task_id = ?1",
            [tid],
        )
        .unwrap();
        let events = crate::state_machine::sweep_expired_leases(&conn, Some(10_000), None).unwrap();
        assert!(events.iter().any(|e| e["type"] == "task_blocked"));
        assert_eq!(get_task(&conn, tid).unwrap().unwrap()["version"], 5);

        // 6. Person revocation (release blocked task assignee) increments version (5 -> 6).
        let person =
            create_person_and_invite(&conn, "Temp", &["peers-bridge".into()], Some(10)).unwrap();
        let pid = person["person_id"].as_str().unwrap();
        let invite_code = person["code"].as_str().unwrap();
        let redeemed = redeem_person_invite(&conn, invite_code, "Temp Mac", Some(20)).unwrap();
        let host_id = redeemed["host_id"].as_str().unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, active, created_at)
             VALUES ('temp-peer', ?1, 'ag-temp', 'Temp Coder', 'coder', 1, 1)",
            [host_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET assignee_id = 'temp-peer', status = 'blocked' WHERE task_id = ?1",
            [tid],
        )
        .unwrap();
        let v_before_remove = get_task(&conn, tid).unwrap().unwrap()["version"].as_i64().unwrap();
        remove_person(&conn, pid, None).unwrap();
        let v_after_remove = get_task(&conn, tid).unwrap().unwrap()["version"].as_i64().unwrap();
        assert_eq!(v_after_remove, v_before_remove + 1);

        // 7. Device unregister purge (clear assignee_id / verifier_id) increments version.
        conn.execute(
            "INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at)
             VALUES ('purge-h', 'Purge', 'tok-purge', 'active', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, active, created_at)
             VALUES ('purge-peer', 'purge-h', 'ag-purge', 'Purge Peer', 'coder', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET assignee_id = 'purge-peer', verifier_id = 'purge-peer' WHERE task_id = ?1",
            [tid],
        )
        .unwrap();
        let v_before_purge = get_task(&conn, tid).unwrap().unwrap()["version"].as_i64().unwrap();
        unregister_device(&conn, "purge-h", true).unwrap();
        let v_after_purge = get_task(&conn, tid).unwrap().unwrap()["version"].as_i64().unwrap();
        assert!(v_after_purge > v_before_purge);
    }
}
