use super::*;

pub(super) const CONSOLE_CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; manifest-src 'self' data:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'; form-action 'self'";

fn with_console_security_headers(resp: HttpResponse) -> HttpResponse {
    resp.with_header("X-Frame-Options", "DENY")
        .with_header("X-Content-Type-Options", "nosniff")
        .with_header("Referrer-Policy", "no-referrer")
        .with_header("Content-Security-Policy", CONSOLE_CSP)
}

pub(super) fn serve_team_html(state: &ServerState) -> HttpResponse {
    if let Some(dir) = &state.web_dir {
        let candidate = dir.join("team.html");
        if candidate.is_file() {
            if let Ok(bytes) = std::fs::read(&candidate) {
                return with_console_security_headers(HttpResponse::html(200, bytes));
            }
        }
    }
    with_console_security_headers(HttpResponse::html(200, EMBEDDED_TEAM_HTML.as_bytes()))
}

const REMOTE_TODOS_TTL_MS: i64 = 300_000;

fn remote_todos_stale(cached: Option<&(Value, i64)>) -> bool {
    match cached {
        Some((_, synced_at)) => db::now_ms().saturating_sub(*synced_at) > REMOTE_TODOS_TTL_MS,
        None => true,
    }
}

/// Fetch and cache the remote TODO.md summary; `None` when GitHub has nothing to offer.
fn refresh_remote_todos(
    state: &ServerState,
    client: &GitHubClient,
    project_id: &str,
    force: bool,
) -> Option<Value> {
    state
        .with_github_db(|conn| {
            if !force {
                // Another request may have refreshed it while this one waited its turn.
                let cached = db::get_project_remote_todos(conn, project_id).ok().flatten();
                if !remote_todos_stale(cached.as_ref()) {
                    return cached.map(|(v, _)| v);
                }
            }
            github_sync::sync_project_remote_todos(conn, project_id, client, db::now_ms())
                .ok()
                .flatten()
        })
        .ok()
        .flatten()
}

fn parse_optional_i64_query(req: &HttpRequest, key: &str) -> Result<Option<i64>, String> {
    let Some(raw) = req.query_param(key).map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    raw.parse::<i64>()
        .map(Some)
        .map_err(|_| format!("{key} must be a valid integer."))
}

