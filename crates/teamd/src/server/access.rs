use super::*;

pub(super) fn is_auth_exempt(method: &str, path: &str) -> bool {
    if method == "OPTIONS" {
        return true;
    }
    match (method, path) {
        ("GET", "/health" | "/" | "/team.html" | "/web/team.html" | "/join" | "/me" | "/me.css" | "/me.js") => true,
        ("POST", "/join/preview" | "/join/redeem") => true,
        ("GET", "/api/auth/me") => true,
        ("GET", "/api/push/config") => true,
        ("GET", "/api/access/session") => true,
        ("POST", "/api/access/exchange") => true,
        ("POST", "/api/auth/login" | "/api/auth/logout") => true,
        ("POST", "/heartbeat" | "/evidence") => true,
        ("POST" | "GET" | "DELETE", "/mcp") => true,
        ("POST", "/api/devices/enroll") => true,
        ("GET", "/api/devices/installer" | "/api/devices/uninstaller") => true,
        _ => false,
    }
}

/// Whether a browser sent this request on behalf of another website.
///
/// An open hub trusts whoever can reach it, and any page the user visits can reach
/// `localhost` through their browser. Browsers set `Sec-Fetch-Site` and `Origin`
/// themselves and page scripts cannot change them; clients that are not browsers
/// (reporters, MCP clients, curl) send neither and are unaffected. Following a link to
/// the console is a GET without `Origin` and stays allowed.
pub(super) fn is_cross_site_request(req: &HttpRequest) -> bool {
    let origin = req.header("origin").map(str::trim).filter(|s| !s.is_empty());
    let fetch_site = req
        .header("sec-fetch-site")
        .map(|s| s.trim().to_ascii_lowercase());
    match fetch_site.as_deref() {
        // Decided by the browser, so it also holds behind a proxy that rewrites `Host`.
        Some("same-origin" | "none") => return false,
        Some(_) if !matches!(req.method.as_str(), "GET" | "HEAD") => return true,
        _ => {}
    }
    let Some(origin) = origin else {
        return false;
    };
    let origin_authority = origin.split_once("://").map(|(_, authority)| authority);
    let host = req.header("host").map(str::trim);
    match (origin_authority, host) {
        (Some(authority), Some(host)) => {
            !without_default_port(authority).eq_ignore_ascii_case(without_default_port(host))
        }
        // `Origin: null` (sandboxed iframe, local file) names no site we could trust.
        _ => true,
    }
}

pub(super) fn without_default_port(authority: &str) -> &str {
    authority
        .strip_suffix(":80")
        .or_else(|| authority.strip_suffix(":443"))
        .unwrap_or(authority)
}

pub(super) fn cross_site_response() -> HttpResponse {
    HttpResponse::json(
        403,
        json!({
            "code": "cross_site_request_blocked",
            "error": "Requests from another website are not allowed. Open the console at the teamd address itself.",
        }),
    )
}

/// Whether a person sent this from the console page, as opposed to an agent or a script.
///
/// With sign-in on, the page also carries the owner's session. An open hub has nothing
/// that proves who is asking, so there this only keeps agents from finishing work by
/// mistake; it does not stop someone who forges the headers a browser sets.
pub(super) fn is_person_at_console(req: &HttpRequest, access: &RequestAccess) -> bool {
    let from_page = match req.header("sec-fetch-site").map(str::trim) {
        Some(site) => site.eq_ignore_ascii_case("same-origin"),
        // Browsers leave it out on plain http; `is_cross_site_request` checked `Origin`.
        None => req.header("origin").is_some_and(|origin| !origin.trim().is_empty()),
    };
    from_page
        && match access {
            RequestAccess::Anonymous | RequestAccess::OwnerSession { .. } => true,
            // The command line's credentials are what agents on that machine use.
            RequestAccess::OwnerCredential { kind, .. } => *kind == "browser_session",
            RequestAccess::Machine { .. } => false,
        }
}

pub(super) fn agent_cannot_finish_response(refusal: String) -> HttpResponse {
    HttpResponse::json(403, json!({"code": "agent_cannot_finish", "error": refusal}))
}

