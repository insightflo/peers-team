use super::*;

pub(super) fn handle_patch(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
    effective_required: bool,
) -> HttpResponse {
    let path = req.path.as_str();
    let parts = path_segments(path);

    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };

    // PATCH /api/projects/<project_id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "projects" {
        let project_id = parts[2];
        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::update_project(&conn, project_id, &body) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("project_updated", Some(json!({"project_id": project_id})));
        return HttpResponse::json(200, json!({"project": updated}));
    }

    // PATCH /api/milestones/<milestone_id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "milestones" {
        let milestone_id = parts[2];
        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::update_milestone(&conn, milestone_id, &body) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("milestone_updated", Some(json!({"milestone_id": milestone_id})));
        return HttpResponse::json(200, updated);
    }

    // PATCH /api/threads/<thread_id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "threads" {
        let thread_id = parts[2];
        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::update_thread(&conn, thread_id, &body) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("thread_updated", Some(json!({"thread_id": thread_id})));
        return HttpResponse::json(200, updated);
    }

    // PATCH /api/areas/<area_id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "areas" {
        let area_id = parts[2];
        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::update_area(&conn, area_id, &body) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("area_updated", Some(json!({"area_id": area_id})));
        return HttpResponse::json(200, updated);
    }

    // PATCH /api/tasks/<task_id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "tasks" {
        let task_id = parts[2];
        if let Err(msg) = validate_json_str_size(
            &body,
            "description",
            "task description",
            MAX_TASK_DESCRIPTION_BYTES,
        ) {
            return payload_too_large_response(msg);
        }
        let actor = body
            .get("actor")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let target_head = body
            .get("target_head")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let (mut updated, wrote_target_head) = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let mut u = match db::update_task(&conn, task_id, &body, actor) {
                Ok(u) => u,
                Err(DbError::Conflict(msg)) => {
                    return HttpResponse::json(
                        409,
                        json!({
                            "error": format!("다른 작업자가 먼저 수정했습니다. 새로고침 후 다시 시도해 주세요. ({msg})"),
                            "code": "version_conflict",
                            "detail": msg,
                        }),
                    );
                }
                Err(e) => return db_err_response(e),
            };
            let mut wrote_head = false;
            if let Some(head) = target_head {
                let is_human = is_person_at_console(req, access);
                let is_unauth_local =
                    !effective_required && matches!(access, RequestAccess::Anonymous);
                let head_source = if is_human {
                    Some("human")
                } else if is_unauth_local {
                    Some("pt")
                } else {
                    Some("agent")
                };
                let caller_host = match access {
                    RequestAccess::Machine { host_id, .. } => Some(host_id.as_str()),
                    _ => None,
                };
                let authorized = if is_human || is_unauth_local {
                    true
                } else if let Some(host) = caller_host {
                    crate::mcp::claim::can_write_task_link_metadata(
                        &conn,
                        &u,
                        Some(host),
                        false,
                    )
                    .unwrap_or(false)
                } else {
                    true
                };
                let head_stage = if u.get("status").and_then(Value::as_str) == Some("verifying") {
                    Some("verifying")
                } else {
                    Some("work")
                };
                if authorized {
                    match db::set_task_target_head(
                        &conn,
                        task_id,
                        head,
                        actor,
                        caller_host,
                        is_human,
                        head_stage,
                        head_source,
                        db::now_ms(),
                    ) {
                        Ok(changed) => {
                            wrote_head = changed;
                            if changed {
                                if let Ok(Some(refreshed)) = db::get_task(&conn, task_id) {
                                    u = refreshed;
                                }
                            }
                        }
                        Err(e) => return db_err_response(e),
                    }
                }
            }
            (u, wrote_head)
        };
        if wrote_target_head && reevaluate_pending_link_evidence(state, task_id) {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            if let Ok(Some(refreshed)) = db::get_task(&conn, task_id) {
                updated = refreshed;
            }
        }
        let hint_snapshot = updated.clone();
        crate::mcp::claim::attach_target_head_hint(&mut updated, &hint_snapshot);
        state.publish("task_updated", Some(json!({"task_id": task_id})));
        return HttpResponse::json(200, updated);
    }

    HttpResponse::json(404, json!({"error": format!("Not found: {path}")}))
}

pub(super) fn handle_delete(req: &HttpRequest, state: &ServerState) -> HttpResponse {
    let path = req.path.as_str();
    let parts = path_segments(path);

    // DELETE /api/projects/<project_id>?hard=1
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "projects" {
        let project_id = parts[2];
        let hard = parse_bool_query(req, "hard");
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::archive_project(&conn, project_id, hard) {
                Ok(r) => r,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            if hard {
                "project_deleted"
            } else {
                "project_archived"
            },
            Some(json!({"project_id": project_id, "hard": hard})),
        );
        return HttpResponse::json(200, result);
    }

    // DELETE /api/devices/<host_id>?purge=1|true
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "devices" {
        return unregister_device_response(req, state, parts[2]);
    }

    // DELETE /api/projects/<id>/members/<peer_id> (UXI-R02)
    if parts.len() == 5
        && parts[0] == "api"
        && parts[1] == "projects"
        && parts[3] == "members"
    {
        let (project_id, peer_id) = (parts[2], parts[4]);
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::delete_project_member(&conn, project_id, peer_id) {
                Ok(r) => r,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "team_update",
            Some(json!({
                "project_id": project_id,
                "peer_id": peer_id,
                "change": "project_members",
            })),
        );
        return HttpResponse::json(200, result);
    }

    HttpResponse::json(404, json!({"error": format!("Not found: {path}")}))
}
