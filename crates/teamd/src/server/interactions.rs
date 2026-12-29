use super::*;

/// Best-effort idle-agent wake through the broker, publishing an `agent_wake`
/// SSE event with `{target_kind, target_id, peer_id, mode, delivered}`.
/// Returns the woken peer id only when the broker push was actually delivered;
/// broker-outage failures are swallowed (never fail an already-written comment).
pub(super) fn attempt_agent_wake(
    state: &ServerState,
    target_kind: &str,
    target_id: &str,
    peer_id: Option<String>,
    mode: &str,
    body: &str,
    by: &str,
) -> Option<String> {
    let Some(peer) = peer_id else {
        state.publish(
            "agent_wake",
            Some(json!({
                "target_kind": target_kind,
                "target_id": target_id,
                "peer_id": Value::Null,
                "mode": mode,
                "delivered": false,
            })),
        );
        return None;
    };
    let delivered = match state.broker_client.as_ref() {
        Some(client) => client
            .wake_idle_agent(target_kind, target_id, &peer, mode, body, by)
            .is_ok(),
        None => false,
    };
    state.publish(
        "agent_wake",
        Some(json!({
            "target_kind": target_kind,
            "target_id": target_id,
            "peer_id": peer.clone(),
            "mode": mode,
            "delivered": delivered,
        })),
    );
    if delivered {
        Some(peer)
    } else {
        None
    }
}

/// Build a readable human summary comment for an answered interaction.
pub(super) fn format_interaction_answer_comment(interaction: &Value, answered_by: &str) -> String {
    let questions: Vec<Value> = interaction
        .get("questions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let answers: Vec<Value> = interaction
        .get("answers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut lines = vec![format!(
        "[질문 카드 응답] {answered_by}이(가) 질문 {}건에 응답했습니다.",
        questions.len()
    )];
    for q in &questions {
        let qid = q.get("id").and_then(Value::as_str).unwrap_or("");
        let header = q
            .get("header")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(qid);
        let options = q.get("options").and_then(Value::as_array).cloned().unwrap_or_default();
        let answer = answers
            .iter()
            .find(|a| a.get("question_id").and_then(Value::as_str) == Some(qid));

        let mut parts: Vec<String> = Vec::new();
        if let Some(a) = answer {
            if let Some(selected) = a.get("selected").and_then(Value::as_array) {
                for v in selected {
                    if let Some(vs) = v.as_str() {
                        let label = options
                            .iter()
                            .find(|o| {
                                o.get("value")
                                    .and_then(Value::as_str)
                                    .map(|s| s.trim() == vs.trim())
                                    .unwrap_or(false)
                            })
                            .and_then(|o| o.get("label").and_then(Value::as_str))
                            .unwrap_or(vs);
                        parts.push(label.to_string());
                    }
                }
            }
            if let Some(other) = a
                .get("other_text")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                parts.push(format!("기타: {other}"));
            }
        }
        if parts.is_empty() {
            parts.push("(응답 없음)".to_string());
        }
        lines.push(format!("- {header}: {}", parts.join(", ")));
    }
    lines.join("\n")
}

