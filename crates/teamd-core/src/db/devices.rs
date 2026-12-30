//! Devices, project members, participants, enrollment, and overview aggregation.

use super::*;
use rusqlite::OptionalExtension;

pub const PRESENCE_ONLINE_MS: i64 = 2 * 60 * 1000;
pub const PRESENCE_SLOW_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicePresence {
    pub presence: &'static str,
    pub age_ms: Option<i64>,
    pub silent_minutes: Option<i64>,
}

impl DevicePresence {
    /// True when the device was previously seen and has stopped reporting past `PRESENCE_SLOW_MS`.
    /// Never-seen and revoked devices are excluded from stuck/quiet-task counts.
    pub fn is_quiet(&self) -> bool {
        self.presence == "silent"
    }
}

/// Derive device presence from registration status and `last_seen_at` timestamp.
///
/// The `status` column stays strictly for registration/revocation and is never mutated.
pub fn compute_device_presence(
    status: &str,
    last_seen_at: Option<i64>,
    now: i64,
) -> DevicePresence {
    if status == "revoked" {
        return DevicePresence {
            presence: "revoked",
            age_ms: None,
            silent_minutes: None,
        };
    }
    let Some(ts) = last_seen_at.filter(|&v| v > 0) else {
        return DevicePresence {
            presence: "never",
            age_ms: None,
            silent_minutes: None,
        };
    };
    let age_ms = now.saturating_sub(ts).max(0);
    if age_ms <= PRESENCE_ONLINE_MS {
        DevicePresence {
            presence: "online",
            age_ms: Some(age_ms),
            silent_minutes: None,
        }
    } else if age_ms <= PRESENCE_SLOW_MS {
        DevicePresence {
            presence: "slow",
            age_ms: Some(age_ms),
            silent_minutes: None,
        }
    } else {
        DevicePresence {
            presence: "silent",
            age_ms: Some(age_ms),
            silent_minutes: Some(age_ms / 60_000),
        }
    }
}

pub fn list_devices(conn: &Connection) -> Result<Vec<Value>, DbError> {
    let now = now_ms();
    let dev_rows = query_maps(
        conn,
        "SELECT d.host_id, d.display_name, d.tailscale_ip, d.status, d.last_seen_at, d.created_at,
                d.person_id, p.display_name AS person_name
         FROM devices d LEFT JOIN people p ON p.person_id = d.person_id
         ORDER BY d.created_at ASC",
        &[],
    )?;

    let active_placeholders = vec!["?"; ACTIVE_TASK_STATUSES.len()].join(",");
    let stuck_placeholders = vec!["?"; STUCK_ELIGIBLE_TASK_STATUSES.len()].join(",");
    let mut mem_params: Vec<SqlValue> = ACTIVE_TASK_STATUSES
        .iter()
        .map(|s| SqlValue::Text((*s).to_string()))
        .collect();
    mem_params.extend(
        STUCK_ELIGIBLE_TASK_STATUSES
            .iter()
            .map(|s| SqlValue::Text((*s).to_string())),
    );
    let mem_rows = query_maps(
        conn,
        &format!(
            "SELECT
                m.peer_id,
                m.host_id,
                m.agent_id,
                m.display_name,
                m.role,
                m.skills,
                m.capacity,
                m.active,
                m.created_at,
                (
                    SELECT COUNT(*)
                    FROM tasks t
                    WHERE t.assignee_id = m.peer_id
                      AND (t.assignee_kind IS NULL OR t.assignee_kind != 'human')
                      AND t.status IN ({active_placeholders})
                ) AS active_tasks,
                (
                    SELECT COUNT(*)
                    FROM tasks t
                    WHERE t.assignee_id = m.peer_id
                      AND (t.assignee_kind IS NULL OR t.assignee_kind != 'human')
                      AND t.status IN ({stuck_placeholders})
                ) AS stuck_eligible_tasks
             FROM members m
             ORDER BY m.created_at ASC"
        ),
        &mem_params,
    )?;

    let mut members_by_host: HashMap<String, Vec<Value>> = HashMap::new();
    for mut mr in mem_rows {
        let host_id = map_str(&mr, "host_id").unwrap_or("").to_string();
        let skills = parse_json_str(mr.get("skills"), Value::Array(Vec::new()));
        let active_tasks = map_i64(&mr, "active_tasks").unwrap_or(0);
        mr.insert("skills".into(), skills);
        mr.insert("active_tasks".into(), Value::from(active_tasks));
        members_by_host
            .entry(host_id)
            .or_default()
            .push(Value::Object(mr));
    }

    let mut devices = Vec::with_capacity(dev_rows.len());
    for mut dr in dev_rows {
        let host_id = map_str(&dr, "host_id").unwrap_or("").to_string();
        let status = map_str(&dr, "status").unwrap_or("");
        let last_seen_at = map_i64(&dr, "last_seen_at");
        let p = compute_device_presence(status, last_seen_at, now);
        let is_quiet = p.is_quiet();
        let mut mems = members_by_host.remove(&host_id).unwrap_or_default();
        for m in &mut mems {
            if let Some(mobj) = m.as_object_mut() {
                let stuck_eligible_tasks = mobj
                    .remove("stuck_eligible_tasks")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                mobj.insert(
                    "quiet_tasks".into(),
                    Value::from(if is_quiet { stuck_eligible_tasks } else { 0 }),
                );
            }
        }
        dr.insert("presence".into(), Value::from(p.presence));
        dr.insert(
            "age_ms".into(),
            p.age_ms.map(Value::from).unwrap_or(Value::Null),
        );
        dr.insert(
            "silent_minutes".into(),
            p.silent_minutes.map(Value::from).unwrap_or(Value::Null),
        );
        dr.insert("members".into(), Value::Array(mems));
        devices.push(Value::Object(dr));
    }
    Ok(devices)
}

// ---------------------------------------------------------------------------
// Project roster (explicit project_members + inferred live participants)
// ---------------------------------------------------------------------------

