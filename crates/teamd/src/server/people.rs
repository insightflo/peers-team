//! Invited people join page and owner-only people management routes.

use super::*;

const JOIN_PAGE_HTML: &str = include_str!("join_page.html");

/// Strict Content-Security-Policy for `/me` (no `'unsafe-inline'`).
pub(super) const ME_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'; form-action 'self'";

const MAX_DEVICES_PER_PERSON: usize = 5;
const DEVICE_ONLINE_MS: i64 = 120_000;
const ME_ALLOWED_STATUSES: &[&str] = &["running", "blocked", "verifying", "queued"];
const ME_FORBIDDEN_STATUSES: &[&str] = &["verified", "done", "cancelled", "human_closed"];
const ME_TASK_NOT_FOUND_ERR: &str = "할일을 찾을 수 없습니다.";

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

fn with_me_headers(resp: HttpResponse) -> HttpResponse {
    resp.with_header("Cache-Control", "no-store")
        .with_header("X-Content-Type-Options", "nosniff")
}

fn with_me_page_security_headers(resp: HttpResponse) -> HttpResponse {
    with_me_headers(resp)
        .with_header("Content-Security-Policy", ME_CSP)
        .with_header("X-Frame-Options", "DENY")
        .with_header("Referrer-Policy", "no-referrer")
}

fn serve_me_asset(
    state: &ServerState,
    filename: &str,
    content_type: &str,
    embedded: &str,
) -> HttpResponse {
    if let Some(dir) = &state.web_dir {
        let candidate = dir.join(filename);
        if candidate.is_file() {
            if let Ok(bytes) = std::fs::read(&candidate) {
                return with_me_page_security_headers(HttpResponse {
                    status: 200,
                    content_type: Some(content_type.to_string()),
                    extra_headers: Vec::new(),
                    body: bytes,
                });
            }
        }
    }
    with_me_page_security_headers(HttpResponse {
        status: 200,
        content_type: Some(content_type.to_string()),
        extra_headers: Vec::new(),
        body: embedded.as_bytes().to_vec(),
    })
}

fn me_task_not_found() -> HttpResponse {
    with_me_headers(HttpResponse::json(
        404,
        json!({"error": ME_TASK_NOT_FOUND_ERR}),
    ))
}

fn allowed_project_set(person: &Value) -> HashSet<String> {
    person
        .get("allowed_projects")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn is_blank_device_char(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{200C}'
                | '\u{200D}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FE0F}'
                | '\u{FFA0}'
        )
}

fn has_forbidden_device_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
        )
}

fn validate_device_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() || name.chars().all(is_blank_device_char) {
        return Err("컴퓨터 이름을 입력해 주세요.".to_string());
    }
    if name.chars().count() > 80 {
        return Err("컴퓨터 이름은 80자 이하로 입력해 주세요.".to_string());
    }
    if name.chars().any(has_forbidden_device_char) {
        return Err("컴퓨터 이름에 제어 문자나 보이지 않는 서식 문자를 포함할 수 없습니다.".to_string());
    }
    Ok(name.to_string())
}

fn generate_member_host_id(display_name: &str) -> String {
    let slug: String = display_name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let trimmed = slug.trim_matches('-');
    let prefix: String = if trimmed.is_empty() {
        "member".to_string()
    } else {
        trimmed.chars().take(18).collect()
    };
    let suffix = generate_random_hex(3);
    format!("m-{prefix}-{suffix}")
}

fn build_mcp_config(req: &HttpRequest, state: &ServerState, raw_token: &str) -> (String, Value) {
    let base_url = state
        .public_url
        .clone()
        .unwrap_or_else(|| request_base_url(req));
    let mcp_url = format!("{base_url}/mcp");
    let mcp_config = json!({
        "mcpServers": {
            "peers-team": {
                "type": "http",
                "url": mcp_url,
                "headers": {
                    "Authorization": format!("Bearer {raw_token}")
                }
            }
        }
    });
    (mcp_url, mcp_config)
}

