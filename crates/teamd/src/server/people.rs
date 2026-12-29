//! Invited people join page and owner-only people management routes.

use super::*;

const JOIN_PAGE_HTML: &str = include_str!("join_page.html");

fn request_base_url(req: &HttpRequest) -> String {
    let host = req.header("host").map(str::trim).filter(|s| !s.is_empty()).unwrap_or("localhost:8787");
    let scheme = if is_https_request(req) { "https" } else { "http" };
    format!("{scheme}://{host}")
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
                let mcp_url = format!("{}/mcp", request_base_url(req));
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
            let display_name = body.get("display_name").and_then(Value::as_str).unwrap_or("");
            let project_ids = string_vec_field(&body, "project_ids");
            let res = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                db::create_person_and_invite(&conn, display_name, &project_ids, None)
            };
            Some(match res {
                Ok(mut val) => {
                    let code = val["code"].as_str().unwrap_or("").to_string();
                    let join_url = format!("{}/join#{code}", request_base_url(req));
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("join_url".into(), Value::String(join_url));
                    }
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
            let res = {
                let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                db::regenerate_person_invite(&conn, person_id, None)
            };
            Some(match res {
                Ok(mut val) => {
                    let code = val["code"].as_str().unwrap_or("").to_string();
                    let join_url = format!("{}/join#{code}", request_base_url(req));
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("join_url".into(), Value::String(join_url));
                    }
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
