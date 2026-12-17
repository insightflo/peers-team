use super::*;
use crate::mcp_gateway as mcp_gateway_registry;

// ---------------------------------------------------------------------------
// Central MCP Gateway registry routes (BB-10) — owner-only management
// ---------------------------------------------------------------------------

/// Route dispatcher for `/api/mcp-gateway/*`.
///
/// Owner-only: machine device tokens are strictly rejected with
/// `403 machine_access_management_forbidden` (Anneal-verified kernel), and
/// when sign-in is effectively required the caller must be a human owner.
/// Returns `None` when the path is not an MCP gateway route.
pub(super) fn handle_mcp_gateway_route(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
    effective_required: bool,
) -> Option<HttpResponse> {
    let parts = path_segments(&req.path);
    if parts.first() != Some(&"api") || parts.get(1) != Some(&"mcp-gateway") {
        return None;
    }
    // Kernel: machines can never manage the gateway registry (secrets live here).
    if matches!(access, RequestAccess::Machine { .. }) {
        return Some(machine_forbidden_response(
            "manage MCP gateway connections or ACL rules",
        ));
    }
    if effective_required && !inv::can_manage_access(access.caller_kind()) {
        return Some(HttpResponse::json(
            401,
            json!({"error": "Sign in or pair this device before managing MCP gateway connections."}),
        ));
    }
    let sub = parts.get(2).copied();
    match (req.method.as_str(), sub) {
        ("GET", Some("connections")) if parts.len() == 3 => {
            Some(handle_mcp_gateway_list(state))
        }
        ("POST", Some("connections")) if parts.len() == 3 => {
            Some(handle_mcp_gateway_upsert_connection(req, state))
        }
        ("DELETE", Some("connections")) if parts.len() == 4 => {
            Some(handle_mcp_gateway_delete_connection(state, parts[3]))
        }
        ("POST", Some("acl")) if parts.len() == 3 => {
            Some(handle_mcp_gateway_upsert_acl(req, state))
        }
        ("DELETE", Some("acl")) if parts.len() == 4 => {
            Some(handle_mcp_gateway_delete_acl(state, parts[3]))
        }
        _ => Some(HttpResponse::json(
            404,
            json!({"error": format!("Not found: {}", req.path)}),
        )),
    }
}

/// `GET /api/mcp-gateway/connections` — full registry snapshot WITHOUT secrets.
pub(super) fn handle_mcp_gateway_list(state: &ServerState) -> HttpResponse {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    let connections = db::list_mcp_connections(&conn);
    let acl_rules = db::list_mcp_acl_rules(&conn, None);
    match (connections, acl_rules) {
        (Ok(conns), Ok(rules)) => {
            HttpResponse::json(200, json!({"connections": conns, "acl_rules": rules}))
        }
        (Err(e), _) | (_, Err(e)) => db_err_response(e),
    }
}