pub(super) fn unauthorized_response(auth: &AuthConfig) -> HttpResponse {
    HttpResponse::json(
        401,
        json!({
            "error": "unauthorized",
            "auth_mode": auth.mode.as_str(),
            "password_enabled": auth.mode.password_enabled(),
            "cloudflare_enabled": auth.mode.cloudflare_enabled(),
        }),
    )
}

// ---------------------------------------------------------------------------
// QR one-time pairing, RFC 9449 DPoP credentials & access policy (BB-02/BB-03)
// ---------------------------------------------------------------------------

/// Credential id reported for loopback local-token callers (not a DB row).
pub(super) const LOCAL_TOKEN_CRED_ID: &str = "local-access-token";

/// Resolved caller identity for a single incoming HTTP request.
#[derive(Debug, Clone)]
pub(super) enum RequestAccess {
    /// No verifiable owner or machine identity.
    Anonymous,
    /// Paired owner credential: browser session cookie, DPoP-bound CLI token,
    /// or the loopback `local-access-token`.
    OwnerCredential {
        cred_id: String,
        kind: &'static str,
        via: &'static str,
    },
    /// Verified human owner session (password login or Cloudflare Access JWT).
    OwnerSession {
        user: String,
        provider: String,
    },
    /// Machine caller holding an active `devices.token_hash` Bearer token.
    /// `person_id` is `Some` for invited team-member devices.
    Machine {
        host_id: String,
        person_id: Option<String>,
    },
}

impl RequestAccess {
    /// Whether the caller is an authenticated human owner.
    pub(super) fn is_owner(&self) -> bool {
        matches!(
            self,
            RequestAccess::OwnerCredential { .. } | RequestAccess::OwnerSession { .. }
        )
    }

    pub(super) fn member_person_id(&self) -> Option<&str> {
        match self {
            RequestAccess::Machine {
                person_id: Some(pid),
                ..
            } if !pid.is_empty() => Some(pid.as_str()),
            _ => None,
        }
    }

    /// `teamd_access_invariants` caller kind, used at every authorization decision.
    pub(super) fn caller_kind(&self) -> u8 {
        match self {
            RequestAccess::Anonymous => inv::CALLER_ANONYMOUS,
            RequestAccess::OwnerCredential { .. } => inv::CALLER_OWNER_CREDENTIAL,
            RequestAccess::OwnerSession { .. } => inv::CALLER_OWNER_SESSION,
            RequestAccess::Machine { .. } => inv::CALLER_MACHINE,
        }
    }

    pub(super) fn credential_id(&self) -> Option<&str> {
        match self {
            RequestAccess::OwnerCredential { cred_id, .. } => Some(cred_id),
            _ => None,
        }
    }

    pub(super) fn via(&self) -> &str {
        match self {
            RequestAccess::Anonymous => "anonymous",
            RequestAccess::OwnerCredential { via, .. } => via,
            RequestAccess::OwnerSession { provider, .. } => provider,
            RequestAccess::Machine { .. } => "machine",
        }
    }

    pub(super) fn user(&self) -> Option<&str> {
        match self {
            RequestAccess::OwnerSession { user, .. } => Some(user),
            _ => None,
        }
    }

    /// Stable principal key used for authenticated per-actor connection tracking.
    pub(super) fn actor_limit_key(&self) -> Option<String> {
        match self {
            RequestAccess::OwnerSession { user, provider } => {
                Some(format!("session:{provider}:{user}"))
            }
            RequestAccess::OwnerCredential { cred_id, .. } => Some(format!("cred:{cred_id}")),
            RequestAccess::Machine { host_id, .. } => Some(format!("device:{host_id}")),
            RequestAccess::Anonymous => None,
        }
    }

    /// Whether this caller is bound to a device or a DPoP key.
    pub(super) fn device_bound(&self) -> bool {
        match self {
            RequestAccess::Machine { .. } => true,
            RequestAccess::OwnerCredential { kind, .. } => *kind == "cli_dpop",
            _ => false,
        }
    }
}

