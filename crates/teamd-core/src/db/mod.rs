//! SQLite schema, transactions, CRUD, WBS, and live aggregation queries for `teamd-core`.
//!
//! Matches the Python reference implementation (`teamd/db.py`) in DDL, constraints,
//! JSON field names, and error semantics.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rand::RngCore;
use rusqlite::{params_from_iter, types::Value as SqlValue, Connection, Row};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

mod schema;
mod projects;
mod tasks;
mod milestones;
mod areas;
mod threads;
mod devices;
mod flow;
mod auth_mcp;
mod people;
mod idempotency;
mod push;

pub use schema::*;
pub use projects::*;
pub use tasks::*;
pub use milestones::*;
pub use areas::*;
pub use threads::*;
pub use devices::*;
pub use flow::*;
pub use auth_mcp::*;
pub use people::*;
pub use idempotency::*;
pub use push::*;

#[cfg(test)]
mod onboarding_tests;


const CROCKFORD_BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

const URLSAFE_B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub const ACTIVE_TASK_STATUSES: &[&str] = &["dispatched", "accepted", "running", "verifying"];

/// Active task statuses eligible for quiet-device stuck flagging (excludes `verifying`).
pub const STUCK_ELIGIBLE_TASK_STATUSES: &[&str] = &["dispatched", "accepted", "running"];

pub const VALID_TASK_STATUSES: &[&str] = &[
    "queued",
    "dispatched",
    "accepted",
    "running",
    "verifying",
    "verified",
    "done",
    "blocked",
    "requeued",
    "cancelled",
    "human_closed",
];

pub const CLOSED_TASK_STATUSES: &[&str] = &["done", "cancelled", "human_closed"];

/// Task statuses counted as completed for progress numerators (excludes `cancelled`).
pub const PROGRESS_DONE_STATUSES: &[&str] = &["done", "human_closed"];

pub const VALID_MILESTONE_STATUSES: &[&str] = &["planned", "active", "at_risk", "done", "cancelled"];

pub const VALID_PRIORITIES: &[&str] = &["P0", "P1", "P2"];

pub const VALID_THREAD_KINDS: &[&str] = &["risk", "agreement", "blocker", "decision"];

pub const VALID_THREAD_SEVERITIES: &[&str] = &["info", "warn", "critical"];

pub const VALID_THREAD_STATUSES: &[&str] = &["open", "needs_human", "resolved", "deferred"];

pub const VALID_THREAD_WAITING_ON: &[&str] = &["human", "external", "agent", "none"];

pub const VALID_BRANCH_MODES: &[&str] = &["two_tier", "direct"];

pub const VALID_PROJECT_STATUSES: &[&str] = &["active", "paused", "archived"];

pub const VALID_MERGE_STRATEGIES: &[&str] = &["squash", "merge", "rebase"];

pub const VALID_INTERACTION_KINDS: &[&str] = &["question_card", "approval_gate"];

pub const INTERACTION_TIMEOUT_MIN_SEC: i64 = 60;

pub const INTERACTION_TIMEOUT_MAX_SEC: i64 = 604_800;

pub const INTERACTION_TIMEOUT_DEFAULT_SEC: i64 = 1_800;

/// Author names identifying human-side actors (never eligible agent wake targets).
pub const HUMAN_THREAD_AUTHOR_NAMES: &[&str] = &["human", "user", "pm", "owner", "system"];

/// Canonical `tasks.assignee_person_id` value when a task is assigned to the hub owner.
pub const OWNER_PERSON_ID: &str = "owner";

/// Default display label when a task is assigned to the hub owner.
pub const OWNER_DISPLAY_NAME: &str = "대표";

/// Valid `tasks.assignee_kind` values stored in SQLite (`"agent"` or `"human"`).
pub const VALID_ASSIGNEE_KINDS: &[&str] = &["agent", "human"];

/// Valid upstream MCP transports for `mcp_connections.transport`.
pub const VALID_MCP_TRANSPORTS: &[&str] = &["streamable_http", "sse"];

/// Valid auth kinds for upstream MCP connections (`secret` is required for `bearer`).
pub const VALID_MCP_AUTH_KINDS: &[&str] = &["none", "bearer"];

/// Valid `task_comments.entry_kind` values (worklog / comment / blocker / decision).
pub const VALID_TASK_COMMENT_KINDS: &[&str] = &["worklog", "comment", "blocker", "decision"];