fn list_me_devices(conn: &Connection, person_id: &str, now: i64) -> Result<Vec<Value>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT host_id, display_name, status, last_seen_at, created_at
         FROM devices
         WHERE person_id = ?1 AND status != 'revoked'
         ORDER BY created_at DESC",
    )?;
    let rows = stmt
        .query_map([person_id], |r| {
            let host_id: String = r.get(0)?;
            let display_name: String = r.get(1)?;
            let status: String = r.get(2)?;
            let last_seen_at: Option<i64> = r.get(3)?;
            let created_at: i64 = r.get(4)?;
            let presence = if last_seen_at.is_some_and(|ts| now.saturating_sub(ts) <= DEVICE_ONLINE_MS) {
                "online"
            } else {
                "offline"
            };
            Ok(json!({
                "host_id": host_id,
                "display_name": display_name,
                "status": status,
                "presence": presence,
                "last_seen_at": last_seen_at,
                "created_at": created_at,
            }))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn load_project_names(conn: &Connection) -> HashMap<String, String> {
    conn.prepare("SELECT project_id, name FROM projects")
        .and_then(|mut stmt| {
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            rows.collect::<Result<HashMap<_, _>, _>>()
        })
        .unwrap_or_default()
}

struct ActorNameLookup {
    people: HashMap<String, String>,
    devices: HashMap<String, String>,
    members: HashMap<String, String>,
}

impl ActorNameLookup {
    fn load(conn: &Connection) -> Self {
        let people = conn
            .prepare("SELECT person_id, display_name FROM people")
            .and_then(|mut stmt| {
                let rows =
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                rows.collect::<Result<HashMap<_, _>, _>>()
            })
            .unwrap_or_default();
        let devices = conn
            .prepare("SELECT host_id, display_name FROM devices")
            .and_then(|mut stmt| {
                let rows =
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                rows.collect::<Result<HashMap<_, _>, _>>()
            })
            .unwrap_or_default();
        let members = conn
            .prepare("SELECT peer_id, display_name FROM members")
            .and_then(|mut stmt| {
                let rows =
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                rows.collect::<Result<HashMap<_, _>, _>>()
            })
            .unwrap_or_default();
        Self {
            people,
            devices,
            members,
        }
    }

    fn resolve_person(&self, id: &str) -> Option<&str> {
        match id {
            "human" | "owner" => Some("대표"),
            "teamd" | "system" => Some("시스템"),
            _ => self
                .people
                .get(id)
                .map(String::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        }
    }

    fn resolve_agent(&self, id: &str) -> Option<&str> {
        self.devices
            .get(id)
            .or_else(|| self.members.get(id))
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn resolve_any(&self, id: &str) -> Option<&str> {
        let id = id.trim();
        if id.is_empty() {
            return None;
        }
        match id {
            "human" | "owner" => Some("대표"),
            "teamd" | "system" => Some("시스템"),
            _ => self
                .people
                .get(id)
                .or_else(|| self.devices.get(id))
                .or_else(|| self.members.get(id))
                .map(String::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        }
    }

    fn resolve_assignee_name(&self, task: &Value) -> Option<String> {
        if task.get("assignee_kind").and_then(Value::as_str) == Some("human") {
            let pid = task
                .get("assignee_person_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            return self
                .resolve_person(pid)
                .map(str::to_string)
                .or_else(|| Some(pid.to_string()));
        }
        let aid = task
            .get("assignee_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        self.resolve_agent(aid)
            .map(str::to_string)
            .or_else(|| Some(aid.to_string()))
    }
}

fn attach_assignee_name(
    task: &mut Value,
    names: &ActorNameLookup,
    actor_names: Option<&mut Map<String, Value>>,
) {
    let Some(resolved) = names.resolve_assignee_name(task) else {
        return;
    };
    let ref_id = if task.get("assignee_kind").and_then(Value::as_str) == Some("human") {
        task.get("assignee_person_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    } else {
        task.get("assignee_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    if let Some(obj) = task.as_object_mut() {
        obj.insert("assignee_name".into(), Value::String(resolved.clone()));
    }
    if let (Some(map), Some(id)) = (actor_names, ref_id) {
        map.insert(id, Value::String(resolved));
    }
}

fn enrich_me_task_timeline(payload: &mut Value, names: &ActorNameLookup) {
    let mut actor_names = Map::new();
    actor_names.insert("human".into(), Value::String("대표".into()));
    actor_names.insert("teamd".into(), Value::String("시스템".into()));

    if let Some(task_obj) = payload.get_mut("task") {
        attach_assignee_name(task_obj, names, Some(&mut actor_names));
    }
    if let Some(Value::Array(comments)) = payload.get_mut("comments") {
        for entry in comments.iter_mut() {
            if let Some(obj) = entry.as_object_mut() {
                let author = obj
                    .get("author")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if let Some(id) = author {
                    let display = names.resolve_any(&id).unwrap_or(&id).to_string();
                    obj.insert("author_name".into(), Value::String(display.clone()));
                    actor_names.insert(id, Value::String(display));
                }
            }
        }
    }
    if let Some(Value::Array(audit)) = payload.get_mut("audit") {
        for entry in audit.iter_mut() {
            if let Some(obj) = entry.as_object_mut() {
                let actor = obj
                    .get("actor")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if let Some(id) = actor {
                    let display = names.resolve_any(&id).unwrap_or(&id).to_string();
                    obj.insert("actor_name".into(), Value::String(display.clone()));
                    actor_names.insert(id, Value::String(display));
                }
            }
        }
    }
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("actor_names".into(), Value::Object(actor_names));
    }
}

fn attach_return_feedback(conn: &Connection, task: &mut Value, names: &ActorNameLookup) {
    let Some(task_id) = task
        .get("task_id")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    if task.get("status").and_then(Value::as_str) != Some("running") {
        return;
    }
    if let Ok(Some(mut rf)) = db::latest_member_return_feedback(conn, &task_id) {
        if let Some(obj) = rf.as_object_mut() {
            if let Some(by_raw) = obj.get("by").and_then(Value::as_str).map(str::to_string) {
                let display = names.resolve_any(&by_raw).unwrap_or(&by_raw).to_string();
                obj.insert("by".into(), Value::String(display));
            }
        }
        if let Some(tobj) = task.as_object_mut() {
            tobj.insert("return_feedback".into(), rf);
        }
    }
}

fn attach_project_name(task: &mut Value, names: &HashMap<String, String>) {
    let Some(obj) = task.as_object_mut() else {
        return;
    };
    let pid = obj.get("project_id").and_then(Value::as_str).unwrap_or("");
    let pname = names
        .get(pid)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(pid)
        .to_string();
    obj.insert("project_name".into(), Value::String(pname));
}

fn is_assigned_to_person(task: &Value, person_id: &str) -> bool {
    task.get("assignee_kind").and_then(Value::as_str) == Some("human")
        && task.get("assignee_person_id").and_then(Value::as_str) == Some(person_id)
}

fn load_visible_me_task(
    conn: &Connection,
    allowed: &HashSet<String>,
    person_id: &str,
    task_id: &str,
) -> Option<Value> {
    let task = db::get_task(conn, task_id).ok().flatten()?;
    let pid = task.get("project_id").and_then(Value::as_str).unwrap_or("");
    if !allowed.contains(pid) || !mcp::member::task_visible_to_member(&task, person_id) {
        return None;
    }
    Some(task)
}

fn stamp_me_transition_audit(
    conn: &Connection,
    task_id: &str,
    person_id: &str,
    to_status: &str,
    reason: Option<&str>,
) -> Result<(), DbError> {
    let mut detail_patch = json!({
        "person_id": person_id,
        "via": "me_web",
    });
    if let Some(r) = reason {
        detail_patch["reason"] = Value::String(r.to_string());
    }
    let patch_str = detail_patch.to_string();
    conn.execute(
        "UPDATE task_audit
         SET detail = json_patch(COALESCE(detail, '{}'), ?1)
         WHERE seq = (
             SELECT seq FROM task_audit
             WHERE task_id = ?2 AND event = 'transition'
               AND json_extract(detail, '$.to') = ?3
             ORDER BY seq DESC LIMIT 1
         )",
        rusqlite::params![patch_str, task_id, to_status],
    )?;
    Ok(())
}

/// Route handler for `/api/me` and `/api/me/*`, strictly scoped to `teamd_me_session`.
pub(super) fn handle_me_route(
    req: &HttpRequest,
    state: &ServerState,
    raw_token: &str,
    person: Value,
) -> HttpResponse {
    let person_id = person["person_id"].as_str().unwrap_or("").to_string();
    let allowed = allowed_project_set(&person);
    let parts = path_segments(&req.path);

    match (req.method.as_str(), parts.as_slice()) {
        ("GET", ["api", "me"]) => with_me_headers(HttpResponse::json(
            200,
            json!({
                "person_id": person["person_id"],
                "display_name": person["display_name"],
                "allowed_projects": person["allowed_projects"],
                "max_devices": MAX_DEVICES_PER_PERSON,
            }),
        )),
        ("POST", ["api", "me", "logout"]) => {
            let revoked = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                db::revoke_person_session(&conn, raw_token, db::now_ms())
            };
            if let Err(e) = revoked {
                return with_me_headers(db_err_response(e));
            }
            with_me_headers(
                HttpResponse::json(200, json!({"ok": true}))
                    .with_header("Set-Cookie", clear_me_session_cookie(is_https_request(req))),
            )
        }
        ("GET", ["api", "me", "tasks"]) => {
            let filter_project = req
                .query_param("project_id")
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let filter_status = req
                .query_param("status")
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(pid) = filter_project {
                if !allowed.contains(pid) {
                    return with_me_headers(HttpResponse::json(200, json!({"tasks": []})));
                }
            }
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let devices = match list_me_devices(&conn, &person_id, db::now_ms()) {
                Ok(d) => d,
                Err(e) => return with_me_headers(db_err_response(e)),
            };
            let own_hosts: HashSet<String> = devices
                .iter()
                .filter_map(|d| d["host_id"].as_str().map(str::to_string))
                .collect();
            let all = match db::list_tasks_filtered(
                &conn,
                &db::TaskFilter {
                    project_id: filter_project,
                    status: filter_status,
                    ..Default::default()
                },
            ) {
                Ok(v) => v,
                Err(e) => return with_me_headers(db_err_response(e)),
            };
            let project_names = load_project_names(&conn);
            let actor_names = ActorNameLookup::load(&conn);
            let tasks: Vec<Value> = all
                .into_iter()
                .filter(|t| {
                    let tp = t.get("project_id").and_then(Value::as_str).unwrap_or("");
                    if !allowed.contains(tp) || !mcp::member::task_visible_to_member(t, &person_id)
                    {
                        return false;
                    }
                    if is_assigned_to_person(t, &person_id) {
                        return true;
                    }
                    if t.get("assignee_kind").and_then(Value::as_str) == Some("human") {
                        return false;
                    }
                    let assignee_id = t.get("assignee_id").and_then(Value::as_str).unwrap_or("");
                    let assignee_host = t.get("assignee_host").and_then(Value::as_str).unwrap_or("");
                    (!assignee_id.is_empty() && own_hosts.contains(assignee_id))
                        || (!assignee_host.is_empty() && own_hosts.contains(assignee_host))
                })
                .map(|t| {
                    let mut masked = mcp::member::mask_hidden_deps(&conn, &allowed, &person_id, t);
                    attach_project_name(&mut masked, &project_names);
                    attach_assignee_name(&mut masked, &actor_names, None);
                    attach_return_feedback(&conn, &mut masked, &actor_names);
                    masked
                })
                .collect();
            with_me_headers(HttpResponse::json(200, json!({"tasks": tasks})))
        }
        ("GET", ["api", "me", "tasks", task_id]) => {
            let limit = match req
                .query_param("limit")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => match raw.parse::<i64>() {
                    Ok(n) => n.clamp(1, MAX_TIMELINE_LIMIT as i64) as usize,
                    Err(_) => {
                        return with_me_headers(HttpResponse::json(
                            400,
                            json!({"error": "limit must be a valid integer."}),
                        ))
                    }
                },
                None => DEFAULT_TIMELINE_LIMIT,
            };
            let offset = match req
                .query_param("offset")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => match raw.parse::<i64>() {
                    Ok(n) if n >= 0 => Some(n as usize),
                    _ => {
                        return with_me_headers(HttpResponse::json(
                            400,
                            json!({"error": "offset must be a non-negative integer."}),
                        ))
                    }
                },
                None => None,
            };
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let Some(mut payload) = mcp::member::build_member_task_timeline(
                &conn,
                &state.evidence_dir,
                &allowed,
                &person_id,
                task_id,
                limit,
                offset,
            ) else {
                return me_task_not_found();
            };
            let project_names = load_project_names(&conn);
            let actor_names = ActorNameLookup::load(&conn);
            if let Some(task_obj) = payload.get_mut("task") {
                attach_project_name(task_obj, &project_names);
                attach_return_feedback(&conn, task_obj, &actor_names);
            }
            enrich_me_task_timeline(&mut payload, &actor_names);
            with_me_headers(HttpResponse::json(200, payload))
        }
        ("POST", ["api", "me", "tasks", task_id, "status"]) => {
            let body = match parse_json_object(req) {
                Ok(b) => b,
                Err(resp) => return with_me_headers(resp),
            };
            let new_status = body
                .get("status")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            if new_status.is_empty() {
                return with_me_headers(HttpResponse::json(
                    400,
                    json!({"error": "status 값을 지정해 주세요."}),
                ));
            }
            let raw_reason = body
                .get("reason")
                .or_else(|| body.get("block_reason"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let expected_version = match body.get("expected_version") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_i64() {
                    Some(n) if n >= 1 => Some(n),
                    _ => {
                        return with_me_headers(HttpResponse::json(
                            400,
                            json!({"error": "expected_version must be an integer >= 1."}),
                        ))
                    }
                },
            };

            let updated_resp = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                let Some(task) = load_visible_me_task(&conn, &allowed, &person_id, task_id) else {
                    return me_task_not_found();
                };
                if !is_assigned_to_person(&task, &person_id) {
                    return with_me_headers(HttpResponse::json(
                        403,
                        json!({"error": "본인에게 맡겨진 할일의 상태만 바꿀 수 있습니다."}),
                    ));
                }
                if ME_FORBIDDEN_STATUSES.contains(&new_status.as_str()) {
                    return with_me_headers(HttpResponse::json(
                        403,
                        json!({"error": "완료·확인·취소 상태는 대표님만 변경할 수 있습니다. '확인 기다림(verifying)'으로 옮겨 주세요."}),
                    ));
                }
                if !ME_ALLOWED_STATUSES.contains(&new_status.as_str()) {
                    return with_me_headers(HttpResponse::json(
                        400,
                        json!({"error": format!("허용되지 않는 상태입니다: {new_status}")}),
                    ));
                }
                let cur_status = task.get("status").and_then(Value::as_str).unwrap_or("");
                if ME_FORBIDDEN_STATUSES.contains(&cur_status) {
                    return with_me_headers(HttpResponse::json(
                        409,
                        json!({"error": format!("이미 닫히거나 확인된 할일({cur_status})은 바꿀 수 없습니다.")}),
                    ));
                }
                if db::is_unapproved_proposal(&task) {
                    return with_me_headers(HttpResponse::json(
                        409,
                        json!({"error": "승인 대기 중인 제안은 먼저 대표님의 승인이 필요합니다."}),
                    ));
                }
                if new_status == "blocked" {
                    let Some(reason) = raw_reason else {
                        return with_me_headers(HttpResponse::json(
                            400,
                            json!({"error": "막힌 이유를 입력해 주세요."}),
                        ));
                    };
                    if let Err(msg) =
                        validate_byte_size("block reason", reason.len(), MAX_COMMENT_BODY_BYTES)
                    {
                        return with_me_headers(payload_too_large_response(msg));
                    }
                }
                let result = db::with_transaction(&conn, |c| {
                    if let Some(ev) = expected_version {
                        let cur_ver: i64 = c.query_row(
                            "SELECT version FROM tasks WHERE task_id = ?1",
                            [task_id],
                            |r| r.get(0),
                        )?;
                        if cur_ver != ev {
                            return Err(DbError::Conflict(format!(
                                "Version mismatch for {task_id}: expected {ev}, got {cur_ver}"
                            )));
                        }
                    }
                    let transitioned = db::transition_task(
                        c,
                        task_id,
                        &new_status,
                        &person_id,
                        None,
                        None,
                        None,
                    )?;
                    if new_status == "verifying" {
                        mcp::claim::stamp_verifying_handover_person(
                            c,
                            task_id,
                            &person_id,
                            "me_web",
                        )?;
                    } else if new_status == "blocked" {
                        let reason = raw_reason.unwrap_or("");
                        stamp_me_transition_audit(c, task_id, &person_id, &new_status, Some(reason))?;
                        let _ = db::add_task_comment(
                            c,
                            task_id,
                            &person_id,
                            reason,
                            None,
                            None,
                            Some("blocker"),
                        )?;
                    } else {
                        stamp_me_transition_audit(c, task_id, &person_id, &new_status, None)?;
                    }
                    Ok(db::get_task(c, task_id)?.unwrap_or(transitioned))
                });
                match result {
                    Ok(t) => {
                        let project_names = load_project_names(&conn);
                        let actor_names = ActorNameLookup::load(&conn);
                        let mut masked = mcp::member::mask_hidden_deps(&conn, &allowed, &person_id, t);
                        attach_project_name(&mut masked, &project_names);
                        attach_assignee_name(&mut masked, &actor_names, None);
                        masked
                    }
                    Err(e) => return with_me_headers(db_err_response(e)),
                }
            };
            state.publish(
                "task_transition",
                Some(json!({
                    "task_id": task_id,
                    "status": updated_resp["status"],
                })),
            );
            with_me_headers(HttpResponse::json(
                200,
                json!({"ok": true, "task": updated_resp}),
            ))
        }
        ("POST", ["api", "me", "tasks", task_id, "comments"]) => {
            let body = match parse_json_object(req) {
                Ok(b) => b,
                Err(resp) => return with_me_headers(resp),
            };
            let raw_body = match body.get("body").or_else(|| body.get("text")) {
                Some(Value::String(s)) => s,
                _ => {
                    return with_me_headers(HttpResponse::json(
                        400,
                        json!({"error": "댓글 내용을 입력해 주세요."}),
                    ))
                }
            };
            if let Err(msg) =
                validate_byte_size("comment body", raw_body.len(), MAX_COMMENT_BODY_BYTES)
            {
                return with_me_headers(payload_too_large_response(msg));
            }
            let comment_body = raw_body.trim();
            if comment_body.is_empty() {
                return with_me_headers(HttpResponse::json(
                    400,
                    json!({"error": "댓글 내용을 입력해 주세요."}),
                ));
            }
            let entry_kind = match body.get("entry_kind") {
                None | Some(Value::Null) => "comment",
                Some(Value::String(s)) => match s.trim() {
                    "" | "comment" => "comment",
                    "blocker" => "blocker",
                    _ => {
                        return with_me_headers(HttpResponse::json(
                            400,
                            json!({"error": "entry_kind는 comment 또는 blocker만 허용됩니다."}),
                        ))
                    }
                },
                Some(_) => {
                    return with_me_headers(HttpResponse::json(
                        400,
                        json!({"error": "entry_kind는 comment 또는 blocker만 허용됩니다."}),
                    ))
                }
            };
            let comment = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                if load_visible_me_task(&conn, &allowed, &person_id, task_id).is_none() {
                    return me_task_not_found();
                }
                match db::add_task_comment(
                    &conn,
                    task_id,
                    &person_id,
                    comment_body,
                    None,
                    None,
                    Some(entry_kind),
                ) {
                    Ok(c) => c,
                    Err(e) => return with_me_headers(db_err_response(e)),
                }
            };
            state.publish("task_comment", Some(json!({"task_id": task_id})));
            with_me_headers(HttpResponse::json(
                201,
                json!({"ok": true, "comment": comment}),
            ))
        }
        ("POST", ["api", "me", "tasks", task_id, "hand-to-my-agent"]) => {
            let body = match parse_optional_json_object(req) {
                Ok(b) => b,
                Err(resp) => return with_me_headers(resp),
            };
            let requested_host = body
                .get("host_id")
                .or_else(|| body.get("assignee_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            let (target_host, updated_task) = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                let Some(task) = load_visible_me_task(&conn, &allowed, &person_id, task_id) else {
                    return me_task_not_found();
                };
                if !is_assigned_to_person(&task, &person_id) {
                    return with_me_headers(HttpResponse::json(
                        403,
                        json!({"error": "본인에게 맡겨진 할일만 내 에이전트에게 넘길 수 있습니다."}),
                    ));
                }
                let prev_status = task
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if ME_FORBIDDEN_STATUSES.contains(&prev_status.as_str()) {
                    return with_me_headers(HttpResponse::json(
                        409,
                        json!({"error": format!("이미 닫히거나 확인된 할일({prev_status})은 넘길 수 없습니다.")}),
                    ));
                }
                if db::is_unapproved_proposal(&task) {
                    return with_me_headers(HttpResponse::json(
                        409,
                        json!({"error": "승인 대기 중인 제안은 먼저 대표님의 승인이 필요합니다."}),
                    ));
                }
                let target_host = match requested_host {
                    Some(ref host_id) => {
                        let row: Option<(String, Option<String>)> = conn
                            .query_row(
                                "SELECT status, person_id FROM devices WHERE host_id = ?1",
                                [host_id],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .ok();
                        match row {
                            None => {
                                return with_me_headers(HttpResponse::json(
                                    400,
                                    json!({"error": "선택한 에이전트 기기를 찾을 수 없습니다."}),
                                ))
                            }
                            Some((ref status, _)) if status == "revoked" => {
                                return with_me_headers(HttpResponse::json(
                                    400,
                                    json!({"error": "해제된 에이전트 기기에는 넘길 수 없습니다."}),
                                ))
                            }
                            Some((_, Some(ref owner))) if owner == &person_id => host_id.clone(),
                            Some(_) => {
                                return with_me_headers(HttpResponse::json(
                                    403,
                                    json!({"error": "다른 사람의 에이전트 기기에는 할일을 넘길 수 없습니다."}),
                                ))
                            }
                        }
                    }
                    None => {
                        let own: Option<String> = conn
                            .query_row(
                                "SELECT host_id FROM devices
                                 WHERE person_id = ?1 AND status != 'revoked'
                                 ORDER BY (last_seen_at IS NULL), last_seen_at DESC, created_at DESC
                                 LIMIT 1",
                                [&person_id],
                                |r| r.get(0),
                            )
                            .ok();
                        match own {
                            Some(h) => h,
                            None => {
                                return with_me_headers(HttpResponse::json(
                                    400,
                                    json!({"error": "연결된 내 에이전트 기기가 없습니다. 먼저 '내 에이전트 연결' 탭에서 기기를 연결해 주세요."}),
                                ))
                            }
                        }
                    }
                };
                let now = db::now_ms();
                let res = db::with_transaction(&conn, |c| {
                    c.execute(
                        "INSERT INTO members (
                            peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at
                         )
                         SELECT host_id, host_id, host_id, display_name, 'coder', '[]', 1, 1, ?2
                         FROM devices WHERE host_id = ?1
                         ON CONFLICT(peer_id) DO UPDATE SET active = 1 WHERE members.host_id = excluded.host_id",
                        rusqlite::params![target_host, now],
                    )?;
                    c.execute(
                        "UPDATE tasks
                         SET assignee_kind = 'agent',
                             assignee_person_id = NULL,
                             assignee_id = ?1,
                             lease_until = NULL,
                             updated_at = ?2,
                             version = version + 1
                         WHERE task_id = ?3",
                        rusqlite::params![target_host, now, task_id],
                    )?;
                    let detail = json!({
                        "from_person_id": person_id,
                        "to_host_id": target_host,
                        "previous_status": prev_status,
                        "status": prev_status,
                        "via": "me_web",
                    })
                    .to_string();
                    c.execute(
                        "INSERT INTO task_audit (task_id, at, actor, event, detail)
                         VALUES (?1, ?2, ?3, 'handed_to_agent', ?4)",
                        rusqlite::params![task_id, now, person_id, detail],
                    )?;
                    db::get_task(c, task_id)?
                        .ok_or_else(|| DbError::NotFound(ME_TASK_NOT_FOUND_ERR.to_string()))
                });
                match res {
                    Ok(t) => {
                        let project_names = load_project_names(&conn);
                        let actor_names = ActorNameLookup::load(&conn);
                        let mut masked = mcp::member::mask_hidden_deps(&conn, &allowed, &person_id, t);
                        attach_project_name(&mut masked, &project_names);
                        attach_assignee_name(&mut masked, &actor_names, None);
                        (target_host, masked)
                    }
                    Err(e) => return with_me_headers(db_err_response(e)),
                }
            };
            state.publish(
                "task_updated",
                Some(json!({"task_id": task_id, "handed_to_host": target_host})),
            );
            with_me_headers(HttpResponse::json(
                200,
                json!({
                    "ok": true,
                    "host_id": target_host,
                    "task": updated_task,
                }),
            ))
        }
        ("GET", ["api", "me", "devices"]) => {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match list_me_devices(&conn, &person_id, db::now_ms()) {
                Ok(devices) => with_me_headers(HttpResponse::json(
                    200,
                    json!({
                        "devices": devices,
                        "max_devices": MAX_DEVICES_PER_PERSON,
                    }),
                )),
                Err(e) => with_me_headers(db_err_response(e)),
            }
        }
        ("POST", ["api", "me", "devices"]) => {
            let body = match parse_json_object(req) {
                Ok(b) => b,
                Err(resp) => return with_me_headers(resp),
            };
            let raw_name = body
                .get("computer_name")
                .or_else(|| body.get("display_name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let computer_name = match validate_device_name(raw_name) {
                Ok(n) => n,
                Err(msg) => {
                    return with_me_headers(HttpResponse::json(400, json!({"error": msg})))
                }
            };
            let raw_token = format!("{}{}", db::MEMBER_TOKEN_PREFIX, generate_random_hex(24));
            let token_hash = db::hash_member_token(&raw_token);
            let now = db::now_ms();
            let (host_id, devices) = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                let res = db::with_transaction(&conn, |c| {
                    let status: Option<String> = c
                        .query_row(
                            "SELECT status FROM people WHERE person_id = ?1",
                            [&person_id],
                            |r| r.get(0),
                        )
                        .ok();
                    if status.as_deref() != Some("active") {
                        return Err(DbError::Conflict("활성화된 팀원만 기기를 연결할 수 있습니다.".to_string()));
                    }
                    let count: i64 = c.query_row(
                        "SELECT COUNT(*) FROM devices WHERE person_id = ?1 AND status != 'revoked'",
                        [&person_id],
                        |r| r.get(0),
                    )?;
                    if count as usize >= MAX_DEVICES_PER_PERSON {
                        return Err(DbError::Conflict(format!(
                            "에이전트 기기는 최대 {MAX_DEVICES_PER_PERSON}대까지 연결할 수 있습니다. (현재 {count}/{MAX_DEVICES_PER_PERSON}대)"
                        )));
                    }
                    let mut host_id = generate_member_host_id(&computer_name);
                    while c
                        .query_row("SELECT 1 FROM devices WHERE host_id = ?1", [&host_id], |_| Ok(()))
                        .is_ok()
                    {
                        host_id = generate_member_host_id(&computer_name);
                    }
                    c.execute(
                        "INSERT INTO devices (
                            host_id, display_name, tailscale_ip, token_hash, status, last_seen_at, created_at, person_id
                         ) VALUES (?1, ?2, NULL, ?3, 'active', ?4, ?4, ?5)",
                        rusqlite::params![host_id, computer_name, token_hash, now, person_id],
                    )?;
                    c.execute(
                        "INSERT INTO members (
                            peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at
                         ) VALUES (?1, ?1, ?1, ?2, 'coder', '[]', 1, 1, ?3)",
                        rusqlite::params![host_id, computer_name, now],
                    )?;
                    let devices = list_me_devices(c, &person_id, now)?;
                    Ok((host_id, devices))
                });
                match res {
                    Ok(pair) => pair,
                    Err(e) => return with_me_headers(db_err_response(e)),
                }
            };
            let (mcp_url, mcp_config) = build_mcp_config(req, state, &raw_token);
            state.publish(
                "person_device_added",
                Some(json!({"person_id": person_id, "host_id": host_id})),
            );
            with_me_headers(HttpResponse::json(
                201,
                json!({
                    "person_id": person_id,
                    "host_id": host_id,
                    "display_name": computer_name,
                    "token": raw_token,
                    "mcp_url": mcp_url,
                    "mcp_config": mcp_config,
                    "devices": devices,
                    "max_devices": MAX_DEVICES_PER_PERSON,
                }),
            ))
        }
        _ => with_me_headers(HttpResponse::json(
            404,
            json!({"error": format!("Not found: {}", req.path)}),
        )),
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

    if method == "GET" {
        match path {
            "/me" => {
                return Some(serve_me_asset(
                    state,
                    "me.html",
                    "text/html; charset=utf-8",
                    EMBEDDED_ME_HTML,
                ))
            }
            "/me.css" => {
                return Some(serve_me_asset(
                    state,
                    "me.css",
                    "text/css; charset=utf-8",
                    EMBEDDED_ME_CSS,
                ))
            }
            "/me.js" => {
                return Some(serve_me_asset(
                    state,
                    "me.js",
                    "application/javascript; charset=utf-8",
                    EMBEDDED_ME_JS,
                ))
            }
            _ => {}
        }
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
        enum DeviceRedeemErr {
            Invite(DbError),
            Session(DbError),
        }
        let redeemed = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::redeem_person_invite(&conn, code, computer_name, None) {
                Ok(val) => {
                    let person_id = val["person_id"].as_str().unwrap_or("").to_string();
                    match db::create_person_session(&conn, &person_id, db::now_ms()) {
                        Ok((raw_session_token, _)) => Ok((val, raw_session_token)),
                        Err(e) => Err(DeviceRedeemErr::Session(e)),
                    }
                }
                Err(e) => Err(DeviceRedeemErr::Invite(e)),
            }
        };
        return Some(match redeemed {
            Ok((mut val, raw_session_token)) => {
                state.rate_limiter.clear(&rate_key);
                let token = val["token"].as_str().unwrap_or("").to_string();
                let (mcp_url, mcp_config) = build_mcp_config(req, state, &token);
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("mcp_url".into(), Value::String(mcp_url));
                    obj.insert("mcp_config".into(), mcp_config);
                    obj.insert("redirect".into(), Value::String("/me".to_string()));
                    obj.insert("web_session_created".into(), Value::Bool(true));
                }
                let cookie = issue_me_session_cookie(&raw_session_token, is_https_request(req));
                state.publish("person_joined", Some(json!({"person_id": val["person_id"]})));
                HttpResponse::json(201, val)
                    .with_header("Set-Cookie", cookie)
                    .with_header("Cache-Control", "no-store")
            }
            Err(DeviceRedeemErr::Session(e)) => db_err_response(e),
            Err(DeviceRedeemErr::Invite(DbError::Validation(msg))) => {
                HttpResponse::json(400, json!({"error": msg}))
            }
            Err(DeviceRedeemErr::Invite(_)) => {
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
            let idem_key = match extract_idempotency_key(req, &body) {
                Ok(k) => k,
                Err(resp) => return Some(resp),
            };
            let req_hash = idem_key
                .as_ref()
                .map(|_| db::canonical_request_hash(&body));
            let scope = idempotency_scope("POST /api/people/invite", access);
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
                if let (Some(k), Some(h)) = (idem_key.as_deref(), req_hash.as_deref()) {
                    match check_idempotency(&conn, &scope, k, h) {
                        Ok(Some(resp)) => return Some(resp),
                        Err(resp) => return Some(resp),
                        Ok(None) => {}
                    }
                }
                let mut val = match db::create_person_and_invite(&conn, display_name, &project_ids, None) {
                    Ok(v) => v,
                    Err(e) => return Some(db_err_response(e)),
                };
                let code = val["code"].as_str().unwrap_or("").to_string();
                attach_invite_url_fields(&mut val, &invite_base, &code);
                if let (Some(k), Some(h)) = (idem_key.as_deref(), req_hash.as_deref()) {
                    // Security: never store raw plaintext invite code or join_url.
                    let mut sanitized = val.clone();
                    if let Some(obj) = sanitized.as_object_mut() {
                        obj.remove("code");
                        obj.remove("join_url");
                        obj.insert("idempotent".into(), Value::Bool(true));
                        obj.insert("code_already_issued".into(), Value::Bool(true));
                    }
                    if let Err(e) = save_idempotency(&conn, &scope, k, h, 201, &sanitized) {
                        return Some(db_err_response(e));
                    }
                }
                Ok::<Value, DbError>(val)
            };
            Some(match res {
                Ok(val) => {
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