/// Whether the request carries a machine device token (Bearer or `X-Device-Token`).
pub(super) fn has_device_token_header(req: &HttpRequest) -> bool {
    req.bearer_token().is_some()
        || req
            .header("x-device-token")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some()
}

/// Resolve a presented credential secret (`cred.<hex>` cookie or Bearer) to an owner identity.
///
/// Every decision runs through the Anneal-verified kernel (`can_use_credential`):
/// revoked/expired credentials are rejected monotonic; DPoP-bound credentials
/// additionally require a valid per-request proof bound to `htm`/`htu`/`ath`/`jkt`.
pub(super) fn resolve_credential_token(
    req: &HttpRequest,
    state: &ServerState,
    raw_secret: &str,
) -> Option<RequestAccess> {
    let raw_secret = raw_secret.trim();
    if raw_secret.len() > 160 {
        return None;
    }
    let secret_hash = db::hash_token(raw_secret);
    let row = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::lookup_access_credential_by_secret_hash(&conn, &secret_hash)
            .ok()
            .flatten()
    }?;
    let cred_state = if row.get("revoked_at").map(Value::is_null).unwrap_or(false) {
        inv::CRED_ACTIVE
    } else {
        inv::CRED_REVOKED
    };
    let now_ms = db::now_ms();
    let is_expired = row
        .get("expires_at")
        .and_then(Value::as_i64)
        .map(|exp| exp <= now_ms)
        .unwrap_or(false);
    let jkt = row
        .get("dpop_jkt")
        .and_then(Value::as_str)
        .map(str::to_string);
    let requires_dpop = jkt.is_some();
    let dpop_verified = if requires_dpop {
        let htu = format!("{}{}", derive_teamd_url(req, None), req.path);
        let expected_ath = dpop_ath(raw_secret);
        verify_dpop_proof_for_jkt(
            req.header("dpop").unwrap_or(""),
            &req.method,
            &htu,
            Some(&expected_ath),
            jkt.as_deref(),
            now_unix_sec(),
            &state.dpop_replay,
        )
        .is_ok()
    } else {
        false
    };
    if !inv::can_use_credential(cred_state, is_expired, requires_dpop, dpop_verified) {
        return None;
    }
    let cred_id = row.get("cred_id").and_then(Value::as_str)?.to_string();
    let kind: &'static str = match row.get("kind").and_then(Value::as_str) {
        Some("cli_dpop") => "cli_dpop",
        _ => "browser_session",
    };
    let via: &'static str = if kind == "cli_dpop" { "dpop" } else { "browser_session" };
    // Best-effort `last_used_at` touch (never blocks the request).
    {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let _ = db::touch_access_credential(&conn, &cred_id, now_ms);
    }
    Some(RequestAccess::OwnerCredential {
        cred_id,
        kind,
        via,
    })
}

pub(super) fn init_revoked_sessions_table(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS revoked_sessions (
            token_hash TEXT PRIMARY KEY,
            expires_at INTEGER NOT NULL,
            revoked_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_revoked_sessions_expires_at
            ON revoked_sessions(expires_at);",
    )
}

pub(super) fn revoke_session_token(
    conn: &Connection,
    token: &str,
    expires_at_sec: u64,
    now_sec: u64,
) -> Result<(), rusqlite::Error> {
    let token_hash = db::hash_token(token);
    let expires_i64 = i64::try_from(expires_at_sec).unwrap_or(i64::MAX);
    let now_i64 = i64::try_from(now_sec).unwrap_or(i64::MAX);
    conn.execute(
        "DELETE FROM revoked_sessions WHERE expires_at <= ?1",
        [now_i64],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO revoked_sessions (token_hash, expires_at, revoked_at)
         VALUES (?1, ?2, ?3)",
        rusqlite::params![token_hash, expires_i64, now_i64],
    )?;
    Ok(())
}

