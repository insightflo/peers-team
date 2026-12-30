//! Web Push configuration, subscription, preference, and payload helpers.
//!
//! Server routes:
//! - `GET  /api/push/config`        — public VAPID configuration (never exposes private key)
//! - `POST /api/push/subscriptions` — upsert a push subscription for the authenticated caller
//! - `DELETE /api/push/subscriptions` — delete a push subscription by `endpoint`
//! - `GET  /api/push/prefs`         — read push preferences for the authenticated caller
//! - `POST /api/push/prefs`         — update push preferences for the authenticated caller

use super::*;
use std::fmt;

/// Default VAPID contact subject when `TEAMD_VAPID_SUBJECT` is unset or blank.
pub(super) const DEFAULT_VAPID_SUBJECT: &str = "mailto:admin@insightflo.si";

pub(super) const ENV_VAPID_PUBLIC_KEY: &str = "TEAMD_VAPID_PUBLIC_KEY";
pub(super) const ENV_VAPID_PRIVATE_KEY: &str = "TEAMD_VAPID_PRIVATE_KEY";
pub(super) const ENV_VAPID_SUBJECT: &str = "TEAMD_VAPID_SUBJECT";

/// Runtime VAPID configuration loaded from environment variables.
///
/// The `private_key` field is intentionally redacted in `Debug` output and
/// never serialized into any HTTP response or log line.
#[derive(Clone)]
pub(super) struct VapidConfig {
    pub(super) public_key: Option<String>,
    private_key: Option<String>,
    pub(super) subject: String,
}

impl fmt::Debug for VapidConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VapidConfig")
            .field("public_key", &self.public_key)
            .field(
                "private_key",
                &self.private_key.as_ref().map(|_| "<redacted>"),
            )
            .field("subject", &self.subject)
            .finish()
    }
}

impl VapidConfig {
    /// Read VAPID settings from process environment variables.
    pub(super) fn from_env() -> Self {
        let read_non_empty = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let public_key = read_non_empty(ENV_VAPID_PUBLIC_KEY);
        let private_key = read_non_empty(ENV_VAPID_PRIVATE_KEY);
        let subject =
            read_non_empty(ENV_VAPID_SUBJECT).unwrap_or_else(|| DEFAULT_VAPID_SUBJECT.to_string());
        Self {
            public_key,
            private_key,
            subject,
        }
    }

    /// Push delivery is enabled only when both public and private VAPID keys are configured.
    pub(super) fn is_enabled(&self) -> bool {
        self.public_key.is_some() && self.private_key.is_some()
    }

    /// Public JSON representation for `GET /api/push/config`.
    /// Never includes `private_key`.
    pub(super) fn to_public_json(&self) -> Value {
        json!({
            "enabled": self.is_enabled(),
            "public_key": self.public_key,
            "subject": self.subject,
        })
    }
}

/// Authenticated caller identity for push subscriptions and preferences.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PushCaller {
    person_id: String,
    principal_key: String,
}

/// Resolve an authenticated caller from either:
/// 1. A valid person session cookie (`ME_SESSION_COOKIE_NAME`), or
/// 2. An owner session / credential (`access.is_owner()`).
fn resolve_push_caller(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
) -> Option<PushCaller> {
    if let Some(raw_token) = extract_cookie(req.header("cookie"), ME_SESSION_COOKIE_NAME) {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(Some(person)) = db::authenticate_person_session(&conn, raw_token, db::now_ms()) {
            if let Some(pid) = person["person_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(PushCaller {
                    person_id: pid.to_string(),
                    principal_key: format!("person:{pid}"),
                });
            }
        }
    }

    if access.is_owner() {
        let principal_key = access
            .actor_limit_key()
            .unwrap_or_else(|| format!("person:{}", db::OWNER_PERSON_ID));
        return Some(PushCaller {
            person_id: db::OWNER_PERSON_ID.to_string(),
            principal_key,
        });
    }

    None
}

/// Handle all `/api/push/*` routes. Returns `None` for unrelated paths.
pub(super) fn handle_push_route(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
) -> Option<HttpResponse> {
    if !req.path.starts_with("/api/push/") {
        return None;
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/push/config") => Some(handle_get_config()),
        ("POST", "/api/push/subscriptions") => Some(handle_upsert_subscription(req, state, access)),
        ("DELETE", "/api/push/subscriptions") => {
            Some(handle_delete_subscription(req, state, access))
        }
        ("GET", "/api/push/prefs") => Some(handle_get_prefs(req, state, access)),
        ("POST", "/api/push/prefs") => Some(handle_set_prefs(req, state, access)),
        _ => None,
    }
}

fn handle_get_config() -> HttpResponse {
    let config = VapidConfig::from_env();
    HttpResponse::json(200, config.to_public_json())
}

