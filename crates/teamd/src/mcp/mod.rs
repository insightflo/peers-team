//! Embedded Streamable HTTP MCP server (`POST /mcp`, JSON-RPC 2.0) and
//! zero-install agent onboarding snippet generator (`POST /api/devices/mcp-token`).

pub(crate) mod claim;
mod definitions;
mod execute;
mod helpers;
pub(crate) mod member;
pub(crate) mod rework;
mod verdict;

#[cfg(test)]
mod tests;

use definitions::{
    compact_tools_enabled, mcp_tool_definitions, meta_tool_definitions, search_mcp_tools,
    search_tools_in,
};
use execute::execute_tool;

use crate::http_proto::{HttpRequest, HttpResponse};
use crate::server::ServerState;
use rand::RngCore;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use teamd_core::{db, evidence};

pub const MCP_PROTOCOL_DEFAULT: &str = "2025-03-26";
pub const MCP_PROTOCOL_COMPAT: &str = "2024-11-05";

const MACHINE_CREATE_TASK_INITIAL_STATUSES: &[&str] =
    &["queued", "dispatched", "accepted", "running"];

const HUMAN_READABLE_REGISTRATION_CONTRACT: &str = "Human-readable registration contract: keep task titles concise (<=60 chars), fill description/acceptance_criteria/same-project milestone_id, and log progress via log_task_entry instead of stretching titles. For open_decision/update_decision, use waiting_on=\"human\" with decision_question+context_summary+options (or approve_effect/reject_effect) when a human decision is needed; use waiting_on=\"external\"+waiting_reason for third-party waits. Set description on areas via update_area. Fill project summaries via update_project using structured overview/work/submission_id (rendered as [개요]/[작품]/[신청 ID] lines) so portfolio cards stay uniform.";

pub const MCP_TOOL_NAMES: &[&str] = &[
    "team_overview",
    "list_tasks",
    "next_task",
    "claim_task",
    "heartbeat",
    "submit_evidence",
    "open_decision",
    "update_decision",
    "check_decisions",
    "ask_user_question",
    "gateway_list_connections",
    "gateway_call_tool",
    "create_task",
    "update_task",
    "log_task_entry",
    "get_task_timeline",
    "list_area_commits",
    "update_area",
    "update_project",
    "list_project_members",
    "assign_project_member",
];

struct McpCaller {
    device_host_id: Option<String>,
    raw_device_token: Option<String>,
    person_id: Option<String>,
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

pub(crate) const DEVICE_ALREADY_REGISTERED_ERROR: &str =
    "A device with this host_id is already registered. Unregister it in the console first, then re-run.";
pub(crate) const SAME_DEVICE_REINSTALL_REASON: &str = "same_device_reinstall";
pub(crate) const OTHER_DEVICE_CONFLICT_REASON: &str = "host_id_in_use_by_other_device";
const MAX_HOST_ID_LEN: usize = 64;
const MAX_MACHINE_ID_LEN: usize = 128;

pub(crate) enum HostIdResolution {
    UseOriginal,
    Suffixed {
        host_id: String,
        requested_host_id: String,
        reason: &'static str,
    },
}

pub(crate) enum HostIdConflict {
    SameDevice {
        host_id: String,
    },
    OtherDevice {
        host_id: String,
        suggested_host_id: String,
    },
    AlreadyRegistered {
        suggested_host_id: String,
    },
}

pub(crate) fn conflict_response(conflict: HostIdConflict) -> HttpResponse {
    match conflict {
        HostIdConflict::SameDevice { host_id } => HttpResponse::json(
            409,
            json!({
                "error": DEVICE_ALREADY_REGISTERED_ERROR,
                "reason": SAME_DEVICE_REINSTALL_REASON,
                "same_device": true,
                "host_id": host_id,
            }),
        ),
        HostIdConflict::OtherDevice {
            host_id,
            suggested_host_id,
        } => HttpResponse::json(
            409,
            json!({
                "error": format!(
                    "A different computer is already registered with host_id '{host_id}'. Retry with allow_suffix=true or a distinct host_id such as '{suggested_host_id}' so the existing device stays connected."
                ),
                "reason": OTHER_DEVICE_CONFLICT_REASON,
                "same_device": false,
                "host_id": host_id,
                "suggested_host_id": suggested_host_id,
            }),
        ),
        HostIdConflict::AlreadyRegistered { suggested_host_id } => HttpResponse::json(
            409,
            json!({
                "error": DEVICE_ALREADY_REGISTERED_ERROR,
                "suggested_host_id": suggested_host_id,
            }),
        ),
    }
}

pub(crate) fn ensure_device_fingerprints_table(
    conn: &rusqlite::Connection,
) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS device_fingerprints (
            host_id          TEXT PRIMARY KEY,
            fingerprint_hash TEXT NOT NULL,
            updated_at       INTEGER NOT NULL
        );",
    )
}