/// Fresh activity window used to distinguish live work from stale running tasks.
pub const LIVE_WORK_WINDOW_MS: i64 = 10 * 60 * 1000;

/// Default minutes without progress before surfacing a `no_progress` warning label.
pub const NO_PROGRESS_WARN_MIN_DEFAULT: i64 = 30;

/// Default minutes without progress before surfacing a `no_progress` inbox item.
pub const NO_PROGRESS_INBOX_MIN_DEFAULT: i64 = 120;

fn parse_env_positive_minutes(name: &str, default_min: i64) -> i64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&m| m > 0)
        .unwrap_or(default_min)
}

/// Configured `no_progress` warning threshold in milliseconds (`TEAMD_NO_PROGRESS_WARN_MIN`).
pub fn no_progress_warn_ms() -> i64 {
    parse_env_positive_minutes("TEAMD_NO_PROGRESS_WARN_MIN", NO_PROGRESS_WARN_MIN_DEFAULT)
        .saturating_mul(60_000)
}

/// Configured `no_progress` inbox threshold in milliseconds (`TEAMD_NO_PROGRESS_INBOX_MIN`).
pub fn no_progress_inbox_ms() -> i64 {
    parse_env_positive_minutes("TEAMD_NO_PROGRESS_INBOX_MIN", NO_PROGRESS_INBOX_MIN_DEFAULT)
        .saturating_mul(60_000)
}

/// Maximum tolerated forward clock skew for client-supplied liveness timestamps.
pub const MAX_CLOCK_SKEW_MS: i64 = 2 * 60 * 1000;

/// Return true when a liveness timestamp is positive, not beyond the accepted
/// clock-skew upper bound, and inside the fresh-activity window.
pub fn is_fresh_liveness_ts(ts: i64, now: i64) -> bool {
    ts > 0
        && ts <= now.saturating_add(MAX_CLOCK_SKEW_MS)
        && now.saturating_sub(ts) <= LIVE_WORK_WINDOW_MS
}

/// Return true when `branch` is safe to pass to git as a branch/ref argument.
pub fn is_safe_git_branch_ref(branch: &str) -> bool {
    if branch.is_empty() || branch.len() > 255 {
        return false;
    }
    if branch.starts_with('-') || branch.starts_with('/') || branch.starts_with('.') {
        return false;
    }
    if branch.ends_with('/') || branch.ends_with('.') || branch.ends_with(".lock") {
        return false;
    }
    if branch.contains("..")
        || branch.contains("//")
        || branch.contains("@{")
        || branch.contains('\\')
    {
        return false;
    }
    if branch.chars().any(|c| {
        c.is_whitespace() || c.is_control() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[')
    }) {
        return false;
    }
    branch
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'))
}

#[derive(Debug)]
pub enum DbError {
    NotFound(String),
    Validation(String),
    Conflict(String),
    Sqlite(rusqlite::Error),
}

impl DbError {
    /// Construct a 400-class validation error using the HDB contract name.
    ///
    /// `teamd-core` already maps `Validation` to HTTP 400 throughout the
    /// server, and adding a new enum variant would make existing exhaustive
    /// matches in sibling modules non-compilable. This constructor preserves
    /// the `DbError::BadRequest(...)` call contract without breaking them.
    #[allow(non_snake_case)]
    pub fn BadRequest(msg: String) -> DbError {
        DbError::Validation(msg)
    }
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DbError::NotFound(msg) => write!(f, "{msg}"),
            DbError::Validation(msg) => write!(f, "{msg}"),
            DbError::Conflict(msg) => write!(f, "{msg}"),
            DbError::Sqlite(err) => write!(f, "SQLite error: {err}"),
        }
    }
}

impl std::error::Error for DbError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DbError::Sqlite(err) => Some(err),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for DbError {
    fn from(err: rusqlite::Error) -> Self {
        DbError::Sqlite(err)
    }
}

/// Return current UTC epoch timestamp in milliseconds.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn encode_base32_u128(mut value: u128, length: usize) -> String {
    let mut chars = vec![b'0'; length];
    for i in (0..length).rev() {
        chars[i] = CROCKFORD_BASE32[(value & 31) as usize];
        value >>= 5;
    }
    String::from_utf8(chars).expect("CROCKFORD_BASE32 is valid ASCII")
}