fn handle_upsert_subscription(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
) -> HttpResponse {
    let Some(caller) = resolve_push_caller(req, state, access) else {
        return unauthorized_response(&state.auth);
    };
    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };

    let endpoint = body
        .get("endpoint")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    // Support both flat `{ p256dh, auth }` and browser `PushSubscription.toJSON()` `{ keys: { p256dh, auth } }`.
    let keys = body.get("keys").and_then(Value::as_object);
    let p256dh = body
        .get("p256dh")
        .and_then(Value::as_str)
        .or_else(|| keys.and_then(|k| k.get("p256dh")).and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let auth = body
        .get("auth")
        .and_then(Value::as_str)
        .or_else(|| keys.and_then(|k| k.get("auth")).and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let host_id = body
        .get("host_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let user_agent = body
        .get("user_agent")
        .and_then(Value::as_str)
        .or_else(|| req.header("user-agent"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let enabled = body.get("enabled").and_then(Value::as_bool).unwrap_or(true);

    let input = db::PushSubscriptionInput {
        endpoint,
        p256dh,
        auth,
        person_id: Some(caller.person_id),
        host_id,
        user_agent,
        enabled,
    };

    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    match db::upsert_push_subscription(&conn, &input) {
        Ok(sub) => HttpResponse::json(200, json!({"ok": true, "subscription": sub})),
        Err(e) => db_err_response(e),
    }
}

fn handle_delete_subscription(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
) -> HttpResponse {
    if resolve_push_caller(req, state, access).is_none() {
        return unauthorized_response(&state.auth);
    }

    let endpoint = req
        .query_param("endpoint")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            if req.body.is_empty() {
                return None;
            }
            let val: Value = serde_json::from_slice(&req.body).ok()?;
            val.get("endpoint")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        });

    let Some(endpoint) = endpoint else {
        return HttpResponse::json(400, json!({"error": "endpoint is required."}));
    };

    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    match db::delete_push_subscription(&conn, &endpoint) {
        Ok(deleted) => HttpResponse::json(
            200,
            json!({
                "ok": true,
                "deleted": deleted,
                "endpoint": endpoint,
            }),
        ),
        Err(e) => db_err_response(e),
    }
}

fn handle_get_prefs(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
) -> HttpResponse {
    let Some(caller) = resolve_push_caller(req, state, access) else {
        return unauthorized_response(&state.auth);
    };
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    match db::get_push_prefs(&conn, &caller.principal_key) {
        Ok(prefs) => HttpResponse::json(200, json!(prefs)),
        Err(e) => db_err_response(e),
    }
}

fn parse_optional_hour_field(
    obj: &Map<String, Value>,
    key: &str,
    existing: Option<i64>,
) -> Result<Option<i64>, String> {
    match obj.get(key) {
        None => Ok(existing),
        Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("{key} must be an integer between 0 and 23.")),
        Some(_) => Err(format!("{key} must be an integer between 0 and 23 or null.")),
    }
}

fn handle_set_prefs(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
) -> HttpResponse {
    let Some(caller) = resolve_push_caller(req, state, access) else {
        return unauthorized_response(&state.auth);
    };
    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let Some(obj) = body.as_object() else {
        return HttpResponse::json(400, json!({"error": "JSON body must be an object."}));
    };

    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    let current = match db::get_push_prefs(&conn, &caller.principal_key) {
        Ok(p) => p,
        Err(e) => return db_err_response(e),
    };

    let enabled = match obj.get("enabled") {
        None => current.enabled,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return HttpResponse::json(400, json!({"error": "enabled must be a boolean."}));
        }
    };
    let quiet_start_hour =
        match parse_optional_hour_field(obj, "quiet_start_hour", current.quiet_start_hour) {
            Ok(v) => v,
            Err(msg) => return HttpResponse::json(400, json!({"error": msg})),
        };
    let quiet_end_hour =
        match parse_optional_hour_field(obj, "quiet_end_hour", current.quiet_end_hour) {
            Ok(v) => v,
            Err(msg) => return HttpResponse::json(400, json!({"error": msg})),
        };

    match db::set_push_prefs(
        &conn,
        &caller.principal_key,
        enabled,
        quiet_start_hour,
        quiet_end_hour,
    ) {
        Ok(prefs) => HttpResponse::json(200, json!(prefs)),
        Err(e) => db_err_response(e),
    }
}

/// Prepare a neutral lock-screen Web Push payload if the notification is allowed.
///
/// Checks principal `enabled` preference, `is_in_quiet_hours`, and per-task dedup
/// via `should_send_push_for_task`. Returns `Ok(None)` when suppressed.
pub(super) fn prepare_urgent_push_payload(
    conn: &Connection,
    principal_key: &str,
    task_id: &str,
    event_kind: &str,
    hour: i64,
) -> Result<Option<db::NeutralPushPayload>, DbError> {
    let prefs = db::get_push_prefs(conn, principal_key)?;
    if !prefs.enabled || db::is_in_quiet_hours(hour, prefs.quiet_start_hour, prefs.quiet_end_hour) {
        return Ok(None);
    }
    if !db::should_send_push_for_task(conn, principal_key, task_id, event_kind, hour)? {
        return Ok(None);
    }
    Ok(Some(db::neutral_lock_screen_payload()))
}

/// Stubbed, env-gated Web Push delivery boundary (no unapproved external crates).
///
/// When enabling real outbound HTTP delivery in a future slice:
/// - Required env vars:
///   - `TEAMD_VAPID_PUBLIC_KEY`  (base64url uncompressed P-256 public key)
///   - `TEAMD_VAPID_PRIVATE_KEY` (base64url P-256 private scalar / PKCS#8 DER)
///   - `TEAMD_VAPID_SUBJECT`     (default `mailto:admin@insightflo.si`)
/// - RFC 8292 header contract:
///   - `Authorization: vapid t=<ES256_JWT(aud=origin, exp<=now+24h, sub=subject)>, k=<public_key>`
///   - `TTL: 86400`
///   - `Content-Encoding: aes128gcm` (RFC 8291 encrypted payload using subscriber `p256dh` + `auth`)
#[allow(dead_code)]
pub(super) fn deliver_push_if_configured(
    config: &VapidConfig,
    _subscription: &db::PushSubscription,
    _payload: &db::NeutralPushPayload,
) -> bool {
    config.is_enabled()
}
