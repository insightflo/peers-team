//! Invited people join page and owner-only people management routes.

use super::*;

const JOIN_PAGE_HTML: &str = include_str!("join_page.html");

fn request_base_url(req: &HttpRequest) -> String {
    let host = req.header("host").map(str::trim).filter(|s| !s.is_empty()).unwrap_or("localhost:8787");
    let scheme = if is_https_request(req) { "https" } else { "http" };
    format!("{scheme}://{host}")
}

fn extract_authority_host(authority: &str) -> &str {
    let authority = authority.trim();
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, after)) = rest.split_once(']') else {
            return "";
        };
        if !after.is_empty() {
            let Some(port) = after.strip_prefix(':') else {
                return "";
            };
            if port.is_empty() || port.parse::<u16>().is_err() {
                return "";
            }
        }
        return host;
    }
    if let Some((host, port)) = authority.rsplit_once(':') {
        if host.contains(':') || port.is_empty() || port.parse::<u16>().is_err() {
            return "";
        }
        return host;
    }
    authority
}

pub(crate) fn normalize_public_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("public_url must not be empty".to_string());
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("public_url must not contain whitespace or control characters".to_string());
    }
    let Some((scheme_raw, rest)) = trimmed.split_once("://") else {
        return Err("public_url must start with http:// or https://".to_string());
    };
    let scheme = scheme_raw.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err("public_url must start with http:// or https://".to_string());
    }
    if rest.contains('?') || rest.contains('#') {
        return Err("public_url must not contain query parameters or fragments".to_string());
    }
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err("public_url must include a host".to_string());
    }
    if authority.contains('@') {
        return Err("public_url must not contain userinfo".to_string());
    }
    let host = extract_authority_host(authority);
    if host.is_empty() {
        return Err("public_url must include a valid host and port".to_string());
    }
    let cleaned_rest = rest.trim_end_matches('/');
    Ok(format!("{scheme}://{cleaned_rest}"))
}

fn is_loopback_host(host: &str) -> bool {
    let normalized = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    if normalized == "localhost" || normalized.ends_with(".localhost") {
        return true;
    }
    normalized
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

pub(crate) fn is_loopback_url(url: &str) -> bool {
    let trimmed = url.trim();
    let without_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let host = extract_authority_host(authority);
    let host = if host.is_empty() { authority } else { host };
    is_loopback_host(host)
}

fn loopback_url_warning(url: &str, configured: bool) -> String {
    if configured {
        format!(
            "공개 허브 주소({url})가 로컬 주소(loopback)를 가리킵니다. 다른 사람이 접속하려면 외부에서 열리는 주소로 TEAMD_PUBLIC_URL을 설정해 주세요."
        )
    } else {
        format!(
            "다른 사람이 접속할 공개 허브 주소(TEAMD_PUBLIC_URL 또는 --public-url)가 설정되어 있지 않습니다. 현재 주소({url})는 이 컴퓨터에서만 열리므로 초대 링크를 만들기 전에 공개 주소를 설정하거나 요청에 public_url을 지정해 주세요."
        )
    }
}

struct ResolvedInviteBase {
    url: String,
    public_url_configured: bool,
    is_loopback_url: bool,
}

fn parse_optional_public_url_override(body: &Value) -> Result<Option<String>, HttpResponse> {
    match body.get("public_url") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        Some(_) => Err(HttpResponse::json(
            400,
            json!({
                "code": "invalid_public_url",
                "error": "public_url 값은 문자열이어야 합니다.",
            }),
        )),
    }
}

fn parse_optional_json_object(req: &HttpRequest) -> Result<Value, HttpResponse> {
    if req.body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(json!({}));
    }
    parse_json_object(req)
}

fn resolve_invite_base_url(
    req: &HttpRequest,
    state: &ServerState,
    override_url: Option<&str>,
) -> Result<ResolvedInviteBase, HttpResponse> {
    if let Some(configured) = state.public_url.as_deref() {
        return Ok(ResolvedInviteBase {
            url: configured.to_string(),
            public_url_configured: true,
            is_loopback_url: is_loopback_url(configured),
        });
    }
    if let Some(raw) = override_url {
        let normalized = normalize_public_url(raw).map_err(|e| {
            HttpResponse::json(
                400,
                json!({
                    "code": "invalid_public_url",
                    "error": format!("public_url 형식이 올바르지 않습니다: {e}"),
                }),
            )
        })?;
        return Ok(ResolvedInviteBase {
            is_loopback_url: is_loopback_url(&normalized),
            url: normalized,
            public_url_configured: false,
        });
    }
    let req_url = request_base_url(req);
    if is_loopback_url(&req_url) {
        return Err(HttpResponse::json(
            400,
            json!({
                "code": "public_url_not_configured",
                "error": loopback_url_warning(&req_url, false),
                "public_url_configured": false,
                "is_loopback_url": true,
                "request_url": req_url,
            }),
        ));
    }
    Ok(ResolvedInviteBase {
        url: req_url,
        public_url_configured: false,
        is_loopback_url: false,
    })
}