pub(super) fn is_session_token_revoked(conn: &Connection, token: &str, now_sec: u64) -> bool {
    let token_hash = db::hash_token(token);
    let now_i64 = i64::try_from(now_sec).unwrap_or(i64::MAX);
    let res: Result<bool, rusqlite::Error> = conn
        .query_row(
            "SELECT 1 FROM revoked_sessions WHERE token_hash = ?1 AND expires_at > ?2 LIMIT 1",
            rusqlite::params![token_hash, now_i64],
            |_| Ok(true),
        )
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(false),
            other => Err(other),
        });
    // Fail closed if the revocation lookup encounters a database error.
    res.unwrap_or(true)
}

/// Invalidate the caller's `teamd_session` cookie server-side on logout.
///
/// Handles both paired browser credentials (`cred.<hex>`) and signed password
/// session cookies. Invalid or expired cookies are ignored without writing to DB.
pub(super) fn invalidate_session_on_logout(
    req: &HttpRequest,
    state: &ServerState,
) -> Result<(), HttpResponse> {
    let Some(cookie_val) = req
        .header("cookie")
        .and_then(|c| extract_cookie(Some(c), SESSION_COOKIE_NAME))
    else {
        return Ok(());
    };
    if cookie_val.starts_with(CREDENTIAL_PREFIX) {
        let secret_hash = db::hash_token(cookie_val);
        let revoked_cred_id = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let row = db::lookup_access_credential_by_secret_hash(&conn, &secret_hash)
                .map_err(db_err_response)?;
            match row.as_ref().and_then(|r| r.get("cred_id")).and_then(Value::as_str) {
                Some(cred_id) => {
                    let revoked = db::revoke_access_credential(&conn, cred_id, db::now_ms())
                        .map_err(db_err_response)?;
                    revoked.then(|| cred_id.to_string())
                }
                None => None,
            }
        };
        if let Some(cred_id) = revoked_cred_id {
            state.publish(
                "access_credential_revoked",
                Some(json!({"credential_id": cred_id})),
            );
        }
        return Ok(());
    }
    if state.auth.mode.password_enabled() {
        if let Some(exp) = state.auth.verified_session_expiry(cookie_val) {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            revoke_session_token(&conn, cookie_val, exp, now_unix_sec())
                .map_err(|e| HttpResponse::json(500, json!({"error": e.to_string()})))?;
        }
    }
    Ok(())
}

/// Resolve the effective caller identity of a request, strongest signal first.
pub(super) fn resolve_access(req: &HttpRequest, state: &ServerState, _peer_ip: &str) -> RequestAccess {
    // 1. Owner credential presented as a Bearer token (`cred.<hex>`).
    if let Some(token) = req.bearer_token() {
        if token.starts_with(CREDENTIAL_PREFIX) {
            if let Some(access) = resolve_credential_token(req, state, token) {
                return access;
            }
        } else if state.local_token.matches(token) {
            return RequestAccess::OwnerCredential {
                cred_id: LOCAL_TOKEN_CRED_ID.to_string(),
                kind: "local_token",
                via: "local_token",
            };
        }
    }
    // 2. Owner credential carried by the `teamd_session` cookie (`cred.<hex>`).
    if let Some(cookie_val) = req
        .header("cookie")
        .and_then(|c| extract_cookie(Some(c), SESSION_COOKIE_NAME))
        .filter(|v| v.starts_with(CREDENTIAL_PREFIX))
    {
        if let Some(access) = resolve_credential_token(req, state, cookie_val) {
            return access;
        }
    }
    // 3. Human owner session (password cookie / Cloudflare Access JWT). Skipped in
    //    open (`none`) mode, where `authenticate_human` would authenticate everyone.
    if state.auth.mode.is_enabled() {
        if let Some(id) = state.authenticate_human(req) {
            return RequestAccess::OwnerSession {
                user: id.user,
                provider: id.provider.to_string(),
            };
        }
    }
    // 4. Machine device token (`devices.token_hash`, Bearer or `X-Device-Token`).
    if let Some(raw_tok) = req
        .bearer_token()
        .or_else(|| req.header("x-device-token").map(str::trim).filter(|s| !s.is_empty()))
    {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(Some(dev)) = evidence::authenticate_device_token(&conn, raw_tok) {
            if let Some(host_id) = dev.get("host_id").and_then(Value::as_str) {
                let person_id = dev
                    .get("person_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                return RequestAccess::Machine {
                    host_id: host_id.to_string(),
                    person_id,
                };
            }
        }
    }
    RequestAccess::Anonymous
}