/// `POST /api/mcp-gateway/connections` — upsert a connection, encrypting the
/// optional `secret` with the gateway master key (AAD = resolved conn_id).
pub(super) fn handle_mcp_gateway_upsert_connection(req: &HttpRequest, state: &ServerState) -> HttpResponse {
    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if name.is_empty() {
        return HttpResponse::json(400, json!({"error": "name is required."}));
    }
    let raw_url = body
        .get("endpoint_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let endpoint_url = match mcp_gateway_registry::validate_upstream_mcp_url(&raw_url) {
        Ok(url) => url,
        Err(e) => return HttpResponse::json(400, json!({"error": e})),
    };
    let secret = body
        .get("secret")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let auth_kind = match body
        .get("auth_kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(k) => k.to_string(),
        // Providing a secret without auth_kind implies bearer auth.
        None if secret.is_some() => "bearer".to_string(),
        None => "none".to_string(),
    };
    let conn_id_in = body
        .get("conn_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Resolve the target row FIRST so the encryption AAD always matches the
    // stored conn_id (prevents cross-row ciphertext confusion on renames).
    let existing_id = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        match db::find_mcp_connection_id(&conn, conn_id_in, &name) {
            Ok(v) => v,
            Err(e) => return db_err_response(e),
        }
    };
    let conn_id = existing_id.unwrap_or_else(|| db::new_id("MCPC-"));

    let mut data = json!({
        "conn_id": conn_id,
        "name": name,
        "endpoint_url": endpoint_url,
        "auth_kind": auth_kind,
    });
    if let Some(v) = body.get("transport") {
        data["transport"] = v.clone();
    }
    if let Some(v) = body.get("enabled") {
        data["enabled"] = v.clone();
    }
    if let Some(secret) = secret {
        let (ciphertext, nonce) =
            match state.gateway_key.encrypt_secret(&secret, &conn_id) {
                Ok(pair) => pair,
                Err(e) => {
                    return HttpResponse::json(
                        500,
                        json!({"error": format!("failed to encrypt gateway secret: {e}")}),
                    )
                }
            };
        data["secret_ciphertext"] = json!(ciphertext);
        data["secret_nonce"] = json!(nonce);
    } else if matches!(body.get("clear_secret"), Some(Value::Bool(true))) {
        data["clear_secret"] = json!(true);
    }

    let created = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::upsert_mcp_connection(&conn, &data)
    };
    match created {
        Ok(connection) => {
            state.publish(
                "mcp_connection_upserted",
                Some(json!({
                    "conn_id": connection.get("conn_id").cloned().unwrap_or(Value::Null),
                    "name": connection.get("name").cloned().unwrap_or(Value::Null),
                })),
            );
            HttpResponse::json(201, json!({"connection": connection}))
        }
        Err(e) => db_err_response(e),
    }
}

/// `DELETE /api/mcp-gateway/connections/{conn_id}` — removes the connection
/// and all of its ACL rules.
pub(super) fn handle_mcp_gateway_delete_connection(state: &ServerState, conn_id: &str) -> HttpResponse {
    let conn_id = conn_id.trim();
    if conn_id.is_empty() {
        return HttpResponse::json(400, json!({"error": "conn_id is required."}));
    }
    let result = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::delete_mcp_connection(&conn, conn_id)
    };
    match result {
        Ok(payload) => {
            state.publish(
                "mcp_connection_deleted",
                Some(json!({"conn_id": conn_id})),
            );
            HttpResponse::json(200, payload)
        }
        Err(e) => db_err_response(e),
    }
}

/// `POST /api/mcp-gateway/acl` — creates or updates a 3-tier ACL rule.
pub(super) fn handle_mcp_gateway_upsert_acl(req: &HttpRequest, state: &ServerState) -> HttpResponse {
    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let created = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::upsert_mcp_acl_rule(&conn, &body)
    };
    match created {
        Ok(rule) => {
            state.publish(
                "mcp_acl_rule_upserted",
                Some(json!({
                    "rule_id": rule.get("rule_id").cloned().unwrap_or(Value::Null),
                    "conn_id": rule.get("conn_id").cloned().unwrap_or(Value::Null),
                })),
            );
            HttpResponse::json(201, json!({"rule": rule}))
        }
        Err(e) => db_err_response(e),
    }
}

/// `DELETE /api/mcp-gateway/acl/{rule_id}` — removes one ACL rule.
pub(super) fn handle_mcp_gateway_delete_acl(state: &ServerState, rule_id: &str) -> HttpResponse {
    let rule_id = rule_id.trim();
    if rule_id.is_empty() {
        return HttpResponse::json(400, json!({"error": "rule_id is required."}));
    }
    let result = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::delete_mcp_acl_rule(&conn, rule_id)
    };
    match result {
        Ok(payload) => {
            state.publish("mcp_acl_rule_deleted", Some(json!({"rule_id": rule_id})));
            HttpResponse::json(200, payload)
        }
        Err(e) => db_err_response(e),
    }
}
