//! peers-bridge broker HTTP client, message formatters, and SQLite sync helpers.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Default task lease duration (10 minutes in milliseconds).
pub const LEASE_DURATION_MS: i64 = 10 * 60 * 1000;

/// Error returned by [`BrokerClient`] or broker DB sync operations.
#[derive(Debug, Clone)]
pub struct BrokerError {
    pub message: String,
    pub status_code: Option<u16>,
}

impl BrokerError {
    pub fn new(message: impl Into<String>, status_code: Option<u16>) -> Self {
        Self {
            message: message.into(),
            status_code,
        }
    }
}

impl std::fmt::Display for BrokerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for BrokerError {}

fn parse_scope_globs(raw: Option<&Value>) -> Vec<String> {
    match raw {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => {
            if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(s) {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            } else {
                vec![s.trim().to_string()]
            }
        }
        _ => Vec::new(),
    }
}

/// Convert Unix epoch seconds to UTC `(year, month, day)` using Howard Hinnant's civil algorithm.
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // [0, 399]
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

fn format_due_date(due_at: Option<&Value>) -> String {
    let Some(val) = due_at else {
        return "미정".to_string();
    };
    if val.is_null() {
        return "미정".to_string();
    }
    let ts_opt = val
        .as_i64()
        .or_else(|| val.as_str().and_then(|s| s.trim().parse::<i64>().ok()));
    if let Some(ts) = ts_opt {
        let secs = if ts.abs() > 10_000_000_000 {
            ts.div_euclid(1000)
        } else {
            ts
        };
        let days = secs.div_euclid(86_400);
        let (y, m, d) = civil_from_days(days);
        return format!("{y:04}-{m:02}-{d:02}");
    }
    match val {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn str_field<'a>(obj: &'a Value, key: &str) -> &'a str {
    obj.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Format a structured task assignment message for peers-bridge.
pub fn format_task_dispatch_message(
    task: &Value,
    area: &Value,
    area_adrs: &[Value],
    milestone: Option<&Value>,
) -> String {
    let task_id = str_field(task, "task_id");
    let title = str_field(task, "title");
    let area_name = {
        let n = str_field(area, "name");
        if !n.is_empty() {
            n
        } else {
            str_field(area, "area_id")
        }
    };
    let branch = {
        let b = str_field(task, "branch");
        if !b.is_empty() {
            b
        } else {
            str_field(area, "branch")
        }
    };
    let scope_globs = parse_scope_globs(area.get("scope_globs"));
    let scope_text = if scope_globs.is_empty() {
        "(none)".to_string()
    } else {
        scope_globs.join(", ")
    };
    let fork_id = {
        let f = str_field(task, "fork_id");
        if !f.is_empty() {
            f
        } else {
            "<생성한 fork_id>"
        }
    };

    let mut lines = vec![
        format!("[task:{task_id}]"),
        format!("제목: {title}"),
        format!("영역: {area_name}"),
        format!("브랜치: {branch}"),
        format!("scope_globs: {scope_text}"),
        String::new(),
        "PR 본문 필수 메타 계약:".to_string(),
        format!("task_id: {task_id}"),
        format!("fork_id: {fork_id}"),
        format!("area: {area_name}"),
    ];

    if let Some(ms) = milestone {
        let ms_title = str_field(ms, "title");
        let ms_due = format_due_date(ms.get("due_at"));
        let ms_criteria = str_field(ms, "goal_criteria");
        lines.push(String::new());
        lines.push("## 마일스톤 목표".to_string());
        lines.push(format!("제목: {ms_title}"));
        lines.push(format!("마감일: {ms_due}"));
        lines.push(format!("완료 기준: {ms_criteria}"));
    }

    let confirmed_adrs: Vec<&Value> = area_adrs
        .iter()
        .filter(|adr| {
            str_field(adr, "status") == "resolved"
                && matches!(str_field(adr, "kind"), "agreement" | "decision")
        })
        .collect();

    if !confirmed_adrs.is_empty() {
        lines.push(String::new());
        lines.push("확정 합의(ADR):".to_string());
        for adr in confirmed_adrs {
            let tid = str_field(adr, "thread_id");
            let adr_title = str_field(adr, "title");
            let resolution = str_field(adr, "resolution");
            let mut summary = format!("- [{tid}] {adr_title}");
            if !resolution.is_empty() {
                summary.push_str(" -> ");
                summary.push_str(resolution);
            }
            lines.push(summary);
        }
    }

    lines.join("\n")
}

/// Format a milestone goal broadcast message for all active team agents.
pub fn format_milestone_broadcast_message(milestone: &Value, project: Option<&Value>) -> String {
    let milestone_id = str_field(milestone, "milestone_id");
    let title = str_field(milestone, "title");
    let status = {
        let s = str_field(milestone, "status");
        if s.is_empty() {
            "planned"
        } else {
            s
        }
    };
    let due_text = format_due_date(milestone.get("due_at"));
    let criteria = str_field(milestone, "goal_criteria");

    let proj_label = project
        .map(|p| {
            let r = str_field(p, "repo");
            if !r.is_empty() {
                r
            } else {
                str_field(p, "project_id")
            }
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| str_field(milestone, "project_id"));

    [
        format!("[milestone:{milestone_id}]"),
        format!("프로젝트: {proj_label}"),
        format!("제목: {title}"),
        format!("상태: {status}"),
        format!("마감일: {due_text}"),
        format!("완료 기준: {criteria}"),
    ]
    .join("\n")
}

/// Format a structured thread mention notification for peers-bridge.
pub fn format_thread_mention_message(
    thread: &Value,
    comment: &Value,
    target_area_name: &str,
) -> String {
    let thread_id = str_field(thread, "thread_id");
    let title = str_field(thread, "title");
    let author = {
        let a = str_field(comment, "author");
        if a.is_empty() {
            "unknown"
        } else {
            a
        }
    };
    let body = str_field(comment, "body");

    [
        format!("[thread:{thread_id}]"),
        format!("영역: {target_area_name}"),
        format!("제목: {title}"),
        format!("작성자: {author}"),
        format!("내용: {body}"),
    ]
    .join("\n")
}

/// Append a peers-bridge `[선택지]` quick-reply button block when `choices` has non-empty entries.
pub fn format_message_with_choices(text: &str, choices: &[&str]) -> String {
    let base = text.trim_end();
    let cleaned: Vec<&str> = choices
        .iter()
        .map(|c| c.trim())
        .filter(|c| !c.is_empty())
        .collect();
    if cleaned.is_empty() {
        return base.to_string();
    }
    let mut out = String::from(base);
    out.push_str("\n\n[선택지]");
    for choice in cleaned {
        out.push_str("\n- ");
        out.push_str(choice);
    }
    out
}

/// Build an idle-agent wake notification carrying the machine-readable
/// `[wake:thread:<id>]` / `[wake:task:<id>]` tag plus mode and reply summary.
pub fn format_agent_wake_message(
    target_kind: &str,
    target_id: &str,
    mode: &str,
    body: &str,
    by: &str,
) -> String {
    let kind_norm = target_kind.trim().to_ascii_lowercase();
    let id_clean = target_id.trim();
    let tag = format!("[wake:{kind_norm}:{id_clean}]");
    let mode_clean = {
        let m = mode.trim();
        if m.is_empty() { "queue" } else { m }
    };
    let by_clean = by.trim();

    let mut lines = vec![format!("[peers-team · 에이전트 깨우기] {tag}")];
    lines.push(format!(
        "대상: {kind_norm} {id_clean} · 모드: {mode_clean} · 작성자: {by_clean}"
    ));
    let body_clean = body.trim();
    if !body_clean.is_empty() {
        let mut chars = body_clean.chars();
        let taken: String = chars.by_ref().take(240).collect();
        let summary = if chars.next().is_some() {
            format!("{taken}…")
        } else {
            taken
        };
        lines.push(format!("요약: {summary}"));
    }
    lines.push(
        "유휴 에이전트는 위 태그를 확인해 해당 스레드/과제를 재개하세요.".to_string(),
    );
    lines.join("\n")
}

/// Normalize line and direction separators to spaces so notification header and summary stay single-line.
fn flatten_newlines(text: &str) -> String {
    text.replace("\r\n", " ")
        .replace(
            [
                '\r', '\n', '\u{000B}', '\u{000C}', '\u{0085}', '\u{2028}', '\u{2029}', '\u{202E}',
            ],
            " ",
        )
        .trim()
        .to_string()
}

/// Build a concise mobile/web push summary and contextual `[선택지]` quick-reply options
/// for a human-decision ("Need You") thread.
pub fn format_need_you_push_message(
    title: &str,
    kind: &str,
    severity: &str,
    area_name: Option<&str>,
    body: &str,
    thread_id: &str,
    console_url: Option<&str>,
) -> (String, Vec<&'static str>) {
    let kind_norm = kind.trim().to_ascii_lowercase();
    let sev_norm = severity.trim().to_ascii_lowercase();
    let title_clean = flatten_newlines(title);
    let header_title = if title_clean.is_empty() {
        thread_id
    } else {
        title_clean.as_str()
    };

    let mut lines = vec![format!("[peers-team · 결단 필요] {header_title}")];

    let mut meta = vec![format!(
        "유형: {}",
        if kind_norm.is_empty() {
            "decision"
        } else {
            kind_norm.as_str()
        }
    )];
    if !sev_norm.is_empty() {
        meta.push(format!("심각도: {sev_norm}"));
    }
    if let Some(area) = area_name.map(str::trim).filter(|s| !s.is_empty()) {
        meta.push(format!("영역: {area}"));
    }
    if !thread_id.trim().is_empty() {
        meta.push(format!("스레드: {}", thread_id.trim()));
    }
    lines.push(meta.join(" · "));

    let body_clean = flatten_newlines(body);
    if !body_clean.is_empty() {
        let mut chars = body_clean.chars();
        let taken: String = chars.by_ref().take(240).collect();
        let summary = if chars.next().is_some() {
            format!("{taken}…")
        } else {
            taken
        };
        lines.push(format!("요약: {summary}"));
    }

    if let Some(url) = console_url.map(str::trim).filter(|s| !s.is_empty()) {
        lines.push(format!("콘솔: {url}"));
    }

    let choices = match kind_norm.as_str() {
        "risk" | "blocker" => vec!["위험 감수 승인", "수정 후 재검증", "작업 보류"],
        "decision" | "agreement" => vec!["승인 · ADR 확정", "보류 · 추가 논의", "반려"],
        _ => vec!["승인 · ADR 확정", "보류 · 추가 논의", "반려"],
    };

    (lines.join("\n"), choices)
}

fn is_mention_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_mention_prefix_boundary(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => c.is_whitespace() || matches!(c, '(' | '[' | '{' | ',' | ';'),
    }
}

/// Extract deduplicated area names from `@area:<name>` / `@<name>` in `body` and `explicit` list.
pub fn extract_area_mentions(body: &str, explicit: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut result: Vec<String> = Vec::new();

    let mut add = |name: &str| {
        let cleaned = name.trim();
        if !cleaned.is_empty() && seen.insert(cleaned.to_string()) {
            result.push(cleaned.to_string());
        }
    };

    for item in explicit {
        let mut raw = item.trim();
        if raw.is_empty() {
            continue;
        }
        if let Some(stripped) = raw.strip_prefix('@') {
            raw = stripped;
        }
        if let Some(area_name) = raw.strip_prefix("area:") {
            add(area_name);
        } else if !raw.contains(':') {
            add(raw);
        }
    }

    // Scan `body` for (?:^|(?<=[\s(\[{,;]))@(?:([A-Za-z0-9_-]+):)?([A-Za-z0-9_-]+)(?![A-Za-z0-9_:-])
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let prev_char = body[..i].chars().next_back();
            if is_mention_prefix_boundary(prev_char) {
                let start = i + 1;
                let mut j = start;
                while j < bytes.len() && is_mention_ident_byte(bytes[j]) {
                    j += 1;
                }
                if j > start {
                    let first = &body[start..j];
                    if j < bytes.len() && bytes[j] == b':' {
                        let name_start = j + 1;
                        let mut k = name_start;
                        while k < bytes.len() && is_mention_ident_byte(bytes[k]) {
                            k += 1;
                        }
                        if k > name_start {
                            let next_invalid = k < bytes.len()
                                && (is_mention_ident_byte(bytes[k]) || bytes[k] == b':');
                            if !next_invalid && first == "area" {
                                add(&body[name_start..k]);
                            }
                            i = k;
                            continue;
                        }
                    } else {
                        let next_invalid = j < bytes.len()
                            && (is_mention_ident_byte(bytes[j]) || bytes[j] == b':');
                        if !next_invalid {
                            add(first);
                        }
                        i = j;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }

    result
}

/// HTTP client for peers-bridge REST API + teamd SQLite synchronization.
#[derive(Debug, Clone)]
pub struct BrokerClient {
    pub base_url: String,
    pub hub_token: String,
    pub timeout_sec: u64,
}

impl BrokerClient {
    pub fn new(
        base_url: impl Into<String>,
        hub_token: impl Into<String>,
        timeout_sec: u64,
    ) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            hub_token: hub_token.into(),
            timeout_sec: timeout_sec.max(1),
        }
    }

    fn agent(&self) -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(self.timeout_sec))
            .redirects(0)
            .build()
    }

    fn normalize_auth_header(hub_token: &str) -> Option<String> {
        let trimmed = hub_token.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed
            .get(..7)
            .map(|p| p.eq_ignore_ascii_case("bearer "))
            .unwrap_or(false)
        {
            Some(trimmed.to_string())
        } else {
            Some(format!("Bearer {trimmed}"))
        }
    }

    fn should_try_fallback(err: &BrokerError) -> bool {
        !matches!(err.status_code, Some(500..=599))
    }

    fn extract_peers(payload: &Value, endpoint: &str) -> Result<Vec<Value>, BrokerError> {
        if let Some(arr) = payload.as_array() {
            return Ok(arr.clone());
        }
        if let Some(arr) = payload.get("peers").and_then(Value::as_array) {
            return Ok(arr.clone());
        }
        Err(BrokerError::new(
            format!("Unexpected {endpoint} response shape"),
            None,
        ))
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, BrokerError> {
        let url = format!("{}{}", self.base_url, path);
        let agent = self.agent();
        let mut req = agent.request(method, &url).set("Accept", "application/json");
        if let Some(auth) = Self::normalize_auth_header(&self.hub_token) {
            req = req.set("Authorization", &auth);
        }

        let call_res = if let Some(payload) = body {
            req = req.set("Content-Type", "application/json");
            let serialized = serde_json::to_string(payload)
                .map_err(|e| BrokerError::new(format!("JSON encode failed: {e}"), None))?;
            req.send_string(&serialized)
        } else {
            req.call()
        };

        match call_res {
            Ok(resp) => {
                let status = resp.status();
                let text = resp.into_string().map_err(|e| {
                    BrokerError::new(format!("Broker read error on {method} {path}: {e}"), None)
                })?;
                if status >= 300 {
                    let suffix = if text.trim().is_empty() {
                        format!("HTTP {status}")
                    } else {
                        text.trim().chars().take(200).collect()
                    };
                    return Err(BrokerError::new(
                        format!("Broker HTTP {status} on {method} {path}: {suffix}"),
                        Some(status),
                    ));
                }
                if text.trim().is_empty() {
                    return Ok(json!({}));
                }
                serde_json::from_str(&text).map_err(|e| {
                    BrokerError::new(
                        format!("Broker returned invalid JSON on {method} {path}: {e}"),
                        None,
                    )
                })
            }
            Err(ureq::Error::Status(code, resp)) => {
                let detail = resp.into_string().unwrap_or_default();
                let suffix = if detail.trim().is_empty() {
                    format!("HTTP {code}")
                } else {
                    detail.trim().to_string()
                };
                Err(BrokerError::new(
                    format!("Broker HTTP {code} on {method} {path}: {suffix}"),
                    Some(code),
                ))
            }
            Err(ureq::Error::Transport(t)) => Err(BrokerError::new(
                format!("Broker connection failed on {method} {path}: {t}"),
                None,
            )),
        }
    }

    /// `GET /api/peers` with automatic fallback to `POST /list-peers` (Cloudflare Access compat).
    pub fn get_peers(&self) -> Result<Vec<Value>, BrokerError> {
        match self
            .request("GET", "/api/peers", None)
            .and_then(|p| Self::extract_peers(&p, "/api/peers"))
        {
            Ok(peers) => Ok(peers),
            Err(primary_err) if Self::should_try_fallback(&primary_err) => {
                match self
                    .request("POST", "/list-peers", Some(&json!({"scope": "machine"})))
                    .and_then(|p| Self::extract_peers(&p, "/list-peers"))
                {
                    Ok(peers) => Ok(peers),
                    Err(fallback_err) if fallback_err.status_code != Some(404) => Err(fallback_err),
                    Err(_) => Err(primary_err),
                }
            }
            Err(primary_err) => Err(primary_err),
        }
    }

    /// `GET /api/messages?limit={limit}`
    pub fn get_messages(&self, limit: usize) -> Result<Vec<Value>, BrokerError> {
        let path = format!("/api/messages?limit={limit}");
        let payload = self.request("GET", &path, None)?;
        if let Some(arr) = payload.as_array() {
            return Ok(arr.clone());
        }
        if let Some(arr) = payload.get("messages").and_then(Value::as_array) {
            return Ok(arr.clone());
        }
        Err(BrokerError::new(
            "Unexpected /api/messages response shape",
            None,
        ))
    }

    fn validate_send_response(payload: Value, endpoint: &str) -> Result<Value, BrokerError> {
        let has_id = payload
            .get("id")
            .map(|v| !v.is_null())
            .unwrap_or(false);
        let is_ok = payload
            .get("ok")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !payload.is_object() || (!has_id && !is_ok) {
            return Err(BrokerError::new(
                format!("Unexpected {endpoint} POST response: {payload}"),
                None,
            ));
        }
        Ok(payload)
    }

    /// `POST /api/messages` with `{"to_id": ..., "text": ...}`, falling back to `POST /send-message`.
    pub fn send_message(&self, to_id: &str, text: &str) -> Result<Value, BrokerError> {
        let primary = self
            .request(
                "POST",
                "/api/messages",
                Some(&json!({"to_id": to_id, "text": text})),
            )
            .and_then(|payload| {
                if !payload.is_object() || payload.get("id").map(Value::is_null).unwrap_or(true) {
                    return Err(BrokerError::new(
                        format!("Unexpected /api/messages POST response: {payload}"),
                        None,
                    ));
                }
                Ok(payload)
            });

        match primary {
            Ok(payload) => Ok(payload),
            Err(primary_err) if Self::should_try_fallback(&primary_err) => {
                let fallback = self
                    .request(
                        "POST",
                        "/send-message",
                        Some(&json!({
                            "from_id": "teamd-hub",
                            "to_id": to_id,
                            "text": text,
                        })),
                    )
                    .and_then(|payload| Self::validate_send_response(payload, "/send-message"));
                match fallback {
                    Ok(payload) => Ok(payload),
                    Err(fallback_err) if fallback_err.status_code != Some(404) => Err(fallback_err),
                    Err(_) => Err(primary_err),
                }
            }
            Err(primary_err) => Err(primary_err),
        }
    }

    /// Best-effort idle-agent wake: deliver a `[wake:thread:<id>]` /
    /// `[wake:task:<id>]` notification to `peer_id` through the broker.
    pub fn wake_idle_agent(
        &self,
        target_kind: &str,
        target_id: &str,
        peer_id: &str,
        mode: &str,
        body: &str,
        by: &str,
    ) -> Result<Value, BrokerError> {
        let text = format_agent_wake_message(target_kind, target_id, mode, body, by);
        self.send_message(peer_id, &text)
    }

    /// Proactively notify the human operator via peers-bridge (`proactive: true`) with optional
    /// `[선택지]` quick-reply buttons.
    ///
    /// Calls `POST /send-message` first (live `peers-bridge v0.5.12`), falling back to
    /// `POST /api/messages` on 404/non-5xx fallback errors for local mock broker compatibility.
    pub fn notify_human(&self, text: &str, choices: &[&str]) -> Result<Value, BrokerError> {
        let formatted = format_message_with_choices(text, choices);
        let primary = self
            .request(
                "POST",
                "/send-message",
                Some(&json!({
                    "from_id": "teamd-hub",
                    "to_id": "human",
                    "to": "human",
                    "proactive": true,
                    "text": formatted,
                })),
            )
            .and_then(|payload| Self::validate_send_response(payload, "/send-message"));

        match primary {
            Ok(payload) => Ok(payload),
            Err(primary_err) if Self::should_try_fallback(&primary_err) => {
                let fallback = self
                    .request(
                        "POST",
                        "/api/messages",
                        Some(&json!({
                            "to_id": "human",
                            "proactive": true,
                            "text": formatted,
                        })),
                    )
                    .and_then(|payload| Self::validate_send_response(payload, "/api/messages"));
                match fallback {
                    Ok(payload) => Ok(payload),
                    Err(fallback_err) if fallback_err.status_code != Some(404) => Err(fallback_err),
                    Err(_) => Err(primary_err),
                }
            }
            Err(primary_err) => Err(primary_err),
        }
    }

    /// Synchronize broker peers (`openbot-host` -> `devices`, `openbot` -> `members`).
    pub fn sync_peers_to_db(&self, conn: &Connection, now_ms: i64) -> Result<Value, BrokerError> {
        let peers = self.get_peers()?;
        let mut hosts_synced: i64 = 0;
        let mut members_synced: i64 = 0;

        let tx = conn
            .unchecked_transaction()
            .map_err(|e| BrokerError::new(format!("DB tx start failed: {e}"), None))?;

        // Pass 1: sync openbot-host devices
        for peer in &peers {
            if str_field(peer, "kind") != "openbot-host" {
                continue;
            }
            let host_id = {
                let h = str_field(peer, "host_id");
                if !h.is_empty() {
                    h
                } else {
                    str_field(peer, "id")
                }
            };
            if host_id.is_empty() {
                continue;
            }
            let display_name = {
                let a = str_field(peer, "alias");
                if !a.is_empty() { a } else { host_id }
            };
            let is_online = str_field(peer, "status") == "online";
            upsert_device(&tx, host_id, display_name, is_online, now_ms)
                .map_err(|e| BrokerError::new(format!("DB upsert_device failed: {e}"), None))?;
            hosts_synced += 1;
        }

        // Pass 2: sync openbot child agents into members
        for peer in &peers {
            if str_field(peer, "kind") != "openbot" {
                continue;
            }
            let peer_id = str_field(peer, "id");
            if peer_id.is_empty() {
                continue;
            }
            let host_id = {
                let h = str_field(peer, "host_id");
                if !h.is_empty() { h } else { peer_id }
            };
            let agent_id = {
                let a = str_field(peer, "agent_id");
                if !a.is_empty() { a } else { peer_id }
            };
            let display_name = [
                str_field(peer, "display_name").trim(),
                str_field(peer, "agent_name").trim(),
                str_field(peer, "alias").trim(),
                agent_id,
            ]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or(peer_id);
            let role = {
                let r = str_field(peer, "role");
                if !r.is_empty() { r } else { "coder" }
            };
            let status_str = peer
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("online");
            let is_online = status_str == "online";
            let is_muted = peer
                .get("muted")
                .map(|v| v.as_bool() == Some(true) || v.as_i64() == Some(1))
                .unwrap_or(false);
            let active: i64 = if is_online && !is_muted { 1 } else { 0 };

            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM devices WHERE host_id = ?1",
                    params![host_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| BrokerError::new(format!("DB query device failed: {e}"), None))?;
            if exists.is_none() {
                upsert_device(&tx, host_id, host_id, is_online, now_ms)
                    .map_err(|e| BrokerError::new(format!("DB upsert_device failed: {e}"), None))?;
                hosts_synced += 1;
            }

            tx.execute(
                "INSERT INTO members (
                    peer_id, host_id, agent_id, display_name, role,
                    skills, capacity, active, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, '[]', 1, ?6, ?7)
                 ON CONFLICT(peer_id) DO UPDATE SET
                    host_id = excluded.host_id,
                    agent_id = excluded.agent_id,
                    display_name = excluded.display_name,
                    role = excluded.role,
                    active = excluded.active",
                params![peer_id, host_id, agent_id, display_name, role, active, now_ms],
            )
            .map_err(|e| BrokerError::new(format!("DB upsert member failed: {e}"), None))?;
            members_synced += 1;
        }

        // Pass 3: sync peers without `kind` (e.g. production `/list-peers` responses)
        let mut pass3_hosts: HashSet<String> = HashSet::new();
        for peer in &peers {
            if !str_field(peer, "kind").trim().is_empty() {
                continue;
            }
            let peer_id = str_field(peer, "id").trim();
            if peer_id.is_empty() {
                continue;
            }
            let alias = str_field(peer, "alias").trim();
            let host_id = {
                let explicit_host = str_field(peer, "host_id").trim();
                if !explicit_host.is_empty() {
                    explicit_host.to_string()
                } else if !alias.is_empty() {
                    let stripped = strip_rep_suffix(alias);
                    let normalized = normalize_host_id(stripped);
                    if !normalized.is_empty() {
                        normalized
                    } else {
                        peer_id.to_string()
                    }
                } else {
                    peer_id.to_string()
                }
            };
            let agent_id = {
                let a = str_field(peer, "agent_id").trim();
                if !a.is_empty() { a } else { peer_id }
            };
            let member_display_name = [
                str_field(peer, "display_name").trim(),
                str_field(peer, "agent_name").trim(),
                alias,
                agent_id,
            ]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or(peer_id);
            let device_display_name = if !alias.is_empty() {
                let stripped = strip_rep_suffix(alias).trim();
                if !stripped.is_empty() {
                    stripped
                } else {
                    member_display_name
                }
            } else if !member_display_name.is_empty() {
                member_display_name
            } else {
                host_id.as_str()
            };
            let role = {
                let r = str_field(peer, "role").trim();
                if !r.is_empty() { r } else { "coder" }
            };
            let status_str = peer
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("online");
            let is_online = status_str == "online";
            let is_muted = peer
                .get("muted")
                .map(|v| v.as_bool() == Some(true) || v.as_i64() == Some(1))
                .unwrap_or(false);
            let active: i64 = if is_online && !is_muted { 1 } else { 0 };

            upsert_device(&tx, &host_id, device_display_name, is_online, now_ms)
                .map_err(|e| BrokerError::new(format!("DB upsert_device failed: {e}"), None))?;
            if pass3_hosts.insert(host_id.clone()) {
                hosts_synced += 1;
            }

            tx.execute(
                "INSERT INTO members (
                    peer_id, host_id, agent_id, display_name, role,
                    skills, capacity, active, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, '[]', 1, ?6, ?7)
                 ON CONFLICT(peer_id) DO UPDATE SET
                    host_id = excluded.host_id,
                    agent_id = excluded.agent_id,
                    display_name = excluded.display_name,
                    role = excluded.role,
                    active = excluded.active",
                params![
                    peer_id,
                    host_id,
                    agent_id,
                    member_display_name,
                    role,
                    active,
                    now_ms
                ],
            )
            .map_err(|e| BrokerError::new(format!("DB upsert member failed: {e}"), None))?;
            members_synced += 1;
        }

        tx.commit()
            .map_err(|e| BrokerError::new(format!("DB commit failed: {e}"), None))?;

        Ok(json!({
            "hosts_synced": hosts_synced,
            "members_synced": members_synced,
            "total_peers": peers.len(),
        }))
    }

    /// Dispatch a queued task to its assignee via peers-bridge.
    ///
    /// On broker error (e.g. HTTP 503), returns `Err` without mutating SQLite so the task remains `queued`.
    pub fn dispatch_task_to_broker(
        &self,
        conn: &Connection,
        task_id: &str,
        now_ms: i64,
    ) -> Result<Value, BrokerError> {
        let task_row: Option<(String, String, Option<String>, Option<String>, Option<String>, Option<String>, String)> = conn
            .query_row(
                "SELECT task_id, title, area_id, milestone_id, assignee_id, branch, status
                 FROM tasks WHERE task_id = ?1",
                params![task_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| BrokerError::new(format!("DB query task failed: {e}"), None))?;

        let Some((tid, title, area_id_opt, milestone_id_opt, assignee_opt, branch_opt, old_status)) =
            task_row
        else {
            return Err(BrokerError::new(format!("Task not found: {task_id}"), None));
        };

        // Check proposal state before delivering any message to an agent.
        teamd_core::db::check_not_a_proposal(conn, task_id, None)
            .map_err(|e| BrokerError::new(e.to_string(), Some(409)))?;

        let fork_id_opt: Option<String> = conn
            .query_row(
                "SELECT fork_id FROM tasks WHERE task_id = ?1",
                params![task_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| BrokerError::new(format!("DB query fork_id failed: {e}"), None))?
            .flatten();

        let assignee_id = assignee_opt
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| BrokerError::new(format!("Task {task_id} has no assignee_id"), None))?;

        let area_id = area_id_opt
            .ok_or_else(|| BrokerError::new(format!("Task {task_id} has no area_id"), None))?;

        let area_val: Value = conn
            .query_row(
                "SELECT area_id, name, branch, scope_globs FROM areas WHERE area_id = ?1",
                params![area_id],
                |r| {
                    Ok(json!({
                        "area_id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "branch": r.get::<_, String>(2)?,
                        "scope_globs": r.get::<_, String>(3)?,
                    }))
                },
            )
            .optional()
            .map_err(|e| BrokerError::new(format!("DB query area failed: {e}"), None))?
            .ok_or_else(|| BrokerError::new(format!("Area not found: {area_id}"), None))?;

        let area_adrs: Vec<Value> = {
            let mut stmt = conn
                .prepare(
                    "SELECT thread_id, kind, status, title, resolution
                     FROM threads
                     WHERE area_id = ?1
                       AND status = 'resolved'
                       AND kind IN ('agreement', 'decision')
                     ORDER BY decided_at DESC, updated_at DESC",
                )
                .map_err(|e| BrokerError::new(format!("DB prepare ADRs failed: {e}"), None))?;
            let rows = stmt
                .query_map(params![area_id], |r| {
                    Ok(json!({
                        "thread_id": r.get::<_, String>(0)?,
                        "kind": r.get::<_, String>(1)?,
                        "status": r.get::<_, String>(2)?,
                        "title": r.get::<_, String>(3)?,
                        "resolution": r.get::<_, Option<String>>(4)?,
                    }))
                })
                .map_err(|e| BrokerError::new(format!("DB query ADRs failed: {e}"), None))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| BrokerError::new(format!("DB collect ADRs failed: {e}"), None))?
        };

        let milestone_val: Option<Value> = if let Some(ref mid) = milestone_id_opt {
            conn.query_row(
                "SELECT milestone_id, project_id, title, goal_criteria, due_at, status
                 FROM milestones WHERE milestone_id = ?1",
                params![mid],
                |r| {
                    Ok(json!({
                        "milestone_id": r.get::<_, String>(0)?,
                        "project_id": r.get::<_, String>(1)?,
                        "title": r.get::<_, String>(2)?,
                        "goal_criteria": r.get::<_, String>(3)?,
                        "due_at": r.get::<_, Option<i64>>(4)?,
                        "status": r.get::<_, String>(5)?,
                    }))
                },
            )
            .optional()
            .map_err(|e| BrokerError::new(format!("DB query milestone failed: {e}"), None))?
        } else {
            None
        };

        let task_val = json!({
            "task_id": tid,
            "title": title,
            "branch": branch_opt,
            "fork_id": fork_id_opt,
        });

        let text = format_task_dispatch_message(
            &task_val,
            &area_val,
            &area_adrs,
            milestone_val.as_ref(),
        );

        // Send BEFORE modifying SQLite: failure keeps task in its previous state (e.g. `queued`).
        let resp = self.send_message(&assignee_id, &text)?;
        let broker_msg_id = resp
            .get("id")
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
            })
            .ok_or_else(|| {
                BrokerError::new(
                    format!("Broker did not return numeric message id for task {task_id}"),
                    None,
                )
            })?;

        let lease_until = now_ms + LEASE_DURATION_MS;
        let detail = json!({
            "from": old_status,
            "to": "dispatched",
            "assignee_id": assignee_id,
            "broker_msg_id": broker_msg_id,
            "lease_until": lease_until,
        })
        .to_string();

        let tx = conn
            .unchecked_transaction()
            .map_err(|e| BrokerError::new(format!("DB tx start failed: {e}"), None))?;

        tx.execute(
            "UPDATE tasks
             SET status = 'dispatched',
                 broker_msg_id = ?1,
                 lease_until = ?2,
                 updated_at = ?3
             WHERE task_id = ?4",
            params![broker_msg_id, lease_until, now_ms, task_id],
        )
        .map_err(|e| BrokerError::new(format!("DB update task failed: {e}"), None))?;

        tx.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, 'teamd', 'dispatch', ?3)",
            params![task_id, now_ms, detail],
        )
        .map_err(|e| BrokerError::new(format!("DB insert task_audit failed: {e}"), None))?;

        tx.commit()
            .map_err(|e| BrokerError::new(format!("DB commit failed: {e}"), None))?;

        Ok(json!({
            "ok": true,
            "task_id": task_id,
            "broker_msg_id": broker_msg_id,
            "to_id": assignee_id,
            "status": "dispatched",
            "lease_until": lease_until,
        }))
    }

    /// Promote `dispatched` tasks to `accepted` when broker reports `delivered == 1`.
    pub fn poll_delivery_acks(
        &self,
        conn: &Connection,
        now_ms: i64,
    ) -> Result<Vec<String>, BrokerError> {
        let dispatched: Vec<(String, i64)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT task_id, broker_msg_id
                     FROM tasks
                     WHERE status = 'dispatched'
                       AND broker_msg_id IS NOT NULL",
                )
                .map_err(|e| BrokerError::new(format!("DB prepare dispatched failed: {e}"), None))?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
                .map_err(|e| BrokerError::new(format!("DB query dispatched failed: {e}"), None))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| BrokerError::new(format!("DB collect dispatched failed: {e}"), None))?
        };

        if dispatched.is_empty() {
            return Ok(Vec::new());
        }

        let messages = self.get_messages(500)?;
        let mut by_id: HashMap<i64, &Value> = HashMap::new();
        for msg in &messages {
            if let Some(id) = msg.get("id").and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
            }) {
                by_id.insert(id, msg);
            }
        }

        let lease_until = now_ms + LEASE_DURATION_MS;
        let mut acked = Vec::new();

        for (task_id, msg_id) in dispatched {
            let Some(msg) = by_id.get(&msg_id) else {
                continue;
            };
            let delivered = msg
                .get("delivered")
                .map(|v| v.as_i64() == Some(1) || v.as_bool() == Some(true))
                .unwrap_or(false);
            if !delivered {
                continue;
            }

            let tx = conn
                .unchecked_transaction()
                .map_err(|e| BrokerError::new(format!("DB tx start failed: {e}"), None))?;
            let updated = tx
                .execute(
                    "UPDATE tasks
                     SET status = 'accepted',
                         lease_until = ?1,
                         updated_at = ?2
                     WHERE task_id = ?3 AND status = 'dispatched'",
                    params![lease_until, now_ms, task_id],
                )
                .map_err(|e| BrokerError::new(format!("DB update task ack failed: {e}"), None))?;

            if updated > 0 {
                let detail = json!({
                    "from": "dispatched",
                    "to": "accepted",
                    "broker_msg_id": msg_id,
                    "delivered": 1,
                    "lease_until": lease_until,
                })
                .to_string();
                tx.execute(
                    "INSERT INTO task_audit (task_id, at, actor, event, detail)
                     VALUES (?1, ?2, 'teamd', 'delivery_ack', ?3)",
                    params![task_id, now_ms, detail],
                )
                .map_err(|e| BrokerError::new(format!("DB insert ack audit failed: {e}"), None))?;
                acked.push(task_id);
            }
            tx.commit()
                .map_err(|e| BrokerError::new(format!("DB commit failed: {e}"), None))?;
        }

        Ok(acked)
    }

    /// Notify representative area agents mentioned in a thread comment.
    pub fn notify_thread_mentions(
        &self,
        conn: &Connection,
        thread_id: &str,
        comment: &Value,
    ) -> Result<Vec<Value>, BrokerError> {
        let thread_opt: Option<(String, String, String)> = conn
            .query_row(
                "SELECT thread_id, project_id, title FROM threads WHERE thread_id = ?1",
                params![thread_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| BrokerError::new(format!("DB query thread failed: {e}"), None))?;

        let Some((tid, project_id, title)) = thread_opt else {
            return Err(BrokerError::new(
                format!("Thread not found: {thread_id}"),
                None,
            ));
        };

        let thread_val = json!({
            "thread_id": tid,
            "project_id": project_id,
            "title": title,
        });

        let body = str_field(comment, "body");
        let explicit: Vec<String> = comment
            .get("mentions")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        let mentioned_areas = extract_area_mentions(body, &explicit);
        if mentioned_areas.is_empty() {
            return Ok(Vec::new());
        }

        let mut results = Vec::new();
        for area_name in mentioned_areas {
            let area_opt: Option<(String, String, Option<String>)> = conn
                .query_row(
                    "SELECT area_id, name, owner_host_id
                     FROM areas
                     WHERE project_id = ?1 AND (name = ?2 OR area_id = ?2)
                     LIMIT 1",
                    params![project_id, area_name],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| BrokerError::new(format!("DB query area failed: {e}"), None))?;

            let Some((area_id, resolved_name, owner_host_id)) = area_opt else {
                continue;
            };

            let Some(target_peer_id) =
                find_area_representative(conn, &area_id, owner_host_id.as_deref())
                    .map_err(|e| BrokerError::new(format!("DB query rep failed: {e}"), None))?
            else {
                continue;
            };

            let text = format_thread_mention_message(&thread_val, comment, &resolved_name);
            match self.send_message(&target_peer_id, &text) {
                Ok(resp) => results.push(json!({
                    "area": resolved_name,
                    "to_id": target_peer_id,
                    "ok": true,
                    "id": resp.get("id").cloned().unwrap_or(Value::Null),
                })),
                Err(e) => results.push(json!({
                    "area": resolved_name,
                    "to_id": target_peer_id,
                    "ok": false,
                    "error": e.to_string(),
                })),
            }
        }

        Ok(results)
    }
}