/// Generate a ULID-like lexicographically sortable identifier.
pub fn new_id(prefix: &str) -> String {
    let ts = (now_ms() as u128) & ((1u128 << 48) - 1);
    let mut rand_bytes = [0u8; 10];
    rand::thread_rng().fill_bytes(&mut rand_bytes);
    let mut rand_bits: u128 = 0;
    for b in rand_bytes {
        rand_bits = (rand_bits << 8) | (b as u128);
    }
    let ulid = format!(
        "{}{}",
        encode_base32_u128(ts, 10),
        encode_base32_u128(rand_bits, 16)
    );
    if prefix.is_empty() {
        ulid
    } else {
        format!("{prefix}{ulid}")
    }
}

/// Return the lowercase SHA-256 hex digest of a raw token.
pub fn hash_token(raw: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw.as_bytes());
    hex::encode(hasher.finalize())
}

fn generate_urlsafe_token() -> String {
    // 24 random bytes -> 32 URL-safe base64 characters (same entropy as Python secrets.token_urlsafe(24))
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(32);
    for chunk in bytes.chunks_exact(3) {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(URLSAFE_B64[((n >> 18) & 63) as usize] as char);
        out.push(URLSAFE_B64[((n >> 12) & 63) as usize] as char);
        out.push(URLSAFE_B64[((n >> 6) & 63) as usize] as char);
        out.push(URLSAFE_B64[(n & 63) as usize] as char);
    }
    out
}

/// Run a closure inside an atomic SQLite transaction (supporting nested savepoints).
pub fn with_transaction<T, F>(conn: &Connection, f: F) -> Result<T, DbError>
where
    F: FnOnce(&Connection) -> Result<T, DbError>,
{
    if !conn.is_autocommit() {
        let mut buf = [0u8; 4];
        rand::thread_rng().fill_bytes(&mut buf);
        let sp = format!("sp_{}", hex::encode(buf));
        conn.execute_batch(&format!("SAVEPOINT {sp};"))?;
        match f(conn) {
            Ok(val) => {
                conn.execute_batch(&format!("RELEASE SAVEPOINT {sp};"))?;
                Ok(val)
            }
            Err(err) => {
                let _ = conn.execute_batch(&format!(
                    "ROLLBACK TO SAVEPOINT {sp}; RELEASE SAVEPOINT {sp};"
                ));
                Err(err)
            }
        }
    } else {
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        match f(conn) {
            Ok(val) => {
                conn.execute_batch("COMMIT;")?;
                Ok(val)
            }
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK;");
                Err(err)
            }
        }
    }
}

fn row_to_map(row: &Row<'_>, col_names: &[String]) -> rusqlite::Result<Map<String, Value>> {
    let mut map = Map::with_capacity(col_names.len());
    for (idx, name) in col_names.iter().enumerate() {
        let v = match row.get_ref(idx)? {
            rusqlite::types::ValueRef::Null => Value::Null,
            rusqlite::types::ValueRef::Integer(i) => Value::from(i),
            rusqlite::types::ValueRef::Real(f) => Value::from(f),
            rusqlite::types::ValueRef::Text(bytes) => {
                Value::from(String::from_utf8_lossy(bytes).into_owned())
            }
            rusqlite::types::ValueRef::Blob(bytes) => Value::from(hex::encode(bytes)),
        };
        map.insert(name.clone(), v);
    }
    Ok(map)
}

fn query_maps(conn: &Connection, sql: &str, params: &[SqlValue]) -> Result<Vec<Map<String, Value>>, DbError> {
    let mut stmt = conn.prepare(sql)?;
    let col_names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let rows = stmt.query_map(params_from_iter(params.iter()), |row| row_to_map(row, &col_names))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn query_one_map(
    conn: &Connection,
    sql: &str,
    params: &[SqlValue],
) -> Result<Option<Map<String, Value>>, DbError> {
    let mut rows = query_maps(conn, sql, params)?;
    Ok(if rows.is_empty() {
        None
    } else {
        Some(rows.remove(0))
    })
}

fn parse_json_str(raw: Option<&Value>, default: Value) -> Value {
    match raw {
        None | Some(Value::Null) => default,
        Some(Value::Array(_)) | Some(Value::Object(_)) => raw.unwrap().clone(),
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(default),
        _ => default,
    }
}

fn map_str<'a>(m: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    m.get(key).and_then(|v| v.as_str())
}