/// List explicit `project_members` rows for a project, joined with live
/// member/device metadata.
pub fn list_project_members(conn: &Connection, project_id: &str) -> Result<Vec<Value>, DbError> {
    let rows = query_maps(
        conn,
        "SELECT pm.project_id, pm.peer_id, pm.project_role, pm.owned_area_ids_json,
                pm.notes, pm.assigned_at,
                m.display_name AS member_display_name, m.agent_id, m.role AS member_role,
                m.host_id, m.active AS member_active,
                d.display_name AS host_name, d.status AS host_status
         FROM project_members pm
         LEFT JOIN members m ON m.peer_id = pm.peer_id
         LEFT JOIN devices d ON d.host_id = m.host_id
         WHERE pm.project_id = ?
         ORDER BY pm.assigned_at ASC, pm.peer_id ASC",
        &[SqlValue::Text(project_id.to_string())],
    )?;
    let mut out = Vec::with_capacity(rows.len());
    for mut r in rows {
        let owned = parse_json_str(r.get("owned_area_ids_json"), Value::Array(Vec::new()));
        r.remove("owned_area_ids_json");
        r.insert("owned_area_ids".into(), owned);
        out.push(Value::Object(r));
    }
    Ok(out)
}

/// Insert or update an explicit project member assignment.
pub fn upsert_project_member(
    conn: &Connection,
    project_id: &str,
    peer_id: &str,
    project_role: &str,
    owned_area_ids: &[String],
    notes: &str,
) -> Result<Value, DbError> {
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!(
            "Project not found: {project_id}"
        )));
    }
    let peer = peer_id.trim();
    if peer.is_empty() {
        return Err(DbError::Validation("peer_id is required.".to_string()));
    }
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM members WHERE peer_id = ?",
        &[SqlValue::Text(peer.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!(
            "Unknown peer_id: {peer}"
        )));
    }
    let role = {
        let r = project_role.trim();
        if r.is_empty() {
            "contributor"
        } else if r.chars().count() > 64 {
            return Err(DbError::Validation(
                "project_role is too long (max 64 chars).".to_string(),
            ));
        } else {
            r
        }
    };
    if notes.chars().count() > 2000 {
        return Err(DbError::Validation(
            "notes is too long (max 2000 chars).".to_string(),
        ));
    }
    let mut owned: Vec<String> = owned_area_ids
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    owned.sort();
    owned.dedup();
    if !owned.is_empty() {
        let placeholders = vec!["?"; owned.len()].join(",");
        let mut params: Vec<SqlValue> = vec![SqlValue::Text(project_id.to_string())];
        for o in &owned {
            params.push(SqlValue::Text(o.clone()));
        }
        let valid_cnt: i64 = conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM areas WHERE project_id = ? AND area_id IN ({placeholders})"
            ),
            params_from_iter(params.iter()),
            |row| row.get(0),
        )?;
        if valid_cnt != owned.len() as i64 {
            return Err(DbError::Validation(format!(
                "owned_area_ids contains areas outside project '{project_id}'."
            )));
        }
    }

    let owned_json = serde_json::to_string(&owned).unwrap_or_else(|_| "[]".to_string());
    let ts = now_ms();
    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO project_members (
                project_id, peer_id, project_role, owned_area_ids_json, notes, assigned_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(project_id, peer_id) DO UPDATE SET
                project_role = excluded.project_role,
                owned_area_ids_json = excluded.owned_area_ids_json,
                notes = excluded.notes",
            rusqlite::params![project_id, peer, role, owned_json, notes.trim(), ts],
        )?;
        Ok(())
    })?;

    let listed = list_project_members(conn, project_id)?;
    for m in listed {
        if m.get("peer_id").and_then(Value::as_str) == Some(peer) {
            return Ok(m);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve project member: {peer}"
    )))
}

/// Delete an explicit project member assignment.
pub fn delete_project_member(
    conn: &Connection,
    project_id: &str,
    peer_id: &str,
) -> Result<Value, DbError> {
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!(
            "Project not found: {project_id}"
        )));
    }
    let peer = peer_id.trim();
    let deleted = with_transaction(conn, |c| {
        let n = c.execute(
            "DELETE FROM project_members WHERE project_id = ?1 AND peer_id = ?2",
            rusqlite::params![project_id, peer],
        )?;
        Ok(n)
    })?;
    if deleted == 0 {
        return Err(DbError::NotFound(format!(
            "Project member not found: {project_id}/{peer}"
        )));
    }
    Ok(json!({
        "ok": true,
        "project_id": project_id,
        "peer_id": peer,
        "deleted": true,
    }))
}

struct ParticipantAccum {
    projects: Vec<String>,
    project_role: Option<String>,
    owned_area_ids: Vec<String>,
    notes: String,
    explicit: bool,
}

fn record_participant(
    acc: &mut HashMap<String, ParticipantAccum>,
    members: &HashMap<String, Map<String, Value>>,
    peer_id: &str,
    project: &str,
    explicit: bool,
) {
    if !members.contains_key(peer_id) {
        return;
    }
    let entry = acc
        .entry(peer_id.to_string())
        .or_insert_with(|| ParticipantAccum {
            projects: Vec::new(),
            project_role: None,
            owned_area_ids: Vec::new(),
            notes: String::new(),
            explicit: false,
        });
    if !entry.projects.iter().any(|p| p == project) {
        entry.projects.push(project.to_string());
    }
    if explicit {
        entry.explicit = true;
    }
}

