//! Embedded Streamable HTTP MCP server (`POST /mcp`, JSON-RPC 2.0) and
//! zero-install agent onboarding snippet generator (`POST /api/devices/mcp-token`).

use crate::broker_client;
use crate::http_proto::{HttpRequest, HttpResponse};
use crate::mcp_gateway::{self, AclDecision};
use crate::server::ServerState;
use rand::RngCore;
use rusqlite::params;
use serde_json::{json, Value};
use std::thread;
use teamd_core::{db, evidence, state_machine};

pub const MCP_PROTOCOL_DEFAULT: &str = "2025-03-26";
pub const MCP_PROTOCOL_COMPAT: &str = "2024-11-05";

pub const MCP_TOOL_NAMES: &[&str] = &[
    "team_overview",
    "list_tasks",
    "next_task",
    "claim_task",
    "heartbeat",
    "submit_evidence",
    "open_decision",
    "check_decisions",
    "ask_user_question",
    "gateway_list_connections",
    "gateway_call_tool",
];

struct McpCaller {
    device_host_id: Option<String>,
    raw_device_token: Option<String>,
    actor_label: String,
    is_human: bool,
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

fn jsonrpc_ok(id: Value, result: Value, session_id: &str) -> HttpResponse {
    HttpResponse::json(
        200,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }),
    )
    .with_header("Mcp-Session-Id", session_id)
}

fn jsonrpc_error(
    http_status: u16,
    id: Value,
    code: i64,
    message: impl Into<String>,
    session_id: Option<&str>,
) -> HttpResponse {
    let mut resp = HttpResponse::json(
        http_status,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message.into(),
            }
        }),
    );
    if let Some(sid) = session_id {
        resp = resp.with_header("Mcp-Session-Id", sid);
    }
    resp
}

fn tool_result_ok(val: Value) -> Value {
    let text = serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": val,
        "isError": false,
    })
}

fn tool_result_err(msg: impl Into<String>) -> Value {
    let text = msg.into();
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": true,
    })
}

fn extract_device_token<'a>(req: &'a HttpRequest) -> Option<&'a str> {
    if let Some(tok) = req.bearer_token() {
        let trimmed = tok.trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    if let Some(tok) = req.header("x-device-token") {
        let trimmed = tok.trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    None
}

fn sanitize_session_id(req: &HttpRequest) -> String {
    if let Some(raw) = req.header("mcp-session-id") {
        let s = raw.trim();
        if !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return s.to_string();
        }
    }
    format!("mcp-{}", random_hex(8))
}

/// Strictly validate `teamd_url` so generated MCP config snippets can never
/// suffer shell, TOML, or JSON injection.
pub fn validate_mcp_teamd_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 256 {
        return Err("teamd_url must be a non-empty http(s) URL (<= 256 chars).".to_string());
    }
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .ok_or_else(|| "teamd_url must start with http:// or https://.".to_string())?;
    if rest.is_empty() || rest.starts_with('/') {
        return Err("teamd_url must contain a valid host.".to_string());
    }
    if !trimmed.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b':' | b'/' | b'.' | b'-' | b'_' | b'~' | b'[' | b']')
    }) {
        return Err("teamd_url contains disallowed characters.".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn derive_mcp_host_id(
    explicit: Option<&str>,
    display_name: Option<&str>,
) -> Result<String, String> {
    if let Some(raw) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        if raw.len() > 64
            || !raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err("host_id must be 1..=64 ASCII [A-Za-z0-9._-] characters.".to_string());
        }
        return Ok(raw.to_string());
    }
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in display_name.unwrap_or("agent").chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !slug.is_empty() && !last_dash {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= 24 {
            break;
        }
    }
    let slug = slug.trim_matches('-');
    let base = if slug.is_empty() { "agent" } else { slug };
    Ok(format!("mcp-{base}-{}", random_hex(2)))
}