fn attach_invite_url_fields(val: &mut Value, base: &ResolvedInviteBase, code: &str) {
    let join_url = format!("{}/join#{code}", base.url);
    if let Some(obj) = val.as_object_mut() {
        obj.insert("join_url".into(), Value::String(join_url));
        obj.insert(
            "public_url_configured".into(),
            Value::Bool(base.public_url_configured),
        );
        obj.insert("is_loopback_url".into(), Value::Bool(base.is_loopback_url));
        if base.is_loopback_url {
            obj.insert(
                "warning".into(),
                Value::String(loopback_url_warning(&base.url, base.public_url_configured)),
            );
        }
    }
}

fn string_vec_field(body: &Value, key: &str) -> Vec<String> {
    body.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn invalid_invite_response() -> HttpResponse {
    HttpResponse::json(404, json!({"error": "유효하지 않거나 만료된 초대 링크입니다."}))
}

fn too_many_attempts_response() -> HttpResponse {
    HttpResponse::json(
        429,
        json!({"error": "시도 횟수가 너무 많습니다. 잠시 후 다시 시도해 주세요."}),
    )
}

pub(super) fn is_me_api_path(path: &str) -> bool {
    path == "/api/me" || path.starts_with("/api/me/")
}

fn authority_from_url(url: &str) -> Option<&str> {
    let (_, rest) = url.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() {
        None
    } else {
        Some(authority)
    }
}

/// Strict CSRF check for `/api/me` and `/api/me/*`:
/// - Rejects mutating requests carrying `Sec-Fetch-Site` other than `same-origin` / `none`.
/// - When `Origin` is present, requires its authority to match `Host` or `TEAMD_PUBLIC_URL`.
pub(super) fn is_cross_site_for_me(req: &HttpRequest, public_url: Option<&str>) -> bool {
    let fetch_site = req
        .header("sec-fetch-site")
        .map(|s| s.trim().to_ascii_lowercase());
    match fetch_site.as_deref() {
        Some("same-origin" | "none") => {}
        Some(_) if !matches!(req.method.as_str(), "GET" | "HEAD") => return true,
        _ => {}
    }
    let Some(origin) = req.header("origin").map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(origin_authority) = authority_from_url(origin) else {
        // `Origin: null` or malformed origin cannot be trusted.
        return true;
    };
    let norm_origin = without_default_port(origin_authority);
    let matches_host = req
        .header("host")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|host| norm_origin.eq_ignore_ascii_case(without_default_port(host)));
    let matches_public = public_url
        .and_then(authority_from_url)
        .is_some_and(|pub_auth| norm_origin.eq_ignore_ascii_case(without_default_port(pub_auth)));
    !(matches_host || matches_public)
}

/// Route handler for `/api/me` and `/api/me/*`, strictly scoped to `teamd_me_session`.
pub(super) fn handle_me_route(
    req: &HttpRequest,
    state: &ServerState,
    raw_token: &str,
    person: Value,
) -> HttpResponse {
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/me") => HttpResponse::json(
            200,
            json!({
                "person_id": person["person_id"],
                "display_name": person["display_name"],
                "allowed_projects": person["allowed_projects"],
            }),
        )
        .with_header("Cache-Control", "no-store"),
        ("POST", "/api/me/logout") => {
            let revoked = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                db::revoke_person_session(&conn, raw_token, db::now_ms())
            };
            if let Err(e) = revoked {
                return db_err_response(e);
            }
            HttpResponse::json(200, json!({"ok": true}))
                .with_header("Set-Cookie", clear_me_session_cookie(is_https_request(req)))
                .with_header("Cache-Control", "no-store")
        }
        _ => HttpResponse::json(404, json!({"error": format!("Not found: {}", req.path)})),
    }
}