/// Unified roster of a project's participants (UXI-R02).
///
/// Combines explicit `project_members` rows with participants inferred from
/// live signals: `areas.owner_host_id` (all members of the owning host),
/// `tasks.assignee_id`, `tasks.verifier_id`, and `threads.created_by`.
/// When `project_id` is `None`, participants across ALL projects are returned,
/// each with the list of projects they participate in.
pub fn list_project_participants(
    conn: &Connection,
    project_id: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    let scope: Option<String> = project_id
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    // Load members + devices
    let member_rows = query_maps(
        conn,
        "SELECT m.peer_id, m.host_id, m.agent_id, m.display_name, m.role, m.active,
                d.display_name AS host_name, d.status AS host_status
         FROM members m LEFT JOIN devices d ON d.host_id = m.host_id
         ORDER BY m.created_at ASC",
        &[],
    )?;
    let mut members: HashMap<String, Map<String, Value>> = HashMap::new();
    let mut members_by_host: HashMap<String, Vec<String>> = HashMap::new();
    for mr in member_rows {
        let pid = map_str(&mr, "peer_id").unwrap_or("").to_string();
        let hid = map_str(&mr, "host_id").unwrap_or("").to_string();
        members_by_host.entry(hid).or_default().push(pid.clone());
        members.insert(pid, mr);
    }

    // Projects in scope
    let project_rows: Vec<Map<String, Value>> = match &scope {
        Some(pid) => {
            let row = query_one_map(
                conn,
                "SELECT project_id FROM projects WHERE project_id = ?",
                &[SqlValue::Text(pid.clone())],
            )?;
            row.map(|r| vec![r]).unwrap_or_default()
        }
        None => query_maps(conn, "SELECT project_id FROM projects ORDER BY created_at ASC", &[])?,
    };
    let scope_ids: Vec<String> = project_rows
        .iter()
        .filter_map(|r| map_str(r, "project_id").map(|s| s.to_string()))
        .collect();

    // Areas in scope (id -> {name, branch, owner_host_id, created_at})
    let (area_where, area_params) = match &scope {
        Some(pid) => (
            "WHERE project_id = ?",
            vec![SqlValue::Text(pid.clone())],
        ),
        None => ("", Vec::new()),
    };
    let area_rows = query_maps(
        conn,
        &format!(
            "SELECT area_id, project_id, name, branch, owner_host_id, created_at
             FROM areas {area_where} ORDER BY created_at ASC"
        ),
        &area_params,
    )?;

    let mut area_owner_hosts: HashMap<(String, String), String> = HashMap::new(); // (project, host)
    for a in &area_rows {
        if let (Some(aid), Some(pid), Some(host)) = (
            map_str(a, "area_id"),
            map_str(a, "project_id"),
            map_str(a, "owner_host_id").filter(|h| !h.is_empty()),
        ) {
            area_owner_hosts.insert((pid.to_string(), host.to_string()), aid.to_string());
        }
    }

    // Accumulate participants
    let mut acc: HashMap<String, ParticipantAccum> = HashMap::new();

    for pid in &scope_ids {
        // Explicit rows
        let explicit_rows = query_maps(
            conn,
            "SELECT peer_id, project_role, owned_area_ids_json, notes
             FROM project_members WHERE project_id = ?",
            &[SqlValue::Text(pid.clone())],
        )?;
        for er in explicit_rows {
            let peer = map_str(&er, "peer_id").unwrap_or("").to_string();
            record_participant(&mut acc, &members, &peer, pid, true);
            if let Some(entry) = acc.get_mut(&peer) {
                entry.project_role = map_str(&er, "project_role").map(|s| s.to_string());
                if let Value::Array(arr) =
                    parse_json_str(er.get("owned_area_ids_json"), Value::Array(Vec::new()))
                {
                    entry.owned_area_ids = arr
                        .into_iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect();
                }
                entry.notes = map_str(&er, "notes").unwrap_or("").to_string();
            }
        }

        // Inferred: area owner hosts -> all members of that host
        for ((owner_pid, host), _) in area_owner_hosts.iter() {
            if owner_pid == pid {
                if let Some(peers) = members_by_host.get(host) {
                    for peer in peers {
                        record_participant(&mut acc, &members, peer, pid, false);
                    }
                }
            }
        }

        // Inferred: task assignees / verifiers
        let task_rows = query_maps(
            conn,
            "SELECT DISTINCT assignee_id AS aid FROM tasks WHERE project_id = ? AND assignee_id IS NOT NULL
             UNION
             SELECT DISTINCT verifier_id AS aid FROM tasks WHERE project_id = ? AND verifier_id IS NOT NULL",
            &[SqlValue::Text(pid.clone()), SqlValue::Text(pid.clone())],
        )?;
        for tr in task_rows {
            if let Some(aid) = map_str(&tr, "aid").filter(|s| !s.is_empty()) {
                record_participant(&mut acc, &members, aid, pid, false);
            }
        }

        // Inferred: thread creators that map to members
        let thread_rows = query_maps(
            conn,
            "SELECT DISTINCT created_by FROM threads WHERE project_id = ?",
            &[SqlValue::Text(pid.clone())],
        )?;
        for thr in thread_rows {
            if let Some(creator) = map_str(&thr, "created_by").filter(|s| !s.is_empty()) {
                record_participant(&mut acc, &members, creator, pid, false);
            }
        }
    }

    // Active tasks per assignee
    let placeholders = vec!["?"; ACTIVE_TASK_STATUSES.len()].join(",");
    let active_params: Vec<SqlValue> = ACTIVE_TASK_STATUSES
        .iter()
        .map(|s| SqlValue::Text((*s).to_string()))
        .collect();
    let active_task_rows = query_maps(
        conn,
        &format!(
            "SELECT t.task_id, t.project_id, t.title, t.status, t.priority, t.assignee_id
             FROM tasks t
             WHERE t.status IN ({placeholders}) AND t.assignee_id IS NOT NULL
             ORDER BY t.sort_order ASC, t.created_at ASC"
        ),
        &active_params,
    )?;
    let mut active_tasks: HashMap<String, Vec<Value>> = HashMap::new();
    for tr in active_task_rows {
        let assignee = map_str(&tr, "assignee_id").unwrap_or("").to_string();
        let task_project = map_str(&tr, "project_id").unwrap_or("").to_string();
        let in_scope = scope
            .as_ref()
            .map(|s| s == &task_project)
            .unwrap_or(scope_ids.iter().any(|p| p == &task_project));
        if !in_scope {
            continue;
        }
        active_tasks.entry(assignee).or_default().push(json!({
            "task_id": map_str(&tr, "task_id").unwrap_or(""),
            "title": map_str(&tr, "title").unwrap_or(""),
            "status": map_str(&tr, "status").unwrap_or(""),
            "priority": map_str(&tr, "priority").unwrap_or("P1"),
        }));
    }

    // Assemble output
    let mut ordered_peers: Vec<String> = acc.keys().cloned().collect();
    ordered_peers.sort_by(|a, b| {
        let pa = members.get(a).and_then(|m| map_str(m, "display_name"));
        let pb = members.get(b).and_then(|m| map_str(m, "display_name"));
        let da = pa.unwrap_or(a);
        let db = pb.unwrap_or(b);
        da.cmp(db).then_with(|| a.cmp(b))
    });

    let mut out = Vec::with_capacity(ordered_peers.len());
    for peer in ordered_peers {
        let Some(entry) = acc.get(&peer) else { continue };
        let Some(m) = members.get(&peer) else { continue };
        let host_id = map_str(m, "host_id").unwrap_or("").to_string();

        // owned_areas: explicit owned_area_ids first, then host-owned areas in scope
        let mut owned_ids: Vec<String> = entry.owned_area_ids.clone();
        for a in &area_rows {
            let a_pid = map_str(a, "project_id").unwrap_or("");
            let a_id = map_str(a, "area_id").unwrap_or("");
            let owner = map_str(a, "owner_host_id").unwrap_or("");
            if owner == host_id
                && entry.projects.iter().any(|p| p == a_pid)
                && !owned_ids.iter().any(|x| x == a_id)
            {
                owned_ids.push(a_id.to_string());
            }
        }
        let owned_areas: Vec<Value> = owned_ids
            .iter()
            .filter_map(|aid| {
                area_rows
                    .iter()
                    .find(|a| map_str(a, "area_id") == Some(aid.as_str()))
                    .map(|a| {
                        json!({
                            "area_id": aid,
                            "name": map_str(a, "name").unwrap_or(""),
                            "branch": map_str(a, "branch").unwrap_or(""),
                        })
                    })
            })
            .collect();

        let tasks = active_tasks.remove(&peer).unwrap_or_default();
        let active_task_count = tasks.len();

        out.push(json!({
            "peer_id": peer,
            "display_name": m.get("display_name").cloned().unwrap_or(Value::Null),
            "host_id": m.get("host_id").cloned().unwrap_or(Value::Null),
            "host_name": m.get("host_name").cloned().unwrap_or(Value::Null),
            "host_status": m.get("host_status").cloned().unwrap_or(Value::Null),
            "agent_id": m.get("agent_id").cloned().unwrap_or(Value::Null),
            "role": m.get("role").cloned().unwrap_or(Value::Null),
            "active": m.get("active").cloned().unwrap_or(Value::Null),
            "project_role": entry.project_role.clone(),
            "source": if entry.explicit { "explicit" } else { "inferred" },
            "owned_areas": owned_areas,
            "active_tasks": tasks,
            "active_task_count": active_task_count,
            "project_ids": entry.projects.clone(),
            "notes": entry.notes.clone(),
        }));
    }
    Ok(out)
}