fn map_i64(m: &Map<String, Value>, key: &str) -> Option<i64> {
    m.get(key).and_then(|v| v.as_i64())
}

fn data_obj(data: &Value) -> Result<&Map<String, Value>, DbError> {
    data.as_object()
        .ok_or_else(|| DbError::Validation("Payload must be a JSON object.".to_string()))
}

fn data_str_trimmed(obj: &Map<String, Value>, key: &str) -> String {
    match obj.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(v) => v.to_string().trim().to_string(),
    }
}

fn data_opt_str(obj: &Map<String, Value>, key: &str) -> Option<String> {
    match obj.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(v) => Some(v.to_string()),
    }
}

/// Returns None when the key is absent. For a present key, inner None means clear-to-null.
fn nullable_text_input(obj: &Map<String, Value>, key: &str) -> Option<Option<String>> {
    if !obj.contains_key(key) {
        return None;
    }
    match obj.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(s)) if s.trim().is_empty() => Some(None),
        Some(Value::String(s)) => Some(Some(s.clone())),
        Some(v) => Some(Some(v.to_string())),
    }
}

fn is_valid_id_segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn validate_repo(raw: Option<&Value>) -> Result<String, DbError> {
    let repo = match raw {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(v) => v.to_string().trim().to_string(),
    };
    let parts: Vec<&str> = repo.split('/').collect();
    if parts.len() != 2 || !is_valid_id_segment(parts[0]) || !is_valid_id_segment(parts[1]) {
        return Err(DbError::Validation(
            "repo must be in 'owner/name' format.".to_string(),
        ));
    }
    Ok(repo)
}

fn slugify_project_id(repo: &str) -> Result<String, DbError> {
    let repo_name = repo.split('/').nth(1).unwrap_or("").to_ascii_lowercase();
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in repo_name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        return Err(DbError::Validation(format!(
            "Could not derive a valid project_id slug from repo: {repo}"
        )));
    }
    Ok(slug)
}

fn parse_bool_flag(value: Option<&Value>, field: &str, default: i64) -> Result<i64, DbError> {
    match value {
        None | Some(Value::Null) => Ok(default),
        Some(Value::String(s)) if s.is_empty() => Ok(default),
        Some(Value::Bool(b)) => Ok(if *b { 1 } else { 0 }),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(0) => Ok(0),
            Some(1) => Ok(1),
            _ => Err(DbError::Validation(format!(
                "{field} must be a boolean or 0/1."
            ))),
        },
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => Ok(1),
            "0" | "false" | "no" => Ok(0),
            _ => Err(DbError::Validation(format!(
                "{field} must be a boolean or 0/1."
            ))),
        },
        _ => Err(DbError::Validation(format!(
            "{field} must be a boolean or 0/1."
        ))),
    }
}

fn parse_drift_warn_n(value: Option<&Value>, default: i64) -> Result<i64, DbError> {
    match value {
        None | Some(Value::Null) => Ok(default),
        Some(Value::String(s)) if s.is_empty() => Ok(default),
        Some(Value::Bool(_)) => Err(DbError::Validation(
            "drift_warn_n must be an integer >= 1.".to_string(),
        )),
        Some(Value::Number(n)) => {
            let parsed = n.as_i64().ok_or_else(|| {
                DbError::Validation("drift_warn_n must be an integer >= 1.".to_string())
            })?;
            if parsed < 1 {
                return Err(DbError::Validation("drift_warn_n must be >= 1.".to_string()));
            }
            Ok(parsed)
        }
        Some(Value::String(s)) => {
            let parsed = s.trim().parse::<i64>().map_err(|_| {
                DbError::Validation("drift_warn_n must be an integer >= 1.".to_string())
            })?;
            if parsed < 1 {
                return Err(DbError::Validation("drift_warn_n must be >= 1.".to_string()));
            }
            Ok(parsed)
        }
        _ => Err(DbError::Validation(
            "drift_warn_n must be an integer >= 1.".to_string(),
        )),
    }
}

fn parse_optional_int(value: Option<&Value>, field: &str) -> Result<Option<i64>, DbError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::Bool(_)) => Err(DbError::Validation(format!(
            "{field} must be an integer or null."
        ))),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| DbError::Validation(format!("{field} must be an integer or null."))),
        Some(Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .map(Some)
            .map_err(|_| DbError::Validation(format!("{field} must be an integer or null."))),
        _ => Err(DbError::Validation(format!(
            "{field} must be an integer or null."
        ))),
    }
}

