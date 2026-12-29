use super::*;

/// A device counts as online this long after its last sign of life. The console uses the
/// same limit (`hbClass` in `web/src/js/10-view-devices.js`).
const DEVICE_ONLINE_MS: i64 = 120_000;

/// Max characters of an idempotency key shown in waiting-evidence 409 blocker notes.
const EVIDENCE_KEY_DISPLAY_MAX_CHARS: usize = 24;

pub(super) struct WaitingEvidenceAlert {
    pub(super) task_id: String,
    pub(super) task_title: String,
    pub(super) note: String,
    pub(super) area_id: Option<String>,
}

/// Normalize line and direction separators to spaces so alert headers and single-line fields
/// stay single-line (matching `broker_client::flatten_newlines`).
fn flatten_newlines(text: &str) -> String {
    text.replace("\r\n", " ")
        .replace(
            [
                '\r', '\n', '\u{000B}', '\u{000C}', '\u{0085}', '\u{2028}', '\u{2029}', '\u{202E}',
            ],
            " ",
        )
        .trim()
        .to_string()
}

/// Truncate `value` to at most `max_chars` Unicode scalar values, appending `"..."` if cut.
fn truncate_key(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}...")
    } else {
        prefix
    }
}

/// Build a Korean informational push message without `[선택지]` quick-reply buttons.
pub(super) fn format_waiting_evidence_push_message(
    task_id: &str,
    task_title: &str,
    area_id: Option<&str>,
    note: &str,
) -> String {
    let task_id_clean = flatten_newlines(task_id);
    let title_clean = flatten_newlines(task_title);
    let header_title = if title_clean.is_empty() {
        task_id_clean.as_str()
    } else {
        title_clean.as_str()
    };
    let mut lines = vec![format!("[peers-team · 증빙 대기 안내] {header_title}")];
    let mut meta = vec![format!("태스크: {task_id_clean}")];
    if let Some(area) = area_id.map(flatten_newlines).filter(|s| !s.is_empty()) {
        meta.push(format!("영역: {area}"));
    }
    lines.push(meta.join(" · "));
    lines.push(flatten_newlines(note));
    lines.join("\n")
}