/// List devices annotated with project participation (UXI-R02).
///
/// Every host is annotated with `in_project: bool` (participation in the
/// scoped project) and `project_ids: Vec<String>` (all projects in which the
/// host or any of its members participates within the query scope).
pub fn list_devices_scoped(
    conn: &Connection,
    project_id: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    let participants = list_project_participants(conn, project_id)?;

    // host -> set of projects it participates in (via its members)
    let mut host_projects: HashMap<String, std::collections::BTreeSet<String>> = HashMap::new();
    for p in &participants {
        let hid = p.get("host_id").and_then(Value::as_str).unwrap_or("");
        if hid.is_empty() {
            continue;
        }
        if let Some(projects) = p.get("project_ids").and_then(Value::as_array) {
            for proj in projects.iter().filter_map(Value::as_str) {
                host_projects
                    .entry(hid.to_string())
                    .or_default()
                    .insert(proj.to_string());
            }
        }
    }

    // Areas owned directly by the host also count as host participation
    let (area_where, area_params) = match project_id.filter(|s| !s.is_empty()) {
        Some(pid) => (
            "WHERE project_id = ?",
            vec![SqlValue::Text(pid.to_string())],
        ),
        None => ("", Vec::new()),
    };
    let area_rows = query_maps(
        conn,
        &format!(
            "SELECT project_id, owner_host_id FROM areas {area_where}"
        ),
        &area_params,
    )?;
    for a in &area_rows {
        if let (Some(pid), Some(host)) = (
            map_str(a, "project_id"),
            map_str(a, "owner_host_id").filter(|h| !h.is_empty()),
        ) {
            host_projects
                .entry(host.to_string())
                .or_default()
                .insert(pid.to_string());
        }
    }

    let devices = list_devices(conn)?;
    let scope_pid = project_id.filter(|s| !s.is_empty());
    let mut out = Vec::with_capacity(devices.len());
    for mut d in devices {
        if let Some(obj) = d.as_object_mut() {
            let host_id = obj.get("host_id").and_then(Value::as_str).unwrap_or("").to_string();
            let projects: Vec<String> = host_projects
                .get(&host_id)
                .map(|set| set.iter().cloned().collect())
                .unwrap_or_default();
            let in_project = match scope_pid {
                Some(pid) => projects.iter().any(|p| p == pid),
                None => !projects.is_empty(),
            };
            obj.insert("in_project".into(), Value::from(in_project));
            obj.insert(
                "project_ids".into(),
                Value::Array(projects.into_iter().map(Value::from).collect()),
            );
        }
        out.push(d);
    }
    Ok(out)
}