/// Normalize an optional machine fingerprint and return its SHA-256 hex digest.
/// Raw OS identifiers are never stored in SQLite.
pub(crate) fn normalize_and_hash_machine_id(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if val.len() > MAX_MACHINE_ID_LEN
        || !val
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(
            "machine_id must be 1..=128 ASCII [A-Za-z0-9._:-] characters.".to_string(),
        );
    }
    let normalized = val.to_ascii_lowercase();
    let digest = Sha256::digest(normalized.as_bytes());
    Ok(Some(hex::encode(digest)))
}

pub(crate) fn parse_optional_bool_field(body: &Value, key: &str) -> Result<bool, HttpResponse> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(HttpResponse::json(
            400,
            json!({"error": format!("{key} must be a boolean.")}),
        )),
    }
}

pub(crate) fn load_device_fingerprint(
    conn: &rusqlite::Connection,
    host_id: &str,
) -> rusqlite::Result<Option<String>> {
    ensure_device_fingerprints_table(conn)?;
    conn.query_row(
        "SELECT fingerprint_hash FROM device_fingerprints WHERE host_id = ?1",
        params![host_id],
        |r| r.get(0),
    )
    .optional()
}

pub(crate) fn store_device_fingerprint(
    conn: &rusqlite::Connection,
    host_id: &str,
    fingerprint_hash: &str,
) -> rusqlite::Result<()> {
    ensure_device_fingerprints_table(conn)?;
    conn.execute(
        "INSERT INTO device_fingerprints (host_id, fingerprint_hash, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(host_id) DO UPDATE SET
             fingerprint_hash = excluded.fingerprint_hash,
             updated_at = excluded.updated_at",
        params![host_id, fingerprint_hash, db::now_ms()],
    )?;
    Ok(())
}

pub(crate) fn clear_device_fingerprint(
    conn: &rusqlite::Connection,
    host_id: &str,
) -> rusqlite::Result<()> {
    ensure_device_fingerprints_table(conn)?;
    conn.execute(
        "DELETE FROM device_fingerprints WHERE host_id = ?1",
        params![host_id],
    )?;
    Ok(())
}

fn host_id_exists(conn: &rusqlite::Connection, host_id: &str) -> rusqlite::Result<bool> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM devices WHERE host_id = ?1",
            params![host_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(exists.is_some())
}

fn member_peer_owner(
    conn: &rusqlite::Connection,
    peer_id: &str,
) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT host_id FROM members WHERE peer_id = ?1",
        params![peer_id],
        |r| r.get(0),
    )
    .optional()
}

/// Derive a unique, unused `<base>-<short-suffix>` host_id within `MAX_HOST_ID_LEN` bytes.
pub(crate) fn derive_suffixed_host_id(
    conn: &rusqlite::Connection,
    base_host_id: &str,
    fingerprint_hash: Option<&str>,
) -> rusqlite::Result<String> {
    let clean_base = base_host_id.trim();
    for attempt in 0..16u32 {
        let suffix = if attempt == 0 {
            if let Some(fp) = fingerprint_hash.filter(|s| s.len() >= 6) {
                fp[..6].to_string()
            } else {
                random_hex(3)
            }
        } else {
            random_hex(3)
        };
        let reserve = 1 + suffix.len();
        let max_base = MAX_HOST_ID_LEN.saturating_sub(reserve);
        let truncated = if clean_base.len() > max_base {
            &clean_base[..max_base]
        } else {
            clean_base
        };
        let trimmed = truncated.trim_end_matches(['-', '_', '.']);
        let base = if trimmed.is_empty() { "device" } else { trimmed };
        let candidate = format!("{base}-{suffix}");
        if !host_id_exists(conn, &candidate)? {
            return Ok(candidate);
        }
    }
    Ok(format!("device-{}", random_hex(4)))
}