pub fn build_mcp_snippets(mcp_url: &str, token: &str) -> Value {
    let claude_code = format!(
        "claude mcp add --transport http peers-team \"{mcp_url}\" --header \"Authorization: Bearer {token}\""
    );
    let codex_toml = format!(
        "[mcp_servers.peers-team]\nurl = \"{mcp_url}\"\nhttp_headers = {{ Authorization = \"Bearer {token}\" }}"
    );
    let generic_json = serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "peers-team": {
                "url": mcp_url,
                "headers": {
                    "Authorization": format!("Bearer {token}")
                }
            }
        }
    }))
    .unwrap_or_default();
    let curl_probe = format!(
        "curl -fsSL -X POST \"{mcp_url}\" -H \"Content-Type: application/json\" -H \"Authorization: Bearer {token}\" -d '{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"{MCP_PROTOCOL_DEFAULT}\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"probe\",\"version\":\"1.0\"}}}}}}'"
    );
    json!({
        "claude_code": claude_code,
        "codex_toml": codex_toml,
        "generic_json": generic_json,
        "curl_probe": curl_probe,
    })
}

/// Handle `POST /api/devices/mcp-token` (human-authenticated endpoint that
/// issues or rotates a device Bearer token and returns zero-install MCP snippets).
pub(crate) fn handle_issue_mcp_token(
    req: &HttpRequest,
    body: &Value,
    default_origin: &str,
    state: &ServerState,
) -> HttpResponse {
    let raw_url = body
        .get("teamd_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_origin);
    let base_url = match validate_mcp_teamd_url(raw_url) {
        Ok(u) => u,
        Err(e) => return HttpResponse::json(400, json!({"error": e})),
    };

    let explicit_host = body
        .get("host_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let display_name_raw = body
        .get("display_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let host_id = match derive_mcp_host_id(explicit_host, display_name_raw) {
        Ok(h) => h,
        Err(e) => return HttpResponse::json(400, json!({"error": e})),
    };
    let display_name = display_name_raw.unwrap_or(&host_id).to_string();

    let (token, final_display_name) = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let create_payload = json!({
            "host_id": host_id,
            "display_name": display_name,
        });
        match db::create_device(&conn, &create_payload) {
            Ok(created) => {
                let tok = created
                    .get("token")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let dn = created
                    .get("display_name")
                    .and_then(Value::as_str)
                    .unwrap_or(&display_name)
                    .to_string();
                (tok, dn)
            }
            Err(db::DbError::Conflict(_)) if explicit_host.is_some() => {
                match db::rotate_device_token(&conn, &host_id) {
                    Ok(rot) => {
                        let tok = rot
                            .get("token")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        (tok, display_name.clone())
                    }
                    Err(e) => {
                        return HttpResponse::json(400, json!({"error": e.to_string()}));
                    }
                }
            }
            Err(e) => {
                let status = match e {
                    db::DbError::Conflict(_) => 409,
                    db::DbError::NotFound(_) => 404,
                    db::DbError::Validation(_) => 400,
                    db::DbError::Sqlite(_) => 500,
                };
                return HttpResponse::json(status, json!({"error": e.to_string()}));
            }
        }
    };

    if token.is_empty() {
        return HttpResponse::json(500, json!({"error": "Failed to issue MCP device token."}));
    }

    let mcp_url = format!("{base_url}/mcp");
    let snippets = build_mcp_snippets(&mcp_url, &token);

    state.publish(
        "device_created",
        Some(json!({
            "host_id": host_id,
            "mode": "mcp",
            "origin": req.header("host").unwrap_or(""),
        })),
    );

    HttpResponse::json(
        201,
        json!({
            "host_id": host_id,
            "display_name": final_display_name,
            "token": token,
            "mcp_url": mcp_url,
            "snippets": snippets,
            "tools": MCP_TOOL_NAMES,
        }),
    )
}

fn authenticate_mcp_caller(
    req: &HttpRequest,
    state: &ServerState,
    owner_actor: Option<&str>,
) -> Result<McpCaller, HttpResponse> {
    if let Some(raw_tok) = extract_device_token(req) {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        match evidence::authenticate_device_token(&conn, raw_tok) {
            Ok(Some(dev)) => {
                let host_id = dev
                    .get("host_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let ts = db::now_ms();
                let _ = conn.execute(
                    "UPDATE devices SET last_seen_at = ?1, status = 'active' WHERE host_id = ?2",
                    params![ts, host_id],
                );
                return Ok(McpCaller {
                    actor_label: host_id.clone(),
                    device_host_id: Some(host_id),
                    raw_device_token: Some(raw_tok.to_string()),
                    is_human: false,
                });
            }
            Ok(None) => {
                if let Some(owner) = owner_actor {
                    return Ok(McpCaller {
                        device_host_id: None,
                        raw_device_token: None,
                        actor_label: owner.to_string(),
                        is_human: true,
                    });
                }
                return Err(jsonrpc_error(
                    401,
                    Value::Null,
                    -32001,
                    "Invalid or revoked MCP device Bearer token.",
                    None,
                ));
            }
            Err(e) => {
                return Err(jsonrpc_error(
                    500,
                    Value::Null,
                    -32603,
                    format!("Auth error: {e}"),
                    None,
                ));
            }
        }
    }

    if let Some(owner) = owner_actor {
        return Ok(McpCaller {
            device_host_id: None,
            raw_device_token: None,
            actor_label: owner.to_string(),
            is_human: true,
        });
    }

    if state.auth.mode.is_enabled() {
        if let Some(human) = state.auth.authenticate_human(req) {
            return Ok(McpCaller {
                device_host_id: None,
                raw_device_token: None,
                actor_label: human.user,
                is_human: true,
            });
        }
        return Err(jsonrpc_error(
            401,
            Value::Null,
            -32001,
            "Authorization required: supply Bearer device token or authenticated session.",
            None,
        ));
    }

    Ok(McpCaller {
        device_host_id: None,
        raw_device_token: None,
        actor_label: "mcp-local".to_string(),
        is_human: false,
    })
}

/// Handle `GET /mcp`, `DELETE /mcp`, and `POST /mcp` (Streamable HTTP MCP).
pub(crate) fn handle_mcp_request(
    req: &HttpRequest,
    state: &ServerState,
    owner_actor: Option<&str>,
) -> HttpResponse {
    match req.method.as_str() {
        "GET" => HttpResponse::json(
            405,
            json!({
                "error": "Use POST /mcp with JSON-RPC 2.0 body (Streamable HTTP MCP).",
            }),
        )
        .with_header("Allow", "POST, DELETE, OPTIONS"),
        "DELETE" => {
            if let Err(resp) = authenticate_mcp_caller(req, state, owner_actor) {
                return resp;
            }
            HttpResponse::empty(204)
        }
        "POST" => handle_mcp_post(req, state, owner_actor),
        _ => HttpResponse::json(405, json!({"error": "Method not allowed"}))
            .with_header("Allow", "POST, DELETE, OPTIONS"),
    }
}

fn handle_mcp_post(
    req: &HttpRequest,
    state: &ServerState,
    owner_actor: Option<&str>,
) -> HttpResponse {
    let caller = match authenticate_mcp_caller(req, state, owner_actor) {
        Ok(c) => c,
        Err(resp) => return resp,
    };

    let session_id = sanitize_session_id(req);

    let payload: Value = match serde_json::from_slice(&req.body) {
        Ok(v) => v,
        Err(e) => {
            return jsonrpc_error(
                400,
                Value::Null,
                -32700,
                format!("Parse error: {e}"),
                Some(&session_id),
            );
        }
    };

    let Some(obj) = payload.as_object() else {
        return jsonrpc_error(
            400,
            Value::Null,
            -32600,
            "Invalid Request: JSON-RPC payload must be an object.",
            Some(&session_id),
        );
    };

    let jsonrpc_ver = obj.get("jsonrpc").and_then(Value::as_str).unwrap_or("");
    let method = obj.get("method").and_then(Value::as_str).unwrap_or("");
    let id_opt = obj.get("id").cloned();

    if jsonrpc_ver != "2.0" || method.is_empty() {
        return jsonrpc_error(
            400,
            id_opt.unwrap_or(Value::Null),
            -32600,
            "Invalid Request: jsonrpc='2.0' and non-empty method are required.",
            Some(&session_id),
        );
    }

    // Notifications (no `id`) receive 202 Accepted per Streamable HTTP MCP spec.
    let Some(id) = id_opt else {
        return HttpResponse::empty(202).with_header("Mcp-Session-Id", &session_id);
    };

    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "initialize" => {
            let requested_ver = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(MCP_PROTOCOL_DEFAULT);
            let negotiated = if requested_ver == MCP_PROTOCOL_COMPAT {
                MCP_PROTOCOL_COMPAT
            } else {
                MCP_PROTOCOL_DEFAULT
            };
            jsonrpc_ok(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "peers-team",
                        "version": teamd_core::VERSION,
                    },
                    "instructions": if compact_tools_enabled(req) { "peers-team MCP server. compact_tools=1 enables team_search_tools and team_call_tool meta-tools." } else { "peers-team zero-install MCP server. Call next_task to pick up actionable work & ADR rulings, claim_task to start/complete tasks, heartbeat to refresh leases, submit_evidence for 6-stage verification, and open_decision when human approval is required." },
                }),
                &session_id,
            )
        }
        "ping" => jsonrpc_ok(id, json!({}), &session_id),
        "tools/list" => jsonrpc_ok(id, json!({ "tools": if compact_tools_enabled(req) { meta_tool_definitions() } else { mcp_tool_definitions() } }), &session_id),
        "tools/call" => {
            let tool_name = params
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if tool_name.is_empty() {
                return jsonrpc_error(
                    200,
                    id,
                    -32602,
                    "Invalid params: tools/call requires non-empty 'name'.",
                    Some(&session_id),
                );
            }
            if tool_name == "team_search_tools" {
                let args = params.get("arguments");
                let query = args
                    .and_then(|a| a.get("query"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let include = args
                    .and_then(|a| a.get("include_schemas"))
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                return jsonrpc_ok(
                    id,
                    tool_result_ok(search_mcp_tools(query, include)),
                    &session_id,
                );
            }
            if tool_name == "team_call_tool" {
                let args = match params.get("arguments") {
                    None | Some(Value::Null) => json!({}),
                    Some(v @ Value::Object(_)) => v.clone(),
                    Some(_) => {
                        return jsonrpc_ok(
                            id,
                            tool_result_err("Invalid params: 'arguments' must be an object."),
                            &session_id,
                        );
                    }
                };
                let target = args.get("name").and_then(Value::as_str).unwrap_or("").trim();
                if target.is_empty() {
                    return jsonrpc_ok(
                        id,
                        tool_result_err("team_call_tool requires non-empty 'name'."),
                        &session_id,
                    );
                }
                if target == "team_call_tool" || target == "team_search_tools" {
                    return jsonrpc_ok(
                        id,
                        tool_result_err("Recursive meta-tool invocation is not allowed"),
                        &session_id,
                    );
                }
                if !MCP_TOOL_NAMES.contains(&target) {
                    return jsonrpc_ok(
                        id,
                        tool_result_err(format!(
                            "Unknown tool: {target}. Available tools: {}",
                            MCP_TOOL_NAMES.join(", ")
                        )),
                        &session_id,
                    );
                }
                let inner = match args.get("arguments") {
                    None | Some(Value::Null) => json!({}),
                    Some(v @ Value::Object(_)) => v.clone(),
                    Some(_) => {
                        return jsonrpc_ok(
                            id,
                            tool_result_err(
                                "Invalid params: team_call_tool 'arguments' must be an object.",
                            ),
                            &session_id,
                        );
                    }
                };
                return jsonrpc_ok(id, execute_tool(target, &inner, &caller, state), &session_id);
            }
            if !MCP_TOOL_NAMES.contains(&tool_name) {
                return jsonrpc_error(
                    200,
                    id,
                    -32602,
                    format!("Unknown tool: {tool_name}"),
                    Some(&session_id),
                );
            }
            let args = match params.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v @ Value::Object(_)) => v.clone(),
                Some(_) => {
                    return jsonrpc_error(
                        200,
                        id,
                        -32602,
                        "Invalid params: 'arguments' must be an object.",
                        Some(&session_id),
                    );
                }
            };
            let result = execute_tool(tool_name, &args, &caller, state);
            jsonrpc_ok(id, result, &session_id)
        }
        other => jsonrpc_error(
            200,
            id,
            -32601,
            format!("Method not found: {other}"),
            Some(&session_id),
        ),
    }
}