/// `POST /api/threads/<id>/interactions`
pub(super) fn handle_interaction_create(state: &ServerState, thread_id: &str, body: &Value) -> HttpResponse {
    let questions = body.get("questions").cloned().unwrap_or(Value::Null);
    if let Err(e) = db::validate_interaction_questions(&questions) {
        return db_err_response(e);
    }
    let timeout_sec = match body.get("timeout_sec") {
        None | Some(Value::Null) => db::INTERACTION_TIMEOUT_DEFAULT_SEC,
        Some(v) => match v.as_i64() {
            Some(n) => n,
            None => {
                return HttpResponse::json(
                    400,
                    json!({"error": "timeout_sec must be an integer."}),
                );
            }
        },
    };
    let kind = body
        .get("kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let task_id = body
        .get("task_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let created_by = body
        .get("created_by")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let payload_json = serde_json::to_string(&json!({"questions": questions}))
        .unwrap_or_else(|_| "{}".to_string());

    let created = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        match db::create_thread_interaction(
            &conn,
            thread_id,
            task_id.as_deref(),
            kind.as_deref(),
            &payload_json,
            created_by.as_deref(),
            timeout_sec,
        ) {
            Ok(c) => c,
            Err(e) => return db_err_response(e),
        }
    };
    state.publish(
        "interaction_created",
        Some(json!({
            "interaction_id": created.get("interaction_id").cloned().unwrap_or(Value::Null),
            "thread_id": thread_id,
        })),
    );
    HttpResponse::json(201, json!({"interaction": created}))
}

/// `POST /api/interactions/<id>/answer`
pub(super) fn handle_interaction_answer(
    state: &ServerState,
    interaction_id: &str,
    body: &Value,
) -> HttpResponse {
    let answered_by = body
        .get("answered_by")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("human")
        .to_string();
    let mode = match body_mode_field(body) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let notify = match body_bool_field(body, "notify_last_agent") {
        Ok(opt) => opt.unwrap_or(true),
        Err(resp) => return resp,
    };
    let answers = match body.get("answers") {
        Some(v @ Value::Array(_)) => v.clone(),
        _ => {
            return HttpResponse::json(
                400,
                json!({"error": "answers must be an array of {question_id, selected, other_text?} objects."}),
            );
        }
    };
    let answers_json = serde_json::to_string(&answers).unwrap_or_else(|_| "[]".to_string());

    let (interaction, thread_id, comment, summary, peer) = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let interaction =
            match db::answer_thread_interaction(&conn, interaction_id, &answers_json, &answered_by, db::now_ms()) {
                Ok(v) => v,
                Err(e) => return db_err_response(e),
            };
        let thread_id = interaction
            .get("thread_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let summary = format_interaction_answer_comment(&interaction, &answered_by);
        let comment = match db::add_thread_comment(&conn, &thread_id, &answered_by, &summary, None, None) {
            Ok(c) => c,
            Err(e) => return db_err_response(e),
        };
        let peer = if notify {
            db::find_last_agent_peer_for_thread(&conn, &thread_id).ok().flatten()
        } else {
            None
        };
        (interaction, thread_id, comment, summary, peer)
    };

    state.publish(
        "thread_comment",
        Some(json!({"thread_id": thread_id})),
    );
    let woken_peer = if notify {
        attempt_agent_wake(
            state,
            "thread",
            &thread_id,
            peer,
            &mode,
            &summary,
            &answered_by,
        )
    } else {
        None
    };
    state.publish(
        "interaction_answered",
        Some(json!({
            "interaction_id": interaction_id,
            "thread_id": thread_id,
            "comment_id": comment.get("comment_id").cloned().unwrap_or(Value::Null),
            "woken_peer": woken_peer,
        })),
    );
    HttpResponse::json(
        200,
        json!({"interaction": interaction, "woken_peer": woken_peer}),
    )
}

/// `POST /api/interactions/<id>/dismiss`
pub(super) fn handle_interaction_dismiss(
    state: &ServerState,
    interaction_id: &str,
    body: &Value,
) -> HttpResponse {
    let dismissed_by = body
        .get("dismissed_by")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("human")
        .to_string();
    let updated = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        match db::dismiss_thread_interaction(&conn, interaction_id, &dismissed_by, db::now_ms()) {
            Ok(v) => v,
            Err(e) => return db_err_response(e),
        }
    };
    state.publish(
        "interaction_dismissed",
        Some(json!({
            "interaction_id": interaction_id,
            "thread_id": updated.get("thread_id").cloned().unwrap_or(Value::Null),
        })),
    );
    HttpResponse::json(200, json!({"interaction": updated}))
}