pub(super) fn handle_people_route(
    req: &HttpRequest,
    state: &ServerState,
    peer_ip: &str,
    access: &RequestAccess,
    effective_required: bool,
) -> Option<HttpResponse> {
    let path = req.path.as_str();
    let method = req.method.as_str();

    if method == "GET" && path == "/join" {
        return Some(
            HttpResponse::html(200, JOIN_PAGE_HTML.as_bytes())
                .with_header("Cache-Control", "no-store")
                .with_header("Referrer-Policy", "no-referrer")
                .with_header("X-Frame-Options", "DENY"),
        );
    }

    if method == "POST" && (path == "/join/preview" || path == "/join/redeem") {
        let rate_key = format!(
            "join:{}",
            client_rate_key_with_proxies(
                req,
                peer_ip,
                state.trust_proxy_headers,
                &state.trusted_proxy_ips,
            )
        );
        if state.rate_limiter.is_limited(&rate_key) {
            return Some(too_many_attempts_response());
        }
        let body = match parse_json_object(req) {
            Ok(b) => b,
            Err(resp) => return Some(resp),
        };
        let code = body.get("code").and_then(Value::as_str).unwrap_or("");
        if path == "/join/preview" {
            let res = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                db::preview_person_invite(&conn, code, None)
            };
            return Some(match res {
                Ok(val) => HttpResponse::json(200, val),
                Err(_) => {
                    state.rate_limiter.record_failure(&rate_key);
                    invalid_invite_response()
                }
            });
        }
        let mode = match body.get("mode") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.trim().to_ascii_lowercase(),
            Some(_) => {
                return Some(HttpResponse::json(
                    400,
                    json!({"error": "mode must be \"device\" or \"web\"."}),
                ))
            }
        };
        if mode == "web" {
            let res = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                db::redeem_person_invite_for_web_session(&conn, code, None)
            };
            return Some(match res {
                Ok((raw_token, meta)) => {
                    state.rate_limiter.clear(&rate_key);
                    let cookie = issue_me_session_cookie(&raw_token, is_https_request(req));
                    state.publish(
                        "person_joined",
                        Some(json!({"person_id": meta["person_id"], "mode": "web"})),
                    );
                    HttpResponse::json(
                        200,
                        json!({
                            "ok": true,
                            "redirect": "/me",
                            "person": {
                                "person_id": meta["person_id"],
                                "display_name": meta["display_name"],
                                "allowed_projects": meta["allowed_projects"],
                                "projects": meta["projects"],
                                "expires_at": meta["expires_at"],
                            }
                        }),
                    )
                    .with_header("Set-Cookie", cookie)
                    .with_header("Cache-Control", "no-store")
                }
                Err(_) => {
                    state.rate_limiter.record_failure(&rate_key);
                    invalid_invite_response()
                }
            });
        }
        if !mode.is_empty() && mode != "device" {
            return Some(HttpResponse::json(
                400,
                json!({"error": "mode must be \"device\" or \"web\"."}),
            ));
        }
        let computer_name = body
            .get("computer_name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if computer_name.is_empty() {
            return Some(HttpResponse::json(
                400,
                json!({"error": "컴퓨터 이름을 입력해 주세요."}),
            ));
        }
        if computer_name.chars().count() > 80 {
            return Some(HttpResponse::json(
                400,
                json!({"error": "컴퓨터 이름은 80자 이내로 입력해 주세요."}),
            ));
        }
        let res = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            db::redeem_person_invite(&conn, code, computer_name, None)
        };
        return Some(match res {
            Ok(mut val) => {
                state.rate_limiter.clear(&rate_key);
                let token = val["token"].as_str().unwrap_or("").to_string();
                let base_url = state
                    .public_url
                    .clone()
                    .unwrap_or_else(|| request_base_url(req));
                let mcp_url = format!("{base_url}/mcp");
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("mcp_url".into(), Value::String(mcp_url.clone()));
                    obj.insert(
                        "mcp_config".into(),
                        json!({
                            "mcpServers": {
                                "peers-team": {
                                    "type": "http",
                                    "url": mcp_url,
                                    "headers": {
                                        "Authorization": format!("Bearer {token}")
                                    }
                                }
                            }
                        }),
                    );
                }
                state.publish("person_joined", Some(json!({"person_id": val["person_id"]})));
                HttpResponse::json(201, val).with_header("Cache-Control", "no-store")
            }
            Err(DbError::Validation(msg)) => HttpResponse::json(400, json!({"error": msg})),
            Err(_) => {
                state.rate_limiter.record_failure(&rate_key);
                invalid_invite_response()
            }
        });
    }

    let parts = path_segments(path);
    let is_people_api = parts.first().copied() == Some("api") && parts.get(1).copied() == Some("people");
    let is_approve_proposal = parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "tasks"
        && parts[3] == "approve-proposal"
        && method == "POST";

    if !is_people_api && !is_approve_proposal {
        return None;
    }

    if matches!(access, RequestAccess::Machine { .. }) {
        return Some(machine_forbidden_response("manage invited people"));
    }
    if !access.is_owner() && effective_required {
        return Some(unauthorized_response(&state.auth));
    }

    if is_approve_proposal {
        let task_id = parts[2];
        let actor = access.user().unwrap_or("human");
        let res = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            db::approve_task_proposal(&conn, task_id, actor, None)
        };
        return Some(match res {
            Ok(task) => {
                state.publish("task_updated", Some(json!({"task_id": task_id})));
                HttpResponse::json(200, task)
            }
            Err(e) => db_err_response(e),
        });
    }

    match (method, parts.as_slice()) {
        ("GET", ["api", "people"]) => {
            let public_url_configured = state.public_url.is_some();
            let effective_url = state
                .public_url
                .clone()
                .unwrap_or_else(|| request_base_url(req));
            let loopback = is_loopback_url(&effective_url);
            let warning = loopback
                .then(|| loopback_url_warning(&effective_url, public_url_configured));
            let res = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                db::list_people(&conn, None)
            };
            Some(match res {
                Ok(people) => HttpResponse::json(
                    200,
                    json!({
                        "people": people,
                        "sign_in_enabled": effective_required,
                        "public_url": state.public_url,
                        "public_url_configured": public_url_configured,
                        "is_loopback_url": loopback,
                        "warning": warning,
                    }),
                ),
                Err(e) => db_err_response(e),
            })
        }
        ("POST", ["api", "people", "invite"]) => {
            if !effective_required {
                return Some(HttpResponse::json(
                    409,
                    json!({
                        "code": "turn_on_sign_in_first",
                        "error": "Turn on sign-in before inviting people.",
                    }),
                ));
            }
            let body = match parse_json_object(req) {
                Ok(b) => b,
                Err(resp) => return Some(resp),
            };
            let override_url = match parse_optional_public_url_override(&body) {
                Ok(u) => u,
                Err(resp) => return Some(resp),
            };
            let invite_base = match resolve_invite_base_url(req, state, override_url.as_deref()) {
                Ok(b) => b,
                Err(resp) => return Some(resp),
            };
            let display_name = body.get("display_name").and_then(Value::as_str).unwrap_or("");
            let project_ids = string_vec_field(&body, "project_ids");
            let res = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                db::create_person_and_invite(&conn, display_name, &project_ids, None)
            };
            Some(match res {
                Ok(mut val) => {
                    let code = val["code"].as_str().unwrap_or("").to_string();
                    attach_invite_url_fields(&mut val, &invite_base, &code);
                    state.publish("person_invited", Some(json!({"person_id": val["person_id"]})));
                    HttpResponse::json(201, val)
                }
                Err(e) => db_err_response(e),
            })
        }
        ("POST", ["api", "people", person_id, "invite"]) => {
            if !effective_required {
                return Some(HttpResponse::json(
                    409,
                    json!({
                        "code": "turn_on_sign_in_first",
                        "error": "Turn on sign-in before inviting people.",
                    }),
                ));
            }
            let body = match parse_optional_json_object(req) {
                Ok(b) => b,
                Err(resp) => return Some(resp),
            };
            let override_url = match parse_optional_public_url_override(&body) {
                Ok(u) => u,
                Err(resp) => return Some(resp),
            };
            let invite_base = match resolve_invite_base_url(req, state, override_url.as_deref()) {
                Ok(b) => b,
                Err(resp) => return Some(resp),
            };
            let res = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                db::regenerate_person_invite(&conn, person_id, None)
            };
            Some(match res {
                Ok(mut val) => {
                    let code = val["code"].as_str().unwrap_or("").to_string();
                    attach_invite_url_fields(&mut val, &invite_base, &code);
                    HttpResponse::json(201, val)
                }
                Err(e) => db_err_response(e),
            })
        }
        ("PUT", ["api", "people", person_id, "projects"]) => {
            let body = match parse_json_object(req) {
                Ok(b) => b,
                Err(resp) => return Some(resp),
            };
            let project_ids = string_vec_field(&body, "project_ids");
            let res = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                db::set_person_projects(&conn, person_id, &project_ids, None)
            };
            Some(match res {
                Ok(val) => {
                    state.publish("person_updated", Some(json!({"person_id": person_id})));
                    HttpResponse::json(200, val)
                }
                Err(e) => db_err_response(e),
            })
        }
        ("DELETE", ["api", "people", person_id]) => {
            let res = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                db::remove_person(&conn, person_id, None)
            };
            Some(match res {
                Ok(val) => {
                    state.publish("person_removed", Some(json!({"person_id": person_id})));
                    HttpResponse::json(200, val)
                }
                Err(e) => db_err_response(e),
            })
        }
        _ => Some(HttpResponse::json(
            404,
            json!({"error": format!("Not found: {path}")}),
        )),
    }
}