fn opt_nonempty<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn execute_tool(name: &str, args: &Value, caller: &McpCaller, state: &ServerState) -> Value {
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
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::list_tasks(&conn, pid, mid, st, area) {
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
            let actionable: Vec<Value> = all_tasks
                .into_iter()
                .filter(|t| {
                    matches!(
                        t.get("status").and_then(Value::as_str),
                        Some("queued" | "dispatched" | "accepted" | "running")
                    )
                })
                .collect();
            let inbox = db::list_inbox(&conn, pid).unwrap_or_default();
            let resolved_adrs: Vec<Value> = db::list_threads(&conn, pid, area, None, Some("resolved"))
                .unwrap_or_default()
                .into_iter()
                .take(10)
                .collect();
            tool_result_ok(json!({
                "caller": caller.actor_label,
                "actionable_tasks": actionable,
                "open_inbox": inbox,
                "recent_resolved_adrs": resolved_adrs,
            }))
        }
        "claim_task" => {
            let Some(task_id) = opt_nonempty(args, "task_id") else {
                return tool_result_err("task_id is required.");
            };
            let status = opt_nonempty(args, "status").unwrap_or("running");
            let actor = opt_nonempty(args, "actor").unwrap_or(&caller.actor_label);
            let close_reason = opt_nonempty(args, "close_reason");

            let updated = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                match db::transition_task(&conn, task_id, status, actor, close_reason, None, None) {
                    Ok(u) => u,
                    Err(e) => return tool_result_err(e.to_string()),
                }
            };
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
            // Prevent an authenticated device from spoofing another device's host_id.
            let host_id = match &caller.device_host_id {
                Some(auth_host) => auth_host.clone(),
                None => opt_nonempty(args, "host_id")
                    .unwrap_or(&caller.actor_label)
                    .to_string(),
            };
            let display_name = opt_nonempty(args, "display_name");
            let task_id = opt_nonempty(args, "task_id");
            let fork_id = opt_nonempty(args, "fork_id");
            let phase = opt_nonempty(args, "phase");
            let task_kind = opt_nonempty(args, "task_kind").unwrap_or("coding");

            let result = {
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
                    match state_machine::record_heartbeat(
                        &conn, tid, &host_id, &host_id, fork_id, phase, task_kind, None,
                    ) {
                        Ok(u) => json!({ "host_id": host_id, "last_seen_at": ts, "task": u }),
                        Err(e) => return tool_result_err(e.to_string()),
                    }
                } else {
                    json!({ "host_id": host_id, "status": "active", "last_seen_at": ts })
                }
            };

            state.publish(
                "heartbeat",
                Some(json!({
                    "host_id": host_id,
                    "task_id": task_id.unwrap_or(""),
                    "via": "mcp",
                })),
            );
            tool_result_ok(result)
        }
        "submit_evidence" => {
            let mut payload = args.clone();
            if let Some(obj) = payload.as_object_mut() {
                if !obj.contains_key("schema_version") {
                    obj.insert("schema_version".into(), json!(2));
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
            if let Some(pid) = opt_nonempty(args, "project_id") {
                create_obj["project_id"] = json!(pid);
            }
            if let Some(aid) = opt_nonempty(args, "area_id") {
                create_obj["area_id"] = json!(aid);
            }
            if let Some(tid) = opt_nonempty(args, "task_id") {
                create_obj["task_id"] = json!(tid);
            }

            let created = {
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
            tool_result_ok(created)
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
            let inbox = match db::list_inbox(&conn, pid) {
                Ok(v) => v,
                Err(e) => return tool_result_err(e.to_string()),
            };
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

fn compact_tools_enabled(req: &HttpRequest) -> bool {
    [
        req.query.get("compact_tools").map(String::as_str),
        req.header("x-mcp-compact-tools"),
    ]
    .into_iter()
    .flatten()
    .any(|v| {
        let trimmed = v.trim();
        trimmed.eq_ignore_ascii_case("1") || trimmed.eq_ignore_ascii_case("true")
    })
}

fn search_mcp_tools(query: &str, include_schemas: bool) -> Value {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let tools = mcp_tool_definitions()
        .as_array()
        .cloned()
        .unwrap_or_default();
    let matched: Vec<Value> = tools
        .into_iter()
        .filter(|t| {
            if tokens.is_empty() {
                return true;
            }
            let props = t["inputSchema"]["properties"]
                .as_object()
                .map(|p| p.keys().cloned().collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            let haystack = format!(
                "{} {} {}",
                t["name"].as_str().unwrap_or(""),
                t["description"].as_str().unwrap_or(""),
                props
            )
            .to_ascii_lowercase();
            tokens.iter().all(|tok| haystack.contains(tok))
        })
        .map(|mut t| {
            if !include_schemas {
                if let Some(obj) = t.as_object_mut() {
                    obj.remove("inputSchema");
                }
            }
            t
        })
        .collect();
    let count = matched.len();
    json!({
        "compact_mode": true,
        "total_tools": MCP_TOOL_NAMES.len(),
        "matched_count": count,
        "tools": matched,
    })
}

fn meta_tool_definitions() -> Value {
    json!([
        {
            "name": "team_search_tools",
            "description": "Search the teamd MCP tool catalog by keyword to discover tool names and input schemas.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional whitespace-separated keywords matching tool name, description, or parameter names. Empty returns all tools."
                    },
                    "include_schemas": {
                        "type": "boolean",
                        "description": "Include full JSON inputSchema for each matched tool (default true)."
                    }
                }
            }
        },
        {
            "name": "team_call_tool",
            "description": "Invoke an underlying peers-team MCP tool by name with a JSON arguments object.",
            "inputSchema": {
                "type": "object",
                "required": ["name"],
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Exact underlying tool name discovered via team_search_tools."
                    },
                    "arguments": {
                        "type": "object",
                        "description": "JSON arguments object forwarded to the underlying tool."
                    }
                }
            }
        }
    ])
}