pub fn create_device(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let host_id = data_str_trimmed(obj, "host_id");
    let display_name = data_str_trimmed(obj, "display_name");
    if host_id.is_empty() {
        return Err(DbError::Validation("host_id is required.".to_string()));
    }
    if display_name.is_empty() {
        return Err(DbError::Validation("display_name is required.".to_string()));
    }
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM devices WHERE host_id = ?",
        &[SqlValue::Text(host_id.clone())],
    )?
    .is_some()
    {
        return Err(DbError::Conflict(format!(
            "Device already exists: {host_id}"
        )));
    }

    let tailscale_ip = data_opt_str(obj, "tailscale_ip")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let raw_token = generate_urlsafe_token();
    let token_hash = hash_token(&raw_token);
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO devices (
                host_id, display_name, tailscale_ip, token_hash,
                status, last_seen_at, created_at
            ) VALUES (?1, ?2, ?3, ?4, 'active', NULL, ?5)",
            rusqlite::params![host_id, display_name, tailscale_ip, token_hash, ts],
        )?;
        Ok(())
    })?;

    Ok(json!({
        "host_id": host_id,
        "display_name": display_name,
        "tailscale_ip": tailscale_ip,
        "status": "active",
        "created_at": ts,
        "token": raw_token,
    }))
}

pub fn rotate_device_token(conn: &Connection, host_id: &str) -> Result<Value, DbError> {
    let row = query_one_map(
        conn,
        "SELECT host_id, display_name, tailscale_ip, created_at, person_id FROM devices WHERE host_id = ?",
        &[SqlValue::Text(host_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Device not found: {host_id}")))?;

    let is_member = map_str(&row, "person_id").is_some_and(|s| !s.is_empty());
    let raw_token = if is_member {
        format!("{MEMBER_TOKEN_PREFIX}{}", generate_urlsafe_token())
    } else {
        generate_urlsafe_token()
    };
    let token_hash = if is_member {
        hash_member_token(&raw_token)
    } else {
        hash_token(&raw_token)
    };

    with_transaction(conn, |c| {
        c.execute(
            "UPDATE devices SET token_hash = ?1, status = 'active' WHERE host_id = ?2",
            rusqlite::params![token_hash, host_id],
        )?;
        Ok(())
    })?;

    Ok(json!({
        "host_id": host_id,
        "display_name": row.get("display_name").cloned().unwrap_or(Value::Null),
        "tailscale_ip": row.get("tailscale_ip").cloned().unwrap_or(Value::Null),
        "status": "active",
        "token": raw_token,
    }))
}

pub fn create_enrollment_code(
    conn: &Connection,
    os: &str,
    display_name: &str,
    teamd_url: &str,
    ttl_ms: i64,
) -> Result<Value, DbError> {
    let os_trimmed = os.trim().to_ascii_lowercase();
    let normalized_os = if os_trimmed.is_empty() {
        "macos"
    } else {
        match os_trimmed.as_str() {
            "macos" => "macos",
            "linux" => "linux",
            "windows" => "windows",
            _ => {
                return Err(DbError::Validation(format!(
                    "Unsupported os '{os}': must be one of macos, linux, windows."
                )));
            }
        }
    };

    let display_name = display_name.trim();
    let teamd_url = teamd_url.trim();

    let mut rand_bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut rand_bytes);
    let raw_code = format!("enr_{}", hex::encode(rand_bytes));
    let code_hash = hash_token(&raw_code);
    let now = now_ms();
    let expires_at = now + ttl_ms.max(60_000);

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO enrollment_codes (
                code_hash, os, display_name, teamd_url,
                expires_at, used_at, used_by_host, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, ?6)",
            rusqlite::params![
                code_hash,
                normalized_os,
                display_name,
                teamd_url,
                expires_at,
                now
            ],
        )?;
        Ok(())
    })?;

    Ok(json!({
        "code": raw_code,
        "os": normalized_os,
        "display_name": display_name,
        "teamd_url": teamd_url,
        "expires_at": expires_at,
        "created_at": now,
    }))
}

pub fn validate_enrollment_code(conn: &Connection, raw_code: &str) -> Result<Value, DbError> {
    let trimmed = raw_code.trim();
    if trimmed.is_empty() {
        return Err(DbError::Validation(
            "Enrollment code is required.".to_string(),
        ));
    }

    let code_hash = hash_token(trimmed);
    let row = query_one_map(
        conn,
        "SELECT code_hash, os, display_name, teamd_url, expires_at, used_at, used_by_host, created_at
         FROM enrollment_codes
         WHERE code_hash = ?1",
        &[SqlValue::Text(code_hash)],
    )?
    .ok_or_else(|| DbError::NotFound("Enrollment code not found.".to_string()))?;

    if map_i64(&row, "used_at").is_some() {
        return Err(DbError::Conflict(
            "Enrollment code has already been used.".to_string(),
        ));
    }

    let expires_at = map_i64(&row, "expires_at").unwrap_or(0);
    if expires_at <= now_ms() {
        return Err(DbError::Validation(
            "Enrollment code has expired.".to_string(),
        ));
    }

    Ok(json!({
        "valid": true,
        "os": row.get("os").cloned().unwrap_or_else(|| json!("macos")),
        "display_name": row.get("display_name").cloned().unwrap_or_else(|| json!("")),
        "teamd_url": row.get("teamd_url").cloned().unwrap_or_else(|| json!("")),
        "expires_at": expires_at,
        "created_at": row.get("created_at").cloned().unwrap_or(Value::Null),
    }))
}