pub(super) fn machine_forbidden_response(action: &str) -> HttpResponse {
    HttpResponse::json(
        403,
        json!({
            "code": "machine_access_management_forbidden",
            "error": format!("Machine device tokens cannot {action}."),
        }),
    )
}

pub(super) fn require_sign_in_response(conn: &Connection) -> bool {
    db::get_require_sign_in(conn).unwrap_or(true) || db::has_active_people(conn).unwrap_or(true)
}

pub(super) fn current_require_sign_in(state: &ServerState) -> bool {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    require_sign_in_response(&conn)
}

/// Route dispatcher for `/api/access/*` and `/api/auth/me` (BB-02/BB-03).
/// Returns `None` when the path is not an access route (falls through to 404/405).
pub(super) fn handle_access_route(
    req: &HttpRequest,
    state: &ServerState,
    peer_ip: &str,
    access: &RequestAccess,
    effective_required: bool,
) -> Option<HttpResponse> {
    let parts = path_segments(&req.path);
    if parts.first() != Some(&"api") || parts.get(1) != Some(&"access") {
        if req.method == "GET" && req.path == "/api/auth/me" {
            return Some(handle_auth_me(state, access));
        }
        return None;
    }
    let sub = parts.get(2).copied();
    match (req.method.as_str(), sub) {
        ("GET", Some("session")) => Some(handle_access_session(state, access)),
        ("POST", Some("pair")) => Some(handle_access_pair(
            req,
            state,
            access,
            effective_required,
        )),
        ("POST", Some("exchange")) => Some(handle_access_exchange(req, state, peer_ip)),
        ("GET", Some("credentials")) if parts.len() == 3 => {
            Some(handle_access_list_credentials(state, access))
        }
        ("DELETE", Some("credentials")) if parts.len() == 4 => {
            Some(handle_access_revoke(req, state, access, parts[3]))
        }
        ("PUT", Some("require-sign-in")) => Some(handle_access_require_sign_in(
            req,
            state,
            access,
            effective_required,
        )),
        _ => None,
    }
}

/// `GET /api/auth/me` — legacy shape plus `require_sign_in` and `credential_id`,
/// now honoring paired browser/DPoP/local-token credentials.
pub(super) fn handle_auth_me(state: &ServerState, access: &RequestAccess) -> HttpResponse {
    let require_sign_in = current_require_sign_in(state);
    let auth_mode = state.auth.mode.as_str();
    let mut payload = json!({
        "auth_mode": auth_mode,
        "password_enabled": state.auth.mode.password_enabled(),
        "cloudflare_enabled": state.auth.mode.cloudflare_enabled(),
        "require_sign_in": require_sign_in,
        "public_url_configured": state.public_url.is_some(),
        "credential_id": access.credential_id(),
        "via": access.via(),
    });
    match access {
        RequestAccess::OwnerCredential { .. } => {
            payload["authenticated"] = json!(true);
            payload["user"] = Value::Null;
            payload["provider"] = Value::Null;
        }
        RequestAccess::OwnerSession { user, provider } => {
            payload["authenticated"] = json!(true);
            payload["user"] = json!(user);
            payload["provider"] = json!(provider);
        }
        RequestAccess::Machine { host_id, .. } => {
            payload["authenticated"] = json!(false);
            payload["user"] = json!(host_id);
            payload["provider"] = json!("machine");
        }
        RequestAccess::Anonymous => {
            // Open (`none`) mode without `require_sign_in` keeps the legacy
            // "authenticated local user" semantics for backward compatibility.
            let open_local = !state.auth.mode.is_enabled() && !require_sign_in;
            payload["authenticated"] = json!(open_local);
            payload["user"] = if open_local { json!("local") } else { Value::Null };
            payload["provider"] = if open_local { json!("none") } else { Value::Null };
        }
    }
    HttpResponse::json(200, payload)
}