pub(super) fn handle_get(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
) -> HttpResponse {
    let path = req.path.as_str();
    let parts = path_segments(path);

    if matches!(path, "/" | "/team.html" | "/web/team.html") {
        return serve_team_html(state);
    }

    if path == "/health" {
        let mut payload = json!({
            "ok": true,
            "engine": "rust",
            "version": teamd_core::VERSION,
        });
        if let Some(rs) = &state.relay_status {
            payload["relay"] = rs.as_json();
        }
        return HttpResponse::json(200, payload);
    }

    if path == "/api/team/overview" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::get_overview(
            &conn,
            req.query_param("project_id"),
            req.query_param("milestone_id"),
        ) {
            Ok(data) => HttpResponse::json(200, data),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/team/flow" {
        let project_id = req
            .query_param("project_id")
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let days = match parse_optional_i64_query(req, "days") {
            Ok(v) => v,
            Err(msg) => return HttpResponse::json(400, json!({"error": msg})),
        };
        let tz_offset_min = match parse_optional_i64_query(req, "tz_offset_min") {
            Ok(v) => v,
            Err(msg) => return HttpResponse::json(400, json!({"error": msg})),
        };
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let person_id = access.member_person_id();
        let allowed_projects: Option<HashSet<String>> = match person_id {
            Some(pid) => match db::person_allowed_projects(&conn, pid) {
                Ok(list) => Some(list.into_iter().collect()),
                Err(e) => return db_err_response(e),
            },
            None => None,
        };
        return match db::get_team_flow(
            &conn,
            project_id,
            days,
            tz_offset_min,
            allowed_projects.as_ref(),
            person_id,
        ) {
            Ok(data) => HttpResponse::json(200, data),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/projects" {
        let include_archived = parse_bool_query(req, "include_archived");
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_projects(&conn, include_archived) {
            Ok(data) => HttpResponse::json(200, json!({"projects": data})),
            Err(e) => db_err_response(e),
        };
    }

    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "projects"
        && parts[3] == "repo-todos"
    {
        let project_id = parts[2];
        let force_refresh = parse_bool_query(req, "refresh");
        let (local_path, cached) = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::get_project(&conn, project_id) {
                Ok(Some(proj)) => (
                    proj.get("local_path")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string(),
                    db::get_project_remote_todos(&conn, project_id)
                        .ok()
                        .flatten(),
                ),
                Ok(None) => {
                    return HttpResponse::json(
                        404,
                        json!({"error": format!("Project not found: {project_id}")}),
                    )
                }
                Err(e) => return db_err_response(e),
            }
        };

        let local_scanned = if local_path.is_empty() {
            None
        } else {
            teamd_core::todo_scan::scan_repo_todos(std::path::Path::new(&local_path))
        };
        if let Some(scanned) = local_scanned {
            let mut val = serde_json::to_value(scanned).unwrap_or(Value::Null);
            if let Some(obj) = val.as_object_mut() {
                obj.insert("source".into(), json!("local"));
            }
            return HttpResponse::json(
                200,
                json!({
                    "project_id": project_id,
                    "local_path": local_path,
                    "source": "local",
                    "repo_todos": val,
                }),
            );
        }

        // Fallback to cached (or live GitHub-synced) remote TODO.md summary.
        let refreshed = match state.github_client.as_ref() {
            Some(client) if force_refresh || remote_todos_stale(cached.as_ref()) => {
                refresh_remote_todos(state, client, project_id, force_refresh)
            }
            _ => None,
        };
        let remote_val = refreshed.or_else(|| cached.map(|(v, _)| v));
        let source = if remote_val.is_some() {
            json!("github")
        } else {
            Value::Null
        };
        return HttpResponse::json(
            200,
            json!({
                "project_id": project_id,
                "local_path": local_path,
                "source": source,
                "repo_todos": remote_val,
            }),
        );
    }

    if parts.as_slice() == ["api", "projects", parts.get(2).copied().unwrap_or("")]
        && parts.len() == 3
    {
        let project_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::get_project(&conn, project_id) {
            Ok(Some(proj)) => HttpResponse::json(200, json!({"project": proj})),
            Ok(None) => HttpResponse::json(
                404,
                json!({"error": format!("Project not found: {project_id}")}),
            ),
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/projects/<id>/members — explicit project roster (UXI-R02)
    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "projects"
        && parts[3] == "members"
    {
        let project_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        if db::get_project(&conn, project_id)
            .ok()
            .flatten()
            .is_none()
        {
            return HttpResponse::json(
                404,
                json!({"error": format!("Project not found: {project_id}")}),
            );
        }
        return match db::list_project_members(&conn, project_id) {
            Ok(members) => HttpResponse::json(
                200,
                json!({"project_id": project_id, "members": members}),
            ),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/milestones" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_milestones(&conn, req.query_param("project_id")) {
            Ok(data) => HttpResponse::json(200, json!({"milestones": data})),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/wbs" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::get_wbs(&conn, req.query_param("project_id")) {
            Ok(data) => HttpResponse::json(200, data),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/inflight" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match inflight::build_inflight_board(&conn, req.query_param("project_id"), None) {
            Ok(data) => HttpResponse::json(200, data),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/tasks" {
        let mine_person_id =
            parse_bool_query(req, "mine").then(|| access.member_person_id().unwrap_or(db::OWNER_PERSON_ID));
        let assignee_person_id = req
            .query_param("assignee_person_id")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(mine_person_id);
        let assignee_kind = req
            .query_param("assignee_kind")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| mine_person_id.map(|_| "human"));
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_tasks_filtered(
            &conn,
            &db::TaskFilter {
                project_id: req.query_param("project_id"),
                milestone_id: req.query_param("milestone_id"),
                status: req.query_param("status"),
                area_id: req.query_param("area_id"),
                assignee_kind,
                assignee_person_id,
                ..Default::default()
            },
        ) {
            Ok(mut data) => {
                if let Some(host) = req.query_param("assignee_host") {
                    data.retain(|t| {
                        t.get("assignee_host")
                            .and_then(Value::as_str)
                            .map(|h| h == host)
                            .unwrap_or(false)
                            || t.get("assignee_id")
                                .and_then(Value::as_str)
                                .map(|a| a == host)
                                .unwrap_or(false)
                    });
                }
                for task in &mut data {
                    if let Err(e) = crate::mcp::claim::annotate_human_review_task(&conn, task) {
                        return db_err_response(e);
                    }
                }
                HttpResponse::json(200, json!({"tasks": data}))
            }
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/tasks/<id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "tasks" {
        let task_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::get_task(&conn, task_id) {
            Ok(Some(mut task)) => {
                if let Err(e) = crate::mcp::claim::annotate_human_review_task(&conn, &mut task) {
                    return db_err_response(e);
                }
                HttpResponse::json(200, task)
            }
            Ok(None) => HttpResponse::json(404, json!({"error": format!("Task not found: {task_id}")})),
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/tasks/<id>/audit
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "audit" {
        let task_id = parts[2];
        let pagination = match parse_query_pagination(
            req.query_param("limit"),
            req.query_param("offset"),
        ) {
            Ok(p) => p,
            Err(msg) => return HttpResponse::json(400, json!({"error": msg})),
        };
        let audit = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::list_task_audit(&conn, task_id) {
                Ok(a) => a,
                Err(e) => return db_err_response(e),
            }
        };
        let page = if pagination.has_explicit_offset {
            paginate_vec(audit, pagination.limit, pagination.offset)
        } else {
            paginate_tail(audit, pagination.limit)
        };
        return HttpResponse::json(
            200,
            json!({
                "task_id": task_id,
                "audit": page.items,
                "total": page.total,
                "limit": page.limit,
                "offset": page.offset,
                "has_more": page.has_more,
            }),
        );
    }

    // GET /api/tasks/<id>/evidence
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "evidence" {
        let task_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match evidence::list_task_evidence(&conn, task_id) {
            Ok(items) => HttpResponse::json(200, json!({"task_id": task_id, "evidence": items})),
            Err(e) => evidence_err_response(e),
        };
    }

    // GET /api/tasks/<id>/timeline — unified chronological comment/audit/evidence feed (UXI-R01)
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "timeline" {
        let task_id = parts[2];
        let pagination = match parse_query_pagination(
            req.query_param("limit"),
            req.query_param("offset"),
        ) {
            Ok(p) => p,
            Err(msg) => return HttpResponse::json(400, json!({"error": msg})),
        };
        let entries = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let mut entries = match db::get_task_timeline(&conn, task_id) {
                Ok(e) => e,
                Err(e) => return db_err_response(e),
            };
            crate::mcp::rework::enrich_timeline_entries(
                &conn,
                &state.evidence_dir,
                task_id,
                &mut entries,
            );
            entries
        };
        let page = if pagination.has_explicit_offset {
            paginate_vec(entries, pagination.limit, pagination.offset)
        } else {
            paginate_tail(entries, pagination.limit)
        };
        return HttpResponse::json(
            200,
            json!({
                "task_id": task_id,
                "entries": page.items,
                "total": page.total,
                "limit": page.limit,
                "offset": page.offset,
                "has_more": page.has_more,
            }),
        );
    }

    // GET /api/areas/<id>/commits — persisted recent commits w/ local git fallback (UXI-R01)
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "areas" && parts[3] == "commits" {
        let area_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let area = match db::list_areas(&conn, None) {
            Ok(areas) => areas
                .into_iter()
                .find(|a| a.get("area_id").and_then(Value::as_str) == Some(area_id)),
            Err(e) => return db_err_response(e),
        };
        let Some(area) = area else {
            return HttpResponse::json(
                404,
                json!({"error": format!("Area not found: {area_id}")}),
            );
        };
        let branch = area
            .get("branch")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let mut commits = area
            .get("recent_commits")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        // Refresh from local git log when nothing is persisted yet.
        if commits.is_empty() {
            let project_id = area
                .get("project_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let local_path = db::get_project(&conn, &project_id)
                .ok()
                .flatten()
                .and_then(|p| {
                    p.get("local_path")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                })
                .unwrap_or_default();
            if !local_path.is_empty() && db::is_safe_git_branch_ref(&branch) {
                if let Some(fetched) =
                    github_sync::local_git_recent_commits(&local_path, &branch)
                {
                    if !fetched.is_empty() {
                        let _ = db::update_area_git_context(
                            &conn,
                            area_id,
                            Some(&fetched),
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                        );
                        commits = fetched;
                    }
                }
            }
        }
        return HttpResponse::json(
            200,
            json!({"area_id": area_id, "branch": branch, "commits": commits}),
        );
    }

    if path == "/api/areas" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_areas(&conn, req.query_param("project_id")) {
            Ok(data) => HttpResponse::json(200, json!({"areas": data})),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/inbox" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let project_id = req.query_param("project_id");
        return match db::list_inbox(&conn, project_id) {
            Ok(mut data) => {
                if let Err(e) =
                    crate::mcp::claim::merge_unattributed_review_inbox(&conn, project_id, &mut data)
                {
                    return db_err_response(e);
                }
                let total = data.len();
                HttpResponse::json(200, json!({"items": data, "total": total}))
            }
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/threads" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_threads(
            &conn,
            req.query_param("project_id"),
            req.query_param("area_id"),
            req.query_param("kind"),
            req.query_param("status"),
        ) {
            Ok(data) => HttpResponse::json(200, json!({"threads": data})),
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/threads/<id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "threads" {
        let thread_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::get_thread_detail(&conn, thread_id) {
            Ok(detail) => HttpResponse::json(200, detail),
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/threads/<id>/interactions
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "threads" && parts[3] == "interactions" {
        let thread_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_thread_interactions(
            &conn,
            Some(thread_id),
            req.query_param("status"),
            db::now_ms(),
        ) {
            Ok(items) => HttpResponse::json(200, json!({"interactions": items})),
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/interactions?thread_id=<id>&status=<open|answered|dismissed|expired>
    if path == "/api/interactions" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_thread_interactions(
            &conn,
            req.query_param("thread_id"),
            req.query_param("status"),
            db::now_ms(),
        ) {
            Ok(items) => HttpResponse::json(200, json!({"interactions": items})),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/devices" {
        // UXI-R02: optional project scoping — devices are annotated with
        // `in_project` + `project_ids`, and the unified participant roster is
        // returned alongside (all projects when no project_id is given).
        let project_id = req
            .query_param("project_id")
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let devices = match db::list_devices_scoped(&conn, project_id) {
            Ok(d) => d,
            Err(e) => return db_err_response(e),
        };
        let participants = match db::list_project_participants(&conn, project_id) {
            Ok(p) => p,
            Err(e) => return db_err_response(e),
        };
        return HttpResponse::json(
            200,
            json!({
                "devices": devices,
                "project_id": project_id,
                "project_participants": participants,
            }),
        );
    }

    // GET /api/devices/installer?os=macos|linux|windows&code=<raw_code>&teamd_url=<url>
    if path == "/api/devices/installer" {
        let os_raw = req.query_param("os").unwrap_or("macos");
        let target_os = match TargetOs::parse(os_raw) {
            Ok(os) => os,
            Err(msg) => return HttpResponse::json(400, json!({"error": msg})),
        };
        let code = req.query_param("code").unwrap_or("").trim();
        let validated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::validate_enrollment_code(&conn, code) {
                Ok(v) => v,
                Err(e) => return db_err_response(e),
            }
        };
        let stored_url = validated
            .get("teamd_url")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty());
        let teamd_url = derive_teamd_url(req, req.query_param("teamd_url").or(stored_url));
        let display_name = validated
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        let (filename, script) =
            installer::render_installer(target_os, code, &teamd_url, display_name);
        return attachment_text_response(filename, script);
    }

    // GET /api/devices/uninstaller?os=macos|linux|windows&host_id=<id>&teamd_url=<url>
    if path == "/api/devices/uninstaller" {
        let os_raw = req.query_param("os").unwrap_or("macos");
        let target_os = match TargetOs::parse(os_raw) {
            Ok(os) => os,
            Err(msg) => return HttpResponse::json(400, json!({"error": msg})),
        };
        let host_id = req.query_param("host_id").unwrap_or("").trim();
        let teamd_url = derive_teamd_url(req, req.query_param("teamd_url"));
        let (filename, script) = installer::render_uninstaller(target_os, host_id, &teamd_url);
        return attachment_text_response(filename, script);
    }

    HttpResponse::json(404, json!({"error": format!("Not found: {path}")}))
}