/// Ensure a suffixed device does not overwrite the existing device's `members` row.
pub(crate) fn resolve_suffixed_peer_id(
    conn: &rusqlite::Connection,
    peer_id: Option<&str>,
    requested_host_id: &str,
    effective_host_id: &str,
) -> rusqlite::Result<Option<String>> {
    let Some(pid) = peer_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let candidate = if pid == requested_host_id {
        effective_host_id.to_string()
    } else if pid == format!("{requested_host_id}-reporter") {
        format!("{effective_host_id}-reporter")
    } else if let Some(owner) = member_peer_owner(conn, pid)? {
        if owner != effective_host_id {
            format!("{effective_host_id}-reporter")
        } else {
            pid.to_string()
        }
    } else {
        pid.to_string()
    };

    if let Some(owner) = member_peer_owner(conn, &candidate)? {
        if owner != effective_host_id {
            return Ok(Some(format!("{effective_host_id}-{}", random_hex(2))));
        }
    }
    Ok(Some(candidate))
}

/// Decide how to handle a requested `host_id` without ever rotating or invalidating
/// an already-active device's key.
pub(crate) fn resolve_device_registration_host_id(
    conn: &rusqlite::Connection,
    requested_host_id: &str,
    fingerprint_hash: Option<&str>,
    allow_suffix: bool,
) -> rusqlite::Result<Result<HostIdResolution, HostIdConflict>> {
    if !device_has_active_registration(conn, requested_host_id)? {
        return Ok(Ok(HostIdResolution::UseOriginal));
    }
    let stored_fp = load_device_fingerprint(conn, requested_host_id)?;
    let confirmed_same = matches!(
        (stored_fp.as_deref(), fingerprint_hash),
        (Some(stored), Some(incoming)) if stored == incoming
    );
    if confirmed_same {
        return Ok(Err(HostIdConflict::SameDevice {
            host_id: requested_host_id.to_string(),
        }));
    }
    let confirmed_other = matches!(
        (stored_fp.as_deref(), fingerprint_hash),
        (Some(stored), Some(incoming)) if stored != incoming
    );
    let suggested = derive_suffixed_host_id(conn, requested_host_id, fingerprint_hash)?;
    if allow_suffix {
        return Ok(Ok(HostIdResolution::Suffixed {
            host_id: suggested,
            requested_host_id: requested_host_id.to_string(),
            reason: if confirmed_other {
                "distinct_device"
            } else {
                "host_id_in_use"
            },
        }));
    }
    if confirmed_other {
        return Ok(Err(HostIdConflict::OtherDevice {
            host_id: requested_host_id.to_string(),
            suggested_host_id: suggested,
        }));
    }
    Ok(Err(HostIdConflict::AlreadyRegistered {
        suggested_host_id: suggested,
    }))
}