pub fn consume_enrollment_code_and_register(
    conn: &Connection,
    raw_code: &str,
    host_id: &str,
    display_name: Option<&str>,
    tailscale_ip: Option<&str>,
    peer_id: Option<&str>,
    role: Option<&str>,
) -> Result<Value, DbError> {
    let trimmed_code = raw_code.trim();
    if trimmed_code.is_empty() {
        return Err(DbError::Validation(
            "Enrollment code is required.".to_string(),
        ));
    }
    let host_id = host_id.trim();
    if host_id.is_empty() {
        return Err(DbError::Validation("host_id is required.".to_string()));
    }

    let code_hash = hash_token(trimmed_code);
    let tailscale_ip_clean = tailscale_ip
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let peer_id_clean = peer_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let effective_role = role
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("coder");

    with_transaction(conn, |c| {
        let existing_person: Option<String> = c
            .query_row(
                "SELECT person_id FROM devices WHERE host_id = ?1",
                [host_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        if existing_person.is_some_and(|p| !p.is_empty()) {
            return Err(DbError::Conflict(format!(
                "'{host_id}' is a team member's computer. Invite them again to replace it."
            )));
        }
        let now = now_ms();
        let row = query_one_map(
            c,
            "SELECT code_hash, os, display_name, teamd_url, expires_at, used_at, used_by_host, created_at
             FROM enrollment_codes
             WHERE code_hash = ?1",
            &[SqlValue::Text(code_hash.clone())],
        )?
        .ok_or_else(|| DbError::NotFound("Enrollment code not found.".to_string()))?;

        if map_i64(&row, "used_at").is_some() {
            return Err(DbError::Conflict(
                "Enrollment code has already been used.".to_string(),
            ));
        }

        let expires_at = map_i64(&row, "expires_at").unwrap_or(0);
        if expires_at <= now {
            return Err(DbError::Validation(
                "Enrollment code has expired.".to_string(),
            ));
        }

        let updated = c.execute(
            "UPDATE enrollment_codes
             SET used_at = ?1, used_by_host = ?2
             WHERE code_hash = ?3 AND used_at IS NULL",
            rusqlite::params![now, host_id, code_hash],
        )?;
        if updated == 0 {
            return Err(DbError::Conflict(
                "Enrollment code has already been used.".to_string(),
            ));
        }

        let code_display_name = map_str(&row, "display_name").unwrap_or("").trim();
        let effective_name = display_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                if !code_display_name.is_empty() {
                    Some(code_display_name)
                } else {
                    None
                }
            })
            .unwrap_or(host_id)
            .to_string();

        let raw_token = generate_urlsafe_token();
        let token_hash = hash_token(&raw_token);

        c.execute(
            "INSERT INTO devices (
                host_id, display_name, tailscale_ip, token_hash,
                status, last_seen_at, created_at
            ) VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?5)
            ON CONFLICT(host_id) DO UPDATE SET
                display_name = excluded.display_name,
                tailscale_ip = COALESCE(excluded.tailscale_ip, devices.tailscale_ip),
                token_hash = excluded.token_hash,
                status = 'active',
                last_seen_at = excluded.last_seen_at",
            rusqlite::params![
                host_id,
                effective_name,
                tailscale_ip_clean,
                token_hash,
                now
            ],
        )?;

        let effective_tailscale_ip = query_one_map(
            c,
            "SELECT tailscale_ip FROM devices WHERE host_id = ?1",
            &[SqlValue::Text(host_id.to_string())],
        )?
        .and_then(|r| r.get("tailscale_ip").cloned())
        .unwrap_or(Value::Null);

        if let Some(pid) = peer_id_clean.as_deref() {
            c.execute(
                "INSERT INTO members (
                    peer_id, host_id, agent_id, display_name,
                    role, skills, capacity, active, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, '[]', 1, 1, ?6)
                ON CONFLICT(peer_id) DO UPDATE SET
                    host_id = excluded.host_id,
                    agent_id = excluded.agent_id,
                    display_name = excluded.display_name,
                    role = excluded.role,
                    active = 1",
                rusqlite::params![pid, host_id, pid, effective_name, effective_role, now],
            )?;
        }

        Ok(json!({
            "ok": true,
            "host_id": host_id,
            "display_name": effective_name,
            "tailscale_ip": effective_tailscale_ip,
            "token": raw_token,
            "status": "active",
            "enrolled_at": now,
        }))
    })
}

