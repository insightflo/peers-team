//! HTTP idempotency-key extraction, conflict detection, and response replay.

use super::*;

pub(super) fn extract_idempotency_key(
    req: &HttpRequest,
    body: &Value,
) -> Result<Option<String>, HttpResponse> {
    let hdr_primary = req
        .header("idempotency-key")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let hdr_alt = req
        .header("x-idempotency-key")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let (Some(a), Some(b)) = (hdr_primary, hdr_alt) {
        if a != b {
            return Err(HttpResponse::json(
                400,
                json!({
                    "error": "Idempotency-Key and X-Idempotency-Key headers must match.",
                    "code": "idempotency_key_mismatch",
                }),
            ));
        }
    }
    let header_key = hdr_primary.or(hdr_alt);
    let body_key = match body.get("idempotency_key") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        }
        Some(_) => {
            return Err(HttpResponse::json(
                400,
                json!({
                    "error": "idempotency_key must be a string.",
                    "code": "invalid_idempotency_key",
                }),
            ));
        }
    };
    if let (Some(h), Some(b)) = (header_key, body_key) {
        if h != b {
            return Err(HttpResponse::json(
                400,
                json!({
                    "error": "Header Idempotency-Key and body idempotency_key must match.",
                    "code": "idempotency_key_mismatch",
                }),
            ));
        }
    }
    let Some(key) = header_key.or(body_key) else {
        return Ok(None);
    };
    if key.chars().count() > db::MAX_IDEMPOTENCY_KEY_LEN {
        return Err(HttpResponse::json(
            400,
            json!({
                "error": format!("Idempotency-Key exceeds max length ({}).", db::MAX_IDEMPOTENCY_KEY_LEN),
                "code": "invalid_idempotency_key",
            }),
        ));
    }
    Ok(Some(key.to_string()))
}

pub(super) fn idempotency_scope(route: &str, access: &RequestAccess) -> String {
    let caller = match access {
        RequestAccess::Machine { host_id, .. } => format!("machine:{host_id}"),
        RequestAccess::OwnerSession { .. } | RequestAccess::OwnerCredential { .. } => {
            "owner".to_string()
        }
        RequestAccess::Anonymous => "anon".to_string(),
    };
    format!("{route}:{caller}")
}

/// Check if `(scope, key)` already exists.
/// - Same hash: returns `Ok(Some(replay_response))` with `X-Idempotent-Replay: true`.
/// - Different hash: returns `Err(409 Conflict)`.
/// - Missing: returns `Ok(None)`.
pub(super) fn check_idempotency(
    conn: &Connection,
    scope: &str,
    key: &str,
    request_hash: &str,
) -> Result<Option<HttpResponse>, HttpResponse> {
    let record = match db::get_idempotency_key(conn, scope, key) {
        Ok(Some(rec)) => rec,
        Ok(None) => return Ok(None),
        Err(e) => return Err(db_err_response(e)),
    };
    if record.request_hash != request_hash {
        return Err(HttpResponse::json(
            409,
            json!({
                "error": "Idempotency-Key was already used with a different request payload.",
                "code": "idempotency_key_conflict",
            }),
        ));
    }
    let body_val = serde_json::from_str::<Value>(&record.response_json)
        .unwrap_or_else(|_| json!({"ok": true}));
    Ok(Some(
        HttpResponse::json(record.status_code, body_val)
            .with_header("X-Idempotent-Replay", "true"),
    ))
}

pub(super) fn save_idempotency(
    conn: &Connection,
    scope: &str,
    key: &str,
    request_hash: &str,
    status_code: u16,
    response_body: &Value,
) -> Result<(), DbError> {
    let response_json = serde_json::to_string(response_body).unwrap_or_else(|_| "{}".to_string());
    db::store_idempotency_key(
        conn,
        scope,
        key,
        request_hash,
        status_code,
        &response_json,
        db::now_ms(),
    )
}