/// Return `true` when `host_id` has a non-revoked device row with a non-empty `token_hash`.
/// Rows with an empty/NULL `token_hash` and revoked rows may be registered.
pub(crate) fn device_has_active_registration(
    conn: &rusqlite::Connection,
    host_id: &str,
) -> rusqlite::Result<bool> {
    let existing: Option<(String, String)> = conn
        .query_row(
            "SELECT COALESCE(token_hash, ''), COALESCE(status, '') FROM devices WHERE host_id = ?1",
            params![host_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(matches!(
        existing,
        Some((token_hash, status)) if !token_hash.trim().is_empty() && status != "revoked"
    ))
}

/// Handle `POST /api/devices/mcp-token` (human-authenticated endpoint that
/// registers a device Bearer token and returns zero-install MCP snippets).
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

    let allow_suffix = match parse_optional_bool_field(body, "allow_suffix") {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let fingerprint_hash = match normalize_and_hash_machine_id(
        body.get("machine_id").and_then(Value::as_str),
    ) {
        Ok(fp) => fp,
        Err(e) => return HttpResponse::json(400, json!({"error": e})),
    };

    let requested_host_id = match derive_mcp_host_id(explicit_host, display_name_raw) {
        Ok(h) => h,
        Err(e) => return HttpResponse::json(400, json!({"error": e})),
    };
    let mut host_id = requested_host_id.clone();
    let mut suffixed_reason: Option<&'static str> = None;
    let display_name = display_name_raw.unwrap_or(&host_id).to_string();

    let (token, final_display_name) = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let create_payload = json!({
            "host_id": host_id,
            "display_name": display_name,
        });
        match db::create_device(&conn, &create_payload) {
            Ok(created) => {
                if let Some(fp) = fingerprint_hash.as_deref() {
                    if let Err(e) = store_device_fingerprint(&conn, &host_id, fp) {
                        return HttpResponse::json(500, json!({"error": e.to_string()}));
                    }
                }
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
                match resolve_device_registration_host_id(
                    &conn,
                    &host_id,
                    fingerprint_hash.as_deref(),
                    allow_suffix,
                ) {
                    Err(e) => {
                        return HttpResponse::json(500, json!({"error": e.to_string()}));
                    }
                    Ok(Err(conflict)) => return conflict_response(conflict),
                    Ok(Ok(HostIdResolution::Suffixed {
                        host_id: suffixed_host,
                        requested_host_id: _,
                        reason,
                    })) => {
                        let suffixed_display_name = if display_name_raw.is_none()
                            || display_name_raw == Some(requested_host_id.as_str())
                        {
                            suffixed_host.clone()
                        } else {
                            display_name.clone()
                        };
                        let suffixed_payload = json!({
                            "host_id": suffixed_host,
                            "display_name": suffixed_display_name,
                        });
                        match db::create_device(&conn, &suffixed_payload) {
                            Ok(created) => {
                                if let Some(fp) = fingerprint_hash.as_deref() {
                                    if let Err(e) =
                                        store_device_fingerprint(&conn, &suffixed_host, fp)
                                    {
                                        return HttpResponse::json(
                                            500,
                                            json!({"error": e.to_string()}),
                                        );
                                    }
                                }
                                host_id = suffixed_host;
                                suffixed_reason = Some(reason);
                                let tok = created
                                    .get("token")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                let dn = created
                                    .get("display_name")
                                    .and_then(Value::as_str)
                                    .unwrap_or(&suffixed_display_name)
                                    .to_string();
                                (tok, dn)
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
                    }
                    Ok(Ok(HostIdResolution::UseOriginal)) => {
                        match db::rotate_device_token(&conn, &host_id) {
                            Ok(rot) => {
                                if let Some(fp) = fingerprint_hash.as_deref() {
                                    if let Err(e) = store_device_fingerprint(&conn, &host_id, fp) {
                                        return HttpResponse::json(
                                            500,
                                            json!({"error": e.to_string()}),
                                        );
                                    }
                                }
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
    {
        // From here on a person can assign work to this agent and see it on the roster.
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = claim::ensure_device_member(&conn, &host_id) {
            eprintln!("[teamd] could not add {host_id} to the team roster: {e}");
        }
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

    let mut resp = json!({
        "host_id": host_id,
        "display_name": final_display_name,
        "token": token,
        "mcp_url": mcp_url,
        "snippets": snippets,
        "tools": MCP_TOOL_NAMES,
    });
    if let Some(reason) = suffixed_reason {
        resp["requested_host_id"] = json!(requested_host_id);
        resp["suffixed"] = json!(true);
        resp["suffix_reason"] = json!(reason);
    }
    HttpResponse::json(201, resp)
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
                let person_id = dev
                    .get("person_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                return Ok(McpCaller {
                    actor_label: host_id.clone(),
                    device_host_id: Some(host_id),
                    raw_device_token: Some(raw_tok.to_string()),
                    person_id,
                    is_human: false,
                });
            }
            Ok(None) => {
                if let Some(owner) = owner_actor {
                    return Ok(McpCaller {
                        device_host_id: None,
                        raw_device_token: None,
                        person_id: None,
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
            person_id: None,
            actor_label: owner.to_string(),
            is_human: true,
        });
    }

    if state.auth.mode.is_enabled() {
        if let Some(human) = state.authenticate_human(req) {
            return Ok(McpCaller {
                device_host_id: None,
                raw_device_token: None,
                person_id: None,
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
        person_id: None,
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

fn execute_mcp_tool_http(
    tool_name: &str,
    args: &Value,
    caller: &McpCaller,
    state: &ServerState,
    id: Value,
    session_id: &str,
) -> HttpResponse {
    let proposal_permit = if tool_name == "create_task" {
        if let Some(person_id) = caller.person_id.as_deref() {
            match state.member_rate_limiter.try_acquire_proposal(person_id) {
                Ok(permit) => Some(permit),
                Err(exceeded) => {
                    let msg = exceeded.message();
                    let retry_after = exceeded.retry_after_sec.to_string();
                    return jsonrpc_error(429, id, -32029, msg, Some(session_id))
                        .with_header("Retry-After", retry_after);
                }
            }
        } else {
            None
        }
    } else {
        None
    };
    let result = execute_tool(tool_name, args, caller, state);
    if let Some(permit) = proposal_permit {
        if !result.get("isError").and_then(Value::as_bool).unwrap_or(false) {
            permit.commit();
        }
    }
    jsonrpc_ok(id, result, session_id)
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
            let instructions = if caller.person_id.is_some() {
                let member_tool_count = member::member_tool_definitions()
                    .as_array()
                    .map(|a| a.len())
                    .unwrap_or(0);
                format!(
                    "peers-team invited-member MCP server with {member_tool_count} project-scoped tools. You can view and claim work only inside projects shared with you. New tasks become proposals waiting for owner approval. When your work is ready, set the task to verifying; your evidence waits for owner review and never marks a task verified or done. {HUMAN_READABLE_REGISTRATION_CONTRACT}"
                )
            } else if compact_tools_enabled(req) {
                format!(
                    "peers-team MCP server. compact_tools=1 enables team_search_tools and team_call_tool meta-tools exposing all 21 tools: project summaries via update_project, tasks/WBS details, worklog timeline, branch commits, project roster, decisions, evidence, and gateway. When your work is ready, log what to check and set the task to verifying; an agent cannot mark a task verified or done. Check other agents' work from tasks_to_check with submit_evidence. {HUMAN_READABLE_REGISTRATION_CONTRACT}"
                )
            } else {
                format!(
                    "peers-team zero-install MCP server with 21 tools including update_project. On start call team_overview, next_task, and list_project_members; register your role with assign_project_member. claim_task makes you the owner of a task for 60 minutes; call heartbeat with its task_id to keep it, or it goes back to the queue. Create and enrich WBS tasks with create_task/update_task including description, spec_path/spec_url, issue_url/issue_number, and acceptance_criteria. Log progress, blockers, and decisions with log_task_entry (worklog|comment|blocker|decision), then inspect get_task_timeline and list_area_commits for timeline and branch/PR/CI context. Keep open_decision/ask_user_question titles concise for Focused TL;DR mode. When your work is ready, log what to check and set the task to verifying; an agent cannot mark a task verified or done. Check other agents' work from tasks_to_check with submit_evidence. {HUMAN_READABLE_REGISTRATION_CONTRACT}"
                )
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
                    "instructions": instructions,
                }),
                &session_id,
            )
        }
        "ping" => jsonrpc_ok(id, json!({}), &session_id),
        "tools/list" => {
            let tools = if compact_tools_enabled(req) {
                meta_tool_definitions()
            } else if caller.person_id.is_some() {
                member::member_tool_definitions()
            } else {
                mcp_tool_definitions()
            };
            jsonrpc_ok(id, json!({ "tools": tools }), &session_id)
        }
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
                let result = if caller.person_id.is_some() {
                    search_tools_in(member::member_tool_definitions(), query, include)
                } else {
                    search_mcp_tools(query, include)
                };
                return jsonrpc_ok(id, tool_result_ok(result), &session_id);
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
                return execute_mcp_tool_http(target, &inner, &caller, state, id, &session_id);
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
            execute_mcp_tool_http(tool_name, &args, &caller, state, id, &session_id)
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