pub fn unregister_device(
    conn: &Connection,
    host_id: &str,
    purge: bool,
) -> Result<Value, DbError> {
    let host_id = host_id.trim();
    if host_id.is_empty() {
        return Err(DbError::Validation("host_id is required.".to_string()));
    }

    with_transaction(conn, |c| {
        let existing_person: Option<Option<String>> = c
            .query_row(
                "SELECT person_id FROM devices WHERE host_id = ?1",
                [host_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(person_opt) = existing_person else {
            return Err(DbError::NotFound(format!("Device not found: {host_id}")));
        };
        super::people::release_host_tasks_tx(
            c,
            host_id,
            person_opt.as_deref().filter(|s| !s.is_empty()),
            None,
            "computer_disconnected",
            now_ms(),
        )?;

        c.execute(
            "UPDATE devices SET token_hash = '', status = 'revoked' WHERE host_id = ?1",
            rusqlite::params![host_id],
        )?;
        c.execute(
            "UPDATE members SET active = 0 WHERE host_id = ?1",
            rusqlite::params![host_id],
        )?;

        let mut purged = false;
        if purge {
            c.execute(
                "UPDATE tasks
                 SET assignee_id = NULL, version = version + 1
                 WHERE assignee_id IN (SELECT peer_id FROM members WHERE host_id = ?1)",
                rusqlite::params![host_id],
            )?;
            c.execute(
                "UPDATE tasks
                 SET verifier_id = NULL, version = version + 1
                 WHERE verifier_id IN (SELECT peer_id FROM members WHERE host_id = ?1)",
                rusqlite::params![host_id],
            )?;
            c.execute(
                "UPDATE areas SET owner_host_id = NULL WHERE owner_host_id = ?1",
                rusqlite::params![host_id],
            )?;

            let _ = with_transaction(c, |sc| {
                sc.execute(
                    "DELETE FROM members WHERE host_id = ?1",
                    rusqlite::params![host_id],
                )?;
                Ok(())
            });

            match with_transaction(c, |sc| {
                sc.execute(
                    "DELETE FROM devices WHERE host_id = ?1",
                    rusqlite::params![host_id],
                )?;
                Ok(())
            }) {
                Ok(()) => {
                    purged = true;
                }
                Err(DbError::Sqlite(_)) => {
                    // Preserve device row as revoked if a non-nullable FK (e.g. evidence.reporter_host_id) references it.
                    purged = false;
                }
                Err(other) => return Err(other),
            }
        }

        Ok(json!({
            "ok": true,
            "host_id": host_id,
            "purged": purged,
            "status": if purged { "deleted" } else { "revoked" },
        }))
    })
}

pub fn get_overview(
    conn: &Connection,
    project_id: Option<&str>,
    milestone_id: Option<&str>,
) -> Result<Value, DbError> {
    let projects = list_projects(conn, false)?;
    let eff_project_id = project_id.filter(|s| !s.is_empty());
    let active_project_ids: Option<HashSet<String>> = if eff_project_id.is_none() {
        Some(
            projects
                .iter()
                .filter_map(|p| p.get("project_id").and_then(|v| v.as_str()).map(str::to_string))
                .collect(),
        )
    } else {
        None
    };
    let in_scope = |item: &Value| -> bool {
        match &active_project_ids {
            None => true,
            Some(ids) => item
                .get("project_id")
                .and_then(|v| v.as_str())
                .map(|pid| ids.contains(pid))
                .unwrap_or(false),
        }
    };
    let milestones: Vec<Value> = list_milestones(conn, eff_project_id)?
        .into_iter()
        .filter(|m| in_scope(m))
        .collect();
    let tasks: Vec<Value> = list_tasks(conn, eff_project_id, milestone_id, None, None)?
        .into_iter()
        .filter(|t| in_scope(t))
        .collect();
    let areas: Vec<Value> = list_areas(conn, eff_project_id)?
        .into_iter()
        .filter(|a| in_scope(a))
        .collect();
    let inbox: Vec<Value> = if let Some(ids) = &active_project_ids {
        let mut combined = Vec::new();
        for pid in ids {
            combined.extend(list_inbox(conn, Some(pid))?);
        }
        combined
    } else {
        list_inbox(conn, eff_project_id)?
    };
    let devices = list_devices(conn)?;

    let countable_tasks: Vec<&Value> = tasks
        .iter()
        .filter(|t| is_countable_progress_task(t))
        .collect();
    let total_tasks = countable_tasks.len();
    let done_tasks = countable_tasks
        .iter()
        .filter(|t| is_done_progress_task(t))
        .count();
    let blocked_tasks = countable_tasks
        .iter()
        .filter(|t| t.get("status").and_then(|v| v.as_str()) == Some("blocked"))
        .count();
    let now = now_ms();
    let active_tasks = countable_tasks
        .iter()
        .filter(|t| {
            t.get("status")
                .and_then(|v| v.as_str())
                .map(|s| ACTIVE_TASK_STATUSES.contains(&s))
                .unwrap_or(false)
        })
        .count();
    let live_working_tasks = countable_tasks
        .iter()
        .filter(|t| {
            let status = t.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if status != "running" && status != "verifying" {
                return false;
            }
            if t.get("device_silent")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                return false;
            }
            let lease_live = t
                .get("lease_until")
                .and_then(|v| v.as_i64())
                .map(|lease| lease > now)
                .unwrap_or(false);
            let heartbeat_live = t
                .get("last_heartbeat")
                .and_then(|v| v.as_i64())
                .map(|hb| is_fresh_liveness_ts(hb, now))
                .unwrap_or(false);
            let updated_live = t
                .get("updated_at")
                .and_then(|v| v.as_i64())
                .map(|upd| is_fresh_liveness_ts(upd, now))
                .unwrap_or(false);
            lease_live || heartbeat_live || updated_live
        })
        .count();
    let stuck_tasks: Vec<Value> = countable_tasks
        .iter()
        .filter(|t| {
            !is_human_assignee(t)
                && t.get("device_silent")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
        })
        .map(|t| {
            json!({
                "task_id": t.get("task_id").cloned().unwrap_or(Value::Null),
                "project_id": t.get("project_id").cloned().unwrap_or(Value::Null),
                "milestone_id": t.get("milestone_id").cloned().unwrap_or(Value::Null),
                "title": t.get("title").cloned().unwrap_or(Value::Null),
                "status": t.get("status").cloned().unwrap_or(Value::Null),
                "assignee_id": t.get("assignee_id").cloned().unwrap_or(Value::Null),
                "assignee_name": t.get("assignee_name").cloned().unwrap_or(Value::Null),
                "assignee_host": t.get("assignee_host").cloned().unwrap_or(Value::Null),
                "device_presence": t.get("device_presence").cloned().unwrap_or(Value::Null),
                "device_silent": t.get("device_silent").cloned().unwrap_or(Value::from(false)),
                "device_silent_minutes": t.get("device_silent_minutes").cloned().unwrap_or(Value::Null),
                "maybe_stuck": t.get("maybe_stuck").cloned().unwrap_or(Value::from(false)),
                "stuck_reason": t.get("stuck_reason").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    let stuck_task_count = stuck_tasks.len();
    let verified_tasks = countable_tasks
        .iter()
        .filter(|t| t.get("status").and_then(|v| v.as_str()) == Some("verified"))
        .count();
    let pct = round_pct(done_tasks, total_tasks);

    let mut status_counts: BTreeMap<String, usize> = BTreeMap::new();
    for t in &tasks {
        if let Some(st) = t.get("status").and_then(|v| v.as_str()) {
            *status_counts.entry(st.to_string()).or_insert(0) += 1;
        }
    }

    let at_risk_milestones = milestones
        .iter()
        .filter(|m| m.get("health").and_then(|v| v.as_str()) == Some("at_risk"))
        .count();
    let late_milestones = milestones
        .iter()
        .filter(|m| m.get("health").and_then(|v| v.as_str()) == Some("late"))
        .count();
    let drift_areas = areas
        .iter()
        .filter(|a| {
            a.get("branch_state").and_then(|v| v.as_str()) == Some("drift_warn")
                || a.get("area_violation").and_then(|v| v.as_i64()).unwrap_or(0) != 0
        })
        .count();
    let unapproved_areas = areas
        .iter()
        .filter(|a| a.get("approved_by").map(|v| v.is_null()).unwrap_or(true))
        .count();

    let inbox_counts = json!({
        "total": inbox.len(),
        "area_approval": inbox.iter().filter(|i| i.get("kind").and_then(|v| v.as_str()) == Some("area_approval")).count(),
        "thread": inbox.iter().filter(|i| i.get("kind").and_then(|v| v.as_str()) == Some("thread")).count(),
        "blocked_task": inbox.iter().filter(|i| i.get("kind").and_then(|v| v.as_str()) == Some("blocked_task")).count(),
        "merge_pr": inbox.iter().filter(|i| i.get("kind").and_then(|v| v.as_str()) == Some("merge_pr")).count(),
        "check_task": inbox.iter().filter(|i| i.get("kind").and_then(|v| v.as_str()) == Some("check_task")).count(),
        "stalled_assignment": inbox.iter().filter(|i| i.get("kind").and_then(|v| v.as_str()) == Some("stalled_assignment")).count(),
        "no_progress": inbox.iter().filter(|i| i.get("kind").and_then(|v| v.as_str()) == Some("no_progress")).count(),
    });

    let active_devices: Vec<&Value> = devices
        .iter()
        .filter(|d| d.get("status").and_then(|v| v.as_str()) != Some("revoked"))
        .collect();
    let online_devices = active_devices
        .iter()
        .filter(|d| d.get("presence").and_then(|v| v.as_str()) == Some("online"))
        .count();
    let slow_devices = active_devices
        .iter()
        .filter(|d| d.get("presence").and_then(|v| v.as_str()) == Some("slow"))
        .count();
    let silent_devices = active_devices
        .iter()
        .filter(|d| d.get("presence").and_then(|v| v.as_str()) == Some("silent"))
        .count();
    let never_devices = active_devices
        .iter()
        .filter(|d| d.get("presence").and_then(|v| v.as_str()) == Some("never"))
        .count();
    let total_devices = active_devices.len();

    let kpi = json!({
        "total_tasks": total_tasks,
        "done_tasks": done_tasks,
        "done": done_tasks,
        "total": total_tasks,
        "pct": pct,
        "at_risk_milestones": at_risk_milestones,
        "at_risk": at_risk_milestones,
        "late_milestones": late_milestones,
        "inbox_count": inbox.len(),
        "drift_areas": drift_areas,
        "drift_count": drift_areas,
        "blocked_tasks": blocked_tasks,
        "active_tasks": active_tasks,
        "live_working_tasks": live_working_tasks,
        "stuck_tasks": stuck_task_count,
        "quiet_tasks": stuck_task_count,
        "verified_tasks": verified_tasks,
        "unapproved_areas": unapproved_areas,
        "online_devices": online_devices,
        "slow_devices": slow_devices,
        "silent_devices": silent_devices,
        "never_devices": never_devices,
        "total_devices": total_devices,
    });

    let ms_summary: Vec<Value> = milestones
        .iter()
        .map(|m| {
            json!({
                "milestone_id": m.get("milestone_id").cloned().unwrap_or(Value::Null),
                "project_id": m.get("project_id").cloned().unwrap_or(Value::Null),
                "title": m.get("title").cloned().unwrap_or(Value::Null),
                "status": m.get("status").cloned().unwrap_or(Value::Null),
                "start_at": m.get("start_at").cloned().unwrap_or(Value::Null),
                "due_at": m.get("due_at").cloned().unwrap_or(Value::Null),
                "sort_order": m.get("sort_order").and_then(|v| v.as_i64()).unwrap_or(0),
                "pct": m.get("pct").cloned().unwrap_or(json!(0)),
                "done_count": m.get("done_count").cloned().unwrap_or(json!(0)),
                "total_count": m.get("total_count").cloned().unwrap_or(json!(0)),
                "health": m.get("health").cloned().unwrap_or(Value::Null),
                "health_reasons": m.get("health_reasons").cloned().unwrap_or_else(|| json!([])),
                "days_left": m.get("days_left").cloned().unwrap_or(Value::Null),
                "days_overdue": m.get("days_overdue").cloned().unwrap_or(Value::Null),
                "due_changes": m.get("due_changes").cloned().unwrap_or_else(|| json!([])),
                "first_due_at": m.get("first_due_at").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();

    let telemetry = get_telemetry_summary(conn, project_id)?;
    let external_waiting_threads = if let Some(pid) = project_id.filter(|s| !s.is_empty()) {
        conn.query_row(
            "SELECT COUNT(*) FROM threads WHERE status NOT IN ('resolved', 'deferred') AND waiting_on = 'external' AND project_id = ?",
            rusqlite::params![pid],
            |r| r.get::<_, i64>(0),
        )?
    } else {
        conn.query_row(
            "SELECT COUNT(*) FROM threads WHERE status NOT IN ('resolved', 'deferred') AND waiting_on = 'external'",
            [],
            |r| r.get::<_, i64>(0),
        )?
    };

    Ok(json!({
        "filters": {
            "project_id": project_id,
            "milestone_id": milestone_id,
        },
        "kpi": kpi,
        "telemetry": telemetry,
        "inbox_counts": inbox_counts,
        "counts": {
            "external_waiting_threads": external_waiting_threads,
            "stuck_tasks": stuck_task_count,
            "quiet_tasks": stuck_task_count,
        },
        "stuck_tasks": stuck_tasks,
        "task_counts_by_status": status_counts,
        "projects": projects,
        "milestones": ms_summary,
    }))
}

// ---------------------------------------------------------------------------
// Access control: app settings, one-time pairing codes, paired credentials
// ---------------------------------------------------------------------------