/// Resolve the target `task_id` for a waiting-evidence 409 alert.
///
/// Prefers explicit `task_id`. When omitted or blank, resolves via `tasks.fork_id`
/// (preferring `verdict.fork_id` over top-level `fork_id`) only if exactly one task matches.
fn resolve_alert_task_id(conn: &rusqlite::Connection, body: &Value) -> Option<String> {
    let explicit = body
        .get("task_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(task_id) = explicit {
        return Some(task_id.to_string());
    }
    let verdict_fork = body
        .get("verdict")
        .and_then(Value::as_object)
        .and_then(|v| v.get("fork_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let fork_id = verdict_fork.or_else(|| {
        body.get("fork_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })?;
    let mut stmt = conn
        .prepare("SELECT task_id FROM tasks WHERE fork_id = ?1 LIMIT 2")
        .ok()?;
    let matches: Vec<String> = stmt
        .query_map([fork_id], |r| r.get::<_, String>(0))
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    match matches.as_slice() {
        [task_id] => Some(task_id.clone()),
        _ => None,
    }
}

/// Return the latest `task_audit.seq` representing a task creation or status transition.
///
/// Using `seq` avoids same-millisecond collisions between a status transition and an
/// immediately following waiting-evidence 409 rejection.
fn last_status_transition_seq(conn: &rusqlite::Connection, task_id: &str) -> i64 {
    conn.query_row(
        "SELECT COALESCE(MAX(seq), 0)
           FROM task_audit
          WHERE task_id = ?1
            AND (
              event IN ('created', 'dispatched', 'merged')
              OR CASE
                   WHEN json_valid(detail) THEN
                     json_extract(detail, '$.to') IS NOT NULL
                     AND COALESCE(json_extract(detail, '$.from'), '') != json_extract(detail, '$.to')
                   ELSE 0
                 END
            )",
        [task_id],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

/// Record a deduplicated human-visible blocker note when `POST /evidence` hits a
/// 409 `"no recorded worker yet"` rejection while a task is waiting without a worker.
///
/// Deduplicates per `(task_id, status)` within the current status stay (keyed by the
/// latest status-transition `task_audit.seq`), so retries with new idempotency keys do
/// not spam alerts until the task transitions status again.
pub(super) fn record_waiting_evidence_alert(
    conn: &rusqlite::Connection,
    body: &Value,
    host_id: &str,
) -> Option<WaitingEvidenceAlert> {
    let task_id = resolve_alert_task_id(conn, body)?;
    let task = db::get_task(conn, &task_id).ok().flatten()?;
    let status = task
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let task_id_clean = flatten_newlines(&task_id);
    let status_clean = flatten_newlines(status);
    let task_title = task
        .get("title")
        .and_then(Value::as_str)
        .map(flatten_newlines)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| task_id_clean.clone());
    let area_id = task
        .get("area_id")
        .and_then(Value::as_str)
        .map(flatten_newlines)
        .filter(|s| !s.is_empty());
    let transition_seq = last_status_transition_seq(conn, &task_id);
    let dedup_ref = format!("evidence-409-status:{status}:seq:{transition_seq}");
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM task_comments
                 WHERE task_id = ?1
                   AND entry_kind = 'blocker'
                   AND evidence_ref = ?2
             )",
            rusqlite::params![&task_id, dedup_ref],
            |r| r.get(0),
        )
        .ok()?;
    if exists {
        return None;
    }
    let reporter = flatten_newlines(host_id);
    let reporter = if reporter.is_empty() {
        "unknown"
    } else {
        reporter.as_str()
    };
    let key_clause = evidence::resolve_idempotency_key(conn, &task_id, body)
        .ok()
        .map(|k| flatten_newlines(&k))
        .filter(|k| !k.is_empty())
        .map(|k| truncate_key(&k, EVIDENCE_KEY_DISPLAY_MAX_CHARS))
        .map(|k| format!(" (키: `{k}`)"))
        .unwrap_or_default();
    let note = format!(
        "`{task_title}` ({task_id_clean}) 작업이 현재 `{status_clean}` 상태로 기록된 작업자가 없어, `{reporter}`의 증빙 제출{key_clause} 요청이 409로 거절되었습니다. 작업을 클레임하거나 `verifying` 상태로 옮긴 뒤 다시 제출해 주세요."
    );
    db::add_task_comment(
        conn,
        &task_id,
        "teamd",
        &note,
        None,
        Some(&dedup_ref),
        Some("blocker"),
    )
    .ok()?;
    Some(WaitingEvidenceAlert {
        task_id,
        task_title,
        note,
        area_id,
    })
}

pub(super) fn handle_post(
    req: &HttpRequest,
    state: &ServerState,
    peer_ip: &str,
    access: &RequestAccess,
) -> HttpResponse {
    let path = req.path.as_str();
    let parts = path_segments(path);

    // POST /api/auth/logout
    if path == "/api/auth/logout" {
        if let Err(resp) = invalidate_session_on_logout(req, state) {
            return resp;
        }
        let cookie = AuthConfig::clear_session_cookie(is_https_request(req));
        return HttpResponse::json(200, json!({"ok": true, "authenticated": false}))
            .with_header("Set-Cookie", cookie);
    }

    if path == "/evidence" {
        if let Err(msg) =
            validate_byte_size("evidence payload", req.body.len(), MAX_EVIDENCE_PAYLOAD_BYTES)
        {
            return payload_too_large_response(msg);
        }
    }

    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };

    // POST /api/auth/login
    if path == "/api/auth/login" {
        if !state.auth.mode.password_enabled() {
            return HttpResponse::json(
                403,
                json!({"error": "Password login is disabled for current auth_mode."}),
            );
        }
        let rate_key = client_rate_key_with_proxies(
            req,
            peer_ip,
            state.trust_proxy_headers,
            &state.trusted_proxy_ips,
        );
        if state.rate_limiter.is_limited(&rate_key) {
            return HttpResponse::json(
                429,
                json!({"error": "Too many failed login attempts. Try again later."}),
            );
        }
        let username = body
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or("");
        let password = body
            .get("password")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !state.auth.verify_login_credentials(username, password) {
            state.rate_limiter.record_failure(&rate_key);
            return HttpResponse::json(401, json!({"error": "Invalid username or password."}));
        }
        state.rate_limiter.clear(&rate_key);
        let cookie = state
            .auth
            .issue_session_cookie(&state.auth.admin_user, is_https_request(req));
        return HttpResponse::json(
            200,
            json!({
                "ok": true,
                "authenticated": true,
                "user": state.auth.admin_user,
                "provider": "password",
            }),
        )
        .with_header("Set-Cookie", cookie);
    }

    // POST /evidence
    if path == "/evidence" {
        let token = req.bearer_token().unwrap_or("");
        {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            if let Ok(Some(dev)) = evidence::authenticate_device_token(&conn, token) {
                let person_id = dev
                    .get("person_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let is_member = person_id.is_some();
                if let Some(pid) = person_id {
                    let task_id = body
                        .get("task_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    if let Ok(Some(task)) = db::get_task(&conn, task_id) {
                        let task_pid = task.get("project_id").and_then(Value::as_str).unwrap_or("");
                        let same_proposer =
                            task.get("proposed_by_person_id").and_then(Value::as_str) == Some(pid);
                        if same_proposer
                            && db::person_can_access_project(&conn, pid, task_pid).unwrap_or(false)
                        {
                            if let Err(e) =
                                crate::mcp::claim::check_not_unapproved_proposal(&conn, task_id)
                            {
                                return db_err_response(e);
                            }
                        }
                    }
                }
                if !is_member {
                    let host_id = dev.get("host_id").and_then(Value::as_str).unwrap_or("");
                    let is_dedicated = if host_id.is_empty() {
                        false
                    } else {
                        match crate::mcp::claim::is_dedicated_reporter_device(&conn, host_id, None)
                        {
                            Ok(v) => v,
                            Err(e) => return db_err_response(e),
                        }
                    };
                    let is_zero_install = if host_id.is_empty() || is_dedicated {
                        false
                    } else {
                        match crate::mcp::claim::zero_install_device(&conn, host_id) {
                            Ok(v) => v.is_some(),
                            Err(e) => return db_err_response(e),
                        }
                    };
                    if let Err(e) = crate::mcp::claim::check_independent(
                        &conn,
                        &body,
                        (!host_id.is_empty()).then_some(host_id),
                        !is_zero_install,
                    ) {
                        let msg = e.to_string();
                        if matches!(e, DbError::Validation(_)) && msg.contains("coder_model") {
                            return HttpResponse::json(
                                400,
                                json!({
                                    "code": "missing_coder_model",
                                    "error": msg,
                                }),
                            );
                        }
                        if matches!(e, DbError::Conflict(_))
                            && msg.contains("no recorded worker yet")
                        {
                            let alert = record_waiting_evidence_alert(&conn, &body, host_id);
                            drop(conn);
                            if let Some(alert) = alert {
                                state.publish(
                                    "task_comment",
                                    Some(json!({"task_id": alert.task_id})),
                                );
                                if let Some(client) = state.broker_client.clone() {
                                    let push_text = format_waiting_evidence_push_message(
                                        &alert.task_id,
                                        &alert.task_title,
                                        alert.area_id.as_deref(),
                                        &alert.note,
                                    );
                                    thread::spawn(move || {
                                        let _ = client.notify_human(&push_text, &[]);
                                    });
                                }
                            }
                            return db_err_response(e);
                        }
                        return db_err_response(e);
                    }
                }
            }
        }
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            evidence::ingest_evidence(
                &conn,
                &body,
                token,
                &state.evidence_dir,
                state.require_cross_device,
                None,
            )
        };
        return match result {
            Ok(res) => {
                let status = evidence::evidence_result_status_code(&res);
                if status == 200 {
                    state.publish(
                        "evidence_ingested",
                        Some(json!({
                            "task_id": res.get("task_id").cloned().unwrap_or(Value::Null),
                            "evidence_id": res.get("evidence_id").cloned().unwrap_or(Value::Null),
                            "task_status": res.get("task_status").cloned().unwrap_or(Value::Null),
                        })),
                    );
                } else {
                    state.publish(
                        "evidence_rejected",
                        Some(json!({
                            "task_id": res.get("task_id").cloned().unwrap_or(Value::Null),
                            "evidence_id": res.get("evidence_id").cloned().unwrap_or(Value::Null),
                            "task_status": res.get("task_status").cloned().unwrap_or(Value::Null),
                            "reject_reason": res.get("reject_reason").cloned().unwrap_or(Value::Null),
                        })),
                    );
                }
                if let (Some(client), Some(auto_tid)) = (
                    state.broker_client.as_ref(),
                    res.get("auto_thread_id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty()),
                ) {
                    let thread_opt = {
                        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                        db::get_thread_detail(&conn, auto_tid)
                            .ok()
                            .map(|v| v.get("thread").cloned().unwrap_or(v))
                    };
                    if let Some(th) = thread_opt {
                        let title = th.get("title").and_then(Value::as_str).unwrap_or(auto_tid).to_string();
                        let kind = th.get("kind").and_then(Value::as_str).unwrap_or("risk").to_string();
                        let sev = th.get("severity").and_then(Value::as_str).unwrap_or("warn").to_string();
                        let area = th.get("area_id").and_then(Value::as_str).map(String::from);
                        let summary_body = res
                            .get("reject_reason")
                            .and_then(Value::as_str)
                            .unwrap_or("자동 위험/차단 스레드가 열렸습니다.")
                            .to_string();
                        let (push_text, choices) = broker_client::format_need_you_push_message(
                            &title,
                            &kind,
                            &sev,
                            area.as_deref(),
                            &summary_body,
                            auto_tid,
                            None,
                        );
                        let client_clone = client.clone();
                        thread::spawn(move || {
                            let _ = client_clone.notify_human(&push_text, &choices);
                        });
                    }
                }
                HttpResponse::json(status, res)
            }
            Err(e) => evidence_err_response(e),
        };
    }

    // POST /heartbeat
    if path == "/heartbeat" {
        let token = req.bearer_token().unwrap_or("");
        let (device_host_id, updated) = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let device = match evidence::authenticate_device_token(&conn, token) {
                Ok(Some(d)) => d,
                Ok(None) => {
                    return HttpResponse::json(
                        401,
                        json!({"error": "Invalid or revoked device token."}),
                    );
                }
                Err(e) => return evidence_err_response(e),
            };
            let task_id = body
                .get("task_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let host_id = device
                .get("host_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let member_person_id = device
                .get("person_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            if let Some(person_id) = member_person_id {
                if !task_id.is_empty() {
                    let task = db::get_task(&conn, task_id).ok().flatten();
                    let allowed = task
                        .as_ref()
                        .and_then(|t| t.get("project_id").and_then(Value::as_str))
                        .and_then(|pid| db::person_can_access_project(&conn, person_id, pid).ok())
                        .unwrap_or(false);
                    if !allowed {
                        return HttpResponse::json(
                            404,
                            json!({"error": format!("Task not found: {task_id}")}),
                        );
                    }
                    let assigned_host = task
                        .as_ref()
                        .and_then(|t| t.get("assignee_host").and_then(Value::as_str))
                        .unwrap_or("");
                    let assigned_id = task
                        .as_ref()
                        .and_then(|t| t.get("assignee_id").and_then(Value::as_str))
                        .unwrap_or("");
                    if assigned_host != host_id && assigned_id != host_id {
                        return HttpResponse::json(
                            403,
                            json!({"error": format!("Task {task_id} belongs to another member.")}),
                        );
                    }
                }
            }
            // Whatever the report is about, it shows that the device is alive.
            let now = db::now_ms();
            if let Err(e) = conn.execute(
                "UPDATE devices SET last_seen_at = ?1 WHERE host_id = ?2",
                rusqlite::params![now, host_id],
            ) {
                return db_err_response(e.into());
            }
            if task_id.is_empty() {
                let last_seen = device.get("last_seen_at").and_then(Value::as_i64);
                if last_seen.is_none_or(|seen| now - seen > DEVICE_ONLINE_MS) {
                    // Consoles reload on every event, so only announce a change.
                    state.publish("device_online", Some(json!({"host_id": host_id})));
                }
                return HttpResponse::json(
                    200,
                    json!({"ok": true, "host_id": host_id, "last_seen_at": now}),
                );
            }
            let peer_id = if member_person_id.is_some() {
                host_id.as_str()
            } else {
                body.get("peer_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&host_id)
            };
            let fork_id = body.get("fork_id").and_then(Value::as_str);
            let phase = body.get("phase").and_then(Value::as_str);
            let task_kind = body
                .get("task_kind")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("coding");

            if let Ok(Some(task)) = db::get_task(&conn, task_id) {
                let status = task.get("status").and_then(Value::as_str).unwrap_or("");
                let assignee_id = task
                    .get("assignee_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let assignee_host = task
                    .get("assignee_host")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let matches_assignee = assignee_id.is_some()
                    && match assignee_host {
                        Some(ah) => ah == host_id,
                        None => assignee_id == Some(host_id.as_str()),
                    };
                if status == "queued" && matches_assignee && !db::is_unapproved_proposal(&task) {
                    if let Err(e) = state_machine::assert_transition("queued", "dispatched")
                        .and_then(|()| {
                            db::transition_task(
                                &conn,
                                task_id,
                                "dispatched",
                                peer_id,
                                None,
                                None,
                                None,
                            )
                        })
                        .and_then(|_| state_machine::assert_transition("dispatched", "running"))
                        .and_then(|()| {
                            db::transition_task(
                                &conn,
                                task_id,
                                "running",
                                peer_id,
                                None,
                                None,
                                None,
                            )
                        })
                    {
                        return db_err_response(e);
                    }
                }
            }

            match state_machine::record_heartbeat(
                &conn, task_id, &host_id, peer_id, fork_id, phase, task_kind, None,
            ) {
                Ok(u) => {
                    match crate::mcp::claim::is_dedicated_reporter_device(
                        &conn,
                        &host_id,
                        member_person_id,
                    ) {
                        Ok(false) => {
                            if let Err(e) = crate::mcp::claim::stamp_heartbeat_via(
                                &conn,
                                task_id,
                                &host_id,
                                "rest_device",
                            ) {
                                return db_err_response(e);
                            }
                        }
                        Ok(true) => {}
                        Err(e) => return db_err_response(e),
                    }
                    (host_id, u)
                }
                Err(e) => return db_err_response(e),
            }
        };

        state.publish(
            "heartbeat",
            Some(json!({
                "task_id": body.get("task_id").and_then(Value::as_str).unwrap_or(""),
                "host_id": device_host_id,
                "status": updated.get("status").cloned().unwrap_or(Value::Null),
            })),
        );
        return HttpResponse::json(200, updated);
    }

    // POST /api/projects
    if path == "/api/projects" {
        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::create_project(&conn, &body) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "project_created",
            Some(json!({"project_id": created.get("project_id").cloned().unwrap_or(Value::Null)})),
        );
        return HttpResponse::json(201, json!({"project": created}));
    }

    // POST /api/milestones
    if path == "/api/milestones" {
        let notify_agents = body
            .get("notify_agents")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let mut ms = match db::create_milestone(&conn, &body) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            };
            if notify_agents {
                let ms_id = ms
                    .get("milestone_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let broadcast_info = match broker_client::broadcast_milestone_to_broker(
                    &conn,
                    &ms_id,
                    state.broker_client.as_ref(),
                    db::now_ms(),
                ) {
                    Ok(info) => info,
                    Err(e) => return broker_err_response(e),
                };
                if let Some(obj) = ms.as_object_mut() {
                    obj.insert(
                        "last_broadcast_at".to_string(),
                        broadcast_info
                            .get("last_broadcast_at")
                            .cloned()
                            .unwrap_or(Value::Null),
                    );
                    obj.insert(
                        "notified_count".to_string(),
                        broadcast_info
                            .get("notified_count")
                            .cloned()
                            .unwrap_or(json!(0)),
                    );
                    obj.insert("broadcast".to_string(), broadcast_info);
                }
            }
            ms
        };
        state.publish(
            "milestone_created",
            Some(json!({
                "milestone_id": created.get("milestone_id").cloned().unwrap_or(Value::Null),
                "notified_count": created.get("notified_count").cloned().unwrap_or(json!(0)),
            })),
        );
        return HttpResponse::json(201, created);
    }

    // POST /api/milestones/<id>/broadcast
    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "milestones"
        && parts[3] == "broadcast"
    {
        let milestone_id = parts[2];
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match broker_client::broadcast_milestone_to_broker(
                &conn,
                milestone_id,
                state.broker_client.as_ref(),
                db::now_ms(),
            ) {
                Ok(r) => r,
                Err(e) => return broker_err_response(e),
            }
        };
        state.publish(
            "milestone_broadcast",
            Some(json!({
                "milestone_id": milestone_id,
                "notified_count": result.get("notified_count").cloned().unwrap_or(json!(0)),
                "mode": result.get("mode").cloned().unwrap_or(Value::Null),
            })),
        );
        return HttpResponse::json(200, result);
    }

    // POST /api/tasks
    if path == "/api/tasks" {
        if let Err(msg) = validate_json_str_size(
            &body,
            "description",
            "task description",
            MAX_TASK_DESCRIPTION_BYTES,
        ) {
            return payload_too_large_response(msg);
        }
        let status = body.get("status").and_then(Value::as_str).unwrap_or("");
        if !is_person_at_console(req, access) {
            if let Some(refusal) = completion::agent_new_task_refusal(status) {
                return agent_cannot_finish_response(refusal);
            }
        }
        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::create_task(&conn, &body) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "task_created",
            Some(json!({"task_id": created.get("task_id").cloned().unwrap_or(Value::Null)})),
        );
        return HttpResponse::json(201, created);
    }

    // POST /api/tasks/<id>/comments
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "comments" {
        let task_id = parts[2];
        let author = body
            .get("author")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let comment_body = body.get("body").and_then(Value::as_str).unwrap_or("");
        if let Err(msg) =
            validate_byte_size("comment body", comment_body.len(), MAX_COMMENT_BODY_BYTES)
        {
            return payload_too_large_response(msg);
        }
        let mentions: Option<Vec<String>> = body
            .get("mentions")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            });
        let evidence_ref = body.get("evidence_ref").and_then(Value::as_str);
        let entry_kind = body.get("entry_kind").and_then(Value::as_str);
        let notify_last_agent_flag = match body_bool_field(&body, "notify_last_agent") {
            Ok(opt) => opt.unwrap_or(false),
            Err(resp) => return resp,
        };
        let notify_wake_flag = match body_bool_field(&body, "notify_wake") {
            Ok(opt) => opt.unwrap_or(false),
            Err(resp) => return resp,
        };
        let notify_last_agent = notify_last_agent_flag || notify_wake_flag;
        let mode = match body_mode_field(&body) {
            Ok(m) => m,
            Err(resp) => return resp,
        };

        let (comment, wake_peer) = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let c = match db::add_task_comment(
                &conn,
                task_id,
                author,
                comment_body,
                mentions.as_deref(),
                evidence_ref,
                entry_kind,
            ) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            };
            let peer = if notify_last_agent {
                db::find_last_agent_peer_for_task(&conn, task_id).ok().flatten()
            } else {
                None
            };
            (c, peer)
        };
        state.publish("task_comment", Some(json!({"task_id": task_id})));
        let mut payload = comment;
        // UXI-R01: `ok` marker for API contract smoke checks (additive).
        payload["ok"] = Value::from(true);
        if notify_last_agent {
            // Best-effort idle-agent wake; the comment write already succeeded.
            let wake_attempted_peer = wake_peer.clone();
            let woken_peer = attempt_agent_wake(
                state,
                "task",
                task_id,
                wake_peer,
                &mode,
                comment_body,
                author,
            );
            payload["wake_attempted_peer"] = wake_attempted_peer.into();
            payload["woken_peer"] = woken_peer.into();
        }
        return HttpResponse::json(201, payload);
    }

    // POST /api/tasks/<id>/assign
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "assign" {
        let task_id = parts[2];
        let assignee_kind = body
            .get("assignee_kind")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let assignee_person_id = body
            .get("assignee_person_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let assignee_id = body
            .get("assignee_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let actor = body
            .get("actor")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");

        if let Some(ref kind) = assignee_kind {
            if !db::VALID_ASSIGNEE_KINDS.contains(&kind.as_str()) {
                return HttpResponse::json(
                    400,
                    json!({"error": format!("Invalid assignee_kind: {kind} (expected 'agent' or 'human').")}),
                );
            }
        }
        if assignee_kind.as_deref() == Some("human") || assignee_person_id.is_some() {
            if assignee_kind.as_deref() == Some("agent") {
                return HttpResponse::json(
                    400,
                    json!({"error": "assignee_kind='agent'일 때 assignee_person_id를 함께 지정할 수 없습니다."}),
                );
            }
            if !assignee_id.is_empty() {
                return HttpResponse::json(
                    400,
                    json!({"error": "에이전트 담당자(assignee_id)와 사람 담당자(assignee_person_id)를 동시에 지정할 수 없습니다."}),
                );
            }
            let Some(person_id) = assignee_person_id else {
                return HttpResponse::json(
                    400,
                    json!({"error": "assignee_person_id is required."}),
                );
            };
            let expected_version = match body.get("expected_version") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_i64() {
                    Some(n) => Some(n),
                    None => {
                        return HttpResponse::json(
                            400,
                            json!({"error": "expected_version must be an integer >= 1."}),
                        );
                    }
                },
            };
            let updated = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                match db::assign_task_to_human(&conn, task_id, person_id, actor, expected_version)
                {
                    Ok(u) => u,
                    Err(e) => return db_err_response(e),
                }
            };
            state.publish(
                "task_assigned",
                Some(json!({
                    "task_id": task_id,
                    "assignee_kind": updated.get("assignee_kind").cloned().unwrap_or(Value::Null),
                    "assignee_id": updated.get("assignee_id").cloned().unwrap_or(Value::Null),
                    "assignee_person_id": updated.get("assignee_person_id").cloned().unwrap_or(Value::Null),
                    "status": updated.get("status").cloned().unwrap_or(Value::Null),
                })),
            );
            return HttpResponse::json(200, updated);
        }

        if assignee_id.is_empty() {
            return HttpResponse::json(400, json!({"error": "assignee_id is required."}));
        }
        let dispatch_broker = body
            .get("dispatch_broker")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let verifier_id = body.get("verifier_id").and_then(Value::as_str);
        let broker_msg_id = body.get("broker_msg_id").and_then(Value::as_i64);

        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let mut task = match state_machine::assign_task(
                &conn,
                task_id,
                assignee_id,
                verifier_id,
                actor,
                broker_msg_id,
                None,
            ) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            };
            if dispatch_broker {
                if let Some(client) = &state.broker_client {
                    let dispatch_info = match client.dispatch_task_to_broker(&conn, task_id, db::now_ms()) {
                        Ok(info) => info,
                        Err(e) => return broker_err_response(e),
                    };
                    if let Ok(Some(refreshed)) = db::get_task(&conn, task_id) {
                        task = refreshed;
                    }
                    if let Some(obj) = task.as_object_mut() {
                        obj.insert("dispatch".to_string(), dispatch_info);
                    }
                }
            }
            task
        };

        state.publish(
            "task_assigned",
            Some(json!({
                "task_id": task_id,
                "assignee_kind": updated.get("assignee_kind").cloned().unwrap_or(Value::Null),
                "assignee_id": updated.get("assignee_id").cloned().unwrap_or(Value::Null),
                "assignee_person_id": updated.get("assignee_person_id").cloned().unwrap_or(Value::Null),
                "status": updated.get("status").cloned().unwrap_or(Value::Null),
            })),
        );
        return HttpResponse::json(200, updated);
    }

    // POST /api/tasks/<id>/dispatch
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "dispatch" {
        let task_id = parts[2];
        let Some(client) = &state.broker_client else {
            return HttpResponse::json(
                400,
                json!({"error": "Broker client is not configured (--broker-url required)."}),
            );
        };
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match client.dispatch_task_to_broker(&conn, task_id, db::now_ms()) {
                Ok(r) => r,
                Err(e) => return broker_err_response(e),
            }
        };
        state.publish("task_dispatched", Some(json!({"task_id": task_id})));
        return HttpResponse::json(200, result);
    }

    // POST /api/tasks/<id>/transition
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "transition" {
        let task_id = parts[2];
        let new_status = body
            .get("status")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if new_status.is_empty() {
            return HttpResponse::json(400, json!({"error": "status is required."}));
        }
        let actor = body
            .get("actor")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let close_reason = body.get("close_reason").and_then(Value::as_str);
        let assignee_id = body
            .get("assignee_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let assignee_kind = body
            .get("assignee_kind")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let assignee_person_id = body
            .get("assignee_person_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let priority = body.get("priority").and_then(Value::as_str);

        if let Some(ref kind) = assignee_kind {
            if !db::VALID_ASSIGNEE_KINDS.contains(&kind.as_str()) {
                return HttpResponse::json(
                    400,
                    json!({"error": format!("Invalid assignee_kind: {kind} (expected 'agent' or 'human').")}),
                );
            }
        }
        if assignee_id.is_some() && assignee_person_id.is_some() {
            return HttpResponse::json(
                400,
                json!({"error": "에이전트 담당자(assignee_id)와 사람 담당자(assignee_person_id)를 동시에 지정할 수 없습니다."}),
            );
        }
        if assignee_kind.as_deref() == Some("human") && assignee_person_id.is_none() {
            return HttpResponse::json(
                400,
                json!({"error": "사람 담당자(assignee_person_id)를 선택해 주세요."}),
            );
        }
        if assignee_kind.as_deref() == Some("agent") && assignee_person_id.is_some() {
            return HttpResponse::json(
                400,
                json!({"error": "assignee_kind='agent'일 때 assignee_person_id를 함께 지정할 수 없습니다."}),
            );
        }

        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let task = match db::get_task(&conn, task_id) {
                Ok(Some(task)) => task,
                Ok(None) => {
                    let msg = format!("Task not found: {task_id}");
                    return HttpResponse::json(404, json!({"error": msg}));
                }
                Err(e) => return db_err_response(e),
            };
            // Reject direct status transitions on unapproved member proposals until approved;
            // cancelling remains allowed so owners can dismiss a proposal without approving it.
            if db::is_unapproved_proposal(&task) && new_status != "cancelled" {
                return HttpResponse::json(
                    409,
                    json!({
                        "error": format!(
                            "Task {task_id} is an unapproved proposal. Approve it via /api/tasks/{task_id}/approve-proposal before transitioning."
                        )
                    }),
                );
            }
            let prev_status = task
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if !is_person_at_console(req, access) {
                let github = state.github_client.is_some();
                if let Some(refusal) = completion::agent_refusal(&task, new_status, github) {
                    return agent_cannot_finish_response(refusal);
                }
                if new_status == "verifying" && prev_status == "verifying" {
                    return HttpResponse::json(200, task);
                }
            } else if new_status == "verifying" && prev_status == "verifying" {
                return HttpResponse::json(200, task);
            }
            if new_status == "running" && is_person_at_console(req, access) {
                if let Err(e) = db::require_assignee_for_running(
                    &conn,
                    task_id,
                    assignee_id,
                    assignee_person_id,
                ) {
                    return db_err_response(e);
                }
            }
            let transitioned = match db::with_transaction(&conn, |c| {
                if let Some(pid) = assignee_person_id {
                    db::assign_task_to_human(c, task_id, pid, actor, None)?;
                }
                db::transition_task(
                    c,
                    task_id,
                    new_status,
                    actor,
                    close_reason,
                    assignee_id,
                    priority,
                )
            }) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            };
            if new_status == "verifying" && prev_status != "verifying" {
                if let RequestAccess::Machine { host_id, person_id } = access {
                    match crate::mcp::claim::is_dedicated_reporter_device(
                        &conn,
                        host_id,
                        person_id.as_deref(),
                    ) {
                        Ok(false) => {
                            if let Err(e) = crate::mcp::claim::stamp_verifying_handover_host(
                                &conn,
                                task_id,
                                host_id,
                                "rest_device",
                            ) {
                                return db_err_response(e);
                            }
                        }
                        Ok(true) => {
                            if let Err(e) = crate::mcp::claim::stamp_verifying_handover_via(
                                &conn,
                                task_id,
                                "rest_reporter",
                            ) {
                                return db_err_response(e);
                            }
                        }
                        Err(e) => return db_err_response(e),
                    }
                } else if is_person_at_console(req, access) {
                    if let Err(e) = crate::mcp::claim::stamp_verifying_handover_via(
                        &conn,
                        task_id,
                        "console",
                    ) {
                        return db_err_response(e);
                    }
                } else if access.is_owner() {
                    if let Err(e) = crate::mcp::claim::stamp_verifying_handover_via(
                        &conn,
                        task_id,
                        "owner",
                    ) {
                        return db_err_response(e);
                    }
                }
            }
            transitioned
        };
        state.publish(
            "task_transition",
            Some(json!({
                "task_id": task_id,
                "status": updated.get("status").cloned().unwrap_or(Value::Null),
            })),
        );
        return HttpResponse::json(200, updated);
    }

    // POST /api/areas
    if path == "/api/areas" {
        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::create_area(&conn, &body) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "area_created",
            Some(json!({"area_id": created.get("area_id").cloned().unwrap_or(Value::Null)})),
        );
        return HttpResponse::json(201, created);
    }

    // POST /api/areas/<id>/approve
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "areas" && parts[3] == "approve" {
        let area_id = parts[2];
        let approved_by = body
            .get("approved_by")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::approve_area(&conn, area_id, approved_by) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "area_approved",
            Some(json!({"area_id": updated.get("area_id").cloned().unwrap_or(Value::Null)})),
        );
        return HttpResponse::json(200, updated);
    }

    // POST /api/threads/bulk-reply
    if path == "/api/threads/bulk-reply" {
        return handle_threads_bulk_reply(req, state, access, &body);
    }

    // POST /api/threads
    if path == "/api/threads" {
        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::create_thread(&conn, &body) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            }
        };
        if let Some(client) = state.broker_client.as_ref() {
            let status_str = created.get("status").and_then(Value::as_str).unwrap_or("");
            let kind_str = created.get("kind").and_then(Value::as_str).unwrap_or("");
            if status_str == "needs_human"
                || matches!(kind_str, "decision" | "risk" | "blocker")
            {
                let tid = created.get("thread_id").and_then(Value::as_str).unwrap_or("");
                let title = created.get("title").and_then(Value::as_str).unwrap_or(tid);
                let sev = created.get("severity").and_then(Value::as_str).unwrap_or("warn");
                let area = created.get("area_id").and_then(Value::as_str);
                let initial_body = body.get("body").and_then(Value::as_str).unwrap_or("");
                let (push_text, choices) = broker_client::format_need_you_push_message(
                    title,
                    kind_str,
                    sev,
                    area,
                    initial_body,
                    tid,
                    None,
                );
                let client_clone = client.clone();
                thread::spawn(move || {
                    let _ = client_clone.notify_human(&push_text, &choices);
                });
            }
        }
        state.publish(
            "thread_created",
            Some(json!({"thread_id": created.get("thread_id").cloned().unwrap_or(Value::Null)})),
        );
        return HttpResponse::json(201, created);
    }

    // POST /api/threads/<id>/interactions
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "threads" && parts[3] == "interactions" {
        return handle_interaction_create(state, parts[2], &body);
    }

    // POST /api/interactions/<id>/answer
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "interactions" && parts[3] == "answer" {
        return handle_interaction_answer(state, parts[2], &body);
    }

    // POST /api/interactions/<id>/dismiss
    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "interactions"
        && parts[3] == "dismiss"
    {
        return handle_interaction_dismiss(state, parts[2], &body);
    }

    // POST /api/threads/<id>/comments
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "threads" && parts[3] == "comments" {
        let thread_id = parts[2];
        let author = body
            .get("author")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let comment_body = body.get("body").and_then(Value::as_str).unwrap_or("");
        if let Err(msg) =
            validate_byte_size("comment body", comment_body.len(), MAX_COMMENT_BODY_BYTES)
        {
            return payload_too_large_response(msg);
        }
        let mentions: Option<Vec<String>> = body
            .get("mentions")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            });
        let evidence_ref = body.get("evidence_ref").and_then(Value::as_str);
        let notify_last_agent_flag = match body_bool_field(&body, "notify_last_agent") {
            Ok(opt) => opt.unwrap_or(false),
            Err(resp) => return resp,
        };
        let notify_wake_flag = match body_bool_field(&body, "notify_wake") {
            Ok(opt) => opt.unwrap_or(false),
            Err(resp) => return resp,
        };
        let notify_last_agent = notify_last_agent_flag || notify_wake_flag;
        let mode = match body_mode_field(&body) {
            Ok(m) => m,
            Err(resp) => return resp,
        };

        let owner_reply_authorized = is_authorized_owner_thread_reply(req, state, access, author);
        let (comment, wake_peer, unblocked_task) = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let c = match db::add_thread_comment(
                &conn,
                thread_id,
                author,
                comment_body,
                mentions.as_deref(),
                evidence_ref,
            ) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            };
            let unblocked = if owner_reply_authorized {
                crate::mcp::rework::maybe_unblock_task_from_owner_reply(
                    &conn,
                    &state.evidence_dir,
                    thread_id,
                    c.get("comment_id").and_then(Value::as_str),
                    author,
                    comment_body,
                )
            } else {
                None
            };
            if let Some(client) = &state.broker_client {
                let _ = client.notify_thread_mentions(&conn, thread_id, &c);
            }
            let peer = if notify_last_agent {
                db::find_last_agent_peer_for_thread(&conn, thread_id).ok().flatten()
            } else {
                None
            };
            (c, peer, unblocked)
        };
        state.publish("thread_comment", Some(json!({"thread_id": thread_id})));
        let mut payload = comment;
        if let Some((unblocked_task_id, unblocked_status)) = unblocked_task {
            state.publish(
                "task_updated",
                Some(json!({
                    "task_id": unblocked_task_id,
                    "status": unblocked_status,
                    "reason": "owner_thread_unblocked",
                    "thread_id": thread_id,
                })),
            );
            payload["unblocked_task_id"] = json!(unblocked_task_id);
            payload["unblocked_task_status"] = json!(unblocked_status);
        }
        if notify_last_agent {
            // Best-effort idle-agent wake; the comment write above already
            // succeeded and must never fail because the broker is offline.
            let wake_attempted_peer = wake_peer.clone();
            let woken_peer = attempt_agent_wake(
                state,
                "thread",
                thread_id,
                wake_peer,
                &mode,
                comment_body,
                author,
            );
            payload["wake_attempted_peer"] = wake_attempted_peer.into();
            payload["woken_peer"] = woken_peer.into();
        }
        return HttpResponse::json(201, payload);
    }

    // POST /api/threads/<id>/resolve
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "threads" && parts[3] == "resolve" {
        let thread_id = parts[2];
        let resolution = body.get("resolution").and_then(Value::as_str).unwrap_or("");
        let decided_by = body
            .get("decided_by")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let create_followup_task = body
            .get("create_followup_task")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let followup_title = body.get("followup_title").and_then(Value::as_str);
        let followup_area_id = body.get("followup_area_id").and_then(Value::as_str);
        let selected_option_id = body.get("selected_option_id").and_then(Value::as_str);
        let selected_option_label = body.get("selected_option_label").and_then(Value::as_str);

        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::resolve_thread_with_options(
                &conn,
                thread_id,
                resolution,
                decided_by,
                create_followup_task,
                followup_title,
                followup_area_id,
                selected_option_id,
                selected_option_label,
            ) {
                Ok(r) => r,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("thread_resolved", Some(json!({"thread_id": thread_id})));
        return HttpResponse::json(200, result);
    }

    // POST /api/projects/<id>/sync-github
    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "projects"
        && parts[3] == "sync-github"
    {
        let project_id = parts[2];
        let Some(client) = &state.github_client else {
            return HttpResponse::json(
                400,
                json!({"error": "GitHub 토큰이 설정되지 않았습니다 (GITHUB_TOKEN 환경변수 필요)"}),
            );
        };
        let synced = state.with_github_db(|conn| {
            github_sync::sync_project_branches(conn, project_id, client, db::now_ms())
        });
        let result = match synced {
            Ok(Ok(r)) => r,
            Ok(Err(msg)) => {
                let status = if msg.starts_with("Project not found:") {
                    404
                } else {
                    400
                };
                return HttpResponse::json(status, json!({"error": msg}));
            }
            Err(e) => return db_err_response(e),
        };
        state.publish(
            "github_synced",
            Some(json!({
                "project_id": project_id,
                "synced_areas": result.get("synced_areas").cloned().unwrap_or(json!(0)),
            })),
        );
        return HttpResponse::json(200, result);
    }

    // POST /api/projects/<id>/members — upsert explicit roster assignment (UXI-R02)
    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "projects"
        && parts[3] == "members"
    {
        let project_id = parts[2];
        let peer_id = body
            .get("peer_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if peer_id.is_empty() {
            return HttpResponse::json(400, json!({"error": "peer_id is required."}));
        }
        let project_role = body
            .get("project_role")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let notes = body
            .get("notes")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let owned_area_ids: Vec<String> = match body.get("owned_area_ids") {
            None | Some(Value::Null) => Vec::new(),
            Some(v @ Value::Array(_)) => v
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
                .collect(),
            Some(Value::String(s)) => serde_json::from_str::<Vec<String>>(s)
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            _ => {
                return HttpResponse::json(
                    400,
                    json!({"error": "owned_area_ids must be a list of area IDs."}),
                )
            }
        };
        let existed = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            db::list_project_members(&conn, project_id)
                .ok()
                .map(|members| {
                    members
                        .iter()
                        .any(|m| m.get("peer_id").and_then(Value::as_str) == Some(peer_id))
                })
                .unwrap_or(false)
        };
        let member = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::upsert_project_member(
                &conn,
                project_id,
                peer_id,
                project_role,
                &owned_area_ids,
                notes,
            ) {
                Ok(m) => m,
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
        return HttpResponse::json(if existed { 200 } else { 201 }, member);
    }

    // POST /api/devices/mcp-token
    if path == "/api/devices/mcp-token" {
        let default_origin = derive_teamd_url(req, None);
        return mcp::handle_issue_mcp_token(req, &body, &default_origin, state);
    }

    // POST /api/devices/enroll-token
    if path == "/api/devices/enroll-token" {
        let os_raw = body.get("os").and_then(Value::as_str).unwrap_or("macos");
        let target_os = match TargetOs::parse(os_raw) {
            Ok(os) => os,
            Err(msg) => return HttpResponse::json(400, json!({"error": msg})),
        };
        let display_name = body
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        let teamd_url = derive_teamd_url(req, body.get("teamd_url").and_then(Value::as_str));
        let ttl_sec = body.get("ttl_sec").and_then(Value::as_i64).unwrap_or(1800);
        let ttl_ms = ttl_sec.saturating_mul(1000);

        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::create_enrollment_code(
                &conn,
                target_os.as_str(),
                display_name,
                &teamd_url,
                ttl_ms,
            ) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            }
        };

        let code = created.get("code").and_then(Value::as_str).unwrap_or("");
        let installer_url = format!(
            "/api/devices/installer?os={}&code={}&teamd_url={}",
            target_os.as_str(),
            installer::percent_encode(code),
            installer::percent_encode(&teamd_url)
        );
        let one_liner = match target_os {
            TargetOs::Macos | TargetOs::Linux => {
                format!("curl -fsSL \"{teamd_url}{installer_url}\" | bash")
            }
            TargetOs::Windows => format!("irm \"{teamd_url}{installer_url}\" | iex"),
        };

        return HttpResponse::json(
            201,
            json!({
                "code": code,
                "os": target_os.as_str(),
                "display_name": created.get("display_name").cloned().unwrap_or_else(|| json!("")),
                "teamd_url": teamd_url,
                "expires_at": created.get("expires_at").cloned().unwrap_or(Value::Null),
                "installer_url": installer_url,
                "one_liner": one_liner,
            }),
        );
    }

    // POST /api/devices/enroll
    if path == "/api/devices/enroll" {
        let code = body.get("code").and_then(Value::as_str).unwrap_or("");
        let host_id = body.get("host_id").and_then(Value::as_str).unwrap_or("");
        let display_name = body.get("display_name").and_then(Value::as_str);
        let tailscale_ip = body.get("tailscale_ip").and_then(Value::as_str);
        let peer_id = body.get("peer_id").and_then(Value::as_str);
        let role = body.get("role").and_then(Value::as_str);
        let allow_suffix = match mcp::parse_optional_bool_field(&body, "allow_suffix") {
            Ok(b) => b,
            Err(resp) => return resp,
        };
        let fingerprint_hash = match mcp::normalize_and_hash_machine_id(
            body.get("machine_id").and_then(Value::as_str),
        ) {
            Ok(fp) => fp,
            Err(e) => return HttpResponse::json(400, json!({"error": e})),
        };

        let enrolled = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(e) = db::validate_enrollment_code(&conn, code) {
                return db_err_response(e);
            }
            let host_id_trimmed = host_id.trim();
            let mut effective_host_id = host_id_trimmed.to_string();
            let mut effective_display_name = display_name.map(String::from);
            let mut effective_peer_id = peer_id.map(String::from);
            let mut suffixed_meta: Option<(String, &'static str)> = None;

            if !host_id_trimmed.is_empty() {
                match mcp::resolve_device_registration_host_id(
                    &conn,
                    host_id_trimmed,
                    fingerprint_hash.as_deref(),
                    allow_suffix,
                ) {
                    Ok(Ok(mcp::HostIdResolution::UseOriginal)) => {}
                    Ok(Ok(mcp::HostIdResolution::Suffixed {
                        host_id: suffixed_host,
                        requested_host_id,
                        reason,
                    })) => {
                        let req_dn = display_name.map(str::trim).unwrap_or("");
                        if req_dn.is_empty() || req_dn == requested_host_id {
                            effective_display_name = Some(suffixed_host.clone());
                        }
                        effective_peer_id = match mcp::resolve_suffixed_peer_id(
                            &conn,
                            peer_id,
                            &requested_host_id,
                            &suffixed_host,
                        ) {
                            Ok(pid) => pid,
                            Err(e) => return db_err_response(e.into()),
                        };
                        effective_host_id = suffixed_host;
                        suffixed_meta = Some((requested_host_id, reason));
                    }
                    Ok(Err(conflict)) => return mcp::conflict_response(conflict),
                    Err(e) => return db_err_response(e.into()),
                }
            }
            let mut enrolled = match db::consume_enrollment_code_and_register(
                &conn,
                code,
                &effective_host_id,
                effective_display_name.as_deref(),
                tailscale_ip,
                effective_peer_id.as_deref(),
                role,
            ) {
                Ok(e) => e,
                Err(e) => return db_err_response(e),
            };
            if let Some(fp) = fingerprint_hash.as_deref() {
                if let Err(e) = mcp::store_device_fingerprint(&conn, &effective_host_id, fp) {
                    eprintln!(
                        "[teamd] could not store fingerprint for {effective_host_id}: {e}"
                    );
                }
            }
            if let Some(pid) = effective_peer_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                enrolled["peer_id"] = json!(pid);
            }
            if let Some((requested_host_id, reason)) = suffixed_meta {
                enrolled["requested_host_id"] = json!(requested_host_id);
                enrolled["suffixed"] = json!(true);
                enrolled["suffix_reason"] = json!(reason);
            }
            enrolled
        };
        state.publish(
            "device_enrolled",
            Some(json!({
                "host_id": enrolled.get("host_id").cloned().unwrap_or(Value::Null),
                "display_name": enrolled.get("display_name").cloned().unwrap_or(Value::Null),
            })),
        );
        return HttpResponse::json(201, enrolled);
    }

    // POST /api/devices
    if path == "/api/devices" {
        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::create_device(&conn, &body) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "device_created",
            Some(json!({"host_id": created.get("host_id").cloned().unwrap_or(Value::Null)})),
        );
        return HttpResponse::json(201, created);
    }

    // POST /api/devices/<host_id>/rotate-token
    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "devices"
        && parts[3] == "rotate-token"
    {
        let host_id = parts[2];
        let rotated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::rotate_device_token(&conn, host_id) {
                Ok(r) => r,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("device_token_rotated", Some(json!({"host_id": host_id})));
        return HttpResponse::json(200, rotated);
    }

    // POST /api/devices/<host_id>/revoke
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "devices" && parts[3] == "revoke" {
        return unregister_device_response(req, state, parts[2]);
    }

    // POST /api/broker/sync
    if path == "/api/broker/sync" {
        let Some(client) = &state.broker_client else {
            return HttpResponse::json(400, json!({"error": "broker_url not configured"}));
        };
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match client.sync_peers_to_db(&conn, db::now_ms()) {
                Ok(r) => r,
                Err(e) => return HttpResponse::json(502, json!({"error": e.message})),
            }
        };
        state.publish(
            "broker_synced",
            Some(json!({
                "hosts_synced": result.get("hosts_synced").cloned().unwrap_or(json!(0)),
                "members_synced": result.get("members_synced").cloned().unwrap_or(json!(0)),
                "total_peers": result.get("total_peers").cloned().unwrap_or(json!(0)),
            })),
        );
        return HttpResponse::json(200, result);
    }

    // POST /api/dev/reset-seed
    if path == "/api/dev/reset-seed" {
        let summary = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(e) = seed::seed_demo_data(&conn, true) {
                return db_err_response(e);
            }
            seed_summary(&conn)
        };
        state.publish("seed_reset", None);
        return HttpResponse::json(200, summary);
    }

    HttpResponse::json(404, json!({"error": format!("Not found: {path}")}))
}