fn strip_rep_suffix(alias: &str) -> &str {
    if alias.len() >= 4
        && alias.is_char_boundary(alias.len() - 4)
        && alias[alias.len() - 4..].eq_ignore_ascii_case("-rep")
    {
        &alias[..alias.len() - 4]
    } else {
        alias
    }
}

fn normalize_host_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            let c = ch.to_ascii_lowercase();
            if c == '-' {
                if !prev_dash && !out.is_empty() {
                    out.push('-');
                    prev_dash = true;
                }
            } else {
                out.push(c);
                prev_dash = false;
            }
        } else if ch.is_whitespace() || ch == '.' || ch == '/' {
            if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        }
    }
    out.trim_end_matches('-').to_string()
}

fn upsert_device(
    conn: &Connection,
    host_id: &str,
    display_name: &str,
    is_online: bool,
    ts: i64,
) -> Result<(), rusqlite::Error> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT host_id FROM devices WHERE host_id = ?1",
            params![host_id],
            |r| r.get(0),
        )
        .optional()?;
    let new_status = if is_online { "active" } else { "offline" };

    if existing.is_none() {
        let last_seen = if is_online { Some(ts) } else { None };
        conn.execute(
            "INSERT INTO devices (
                host_id, display_name, tailscale_ip, token_hash,
                status, last_seen_at, created_at
             ) VALUES (?1, ?2, NULL, '', ?3, ?4, ?5)",
            params![host_id, display_name, new_status, last_seen, ts],
        )?;
        return Ok(());
    }

    // Never overwrite token_hash; preserve last_seen_at when offline.
    if is_online {
        conn.execute(
            "UPDATE devices
             SET display_name = ?1, status = ?2, last_seen_at = ?3
             WHERE host_id = ?4",
            params![display_name, new_status, ts, host_id],
        )?;
    } else {
        conn.execute(
            "UPDATE devices
             SET display_name = ?1, status = ?2
             WHERE host_id = ?3",
            params![display_name, new_status, host_id],
        )?;
    }
    Ok(())
}

