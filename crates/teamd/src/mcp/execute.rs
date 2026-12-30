use super::helpers::*;
use super::*;
use crate::broker_client;
use crate::mcp_gateway::{self, AclDecision};
use crate::server::ServerState;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::thread;
use teamd_core::{db, evidence, state_machine};
fn infer_project_id(
    conn: &rusqlite::Connection,
    requested: Option<&str>,
) -> Result<String, String> {
    if let Some(pid) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(pid.to_string());
    }
    let projects = db::list_projects(conn, false).map_err(|e| e.to_string())?;
    let chosen = projects
        .iter()
        .find(|p| p.get("status").and_then(Value::as_str) == Some("active"))
        .or_else(|| projects.first());
    chosen
        .and_then(|p| p.get("project_id").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .ok_or_else(|| "No project is available for this MCP server.".to_string())
}

pub(super) fn execute_tool(name: &str, args: &Value, caller: &McpCaller, state: &ServerState) -> Value {
    if let Some(person_id) = caller.person_id.as_deref() {
        return super::member::execute_member_tool(name, args, caller, person_id, state);
    }
    match name {
        "team_overview" => {
            let pid = opt_nonempty(args, "project_id");
            let mid = opt_nonempty(args, "milestone_id");
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::get_overview(&conn, pid, mid) {
                Ok(data) => tool_result_ok(data),
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        "list_tasks" => {
            let pid = opt_nonempty(args, "project_id");
            let mid = opt_nonempty(args, "milestone_id");
            let st = opt_nonempty(args, "status");
            let area = opt_nonempty(args, "area_id");
            let mine = args.get("mine").and_then(Value::as_bool).unwrap_or(false);
            let assignee_person_id = opt_nonempty(args, "assignee_person_id")
                .or_else(|| mine.then_some(db::OWNER_PERSON_ID));
            let assignee_kind = opt_nonempty(args, "assignee_kind")
                .or_else(|| mine.then_some("human"));
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::list_tasks_filtered(
                &conn,
                &db::TaskFilter {
                    project_id: pid,
                    milestone_id: mid,
                    status: st,
                    area_id: area,
                    assignee_kind,
                    assignee_person_id,
                    ..Default::default()
                },
            ) {
                Ok(tasks) => tool_result_ok(json!({ "tasks": tasks, "count": tasks.len() })),
                Err(e) => tool_result_err(e.to_string()),
            }
        }
        "next_task" => {
            let pid = opt_nonempty(args, "project_id");
            let area = opt_nonempty(args, "area_id");
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let all_tasks = match db::list_tasks(&conn, pid, None, None, area) {
                Ok(t) => t,
                Err(e) => return tool_result_err(e.to_string()),
            };
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map_or(claim::DEFAULT_NEXT_TASKS, |n| (n as usize).clamp(1, claim::MAX_NEXT_TASKS));
            let mut next =
                match claim::next_tasks(&conn, all_tasks, caller.device_host_id.as_deref(), limit) {
                    Ok(n) => n,
                    Err(e) => return tool_result_err(e.to_string()),
                };
            let mut inbox = db::list_inbox(&conn, pid).unwrap_or_default();
            let _ = claim::merge_unattributed_review_inbox(&conn, pid, &mut inbox);
            let resolved_adrs: Vec<Value> = db::list_threads(&conn, pid, area, None, Some("resolved"))
                .unwrap_or_default()
                .into_iter()
                .take(10)
                .collect();
            next["caller"] = json!(caller.actor_label);
            next["open_inbox"] = json!(inbox);
            next["recent_resolved_adrs"] = json!(resolved_adrs);
            tool_result_ok(next)
        }
        "claim_task" => {
            let Some(task_id) = opt_nonempty(args, "task_id") else {
                return tool_result_err("task_id is required.");
            };
            let status = opt_nonempty(args, "status").unwrap_or("running");
            let actor = opt_nonempty(args, "actor").unwrap_or(&caller.actor_label);
            let close_reason = opt_nonempty(args, "close_reason");
            let target_head = opt_nonempty(args, "target_head");

            let (mut updated, head_written) = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                let mut u = match claim::claim_or_transition(
                    &conn,
                    task_id,
                    status,
                    actor,
                    close_reason,
                    caller.device_host_id.as_deref(),
                    state.github_client.is_some(),
                ) {
                    Ok(u) => u,
                    Err(e) => return tool_result_err(e.to_string()),
                };
                let mut wrote_head = false;
                if let Some(head) = target_head {
                    let can_write = claim::can_write_task_link_metadata(
                        &conn,
                        &u,
                        caller.device_host_id.as_deref(),
                        caller.is_human,
                    )
                    .unwrap_or(false);
                    if can_write {
                        let head_stage = if status == "verifying"
                            || u.get("status").and_then(Value::as_str) == Some("verifying")
                        {
                            Some("verifying")
                        } else {
                            Some("work")
                        };
                        let head_source = if caller.is_human {
                            Some("human")
                        } else {
                            Some("agent")
                        };
                        match db::set_task_target_head(
                            &conn,
                            task_id,
                            head,
                            actor,
                            caller.device_host_id.as_deref(),
                            caller.is_human,
                            head_stage,
                            head_source,
                            db::now_ms(),
                        ) {
                            Ok(changed) => {
                                wrote_head = changed;
                                if let Ok(Some(refreshed)) = db::get_task(&conn, task_id) {
                                    u = refreshed;
                                }
                            }
                            Err(e) => return tool_result_err(e.to_string()),
                        }
                    }
                }
                let task_snapshot = u.clone();
                claim::attach_overlaps(
                    &mut u,
                    &conn,
                    &task_snapshot,
                    caller.device_host_id.as_deref(),
                    None,
                );
                (u, wrote_head)
            };
            if head_written && crate::server::reevaluate_pending_link_evidence(state, task_id) {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                if let Ok(Some(mut refreshed)) = db::get_task(&conn, task_id) {
                    let task_snapshot = refreshed.clone();
                    claim::attach_overlaps(
                        &mut refreshed,
                        &conn,
                        &task_snapshot,
                        caller.device_host_id.as_deref(),
                        None,
                    );
                    updated = refreshed;
                }
            }
            let hint_snapshot = updated.clone();
            claim::attach_target_head_hint(&mut updated, &hint_snapshot);
            state.publish(
                "task_transitioned",
                Some(json!({
                    "task_id": task_id,
                    "status": updated.get("status").cloned().unwrap_or(Value::Null),
                    "actor": actor,
                    "via": "mcp",
                })),
            );
            tool_result_ok(updated)
        }
        "heartbeat" => {
            let is_authenticated_device = caller.device_host_id.is_some();
            // Keep authenticated device heartbeats bound to their verified host_id.
            let host_id = match &caller.device_host_id {
                Some(auth_host) => auth_host.clone(),
                None => opt_nonempty(args, "host_id")
                    .unwrap_or(&caller.actor_label)
                    .to_string(),
            };
            let display_name = opt_nonempty(args, "display_name");
            let task_id = opt_nonempty(args, "task_id");
            let fork_id = opt_nonempty(args, "fork_id");
            let target_head = opt_nonempty(args, "target_head");
            let phase = if is_authenticated_device {
                opt_nonempty(args, "phase")
            } else {
                None
            };
            let task_kind = opt_nonempty(args, "task_kind").unwrap_or("coding");
            let hb_via = if is_authenticated_device {
                "mcp"
            } else {
                claim::UNAUTHENTICATED_HEARTBEAT_VIA
            };

            let (mut result, reeval_task_id, delivered_note_ids, acked_note_ids) = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                let ts = db::now_ms();
                let updated_rows = conn
                    .execute(
                        "UPDATE devices SET last_seen_at = ?1, status = 'active' WHERE host_id = ?2",
                        params![ts, host_id],
                    )
                    .unwrap_or(0);
                if updated_rows == 0 && !state.auth.mode.is_enabled() && !caller.is_human {
                    // Auto-register lightweight device in AuthMode::None local dev.
                    let _ = db::create_device(
                        &conn,
                        &json!({
                            "host_id": host_id,
                            "display_name": display_name.unwrap_or(&host_id),
                        }),
                    );
                    let _ = conn.execute(
                        "UPDATE devices SET last_seen_at = ?1, status = 'active' WHERE host_id = ?2",
                        params![ts, host_id],
                    );
                }

                if let Some(tid) = task_id {
                    let (task_is_verifying, can_write_link, can_deliver_notes) =
                        match db::get_task(&conn, tid) {
                            Ok(Some(ref task)) => {
                                let is_verifying =
                                    task.get("status").and_then(Value::as_str) == Some("verifying");
                                let can_write = if caller.is_human {
                                    true
                                } else if is_authenticated_device {
                                    claim::can_write_task_link_metadata(
                                        &conn,
                                        task,
                                        Some(&host_id),
                                        false,
                                    )
                                    .unwrap_or(false)
                                } else {
                                    false
                                };
                                let can_deliver = if caller.is_human {
                                    false
                                } else {
                                    claim::can_write_task_link_metadata(
                                        &conn,
                                        task,
                                        Some(&host_id),
                                        false,
                                    )
                                    .unwrap_or(false)
                                };
                                (is_verifying, can_write, can_deliver)
                            }
                            _ => (false, false, false),
                        };
                    let ack_ids_input = claim::parse_ack_comment_ids(args.get("ack_comment_ids"));
                    // Unauthenticated local heartbeats may record fork_id only when unset,
                    // without attributing fork_id_host or target_head for link confirmation.
                    let eff_fork_id = if can_write_link || (!is_authenticated_device && !caller.is_human) {
                        fork_id
                    } else {
                        None
                    };
                    let eff_target_head = can_write_link.then_some(target_head).flatten();
                    let eff_fork_host = can_write_link.then_some(host_id.as_str());
                    let skipped_fork_id =
                        fork_id.is_some_and(|s| !s.trim().is_empty()) && eff_fork_id.is_none();
                    let skipped_target_head = target_head.is_some_and(|s| !s.trim().is_empty())
                        && eff_target_head.is_none();
                    let head_stage = if task_is_verifying {
                        Some("verifying")
                    } else {
                        Some("work")
                    };
                    let head_source = if caller.is_human {
                        Some("human")
                    } else {
                        Some("agent")
                    };
                    match state_machine::record_heartbeat_with_head(
                        &conn,
                        tid,
                        &host_id,
                        &host_id,
                        eff_fork_id,
                        phase,
                        task_kind,
                        eff_target_head,
                        eff_fork_host,
                        caller.is_human,
                        head_stage,
                        head_source,
                        None,
                    ) {
                        Ok(u) => {
                            let _ = claim::stamp_heartbeat_via(&conn, tid, &host_id, hb_via);
                            let mut resp = json!({
                                "host_id": host_id,
                                "last_seen_at": ts,
                                "task": u,
                            });
                            let task_ref = resp["task"].clone();
                            claim::attach_overlaps(
                                &mut resp,
                                &conn,
                                &task_ref,
                                Some(&host_id),
                                None,
                            );
                            claim::attach_skipped_link_metadata_notice(
                                &mut resp,
                                skipped_fork_id,
                                skipped_target_head,
                            );
                            let (delivered_ids, acked_ids) = if can_deliver_notes {
                                let acked = claim::ack_notes_quietly(
                                    &conn,
                                    tid,
                                    &host_id,
                                    &ack_ids_input,
                                );
                                let delivered = claim::deliver_and_attach_pending_notes(
                                    &conn,
                                    tid,
                                    &host_id,
                                    &mut resp,
                                );
                                (delivered, acked)
                            } else {
                                resp["pending_notes"] = json!([]);
                                (Vec::new(), Vec::new())
                            };
                            let needs_reeval = eff_target_head.is_some();
                            (
                                resp,
                                needs_reeval.then(|| tid.to_string()),
                                delivered_ids,
                                acked_ids,
                            )
                        }
                        Err(e) => return tool_result_err(e.to_string()),
                    }
                } else {
                    (
                        json!({ "host_id": host_id, "status": "active", "last_seen_at": ts, "overlaps": [], "pending_notes": [] }),
                        None,
                        Vec::new(),
                        Vec::new(),
                    )
                }
            };

            if let Some(ref tid) = reeval_task_id {
                if crate::server::reevaluate_pending_link_evidence(state, tid) {
                    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                    if let Ok(Some(refreshed)) = db::get_task(&conn, tid) {
                        result["task"] = refreshed;
                    }
                }
            }
            if let Some(task_ref) = result.get("task").cloned() {
                claim::attach_target_head_hint(&mut result, &task_ref);
            }

            if !acked_note_ids.is_empty() {
                state.publish(
                    "task_notes_acked",
                    Some(json!({
                        "task_id": task_id.unwrap_or(""),
                        "host_id": host_id,
                        "comment_ids": acked_note_ids,
                    })),
                );
            }
            if !delivered_note_ids.is_empty() {
                state.publish(
                    "task_notes_delivered",
                    Some(json!({
                        "task_id": task_id.unwrap_or(""),
                        "host_id": host_id,
                        "comment_ids": delivered_note_ids,
                    })),
                );
            }
            state.publish(
                "heartbeat",
                Some(json!({
                    "host_id": host_id,
                    "task_id": task_id.unwrap_or(""),
                    "via": hb_via,
                })),
            );
            tool_result_ok(result)
        }
        "submit_evidence" => {
            let payload = super::verdict::evidence_payload(args);
            if let Err(msg) = crate::server::limits::validate_evidence_payload_json(&payload) {
                return tool_result_err(msg);
            }
            {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                if let Err(e) = claim::check_independent(
                    &conn,
                    &payload,
                    caller.device_host_id.as_deref(),
                    false,
                ) {
                    return tool_result_err(e.to_string());
                }
            }

            let raw_token = match &caller.raw_device_token {
                Some(tok) => tok.clone(),
                None if !state.auth.mode.is_enabled() => {
                    // In AuthMode::None local dev, allow zero-config MCP agents to
                    // submit evidence by provisioning/rotating a local device token.
                    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                    let local_host = opt_nonempty(args, "host_id").unwrap_or("mcp-local");
                    match db::create_device(
                        &conn,
                        &json!({"host_id": local_host, "display_name": local_host}),
                    ) {
                        Ok(created) => created
                            .get("token")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        Err(db::DbError::Conflict(_)) => db::rotate_device_token(&conn, local_host)
                            .ok()
                            .and_then(|v| v.get("token").and_then(Value::as_str).map(String::from))
                            .unwrap_or_default(),
                        Err(e) => return tool_result_err(e.to_string()),
                    }
                }
                None => {
                    return tool_result_err(
                        "submit_evidence requires a device Bearer token when auth is enabled.",
                    );
                }
            };

            let res = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                match evidence::ingest_evidence(
                    &conn,
                    &payload,
                    &raw_token,
                    &state.evidence_dir,
                    state.require_cross_device,
                    None,
                ) {
                    Ok(r) => r,
                    Err(e) => return tool_result_err(e.to_string()),
                }
            };

            let status = evidence::evidence_result_status_code(&res);
            let reason_evt = if status == 200 {
                "evidence_ingested"
            } else {
                "evidence_rejected"
            };
            state.publish(
                reason_evt,
                Some(json!({
                    "task_id": res.get("task_id").cloned().unwrap_or(Value::Null),
                    "evidence_id": res.get("evidence_id").cloned().unwrap_or(Value::Null),
                    "task_status": res.get("task_status").cloned().unwrap_or(Value::Null),
                    "via": "mcp",
                })),
            );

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
                    let title = th.get("title").and_then(Value::as_str).unwrap_or(auto_tid);
                    let kind = th.get("kind").and_then(Value::as_str).unwrap_or("risk");
                    let sev = th.get("severity").and_then(Value::as_str).unwrap_or("warn");
                    let area = th.get("area_id").and_then(Value::as_str);
                    let body_txt = res
                        .get("reject_reason")
                        .and_then(Value::as_str)
                        .unwrap_or("자동 위험/차단 스레드가 열렸습니다.");
                    let (push_text, choices) = broker_client::format_need_you_push_message(
                        title, kind, sev, area, body_txt, auto_tid, None,
                    );
                    let client_clone = client.clone();
                    thread::spawn(move || {
                        let _ = client_clone.notify_human(&push_text, &choices);
                    });
                }
            }

            tool_result_ok(res)
        }
        "open_decision" => {
            let Some(title) = opt_nonempty(args, "title") else {
                return tool_result_err("title is required.");
            };
            let body_txt = opt_nonempty(args, "body").unwrap_or("");
            let kind = opt_nonempty(args, "kind").unwrap_or("decision");
            let severity = opt_nonempty(args, "severity").unwrap_or("warn");
            let needs_human = args
                .get("needs_human")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let status = if needs_human { "needs_human" } else { "open" };
            let author = opt_nonempty(args, "author").unwrap_or(&caller.actor_label);

            let mut create_obj = json!({
                "title": title,
                "body": body_txt,
                "kind": kind,
                "severity": severity,
                "status": status,
                "created_by": author,
            });
            copy_present_fields(
                args,
                &mut create_obj,
                &[
                    "decision_question",
                    "context_summary",
                    "options",
                    "recommendation",
                    "approve_effect",
                    "reject_effect",
                    "waiting_on",
                    "waiting_reason",
                ],
            );
            if let Some(pid) = opt_nonempty(args, "project_id") {
                create_obj["project_id"] = json!(pid);
            }
            if let Some(aid) = opt_nonempty(args, "area_id") {
                create_obj["area_id"] = json!(aid);
            }
            if let Some(tid) = opt_nonempty(args, "task_id") {
                create_obj["task_id"] = json!(tid);
            }

            let mut created = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                match db::create_thread(&conn, &create_obj) {
                    Ok(c) => c,
                    Err(e) => return tool_result_err(e.to_string()),
                }
            };

            if let Some(client) = state.broker_client.as_ref() {
                if status == "needs_human" || matches!(kind, "decision" | "risk" | "blocker") {
                    let tid = created.get("thread_id").and_then(Value::as_str).unwrap_or("");
                    let area = created.get("area_id").and_then(Value::as_str);
                    let (push_text, choices) = broker_client::format_need_you_push_message(
                        title, kind, severity, area, body_txt, tid, None,
                    );
                    let client_clone = client.clone();
                    thread::spawn(move || {
                        let _ = client_clone.notify_human(&push_text, &choices);
                    });
                }
            }

            state.publish(
                "thread_created",
                Some(json!({
                    "thread_id": created.get("thread_id").cloned().unwrap_or(Value::Null),
                    "via": "mcp",
                })),
            );
            let waiting_on = opt_nonempty(args, "waiting_on");
            let human_waiting = waiting_on == Some("human") || (waiting_on.is_none() && needs_human);
            if human_waiting
                && opt_nonempty(args, "decision_question").is_none()
                && decision_options_empty(args.get("options"))
            {
                attach_data_quality_warnings(
                    &mut created,
                    vec!["Human decision thread is missing decision_question and options; provide them so the reviewer can decide in 10 seconds."],
                );
            }
            tool_result_ok(created)
        }
        "update_decision" => {
            let Some(thread_id) = opt_nonempty(args, "thread_id") else {
                return tool_result_err("thread_id is required.");
            };
            let mut payload = json!({});
            copy_present_fields(
                args,
                &mut payload,
                &[
                    "title",
                    "kind",
                    "severity",
                    "status",
                    "decision_question",
                    "context_summary",
                    "options",
                    "recommendation",
                    "approve_effect",
                    "reject_effect",
                    "waiting_on",
                    "waiting_reason",
                ],
            );
            let updated = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                if !caller.is_human {
                    if let Some(status) = opt_nonempty(args, "status") {
                        if matches!(status, "resolved" | "deferred") {
                            return tool_result_err("Machine device tokens cannot resolve or defer decisions; only a human owner may resolve decisions.");
                        }
                    }
                    let existing = match db::get_thread_detail(&conn, thread_id) {
                        Ok(detail) => detail,
                        Err(e) => return tool_result_err(e.to_string()),
                    };
                    let existing_status = existing
                        .get("thread")
                        .and_then(|thread| thread.get("status"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if existing_status == "needs_human" {
                        if let Some(status) = opt_nonempty(args, "status") {
                            if status != "needs_human" {
                                return tool_result_err("Machine device tokens cannot dismiss an active needs_human decision; only a human owner may resolve or reclassify it.");
                            }
                        }
                        if let Some(waiting_on) = opt_nonempty(args, "waiting_on") {
                            if waiting_on != "human" {
                                return tool_result_err("Machine device tokens cannot move an active needs_human decision out of human waiting; only a human owner may reclassify it.");
                            }
                        }
                    }
                }
                match db::update_thread(&conn, thread_id, &payload) {
                    Ok(u) => u,
                    Err(e) => return tool_result_err(e.to_string()),
                }
            };
            state.publish(
                "thread_updated",
                Some(json!({
                    "thread_id": thread_id,
                    "via": "mcp",
                })),
            );
            tool_result_ok(updated)
        }
        "check_decisions" => {
            let pid = opt_nonempty(args, "project_id");
            let status_filter = opt_nonempty(args, "status").unwrap_or("all");
            let db_status = match status_filter {
                "all" => None,
                "open" => Some("open"),
                "needs_human" => Some("needs_human"),
                "resolved" => Some("resolved"),
                other => {
                    return tool_result_err(format!(
                        "Invalid status '{other}': expected open|needs_human|resolved|all."
                    ));
                }
            };
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let mut inbox = match db::list_inbox(&conn, pid) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e.to_string()),
            };
            if let Err(e) = claim::merge_unattributed_review_inbox(&conn, pid, &mut inbox) {
                return tool_result_err(e.to_string());
            }
            let threads = match db::list_threads(&conn, pid, None, None, db_status) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e.to_string()),
            };
            let scope_thread = opt_nonempty(args, "thread_id");
            let scope_task = opt_nonempty(args, "task_id");
            let now = db::now_ms();
            let open_interactions = match db::list_interactions_scoped(
                &conn,
                pid,
                scope_thread,
                scope_task,
                Some("open"),
                now,
            ) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e.to_string()),
            };
            let answered_interactions = match db::list_interactions_scoped(
                &conn,
                pid,
                scope_thread,
                scope_task,
                Some("answered"),
                now,
            ) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e.to_string()),
            };
            tool_result_ok(json!({
                "inbox": inbox,
                "threads": threads,
                "open_interactions": open_interactions,
                "answered_interactions": answered_interactions,
            }))
        }
        "ask_user_question" => {
            let questions = args.get("questions").cloned().unwrap_or(Value::Null);
            if let Err(e) = db::validate_interaction_questions(&questions) {
                return tool_result_err(e.to_string());
            }
            let questions = match questions {
                Value::Array(items) if !items.is_empty() => items,
                _ => return tool_result_err("questions must be a non-empty array."),
            };
            let timeout_sec = match args.get("timeout_sec") {
                None | Some(Value::Null) => db::INTERACTION_TIMEOUT_DEFAULT_SEC,
                Some(v) => match v.as_i64() {
                    Some(n) => n,
                    None => {
                        return tool_result_err("timeout_sec must be an integer.");
                    }
                },
            };
            let task_id = opt_nonempty(args, "task_id");
            let title_arg = opt_nonempty(args, "title");
            let project_id = opt_nonempty(args, "project_id");

            // Resolve the target thread, auto-creating a needs_human decision
            // thread when thread_id is omitted.
            let (thread_id, created_thread) = match opt_nonempty(args, "thread_id") {
                Some(existing) => (existing.to_string(), None),
                None => {
                    let fallback_title = questions
                        .first()
                        .and_then(|q| q.get("header").and_then(Value::as_str))
                        .unwrap_or("에이전트 질문");
                    let title = title_arg.unwrap_or(fallback_title);
                    let body_summary = questions
                        .iter()
                        .filter_map(|q| q.get("prompt").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let mut create_obj = json!({
                        "title": title,
                        "body": body_summary,
                        "kind": "decision",
                        "severity": "warn",
                        "status": "needs_human",
                        "created_by": caller.actor_label,
                    });
                    if let Some(pid) = project_id {
                        create_obj["project_id"] = json!(pid);
                    }
                    if let Some(tkid) = task_id {
                        create_obj["task_id"] = json!(tkid);
                    }
                    let created = {
                        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                        match db::create_thread(&conn, &create_obj) {
                            Ok(c) => c,
                            Err(e) => return tool_result_err(e.to_string()),
                        }
                    };
                    let tid = created
                        .get("thread_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    state.publish(
                        "thread_created",
                        Some(json!({
                            "thread_id": tid,
                            "via": "mcp",
                            "reason": "ask_user_question",
                        })),
                    );
                    (tid, Some(created))
                }
            };

            let payload_json =
                serde_json::to_string(&json!({ "questions": questions }))
                    .unwrap_or_else(|_| "{\"questions\":[]}".to_string());
            let created_by = opt_nonempty(args, "created_by").unwrap_or(&caller.actor_label);
            let interaction = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                match db::create_thread_interaction(
                    &conn,
                    &thread_id,
                    task_id,
                    None,
                    &payload_json,
                    Some(created_by),
                    timeout_sec,
                ) {
                    Ok(c) => c,
                    Err(e) => return tool_result_err(e.to_string()),
                }
            };

            // Proactive broker push so the human sees the question card quickly.
            if let Some(client) = state.broker_client.as_ref() {
                let first_prompt = questions
                    .first()
                    .and_then(|q| q.get("prompt").and_then(Value::as_str))
                    .unwrap_or("");
                let push_title = title_arg
                    .or(created_thread.as_ref().and_then(|t| {
                        t.get("title").and_then(Value::as_str)
                    }))
                    .unwrap_or("에이전트 질문");
                let (push_text, choices) = broker_client::format_need_you_push_message(
                    push_title,
                    "decision",
                    "warn",
                    None,
                    first_prompt,
                    &thread_id,
                    None,
                );
                let client_clone = client.clone();
                thread::spawn(move || {
                    let _ = client_clone.notify_human(&push_text, &choices);
                });
            }

            state.publish(
                "interaction_created",
                Some(json!({
                    "interaction_id": interaction
                        .get("interaction_id")
                        .cloned()
                        .unwrap_or(Value::Null),
                    "thread_id": thread_id,
                    "via": "mcp",
                })),
            );
            tool_result_ok(json!({
                "interaction_id": interaction
                    .get("interaction_id")
                    .cloned()
                    .unwrap_or(Value::Null),
                "thread_id": thread_id,
                "status": "open",
                "expires_at": interaction
                    .get("expires_at")
                    .cloned()
                    .unwrap_or(Value::Null),
                "questions": interaction
                    .get("questions")
                    .cloned()
                    .unwrap_or(Value::Array(Vec::new())),
            }))
        }
        "create_task" => {
            let Some(title) = opt_nonempty(args, "title") else {
                return tool_result_err("title is required.");
            };
            if !caller.is_human {
                let initial_status = opt_nonempty(args, "status").unwrap_or("queued");
                if !MACHINE_CREATE_TASK_INITIAL_STATUSES.contains(&initial_status) {
                    return tool_result_err(format!(
                        "Machine/device callers may only create tasks with initial status queued, dispatched, accepted, or running (got '{initial_status}')."
                    ));
                }
            }
            let actor = opt_nonempty(args, "actor").unwrap_or(&caller.actor_label);
            let mut payload = json!({ "title": title });
            copy_present_fields(
                args,
                &mut payload,
                &[
                    "project_id",
                    "area_id",
                    "milestone_id",
                    "priority",
                    "status",
                    "assignee_id",
                    "assignee_kind",
                    "assignee_person_id",
                    "verifier_id",
                    "description",
                    "spec_url",
                    "spec_path",
                    "issue_url",
                    "issue_number",
                    "acceptance_criteria",
                    "depends_on",
                    "start_at",
                    "due_at",
                ],
            );
            if let Err(e) = set_validated_url(args, &mut payload, "spec_url") {
                return tool_result_err(e);
            }
            if let Err(e) = set_validated_url(args, &mut payload, "issue_url") {
                return tool_result_err(e);
            }
            if let Err(msg) = crate::server::limits::validate_json_str_size(
                &payload,
                "description",
                "task description",
                crate::server::limits::MAX_TASK_DESCRIPTION_BYTES,
            ) {
                return tool_result_err(msg);
            }

            let mut created = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                let pid = match infer_project_id(&conn, opt_nonempty(args, "project_id")) {
                    Ok(pid) => pid,
                    Err(e) => return tool_result_err(e),
                };
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("project_id".to_string(), json!(pid.clone()));
                    obj.insert("created_by".to_string(), json!(actor));
                }
                let has_area = payload
                    .get("area_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                if !has_area {
                    let areas = match db::list_areas(&conn, Some(&pid)) {
                        Ok(a) => a,
                        Err(e) => return tool_result_err(e.to_string()),
                    };
                    let Some(first_area) = areas.first() else {
                        return tool_result_err(format!(
                            "area_id is required because project '{pid}' has no areas."
                        ));
                    };
                    let Some(area_id) = first_area.get("area_id").and_then(Value::as_str) else {
                        return tool_result_err(format!(
                            "area_id is required because project '{pid}' has no usable areas."
                        ));
                    };
                    if let Some(obj) = payload.as_object_mut() {
                        obj.insert("area_id".to_string(), json!(area_id));
                    }
                }
                match db::create_task(&conn, &payload) {
                    Ok(c) => c,
                    Err(e) => return tool_result_err(e.to_string()),
                }
            };
            state.publish(
                "team_update",
                Some(json!({
                    "task_id": created.get("task_id").cloned().unwrap_or(Value::Null),
                    "via": "mcp",
                    "action": "create_task",
                })),
            );
            let mut warnings = Vec::new();
            if opt_nonempty(args, "description").is_none() {
                warnings.push("Task description is empty; add context so humans can review the task without guesswork.");
            }
            if title.chars().count() > 80 {
                warnings.push("Task title is longer than 80 chars; keep the title concise and move details into description or log_task_entry.");
            }
            attach_data_quality_warnings(&mut created, warnings);
            tool_result_ok(created)
        }
        "update_task" => {
            let Some(task_id) = opt_nonempty(args, "task_id") else {
                return tool_result_err("task_id is required.");
            };
            let actor = opt_nonempty(args, "actor").unwrap_or(&caller.actor_label);
            let mut payload = json!({});
            copy_present_fields(
                args,
                &mut payload,
                &[
                    "title",
                    "description",
                    "spec_url",
                    "spec_path",
                    "issue_url",
                    "issue_number",
                    "acceptance_criteria",
                    "priority",
                    "assignee_id",
                    "assignee_kind",
                    "assignee_person_id",
                    "area_id",
                    "milestone_id",
                    "start_at",
                    "due_at",
                    "expected_version",
                ],
            );
            if let Err(e) = set_validated_url(args, &mut payload, "spec_url") {
                return tool_result_err(e);
            }
            if let Err(e) = set_validated_url(args, &mut payload, "issue_url") {
                return tool_result_err(e);
            }
            if let Err(msg) = crate::server::limits::validate_json_str_size(
                &payload,
                "description",
                "task description",
                crate::server::limits::MAX_TASK_DESCRIPTION_BYTES,
            ) {
                return tool_result_err(msg);
            }

            let touches_assignee = ["assignee_id", "assignee_kind", "assignee_person_id"]
                .iter()
                .any(|k| args.get(*k).is_some());
            let mut updated = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                if touches_assignee {
                    let existing = match db::get_task(&conn, task_id) {
                        Ok(Some(t)) => t,
                        Ok(None) => return tool_result_err(format!("Task not found: {task_id}")),
                        Err(e) => return tool_result_err(e.to_string()),
                    };
                    let status = existing
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let created_by = existing
                        .get("created_by")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    // Use authenticated caller identity only; never trust args.actor for authz.
                    let caller_id = caller
                        .device_host_id
                        .as_deref()
                        .unwrap_or(caller.actor_label.as_str())
                        .trim();
                    let is_identified_caller = (caller.device_host_id.is_some() || caller.is_human)
                        && !caller_id.is_empty()
                        && !caller_id.eq_ignore_ascii_case("unknown")
                        && caller_id != "mcp-local";
                    let creator_matches = is_identified_caller && created_by == Some(caller_id);
                    let is_unstarted = matches!(status, "queued" | "requeued");
                    if !is_unstarted || !creator_matches {
                        let msg = if !is_unstarted {
                            format!(
                                "Conflict: task {task_id} is already {status}; agents cannot change or clear its assignee via MCP update_task. 다른 할일은 next_task로 받으세요."
                            )
                        } else {
                            format!(
                                "Conflict: only the task creator can change or clear the assignee of unstarted task {task_id} via MCP update_task. 다른 할일은 next_task로 받으세요."
                            )
                        };
                        return tool_result_err(msg);
                    }
                }
                match db::update_task(&conn, task_id, &payload, actor) {
                    Ok(u) => u,
                    Err(e) => return tool_result_err(e.to_string()),
                }
            };
            state.publish(
                "team_update",
                Some(json!({
                    "task_id": task_id,
                    "via": "mcp",
                    "action": "update_task",
                })),
            );
            if updated
                .get("title")
                .and_then(Value::as_str)
                .map(|t| t.chars().count() > 80)
                .unwrap_or(false)
            {
                attach_data_quality_warnings(
                    &mut updated,
                    vec!["Task title is longer than 80 chars; keep the title concise and use log_task_entry for progress updates."],
                );
            }
            tool_result_ok(updated)
        }
        "log_task_entry" => {
            let Some(task_id) = opt_nonempty(args, "task_id") else {
                return tool_result_err("task_id is required.");
            };
            let Some(body) = opt_nonempty(args, "body") else {
                return tool_result_err("body is required.");
            };
            if let Err(msg) = crate::server::limits::validate_byte_size(
                "comment body",
                body.len(),
                crate::server::limits::MAX_COMMENT_BODY_BYTES,
            ) {
                return tool_result_err(msg);
            }
            let entry_kind = opt_nonempty(args, "entry_kind").unwrap_or("worklog");
            if !matches!(entry_kind, "worklog" | "comment" | "blocker" | "decision") {
                return tool_result_err(format!(
                    "Invalid entry_kind: {entry_kind} (allowed: worklog|comment|blocker|decision)"
                ));
            }
            let mentions = match optional_string_array_arg(args, "mentions") {
                Ok(v) => v,
                Err(e) => return tool_result_err(e),
            };
            let evidence_ref = match optional_string_arg(args, "evidence_ref") {
                Ok(v) => v.map(str::trim).filter(|s| !s.is_empty()),
                Err(e) => return tool_result_err(e),
            };
            let author = opt_nonempty(args, "author").unwrap_or(&caller.actor_label);

            let entry = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                match db::add_task_comment(
                    &conn,
                    task_id,
                    author,
                    body,
                    mentions.as_deref(),
                    evidence_ref,
                    Some(entry_kind),
                ) {
                    Ok(c) => c,
                    Err(e) => return tool_result_err(e.to_string()),
                }
            };
            state.publish(
                "team_update",
                Some(json!({
                    "task_id": task_id,
                    "via": "mcp",
                    "action": "log_task_entry",
                    "entry_kind": entry_kind,
                })),
            );
            tool_result_ok(entry)
        }
        "get_task_timeline" => {
            let Some(task_id) = opt_nonempty(args, "task_id") else {
                return tool_result_err("task_id is required.");
            };
            let entry_kind = opt_nonempty(args, "entry_kind").unwrap_or("all");
            if !matches!(
                entry_kind,
                "all" | "worklog" | "comment" | "blocker" | "decision" | "audit" | "evidence"
            ) {
                return tool_result_err(format!(
                    "Invalid entry_kind: {entry_kind} (allowed: all|worklog|comment|blocker|decision|audit|evidence)"
                ));
            }
            let limit = match optional_integer_arg(args, "limit") {
                Ok(v) => v
                    .map(|n| n.clamp(1, crate::server::limits::MAX_TIMELINE_LIMIT as i64) as usize)
                    .unwrap_or(crate::server::limits::DEFAULT_TIMELINE_LIMIT),
                Err(e) => return tool_result_err(e),
            };
            let offset = match optional_integer_arg(args, "offset") {
                Ok(Some(n)) if n < 0 => {
                    return tool_result_err("offset must be a non-negative integer.");
                }
                Ok(v) => v.map(|n| n as usize),
                Err(e) => return tool_result_err(e),
            };

            let entries = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                let mut rows = match db::get_task_timeline(&conn, task_id) {
                    Ok(e) => e,
                    Err(e) => return tool_result_err(e.to_string()),
                };
                rework::enrich_timeline_entries(&conn, &state.evidence_dir, task_id, &mut rows);
                rows
            };
            let entries: Vec<Value> = entries
                .into_iter()
                .filter(|entry| {
                    entry_kind == "all"
                        || entry.get("type").and_then(Value::as_str) == Some(entry_kind)
                })
                .collect();
            let page = match offset {
                Some(off) => crate::server::limits::paginate_vec(entries, limit, off),
                None => crate::server::limits::paginate_tail(entries, limit),
            };
            let count = page.items.len();
            tool_result_ok(json!({
                "task_id": task_id,
                "entries": page.items,
                "count": count,
                "total": page.total,
                "limit": page.limit,
                "offset": page.offset,
                "has_more": page.has_more,
            }))
        }
        "list_area_commits" => {
            let project_id = opt_nonempty(args, "project_id");
            let area_id_filter = opt_nonempty(args, "area_id");
            let limit = match optional_integer_arg(args, "limit") {
                Ok(v) => v.unwrap_or(10).clamp(1, 30) as usize,
                Err(e) => return tool_result_err(e),
            };

            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let areas = match db::list_areas(&conn, project_id) {
                Ok(a) => a,
                Err(e) => return tool_result_err(e.to_string()),
            };
            let areas: Vec<Value> = match area_id_filter {
                Some(aid) => {
                    let found = areas.into_iter().find(|area| {
                        area.get("area_id").and_then(Value::as_str) == Some(aid)
                    });
                    match found {
                        Some(area) => vec![area],
                        None => return tool_result_err(format!("Area not found: {aid}")),
                    }
                }
                None => areas,
            };

            let mut out = Vec::new();
            for area in areas {
                let area_id = area
                    .get("area_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let pid = area
                    .get("project_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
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
                if commits.is_empty() {
                    let local_path = db::get_project(&conn, &pid)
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
                            crate::github_sync::local_git_recent_commits(&local_path, &branch)
                        {
                            if !fetched.is_empty() {
                                let _ = db::update_area_git_context(
                                    &conn,
                                    &area_id,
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
                commits.truncate(limit);
                out.push(json!({
                    "area_id": area.get("area_id").cloned().unwrap_or(Value::Null),
                    "project_id": area.get("project_id").cloned().unwrap_or(Value::Null),
                    "name": area.get("name").cloned().unwrap_or(Value::Null),
                    "branch": area.get("branch").cloned().unwrap_or(Value::Null),
                    "approved_by": area.get("approved_by").cloned().unwrap_or(Value::Null),
                    "pr_number": area.get("pr_number").cloned().unwrap_or(Value::Null),
                    "pr_title": area.get("pr_title").cloned().unwrap_or(Value::Null),
                    "pr_summary": area.get("pr_summary").cloned().unwrap_or(Value::Null),
                    "pr_additions": area.get("pr_additions").cloned().unwrap_or(Value::Null),
                    "pr_deletions": area.get("pr_deletions").cloned().unwrap_or(Value::Null),
                    "pr_changed_files": area.get("pr_changed_files").cloned().unwrap_or(Value::Null),
                    "pr_files": area.get("pr_files").cloned().unwrap_or(Value::Array(Vec::new())),
                    "ci_checks": area.get("ci_checks").cloned().unwrap_or(Value::Array(Vec::new())),
                    "commits": commits,
                }));
            }
            let count = out.len();
            tool_result_ok(json!({ "areas": out, "count": count }))
        }
        "update_project" => {
            if !caller.is_human
                && PROJECT_ADMIN_FIELDS
                    .iter()
                    .any(|field| args.get(field).is_some())
            {
                return tool_result_err("Machine device tokens may only update project description/structured summary fields (overview, work, submission_id, deploy_note, team) and deploy_url; administrative project settings require a human owner.");
            }

            let structured_present = PROJECT_STRUCTURED_FIELDS
                .iter()
                .any(|(key, _)| args.get(key).is_some());
            let human_setting_present = PROJECT_ADMIN_FIELDS
                .iter()
                .any(|field| args.get(field).is_some());
            if args.get("description").is_none()
                && !structured_present
                && args.get("deploy_url").is_none()
                && !human_setting_present
            {
                return tool_result_err(
                    "At least one update field is required: description, overview, work, submission_id, deploy_note, team, deploy_url, or a human-allowed project setting.",
                );
            }

            let deploy_url = match validated_project_deploy_url(args) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e),
            };

            let (updated, pid) = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                let pid = match infer_project_id(&conn, opt_nonempty(args, "project_id")) {
                    Ok(pid) => pid,
                    Err(e) => return tool_result_err(e),
                };
                let existing = match db::get_project(&conn, &pid) {
                    Ok(Some(project)) => project,
                    Ok(None) => return tool_result_err(format!("Project not found: {pid}")),
                    Err(e) => return tool_result_err(e.to_string()),
                };
                let existing_description = existing
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("");

                let mut payload = json!({});
                copy_present_fields(args, &mut payload, PROJECT_ADMIN_FIELDS);
                match merge_project_description(existing_description, args) {
                    Ok(Some(description)) => {
                        if let Some(obj) = payload.as_object_mut() {
                            obj.insert("description".to_string(), json!(description));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => return tool_result_err(e),
                }
                if let Some(url) = deploy_url {
                    if let Some(obj) = payload.as_object_mut() {
                        obj.insert("deploy_url".to_string(), json!(url));
                    }
                }
                if payload
                    .as_object()
                    .map(|obj| obj.is_empty())
                    .unwrap_or(true)
                {
                    return tool_result_err("No project update fields were supplied.");
                }

                if !caller.is_human {
                    let merged_description = payload
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or(existing_description);
                    if extract_project_status_tags(existing_description)
                        != extract_project_status_tags(merged_description)
                    {
                        return tool_result_err("Machine device tokens may not add, modify, or remove [상태] in project description; changing project status requires a human owner.");
                    }
                }

                let mut updated = match db::update_project(&conn, &pid, &payload) {
                    Ok(u) => u,
                    Err(e) => return tool_result_err(e.to_string()),
                };
                let saved_description = updated
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let warnings = project_description_data_quality_warnings(&saved_description);
                if let Some(obj) = updated.as_object_mut() {
                    obj.insert("data_quality_warnings".to_string(), json!(warnings));
                }
                (updated, pid)
            };

            state.publish(
                "project_updated",
                Some(json!({
                    "project_id": pid,
                    "via": "mcp",
                })),
            );
            tool_result_ok(updated)
        }
        "update_area" => {
            let explicit_area_id = opt_nonempty(args, "area_id");
            let area_name = opt_nonempty(args, "area_name");
            if explicit_area_id.is_none() && area_name.is_none() {
                return tool_result_err("area_id or area_name is required.");
            }
            if !caller.is_human
                && (args.get("scope_globs").is_some() || args.get("owner_host_id").is_some())
            {
                return tool_result_err("Machine device tokens may only update area description; changing scope_globs or owner_host_id requires a human owner.");
            }
            let mut payload = json!({});
            copy_present_fields(
                args,
                &mut payload,
                &["description", "scope_globs", "owner_host_id"],
            );

            let (updated, resolved_area_id) = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                let resolved_area_id = match explicit_area_id {
                    Some(aid) => aid.to_string(),
                    None => {
                        let name = area_name.unwrap_or("");
                        let project_filter = opt_nonempty(args, "project_id");
                        let areas = match db::list_areas(&conn, project_filter) {
                            Ok(a) => a,
                            Err(e) => return tool_result_err(e.to_string()),
                        };
                        let matches: Vec<&Value> = areas
                            .iter()
                            .filter(|area| {
                                area.get("name").and_then(Value::as_str) == Some(name)
                            })
                            .collect();
                        match matches.len() {
                            0 => {
                                return tool_result_err(format!(
                                    "Area not found by name: {name}"
                                ))
                            }
                            1 => matches[0]
                                .get("area_id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            _ => {
                                return tool_result_err(format!(
                                    "Area name '{name}' is ambiguous; provide project_id or area_id."
                                ))
                            }
                        }
                    }
                };
                let updated = match db::update_area(&conn, &resolved_area_id, &payload) {
                    Ok(u) => u,
                    Err(e) => return tool_result_err(e.to_string()),
                };
                (updated, resolved_area_id)
            };

            state.publish(
                "area_updated",
                Some(json!({
                    "area_id": resolved_area_id,
                    "via": "mcp",
                })),
            );
            tool_result_ok(updated)
        }
        "list_project_members" => {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let pid = match infer_project_id(&conn, opt_nonempty(args, "project_id")) {
                Ok(pid) => pid,
                Err(e) => return tool_result_err(e),
            };
            let explicit = match db::list_project_members(&conn, &pid) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e.to_string()),
            };
            let participants = match db::list_project_participants(&conn, Some(&pid)) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e.to_string()),
            };
            let count = participants.len();
            tool_result_ok(json!({
                "project_id": pid,
                "explicit_members": explicit,
                "participants": participants,
                "count": count,
            }))
        }
        "assign_project_member" => {
            let Some(peer_id) = opt_nonempty(args, "peer_id") else {
                return tool_result_err("peer_id is required.");
            };
            let project_role = match optional_string_arg(args, "project_role") {
                Ok(v) => v.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("contributor"),
                Err(e) => return tool_result_err(e),
            };
            let owned_area_ids = match optional_string_array_arg(args, "owned_area_ids") {
                Ok(v) => v.unwrap_or_default(),
                Err(e) => return tool_result_err(e),
            };
            let notes = match optional_string_arg(args, "notes") {
                Ok(v) => v.map(str::trim).unwrap_or(""),
                Err(e) => return tool_result_err(e),
            };
            let remove = match args.get("remove") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return tool_result_err("remove must be a boolean."),
            };

            let (result, pid) = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                let pid = match infer_project_id(&conn, opt_nonempty(args, "project_id")) {
                    Ok(pid) => pid,
                    Err(e) => return tool_result_err(e),
                };
                if let Some(auth_host) = caller.device_host_id.as_deref() {
                    if !caller.is_human && state.auth.mode.is_enabled() {
                        let target_host: Option<String> = match conn
                            .query_row(
                                "SELECT host_id FROM members WHERE peer_id = ?1",
                                params![peer_id],
                                |row| row.get(0),
                            )
                            .optional()
                        {
                            Ok(host) => host,
                            Err(e) => {
                                return tool_result_err(format!(
                                    "Failed to look up project roster peer host: {e}"
                                ))
                            }
                        };
                        if target_host
                            .as_deref()
                            .map(|host| host != auth_host)
                            .unwrap_or(false)
                        {
                            return tool_result_err(
                                "Device tokens may only manage project roster entries for their own host.",
                            );
                        }
                    }
                }
                if !remove && caller.device_host_id.as_deref() == Some(peer_id) {
                    // Tokens issued before agents joined the roster get their member here.
                    if let Err(e) = claim::ensure_device_member(&conn, peer_id) {
                        return tool_result_err(e.to_string());
                    }
                }
                let result = if remove {
                    match db::delete_project_member(&conn, &pid, peer_id) {
                        Ok(r) => r,
                        Err(e) => return tool_result_err(e.to_string()),
                    }
                } else {
                    match db::upsert_project_member(
                        &conn,
                        &pid,
                        peer_id,
                        project_role,
                        &owned_area_ids,
                        notes,
                    ) {
                        Ok(r) => r,
                        Err(e) => return tool_result_err(e.to_string()),
                    }
                };
                (result, pid)
            };
            state.publish(
                "team_update",
                Some(json!({
                    "project_id": pid,
                    "peer_id": peer_id,
                    "via": "mcp",
                    "action": if remove { "remove_project_member" } else { "assign_project_member" },
                })),
            );
            tool_result_ok(result)
        }
        "gateway_list_connections" => {
            // Public shapes only: list_mcp_connections NEVER carries secret
            // material (just `has_secret`), so this response is zero-secret.
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let connections = match db::list_mcp_connections(&conn) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e.to_string()),
            };
            let enabled: Vec<Value> = connections
                .into_iter()
                .filter(|c| c.get("enabled").and_then(Value::as_bool).unwrap_or(false))
                .collect();
            let acl_rules = match db::list_mcp_acl_rules(&conn, None) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e.to_string()),
            };
            tool_result_ok(json!({
                "connections": enabled,
                "acl_rules": acl_rules,
                "policy": {
                    "default": "deny",
                    "deny_wins_over_allow": true,
                    "tier_precedence": ["(project_id, scope_id)", "(project_id, \"*\")", "(\"*\", \"*\")"],
                    "require_approval_patterns": mcp_gateway::DESTRUCTIVE_TOOL_PREFIXES,
                    "secrets": "encrypted_at_rest_never_exposed",
                },
            }))
        }
        "gateway_call_tool" => {
            let Some(connection) = opt_nonempty(args, "connection") else {
                return tool_result_err("connection is required (conn_id or name).");
            };
            let Some(tool_name) = opt_nonempty(args, "tool_name") else {
                return tool_result_err("tool_name is required.");
            };
            let arguments = match args.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v @ Value::Object(_)) => v.clone(),
                Some(_) => {
                    return tool_result_err("arguments must be a JSON object.");
                }
            };
            let project_id = opt_nonempty(args, "project_id").unwrap_or("*");
            // 3-tier scope: an explicit thread_id (or area_id) scopes the ACL;
            // otherwise the wildcard "*" tier applies.
            let scope_id = opt_nonempty(args, "thread_id")
                .or_else(|| opt_nonempty(args, "area_id"))
                .unwrap_or("*");

            // Resolve connection + evaluate ACL under the DB lock.
            let (raw_conn, decision) = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                let conn_id = match db::find_mcp_connection_id(&conn, Some(connection), connection)
                {
                    Ok(Some(cid)) => cid,
                    Ok(None) => {
                        return tool_result_err(format!(
                            "Unknown MCP gateway connection: {connection}"
                        ))
                    }
                    Err(e) => return tool_result_err(e.to_string()),
                };
                let raw = match db::get_mcp_connection_raw(&conn, &conn_id) {
                    Ok(Some(v)) => v,
                    Ok(None) => {
                        return tool_result_err(format!(
                            "Unknown MCP gateway connection: {connection}"
                        ))
                    }
                    Err(e) => return tool_result_err(e.to_string()),
                };
                if !raw
                    .get("enabled")
                    .and_then(Value::as_i64)
                    .map(|v| v != 0)
                    .unwrap_or(false)
                {
                    return tool_result_err(format!(
                        "MCP gateway connection is disabled: {connection}"
                    ));
                }
                let rules = match db::list_mcp_acl_rules(&conn, Some(&conn_id)) {
                    Ok(v) => v,
                    Err(e) => return tool_result_err(e.to_string()),
                };
                let decision =
                    mcp_gateway::evaluate_acl(&rules, project_id, scope_id, tool_name);
                (raw, decision)
            };

            let conn_id = raw_conn
                .get("conn_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let endpoint_url = raw_conn
                .get("endpoint_url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let auth_kind = raw_conn
                .get("auth_kind")
                .and_then(Value::as_str)
                .unwrap_or("none")
                .to_string();

            match decision {
                AclDecision::Deny { reason } => {
                    tool_result_err(format!(
                        "MCP gateway denied tool '{tool_name}' on '{conn_id}': {reason}"
                    ))
                }
                AclDecision::RequireApproval { reason } => {
                    // One-way tools never execute directly: open an approval
                    // gate proposal card on a thread instead.
                    let thread_id = match opt_nonempty(args, "thread_id") {
                        Some(existing) => existing.to_string(),
                        None => {
                            let mut create_obj = json!({
                                "title": format!("MCP 게이트웨이 승인: {tool_name}"),
                                "body": format!(
                                    "{reason}. 연결: {conn_id}, 도구: {tool_name}"
                                ),
                                "kind": "decision",
                                "severity": "warn",
                                "status": "needs_human",
                                "created_by": caller.actor_label,
                            });
                            if project_id != "*" {
                                create_obj["project_id"] = json!(project_id);
                            }
                            if let Some(area) = opt_nonempty(args, "area_id") {
                                create_obj["area_id"] = json!(area);
                            }
                            let created = {
                                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                                match db::create_thread(&conn, &create_obj) {
                                    Ok(c) => c,
                                    Err(e) => return tool_result_err(e.to_string()),
                                }
                            };
                            let tid = created
                                .get("thread_id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            state.publish(
                                "thread_created",
                                Some(json!({
                                    "thread_id": tid,
                                    "via": "mcp",
                                    "reason": "mcp_gateway_approval",
                                })),
                            );
                            tid
                        }
                    };

                    let payload = json!({
                        "questions": [{
                            "id": "approval",
                            "header": "MCP 승인",
                            "prompt": format!(
                                "'{tool_name}' 도구를 '{conn_id}' 연결로 실행할까요? 사유: {reason}"
                            ),
                            "multi_select": false,
                            "options": [
                                {"value": "approve", "label": "승인"},
                                {"value": "deny", "label": "거부"},
                            ],
                        }],
                        "approval": {
                            "kind": "mcp_tool_call",
                            "connection": conn_id,
                            "tool_name": tool_name,
                            "arguments": arguments,
                            "reason": reason,
                            "requested_by": caller.actor_label,
                        },
                    });
                    let payload_json = serde_json::to_string(&payload)
                        .unwrap_or_else(|_| "{\"questions\":[]}\"".to_string());
                    let interaction = {
                        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                        match db::create_thread_interaction(
                            &conn,
                            &thread_id,
                            None,
                            Some("approval_gate"),
                            &payload_json,
                            Some(&caller.actor_label),
                            db::INTERACTION_TIMEOUT_DEFAULT_SEC,
                        ) {
                            Ok(c) => c,
                            Err(e) => return tool_result_err(e.to_string()),
                        }
                    };
                    state.publish(
                        "interaction_created",
                        Some(json!({
                            "interaction_id": interaction
                                .get("interaction_id")
                                .cloned()
                                .unwrap_or(Value::Null),
                            "thread_id": thread_id,
                            "via": "mcp",
                            "reason": "mcp_gateway_approval",
                        })),
                    );
                    tool_result_ok(json!({
                        "status": "proposal_required",
                        "interaction_id": interaction
                            .get("interaction_id")
                            .cloned()
                            .unwrap_or(Value::Null),
                        "thread_id": thread_id,
                        "connection": conn_id,
                        "tool_name": tool_name,
                        "reason": reason,
                    }))
                }
                AclDecision::Allow => {
                    // Decrypt the secret with the conn_id AAD (never stored or
                    // logged in plaintext) and forward upstream.
                    let bearer = if auth_kind == "bearer" {
                        let ct = raw_conn
                            .get("secret_ciphertext")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let nonce = raw_conn
                            .get("secret_nonce")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if ct.is_empty() || nonce.is_empty() {
                            return tool_result_err(format!(
                                "MCP gateway connection '{conn_id}' has no stored secret to decrypt."
                            ));
                        }
                        match state.gateway_key.decrypt_secret(ct, nonce, &conn_id) {
                            Ok(secret) => Some(secret),
                            Err(e) => {
                                return tool_result_err(format!(
                                    "MCP gateway secret decryption failed for '{conn_id}': {e}"
                                ))
                            }
                        }
                    } else {
                        None
                    };
                    match mcp_gateway::forward_upstream_tool_call(
                        &endpoint_url,
                        tool_name,
                        &arguments,
                        bearer.as_deref(),
                    ) {
                        Ok(upstream) => tool_result_ok(json!({
                            "status": "forwarded",
                            "connection": conn_id,
                            "tool_name": tool_name,
                            "upstream": upstream,
                        })),
                        Err(e) => tool_result_err(format!(
                            "MCP gateway upstream call failed for '{conn_id}': {e}"
                        )),
                    }
                }
            }
        }
        other => tool_result_err(format!("Unknown tool: {other}")),
    }
}