/// `ask_user_question` tool definition parsed from a JSON literal (the nested
/// questions/options schema is too deep for the `json!` macro's recursion limit).
const ASK_USER_QUESTION_TOOL_JSON: &str = r#"{
    "name": "ask_user_question",
    "description": "Ask the human operator a structured question card (multiple-choice questions with optional free text) on a decision thread; auto-creates a needs_human thread when thread_id is omitted, pushes a proactive broker notification, and returns the interaction id for later answer pickup via check_decisions.",
    "inputSchema": {
        "type": "object",
        "required": ["questions"],
        "properties": {
            "thread_id": { "type": "string", "description": "Existing thread to attach the question card to." },
            "project_id": { "type": "string", "description": "Target project when auto-creating a thread." },
            "task_id": { "type": "string", "description": "Optional linked task." },
            "title": { "type": "string", "description": "Title for the auto-created thread." },
            "timeout_sec": { "type": "integer", "description": "Answer deadline in seconds (60..=604800, default 1800)." },
            "questions": {
                "type": "array",
                "minItems": 1,
                "maxItems": 10,
                "items": {
                    "type": "object",
                    "required": ["id", "header", "prompt", "options"],
                    "properties": {
                        "id": { "type": "string" },
                        "header": { "type": "string", "description": "Short header (<= 32 chars, recommended <= 12)." },
                        "prompt": { "type": "string", "description": "Question text (<= 2000 chars)." },
                        "multi_select": { "type": "boolean" },
                        "allow_free_text": { "type": "boolean" },
                        "options": {
                            "type": "array",
                            "minItems": 2,
                            "maxItems": 4,
                            "items": {
                                "type": "object",
                                "required": ["value", "label"],
                                "properties": {
                                    "value": { "type": "string" },
                                    "label": { "type": "string" },
                                    "description": { "type": "string" },
                                    "preview": { "type": "string", "description": "Optional preview content (<= 4096 bytes)." }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}"#;

fn mcp_tool_definitions() -> Value {
    let mut defs = json!([
        {
            "name": "team_overview",
            "description": "Fetch project/milestone KPI summary, repo TODO progress, and pending decision counts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "milestone_id": { "type": "string" }
                }
            }
        },
        {
            "name": "list_tasks",
            "description": "List tasks filtered by project, milestone, status, or area.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "milestone_id": { "type": "string" },
                    "status": { "type": "string" },
                    "area_id": { "type": "string" }
                }
            }
        },
        {
            "name": "next_task",
            "description": "Return actionable queued/dispatched/running tasks, open human inbox items, and recent resolved ADR decisions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "area_id": { "type": "string" },
                    "host_id": { "type": "string" }
                }
            }
        },
        {
            "name": "claim_task",
            "description": "Claim or transition a task status (running, verifying, blocked, done) and broadcast live console update.",
            "inputSchema": {
                "type": "object",
                "required": ["task_id"],
                "properties": {
                    "task_id": { "type": "string" },
                    "status": { "type": "string", "enum": ["queued", "dispatched", "accepted", "running", "verifying", "verified", "done", "blocked", "cancelled"] },
                    "actor": { "type": "string" },
                    "close_reason": { "type": "string" }
                }
            }
        },
        {
            "name": "heartbeat",
            "description": "Refresh agent/device online status and optional active task lease.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host_id": { "type": "string" },
                    "display_name": { "type": "string" },
                    "task_id": { "type": "string" },
                    "fork_id": { "type": "string" },
                    "phase": { "type": "string" },
                    "task_kind": { "type": "string" }
                }
            }
        },
        {
            "name": "submit_evidence",
            "description": "Submit structured verification evidence through peers-team's 6-stage validator (commit binding, cross-model family, merge_danger one-way risk auto-thread, telemetry).",
            "inputSchema": {
                "type": "object",
                "required": ["task_id", "fork_id", "target_head", "decision", "producer_model", "merge_danger"],
                "properties": {
                    "task_id": { "type": "string" },
                    "fork_id": { "type": "string" },
                    "target_head": { "type": "string" },
                    "decision": { "type": "string", "enum": ["pass", "rework", "fail", "human"] },
                    "producer_model": { "type": "string" },
                    "coder_model": { "type": "string" },
                    "reason": { "type": "string" },
                    "findings": { "type": "array" },
                    "checked_commands": { "type": "array" },
                    "artifacts": { "type": "array" },
                    "merge_danger": {
                        "type": "object",
                        "required": ["door", "blast_radius"],
                        "properties": {
                            "door": { "type": "string", "enum": ["two-way", "one-way"] },
                            "blast_radius": { "type": "string" }
                        }
                    },
                    "input_tokens": { "type": "integer" },
                    "output_tokens": { "type": "integer" },
                    "cost_usd": { "type": "number" },
                    "duration_ms": { "type": "integer" },
                    "idempotency_key": { "type": "string" }
                }
            }
        },
        {
            "name": "open_decision",
            "description": "Open a decision, risk, or blocker thread for the human operator (triggers proactive push if broker is configured).",
            "inputSchema": {
                "type": "object",
                "required": ["title", "body"],
                "properties": {
                    "project_id": { "type": "string" },
                    "title": { "type": "string" },
                    "body": { "type": "string" },
                    "kind": { "type": "string", "enum": ["decision", "risk", "blocker", "agreement", "note"] },
                    "severity": { "type": "string", "enum": ["info", "warn", "critical"] },
                    "area_id": { "type": "string" },
                    "task_id": { "type": "string" },
                    "needs_human": { "type": "boolean" },
                    "author": { "type": "string" }
                }
            }
        },
        {
            "name": "check_decisions",
            "description": "Inspect open inbox items, threads/ADR resolutions, and structured thread interactions (open + answered question cards) so agents stay aligned with human rulings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "thread_id": { "type": "string", "description": "Scope interactions to a single thread." },
                    "task_id": { "type": "string", "description": "Scope interactions to a task." },
                    "status": { "type": "string", "enum": ["open", "needs_human", "resolved", "all"] }
                }
            }
        },
        {
            "name": "gateway_list_connections",
            "description": "List enabled central MCP gateway upstream connections and the effective 3-tier ACL rule summary (default-deny, deny-wins). Secrets are encrypted at rest and never exposed.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "gateway_call_tool",
            "description": "Invoke a tool on a registered upstream MCP connection through the central gateway: the 3-tier ACL (project -> thread/area -> tool) is evaluated first; denied tools fail, one-way/destructive tools are demoted to a human approval_gate proposal card, and only pre-approved tools are forwarded upstream with the decrypted bearer secret.",
            "inputSchema": {
                "type": "object",
                "required": ["connection", "tool_name"],
                "properties": {
                    "connection": { "type": "string", "description": "Registered connection conn_id or name." },
                    "tool_name": { "type": "string", "description": "Upstream tool to call." },
                    "arguments": { "type": "object", "description": "JSON arguments forwarded to the upstream tool." },
                    "project_id": { "type": "string", "description": "Project scope for the ACL tier match." },
                    "thread_id": { "type": "string", "description": "Thread scope for the ACL tier match and the approval proposal target." },
                    "area_id": { "type": "string", "description": "Area scope used when thread_id is absent." }
                }
            }
        }
    ]);
    // `ask_user_question`'s nested questions/options schema is too deep for the
    // `json!` macro's recursion limit, so append it from a parsed JSON literal.
    if let Some(defs) = defs.as_array_mut() {
        defs.push(
            serde_json::from_str(ASK_USER_QUESTION_TOOL_JSON)
                .expect("ASK_USER_QUESTION_TOOL_JSON is valid JSON"),
        );
    }
    defs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_mcp_url_and_host_id_reject_injection() {
        assert_eq!(
            validate_mcp_teamd_url("https://team.example.com/").unwrap(),
            "https://team.example.com"
        );
        assert_eq!(
            validate_mcp_teamd_url("http://127.0.0.1:8787").unwrap(),
            "http://127.0.0.1:8787"
        );
        assert!(validate_mcp_teamd_url("javascript:alert(1)").is_err());
        assert!(validate_mcp_teamd_url("http://evil.com/$(whoami)").is_err());
        assert!(validate_mcp_teamd_url("http://evil.com/'$(id)'").is_err());
        assert!(validate_mcp_teamd_url("http://evil.com/\"foo").is_err());
        assert!(validate_mcp_teamd_url("http://user:pass@evil.com").is_err());

        assert!(derive_mcp_host_id(Some("win-claude_01"), None).is_ok());
        assert!(derive_mcp_host_id(Some("../evil"), None).is_err());
        assert!(derive_mcp_host_id(Some("bad'quote"), None).is_err());
        let auto = derive_mcp_host_id(None, Some("Win Claude #1")).unwrap();
        assert!(auto.starts_with("mcp-win-claude-1-"));
    }

    #[test]
    fn snippets_are_well_formed_json_and_toml() {
        let snips = build_mcp_snippets("http://127.0.0.1:8787/mcp", "pt_test_token_123");
        let gen: Value = serde_json::from_str(snips["generic_json"].as_str().unwrap()).unwrap();
        assert_eq!(
            gen["mcpServers"]["peers-team"]["url"],
            "http://127.0.0.1:8787/mcp"
        );
        assert_eq!(
            gen["mcpServers"]["peers-team"]["headers"]["Authorization"],
            "Bearer pt_test_token_123"
        );
        assert!(snips["claude_code"]
            .as_str()
            .unwrap()
            .contains("claude mcp add --transport http peers-team"));
        assert!(snips["codex_toml"]
            .as_str()
            .unwrap()
            .contains("[mcp_servers.peers-team]"));
        assert!(snips["curl_probe"]
            .as_str()
            .unwrap()
            .contains("\"method\":\"initialize\""));
    }

    #[test]
    fn compact_tools_flag_reads_query_and_header() {
        let make_req = |query: Vec<(&str, &str)>, headers: Vec<(&str, &str)>| HttpRequest {
            method: "POST".to_string(),
            path: "/mcp".to_string(),
            query: query
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            headers: headers
                .into_iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
                .collect(),
            body: Vec::new(),
        };

        assert!(!compact_tools_enabled(&make_req(vec![], vec![])));
        assert!(!compact_tools_enabled(&make_req(
            vec![("compact_tools", "0")],
            vec![]
        )));
        assert!(compact_tools_enabled(&make_req(
            vec![("compact_tools", "1")],
            vec![]
        )));
        assert!(compact_tools_enabled(&make_req(
            vec![("compact_tools", "true")],
            vec![]
        )));
        assert!(compact_tools_enabled(&make_req(
            vec![],
            vec![("X-MCP-Compact-Tools", "1")]
        )));
        assert!(compact_tools_enabled(&make_req(
            vec![],
            vec![("X-MCP-Compact-Tools", "TRUE")]
        )));
    }

    #[test]
    fn meta_tool_definitions_and_search_work_cleanly() {
        let meta = meta_tool_definitions();
        let meta_arr = meta.as_array().unwrap();
        assert_eq!(meta_arr.len(), 2);
        let names: Vec<&str> = meta_arr
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names, vec!["team_search_tools", "team_call_tool"]);

        let all = search_mcp_tools("", true);
        assert_eq!(all["total_tools"], MCP_TOOL_NAMES.len());
        assert_eq!(all["matched_count"], MCP_TOOL_NAMES.len());
        assert!(all["tools"][0].get("inputSchema").is_some());

        let filtered = search_mcp_tools("evidence stage", false);
        assert!(filtered["matched_count"].as_u64().unwrap() >= 1);
        let first = &filtered["tools"][0];
        assert_eq!(first["name"], "submit_evidence");
        assert!(first.get("inputSchema").is_none());

        let none = search_mcp_tools("zzz_nonexistent_tool_xyz", true);
        assert_eq!(none["matched_count"], 0);
    }
}