/// `GET /api/access/session`
pub(super) fn handle_access_session(state: &ServerState, access: &RequestAccess) -> HttpResponse {
    let require_sign_in = current_require_sign_in(state);
    HttpResponse::json(
        200,
        json!({
            "authenticated": access.is_owner(),
            "via": if access.is_owner() { json!(access.via()) } else { Value::Null },
            "credential_id": access.credential_id(),
            "user": access.user(),
            "require_sign_in": require_sign_in,
            "auth_mode": state.auth.mode.as_str(),
            "password_enabled": state.auth.mode.password_enabled(),
            "cloudflare_enabled": state.auth.mode.cloudflare_enabled(),
            "device_bound": access.device_bound(),
        }),
    )
}

/// Default lifetime for newly issued one-time pairing codes (5 minutes).
pub(super) const DEFAULT_PAIRING_TTL_SEC: i64 = 300;

/// `POST /api/access/pair` — issue a single-use, 5-minute pairing code.
pub(super) fn handle_access_pair(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
    effective_required: bool,
) -> HttpResponse {
    // Kernel: machines can never manage access.
    if matches!(access, RequestAccess::Machine { .. }) {
        return machine_forbidden_response("issue pairing codes");
    }
    if effective_required && !inv::can_manage_access(access.caller_kind()) {
        return HttpResponse::json(
            401,
            json!({"error": "Sign in or pair this device before issuing pairing codes."}),
        );
    }
    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let label = body
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    // Normalize omitted or non-positive TTL here so it uses the 5-minute default
    // rather than falling back to teamd-core's legacy 10-minute default.
    let ttl_sec = match body.get("ttl_sec").and_then(Value::as_i64) {
        Some(v) if v > 0 => v,
        _ => DEFAULT_PAIRING_TTL_SEC,
    };
    let code = generate_pairing_code();
    let code_hash = hash_pairing_code(&code);
    let created_by = access.credential_id().map(str::to_string);
    let created = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        match db::create_pairing_code(
            &conn,
            &code_hash,
            created_by.as_deref(),
            label,
            ttl_sec,
        ) {
            Ok(v) => v,
            Err(e) => return db_err_response(e),
        }
    };
    HttpResponse::json(
        201,
        json!({
            "code": code,
            "expires_at": created.get("expires_at").cloned().unwrap_or(Value::Null),
            "ttl_sec": created.get("ttl_sec").cloned().unwrap_or(json!(DEFAULT_PAIRING_TTL_SEC)),
            "pair_fragment": format!("#pair={code}"),
        }),
    )
}