// ---------------------------------------------------------------------------
// BB-05/BB-06 interaction, bulk-reply, and idle-agent wake handlers
// ---------------------------------------------------------------------------

/// Check whether a thread comment request comes from an authorized human owner
/// (never a machine device token and never the `teamd` system author).
pub(super) fn is_authorized_owner_thread_reply(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
    author: &str,
) -> bool {
    let author_trimmed = author.trim();
    if author_trimmed.eq_ignore_ascii_case("teamd") {
        return false;
    }
    if access.is_owner() {
        return true;
    }
    !state.auth.mode.is_enabled()
        && matches!(access, RequestAccess::Anonymous)
        && !has_device_token_header(req)
        && (author_trimmed.eq_ignore_ascii_case("human")
            || author_trimmed.eq_ignore_ascii_case("owner"))
}

/// Read an optional boolean body field (rejecting non-boolean values).
pub(super) fn body_bool_field(body: &Value, key: &str) -> Result<Option<bool>, HttpResponse> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(HttpResponse::json(
            400,
            json!({"error": format!("{key} must be a boolean.")}),
        )),
    }
}

/// Read the optional `mode` body field, defaulting to `"queue"`.
pub(super) fn body_mode_field(body: &Value) -> Result<String, HttpResponse> {
    match body.get("mode") {
        None | Some(Value::Null) => Ok("queue".to_string()),
        Some(Value::String(s)) => {
            let m = s.trim();
            if matches!(m, "queue" | "steer") {
                Ok(m.to_string())
            } else {
                Err(HttpResponse::json(
                    400,
                    json!({"error": "mode must be 'queue' or 'steer'."}),
                ))
            }
        }
        Some(_) => Err(HttpResponse::json(
            400,
            json!({"error": "mode must be 'queue' or 'steer'."}),
        )),
    }
}