fn parse_sort_order(value: Option<&Value>, default: i64) -> Result<i64, DbError> {
    match value {
        None | Some(Value::Null) => Ok(default),
        Some(Value::String(s)) if s.is_empty() => Ok(default),
        Some(Value::Bool(_)) => Err(DbError::Validation(
            "sort_order must be an integer.".to_string(),
        )),
        Some(Value::Number(n)) => n
            .as_i64()
            .ok_or_else(|| DbError::Validation("sort_order must be an integer.".to_string())),
        Some(Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| DbError::Validation("sort_order must be an integer.".to_string())),
        _ => Err(DbError::Validation(
            "sort_order must be an integer.".to_string(),
        )),
    }
}

fn validate_date_range(start_at: Option<i64>, due_at: Option<i64>) -> Result<(), DbError> {
    if let (Some(s), Some(d)) = (start_at, due_at) {
        if s > d {
            return Err(DbError::Validation(
                "start_at cannot be greater than due_at.".to_string(),
            ));
        }
    }
    Ok(())
}

fn opt_text_sql(v: Option<String>) -> SqlValue {
    match v {
        Some(s) => SqlValue::Text(s),
        None => SqlValue::Null,
    }
}

fn opt_int_sql(v: Option<i64>) -> SqlValue {
    match v {
        Some(i) => SqlValue::Integer(i),
        None => SqlValue::Null,
    }
}

fn round_pct(done: usize, total: usize) -> i64 {
    if total == 0 {
        return 0;
    }
    (((done as f64) / (total as f64)) * 100.0).round() as i64
}

fn is_unapproved_proposal_map(task: &Map<String, Value>) -> bool {
    let proposed = map_str(task, "proposed_by_person_id").is_some_and(|s| !s.is_empty());
    let approved = map_i64(task, "approved_at").is_some();
    proposed && !approved
}

fn is_countable_progress_task_map(task: &Map<String, Value>) -> bool {
    map_str(task, "status") != Some("cancelled") && !is_unapproved_proposal_map(task)
}

fn is_done_progress_task_map(task: &Map<String, Value>) -> bool {
    is_countable_progress_task_map(task)
        && map_str(task, "status").is_some_and(|s| PROGRESS_DONE_STATUSES.contains(&s))
}

fn is_countable_progress_task(task: &Value) -> bool {
    task.get("status").and_then(Value::as_str) != Some("cancelled") && !is_unapproved_proposal(task)
}

fn is_done_progress_task(task: &Value) -> bool {
    is_countable_progress_task(task)
        && task
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|s| PROGRESS_DONE_STATUSES.contains(&s))
}

fn default_project_id(conn: &Connection) -> Result<Option<String>, DbError> {
    let row = query_one_map(
        conn,
        "SELECT project_id FROM projects ORDER BY created_at ASC LIMIT 1",
        &[],
    )?;
    Ok(row.and_then(|m| map_str(&m, "project_id").map(|s| s.to_string())))
}

fn resolve_area_row(
    conn: &Connection,
    area_ref: &str,
    project_id: Option<&str>,
) -> Result<Option<Map<String, Value>>, DbError> {
    if let Some(row) = query_one_map(
        conn,
        "SELECT * FROM areas WHERE area_id = ?",
        &[SqlValue::Text(area_ref.to_string())],
    )? {
        return Ok(Some(row));
    }
    if let Some(pid) = project_id {
        return query_one_map(
            conn,
            "SELECT * FROM areas WHERE project_id = ? AND name = ?",
            &[
                SqlValue::Text(pid.to_string()),
                SqlValue::Text(area_ref.to_string()),
            ],
        );
    }
    query_one_map(
        conn,
        "SELECT * FROM areas WHERE name = ?",
        &[SqlValue::Text(area_ref.to_string())],
    )
}

fn severity_rank(sev: &str) -> i32 {
    match sev {
        "critical" => 0,
        "warn" => 1,
        "info" => 2,
        _ => 9,
    }
}

// ---------------------------------------------------------------------------
// Telemetry & Projects
// ---------------------------------------------------------------------------

fn bad_request(msg: impl Into<String>) -> DbError {
    DbError::BadRequest(msg.into())
}