/// `POST /api/threads/bulk-reply`
pub(super) fn handle_threads_bulk_reply(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
    body: &Value,
) -> HttpResponse {
    let Some(raw_ids) = body.get("thread_ids").and_then(Value::as_array) else {
        return HttpResponse::json(
            400,
            json!({"error": "thread_ids must be a non-empty array of thread ids."}),
        );
    };
    if raw_ids.is_empty() {
        return HttpResponse::json(
            400,
            json!({"error": "thread_ids must contain at least one thread id."}),
        );
    }
    if raw_ids.len() > 50 {
        return HttpResponse::json(
            400,
            json!({"error": "thread_ids is capped at 50 threads per call."}),
        );
    }
    let mut ordered_ids: Vec<String> = Vec::with_capacity(raw_ids.len());
    for v in raw_ids {
        match v.as_str() {
            Some(s) if !s.trim().is_empty() => ordered_ids.push(s.trim().to_string()),
            _ => {
                return HttpResponse::json(
                    400,
                    json!({"error": "thread_ids must contain non-empty string ids."}),
                );
            }
        }
    }
    let reply_body = body.get("body").and_then(Value::as_str).unwrap_or("");
    if reply_body.trim().is_empty() {
        return HttpResponse::json(400, json!({"error": "body is required."}));
    }
    if reply_body.len() > 16_384 {
        return HttpResponse::json(400, json!({"error": "body must be <= 16384 bytes."}));
    }
    let author = body
        .get("author")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("human")
        .to_string();
    let mode = match body_mode_field(body) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let notify = match body_bool_field(body, "notify_last_agent") {
        Ok(opt) => opt.unwrap_or(true),
        Err(resp) => return resp,
    };

    // Deduplicate thread ids while preserving first-seen order.
    let mut seen: HashSet<String> = HashSet::new();
    let mut unique_ids: Vec<String> = Vec::with_capacity(ordered_ids.len());
    for tid in ordered_ids {
        if seen.insert(tid.clone()) {
            unique_ids.push(tid);
        }
    }

    let owner_reply_authorized = is_authorized_owner_thread_reply(req, state, access, &author);
    let mut delivered: Vec<Value> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    for tid in &unique_ids {
        // Comment write + peer resolution happen under the DB lock; the
        // broker wake runs outside it so one slow peer never blocks writes.
        let outcome = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::add_thread_comment(&conn, tid, &author, reply_body, None, None) {
                Ok(comment) => {
                    let unblocked = if owner_reply_authorized {
                        crate::mcp::rework::maybe_unblock_task_from_owner_reply(
                            &conn,
                            &state.evidence_dir,
                            tid,
                            comment.get("comment_id").and_then(Value::as_str),
                            &author,
                            reply_body,
                        )
                    } else {
                        None
                    };
                    let peer = if notify {
                        db::find_last_agent_peer_for_thread(&conn, tid).ok().flatten()
                    } else {
                        None
                    };
                    Ok((comment, peer, unblocked))
                }
                Err(e) => Err(e.to_string()),
            }
        };
        match outcome {
            Ok((comment, peer, unblocked)) => {
                if let Some((unblocked_task_id, unblocked_status)) = &unblocked {
                    state.publish(
                        "task_updated",
                        Some(json!({
                            "task_id": unblocked_task_id,
                            "status": unblocked_status,
                            "reason": "owner_thread_unblocked",
                            "thread_id": tid,
                        })),
                    );
                }
                let woken_peer = if notify {
                    attempt_agent_wake(state, "thread", tid, peer, &mode, reply_body, &author)
                } else {
                    None
                };
                let mut item = json!({
                    "thread_id": tid,
                    "comment_id": comment.get("comment_id").cloned().unwrap_or(Value::Null),
                    "woken_peer": woken_peer,
                });
                if let Some((unblocked_task_id, unblocked_status)) = unblocked {
                    item["unblocked_task_id"] = json!(unblocked_task_id);
                    item["unblocked_task_status"] = json!(unblocked_status);
                }
                delivered.push(item);
            }
            Err(error) => {
                failed.push(json!({"thread_id": tid, "error": error}));
            }
        }
    }

    let total = delivered.len() + failed.len();
    state.publish(
        "threads_bulk_reply",
        Some(json!({
            "delivered": delivered.len(),
            "failed": failed.len(),
            "mode": mode.clone(),
            "total": total,
        })),
    );
    HttpResponse::json(
        200,
        json!({
            "delivered": delivered,
            "failed": failed,
            "mode": mode,
            "total": total,
        }),
    )
}

pub(super) fn seed_summary(conn: &Connection) -> Value {
    let count = |table: &str| -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap_or(0)
    };
    json!({
        "seeded": true,
        "projects": count("projects"),
        "milestones": count("milestones"),
        "devices": count("devices"),
        "members": count("members"),
        "areas": count("areas"),
        "tasks": count("tasks"),
        "threads": count("threads"),
    })
}