/// `POST /api/access/exchange` — consume a pairing code into a credential.
///
/// Rate-limited (5 failures / 60s per client key), atomically single-use, and
/// `mode: "dpop"` requires a valid RFC 9449 proof for THIS request.
pub(super) fn handle_access_exchange(
    req: &HttpRequest,
    state: &ServerState,
    peer_ip: &str,
) -> HttpResponse {
    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let rate_key = client_rate_key_with_proxies(
        req,
        peer_ip,
        state.trust_proxy_headers,
        &state.trusted_proxy_ips,
    );
    if state.rate_limiter.is_limited(&rate_key) {
        return HttpResponse::json(
            429,
            json!({"error": "Too many failed pairing attempts. Try again later."}),
        );
    }
    let invalid_code = || {
        state.rate_limiter.record_failure(&rate_key);
        HttpResponse::json(
            401,
            json!({
                "code": "invalid_or_expired_code",
                "error": "Invalid or expired pairing code.",
            }),
        )
    };
    let code = body
        .get("code")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !is_well_formed_pairing_code(code) {
        return invalid_code();
    }
    let label = body
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let mode = body
        .get("mode")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "browser".to_string());
    if mode != "browser" && mode != "dpop" {
        return HttpResponse::json(
            400,
            json!({"error": "mode must be \"browser\" or \"dpop\"."}),
        );
    }
    // DPoP mode: verify the proof BEFORE consuming the code so an unproven
    // caller can never burn a valid pairing code.
    let verified = if mode == "dpop" {
        let Some(proof) = req.header("dpop").filter(|s| !s.trim().is_empty()) else {
            state.rate_limiter.record_failure(&rate_key);
            return HttpResponse::json(
                401,
                json!({
                    "code": "invalid_dpop_proof",
                    "error": "mode \"dpop\" requires a DPoP proof header.",
                }),
            );
        };
        let htu = format!("{}{}", derive_teamd_url(req, None), req.path);
        match verify_dpop_proof(
            proof,
            "POST",
            &htu,
            None,
            now_unix_sec(),
            &state.dpop_replay,
        ) {
            Ok(v) => Some(v),
            Err(err) => {
                state.rate_limiter.record_failure(&rate_key);
                return HttpResponse::json(
                    401,
                    json!({"code": "invalid_dpop_proof", "error": err}),
                );
            }
        }
    } else {
        None
    };

    // Kernel-gated atomic single-use consumption.
    let code_hash = hash_pairing_code(code);
    let now_ms = db::now_ms();
    let consumed = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        match db::get_pairing_code(&conn, &code_hash) {
            Ok(Some(row)) => {
                let pair_state = if !row.get("revoked_at").map(Value::is_null).unwrap_or(false) {
                    inv::PAIR_REVOKED
                } else if !row.get("consumed_at").map(Value::is_null).unwrap_or(false) {
                    inv::PAIR_CONSUMED
                } else {
                    inv::PAIR_ISSUED
                };
                let expired = row
                    .get("expires_at")
                    .and_then(Value::as_i64)
                    .map(|exp| exp <= now_ms)
                    .unwrap_or(true);
                if !inv::can_consume_pairing_code(pair_state, expired) {
                    None
                } else {
                    db::consume_pairing_code(&conn, &code_hash, now_ms)
                        .ok()
                        .flatten()
                }
            }
            _ => None,
        }
    };
    let Some(pair_row) = consumed else {
        return invalid_code();
    };
    let label_final = if label.is_empty() {
        pair_row
            .get("label_hint")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    } else {
        label.to_string()
    };

    // Issue the credential (only the SHA-256 hash of the secret is persisted).
    let cred_id = format!("cred-{}", generate_random_hex(8));
    let kind = if mode == "dpop" { "cli_dpop" } else { "browser_session" };
    let secret = format!("{CREDENTIAL_PREFIX}{}", generate_random_hex(32));
    let secret_hash = db::hash_token(&secret);
    let dpop_jkt = verified.as_ref().map(|v| v.jkt.clone());
    let secure_only = is_https_request(req);
    let inserted = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::insert_access_credential(
            &conn,
            &cred_id,
            kind,
            &label_final,
            peer_ip,
            &secret_hash,
            dpop_jkt.as_deref(),
            secure_only,
            None,
        )
    };
    if let Err(e) = inserted {
        return db_err_response(e);
    }
    state.publish(
        "access_credential_created",
        Some(json!({"credential_id": cred_id, "kind": kind})),
    );
    if mode == "browser" {
        let cookie = format!(
            "{SESSION_COOKIE_NAME}={secret}; Path=/; HttpOnly; SameSite=Lax{}",
            if secure_only { "; Secure" } else { "" }
        );
        return HttpResponse::json(
            200,
            json!({
                "authenticated": true,
                "credential_id": cred_id,
                "kind": kind,
                "label": label_final,
            }),
        )
        .with_header("Set-Cookie", cookie);
    }
    HttpResponse::json(
        200,
        json!({
            "authenticated": true,
            "credential_id": cred_id,
            "kind": kind,
            "label": label_final,
            "token_type": "DPoP",
            "access_token": secret,
            "jkt": dpop_jkt,
        }),
    )
}