fn find_area_representative(
    conn: &Connection,
    area_id: &str,
    owner_host_id: Option<&str>,
) -> Result<Option<String>, rusqlite::Error> {
    if let Some(host_id) = owner_host_id {
        if !host_id.is_empty() {
            let row: Option<String> = conn
                .query_row(
                    "SELECT peer_id FROM members
                     WHERE host_id = ?1 AND active = 1
                     ORDER BY CASE WHEN role = 'coder' THEN 0 ELSE 1 END, created_at ASC
                     LIMIT 1",
                    params![host_id],
                    |r| r.get(0),
                )
                .optional()?;
            if row.is_some() {
                return Ok(row);
            }
        }
    }

    conn.query_row(
        "SELECT m.peer_id
         FROM tasks t
         JOIN members m ON m.peer_id = t.assignee_id
         WHERE t.area_id = ?1 AND m.active = 1
         ORDER BY t.updated_at DESC
         LIMIT 1",
        params![area_id],
        |r| r.get(0),
    )
    .optional()
}

/// Broadcast a milestone's goal & criteria to all active team members and record it in SQLite.
pub fn broadcast_milestone_to_broker(
    conn: &Connection,
    milestone_id: &str,
    client: Option<&BrokerClient>,
    now_ms: i64,
) -> Result<Value, BrokerError> {
    let ms_opt: Option<Value> = conn
        .query_row(
            "SELECT milestone_id, project_id, title, goal_criteria, due_at, status
             FROM milestones WHERE milestone_id = ?1",
            params![milestone_id],
            |r| {
                Ok(json!({
                    "milestone_id": r.get::<_, String>(0)?,
                    "project_id": r.get::<_, String>(1)?,
                    "title": r.get::<_, String>(2)?,
                    "goal_criteria": r.get::<_, String>(3)?,
                    "due_at": r.get::<_, Option<i64>>(4)?,
                    "status": r.get::<_, String>(5)?,
                }))
            },
        )
        .optional()
        .map_err(|e| BrokerError::new(format!("DB query milestone failed: {e}"), None))?;

    let Some(milestone) = ms_opt else {
        return Err(BrokerError::new(
            format!("Milestone not found: {milestone_id}"),
            None,
        ));
    };

    let project_id = str_field(&milestone, "project_id");
    let project_opt: Option<Value> = conn
        .query_row(
            "SELECT project_id, repo FROM projects WHERE project_id = ?1",
            params![project_id],
            |r| {
                Ok(json!({
                    "project_id": r.get::<_, String>(0)?,
                    "repo": r.get::<_, String>(1)?,
                }))
            },
        )
        .optional()
        .map_err(|e| BrokerError::new(format!("DB query project failed: {e}"), None))?;

    let members: Vec<(String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT m.peer_id, m.display_name
                 FROM members m
                 JOIN devices d ON d.host_id = m.host_id
                 WHERE m.active = 1 AND d.person_id IS NULL
                 ORDER BY m.created_at ASC",
            )
            .map_err(|e| BrokerError::new(format!("DB prepare members failed: {e}"), None))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| BrokerError::new(format!("DB query members failed: {e}"), None))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| BrokerError::new(format!("DB collect members failed: {e}"), None))?
    };

    let msg = format_milestone_broadcast_message(&milestone, project_opt.as_ref());
    let mut recipients = Vec::new();
    let mode: &str;
    let notified_count: i64;

    if let Some(broker) = client {
        mode = "broker";
        let mut ok_cnt: i64 = 0;
        for (peer_id, display_name) in &members {
            match broker.send_message(peer_id, &msg) {
                Ok(resp) => {
                    ok_cnt += 1;
                    recipients.push(json!({
                        "peer_id": peer_id,
                        "display_name": display_name,
                        "ok": true,
                        "id": resp.get("id").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(e) => {
                    recipients.push(json!({
                        "peer_id": peer_id,
                        "display_name": display_name,
                        "ok": false,
                        "error": e.to_string(),
                    }));
                }
            }
        }
        notified_count = ok_cnt;
    } else {
        mode = "recorded_local";
        for (peer_id, display_name) in &members {
            recipients.push(json!({
                "peer_id": peer_id,
                "display_name": display_name,
                "ok": true,
                "recorded_local": true,
            }));
        }
        notified_count = recipients.len() as i64;
    }

    let tx = conn
        .unchecked_transaction()
        .map_err(|e| BrokerError::new(format!("DB tx start failed: {e}"), None))?;
    tx.execute(
        "UPDATE milestones
         SET last_broadcast_at = ?1,
             notified_count = ?2,
             updated_at = ?3
         WHERE milestone_id = ?4",
        params![now_ms, notified_count.max(0), now_ms, milestone_id],
    )
    .map_err(|e| BrokerError::new(format!("DB update milestone broadcast failed: {e}"), None))?;
    tx.commit()
        .map_err(|e| BrokerError::new(format!("DB commit failed: {e}"), None))?;

    Ok(json!({
        "ok": true,
        "milestone_id": milestone_id,
        "mode": mode,
        "notified_count": notified_count,
        "recipients": recipients,
        "last_broadcast_at": now_ms,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_proto::{HttpRequest, HttpResponse};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;

    const TEST_SCHEMA: &str = r#"
        CREATE TABLE projects (
            project_id TEXT PRIMARY KEY,
            repo TEXT NOT NULL UNIQUE,
            default_branch TEXT NOT NULL DEFAULT 'main',
            created_at INTEGER NOT NULL
        );
        CREATE TABLE milestones (
            milestone_id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            title TEXT NOT NULL,
            goal_criteria TEXT NOT NULL,
            due_at INTEGER,
            status TEXT NOT NULL DEFAULT 'planned',
            last_broadcast_at INTEGER,
            notified_count INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE devices (
            host_id TEXT PRIMARY KEY,
            display_name TEXT NOT NULL,
            tailscale_ip TEXT,
            token_hash TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'active',
            person_id TEXT,
            last_seen_at INTEGER,
            created_at INTEGER NOT NULL
        );
        CREATE TABLE members (
            peer_id TEXT PRIMARY KEY,
            host_id TEXT NOT NULL,
            agent_id TEXT NOT NULL,
            display_name TEXT NOT NULL,
            role TEXT NOT NULL DEFAULT 'coder',
            skills TEXT NOT NULL DEFAULT '[]',
            capacity INTEGER NOT NULL DEFAULT 1,
            active INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL
        );
        CREATE TABLE areas (
            area_id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            name TEXT NOT NULL,
            scope_globs TEXT NOT NULL,
            branch TEXT NOT NULL,
            owner_host_id TEXT,
            base_commit TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE TABLE tasks (
            task_id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            milestone_id TEXT,
            area_id TEXT NOT NULL,
            title TEXT NOT NULL,
            assignee_id TEXT,
            status TEXT NOT NULL DEFAULT 'queued',
            broker_msg_id INTEGER,
            fork_id TEXT,
            branch TEXT,
            lease_until INTEGER,
            created_by TEXT NOT NULL,
            proposed_by_person_id TEXT,
            approved_at INTEGER,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE task_audit (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id TEXT NOT NULL,
            at INTEGER NOT NULL,
            actor TEXT NOT NULL,
            event TEXT NOT NULL,
            detail TEXT
        );
        CREATE TABLE threads (
            thread_id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            area_id TEXT,
            kind TEXT NOT NULL,
            severity TEXT NOT NULL DEFAULT 'warn',
            status TEXT NOT NULL DEFAULT 'open',
            title TEXT NOT NULL,
            created_by TEXT NOT NULL,
            resolution TEXT,
            decided_at INTEGER,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
    "#;

    fn seed_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(TEST_SCHEMA).unwrap();
        conn.execute(
            "INSERT INTO projects (project_id, repo, created_at) VALUES ('P-1', 'acme/demo', 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO milestones (milestone_id, project_id, title, goal_criteria, due_at, status, created_at, updated_at)
             VALUES ('M-1', 'P-1', 'Sprint 1', 'All tests green', 1796256000000, 'active', 1000, 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO devices (host_id, display_name, token_hash, status, created_at)
             VALUES ('H-1', 'MacMini', 'keep-hash', 'active', 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, active, created_at)
             VALUES ('peer-be', 'H-1', 'coder-be', 'Backend Bot', 'coder', 1, 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, active, created_at)
             VALUES ('peer-fe', 'H-1', 'coder-fe', 'Frontend Bot', 'coder', 1, 1001)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, active, created_at)
             VALUES ('peer-off', 'H-1', 'coder-off', 'Offline Bot', 'coder', 0, 1002)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, owner_host_id, base_commit, created_at)
             VALUES ('A-be', 'P-1', 'backend', '[\"crates/teamd/**\"]', 'area/backend', 'H-1', 'abc123', 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, milestone_id, area_id, title, assignee_id, status, branch, created_by, created_at, updated_at)
             VALUES ('T-1', 'P-1', 'M-1', 'A-be', 'Implement HTTP engine', 'peer-be', 'queued', 'area/backend', 'lead', 1000, 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO threads (thread_id, project_id, area_id, kind, status, title, created_by, resolution, decided_at, created_at, updated_at)
             VALUES ('THR-ADR1', 'P-1', 'A-be', 'decision', 'resolved', 'Use pure TcpListener', 'lead', 'Agreed zero deps', 1100, 1000, 1100)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO threads (thread_id, project_id, area_id, kind, status, title, created_by, created_at, updated_at)
             VALUES ('THR-1', 'P-1', 'A-be', 'risk', 'open', 'API contract check', 'lead', 1000, 1000)",
            [],
        )
        .unwrap();
        conn
    }

    fn spawn_mock_broker<F>(handler: F) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>)
    where
        F: Fn(&HttpRequest) -> (u16, Value) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock broker");
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        if let Ok(req) = HttpRequest::parse(&mut stream) {
                            let (status, body) = handler(&req);
                            let _ = HttpResponse::json(status, body).write_to(&mut stream);
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        (format!("http://{addr}"), stop, handle)
    }

    #[test]
    fn extract_mentions_and_formatters_work() {
        let mentions = extract_area_mentions(
            "Please check @area:backend and @frontend (also user@example.com should ignore, @other:skip ignored)",
            &["@area:shared".to_string(), "backend".to_string()],
        );
        assert_eq!(mentions, vec!["shared", "backend", "frontend"]);

        let msg = format_task_dispatch_message(
            &json!({"task_id": "T-1", "title": "Build", "branch": "area/be"}),
            &json!({"area_id": "A-1", "name": "backend", "scope_globs": ["crates/**"]}),
            &[json!({"thread_id": "THR-1", "kind": "decision", "status": "resolved", "title": "No tokio", "resolution": "std net"})],
            Some(&json!({"title": "M1", "due_at": 1796256000000i64, "goal_criteria": "Zero warnings"})),
        );
        assert!(msg.contains("[task:T-1]"));
        assert!(msg.contains("PR 본문 필수 메타 계약:"));
        assert!(msg.contains("## 마일스톤 목표"));
        assert!(msg.contains("완료 기준: Zero warnings"));
        assert!(msg.contains("확정 합의(ADR):"));
        assert!(msg.contains("[THR-1] No tokio -> std net"));
    }

    #[test]
    fn agent_wake_message_format_and_delivery() {
        let msg = format_agent_wake_message("thread", "THR-9", "steer", "인간 답장 도착", "human");
        assert!(msg.contains("[wake:thread:THR-9]"), "wake tag missing: {msg}");
        assert!(msg.contains("모드: steer"));
        assert!(msg.contains("작성자: human"));
        assert!(msg.contains("인간 답장 도착"));
        assert!(msg.contains("에이전트 깨우기"));

        let task_msg = format_agent_wake_message("task", "T-2", "", "", "");
        assert!(task_msg.contains("[wake:task:T-2]"));
        assert!(task_msg.contains("모드: queue")); // empty mode falls back to queue
        assert!(!task_msg.contains("요약")); // empty body omits summary

        let long_body = "x".repeat(300);
        let truncated = format_agent_wake_message("task", "T-3", "queue", &long_body, "human");
        let summary_line = truncated
            .lines()
            .find(|l| l.starts_with("요약: "))
            .expect("summary line");
        assert_eq!(summary_line, &format!("요약: {}…", "x".repeat(240)));

        // Live delivery through the mock broker.
        let received: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let rec = received.clone();
        let next_id = Arc::new(AtomicI64::new(4000));
        let next_id_bg = next_id.clone();
        let (base_url, stop, handle) = spawn_mock_broker(move |req| {
            if req.method == "POST" && req.path == "/api/messages" {
                let body: Value = serde_json::from_slice(&req.body).unwrap_or(json!({}));
                let to = body
                    .get("to_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let text = body
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                rec.lock().unwrap().push((to, text));
                let id = next_id_bg.fetch_add(1, Ordering::SeqCst);
                (200, json!({"id": id, "ok": true}))
            } else {
                (404, json!({"error": "not found"}))
            }
        });
        let client = BrokerClient::new(&base_url, "test-token", 5);
        let resp = client
            .wake_idle_agent("thread", "THR-1", "peer-be", "queue", "사람이 답장했습니다", "human")
            .expect("wake delivery");
        assert_eq!(resp["id"], 4000);

        let msgs = received.lock().unwrap();
        assert_eq!(msgs.len(), 1, "exactly one wake message: {msgs:?}");
        assert_eq!(msgs[0].0, "peer-be");
        assert!(msgs[0].1.contains("[wake:thread:THR-1]"), "wake text: {}", msgs[0].1);
        assert!(msgs[0].1.contains("사람이 답장했습니다"));
        drop(msgs);

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn dispatch_success_ack_broadcast_and_mentions_via_mock_broker() {
        let conn = seed_db();
        let sent_messages: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let sent_bg = sent_messages.clone();
        let next_id = Arc::new(AtomicI64::new(100));
        let next_id_bg = next_id.clone();

        let (base_url, stop, handle) = spawn_mock_broker(move |req| {
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/api/messages") => {
                    let body = req.json_body().unwrap_or_else(|_| json!({}));
                    let id = next_id_bg.fetch_add(1, Ordering::SeqCst);
                    let mut rec = body.clone();
                    rec["id"] = json!(id);
                    sent_bg.lock().unwrap().push(rec);
                    (200, json!({"id": id, "ok": true}))
                }
                ("GET", "/api/messages") => (
                    200,
                    json!({
                        "messages": [
                            {"id": 100, "delivered": 1},
                            {"id": 999, "delivered": 0}
                        ]
                    }),
                ),
                ("GET", "/api/peers") => (
                    200,
                    json!([
                        {"id": "H-1", "kind": "openbot-host", "host_id": "H-1", "alias": "MacMini-New", "status": "online"},
                        {"id": "peer-new", "kind": "openbot", "host_id": "H-1", "agent_id": "agent-new", "alias": "New Bot", "role": "reviewer", "status": "online"}
                    ]),
                ),
                _ => (404, json!({"error": "not found"})),
            }
        });

        let client = BrokerClient::new(base_url, "hub-secret", 5);

        // 1. Dispatch task -> status becomes dispatched
        let disp = client
            .dispatch_task_to_broker(&conn, "T-1", 10_000)
            .expect("dispatch T-1");
        assert_eq!(disp["ok"], true);
        assert_eq!(disp["broker_msg_id"], 100);
        assert_eq!(disp["status"], "dispatched");
        assert_eq!(disp["lease_until"], 10_000 + LEASE_DURATION_MS);

        let (status, msg_id): (String, Option<i64>) = conn
            .query_row(
                "SELECT status, broker_msg_id FROM tasks WHERE task_id = 'T-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "dispatched");
        assert_eq!(msg_id, Some(100));

        // 2. Poll delivery acks -> T-1 promoted to accepted
        let acked = client.poll_delivery_acks(&conn, 20_000).expect("poll acks");
        assert_eq!(acked, vec!["T-1"]);
        let status_after: String = conn
            .query_row("SELECT status FROM tasks WHERE task_id = 'T-1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(status_after, "accepted");

        // 3. Broadcast milestone -> sends to 2 active owner members (excludes peer-off and invited members)
        conn.execute(
            "INSERT INTO devices (host_id, display_name, token_hash, status, person_id, created_at)
             VALUES ('member-host', 'Member', 'ptm:test', 'active', 'PER-1', 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, active, created_at)
             VALUES ('peer-member', 'member-host', 'member-host', 'Member', 'coder', 1, 1000)",
            [],
        )
        .unwrap();
        let bcast = broadcast_milestone_to_broker(&conn, "M-1", Some(&client), 30_000)
            .expect("broadcast M-1");
        assert_eq!(bcast["mode"], "broker");
        assert_eq!(bcast["notified_count"], 2);
        assert_eq!(bcast["last_broadcast_at"], 30_000);

        let (db_bcast_at, db_notified): (Option<i64>, i64) = conn
            .query_row(
                "SELECT last_broadcast_at, notified_count FROM milestones WHERE milestone_id = 'M-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(db_bcast_at, Some(30_000));
        assert_eq!(db_notified, 2);

        // 4. Thread @area mention notification
        let comment = json!({
            "author": "lead",
            "body": "확인 부탁드립니다 @area:backend",
            "mentions": []
        });
        let notified = client
            .notify_thread_mentions(&conn, "THR-1", &comment)
            .expect("notify mentions");
        assert_eq!(notified.len(), 1);
        assert_eq!(notified[0]["area"], "backend");
        assert_eq!(notified[0]["to_id"], "peer-be");
        assert_eq!(notified[0]["ok"], true);

        // 5. Sync peers preserves device token_hash and adds new member
        let sync_res = client.sync_peers_to_db(&conn, 40_000).expect("sync peers");
        assert_eq!(sync_res["hosts_synced"], 1);
        assert_eq!(sync_res["members_synced"], 1);
        let token_hash: String = conn
            .query_row(
                "SELECT token_hash FROM devices WHERE host_id = 'H-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(token_hash, "keep-hash");

        // Verify sent payloads contain expected prefixes
        let sent = sent_messages.lock().unwrap();
        assert_eq!(sent.len(), 4); // 1 dispatch + 2 milestone broadcasts + 1 mention
        assert!(sent[0]["text"].as_str().unwrap().contains("[task:T-1]"));
        assert!(sent[1]["text"].as_str().unwrap().contains("[milestone:M-1]"));
        assert!(sent[3]["text"].as_str().unwrap().contains("[thread:THR-1]"));

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn dispatch_503_failure_keeps_task_queued() {
        let conn = seed_db();
        let (base_url, stop, handle) =
            spawn_mock_broker(|_req| (503, json!({"error": "broker overloaded"})));

        let client = BrokerClient::new(base_url, "", 5);
        let err = client
            .dispatch_task_to_broker(&conn, "T-1", 10_000)
            .unwrap_err();
        assert_eq!(err.status_code, Some(503));

        // Task must remain queued with no broker_msg_id and no audit rows
        let (status, msg_id): (String, Option<i64>) = conn
            .query_row(
                "SELECT status, broker_msg_id FROM tasks WHERE task_id = 'T-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "queued");
        assert_eq!(msg_id, None);

        let audit_cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM task_audit", [], |r| r.get(0))
            .unwrap();
        assert_eq!(audit_cnt, 0);

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    fn spawn_raw_mock_broker<F>(handler: F) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>)
    where
        F: Fn(&HttpRequest) -> HttpResponse + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind raw mock broker");
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        if let Ok(req) = HttpRequest::parse(&mut stream) {
                            let resp = handler(&req);
                            let _ = resp.write_to(&mut stream);
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        (format!("http://{addr}"), stop, handle)
    }

    #[test]
    fn authorization_header_avoids_double_bearer_prefix() {
        let seen_auth: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_bg = seen_auth.clone();

        let (base_url, stop, handle) = spawn_mock_broker(move |req| {
            seen_bg
                .lock()
                .unwrap()
                .push(req.header("authorization").map(String::from));
            (200, json!([]))
        });

        let c_raw = BrokerClient::new(&base_url, "raw-secret", 5);
        let _ = c_raw.get_peers().unwrap();

        let c_prefixed = BrokerClient::new(&base_url, "Bearer raw-secret", 5);
        let _ = c_prefixed.get_peers().unwrap();

        let c_lower = BrokerClient::new(&base_url, "  bearer raw-secret  ", 5);
        let _ = c_lower.get_peers().unwrap();

        let c_empty = BrokerClient::new(&base_url, "   ", 5);
        let _ = c_empty.get_peers().unwrap();

        let headers = seen_auth.lock().unwrap();
        assert_eq!(headers.len(), 4);
        assert_eq!(headers[0].as_deref(), Some("Bearer raw-secret"));
        assert_eq!(headers[1].as_deref(), Some("Bearer raw-secret"));
        assert_eq!(headers[2].as_deref(), Some("bearer raw-secret"));
        assert_eq!(headers[3], None);

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn cloudflare_302_html_falls_back_to_list_peers_and_send_message() {
        let list_peers_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let list_bg = list_peers_bodies.clone();
        let send_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let send_bg = send_bodies.clone();

        let (base_url, stop, handle) = spawn_raw_mock_broker(move |req| {
            match (req.method.as_str(), req.path.as_str()) {
                // Simulate Cloudflare Access 302 HTML redirect on /api/*
                ("GET", "/api/peers") | ("POST", "/api/messages") => HttpResponse::html(
                    302,
                    b"<html><body>Cloudflare Access Redirect</body></html>",
                )
                .with_header("Location", "https://example.cloudflareaccess.com/cdn-cgi/access/login"),
                ("POST", "/list-peers") => {
                    let body = req.json_body().unwrap_or_else(|_| json!({}));
                    list_bg.lock().unwrap().push(body);
                    HttpResponse::json(
                        200,
                        json!({
                            "peers": [
                                {"id": "peer-a1", "alias": "OpenBot-A1-Rep", "role": "coder", "status": "online"},
                                {"id": "peer-b2", "alias": "OpenBot B2", "status": "offline"}
                            ]
                        }),
                    )
                }
                ("POST", "/send-message") => {
                    let body = req.json_body().unwrap_or_else(|_| json!({}));
                    send_bg.lock().unwrap().push(body);
                    HttpResponse::json(200, json!({"ok": true, "queued": 1}))
                }
                _ => HttpResponse::json(404, json!({"error": "not found"})),
            }
        });

        let client = BrokerClient::new(&base_url, "Bearer cf-live-tok", 5);

        // 1. get_peers falls back to POST /list-peers with {"scope": "machine"}
        let peers = client.get_peers().expect("get_peers fallback");
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0]["id"], "peer-a1");
        {
            let lp_bodies = list_peers_bodies.lock().unwrap();
            assert_eq!(lp_bodies.len(), 1);
            assert_eq!(lp_bodies[0], json!({"scope": "machine"}));
        }

        // 2. send_message falls back to POST /send-message with from_id: "teamd-hub" and accepts {"ok": true}
        let sent = client
            .send_message("peer-a1", "hello production")
            .expect("send_message fallback");
        assert_eq!(sent["ok"], true);
        {
            let sm_bodies = send_bodies.lock().unwrap();
            assert_eq!(sm_bodies.len(), 1);
            assert_eq!(
                sm_bodies[0],
                json!({
                    "from_id": "teamd-hub",
                    "to_id": "peer-a1",
                    "text": "hello production"
                })
            );
        }

        // 3. sync_peers_to_db Pass 3 normalizes kind-less peers, preserves existing token_hash, and upserts devices & members
        let conn = seed_db();
        conn.execute(
            "INSERT INTO devices (host_id, display_name, token_hash, status, created_at)
             VALUES ('openbot-a1', 'Old A1', 'keep-a1-hash', 'offline', 1000)",
            [],
        )
        .unwrap();

        let summary = client.sync_peers_to_db(&conn, 55_000).expect("pass3 sync");
        assert_eq!(summary["hosts_synced"], 2);
        assert_eq!(summary["members_synced"], 2);
        assert_eq!(summary["total_peers"], 2);

        let (a1_status, a1_token): (String, String) = conn
            .query_row(
                "SELECT status, token_hash FROM devices WHERE host_id = 'openbot-a1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(a1_status, "active");
        assert_eq!(a1_token, "keep-a1-hash");

        let (m1_host, m1_name, m1_role, m1_active): (String, String, String, i64) = conn
            .query_row(
                "SELECT host_id, display_name, role, active FROM members WHERE peer_id = 'peer-a1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(m1_host, "openbot-a1");
        assert_eq!(m1_name, "OpenBot-A1-Rep");
        assert_eq!(m1_role, "coder");
        assert_eq!(m1_active, 1);

        let (m2_host, m2_active): (String, i64) = conn
            .query_row(
                "SELECT host_id, active FROM members WHERE peer_id = 'peer-b2'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(m2_host, "openbot-b2");
        assert_eq!(m2_active, 0);

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn format_need_you_push_and_choices_cover_decision_and_risk_kinds() {
        let (msg_dec, choices_dec) = format_need_you_push_message(
            "RS256 JWKS 강제 전환",
            "decision",
            "high",
            Some("auth"),
            "Cloudflare Access 서명 검증을 기본 활성화합니다.",
            "THR-42",
            Some("https://team.insightflo.si/#thread=THR-42"),
        );
        assert!(msg_dec.starts_with("[peers-team · 결단 필요] RS256 JWKS 강제 전환"));
        assert!(msg_dec.contains("유형: decision"));
        assert!(msg_dec.contains("심각도: high"));
        assert!(msg_dec.contains("영역: auth"));
        assert!(msg_dec.contains("스레드: THR-42"));
        assert!(msg_dec.contains("콘솔: https://team.insightflo.si/#thread=THR-42"));
        assert_eq!(choices_dec, vec!["승인 · ADR 확정", "보류 · 추가 논의", "반려"]);

        let formatted_dec = format_message_with_choices(&msg_dec, &choices_dec);
        assert!(formatted_dec.contains("\n\n[선택지]\n- 승인 · ADR 확정\n- 보류 · 추가 논의\n- 반려"));

        let (_msg_agree, choices_agree) = format_need_you_push_message(
            "API 스키마 합의",
            "agreement",
            "warn",
            None,
            "변경안 검토 요청",
            "THR-43",
            None,
        );
        assert_eq!(choices_agree, vec!["승인 · ADR 확정", "보류 · 추가 논의", "반려"]);

        let (msg_risk, choices_risk) = format_need_you_push_message(
            "마이그레이션 롤백 리스크",
            "risk",
            "critical",
            Some("db"),
            "다운타임 가능성 확인 필요",
            "THR-44",
            None,
        );
        assert!(msg_risk.contains("유형: risk"));
        assert_eq!(choices_risk, vec!["위험 감수 승인", "수정 후 재검증", "작업 보류"]);

        let (_msg_blk, choices_blk) = format_need_you_push_message(
            "외부 API 차단",
            "blocker",
            "critical",
            Some("infra"),
            "방화벽 포트 허용 대기",
            "THR-45",
            None,
        );
        assert_eq!(choices_blk, vec!["위험 감수 승인", "수정 후 재검증", "작업 보류"]);

        // Empty choices leaves text cleanly untouched
        assert_eq!(format_message_with_choices("단순 알림  ", &[]), "단순 알림");
        assert_eq!(format_message_with_choices("단순 알림", &["  ", ""]), "단순 알림");
    }

    #[test]
    fn format_need_you_push_flattens_newlines_in_title_and_body() {
        let (msg, _) = format_need_you_push_message(
            "첫 줄\n둘째 줄\r\n셋째 줄\r넷째 줄",
            "decision",
            "warn",
            Some("server"),
            "본문1\n본문2\r\n본문3\r본문4",
            "THR-77",
            Some("https://team.insightflo.si/#thread=THR-77"),
        );
        assert!(!msg.contains('\r'), "unexpected CR in push message: {msg:?}");
        let lines: Vec<&str> = msg.lines().collect();
        assert_eq!(lines.len(), 4, "expected exactly 4 lines, got {lines:?}");
        assert_eq!(
            lines[0],
            "[peers-team · 결단 필요] 첫 줄 둘째 줄 셋째 줄 넷째 줄"
        );
        assert!(lines[1].starts_with("유형: decision"));
        assert_eq!(lines[2], "요약: 본문1 본문2 본문3 본문4");
        assert_eq!(lines[3], "콘솔: https://team.insightflo.si/#thread=THR-77");

        // Whitespace/newline-only title falls back to thread_id
        let (fallback_msg, _) = format_need_you_push_message(
            "\r\n  \n",
            "decision",
            "info",
            None,
            "\n\r\n",
            "THR-78",
            None,
        );
        let fb_lines: Vec<&str> = fallback_msg.lines().collect();
        assert_eq!(fb_lines.len(), 2, "expected 2 lines with empty body, got {fb_lines:?}");
        assert_eq!(fb_lines[0], "[peers-team · 결단 필요] THR-78");
    }

    #[test]
    fn format_need_you_push_flattens_unicode_line_and_direction_separators() {
        let extra = [
            '\u{2028}', '\u{2029}', '\u{0085}', '\u{000B}', '\u{000C}', '\u{202E}',
        ];
        let (msg, _) = format_need_you_push_message(
            "a\u{2028}b\u{2029}c\u{0085}d\u{000B}e\u{000C}f\u{202E}g",
            "decision",
            "warn",
            Some("server"),
            "1\u{2028}2\u{2029}3\u{0085}4\u{000B}5\u{000C}6\u{202E}7",
            "THR-79",
            Some("https://team.insightflo.si/#thread=THR-79"),
        );
        for ch in extra {
            assert!(
                !msg.contains(ch),
                "unexpected separator {ch:?} in push message: {msg:?}"
            );
        }
        let lines: Vec<&str> = msg.lines().collect();
        assert_eq!(lines.len(), 4, "expected exactly 4 lines, got {lines:?}");
        assert_eq!(lines[0], "[peers-team · 결단 필요] a b c d e f g");
        assert_eq!(lines[2], "요약: 1 2 3 4 5 6 7");

        // Separator-only inputs trim to empty and trigger title fallback / omitted body
        let (fallback_msg, _) = format_need_you_push_message(
            "\u{2028}\u{2029}\u{0085}\u{000B}\u{000C}\u{202E}",
            "decision",
            "info",
            None,
            "\u{202E}\u{0085}\u{2028}",
            "THR-80",
            None,
        );
        let fb_lines: Vec<&str> = fallback_msg.lines().collect();
        assert_eq!(fb_lines.len(), 2, "expected 2 lines with empty body, got {fb_lines:?}");
        assert_eq!(fb_lines[0], "[peers-team · 결단 필요] THR-80");
    }

    #[test]
    fn notify_human_sends_proactive_choices_and_falls_back_to_api_messages() {
        // 1. Live peers-bridge path: POST /send-message succeeds directly
        let sent_live: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let sent_live_bg = sent_live.clone();
        let (live_url, stop_live, handle_live) = spawn_mock_broker(move |req| {
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/send-message") => {
                    let body = req.json_body().unwrap_or_else(|_| json!({}));
                    sent_live_bg.lock().unwrap().push(body);
                    (200, json!({"ok": true, "id": 701}))
                }
                _ => (404, json!({"error": "not found"})),
            }
        });

        let live_client = BrokerClient::new(&live_url, "live-tok", 5);
        let (push_text, push_choices) = format_need_you_push_message(
            "배포 승인 요청",
            "decision",
            "high",
            Some("release"),
            "v1.2 배포를 진행할까요?",
            "THR-99",
            None,
        );
        let resp = live_client
            .notify_human(&push_text, &push_choices)
            .expect("notify_human via /send-message");
        assert_eq!(resp["ok"], true);
        assert_eq!(resp["id"], 701);

        {
            let payloads = sent_live.lock().unwrap();
            assert_eq!(payloads.len(), 1);
            assert_eq!(payloads[0]["from_id"], "teamd-hub");
            assert_eq!(payloads[0]["to_id"], "human");
            assert_eq!(payloads[0]["to"], "human");
            assert_eq!(payloads[0]["proactive"], true);
            let txt = payloads[0]["text"].as_str().unwrap();
            assert!(txt.contains("[peers-team · 결단 필요] 배포 승인 요청"));
            assert!(txt.contains("[선택지]\n- 승인 · ADR 확정\n- 보류 · 추가 논의\n- 반려"));
        }

        stop_live.store(true, Ordering::Relaxed);
        let _ = handle_live.join();

        // 2. Local mock broker path: /send-message returns 404 -> falls back to POST /api/messages
        let sent_fallback: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let sent_fb_bg = sent_fallback.clone();
        let (mock_url, stop_mock, handle_mock) = spawn_mock_broker(move |req| {
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/api/messages") => {
                    let body = req.json_body().unwrap_or_else(|_| json!({}));
                    sent_fb_bg.lock().unwrap().push(body);
                    (200, json!({"id": 808, "ok": true}))
                }
                _ => (404, json!({"error": "not found"})),
            }
        });

        let mock_client = BrokerClient::new(&mock_url, "mock-tok", 5);
        let fb_resp = mock_client
            .notify_human("긴급 리스크 감지", &["위험 감수 승인", "작업 보류"])
            .expect("notify_human fallback via /api/messages");
        assert_eq!(fb_resp["id"], 808);
        {
            let payloads = sent_fallback.lock().unwrap();
            assert_eq!(payloads.len(), 1);
            assert_eq!(payloads[0]["to_id"], "human");
            assert_eq!(payloads[0]["proactive"], true);
            let txt = payloads[0]["text"].as_str().unwrap();
            assert!(txt.contains("긴급 리스크 감지"));
            assert!(txt.contains("[선택지]\n- 위험 감수 승인\n- 작업 보류"));
        }

        stop_mock.store(true, Ordering::Relaxed);
        let _ = handle_mock.join();
    }

    #[test]
    fn pass3_sync_prefers_display_name_and_marks_muted_peers_inactive() {
        let (base_url, stop, handle) = spawn_raw_mock_broker(move |req| {
            match (req.method.as_str(), req.path.as_str()) {
                ("GET", "/api/peers") => HttpResponse::json(404, json!({"error": "use list-peers"})),
                ("POST", "/list-peers") => HttpResponse::json(
                    200,
                    json!({
                        "peers": [
                            {
                                "id": "peer-kr-1",
                                "alias": "OpenBot-Mac-Rep",
                                "display_name": "맥대표",
                                "agent_name": "mac-agent",
                                "role": "lead",
                                "status": "online",
                                "muted": false
                            },
                            {
                                "id": "peer-kr-2",
                                "alias": "OpenBot-A1-Rep",
                                "agent_name": "비서실장",
                                "role": "coder",
                                "status": "online",
                                "muted": true
                            },
                            {
                                "id": "peer-kr-3",
                                "alias": "OpenBot-Win",
                                "status": "online"
                            },
                            {
                                "id": "peer-kr-4",
                                "agent_id": "agent-fallback-4",
                                "status": "offline",
                                "muted": false
                            }
                        ]
                    }),
                ),
                _ => HttpResponse::json(404, json!({"error": "not found"})),
            }
        });

        let client = BrokerClient::new(&base_url, "Bearer live-tok", 5);
        let conn = seed_db();
        let summary = client.sync_peers_to_db(&conn, 66_000).expect("sync pass3");
        assert_eq!(summary["hosts_synced"], 4);
        assert_eq!(summary["members_synced"], 4);

        // 1. display_name wins over agent_name/alias/agent_id; unmuted + online => active = 1
        let (name1, active1): (String, i64) = conn
            .query_row(
                "SELECT display_name, active FROM members WHERE peer_id = 'peer-kr-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(name1, "맥대표");
        assert_eq!(active1, 1);

        // 2. agent_name wins when display_name absent; muted: true => active = 0 while device still synced
        let (host2, name2, active2): (String, String, i64) = conn
            .query_row(
                "SELECT host_id, display_name, active FROM members WHERE peer_id = 'peer-kr-2'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(host2, "openbot-a1");
        assert_eq!(name2, "비서실장");
        assert_eq!(active2, 0);

        let dev2_status: String = conn
            .query_row(
                "SELECT status FROM devices WHERE host_id = 'openbot-a1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(dev2_status, "active");

        // 3. alias wins when display_name & agent_name absent
        let (name3, active3): (String, i64) = conn
            .query_row(
                "SELECT display_name, active FROM members WHERE peer_id = 'peer-kr-3'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(name3, "OpenBot-Win");
        assert_eq!(active3, 1);

        // 4. agent_id fallback when display_name/agent_name/alias all absent; offline => active = 0
        let (name4, active4): (String, i64) = conn
            .query_row(
                "SELECT display_name, active FROM members WHERE peer_id = 'peer-kr-4'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(name4, "agent-fallback-4");
        assert_eq!(active4, 0);

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }
}