/// `GET /api/access/credentials`
pub(super) fn handle_access_list_credentials(state: &ServerState, access: &RequestAccess) -> HttpResponse {
    if matches!(access, RequestAccess::Machine { .. }) {
        return machine_forbidden_response("list access credentials");
    }
    let require_sign_in = current_require_sign_in(state);
    let creds = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::list_access_credentials(&conn)
    };
    let creds = match creds {
        Ok(rows) => rows,
        Err(e) => return db_err_response(e),
    };
    let current_cred = access.credential_id();
    let credentials: Vec<Value> = creds
        .into_iter()
        .map(|c| {
            let mut item = c;
            let dpop_bound = !item.get("dpop_jkt").map(Value::is_null).unwrap_or(true);
            let cred_id = item
                .get("cred_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let is_current = current_cred == Some(cred_id.as_str());
            item.as_object_mut().map(|obj| {
                obj.insert("device_bound".into(), json!(dpop_bound));
                obj.insert("current".into(), json!(is_current));
                // Never expose secret material (already absent from the row).
                obj.remove("secret_hash");
            });
            item
        })
        .collect();
    HttpResponse::json(
        200,
        json!({"credentials": credentials, "require_sign_in": require_sign_in}),
    )
}

/// `DELETE /api/access/credentials/{id}`
pub(super) fn handle_access_revoke(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
    cred_id: &str,
) -> HttpResponse {
    if matches!(access, RequestAccess::Machine { .. }) {
        return machine_forbidden_response("revoke access credentials");
    }
    // Kernel: only authenticated human owners may manage access credentials.
    if !inv::can_manage_access(access.caller_kind()) {
        return HttpResponse::json(
            401,
            json!({"error": "Sign in or pair this device before revoking credentials."}),
        );
    }
    let now_ms = db::now_ms();
    let revoked = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::revoke_access_credential(&conn, cred_id, now_ms)
    };
    match revoked {
        Ok(true) => {
            state.publish(
                "access_credential_revoked",
                Some(json!({"credential_id": cred_id})),
            );
            let mut resp =
                HttpResponse::json(200, json!({"revoked": true, "cred_id": cred_id}));
            // Revoking the caller's own browser session also clears its cookie.
            if let RequestAccess::OwnerCredential {
                cred_id: current,
                via,
                ..
            } = access
            {
                if *via == "browser_session" && current == &cred_id {
                    resp = resp.with_header(
                        "Set-Cookie",
                        AuthConfig::clear_session_cookie(is_https_request(req)),
                    );
                }
            }
            resp
        }
        Ok(false) => HttpResponse::json(
            404,
            json!({"error": format!("Credential not found or already revoked: {cred_id}")}),
        ),
        Err(e) => db_err_response(e),
    }
}

/// `PUT /api/access/require-sign-in` — self-lockout-guarded access policy toggle.
pub(super) fn handle_access_require_sign_in(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
    effective_required: bool,
) -> HttpResponse {
    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let Some(enabled) = body.get("enabled").and_then(Value::as_bool) else {
        return HttpResponse::json(
            400,
            json!({"error": "Body must include boolean `enabled`."}),
        );
    };
    // Kernel: machines can never manage the access policy.
    if matches!(access, RequestAccess::Machine { .. }) {
        return machine_forbidden_response("change the require-sign-in policy");
    }
    // Kernel (self-lockout guard): only authenticated human owners may ENABLE
    // require_sign_in — an anonymous or machine caller must sign in first.
    if enabled && !inv::can_enable_require_sign_in(access.caller_kind()) {
        return HttpResponse::json(
            409,
            json!({
                "code": "sign_in_this_device_first",
                "error": "Sign in this device before requiring sign-in.",
            }),
        );
    }
    if !enabled && effective_required && !inv::can_manage_access(access.caller_kind()) {
        return unauthorized_response(&state.auth);
    }
    if !enabled {
        let has_people = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            db::has_active_people(&conn).unwrap_or(false)
        };
        if has_people {
            return HttpResponse::json(
                409,
                json!({
                    "code": "people_need_sign_in",
                    "error": "Remove all invited people before turning off sign-in.",
                }),
            );
        }
    }
    let persisted = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::set_require_sign_in(&conn, enabled)
    };
    if let Err(e) = persisted {
        return db_err_response(e);
    }
    state.publish(
        "access_require_sign_in",
        Some(json!({"require_sign_in": enabled})),
    );
    HttpResponse::json(200, json!({"require_sign_in": enabled}))
}
