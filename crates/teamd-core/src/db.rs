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

const CROCKFORD_BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const URLSAFE_B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub const ACTIVE_TASK_STATUSES: &[&str] = &["dispatched", "accepted", "running", "verifying"];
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
/// Valid upstream MCP transports for `mcp_connections.transport`.
pub const VALID_MCP_TRANSPORTS: &[&str] = &["streamable_http", "sse"];
/// Valid auth kinds for upstream MCP connections (`secret` is required for `bearer`).
pub const VALID_MCP_AUTH_KINDS: &[&str] = &["none", "bearer"];
/// Valid `task_comments.entry_kind` values (worklog / comment / blocker / decision).
pub const VALID_TASK_COMMENT_KINDS: &[&str] = &["worklog", "comment", "blocker", "decision"];
/// Fresh activity window used to distinguish live work from stale running tasks.
pub const LIVE_WORK_WINDOW_MS: i64 = 10 * 60 * 1000;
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

pub const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS projects (
  project_id     TEXT PRIMARY KEY,
  name           TEXT NOT NULL DEFAULT '',
  description    TEXT NOT NULL DEFAULT '',
  repo           TEXT NOT NULL UNIQUE,
  default_branch TEXT NOT NULL DEFAULT 'main',
  status         TEXT NOT NULL DEFAULT 'active',
  deploy_env     TEXT NOT NULL DEFAULT '',
  deploy_url     TEXT NOT NULL DEFAULT '',
  ci_ready       INTEGER NOT NULL DEFAULT 0,
  ruleset_ready  INTEGER NOT NULL DEFAULT 0,
  drift_warn_n   INTEGER NOT NULL DEFAULT 20,
  merge_strategy TEXT NOT NULL DEFAULT 'squash',
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER,
  local_path     TEXT NOT NULL DEFAULT '',
  remote_todos_json TEXT NOT NULL DEFAULT '',
  remote_todos_synced_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS milestones (
  milestone_id      TEXT PRIMARY KEY,
  project_id        TEXT NOT NULL REFERENCES projects(project_id),
  title             TEXT NOT NULL,
  goal_criteria     TEXT NOT NULL,
  start_at          INTEGER,
  due_at            INTEGER,
  status            TEXT NOT NULL DEFAULT 'planned',
  sort_order        INTEGER NOT NULL DEFAULT 0,
  last_broadcast_at INTEGER,
  notified_count    INTEGER NOT NULL DEFAULT 0,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS devices (
  host_id        TEXT PRIMARY KEY,
  display_name   TEXT NOT NULL,
  tailscale_ip   TEXT,
  token_hash     TEXT NOT NULL,
  status         TEXT NOT NULL DEFAULT 'active',
  last_seen_at   INTEGER,
  created_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS members (
  peer_id        TEXT PRIMARY KEY,
  host_id        TEXT NOT NULL REFERENCES devices(host_id),
  agent_id       TEXT NOT NULL,
  display_name   TEXT NOT NULL,
  role           TEXT NOT NULL DEFAULT 'coder',
  skills         TEXT NOT NULL DEFAULT '[]',
  capacity       INTEGER NOT NULL DEFAULT 1,
  active         INTEGER NOT NULL DEFAULT 1,
  created_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS areas (
  area_id         TEXT PRIMARY KEY,
  project_id      TEXT NOT NULL REFERENCES projects(project_id),
  name            TEXT NOT NULL,
  description     TEXT NOT NULL DEFAULT '',
  scope_globs     TEXT NOT NULL,
  branch          TEXT NOT NULL,
  branch_mode     TEXT NOT NULL DEFAULT 'two_tier',
  owner_host_id   TEXT REFERENCES devices(host_id),
  base_commit     TEXT,
  merge_order     TEXT NOT NULL DEFAULT '[]',
  branch_state    TEXT NOT NULL DEFAULT 'provisioned',
  head_sha        TEXT,
  ahead_by        INTEGER NOT NULL DEFAULT 0,
  behind_by       INTEGER NOT NULL DEFAULT 0,
  open_pr_number  INTEGER,
  ci_status       TEXT,
  mergeable_state TEXT,
  area_violation  INTEGER NOT NULL DEFAULT 0,
  last_synced_at  INTEGER,
  approved_by     TEXT,
  approved_at     INTEGER,
  created_at      INTEGER NOT NULL,
  recent_commits_json TEXT,
  pr_title        TEXT,
  pr_summary      TEXT,
  pr_additions    INTEGER NOT NULL DEFAULT 0,
  pr_deletions    INTEGER NOT NULL DEFAULT 0,
  pr_changed_files INTEGER NOT NULL DEFAULT 0,
  pr_files_json   TEXT,
  ci_checks_json  TEXT,
  UNIQUE(project_id, name)
);

CREATE TABLE IF NOT EXISTS tasks (
  task_id        TEXT PRIMARY KEY,
  project_id     TEXT NOT NULL REFERENCES projects(project_id),
  milestone_id   TEXT REFERENCES milestones(milestone_id),
  area_id        TEXT NOT NULL REFERENCES areas(area_id),
  parent_task_id TEXT REFERENCES tasks(task_id),
  title          TEXT NOT NULL,
  priority       TEXT NOT NULL DEFAULT 'P1',
  start_at       INTEGER,
  due_at         INTEGER,
  depends_on     TEXT NOT NULL DEFAULT '[]',
  sort_order     INTEGER NOT NULL DEFAULT 0,
  assignee_id    TEXT REFERENCES members(peer_id),
  verifier_id    TEXT REFERENCES members(peer_id),
  status         TEXT NOT NULL DEFAULT 'queued',
  attempt        INTEGER NOT NULL DEFAULT 0,
  broker_msg_id  INTEGER,
  fork_id        TEXT,
  target_head    TEXT,
  branch         TEXT,
  pr_number      INTEGER,
  merge_sha      TEXT,
  lease_until    INTEGER,
  last_heartbeat INTEGER,
  reworks        INTEGER NOT NULL DEFAULT 0,
  close_reason   TEXT,
  created_by     TEXT NOT NULL,
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL,
  description    TEXT NOT NULL DEFAULT '',
  spec_url       TEXT,
  spec_path      TEXT,
  issue_url      TEXT,
  issue_number   INTEGER,
  acceptance_criteria_json TEXT
);

CREATE TABLE IF NOT EXISTS evidence (
  evidence_id       TEXT PRIMARY KEY,
  idempotency_key   TEXT NOT NULL UNIQUE,
  task_id           TEXT NOT NULL REFERENCES tasks(task_id),
  fork_id           TEXT NOT NULL,
  fork_status       TEXT NOT NULL,
  target_head       TEXT NOT NULL,
  decision          TEXT NOT NULL,
  producer_model    TEXT,
  merge_danger_door TEXT,
  merge_danger_rad  TEXT,
  reporter_host_id  TEXT NOT NULL REFERENCES devices(host_id),
  reporter_peer_id  TEXT NOT NULL,
  verdict_sha256    TEXT NOT NULL,
  payload_path      TEXT NOT NULL,
  valid             INTEGER NOT NULL,
  reject_reason     TEXT,
  reported_at       INTEGER NOT NULL,
  received_at       INTEGER NOT NULL,
  input_tokens      INTEGER NOT NULL DEFAULT 0,
  output_tokens     INTEGER NOT NULL DEFAULT 0,
  cache_read_tokens INTEGER NOT NULL DEFAULT 0,
  cache_write_tokens INTEGER NOT NULL DEFAULT 0,
  cost_usd          REAL NOT NULL DEFAULT 0.0,
  cost_status       TEXT NOT NULL DEFAULT 'unknown'
);

CREATE TABLE IF NOT EXISTS task_audit (
  seq       INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id   TEXT NOT NULL,
  at        INTEGER NOT NULL,
  actor     TEXT NOT NULL,
  event     TEXT NOT NULL,
  detail    TEXT
);

CREATE TABLE IF NOT EXISTS threads (
  thread_id      TEXT PRIMARY KEY,
  project_id     TEXT NOT NULL REFERENCES projects(project_id),
  area_id        TEXT REFERENCES areas(area_id),
  related_areas  TEXT NOT NULL DEFAULT '[]',
  milestone_id   TEXT REFERENCES milestones(milestone_id),
  task_id        TEXT REFERENCES tasks(task_id),
  kind           TEXT NOT NULL,
  severity       TEXT NOT NULL DEFAULT 'warn',
  status         TEXT NOT NULL DEFAULT 'open',
  title          TEXT NOT NULL,
  created_by     TEXT NOT NULL,
  resolution     TEXT,
  decision_question TEXT,
  context_summary TEXT,
  options_json   TEXT,
  recommendation TEXT,
  approve_effect TEXT,
  reject_effect  TEXT,
  waiting_on     TEXT,
  waiting_reason TEXT,
  decided_by     TEXT,
  decided_at     INTEGER,
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS thread_comments (
  comment_id     TEXT PRIMARY KEY,
  thread_id      TEXT NOT NULL REFERENCES threads(thread_id),
  author         TEXT NOT NULL,
  body           TEXT NOT NULL,
  mentions       TEXT NOT NULL DEFAULT '[]',
  evidence_ref   TEXT,
  created_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS thread_interactions (
  interaction_id TEXT PRIMARY KEY,
  thread_id      TEXT NOT NULL,
  task_id        TEXT,
  kind           TEXT NOT NULL DEFAULT 'question_card',
  payload_json   TEXT NOT NULL,
  answers_json   TEXT,
  status         TEXT NOT NULL DEFAULT 'open',
  created_by     TEXT NOT NULL DEFAULT 'agent',
  created_at     INTEGER NOT NULL,
  expires_at     INTEGER NOT NULL,
  answered_by    TEXT,
  answered_at    INTEGER
);

CREATE TABLE IF NOT EXISTS task_comments (
  comment_id     TEXT PRIMARY KEY,
  task_id        TEXT NOT NULL,
  author         TEXT NOT NULL,
  body           TEXT NOT NULL,
  mentions       TEXT NOT NULL DEFAULT '[]',
  evidence_ref   TEXT,
  created_at     INTEGER NOT NULL,
  entry_kind     TEXT NOT NULL DEFAULT 'comment'
);

CREATE TABLE IF NOT EXISTS project_members (
  project_id          TEXT NOT NULL,
  peer_id             TEXT NOT NULL,
  project_role        TEXT NOT NULL DEFAULT 'contributor',
  owned_area_ids_json TEXT NOT NULL DEFAULT '[]',
  notes               TEXT NOT NULL DEFAULT '',
  assigned_at         INTEGER NOT NULL,
  PRIMARY KEY (project_id, peer_id)
);

CREATE INDEX IF NOT EXISTS idx_project_members_project ON project_members(project_id);

CREATE TABLE IF NOT EXISTS enrollment_codes (
  code_hash    TEXT PRIMARY KEY,
  os           TEXT NOT NULL DEFAULT 'macos',
  display_name TEXT NOT NULL DEFAULT '',
  teamd_url    TEXT NOT NULL DEFAULT '',
  expires_at   INTEGER NOT NULL,
  used_at      INTEGER,
  used_by_host TEXT,
  created_at   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS app_settings (
  key        TEXT PRIMARY KEY,
  value      TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS pairing_codes (
  code_hash          TEXT PRIMARY KEY,
  created_by_cred_id TEXT,
  label_hint         TEXT NOT NULL DEFAULT '',
  created_at         INTEGER NOT NULL,
  expires_at         INTEGER NOT NULL,
  consumed_at        INTEGER,
  revoked_at         INTEGER
);

CREATE TABLE IF NOT EXISTS access_credentials (
  cred_id      TEXT PRIMARY KEY,
  kind         TEXT NOT NULL,
  label        TEXT NOT NULL DEFAULT '',
  origin       TEXT NOT NULL DEFAULT '',
  secret_hash  TEXT NOT NULL UNIQUE,
  dpop_jkt     TEXT,
  secure_only  INTEGER NOT NULL DEFAULT 0,
  created_at   INTEGER NOT NULL,
  last_used_at INTEGER,
  expires_at   INTEGER,
  revoked_at   INTEGER
);

CREATE INDEX IF NOT EXISTS idx_milestones_project ON milestones(project_id);
CREATE INDEX IF NOT EXISTS idx_members_host ON members(host_id);
CREATE INDEX IF NOT EXISTS idx_areas_project ON areas(project_id);
CREATE INDEX IF NOT EXISTS idx_tasks_project ON tasks(project_id);
CREATE INDEX IF NOT EXISTS idx_tasks_milestone ON tasks(milestone_id);
CREATE INDEX IF NOT EXISTS idx_tasks_area ON tasks(area_id);
CREATE INDEX IF NOT EXISTS idx_tasks_assignee_status ON tasks(assignee_id, status);
CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
CREATE INDEX IF NOT EXISTS idx_task_audit_task ON task_audit(task_id, seq);
CREATE INDEX IF NOT EXISTS idx_threads_project ON threads(project_id);
CREATE INDEX IF NOT EXISTS idx_threads_area ON threads(area_id);
CREATE INDEX IF NOT EXISTS idx_threads_status ON threads(status);
CREATE INDEX IF NOT EXISTS idx_thread_comments_thread ON thread_comments(thread_id, created_at);
CREATE INDEX IF NOT EXISTS idx_thread_interactions_thread
  ON thread_interactions(thread_id, status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_task_comments_task ON task_comments(task_id, created_at);
CREATE INDEX IF NOT EXISTS idx_enrollment_codes_expires ON enrollment_codes(expires_at);
CREATE INDEX IF NOT EXISTS idx_pairing_codes_expires ON pairing_codes(expires_at);

CREATE TABLE IF NOT EXISTS mcp_connections (
    conn_id           TEXT PRIMARY KEY,
    name              TEXT NOT NULL UNIQUE,
    endpoint_url      TEXT NOT NULL,
    transport         TEXT NOT NULL DEFAULT 'streamable_http',
    auth_kind         TEXT NOT NULL DEFAULT 'none',
    secret_ciphertext TEXT,
    secret_nonce      TEXT,
    enabled           INTEGER NOT NULL DEFAULT 1,
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS mcp_acl_rules (
    rule_id                    TEXT PRIMARY KEY,
    conn_id                    TEXT NOT NULL,
    project_id                 TEXT NOT NULL DEFAULT '*',
    scope_id                   TEXT NOT NULL DEFAULT '*',
    allow_tools_json           TEXT NOT NULL DEFAULT '["*"]',
    deny_tools_json            TEXT NOT NULL DEFAULT '[]',
    require_approval_tools_json TEXT NOT NULL DEFAULT '[]',
    created_at                 INTEGER NOT NULL,
    updated_at                 INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_mcp_connections_name ON mcp_connections(name);
CREATE INDEX IF NOT EXISTS idx_mcp_acl_rules_conn ON mcp_acl_rules(conn_id);
"#;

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

/// Open a SQLite connection configured for WAL mode, foreign keys, and busy timeout.
pub fn connect(path: &Path) -> Result<Connection, DbError> {
    let path_str = path.to_string_lossy();
    let conn = if path_str == ":memory:" {
        Connection::open_in_memory()?
    } else {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| {
                    DbError::Validation(format!("Failed to create parent directory: {e}"))
                })?;
            }
        }
        Connection::open(path)?
    };
    conn.busy_timeout(Duration::from_millis(5000))?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;")?;
    Ok(conn)
}

fn table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>, DbError> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<HashSet<_>, _>>()?;
    Ok(cols)
}

fn table_column_nullable(conn: &Connection, table: &str, column: &str) -> Result<bool, DbError> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(1)?, row.get::<_, i64>(3)?))
        })?
        .collect::<Result<Vec<(String, i64)>, _>>()?;
    Ok(cols
        .iter()
        .find(|(name, _)| name == column)
        .map(|(_, notnull)| *notnull == 0)
        .unwrap_or(true))
}

fn ensure_column(
    conn: &Connection,
    table: &str,
    existing_cols: &HashSet<String>,
    col_name: &str,
    col_def: &str,
) -> Result<(), DbError> {
    if !existing_cols.contains(col_name) {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {col_name} {col_def}"),
            [],
        )?;
    }
    Ok(())
}

/// Create all 10 tables and indexes if they do not exist, and run safe ALTER TABLE migrations.
pub fn init_db(conn: &Connection) -> Result<(), DbError> {
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
    conn.execute_batch(SCHEMA_SQL)?;

    let proj_cols = table_columns(conn, "projects")?;
    ensure_column(conn, "projects", &proj_cols, "name", "TEXT NOT NULL DEFAULT ''")?;
    ensure_column(
        conn,
        "projects",
        &proj_cols,
        "description",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(
        conn,
        "projects",
        &proj_cols,
        "status",
        "TEXT NOT NULL DEFAULT 'active'",
    )?;
    ensure_column(
        conn,
        "projects",
        &proj_cols,
        "deploy_env",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(
        conn,
        "projects",
        &proj_cols,
        "deploy_url",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(
        conn,
        "projects",
        &proj_cols,
        "ruleset_ready",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "projects",
        &proj_cols,
        "merge_strategy",
        "TEXT NOT NULL DEFAULT 'squash'",
    )?;
    ensure_column(conn, "projects", &proj_cols, "updated_at", "INTEGER")?;
    ensure_column(
        conn,
        "projects",
        &proj_cols,
        "local_path",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(
        conn,
        "projects",
        &proj_cols,
        "remote_todos_json",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(
        conn,
        "projects",
        &proj_cols,
        "remote_todos_synced_at",
        "INTEGER NOT NULL DEFAULT 0",
    )?;

    let ms_cols = table_columns(conn, "milestones")?;
    ensure_column(conn, "milestones", &ms_cols, "start_at", "INTEGER")?;
    ensure_column(
        conn,
        "milestones",
        &ms_cols,
        "sort_order",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "milestones", &ms_cols, "last_broadcast_at", "INTEGER")?;
    ensure_column(
        conn,
        "milestones",
        &ms_cols,
        "notified_count",
        "INTEGER NOT NULL DEFAULT 0",
    )?;

    let task_cols = table_columns(conn, "tasks")?;
    ensure_column(conn, "tasks", &task_cols, "start_at", "INTEGER")?;
    ensure_column(
        conn,
        "tasks",
        &task_cols,
        "sort_order",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "tasks",
        &task_cols,
        "description",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(conn, "tasks", &task_cols, "spec_url", "TEXT")?;
    ensure_column(conn, "tasks", &task_cols, "spec_path", "TEXT")?;
    ensure_column(conn, "tasks", &task_cols, "issue_url", "TEXT")?;
    ensure_column(conn, "tasks", &task_cols, "issue_number", "INTEGER")?;
    ensure_column(
        conn,
        "tasks",
        &task_cols,
        "acceptance_criteria_json",
        "TEXT",
    )?;

    let ev_cols = table_columns(conn, "evidence")?;
    ensure_column(
        conn,
        "evidence",
        &ev_cols,
        "input_tokens",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "evidence",
        &ev_cols,
        "output_tokens",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "evidence",
        &ev_cols,
        "cache_read_tokens",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "evidence",
        &ev_cols,
        "cache_write_tokens",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "evidence",
        &ev_cols,
        "cost_usd",
        "REAL NOT NULL DEFAULT 0.0",
    )?;
    ensure_column(
        conn,
        "evidence",
        &ev_cols,
        "cost_status",
        "TEXT NOT NULL DEFAULT 'unknown'",
    )?;

    let comment_cols = table_columns(conn, "task_comments")?;
    ensure_column(
        conn,
        "task_comments",
        &comment_cols,
        "entry_kind",
        "TEXT NOT NULL DEFAULT 'comment'",
    )?;

    let area_cols = table_columns(conn, "areas")?;
    ensure_column(conn, "areas", &area_cols, "recent_commits_json", "TEXT")?;
    ensure_column(conn, "areas", &area_cols, "pr_title", "TEXT")?;
    ensure_column(conn, "areas", &area_cols, "pr_summary", "TEXT")?;
    ensure_column(
        conn,
        "areas",
        &area_cols,
        "pr_additions",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "areas",
        &area_cols,
        "pr_deletions",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "areas",
        &area_cols,
        "pr_changed_files",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "areas", &area_cols, "pr_files_json", "TEXT")?;
    ensure_column(conn, "areas", &area_cols, "ci_checks_json", "TEXT")?;
    ensure_column(
        conn,
        "areas",
        &area_cols,
        "description",
        "TEXT NOT NULL DEFAULT ''",
    )?;

    let thread_cols = table_columns(conn, "threads")?;
    for (col, def) in [
        ("decision_question", "TEXT"),
        ("context_summary", "TEXT"),
        ("options_json", "TEXT"),
        ("recommendation", "TEXT"),
        ("approve_effect", "TEXT"),
        ("reject_effect", "TEXT"),
        ("waiting_on", "TEXT"),
        ("waiting_reason", "TEXT"),
    ] {
        ensure_column(conn, "threads", &thread_cols, col, def)?;
    }

    conn.execute_batch("PRAGMA foreign_keys=ON;")?;
    Ok(())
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

fn normalize_glob(pattern: &str) -> String {
    let mut p = pattern.trim().replace('\\', "/");
    while let Some(stripped) = p.strip_prefix("./") {
        p = stripped.to_string();
    }
    let mut collapsed = String::with_capacity(p.len());
    let mut prev_slash = false;
    for ch in p.chars() {
        if ch == '/' {
            if !prev_slash {
                collapsed.push(ch);
            }
            prev_slash = true;
        } else {
            collapsed.push(ch);
            prev_slash = false;
        }
    }
    if collapsed.len() > 1 && collapsed.ends_with('/') {
        while collapsed.len() > 1 && collapsed.ends_with('/') {
            collapsed.pop();
        }
    }
    collapsed
}

fn static_prefix(pattern: &str) -> String {
    let mut idx = pattern.len();
    for ch in ['*', '?', '['] {
        if let Some(pos) = pattern.find(ch) {
            if pos < idx {
                idx = pos;
            }
        }
    }
    let mut prefix = &pattern[..idx];
    if idx < pattern.len() {
        if let Some(pos) = prefix.rfind('/') {
            prefix = &prefix[..pos];
        } else {
            prefix = "";
        }
    }
    prefix.trim_end_matches('/').to_string()
}

fn is_dir_prefix(parent: &str, child: &str) -> bool {
    if parent.is_empty() {
        return true;
    }
    child == parent || child.starts_with(&format!("{parent}/"))
}

/// Conservative static overlap check between two path glob patterns.
pub fn globs_overlap(glob_a: &str, glob_b: &str) -> bool {
    let a = normalize_glob(glob_a);
    let b = normalize_glob(glob_b);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    if matches!(a.as_str(), "*" | "**" | "**/*") || matches!(b.as_str(), "*" | "**" | "**/*") {
        return true;
    }
    let pa = static_prefix(&a);
    let pb = static_prefix(&b);
    let a_has_wild = a.contains('*') || a.contains('?') || a.contains('[');
    let b_has_wild = b.contains('*') || b.contains('?') || b.contains('[');
    if a_has_wild && is_dir_prefix(&pa, &pb) {
        return true;
    }
    if b_has_wild && is_dir_prefix(&pb, &pa) {
        return true;
    }
    false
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

pub fn get_telemetry_summary(
    conn: &Connection,
    project_id: Option<&str>,
) -> Result<Value, DbError> {
    let row: (i64, i64, i64, f64, i64, i64) =
        if let Some(pid) = project_id.filter(|s| !s.is_empty()) {
            conn.query_row(
                "SELECT
                    COALESCE(SUM(e.input_tokens), 0),
                    COALESCE(SUM(e.output_tokens), 0),
                    COALESCE(SUM(e.cache_read_tokens + e.cache_write_tokens), 0),
                    COALESCE(SUM(e.cost_usd), 0.0),
                    COUNT(*),
                    COALESCE(SUM(CASE
                        WHEN LOWER(TRIM(COALESCE(e.cost_status, 'unknown'))) NOT IN ('', 'unknown')
                        THEN 1 ELSE 0 END), 0)
                 FROM evidence e
                 INNER JOIN tasks t ON t.task_id = e.task_id
                 WHERE t.project_id = ?1",
                [pid],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?
        } else {
            conn.query_row(
                "SELECT
                    COALESCE(SUM(e.input_tokens), 0),
                    COALESCE(SUM(e.output_tokens), 0),
                    COALESCE(SUM(e.cache_read_tokens + e.cache_write_tokens), 0),
                    COALESCE(SUM(e.cost_usd), 0.0),
                    COUNT(*),
                    COALESCE(SUM(CASE
                        WHEN LOWER(TRIM(COALESCE(e.cost_status, 'unknown'))) NOT IN ('', 'unknown')
                        THEN 1 ELSE 0 END), 0)
                 FROM evidence e",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?
        };

    Ok(json!({
        "total_input_tokens": row.0,
        "total_output_tokens": row.1,
        "total_cache_tokens": row.2,
        "total_cost_usd": row.3,
        "evidence_count": row.4,
        "cost_known_count": row.5,
    }))
}

fn project_summary(
    conn: &Connection,
    project_id: &str,
    local_path: &str,
    remote_todos_json: &str,
) -> Result<Value, DbError> {
    let milestone_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM milestones WHERE project_id = ?",
        [project_id],
        |row| row.get(0),
    )?;

    let area_rows = query_maps(
        conn,
        "SELECT branch_state, area_violation, open_pr_number FROM areas WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?;
    let area_count = area_rows.len();
    let drift_count = area_rows
        .iter()
        .filter(|a| {
            map_str(a, "branch_state") == Some("drift_warn")
                || map_i64(a, "area_violation").unwrap_or(0) != 0
        })
        .count();

    let task_rows = query_maps(
        conn,
        "SELECT status, pr_number, lease_until, last_heartbeat, updated_at FROM tasks WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?;
    let task_total = task_rows.len();
    let task_done = task_rows
        .iter()
        .filter(|t| map_str(t, "status") == Some("done"))
        .count();
    let task_running = task_rows
        .iter()
        .filter(|t| {
            map_str(t, "status")
                .map(|s| ACTIVE_TASK_STATUSES.contains(&s))
                .unwrap_or(false)
        })
        .count();
    let task_blocked = task_rows
        .iter()
        .filter(|t| map_str(t, "status") == Some("blocked"))
        .count();

    let now = now_ms();
    let max_valid_ts = now.saturating_add(MAX_CLOCK_SKEW_MS);
    let mut task_live_running = 0usize;
    let mut task_live_verifying = 0usize;
    let mut task_stale_active = 0usize;
    let mut task_assigned_waiting = 0usize;
    let mut task_queued = 0usize;
    let mut live_lease_until: Option<i64> = None;
    let mut last_active_at: Option<i64> = None;
    for task in &task_rows {
        let status = map_str(task, "status").unwrap_or("");
        if matches!(status, "dispatched" | "accepted") {
            task_assigned_waiting += 1;
        }
        if status == "queued" {
            task_queued += 1;
        }
        if status != "running" && status != "verifying" {
            continue;
        }

        let lease_until = map_i64(task, "lease_until");
        let lease_live = lease_until.map(|lease| lease > now).unwrap_or(false);
        let heartbeat_live = map_i64(task, "last_heartbeat")
            .map(|heartbeat| is_fresh_liveness_ts(heartbeat, now))
            .unwrap_or(false);
        let updated_live = map_i64(task, "updated_at")
            .map(|updated| is_fresh_liveness_ts(updated, now))
            .unwrap_or(false);
        if lease_live || heartbeat_live || updated_live {
            if status == "running" {
                task_live_running += 1;
            } else {
                task_live_verifying += 1;
            }
        } else {
            task_stale_active += 1;
        }

        if let Some(lease) = lease_until.filter(|lease| *lease > now) {
            live_lease_until = Some(live_lease_until.map_or(lease, |current| current.max(lease)));
        }
        for active_at in [map_i64(task, "last_heartbeat"), map_i64(task, "updated_at")]
            .into_iter()
            .flatten()
            .filter(|active_at| *active_at > 0 && *active_at <= max_valid_ts)
        {
            last_active_at = Some(last_active_at.map_or(active_at, |current| current.max(active_at)));
        }
    }
    let task_live_working = task_live_running + task_live_verifying;

    let mut open_prs: HashSet<i64> = HashSet::new();
    for a in &area_rows {
        if let Some(pr) = map_i64(a, "open_pr_number") {
            if map_str(a, "branch_state") != Some("merged") {
                open_prs.insert(pr);
            }
        }
    }
    for t in &task_rows {
        if let Some(pr) = map_i64(t, "pr_number") {
            let st = map_str(t, "status").unwrap_or("");
            if !CLOSED_TASK_STATUSES.contains(&st) {
                open_prs.insert(pr);
            }
        }
    }

    let inbox_count = list_inbox(conn, Some(project_id))?.len();
    let pct = round_pct(task_done, task_total);
    let telemetry = get_telemetry_summary(conn, Some(project_id))?;

    let mut summary = Map::new();
    summary.insert("milestone_count".into(), json!(milestone_count));
    summary.insert("area_count".into(), json!(area_count));
    summary.insert("task_total".into(), json!(task_total));
    summary.insert("task_done".into(), json!(task_done));
    summary.insert("task_running".into(), json!(task_running));
    summary.insert("task_blocked".into(), json!(task_blocked));
    summary.insert("task_live_running".into(), json!(task_live_running));
    summary.insert("task_live_verifying".into(), json!(task_live_verifying));
    summary.insert("task_live_working".into(), json!(task_live_working));
    summary.insert("task_stale_active".into(), json!(task_stale_active));
    summary.insert("task_assigned_waiting".into(), json!(task_assigned_waiting));
    summary.insert("task_queued".into(), json!(task_queued));
    summary.insert("live_lease_until".into(), json!(live_lease_until));
    summary.insert("last_active_at".into(), json!(last_active_at));
    summary.insert("open_pr_count".into(), json!(open_prs.len()));
    summary.insert("inbox_count".into(), json!(inbox_count));
    summary.insert("drift_count".into(), json!(drift_count));
    summary.insert("pct".into(), json!(pct));
    summary.insert("telemetry".into(), telemetry);

    let trimmed_path = local_path.trim();
    let mut repo_todos_value: Option<Value> = None;
    if !trimmed_path.is_empty() {
        if let Some(local_todos) = crate::todo_scan::scan_repo_todos(Path::new(trimmed_path)) {
            if let Ok(mut val) = serde_json::to_value(local_todos) {
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("source".into(), Value::from("local"));
                }
                repo_todos_value = Some(val);
            }
        }
    }

    if repo_todos_value.is_none() && !remote_todos_json.trim().is_empty() {
        if let Ok(mut val) = serde_json::from_str::<Value>(remote_todos_json) {
            if let Some(obj) = val.as_object_mut() {
                obj.insert("source".into(), Value::from("github"));
                repo_todos_value = Some(val);
            }
        }
    }

    if let Some(val) = repo_todos_value {
        summary.insert("repo_todos".into(), val);
    }

    Ok(Value::Object(summary))
}

fn enrich_project_row(conn: &Connection, mut row: Map<String, Value>) -> Result<Value, DbError> {
    let pid = map_str(&row, "project_id").unwrap_or("").to_string();
    let name_trimmed = map_str(&row, "name").unwrap_or("").trim().to_string();
    let name = if name_trimmed.is_empty() {
        pid.clone()
    } else {
        name_trimmed
    };
    let description = map_str(&row, "description").unwrap_or("").to_string();
    let status = match map_str(&row, "status") {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => "active".to_string(),
    };
    let deploy_env = map_str(&row, "deploy_env").unwrap_or("").to_string();
    let deploy_url = map_str(&row, "deploy_url").unwrap_or("").to_string();
    let ci_ready = map_i64(&row, "ci_ready").unwrap_or(0);
    let ruleset_ready = map_i64(&row, "ruleset_ready").unwrap_or(0);
    let drift_warn_n = match map_i64(&row, "drift_warn_n") {
        Some(n) if n > 0 => n,
        _ => 20,
    };
    let merge_strategy = match map_str(&row, "merge_strategy") {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => "squash".to_string(),
    };
    let local_path = map_str(&row, "local_path").unwrap_or("").to_string();
    let remote_todos_json = map_str(&row, "remote_todos_json").unwrap_or("").to_string();

    row.insert("name".into(), Value::from(name));
    row.insert("description".into(), Value::from(description));
    row.insert("status".into(), Value::from(status));
    row.insert("deploy_env".into(), Value::from(deploy_env));
    row.insert("deploy_url".into(), Value::from(deploy_url));
    row.insert("ci_ready".into(), Value::from(ci_ready));
    row.insert("ruleset_ready".into(), Value::from(ruleset_ready));
    row.insert("drift_warn_n".into(), Value::from(drift_warn_n));
    row.insert("merge_strategy".into(), Value::from(merge_strategy));
    row.insert("local_path".into(), Value::from(local_path.clone()));
    row.insert(
        "summary".into(),
        project_summary(conn, &pid, &local_path, &remote_todos_json)?,
    );
    Ok(Value::Object(row))
}

pub fn list_projects(conn: &Connection, include_archived: bool) -> Result<Vec<Value>, DbError> {
    let sql = if include_archived {
        "SELECT * FROM projects ORDER BY created_at ASC"
    } else {
        "SELECT * FROM projects WHERE status != 'archived' ORDER BY created_at ASC"
    };
    let rows = query_maps(conn, sql, &[])?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(enrich_project_row(conn, r)?);
    }
    Ok(out)
}

pub fn get_project(conn: &Connection, project_id: &str) -> Result<Option<Value>, DbError> {
    let row = query_one_map(
        conn,
        "SELECT * FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?;
    match row {
        Some(r) => Ok(Some(enrich_project_row(conn, r)?)),
        None => Ok(None),
    }
}

/// Persist the latest remotely synchronized repository TODO summary for a project.
pub fn save_project_remote_todos(
    conn: &Connection,
    project_id: &str,
    summary_json: &str,
    synced_at_ms: i64,
) -> Result<(), DbError> {
    let project_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM projects WHERE project_id = ?1",
        [project_id],
        |row| row.get(0),
    )?;
    if project_count == 0 {
        return Err(DbError::NotFound(format!(
            "Project not found: {project_id}"
        )));
    }

    conn.execute(
        "UPDATE projects
         SET remote_todos_json = ?1,
             remote_todos_synced_at = ?2
         WHERE project_id = ?3",
        rusqlite::params![summary_json, synced_at_ms, project_id],
    )?;
    Ok(())
}

/// Return the parsed remote TODO summary and sync timestamp when stored JSON is non-empty and valid.
pub fn get_project_remote_todos(
    conn: &Connection,
    project_id: &str,
) -> Result<Option<(Value, i64)>, DbError> {
    let row = conn.query_row(
        "SELECT remote_todos_json, remote_todos_synced_at FROM projects WHERE project_id = ?1",
        [project_id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
    );

    let (raw_json, synced_at_ms) = match row {
        Ok(values) => values,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    if raw_json.trim().is_empty() {
        return Ok(None);
    }

    match serde_json::from_str::<Value>(&raw_json) {
        Ok(value) => Ok(Some((value, synced_at_ms))),
        Err(_) => Ok(None),
    }
}

pub fn create_project(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let repo = validate_repo(obj.get("repo"))?;

    let raw_pid = data_str_trimmed(obj, "project_id");
    let project_id = if !raw_pid.is_empty() {
        if !is_valid_id_segment(&raw_pid) {
            return Err(DbError::Validation(format!("Invalid project_id: {raw_pid}")));
        }
        raw_pid
    } else {
        slugify_project_id(&repo)?
    };

    if query_one_map(
        conn,
        "SELECT 1 AS x FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.clone())],
    )?
    .is_some()
    {
        return Err(DbError::Conflict(format!(
            "Project already exists: {project_id}"
        )));
    }
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM projects WHERE repo = ?",
        &[SqlValue::Text(repo.clone())],
    )?
    .is_some()
    {
        return Err(DbError::Conflict(format!(
            "Repository already registered: {repo}"
        )));
    }

    let name_raw = data_str_trimmed(obj, "name");
    let name = if name_raw.is_empty() {
        project_id.clone()
    } else {
        name_raw
    };
    let description = data_str_trimmed(obj, "description");
    let default_branch = match obj.get("default_branch") {
        None | Some(Value::Null) => "main".to_string(),
        _ => {
            let s = data_str_trimmed(obj, "default_branch");
            if s.is_empty() {
                "main".to_string()
            } else {
                s
            }
        }
    };
    if default_branch.is_empty() {
        return Err(DbError::Validation(
            "default_branch cannot be empty.".to_string(),
        ));
    }

    let status_raw = data_str_trimmed(obj, "status");
    let status = if status_raw.is_empty() {
        "active".to_string()
    } else {
        status_raw
    };
    if !VALID_PROJECT_STATUSES.contains(&status.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid project status: {status}"
        )));
    }

    let deploy_env = data_str_trimmed(obj, "deploy_env");
    let deploy_url = data_str_trimmed(obj, "deploy_url");
    let ci_ready = parse_bool_flag(obj.get("ci_ready"), "ci_ready", 0)?;
    let ruleset_ready = parse_bool_flag(obj.get("ruleset_ready"), "ruleset_ready", 0)?;
    let drift_warn_n = parse_drift_warn_n(obj.get("drift_warn_n"), 20)?;

    let merge_strategy_raw = data_str_trimmed(obj, "merge_strategy");
    let merge_strategy = if merge_strategy_raw.is_empty() {
        "squash".to_string()
    } else {
        merge_strategy_raw
    };
    if !VALID_MERGE_STRATEGIES.contains(&merge_strategy.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid merge_strategy: {merge_strategy}"
        )));
    }

    let local_path = data_str_trimmed(obj, "local_path");

    let ts = now_ms();
    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO projects (
                project_id, name, description, repo, default_branch, status,
                deploy_env, deploy_url, ci_ready, ruleset_ready, drift_warn_n,
                merge_strategy, local_path, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            rusqlite::params![
                project_id,
                name,
                description,
                repo,
                default_branch,
                status,
                deploy_env,
                deploy_url,
                ci_ready,
                ruleset_ready,
                drift_warn_n,
                merge_strategy,
                local_path,
                ts,
                ts,
            ],
        )?;
        Ok(())
    })?;

    get_project(conn, &project_id)?
        .ok_or_else(|| DbError::NotFound(format!("Project not found: {project_id}")))
}

pub fn update_project(
    conn: &Connection,
    project_id: &str,
    data: &Value,
) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    if query_one_map(
        conn,
        "SELECT * FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!("Project not found: {project_id}")));
    }

    let mut cols: Vec<&str> = Vec::new();
    let mut vals: Vec<SqlValue> = Vec::new();

    if obj.contains_key("name") {
        let s = data_str_trimmed(obj, "name");
        let name = if s.is_empty() {
            project_id.to_string()
        } else {
            s
        };
        cols.push("name");
        vals.push(SqlValue::Text(name));
    }
    if obj.contains_key("description") {
        cols.push("description");
        vals.push(SqlValue::Text(data_str_trimmed(obj, "description")));
    }
    if obj.contains_key("repo") {
        let repo = validate_repo(obj.get("repo"))?;
        if query_one_map(
            conn,
            "SELECT project_id FROM projects WHERE repo = ? AND project_id != ?",
            &[
                SqlValue::Text(repo.clone()),
                SqlValue::Text(project_id.to_string()),
            ],
        )?
        .is_some()
        {
            return Err(DbError::Conflict(format!(
                "Repository already registered: {repo}"
            )));
        }
        cols.push("repo");
        vals.push(SqlValue::Text(repo));
    }
    if obj.contains_key("default_branch") {
        let db = data_str_trimmed(obj, "default_branch");
        if db.is_empty() {
            return Err(DbError::Validation(
                "default_branch cannot be empty.".to_string(),
            ));
        }
        cols.push("default_branch");
        vals.push(SqlValue::Text(db));
    }
    if obj.contains_key("status") {
        let status = data_str_trimmed(obj, "status");
        if !VALID_PROJECT_STATUSES.contains(&status.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid project status: {status}"
            )));
        }
        cols.push("status");
        vals.push(SqlValue::Text(status));
    }
    if obj.contains_key("deploy_env") {
        cols.push("deploy_env");
        vals.push(SqlValue::Text(data_str_trimmed(obj, "deploy_env")));
    }
    if obj.contains_key("deploy_url") {
        cols.push("deploy_url");
        vals.push(SqlValue::Text(data_str_trimmed(obj, "deploy_url")));
    }
    if obj.contains_key("ci_ready") {
        let v = parse_bool_flag(obj.get("ci_ready"), "ci_ready", 0)?;
        cols.push("ci_ready");
        vals.push(SqlValue::Integer(v));
    }
    if obj.contains_key("ruleset_ready") {
        let v = parse_bool_flag(obj.get("ruleset_ready"), "ruleset_ready", 0)?;
        cols.push("ruleset_ready");
        vals.push(SqlValue::Integer(v));
    }
    if obj.contains_key("drift_warn_n") {
        match obj.get("drift_warn_n") {
            None | Some(Value::Null) => {
                return Err(DbError::Validation("drift_warn_n must be >= 1.".to_string()));
            }
            Some(Value::String(s)) if s.is_empty() => {
                return Err(DbError::Validation("drift_warn_n must be >= 1.".to_string()));
            }
            raw => {
                let v = parse_drift_warn_n(raw, 20)?;
                cols.push("drift_warn_n");
                vals.push(SqlValue::Integer(v));
            }
        }
    }
    if obj.contains_key("merge_strategy") {
        let ms = data_str_trimmed(obj, "merge_strategy");
        if !VALID_MERGE_STRATEGIES.contains(&ms.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid merge_strategy: {ms}"
            )));
        }
        cols.push("merge_strategy");
        vals.push(SqlValue::Text(ms));
    }
    if obj.contains_key("local_path") {
        cols.push("local_path");
        vals.push(SqlValue::Text(data_str_trimmed(obj, "local_path")));
    }

    let ts = now_ms();
    cols.push("updated_at");
    vals.push(SqlValue::Integer(ts));
    vals.push(SqlValue::Text(project_id.to_string()));

    let set_clause = cols
        .iter()
        .map(|c| format!("{c} = ?"))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("UPDATE projects SET {set_clause} WHERE project_id = ?");

    with_transaction(conn, |c| {
        c.execute(&sql, params_from_iter(vals.iter()))?;
        Ok(())
    })?;

    get_project(conn, project_id)?
        .ok_or_else(|| DbError::NotFound(format!("Project not found: {project_id}")))
}

pub fn archive_project(
    conn: &Connection,
    project_id: &str,
    hard: bool,
) -> Result<Value, DbError> {
    if query_one_map(
        conn,
        "SELECT * FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!("Project not found: {project_id}")));
    }

    if !hard {
        let ts = now_ms();
        with_transaction(conn, |c| {
            c.execute(
                "UPDATE projects SET status = 'archived', updated_at = ?1 WHERE project_id = ?2",
                rusqlite::params![ts, project_id],
            )?;
            Ok(())
        })?;
        let proj = get_project(conn, project_id)?;
        return Ok(json!({
            "ok": true,
            "project_id": project_id,
            "archived": true,
            "deleted": false,
            "project": proj,
        }));
    }

    let task_cnt: i64 = conn.query_row(
        "SELECT COUNT(*) FROM tasks WHERE project_id = ?",
        [project_id],
        |row| row.get(0),
    )?;
    if task_cnt > 0 {
        return Err(DbError::Validation(format!(
            "Cannot hard-delete project '{project_id}' while {task_cnt} task(s) exist."
        )));
    }

    with_transaction(conn, |c| {
        c.execute(
            "DELETE FROM thread_comments WHERE thread_id IN (SELECT thread_id FROM threads WHERE project_id = ?1)",
            [project_id],
        )?;
        c.execute("DELETE FROM threads WHERE project_id = ?1", [project_id])?;
        c.execute("DELETE FROM areas WHERE project_id = ?1", [project_id])?;
        c.execute("DELETE FROM milestones WHERE project_id = ?1", [project_id])?;
        c.execute("DELETE FROM projects WHERE project_id = ?1", [project_id])?;
        Ok(())
    })?;

    Ok(json!({
        "ok": true,
        "project_id": project_id,
        "archived": false,
        "deleted": true,
    }))
}

// ---------------------------------------------------------------------------
// Tasks
// ---------------------------------------------------------------------------

/// Parse and normalize an acceptance-criteria payload.
///
/// Accepts `None`/null (no criteria), a JSON array of objects, or a JSON string
/// encoding such an array. Each item is normalized to
/// `{"id": "ac-N", "text": "...", "done": false}`.
fn parse_acceptance_criteria(raw: Option<&Value>) -> Result<Option<Vec<Value>>, DbError> {
    let value = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v.clone(),
    };
    let value = match value {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            serde_json::from_str::<Value>(trimmed).map_err(|e| {
                DbError::Validation(format!(
                    "acceptance_criteria must be a JSON array of objects: {e}"
                ))
            })?
        }
        other => other,
    };
    let arr = match value {
        Value::Array(arr) => arr,
        _ => {
            return Err(DbError::Validation(
                "acceptance_criteria must be a JSON array of objects.".to_string(),
            ))
        }
    };
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.into_iter().enumerate() {
        let obj = match item {
            Value::Object(map) => map,
            _ => {
                return Err(DbError::Validation(
                    "acceptance_criteria items must be objects with a 'text' field.".to_string(),
                ))
            }
        };
        let text = match obj.get("text").and_then(Value::as_str) {
            Some(t) if !t.trim().is_empty() => t.trim().to_string(),
            _ => {
                return Err(DbError::Validation(
                    "acceptance_criteria items must have a non-empty 'text' field.".to_string(),
                ))
            }
        };
        let done = obj.get("done").and_then(Value::as_bool).unwrap_or(false);
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| format!("ac-{}", idx + 1));
        out.push(json!({ "id": id, "text": text, "done": done }));
    }
    Ok(Some(out))
}

fn enrich_task_row(mut row: Map<String, Value>) -> Value {
    let deps = parse_json_str(row.get("depends_on"), Value::Array(Vec::new()));
    row.insert("depends_on".into(), deps);
    if !row.contains_key("start_at") {
        row.insert("start_at".into(), Value::Null);
    }
    let sort_order = map_i64(&row, "sort_order").unwrap_or(0);
    row.insert("sort_order".into(), Value::from(sort_order));

    // Parsed acceptance criteria + derived checklist counts
    let criteria = match parse_acceptance_criteria(row.get("acceptance_criteria_json")) {
        Ok(opt) => opt.unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let done_cnt = criteria
        .iter()
        .filter(|it| it.get("done").and_then(Value::as_bool).unwrap_or(false))
        .count();
    let total_cnt = criteria.len();
    row.remove("acceptance_criteria_json");
    row.insert("acceptance_criteria".into(), Value::Array(criteria));
    row.insert("checklist_done".into(), Value::from(done_cnt));
    row.insert("checklist_total".into(), Value::from(total_cnt));

    Value::Object(row)
}

pub fn list_tasks(
    conn: &Connection,
    project_id: Option<&str>,
    milestone_id: Option<&str>,
    status: Option<&str>,
    area_id: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<SqlValue> = Vec::new();

    if let Some(pid) = project_id.filter(|s| !s.is_empty()) {
        clauses.push("t.project_id = ?".to_string());
        params.push(SqlValue::Text(pid.to_string()));
    }
    if let Some(mid) = milestone_id.filter(|s| !s.is_empty()) {
        clauses.push("t.milestone_id = ?".to_string());
        params.push(SqlValue::Text(mid.to_string()));
    }
    if let Some(aid) = area_id.filter(|s| !s.is_empty()) {
        clauses.push("t.area_id = ?".to_string());
        params.push(SqlValue::Text(aid.to_string()));
    }
    if let Some(st) = status.filter(|s| !s.is_empty()) {
        let statuses: Vec<String> = st
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if statuses.len() == 1 {
            clauses.push("t.status = ?".to_string());
            params.push(SqlValue::Text(statuses[0].clone()));
        } else if !statuses.is_empty() {
            let placeholders = vec!["?"; statuses.len()].join(",");
            clauses.push(format!("t.status IN ({placeholders})"));
            for s in statuses {
                params.push(SqlValue::Text(s));
            }
        }
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let sql = format!(
        "SELECT
            t.*,
            a.name AS area_name,
            m.display_name AS assignee_name,
            m.host_id AS assignee_host,
            COALESCE(ms.title, t.milestone_id) AS milestone_title,
            (SELECT COUNT(*) FROM threads th WHERE th.task_id = t.task_id) AS thread_count,
            (SELECT COUNT(*) FROM task_comments tc WHERE tc.task_id = t.task_id) AS comment_count
        FROM tasks t
        LEFT JOIN areas a ON a.area_id = t.area_id
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
        {where_sql}
        ORDER BY
            t.sort_order ASC,
            t.created_at ASC"
    );
    let rows = query_maps(conn, &sql, &params)?;
    Ok(rows.into_iter().map(enrich_task_row).collect())
}

pub fn get_task(conn: &Connection, task_id: &str) -> Result<Option<Value>, DbError> {
    let sql = "SELECT
            t.*,
            a.name AS area_name,
            m.display_name AS assignee_name,
            m.host_id AS assignee_host,
            COALESCE(ms.title, t.milestone_id) AS milestone_title,
            (SELECT COUNT(*) FROM threads th WHERE th.task_id = t.task_id) AS thread_count,
            (SELECT COUNT(*) FROM task_comments tc WHERE tc.task_id = t.task_id) AS comment_count
        FROM tasks t
        LEFT JOIN areas a ON a.area_id = t.area_id
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
        WHERE t.task_id = ?";
    let row = query_one_map(conn, sql, &[SqlValue::Text(task_id.to_string())])?;
    Ok(row.map(enrich_task_row))
}

pub fn create_task(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let title = data_str_trimmed(obj, "title");
    if title.is_empty() {
        return Err(DbError::Validation("Task title is required.".to_string()));
    }

    let area_ref = data_str_trimmed(obj, "area_id");
    if area_ref.is_empty() {
        return Err(DbError::Validation("area_id is required.".to_string()));
    }

    let req_project_id = data_opt_str(obj, "project_id").filter(|s| !s.is_empty());
    let area = resolve_area_row(conn, &area_ref, req_project_id.as_deref())?
        .ok_or_else(|| DbError::Validation(format!("Unknown area: {area_ref}")))?;

    let area_name = map_str(&area, "name").unwrap_or("").to_string();
    let area_id = map_str(&area, "area_id").unwrap_or("").to_string();
    let area_project_id = map_str(&area, "project_id").unwrap_or("").to_string();
    let area_branch = map_str(&area, "branch").unwrap_or("").to_string();
    let area_branch_mode = map_str(&area, "branch_mode").unwrap_or("two_tier").to_string();

    if area.get("approved_by").map(|v| v.is_null()).unwrap_or(true) {
        return Err(DbError::Validation(format!(
            "Area '{area_name}' is not approved yet (approved_by IS NULL)."
        )));
    }

    let project_id = req_project_id.unwrap_or_else(|| area_project_id.clone());
    if project_id != area_project_id {
        return Err(DbError::Validation(
            "area_id does not belong to the specified project_id.".to_string(),
        ));
    }

    let priority = data_opt_str(obj, "priority")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "P1".to_string());
    if !VALID_PRIORITIES.contains(&priority.as_str()) {
        return Err(DbError::Validation(format!("Invalid priority: {priority}")));
    }

    let status = data_opt_str(obj, "status")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "queued".to_string());
    if !VALID_TASK_STATUSES.contains(&status.as_str()) {
        return Err(DbError::Validation(format!("Invalid task status: {status}")));
    }

    let depends_on = match obj.get("depends_on") {
        None | Some(Value::Null) => Value::Array(Vec::new()),
        Some(v @ Value::Array(_)) => v.clone(),
        _ => {
            return Err(DbError::Validation(
                "depends_on must be a list of task IDs.".to_string(),
            ))
        }
    };

    let start_at = parse_optional_int(obj.get("start_at"), "start_at")?;
    let due_at = parse_optional_int(obj.get("due_at"), "due_at")?;
    validate_date_range(start_at, due_at)?;
    let sort_order = parse_sort_order(obj.get("sort_order"), 0)?;

    let task_id = data_opt_str(obj, "task_id")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| new_id("T-"));
    let parent_task_id = data_opt_str(obj, "parent_task_id").filter(|s| !s.is_empty());
    if parent_task_id.as_deref() == Some(task_id.as_str()) {
        return Err(DbError::Validation(
            "parent_task_id cannot reference the task itself.".to_string(),
        ));
    }

    let ts = now_ms();
    let created_by = data_opt_str(obj, "created_by")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "human".to_string());
    let branch = match data_opt_str(obj, "branch") {
        Some(b) => b,
        None => {
            if area_branch_mode == "direct" {
                area_branch
            } else {
                format!("task/{task_id}")
            }
        }
    };

    let milestone_id = data_opt_str(obj, "milestone_id").filter(|s| !s.is_empty());
    if let Some(mid) = milestone_id.as_deref() {
        let ms_row = query_one_map(
            conn,
            "SELECT project_id FROM milestones WHERE milestone_id = ?",
            &[SqlValue::Text(mid.to_string())],
        )?
        .ok_or_else(|| DbError::Validation(format!("Unknown milestone_id: {mid}")))?;
        if map_str(&ms_row, "project_id").unwrap_or("") != project_id {
            return Err(DbError::BadRequest(
                "milestone_id does not belong to the task's project".to_string(),
            ));
        }
    }
    let assignee_id = data_opt_str(obj, "assignee_id").filter(|s| !s.is_empty());
    let verifier_id = data_opt_str(obj, "verifier_id").filter(|s| !s.is_empty());
    let attempt = parse_optional_int(obj.get("attempt"), "attempt")?.unwrap_or(0);
    let broker_msg_id = parse_optional_int(obj.get("broker_msg_id"), "broker_msg_id")?;
    let fork_id = data_opt_str(obj, "fork_id");
    let target_head = data_opt_str(obj, "target_head");
    let pr_number = parse_optional_int(obj.get("pr_number"), "pr_number")?;
    let merge_sha = data_opt_str(obj, "merge_sha");
    let lease_until = parse_optional_int(obj.get("lease_until"), "lease_until")?;
    let last_heartbeat = parse_optional_int(obj.get("last_heartbeat"), "last_heartbeat")?;
    let reworks = parse_optional_int(obj.get("reworks"), "reworks")?.unwrap_or(0);
    let close_reason = data_opt_str(obj, "close_reason");

    // UXI-R01: task detail fields (description / spec / issue / acceptance criteria)
    let description = data_opt_str(obj, "description").unwrap_or_default();
    let spec_url = data_opt_str(obj, "spec_url");
    let spec_path = data_opt_str(obj, "spec_path");
    let issue_url = data_opt_str(obj, "issue_url");
    let issue_number = parse_optional_int(obj.get("issue_number"), "issue_number")?;
    let acceptance_criteria = parse_acceptance_criteria(obj.get("acceptance_criteria"))?;
    let ac_json = acceptance_criteria
        .as_ref()
        .map(|arr| serde_json::to_string(arr).unwrap_or_else(|_| "[]".to_string()));

    let deps_json = serde_json::to_string(&depends_on).unwrap_or_else(|_| "[]".to_string());
    let audit_detail = json!({
        "title": title,
        "area_id": area_id,
        "milestone_id": milestone_id,
        "priority": priority,
        "status": status,
        "description": description,
        "spec_path": spec_path,
        "spec_url": spec_url,
        "issue_number": issue_number,
        "issue_url": issue_url,
        "acceptance_criteria": acceptance_criteria.clone().unwrap_or_default(),
    })
    .to_string();

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO tasks (
                task_id, project_id, milestone_id, area_id, parent_task_id,
                title, priority, start_at, due_at, depends_on, sort_order,
                assignee_id, verifier_id,
                status, attempt, broker_msg_id, fork_id, target_head, branch,
                pr_number, merge_sha, lease_until, last_heartbeat, reworks,
                close_reason, created_by, created_at, updated_at,
                description, spec_url, spec_path, issue_url, issue_number,
                acceptance_criteria_json
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9, ?10, ?11,
                ?12, ?13,
                ?14, ?15, ?16, ?17, ?18, ?19,
                ?20, ?21, ?22, ?23, ?24,
                ?25, ?26, ?27, ?28,
                ?29, ?30, ?31, ?32, ?33, ?34
            )",
            rusqlite::params![
                task_id,
                project_id,
                milestone_id,
                area_id,
                parent_task_id,
                title,
                priority,
                start_at,
                due_at,
                deps_json,
                sort_order,
                assignee_id,
                verifier_id,
                status,
                attempt,
                broker_msg_id,
                fork_id,
                target_head,
                branch,
                pr_number,
                merge_sha,
                lease_until,
                last_heartbeat,
                reworks,
                close_reason,
                created_by,
                ts,
                ts,
                description,
                spec_url,
                spec_path,
                issue_url,
                issue_number,
                ac_json,
            ],
        )?;
        c.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![task_id, ts, created_by, "created", audit_detail],
        )?;
        Ok(())
    })?;

    get_task(conn, &task_id)?.ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))
}

pub fn update_task(
    conn: &Connection,
    task_id: &str,
    data: &Value,
    actor: &str,
) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let existing = query_one_map(
        conn,
        "SELECT * FROM tasks WHERE task_id = ?",
        &[SqlValue::Text(task_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;

    let existing_project_id = map_str(&existing, "project_id").unwrap_or("").to_string();

    let mut update_cols: Vec<&str> = Vec::new();
    let mut update_vals: Vec<SqlValue> = Vec::new();
    let mut changes: Map<String, Value> = Map::new();

    if obj.contains_key("title") {
        let title = data_str_trimmed(obj, "title");
        if title.is_empty() {
            return Err(DbError::Validation("Task title cannot be empty.".to_string()));
        }
        let old = map_str(&existing, "title").unwrap_or("");
        if title != old {
            changes.insert("title".into(), json!({"from": old, "to": title}));
        }
        update_cols.push("title");
        update_vals.push(SqlValue::Text(title));
    }

    if obj.contains_key("milestone_id") {
        let raw_ms = data_str_trimmed(obj, "milestone_id");
        let ms_id = if raw_ms.is_empty() {
            None
        } else {
            let ms_row = query_one_map(
                conn,
                "SELECT project_id FROM milestones WHERE milestone_id = ?",
                &[SqlValue::Text(raw_ms.clone())],
            )?
            .ok_or_else(|| DbError::Validation(format!("Unknown milestone_id: {raw_ms}")))?;
            if map_str(&ms_row, "project_id").unwrap_or("") != existing_project_id {
                return Err(DbError::BadRequest(
                    "milestone_id does not belong to the task's project".to_string(),
                ));
            }
            Some(raw_ms)
        };
        let old = map_str(&existing, "milestone_id").map(|s| s.to_string());
        if ms_id != old {
            changes.insert("milestone_id".into(), json!({"from": old, "to": ms_id}));
        }
        update_cols.push("milestone_id");
        update_vals.push(opt_text_sql(ms_id));
    }

    if obj.contains_key("parent_task_id") {
        let raw_parent = data_str_trimmed(obj, "parent_task_id");
        let parent_id = if raw_parent.is_empty() {
            None
        } else {
            if raw_parent == task_id {
                return Err(DbError::Validation(
                    "parent_task_id cannot reference the task itself.".to_string(),
                ));
            }
            let mut cur: Option<String> = Some(raw_parent.clone());
            let mut visited: HashSet<String> = HashSet::new();
            visited.insert(task_id.to_string());
            while let Some(c_id) = cur {
                if visited.contains(&c_id) {
                    return Err(DbError::Validation(
                        "Cyclic parent_task_id relationship is not allowed.".to_string(),
                    ));
                }
                visited.insert(c_id.clone());
                let p_row = query_one_map(
                    conn,
                    "SELECT parent_task_id, project_id FROM tasks WHERE task_id = ?",
                    &[SqlValue::Text(c_id.clone())],
                )?;
                match p_row {
                    None => {
                        if c_id == raw_parent {
                            return Err(DbError::Validation(format!(
                                "Unknown parent_task_id: {raw_parent}"
                            )));
                        }
                        break;
                    }
                    Some(pr) => {
                        if c_id == raw_parent
                            && map_str(&pr, "project_id").unwrap_or("") != existing_project_id
                        {
                            return Err(DbError::Validation(
                                "parent_task_id must belong to the same project.".to_string(),
                            ));
                        }
                        cur = map_str(&pr, "parent_task_id").map(|s| s.to_string());
                    }
                }
            }
            Some(raw_parent)
        };
        let old = map_str(&existing, "parent_task_id").map(|s| s.to_string());
        if parent_id != old {
            changes.insert("parent_task_id".into(), json!({"from": old, "to": parent_id}));
        }
        update_cols.push("parent_task_id");
        update_vals.push(opt_text_sql(parent_id));
    }

    if obj.contains_key("area_id") {
        let area_ref = data_str_trimmed(obj, "area_id");
        if area_ref.is_empty() {
            return Err(DbError::Validation("area_id cannot be empty.".to_string()));
        }
        let area = resolve_area_row(conn, &area_ref, Some(&existing_project_id))?
            .ok_or_else(|| DbError::Validation(format!("Unknown area: {area_ref}")))?;
        let area_name = map_str(&area, "name").unwrap_or("").to_string();
        if area.get("approved_by").map(|v| v.is_null()).unwrap_or(true) {
            return Err(DbError::Validation(format!(
                "Area '{area_name}' is not approved yet (approved_by IS NULL)."
            )));
        }
        if map_str(&area, "project_id").unwrap_or("") != existing_project_id {
            return Err(DbError::Validation(
                "area_id does not belong to the task's project.".to_string(),
            ));
        }
        let new_aid = map_str(&area, "area_id").unwrap_or("").to_string();
        let old = map_str(&existing, "area_id").unwrap_or("");
        if new_aid != old {
            changes.insert("area_id".into(), json!({"from": old, "to": new_aid}));
        }
        update_cols.push("area_id");
        update_vals.push(SqlValue::Text(new_aid));
    }

    if obj.contains_key("assignee_id") {
        let raw_assignee = data_str_trimmed(obj, "assignee_id");
        let assignee_id = if raw_assignee.is_empty() {
            None
        } else {
            if query_one_map(
                conn,
                "SELECT 1 AS x FROM members WHERE peer_id = ?",
                &[SqlValue::Text(raw_assignee.clone())],
            )?
            .is_none()
            {
                return Err(DbError::Validation(format!(
                    "Unknown assignee_id: {raw_assignee}"
                )));
            }
            Some(raw_assignee)
        };
        let old = map_str(&existing, "assignee_id").map(|s| s.to_string());
        if assignee_id != old {
            changes.insert("assignee_id".into(), json!({"from": old, "to": assignee_id}));
        }
        update_cols.push("assignee_id");
        update_vals.push(opt_text_sql(assignee_id));
    }

    if obj.contains_key("priority") {
        let priority = data_opt_str(obj, "priority").unwrap_or_default();
        if !VALID_PRIORITIES.contains(&priority.as_str()) {
            return Err(DbError::Validation(format!("Invalid priority: {priority}")));
        }
        let old = map_str(&existing, "priority").unwrap_or("");
        if priority != old {
            changes.insert("priority".into(), json!({"from": old, "to": priority}));
        }
        update_cols.push("priority");
        update_vals.push(SqlValue::Text(priority));
    }

    let old_start = map_i64(&existing, "start_at");
    let old_due = map_i64(&existing, "due_at");
    let mut eff_start = old_start;
    let mut eff_due = old_due;

    if obj.contains_key("start_at") {
        eff_start = parse_optional_int(obj.get("start_at"), "start_at")?;
        if eff_start != old_start {
            changes.insert("start_at".into(), json!({"from": old_start, "to": eff_start}));
        }
        update_cols.push("start_at");
        update_vals.push(opt_int_sql(eff_start));
    }
    if obj.contains_key("due_at") {
        eff_due = parse_optional_int(obj.get("due_at"), "due_at")?;
        if eff_due != old_due {
            changes.insert("due_at".into(), json!({"from": old_due, "to": eff_due}));
        }
        update_cols.push("due_at");
        update_vals.push(opt_int_sql(eff_due));
    }
    validate_date_range(eff_start, eff_due)?;

    if obj.contains_key("depends_on") {
        let raw_deps = obj
            .get("depends_on")
            .and_then(|v| v.as_array())
            .ok_or_else(|| {
                DbError::Validation("depends_on must be a list of task IDs.".to_string())
            })?;
        let mut deps: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for dep in raw_deps {
            let dep_str = match dep {
                Value::String(s) => s.trim().to_string(),
                other => other.to_string().trim().to_string(),
            };
            if dep_str.is_empty() {
                continue;
            }
            if dep_str == task_id {
                return Err(DbError::Validation(
                    "Task cannot depend on itself.".to_string(),
                ));
            }
            if seen.insert(dep_str.clone()) {
                deps.push(dep_str);
            }
        }
        let old_deps = parse_json_str(existing.get("depends_on"), Value::Array(Vec::new()));
        let new_deps_val = Value::from(deps.clone());
        if new_deps_val != old_deps {
            changes.insert(
                "depends_on".into(),
                json!({"from": old_deps, "to": new_deps_val}),
            );
        }
        update_cols.push("depends_on");
        update_vals.push(SqlValue::Text(
            serde_json::to_string(&deps).unwrap_or_else(|_| "[]".to_string()),
        ));
    }

    if obj.contains_key("sort_order") {
        let raw_sort = obj.get("sort_order");
        match raw_sort {
            None | Some(Value::Null) => {
                return Err(DbError::Validation(
                    "sort_order must be an integer.".to_string(),
                ));
            }
            Some(Value::String(s)) if s.is_empty() => {
                return Err(DbError::Validation(
                    "sort_order must be an integer.".to_string(),
                ));
            }
            _ => {}
        }
        let sort_order = parse_sort_order(raw_sort, 0)?;
        let old_sort = map_i64(&existing, "sort_order").unwrap_or(0);
        if sort_order != old_sort {
            changes.insert(
                "sort_order".into(),
                json!({"from": old_sort, "to": sort_order}),
            );
        }
        update_cols.push("sort_order");
        update_vals.push(SqlValue::Integer(sort_order));
    }

    // UXI-R01: description / spec / issue / acceptance_criteria updates
    if obj.contains_key("description") {
        let description = data_opt_str(obj, "description").unwrap_or_default();
        let old = map_str(&existing, "description").unwrap_or("");
        if description != old {
            changes.insert("description".into(), json!({"from": old, "to": description}));
        }
        update_cols.push("description");
        update_vals.push(SqlValue::Text(description));
    }

    for (key, col) in [("spec_url", "spec_url"), ("spec_path", "spec_path"), ("issue_url", "issue_url")] {
        if obj.contains_key(key) {
            let new_val = data_opt_str(obj, key);
            let old = map_str(&existing, col).map(|s| s.to_string());
            if new_val != old {
                changes.insert(key.into(), json!({"from": old, "to": new_val}));
            }
            update_cols.push(col);
            update_vals.push(opt_text_sql(new_val));
        }
    }

    if obj.contains_key("issue_number") {
        let new_num = parse_optional_int(obj.get("issue_number"), "issue_number")?;
        let old = map_i64(&existing, "issue_number");
        if new_num != old {
            changes.insert("issue_number".into(), json!({"from": old, "to": new_num}));
        }
        update_cols.push("issue_number");
        update_vals.push(opt_int_sql(new_num));
    }

    if obj.contains_key("acceptance_criteria") {
        let new_criteria = parse_acceptance_criteria(obj.get("acceptance_criteria"))?
            .unwrap_or_default();
        let old_criteria =
            parse_acceptance_criteria(existing.get("acceptance_criteria_json"))?
                .unwrap_or_default();
        if new_criteria != old_criteria {
            changes.insert(
                "acceptance_criteria".into(),
                json!({"from": old_criteria, "to": new_criteria}),
            );
        }
        update_cols.push("acceptance_criteria_json");
        update_vals.push(SqlValue::Text(
            serde_json::to_string(&new_criteria).unwrap_or_else(|_| "[]".to_string()),
        ));
    }

    if !update_cols.is_empty() {
        let ts = now_ms();
        let actor_clean = {
            let s = actor.trim();
            if s.is_empty() { "human" } else { s }
        };
        let schedule_fields = [
            "start_at",
            "due_at",
            "sort_order",
            "parent_task_id",
            "depends_on",
            "milestone_id",
        ];
        let is_schedule = if !changes.is_empty() {
            changes.keys().any(|k| schedule_fields.contains(&k.as_str()))
        } else {
            update_cols.iter().any(|k| schedule_fields.contains(k))
        };
        let event_name = if is_schedule {
            "schedule_updated"
        } else {
            "updated"
        };

        let mut set_clauses: Vec<String> = update_cols.iter().map(|c| format!("{c} = ?")).collect();
        set_clauses.push("updated_at = ?".to_string());
        update_vals.push(SqlValue::Integer(ts));
        update_vals.push(SqlValue::Text(task_id.to_string()));
        let sql = format!(
            "UPDATE tasks SET {} WHERE task_id = ?",
            set_clauses.join(", ")
        );

        with_transaction(conn, |c| {
            c.execute(&sql, params_from_iter(update_vals.iter()))?;
            if !changes.is_empty() {
                let detail = json!({"changes": changes}).to_string();
                c.execute(
                    "INSERT INTO task_audit (task_id, at, actor, event, detail)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![task_id, ts, actor_clean, event_name, detail],
                )?;
            }
            Ok(())
        })?;
    }

    get_task(conn, task_id)?.ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))
}

pub fn transition_task(
    conn: &Connection,
    task_id: &str,
    new_status: &str,
    actor: &str,
    close_reason: Option<&str>,
    assignee_id: Option<&str>,
    priority: Option<&str>,
) -> Result<Value, DbError> {
    if !VALID_TASK_STATUSES.contains(&new_status) {
        return Err(DbError::Validation(format!(
            "Invalid task status: {new_status}"
        )));
    }
    if let Some(p) = priority {
        if !VALID_PRIORITIES.contains(&p) {
            return Err(DbError::Validation(format!("Invalid priority: {p}")));
        }
    }

    let existing = query_one_map(
        conn,
        "SELECT * FROM tasks WHERE task_id = ?",
        &[SqlValue::Text(task_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;

    let old_status = map_str(&existing, "status").unwrap_or("").to_string();
    let existing_attempt = map_i64(&existing, "attempt").unwrap_or(0);
    let existing_close_reason = map_str(&existing, "close_reason").map(|s| s.to_string());
    let existing_assignee = map_str(&existing, "assignee_id").map(|s| s.to_string());
    let existing_priority = map_str(&existing, "priority").unwrap_or("P1").to_string();
    let existing_project_id = map_str(&existing, "project_id").unwrap_or("").to_string();
    let existing_area_id = map_str(&existing, "area_id").unwrap_or("").to_string();
    let existing_milestone_id = map_str(&existing, "milestone_id").map(|s| s.to_string());
    let existing_title = map_str(&existing, "title").unwrap_or("").to_string();

    let ts = now_ms();
    let new_attempt = existing_attempt + if new_status == "requeued" { 1 } else { 0 };
    let effective_close_reason = if matches!(new_status, "cancelled" | "human_closed") {
        close_reason.map(|s| s.to_string())
    } else {
        existing_close_reason
    };
    let effective_assignee = match assignee_id {
        Some(a) => Some(a.to_string()),
        None => existing_assignee.clone(),
    };
    let effective_priority = priority
        .map(|s| s.to_string())
        .unwrap_or_else(|| existing_priority.clone());

    let mut audit_detail = Map::new();
    audit_detail.insert("from".into(), Value::from(old_status.clone()));
    audit_detail.insert("to".into(), Value::from(new_status));
    if let Some(cr) = close_reason {
        audit_detail.insert("close_reason".into(), Value::from(cr));
    }
    if let Some(a) = assignee_id {
        if existing_assignee.as_deref() != Some(a) {
            audit_detail.insert("assignee_id".into(), Value::from(a));
        }
    }
    if let Some(p) = priority {
        if existing_priority != p {
            audit_detail.insert("priority".into(), Value::from(p));
        }
    }
    let audit_detail_str = Value::Object(audit_detail).to_string();

    let mut auto_thread_id: Option<String> = None;

    with_transaction(conn, |c| {
        c.execute(
            "UPDATE tasks
             SET status = ?1,
                 attempt = ?2,
                 close_reason = ?3,
                 assignee_id = ?4,
                 priority = ?5,
                 updated_at = ?6
             WHERE task_id = ?7",
            rusqlite::params![
                new_status,
                new_attempt,
                effective_close_reason,
                effective_assignee,
                effective_priority,
                ts,
                task_id,
            ],
        )?;
        c.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, ?3, 'transition', ?4)",
            rusqlite::params![task_id, ts, actor, audit_detail_str],
        )?;

        if new_status == "blocked" {
            let open_blocker = query_one_map(
                c,
                "SELECT thread_id FROM threads
                 WHERE task_id = ?
                   AND kind = 'blocker'
                   AND status IN ('open', 'needs_human')
                 LIMIT 1",
                &[SqlValue::Text(task_id.to_string())],
            )?;
            if open_blocker.is_none() {
                let tid = new_id("THR-");
                let related_json = json!([existing_area_id]).to_string();
                let thr_title = format!("[blocked] {existing_title}");
                c.execute(
                    "INSERT INTO threads (
                        thread_id, project_id, area_id, related_areas, milestone_id,
                        task_id, kind, severity, status, title, created_by,
                        waiting_on, created_at, updated_at
                    ) VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6, 'blocker', 'critical', 'needs_human', ?7, 'teamd',
                        'human', ?8, ?9
                    )",
                    rusqlite::params![
                        tid,
                        existing_project_id,
                        existing_area_id,
                        related_json,
                        existing_milestone_id,
                        task_id,
                        thr_title,
                        ts,
                        ts,
                    ],
                )?;
                let reason_text = close_reason.map(|s| s.to_string()).unwrap_or_else(|| {
                    format!(
                        "과제 {task_id}가 '{old_status}'에서 'blocked'로 전이되어 자동 개설되었습니다."
                    )
                });
                let evidence_ref = format!("task:{task_id}");
                c.execute(
                    "INSERT INTO thread_comments (
                        comment_id, thread_id, author, body, mentions, evidence_ref, created_at
                    ) VALUES (?1, ?2, ?3, ?4, '[]', ?5, ?6)",
                    rusqlite::params![new_id("CMT-"), tid, actor, reason_text, evidence_ref, ts],
                )?;
                auto_thread_id = Some(tid);
            }

            let reason_text = close_reason.map(str::trim).filter(|s| !s.is_empty());
            let worklog_body = match reason_text {
                Some(reason) => format!("Blocked 전이: {reason}"),
                None => format!("Blocked 전이: '{old_status}' 상태에서 blocked로 변경되었습니다."),
            };
            c.execute(
                "INSERT INTO task_comments (
                    comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind
                ) VALUES (?1, ?2, ?3, ?4, '[]', NULL, ?5, 'worklog')",
                rusqlite::params![new_id("CMT-"), task_id, actor, worklog_body, ts],
            )?;
        }
        Ok(())
    })?;

    let mut updated = get_task(conn, task_id)?
        .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;
    if let Some(tid) = auto_thread_id {
        if let Some(map) = updated.as_object_mut() {
            map.insert("auto_thread_id".into(), Value::from(tid));
        }
    }
    Ok(updated)
}

pub fn list_task_audit(conn: &Connection, task_id: &str) -> Result<Vec<Value>, DbError> {
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM tasks WHERE task_id = ?",
        &[SqlValue::Text(task_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!("Task not found: {task_id}")));
    }
    let rows = query_maps(
        conn,
        "SELECT seq, task_id, at, actor, event, detail FROM task_audit WHERE task_id = ? ORDER BY seq ASC",
        &[SqlValue::Text(task_id.to_string())],
    )?;
    let mut out = Vec::with_capacity(rows.len());
    for mut r in rows {
        let fallback = r.get("detail").cloned().unwrap_or(Value::Null);
        let parsed = parse_json_str(r.get("detail"), fallback);
        r.insert("detail".into(), parsed);
        out.push(Value::Object(r));
    }
    Ok(out)
}

/// Unified chronological task timeline (UXI-R01): comments (typed by
/// `entry_kind`), audit events, and evidence records, sorted by `at` ascending.
pub fn get_task_timeline(conn: &Connection, task_id: &str) -> Result<Vec<Value>, DbError> {
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM tasks WHERE task_id = ?",
        &[SqlValue::Text(task_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!("Task not found: {task_id}")));
    }

    let mut entries: Vec<(i64, Value)> = Vec::new();

    // 1. Task comments (worklog / comment / blocker / decision)
    let comment_rows = query_maps(
        conn,
        "SELECT comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind
         FROM task_comments WHERE task_id = ? ORDER BY created_at ASC, comment_id ASC",
        &[SqlValue::Text(task_id.to_string())],
    )?;
    for mut r in comment_rows {
        let at = map_i64(&r, "created_at").unwrap_or(0);
        let mentions = parse_json_str(r.get("mentions"), Value::Array(Vec::new()));
        let kind = map_str(&r, "entry_kind").unwrap_or("comment").to_string();
        r.insert("mentions".into(), mentions);
        r.insert("type".into(), Value::from(kind));
        r.insert("at".into(), Value::from(at));
        entries.push((at, Value::Object(r)));
    }

    // 2. Audit events
    for mut r in list_task_audit(conn, task_id)? {
        let at = r.get("at").and_then(Value::as_i64).unwrap_or(0);
        if let Some(obj) = r.as_object_mut() {
            obj.insert("type".into(), Value::from("audit"));
            obj.insert("at".into(), Value::from(at));
        }
        entries.push((at, r));
    }

    // 3. Evidence records
    let evidence_items = match crate::evidence::list_task_evidence(conn, task_id) {
        Ok(items) => items,
        Err(crate::evidence::EvidenceError::Db(e)) => return Err(e),
        Err(other) => return Err(DbError::Validation(other.to_string())),
    };
    for ev in evidence_items {
        let at = ev.get("reported_at").and_then(Value::as_i64).unwrap_or(0);
        let mut obj = match ev {
            Value::Object(map) => map,
            _ => continue,
        };
        obj.insert("type".into(), Value::from("evidence"));
        obj.insert("at".into(), Value::from(at));
        entries.push((at, Value::Object(obj)));
    }

    // Stable sort by timestamp (insertion order preserved for equal `at`)
    entries.sort_by_key(|(at, _)| *at);
    Ok(entries.into_iter().map(|(_, v)| v).collect())
}

// ---------------------------------------------------------------------------
// Milestones & WBS
// ---------------------------------------------------------------------------

pub fn list_milestones(
    conn: &Connection,
    project_id: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    let (where_sql, params) = match project_id.filter(|s| !s.is_empty()) {
        Some(pid) => ("WHERE project_id = ?", vec![SqlValue::Text(pid.to_string())]),
        None => ("", Vec::new()),
    };

    let ms_rows = query_maps(
        conn,
        &format!("SELECT * FROM milestones {where_sql} ORDER BY sort_order ASC, created_at ASC"),
        &params,
    )?;

    let task_where = if params.is_empty() {
        ""
    } else {
        "WHERE t.project_id = ?"
    };
    let task_rows = query_maps(
        conn,
        &format!(
            "SELECT t.*, a.name AS area_name
             FROM tasks t
             LEFT JOIN areas a ON a.area_id = t.area_id
             {task_where}"
        ),
        &params,
    )?;

    let mut dependents_map: HashMap<String, Vec<String>> = HashMap::new();
    for tr in &task_rows {
        let st = map_str(tr, "status").unwrap_or("");
        if CLOSED_TASK_STATUSES.contains(&st) {
            continue;
        }
        let tid = map_str(tr, "task_id").unwrap_or("").to_string();
        if let Value::Array(deps) = parse_json_str(tr.get("depends_on"), Value::Array(Vec::new())) {
            for dep in deps {
                if let Some(dep_id) = dep.as_str() {
                    dependents_map
                        .entry(dep_id.to_string())
                        .or_default()
                        .push(tid.clone());
                }
            }
        }
    }

    let mut tasks_by_ms: HashMap<String, Vec<&Map<String, Value>>> = HashMap::new();
    for tr in &task_rows {
        if let Some(mid) = map_str(tr, "milestone_id") {
            if !mid.is_empty() {
                tasks_by_ms.entry(mid.to_string()).or_default().push(tr);
            }
        }
    }

    let mut results = Vec::with_capacity(ms_rows.len());
    for mut ms in ms_rows {
        let mid = map_str(&ms, "milestone_id").unwrap_or("").to_string();
        let m_tasks = tasks_by_ms.get(&mid).map(|v| v.as_slice()).unwrap_or(&[]);

        let total_count = m_tasks.len();
        let done_count = m_tasks
            .iter()
            .filter(|t| map_str(t, "status") == Some("done"))
            .count();
        let blocked_count = m_tasks
            .iter()
            .filter(|t| map_str(t, "status") == Some("blocked"))
            .count();
        let running_count = m_tasks
            .iter()
            .filter(|t| {
                map_str(t, "status")
                    .map(|s| ACTIVE_TASK_STATUSES.contains(&s))
                    .unwrap_or(false)
            })
            .count();
        let queued_count = m_tasks
            .iter()
            .filter(|t| matches!(map_str(t, "status"), Some("queued") | Some("requeued")))
            .count();
        let verified_count = m_tasks
            .iter()
            .filter(|t| map_str(t, "status") == Some("verified"))
            .count();
        let pct = round_pct(done_count, total_count);

        // Preserve insertion order for area_progress
        let mut area_order: Vec<String> = Vec::new();
        let mut area_stats: HashMap<String, (String, usize, usize, usize)> = HashMap::new();
        for t in m_tasks {
            let aid = map_str(t, "area_id").unwrap_or("").to_string();
            let aname = map_str(t, "area_name")
                .filter(|s| !s.is_empty())
                .unwrap_or(&aid)
                .to_string();
            if !area_stats.contains_key(&aname) {
                area_order.push(aname.clone());
                area_stats.insert(aname.clone(), (aid, 0, 0, 0));
            }
            let entry = area_stats.get_mut(&aname).unwrap();
            entry.2 += 1; // total
            let st = map_str(t, "status").unwrap_or("");
            if st == "done" {
                entry.1 += 1; // done
            }
            if st == "blocked" {
                entry.3 += 1; // blocked
            }
        }
        let area_progress: Vec<Value> = area_order
            .into_iter()
            .map(|aname| {
                let (aid, done, total, blocked) = &area_stats[&aname];
                json!({
                    "area_id": aid,
                    "area_name": aname,
                    "done": done,
                    "total": total,
                    "blocked": blocked,
                })
            })
            .collect();

        let mut bottlenecks: Vec<Value> = Vec::new();
        for t in m_tasks {
            let st = map_str(t, "status").unwrap_or("");
            let prio = map_str(t, "priority").unwrap_or("P1");
            if st == "blocked" || (prio == "P0" && !CLOSED_TASK_STATUSES.contains(&st)) {
                let tid = map_str(t, "task_id").unwrap_or("");
                let aid = map_str(t, "area_id").unwrap_or("");
                let aname = map_str(t, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
                let waiting_ids = dependents_map.get(tid).cloned().unwrap_or_default();
                bottlenecks.push(json!({
                    "task_id": tid,
                    "title": map_str(t, "title").unwrap_or(""),
                    "priority": prio,
                    "status": st,
                    "area_id": aid,
                    "area_name": aname,
                    "waiting_task_ids": waiting_ids,
                    "waiting_tasks": waiting_ids,
                }));
            }
        }

        if !ms.contains_key("start_at") {
            ms.insert("start_at".into(), Value::Null);
        }
        let sort_order = map_i64(&ms, "sort_order").unwrap_or(0);
        if !ms.contains_key("last_broadcast_at") {
            ms.insert("last_broadcast_at".into(), Value::Null);
        }
        let notified_count = map_i64(&ms, "notified_count").unwrap_or(0);

        ms.insert("sort_order".into(), Value::from(sort_order));
        ms.insert("notified_count".into(), Value::from(notified_count));
        ms.insert("done_count".into(), Value::from(done_count));
        ms.insert("total_count".into(), Value::from(total_count));
        ms.insert("blocked_count".into(), Value::from(blocked_count));
        ms.insert("running_count".into(), Value::from(running_count));
        ms.insert("queued_count".into(), Value::from(queued_count));
        ms.insert("verified_count".into(), Value::from(verified_count));
        ms.insert("pct".into(), Value::from(pct));
        ms.insert("area_progress".into(), Value::Array(area_progress));
        ms.insert("bottlenecks".into(), Value::Array(bottlenecks));

        results.push(Value::Object(ms));
    }

    Ok(results)
}

pub fn create_milestone(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let title = data_str_trimmed(obj, "title");
    if title.is_empty() {
        return Err(DbError::Validation(
            "Milestone title is required.".to_string(),
        ));
    }

    let project_id = match data_opt_str(obj, "project_id").filter(|s| !s.is_empty()) {
        Some(pid) => pid,
        None => default_project_id(conn)?
            .ok_or_else(|| DbError::Validation("project_id is required.".to_string()))?,
    };

    if query_one_map(
        conn,
        "SELECT 1 AS x FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.clone())],
    )?
    .is_none()
    {
        return Err(DbError::Validation(format!(
            "Unknown project_id: {project_id}"
        )));
    }

    let status = data_opt_str(obj, "status")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "planned".to_string());
    if !VALID_MILESTONE_STATUSES.contains(&status.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid milestone status: {status}"
        )));
    }

    let milestone_id = data_opt_str(obj, "milestone_id")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| new_id("M-"));
    let goal_criteria = data_str_trimmed(obj, "goal_criteria");
    let start_at = parse_optional_int(obj.get("start_at"), "start_at")?;
    let due_at = parse_optional_int(obj.get("due_at"), "due_at")?;
    validate_date_range(start_at, due_at)?;
    let sort_order = parse_sort_order(obj.get("sort_order"), 0)?;
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO milestones (
                milestone_id, project_id, title, goal_criteria, start_at, due_at,
                status, sort_order, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                milestone_id,
                project_id,
                title,
                goal_criteria,
                start_at,
                due_at,
                status,
                sort_order,
                ts,
                ts,
            ],
        )?;
        Ok(())
    })?;

    for m in list_milestones(conn, Some(&project_id))? {
        if m.get("milestone_id").and_then(|v| v.as_str()) == Some(milestone_id.as_str()) {
            return Ok(m);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve created milestone: {milestone_id}"
    )))
}

pub fn update_milestone(
    conn: &Connection,
    milestone_id: &str,
    data: &Value,
) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let existing = query_one_map(
        conn,
        "SELECT * FROM milestones WHERE milestone_id = ?",
        &[SqlValue::Text(milestone_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Milestone not found: {milestone_id}")))?;
    let existing_project_id = map_str(&existing, "project_id").unwrap_or("").to_string();

    let mut cols: Vec<&str> = Vec::new();
    let mut vals: Vec<SqlValue> = Vec::new();

    if obj.contains_key("title") {
        let title = data_str_trimmed(obj, "title");
        if title.is_empty() {
            return Err(DbError::Validation(
                "Milestone title cannot be empty.".to_string(),
            ));
        }
        cols.push("title");
        vals.push(SqlValue::Text(title));
    }
    if obj.contains_key("goal_criteria") {
        cols.push("goal_criteria");
        vals.push(SqlValue::Text(data_str_trimmed(obj, "goal_criteria")));
    }
    if obj.contains_key("status") {
        let status = data_opt_str(obj, "status").unwrap_or_default();
        if !VALID_MILESTONE_STATUSES.contains(&status.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid milestone status: {status}"
            )));
        }
        cols.push("status");
        vals.push(SqlValue::Text(status));
    }

    let mut eff_start = map_i64(&existing, "start_at");
    let mut eff_due = map_i64(&existing, "due_at");
    if obj.contains_key("start_at") {
        eff_start = parse_optional_int(obj.get("start_at"), "start_at")?;
        cols.push("start_at");
        vals.push(opt_int_sql(eff_start));
    }
    if obj.contains_key("due_at") {
        eff_due = parse_optional_int(obj.get("due_at"), "due_at")?;
        cols.push("due_at");
        vals.push(opt_int_sql(eff_due));
    }
    validate_date_range(eff_start, eff_due)?;

    if obj.contains_key("sort_order") {
        match obj.get("sort_order") {
            None | Some(Value::Null) => {
                return Err(DbError::Validation(
                    "sort_order must be an integer.".to_string(),
                ));
            }
            Some(Value::String(s)) if s.is_empty() => {
                return Err(DbError::Validation(
                    "sort_order must be an integer.".to_string(),
                ));
            }
            raw => {
                let v = parse_sort_order(raw, 0)?;
                cols.push("sort_order");
                vals.push(SqlValue::Integer(v));
            }
        }
    }

    if !cols.is_empty() {
        let ts = now_ms();
        let mut set_clauses: Vec<String> = cols.iter().map(|c| format!("{c} = ?")).collect();
        set_clauses.push("updated_at = ?".to_string());
        vals.push(SqlValue::Integer(ts));
        vals.push(SqlValue::Text(milestone_id.to_string()));
        let sql = format!(
            "UPDATE milestones SET {} WHERE milestone_id = ?",
            set_clauses.join(", ")
        );
        with_transaction(conn, |c| {
            c.execute(&sql, params_from_iter(vals.iter()))?;
            Ok(())
        })?;
    }

    for m in list_milestones(conn, Some(&existing_project_id))? {
        if m.get("milestone_id").and_then(|v| v.as_str()) == Some(milestone_id) {
            return Ok(m);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve updated milestone: {milestone_id}"
    )))
}

pub fn record_milestone_broadcast(
    conn: &Connection,
    milestone_id: &str,
    notified_count: i64,
    now: Option<i64>,
) -> Result<Value, DbError> {
    let existing = query_one_map(
        conn,
        "SELECT project_id FROM milestones WHERE milestone_id = ?",
        &[SqlValue::Text(milestone_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Milestone not found: {milestone_id}")))?;
    let existing_project_id = map_str(&existing, "project_id").unwrap_or("").to_string();

    let ts = now.unwrap_or_else(now_ms);
    let count = notified_count.max(0);

    with_transaction(conn, |c| {
        c.execute(
            "UPDATE milestones
             SET last_broadcast_at = ?1,
                 notified_count = ?2,
                 updated_at = ?3
             WHERE milestone_id = ?4",
            rusqlite::params![ts, count, ts, milestone_id],
        )?;
        Ok(())
    })?;

    for m in list_milestones(conn, Some(&existing_project_id))? {
        if m.get("milestone_id").and_then(|v| v.as_str()) == Some(milestone_id) {
            return Ok(m);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve updated milestone: {milestone_id}"
    )))
}

fn build_task_tree(tasks: &[Value]) -> Vec<Value> {
    let mut ordered_ids: Vec<String> = Vec::with_capacity(tasks.len());
    let mut nodes: HashMap<String, Map<String, Value>> = HashMap::with_capacity(tasks.len());
    let mut children_by_parent: HashMap<String, Vec<String>> = HashMap::new();

    for t in tasks {
        if let Some(obj) = t.as_object() {
            let tid = map_str(obj, "task_id").unwrap_or("").to_string();
            let mut node = obj.clone();
            node.insert("children".into(), Value::Array(Vec::new()));
            ordered_ids.push(tid.clone());
            nodes.insert(tid, node);
        }
    }

    let mut root_ids: Vec<String> = Vec::new();
    for tid in &ordered_ids {
        let pid = nodes
            .get(tid)
            .and_then(|n| map_str(n, "parent_task_id"))
            .map(|s| s.to_string());
        if let Some(p) = pid {
            if !p.is_empty() && nodes.contains_key(&p) && p != *tid {
                children_by_parent.entry(p).or_default().push(tid.clone());
                continue;
            }
        }
        root_ids.push(tid.clone());
    }

    fn materialize(
        tid: &str,
        nodes: &HashMap<String, Map<String, Value>>,
        children_by_parent: &HashMap<String, Vec<String>>,
        visiting: &mut HashSet<String>,
    ) -> Value {
        let mut node = nodes.get(tid).cloned().unwrap_or_default();
        visiting.insert(tid.to_string());
        let mut kids = Vec::new();
        if let Some(child_ids) = children_by_parent.get(tid) {
            for cid in child_ids {
                if !visiting.contains(cid) {
                    kids.push(materialize(cid, nodes, children_by_parent, visiting));
                }
            }
        }
        visiting.remove(tid);
        node.insert("children".into(), Value::Array(kids));
        Value::Object(node)
    }

    let mut visiting = HashSet::new();
    root_ids
        .into_iter()
        .map(|rid| materialize(&rid, &nodes, &children_by_parent, &mut visiting))
        .collect()
}

pub fn get_wbs(conn: &Connection, project_id: Option<&str>) -> Result<Value, DbError> {
    let milestones = list_milestones(conn, project_id)?;
    let tasks = list_tasks(conn, project_id, None, None, None)?;

    let mut tasks_by_ms: HashMap<String, Vec<Value>> = HashMap::new();
    for m in &milestones {
        if let Some(mid) = m.get("milestone_id").and_then(|v| v.as_str()) {
            tasks_by_ms.insert(mid.to_string(), Vec::new());
        }
    }

    let mut unscheduled_flat: Vec<Value> = Vec::new();
    let mut edges: Vec<Value> = Vec::new();
    let mut timestamps: Vec<i64> = Vec::new();

    for m in &milestones {
        if let Some(v) = m.get("start_at").and_then(|v| v.as_i64()) {
            timestamps.push(v);
        }
        if let Some(v) = m.get("due_at").and_then(|v| v.as_i64()) {
            timestamps.push(v);
        }
    }

    for t in &tasks {
        if let Some(v) = t.get("start_at").and_then(|v| v.as_i64()) {
            timestamps.push(v);
        }
        if let Some(v) = t.get("due_at").and_then(|v| v.as_i64()) {
            timestamps.push(v);
        }
        let tid = t.get("task_id").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(deps) = t.get("depends_on").and_then(|v| v.as_array()) {
            for dep in deps {
                if let Some(dep_str) = dep.as_str() {
                    edges.push(json!({
                        "from_task_id": dep_str,
                        "to_task_id": tid,
                    }));
                }
            }
        }
        let mid = t.get("milestone_id").and_then(|v| v.as_str());
        if let Some(m_id) = mid {
            if let Some(bucket) = tasks_by_ms.get_mut(m_id) {
                bucket.push(t.clone());
                continue;
            }
        }
        unscheduled_flat.push(t.clone());
    }

    let mut wbs_milestones: Vec<Value> = Vec::with_capacity(milestones.len());
    for m in milestones {
        if let Some(mut obj) = m.as_object().cloned() {
            let mid = map_str(&obj, "milestone_id").unwrap_or("").to_string();
            let bucket = tasks_by_ms.get(&mid).map(|v| v.as_slice()).unwrap_or(&[]);
            obj.insert("tasks".into(), Value::Array(build_task_tree(bucket)));
            wbs_milestones.push(Value::Object(obj));
        }
    }

    let min_start_at = timestamps.iter().copied().min();
    let max_due_at = timestamps.iter().copied().max();
    let eff_pid = match project_id.filter(|s| !s.is_empty()) {
        Some(p) => Some(p.to_string()),
        None => default_project_id(conn)?,
    };

    Ok(json!({
        "project_id": eff_pid,
        "milestones": wbs_milestones,
        "unscheduled_tasks": build_task_tree(&unscheduled_flat),
        "edges": edges,
        "range": {
            "min_start_at": min_start_at,
            "max_due_at": max_due_at,
        },
    }))
}

// ---------------------------------------------------------------------------
// Areas
// ---------------------------------------------------------------------------

pub fn list_areas(conn: &Connection, project_id: Option<&str>) -> Result<Vec<Value>, DbError> {
    let (where_sql, params) = match project_id.filter(|s| !s.is_empty()) {
        Some(pid) => ("WHERE project_id = ?", vec![SqlValue::Text(pid.to_string())]),
        None => ("", Vec::new()),
    };

    let rows = query_maps(
        conn,
        &format!("SELECT * FROM areas {where_sql} ORDER BY created_at ASC"),
        &params,
    )?;

    let mut id_to_name: HashMap<String, String> = HashMap::new();
    for r in &rows {
        if let (Some(aid), Some(name)) = (map_str(r, "area_id"), map_str(r, "name")) {
            id_to_name.insert(aid.to_string(), name.to_string());
        }
    }

    let task_where = if params.is_empty() {
        ""
    } else {
        "WHERE t.project_id = ?"
    };
    let task_rows = query_maps(
        conn,
        &format!(
            "SELECT t.task_id, t.area_id, t.title, t.branch, t.status, t.priority,
                    t.pr_number, t.assignee_id, m.display_name AS assignee_name
             FROM tasks t
             LEFT JOIN members m ON m.peer_id = t.assignee_id
             {task_where}
             ORDER BY t.created_at DESC"
        ),
        &params,
    )?;

    let mut sub_by_area: HashMap<String, Vec<Value>> = HashMap::new();
    let mut counts_by_area: HashMap<String, (usize, usize, usize, usize)> = HashMap::new();

    for tr in &task_rows {
        let aid = map_str(tr, "area_id").unwrap_or("").to_string();
        let entry = counts_by_area.entry(aid.clone()).or_insert((0, 0, 0, 0));
        entry.0 += 1; // total
        let st = map_str(tr, "status").unwrap_or("");
        if st == "done" {
            entry.1 += 1; // done
        }
        if ACTIVE_TASK_STATUSES.contains(&st) {
            entry.2 += 1; // active
        }
        if st == "blocked" {
            entry.3 += 1; // blocked
        }

        let branch = map_str(tr, "branch").unwrap_or("");
        if branch.starts_with("task/") || !CLOSED_TASK_STATUSES.contains(&st) {
            sub_by_area.entry(aid).or_default().push(json!({
                "task_id": map_str(tr, "task_id").unwrap_or(""),
                "title": map_str(tr, "title").unwrap_or(""),
                "branch": branch,
                "status": st,
                "priority": map_str(tr, "priority").unwrap_or("P1"),
                "pr_number": tr.get("pr_number").cloned().unwrap_or(Value::Null),
                "assignee_id": tr.get("assignee_id").cloned().unwrap_or(Value::Null),
                "assignee_name": tr.get("assignee_name").cloned().unwrap_or(Value::Null),
            }));
        }
    }

    let mut result = Vec::with_capacity(rows.len());
    for mut r in rows {
        let aid = map_str(&r, "area_id").unwrap_or("").to_string();
        let scope_globs = parse_json_str(r.get("scope_globs"), Value::Array(Vec::new()));
        let merge_order = parse_json_str(r.get("merge_order"), Value::Array(Vec::new()));
        let merge_order_names: Vec<Value> = match &merge_order {
            Value::Array(arr) => arr
                .iter()
                .map(|v| {
                    let s = v.as_str().unwrap_or("");
                    Value::from(id_to_name.get(s).map(|x| x.as_str()).unwrap_or(s))
                })
                .collect(),
            _ => Vec::new(),
        };
        let subs = sub_by_area.remove(&aid).unwrap_or_default();
        let (total, done, active, blocked) = counts_by_area.get(&aid).copied().unwrap_or((0, 0, 0, 0));

        let recent_commits =
            parse_json_str(r.get("recent_commits_json"), Value::Array(Vec::new()));
        r.remove("recent_commits_json");
        r.insert("recent_commits".into(), recent_commits);
        let pr_files = parse_json_str(r.get("pr_files_json"), Value::Array(Vec::new()));
        r.remove("pr_files_json");
        r.insert("pr_files".into(), pr_files);
        let ci_checks = parse_json_str(r.get("ci_checks_json"), Value::Array(Vec::new()));
        r.remove("ci_checks_json");
        r.insert("ci_checks".into(), ci_checks);

        r.insert("scope_globs".into(), scope_globs);
        r.insert("merge_order".into(), merge_order);
        r.insert("merge_order_names".into(), Value::Array(merge_order_names));
        r.insert("sub_branches".into(), Value::Array(subs));
        r.insert(
            "task_counts".into(),
            json!({
                "total": total,
                "done": done,
                "active": active,
                "blocked": blocked,
            }),
        );
        result.push(Value::Object(r));
    }

    Ok(result)
}

pub fn create_area(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let name = data_str_trimmed(obj, "name");
    if name.is_empty() {
        return Err(DbError::Validation("Area name is required.".to_string()));
    }

    let project_id = match data_opt_str(obj, "project_id").filter(|s| !s.is_empty()) {
        Some(pid) => pid,
        None => default_project_id(conn)?
            .ok_or_else(|| DbError::Validation("project_id is required.".to_string()))?,
    };

    if query_one_map(
        conn,
        "SELECT 1 AS x FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.clone())],
    )?
    .is_none()
    {
        return Err(DbError::Validation(format!(
            "Unknown project_id: {project_id}"
        )));
    }

    let scope_globs: Vec<String> = match obj.get("scope_globs") {
        Some(Value::String(s)) => s
            .split(',')
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
            .collect(),
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|v| match v {
                Value::String(s) => s.trim().to_string(),
                other => other.to_string().trim().to_string(),
            })
            .filter(|g| !g.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    if scope_globs.is_empty() {
        return Err(DbError::Validation(
            "scope_globs must contain at least one glob pattern.".to_string(),
        ));
    }

    for ng in &scope_globs {
        let norm_ng = normalize_glob(ng);
        if matches!(norm_ng.as_str(), "*" | "**" | "**/*") {
            return Err(DbError::Validation(format!(
                "Overly broad scope glob rejected: {ng}"
            )));
        }
    }

    let branch_mode = data_opt_str(obj, "branch_mode")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "two_tier".to_string());
    if !VALID_BRANCH_MODES.contains(&branch_mode.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid branch_mode: {branch_mode}"
        )));
    }

    let existing_areas = query_maps(
        conn,
        "SELECT area_id, name, scope_globs FROM areas WHERE project_id = ?",
        &[SqlValue::Text(project_id.clone())],
    )?;
    for ex in &existing_areas {
        let ex_name = map_str(ex, "name").unwrap_or("");
        if ex_name == name {
            return Err(DbError::Validation(format!(
                "Area '{name}' already exists in project '{project_id}'."
            )));
        }
        if let Value::Array(ex_globs) = parse_json_str(ex.get("scope_globs"), Value::Array(Vec::new()))
        {
            for ng in &scope_globs {
                for eg in &ex_globs {
                    if let Some(eg_str) = eg.as_str() {
                        if globs_overlap(ng, eg_str) {
                            return Err(DbError::Validation(format!(
                                "Scope glob overlap: '{ng}' overlaps with area '{ex_name}' ('{eg_str}')."
                            )));
                        }
                    }
                }
            }
        }
    }

    let area_id = data_opt_str(obj, "area_id")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| new_id("AREA-"));
    let branch = data_opt_str(obj, "branch")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("area/{name}"));
    if !is_safe_git_branch_ref(&branch) {
        return Err(DbError::Validation(format!(
            "Invalid git branch name for area: {branch}"
        )));
    }
    let base_commit_nullable = table_column_nullable(conn, "areas", "base_commit")?;
    let base_commit = match data_opt_str(obj, "base_commit").filter(|s| !s.is_empty()) {
        Some(commit) => Some(commit),
        None if base_commit_nullable => None,
        None => Some(String::new()),
    };
    let merge_order = match obj.get("merge_order") {
        None | Some(Value::Null) => Value::Array(Vec::new()),
        Some(v @ Value::Array(_)) => v.clone(),
        _ => {
            return Err(DbError::Validation(
                "merge_order must be a list.".to_string(),
            ))
        }
    };
    let owner_host_id = data_opt_str(obj, "owner_host_id").filter(|s| !s.is_empty());
    let head_sha = data_opt_str(obj, "head_sha").filter(|s| !s.is_empty());
    let description = data_opt_str(obj, "description").unwrap_or_default();

    let scope_json = serde_json::to_string(&scope_globs).unwrap_or_else(|_| "[]".to_string());
    let merge_json = serde_json::to_string(&merge_order).unwrap_or_else(|_| "[]".to_string());
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO areas (
                area_id, project_id, name, description, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                head_sha, ahead_by, behind_by, open_pr_number, ci_status,
                mergeable_state, area_violation, last_synced_at,
                approved_by, approved_at, created_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, 'provisioned',
                ?11, 0, 0, NULL, NULL,
                NULL, 0, NULL,
                NULL, NULL, ?12
            )",
            rusqlite::params![
                area_id,
                project_id,
                name,
                description,
                scope_json,
                branch,
                branch_mode,
                owner_host_id,
                base_commit,
                merge_json,
                head_sha,
                ts,
            ],
        )?;
        Ok(())
    })?;

    for a in list_areas(conn, Some(&project_id))? {
        if a.get("area_id").and_then(|v| v.as_str()) == Some(area_id.as_str()) {
            return Ok(a);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve created area: {area_id}"
    )))
}

pub fn update_area(conn: &Connection, area_id: &str, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let row = resolve_area_row(conn, area_id, None)?
        .ok_or_else(|| DbError::NotFound(format!("Area not found: {area_id}")))?;
    let resolved_id = map_str(&row, "area_id").unwrap_or("").to_string();
    let project_id = map_str(&row, "project_id").unwrap_or("").to_string();

    let mut cols: Vec<&'static str> = Vec::new();
    let mut vals: Vec<SqlValue> = Vec::new();

    if obj.contains_key("name") {
        let name = data_str_trimmed(obj, "name");
        if name.is_empty() {
            return Err(DbError::Validation("Area name cannot be empty.".to_string()));
        }
        let dup = query_one_map(
            conn,
            "SELECT area_id FROM areas WHERE project_id = ? AND name = ? AND area_id != ?",
            &[
                SqlValue::Text(project_id.clone()),
                SqlValue::Text(name.clone()),
                SqlValue::Text(resolved_id.clone()),
            ],
        )?;
        if dup.is_some() {
            return Err(DbError::Validation(format!(
                "Area '{name}' already exists in project '{project_id}'."
            )));
        }
        push_sql_update(&mut cols, &mut vals, "name", SqlValue::Text(name));
    }

    if let Some(description) = nullable_text_input(obj, "description") {
        push_sql_update(
            &mut cols,
            &mut vals,
            "description",
            SqlValue::Text(description.unwrap_or_default()),
        );
    }

    if obj.contains_key("scope_globs") {
        let scope_globs: Vec<String> = match obj.get("scope_globs") {
            Some(Value::String(s)) => s
                .split(',')
                .map(|g| g.trim().to_string())
                .filter(|g| !g.is_empty())
                .collect(),
            Some(Value::Array(arr)) => arr
                .iter()
                .map(|v| match v {
                    Value::String(s) => s.trim().to_string(),
                    other => other.to_string().trim().to_string(),
                })
                .filter(|g| !g.is_empty())
                .collect(),
            _ => Vec::new(),
        };
        if scope_globs.is_empty() {
            return Err(DbError::Validation(
                "scope_globs must contain at least one glob pattern.".to_string(),
            ));
        }
        for ng in &scope_globs {
            let norm_ng = normalize_glob(ng);
            if matches!(norm_ng.as_str(), "*" | "**" | "**/*") {
                return Err(DbError::Validation(format!(
                    "Overly broad scope glob rejected: {ng}"
                )));
            }
        }
        let existing_areas = query_maps(
            conn,
            "SELECT area_id, name, scope_globs FROM areas WHERE project_id = ? AND area_id != ?",
            &[
                SqlValue::Text(project_id.clone()),
                SqlValue::Text(resolved_id.clone()),
            ],
        )?;
        for ex in &existing_areas {
            let ex_name = map_str(ex, "name").unwrap_or("");
            if let Value::Array(ex_globs) =
                parse_json_str(ex.get("scope_globs"), Value::Array(Vec::new()))
            {
                for ng in &scope_globs {
                    for eg in &ex_globs {
                        if let Some(eg_str) = eg.as_str() {
                            if globs_overlap(ng, eg_str) {
                                return Err(DbError::Validation(format!(
                                    "Scope glob overlap: '{ng}' overlaps with area '{ex_name}' ('{eg_str}')."
                                )));
                            }
                        }
                    }
                }
            }
        }
        push_sql_update(
            &mut cols,
            &mut vals,
            "scope_globs",
            SqlValue::Text(serde_json::to_string(&scope_globs).unwrap_or_else(|_| "[]".to_string())),
        );
    }

    if obj.contains_key("branch") {
        let branch = data_str_trimmed(obj, "branch");
        if branch.is_empty() || !is_safe_git_branch_ref(&branch) {
            return Err(DbError::Validation(format!(
                "Invalid git branch name for area: {branch}"
            )));
        }
        push_sql_update(&mut cols, &mut vals, "branch", SqlValue::Text(branch));
    }
    if obj.contains_key("branch_mode") {
        let branch_mode = data_opt_str(obj, "branch_mode").unwrap_or_default();
        if !VALID_BRANCH_MODES.contains(&branch_mode.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid branch_mode: {branch_mode}"
            )));
        }
        push_sql_update(
            &mut cols,
            &mut vals,
            "branch_mode",
            SqlValue::Text(branch_mode),
        );
    }
    if let Some(owner_host_id) = nullable_text_input(obj, "owner_host_id") {
        push_sql_update(
            &mut cols,
            &mut vals,
            "owner_host_id",
            opt_text_sql(owner_host_id),
        );
    }
    if let Some(base_commit) = nullable_text_input(obj, "base_commit") {
        push_sql_update(
            &mut cols,
            &mut vals,
            "base_commit",
            opt_text_sql(base_commit),
        );
    }
    if let Some(head_sha) = nullable_text_input(obj, "head_sha") {
        push_sql_update(&mut cols, &mut vals, "head_sha", opt_text_sql(head_sha));
    }
    if obj.contains_key("merge_order") {
        let merge_order = match obj.get("merge_order") {
            None | Some(Value::Null) => Value::Array(Vec::new()),
            Some(v @ Value::Array(_)) => v.clone(),
            _ => {
                return Err(DbError::Validation(
                    "merge_order must be a list.".to_string(),
                ))
            }
        };
        push_sql_update(
            &mut cols,
            &mut vals,
            "merge_order",
            SqlValue::Text(serde_json::to_string(&merge_order).unwrap_or_else(|_| "[]".to_string())),
        );
    }

    if !cols.is_empty() {
        let assignments = cols
            .iter()
            .enumerate()
            .map(|(idx, col)| format!("{col} = ?{}", idx + 1))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!("UPDATE areas SET {assignments} WHERE area_id = ?{}", vals.len() + 1);
        vals.push(SqlValue::Text(resolved_id.clone()));
        conn.execute(&sql, rusqlite::params_from_iter(vals.iter()))?;
    }

    for a in list_areas(conn, Some(&project_id))? {
        if a.get("area_id").and_then(|v| v.as_str()) == Some(resolved_id.as_str()) {
            return Ok(a);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve updated area: {resolved_id}"
    )))
}

pub fn approve_area(
    conn: &Connection,
    area_id: &str,
    approved_by: &str,
) -> Result<Value, DbError> {
    let row = resolve_area_row(conn, area_id, None)?
        .ok_or_else(|| DbError::NotFound(format!("Area not found: {area_id}")))?;
    let resolved_id = map_str(&row, "area_id").unwrap_or("").to_string();
    let project_id = map_str(&row, "project_id").unwrap_or("").to_string();
    let approver = {
        let s = approved_by.trim();
        if s.is_empty() { "human" } else { s }
    };
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "UPDATE areas SET approved_by = ?1, approved_at = ?2 WHERE area_id = ?3",
            rusqlite::params![approver, ts, resolved_id],
        )?;
        Ok(())
    })?;

    for a in list_areas(conn, Some(&project_id))? {
        if a.get("area_id").and_then(|v| v.as_str()) == Some(resolved_id.as_str()) {
            return Ok(a);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve approved area: {resolved_id}"
    )))
}

/// Persist GitHub/local-git context on an area (UXI-R01).
///
/// Each `Option` argument is `Some(...)` only when that field should be
/// updated; `None` leaves the stored value untouched.
#[allow(clippy::too_many_arguments)]
pub fn update_area_git_context(
    conn: &Connection,
    area_id: &str,
    recent_commits: Option<&[Value]>,
    pr_title: Option<&str>,
    pr_summary: Option<&str>,
    pr_additions: Option<i64>,
    pr_deletions: Option<i64>,
    pr_changed_files: Option<i64>,
    pr_files: Option<&[Value]>,
    ci_checks: Option<&[Value]>,
) -> Result<(), DbError> {
    let row = resolve_area_row(conn, area_id, None)?
        .ok_or_else(|| DbError::NotFound(format!("Area not found: {area_id}")))?;
    let resolved_id = map_str(&row, "area_id").unwrap_or("").to_string();

    let mut sets: Vec<String> = Vec::new();
    let mut vals: Vec<SqlValue> = Vec::new();
    let mut push = |col: &str, val: SqlValue| {
        sets.push(format!("{col} = ?"));
        vals.push(val);
    };
    if let Some(commits) = recent_commits {
        push(
            "recent_commits_json",
            SqlValue::Text(serde_json::to_string(commits).unwrap_or_else(|_| "[]".to_string())),
        );
    }
    if let Some(title) = pr_title {
        push("pr_title", SqlValue::Text(title.to_string()));
    }
    if let Some(summary) = pr_summary {
        push("pr_summary", SqlValue::Text(summary.to_string()));
    }
    if let Some(adds) = pr_additions {
        push("pr_additions", SqlValue::Integer(adds));
    }
    if let Some(dels) = pr_deletions {
        push("pr_deletions", SqlValue::Integer(dels));
    }
    if let Some(changed) = pr_changed_files {
        push("pr_changed_files", SqlValue::Integer(changed));
    }
    if let Some(files) = pr_files {
        push(
            "pr_files_json",
            SqlValue::Text(serde_json::to_string(files).unwrap_or_else(|_| "[]".to_string())),
        );
    }
    if let Some(checks) = ci_checks {
        push(
            "ci_checks_json",
            SqlValue::Text(serde_json::to_string(checks).unwrap_or_else(|_| "[]".to_string())),
        );
    }
    if sets.is_empty() {
        return Ok(());
    }

    let sql = format!("UPDATE areas SET {} WHERE area_id = ?", sets.join(", "));
    vals.push(SqlValue::Text(resolved_id));
    with_transaction(conn, |c| {
        c.execute(&sql, params_from_iter(vals.iter()))?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Threads & Inbox
// ---------------------------------------------------------------------------

fn bad_request(msg: impl Into<String>) -> DbError {
    DbError::BadRequest(msg.into())
}

fn validate_waiting_on(raw: &str) -> Result<(), DbError> {
    if VALID_THREAD_WAITING_ON.contains(&raw) {
        Ok(())
    } else {
        Err(bad_request(format!(
            "Invalid waiting_on: {raw} (allowed: human|external|agent|none)"
        )))
    }
}

fn validate_thread_options(options: &[Value]) -> Result<(), DbError> {
    for (idx, item) in options.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(bad_request(format!(
                "options[{idx}] must be an object with id and label."
            )));
        };
        for key in ["id", "label"] {
            let valid = obj
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            if !valid {
                return Err(bad_request(format!(
                    "options[{idx}].{key} must be a non-empty string."
                )));
            }
        }
        if let Some(detail) = obj.get("detail") {
            if !detail.is_null() && detail.as_str().is_none() {
                return Err(bad_request(format!(
                    "options[{idx}].detail must be a string when present."
                )));
            }
        }
        if let Some(recommended) = obj.get("recommended") {
            if !recommended.is_null() && recommended.as_bool().is_none() {
                return Err(bad_request(format!(
                    "options[{idx}].recommended must be a boolean when present."
                )));
            }
        }
    }
    Ok(())
}

/// Normalize the `options` array or `options_json` string accepted by thread APIs.
/// Returns `None` for a missing/null value and a canonical JSON array string otherwise.
fn parse_thread_options_input(
    obj: &Map<String, Value>,
) -> Result<Option<String>, DbError> {
    let (value, source) = if obj.contains_key("options") {
        (obj.get("options"), "options")
    } else if obj.contains_key("options_json") {
        (obj.get("options_json"), "options_json")
    } else {
        return Ok(None);
    };
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            validate_thread_options(items)?;
            Ok(Some(
                serde_json::to_string(items).unwrap_or_else(|_| "[]".to_string()),
            ))
        }
        Some(Value::String(raw)) if source == "options_json" => {
            if raw.trim().is_empty() {
                return Ok(Some("[]".to_string()));
            }
            let parsed: Value = serde_json::from_str(raw).map_err(|e| {
                bad_request(format!("options_json must be a valid JSON array: {e}"))
            })?;
            let Some(items) = parsed.as_array() else {
                return Err(bad_request("options_json must be a valid JSON array."));
            };
            validate_thread_options(items)?;
            Ok(Some(
                serde_json::to_string(items).unwrap_or_else(|_| "[]".to_string()),
            ))
        }
        Some(_) => Err(bad_request(
            "options must be an array of {id,label,detail?,recommended?} objects.",
        )),
    }
}

fn parse_thread_options_output(raw: Option<&Value>) -> Value {
    match raw {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            serde_json::from_str(s).unwrap_or_else(|_| Value::Array(Vec::new()))
        }
        Some(Value::Array(_)) => raw.cloned().unwrap_or(Value::Array(Vec::new())),
        _ => Value::Array(Vec::new()),
    }
}

fn push_sql_update(
    cols: &mut Vec<&'static str>,
    vals: &mut Vec<SqlValue>,
    col: &'static str,
    val: SqlValue,
) {
    if let Some(idx) = cols.iter().position(|existing| *existing == col) {
        vals[idx] = val;
    } else {
        cols.push(col);
        vals.push(val);
    }
}

fn effective_waiting_on(row: &Map<String, Value>) -> String {
    if let Some(waiting) = map_str(row, "waiting_on").filter(|s| !s.is_empty()) {
        return waiting.to_string();
    }
    if map_str(row, "status") == Some("needs_human") {
        "human".to_string()
    } else {
        "none".to_string()
    }
}

fn attach_thread_impact(
    mut row: Map<String, Value>,
    id_to_name: &HashMap<String, String>,
) -> Map<String, Value> {
    let related = parse_json_str(row.get("related_areas"), Value::Array(Vec::new()));
    let related_area_names: Vec<String> = match &related {
        Value::Array(arr) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .map(|aid| id_to_name.get(aid).cloned().unwrap_or_else(|| aid.to_string()))
            .collect(),
        _ => Vec::new(),
    };
    row.insert("related_areas".into(), related);
    row.insert(
        "related_area_names".into(),
        Value::from(related_area_names.clone()),
    );
    let options = parse_thread_options_output(row.get("options_json"));
    row.insert("options".into(), options);
    let waiting = effective_waiting_on(&row);
    row.insert("waiting_on".into(), Value::from(waiting));

    let impact_areas: Vec<String> = if !related_area_names.is_empty() {
        related_area_names
    } else if let Some(aname) = map_str(&row, "area_name").filter(|s| !s.is_empty()) {
        vec![aname.to_string()]
    } else {
        Vec::new()
    };

    let task_milestone_id = row.remove("_task_milestone_id").unwrap_or(Value::Null);
    let effective_milestone_id = match row.get("milestone_id") {
        Some(v) if !v.is_null() && v.as_str().map(|s| !s.is_empty()).unwrap_or(true) => v.clone(),
        _ => task_milestone_id,
    };

    let impact = json!({
        "milestone_id": effective_milestone_id,
        "milestone_title": row.get("milestone_title").cloned().unwrap_or(Value::Null),
        "areas": impact_areas,
        "task_id": row.get("task_id").cloned().unwrap_or(Value::Null),
        "task_title": row.get("task_title").cloned().unwrap_or(Value::Null),
        "task_status": row.get("task_status").cloned().unwrap_or(Value::Null),
        "pr_number": row.get("task_pr_number").cloned().unwrap_or(Value::Null),
    });
    row.insert("impact".into(), impact);
    row
}

fn load_area_name_map(conn: &Connection) -> Result<HashMap<String, String>, DbError> {
    let rows = query_maps(conn, "SELECT area_id, name FROM areas", &[])?;
    let mut map = HashMap::with_capacity(rows.len());
    for r in rows {
        if let (Some(aid), Some(name)) = (map_str(&r, "area_id"), map_str(&r, "name")) {
            map.insert(aid.to_string(), name.to_string());
        }
    }
    Ok(map)
}

pub fn list_threads(
    conn: &Connection,
    project_id: Option<&str>,
    area_id: Option<&str>,
    kind: Option<&str>,
    status: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<SqlValue> = Vec::new();
    if let Some(pid) = project_id.filter(|s| !s.is_empty()) {
        clauses.push("th.project_id = ?".to_string());
        params.push(SqlValue::Text(pid.to_string()));
    }
    if let Some(k) = kind.filter(|s| !s.is_empty()) {
        clauses.push("th.kind = ?".to_string());
        params.push(SqlValue::Text(k.to_string()));
    }
    if let Some(st) = status.filter(|s| !s.is_empty()) {
        clauses.push("th.status = ?".to_string());
        params.push(SqlValue::Text(st.to_string()));
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let rows = query_maps(
        conn,
        &format!(
            "SELECT
                th.*,
                a.name AS area_name,
                ms.title AS milestone_title,
                t.title AS task_title,
                t.status AS task_status,
                t.pr_number AS task_pr_number,
                t.milestone_id AS _task_milestone_id,
                (SELECT COUNT(*) FROM thread_comments tc WHERE tc.thread_id = th.thread_id) AS comment_count
            FROM threads th
            LEFT JOIN areas a ON a.area_id = th.area_id
            LEFT JOIN tasks t ON t.task_id = th.task_id
            LEFT JOIN milestones ms ON ms.milestone_id = COALESCE(th.milestone_id, t.milestone_id)
            {where_sql}
            ORDER BY th.updated_at DESC, th.created_at DESC"
        ),
        &params,
    )?;

    let id_to_name = load_area_name_map(conn)?;
    let mut result = Vec::with_capacity(rows.len());
    for r in rows {
        let d = attach_thread_impact(r, &id_to_name);
        if let Some(aid_filter) = area_id.filter(|s| !s.is_empty()) {
            if matches!(aid_filter, "common" | "null" | "none") {
                if d.get("area_id").map(|v| !v.is_null()).unwrap_or(false) {
                    continue;
                }
            } else {
                let matches_area = map_str(&d, "area_id") == Some(aid_filter)
                    || map_str(&d, "area_name") == Some(aid_filter)
                    || d.get("related_areas")
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().any(|x| x.as_str() == Some(aid_filter)))
                        .unwrap_or(false)
                    || d.get("related_area_names")
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().any(|x| x.as_str() == Some(aid_filter)))
                        .unwrap_or(false);
                if !matches_area {
                    continue;
                }
            }
        }
        result.push(Value::Object(d));
    }
    Ok(result)
}

pub fn get_thread_detail(conn: &Connection, thread_id: &str) -> Result<Value, DbError> {
    let row = query_one_map(
        conn,
        "SELECT
            th.*,
            a.name AS area_name,
            ms.title AS milestone_title,
            t.title AS task_title,
            t.status AS task_status,
            t.pr_number AS task_pr_number,
            t.milestone_id AS _task_milestone_id,
            (SELECT COUNT(*) FROM thread_comments tc WHERE tc.thread_id = th.thread_id) AS comment_count
        FROM threads th
        LEFT JOIN areas a ON a.area_id = th.area_id
        LEFT JOIN tasks t ON t.task_id = th.task_id
        LEFT JOIN milestones ms ON ms.milestone_id = COALESCE(th.milestone_id, t.milestone_id)
        WHERE th.thread_id = ?",
        &[SqlValue::Text(thread_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Thread not found: {thread_id}")))?;

    let id_to_name = load_area_name_map(conn)?;
    let thread = attach_thread_impact(row, &id_to_name);

    let c_rows = query_maps(
        conn,
        "SELECT * FROM thread_comments WHERE thread_id = ? ORDER BY created_at ASC",
        &[SqlValue::Text(thread_id.to_string())],
    )?;
    let comments: Vec<Value> = c_rows
        .into_iter()
        .map(|mut cr| {
            let mentions = parse_json_str(cr.get("mentions"), Value::Array(Vec::new()));
            cr.insert("mentions".into(), mentions);
            Value::Object(cr)
        })
        .collect();
    let interactions = list_thread_interactions(conn, Some(thread_id), None, now_ms())?;

    Ok(json!({
        "thread": Value::Object(thread),
        "comments": comments,
        "interactions": interactions,
    }))
}

pub fn create_thread(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let title = data_str_trimmed(obj, "title");
    if title.is_empty() {
        return Err(DbError::Validation("Thread title is required.".to_string()));
    }

    let project_id = match data_opt_str(obj, "project_id").filter(|s| !s.is_empty()) {
        Some(pid) => pid,
        None => default_project_id(conn)?
            .ok_or_else(|| DbError::Validation("project_id is required.".to_string()))?,
    };

    let kind = data_opt_str(obj, "kind")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "agreement".to_string());
    if !VALID_THREAD_KINDS.contains(&kind.as_str()) {
        return Err(DbError::Validation(format!("Invalid thread kind: {kind}")));
    }

    let severity = data_opt_str(obj, "severity")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "warn".to_string());
    if !VALID_THREAD_SEVERITIES.contains(&severity.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid thread severity: {severity}"
        )));
    }

    let explicit_status = data_opt_str(obj, "status").filter(|s| !s.is_empty());
    let mut status = explicit_status.clone().unwrap_or_else(|| "open".to_string());
    if !VALID_THREAD_STATUSES.contains(&status.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid thread status: {status}"
        )));
    }

    let supplied_waiting_on = data_opt_str(obj, "waiting_on").filter(|s| !s.is_empty());
    if let Some(waiting) = supplied_waiting_on.as_deref() {
        validate_waiting_on(waiting)?;
    }
    if matches!(supplied_waiting_on.as_deref(), Some("external" | "agent"))
        && explicit_status.as_deref() != Some("needs_human")
    {
        status = "open".to_string();
    }
    let waiting_on = supplied_waiting_on.unwrap_or_else(|| {
        if status == "needs_human" {
            "human".to_string()
        } else {
            "none".to_string()
        }
    });

    let area_id = match data_opt_str(obj, "area_id").filter(|s| !s.is_empty()) {
        Some(aid_ref) => {
            let arow = resolve_area_row(conn, &aid_ref, Some(&project_id))?
                .ok_or_else(|| DbError::Validation(format!("Unknown area_id: {aid_ref}")))?;
            Some(map_str(&arow, "area_id").unwrap_or("").to_string())
        }
        None => None,
    };

    let related_areas = match obj.get("related_areas") {
        None | Some(Value::Null) => match &area_id {
            Some(aid) => json!([aid]),
            None => Value::Array(Vec::new()),
        },
        Some(v @ Value::Array(_)) => v.clone(),
        _ => {
            return Err(DbError::Validation(
                "related_areas must be a list.".to_string(),
            ))
        }
    };

    let thread_id = data_opt_str(obj, "thread_id")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| new_id("THR-"));
    let created_by = data_opt_str(obj, "created_by")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "human".to_string());
    let ts = now_ms();
    let initial_body = data_str_trimmed(obj, "body");
    let milestone_id = data_opt_str(obj, "milestone_id").filter(|s| !s.is_empty());
    let task_id = data_opt_str(obj, "task_id").filter(|s| !s.is_empty());
    let resolution = data_opt_str(obj, "resolution");
    let decided_by = data_opt_str(obj, "decided_by");
    let decided_at = parse_optional_int(obj.get("decided_at"), "decided_at")?;
    let mentions_json = match obj.get("mentions") {
        Some(v @ Value::Array(_)) => serde_json::to_string(v).unwrap_or_else(|_| "[]".to_string()),
        _ => "[]".to_string(),
    };
    let evidence_ref = data_opt_str(obj, "evidence_ref");
    let related_json = serde_json::to_string(&related_areas).unwrap_or_else(|_| "[]".to_string());
    let decision_question = data_opt_str(obj, "decision_question").filter(|s| !s.is_empty());
    let context_summary = data_opt_str(obj, "context_summary").filter(|s| !s.is_empty());
    let options_json = parse_thread_options_input(obj)?;
    let recommendation = data_opt_str(obj, "recommendation").filter(|s| !s.is_empty());
    let approve_effect = data_opt_str(obj, "approve_effect").filter(|s| !s.is_empty());
    let reject_effect = data_opt_str(obj, "reject_effect").filter(|s| !s.is_empty());
    let waiting_reason = data_opt_str(obj, "waiting_reason").filter(|s| !s.is_empty());

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO threads (
                thread_id, project_id, area_id, related_areas, milestone_id,
                task_id, kind, severity, status, title, created_by,
                resolution, decision_question, context_summary, options_json,
                recommendation, approve_effect, reject_effect, waiting_on, waiting_reason,
                decided_by, decided_at, created_at, updated_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
                ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20,
                ?21, ?22, ?23, ?24
            )",
            rusqlite::params![
                thread_id,
                project_id,
                area_id,
                related_json,
                milestone_id,
                task_id,
                kind,
                severity,
                status,
                title,
                created_by,
                resolution,
                decision_question,
                context_summary,
                options_json,
                recommendation,
                approve_effect,
                reject_effect,
                waiting_on,
                waiting_reason,
                decided_by,
                decided_at,
                ts,
                ts,
            ],
        )?;
        if !initial_body.is_empty() {
            c.execute(
                "INSERT INTO thread_comments (
                    comment_id, thread_id, author, body, mentions, evidence_ref, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    new_id("CMT-"),
                    thread_id,
                    created_by,
                    initial_body,
                    mentions_json,
                    evidence_ref,
                    ts,
                ],
            )?;
        }
        Ok(())
    })?;

    let detail = get_thread_detail(conn, &thread_id)?;
    Ok(detail.get("thread").cloned().unwrap_or(Value::Null))
}

pub fn update_thread(conn: &Connection, thread_id: &str, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let existing = query_one_map(
        conn,
        "SELECT * FROM threads WHERE thread_id = ?",
        &[SqlValue::Text(thread_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Thread not found: {thread_id}")))?;
    let current_status = map_str(&existing, "status").unwrap_or("").to_string();
    let current_waiting = effective_waiting_on(&existing);

    let mut cols: Vec<&'static str> = Vec::new();
    let mut vals: Vec<SqlValue> = Vec::new();

    if obj.contains_key("title") {
        let title = data_str_trimmed(obj, "title");
        if title.is_empty() {
            return Err(DbError::Validation("Thread title is required.".to_string()));
        }
        push_sql_update(&mut cols, &mut vals, "title", SqlValue::Text(title));
    }
    if obj.contains_key("kind") {
        let kind = data_opt_str(obj, "kind").unwrap_or_default();
        if !VALID_THREAD_KINDS.contains(&kind.as_str()) {
            return Err(DbError::Validation(format!("Invalid thread kind: {kind}")));
        }
        push_sql_update(&mut cols, &mut vals, "kind", SqlValue::Text(kind));
    }
    if obj.contains_key("severity") {
        let severity = data_opt_str(obj, "severity").unwrap_or_default();
        if !VALID_THREAD_SEVERITIES.contains(&severity.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid thread severity: {severity}"
            )));
        }
        push_sql_update(&mut cols, &mut vals, "severity", SqlValue::Text(severity));
    }

    let mut explicit_status: Option<String> = None;
    if obj.contains_key("status") {
        let status = data_opt_str(obj, "status").unwrap_or_default();
        if !VALID_THREAD_STATUSES.contains(&status.as_str()) {
            return Err(DbError::Validation(format!(
                "Invalid thread status: {status}"
            )));
        }
        push_sql_update(&mut cols, &mut vals, "status", SqlValue::Text(status.clone()));
        explicit_status = Some(status);
    }

    for key in [
        "decision_question",
        "context_summary",
        "recommendation",
        "approve_effect",
        "reject_effect",
        "waiting_reason",
    ] {
        if let Some(value) = nullable_text_input(obj, key) {
            push_sql_update(&mut cols, &mut vals, key, opt_text_sql(value));
        }
    }

    if obj.contains_key("options") || obj.contains_key("options_json") {
        let key = if obj.contains_key("options") {
            "options"
        } else {
            "options_json"
        };
        if obj.get(key).is_some_and(Value::is_null) {
            push_sql_update(&mut cols, &mut vals, "options_json", SqlValue::Null);
        } else if let Some(options_json) = parse_thread_options_input(obj)? {
            push_sql_update(
                &mut cols,
                &mut vals,
                "options_json",
                SqlValue::Text(options_json),
            );
        }
    }

    let mut explicit_waiting: Option<String> = None;
    if obj.contains_key("waiting_on") {
        let waiting = data_opt_str(obj, "waiting_on").unwrap_or_default();
        if waiting.is_empty() {
            return Err(bad_request(
                "Invalid waiting_on:  (allowed: human|external|agent|none)",
            ));
        }
        validate_waiting_on(&waiting)?;
        push_sql_update(
            &mut cols,
            &mut vals,
            "waiting_on",
            SqlValue::Text(waiting.clone()),
        );
        explicit_waiting = Some(waiting);
    }

    // Waiting/status consistency transitions. Terminal thread states always release the waiter.
    if matches!(explicit_status.as_deref(), Some("resolved" | "deferred")) {
        push_sql_update(
            &mut cols,
            &mut vals,
            "waiting_on",
            SqlValue::Text("none".to_string()),
        );
    } else if matches!(explicit_waiting.as_deref(), Some("external" | "agent"))
        && explicit_status.is_none()
        && current_status == "needs_human"
    {
        // Moving a decision out of the human queue makes it open unless the caller
        // explicitly preserved/overrode status in the same PATCH payload.
        push_sql_update(
            &mut cols,
            &mut vals,
            "status",
            SqlValue::Text("open".to_string()),
        );
    } else if explicit_status.as_deref() == Some("needs_human")
        && explicit_waiting.is_none()
        && current_waiting != "human"
    {
        push_sql_update(
            &mut cols,
            &mut vals,
            "waiting_on",
            SqlValue::Text("human".to_string()),
        );
    }

    cols.push("updated_at");
    vals.push(SqlValue::Integer(now_ms()));
    let assignments = cols
        .iter()
        .enumerate()
        .map(|(idx, col)| format!("{col} = ?{}", idx + 1))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("UPDATE threads SET {assignments} WHERE thread_id = ?{}", vals.len() + 1);
    vals.push(SqlValue::Text(thread_id.to_string()));
    conn.execute(&sql, rusqlite::params_from_iter(vals.iter()))?;

    let detail = get_thread_detail(conn, thread_id)?;
    Ok(detail.get("thread").cloned().unwrap_or(Value::Null))
}

pub fn add_thread_comment(
    conn: &Connection,
    thread_id: &str,
    author: &str,
    body: &str,
    mentions: Option<&[String]>,
    evidence_ref: Option<&str>,
) -> Result<Value, DbError> {
    let body_clean = body.trim();
    if body_clean.is_empty() {
        return Err(DbError::Validation("Comment body is required.".to_string()));
    }
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM threads WHERE thread_id = ?",
        &[SqlValue::Text(thread_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!("Thread not found: {thread_id}")));
    }

    let comment_id = new_id("CMT-");
    let mentions_list: Vec<String> = mentions.map(|s| s.to_vec()).unwrap_or_default();
    let mentions_json = serde_json::to_string(&mentions_list).unwrap_or_else(|_| "[]".to_string());
    let author_clean = {
        let s = author.trim();
        if s.is_empty() { "human" } else { s }
    };
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO thread_comments (
                comment_id, thread_id, author, body, mentions, evidence_ref, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                comment_id,
                thread_id,
                author_clean,
                body_clean,
                mentions_json,
                evidence_ref,
                ts,
            ],
        )?;
        c.execute(
            "UPDATE threads SET updated_at = ?1 WHERE thread_id = ?2",
            rusqlite::params![ts, thread_id],
        )?;
        Ok(())
    })?;

    Ok(json!({
        "comment_id": comment_id,
        "thread_id": thread_id,
        "author": author_clean,
        "body": body_clean,
        "mentions": mentions_list,
        "evidence_ref": evidence_ref,
        "created_at": ts,
    }))
}

pub fn resolve_thread(
    conn: &Connection,
    thread_id: &str,
    resolution: &str,
    decided_by: &str,
    create_followup_task: bool,
    followup_title: Option<&str>,
    followup_area_id: Option<&str>,
) -> Result<Value, DbError> {
    resolve_thread_with_options(
        conn,
        thread_id,
        resolution,
        decided_by,
        create_followup_task,
        followup_title,
        followup_area_id,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_thread_with_options(
    conn: &Connection,
    thread_id: &str,
    resolution: &str,
    decided_by: &str,
    create_followup_task: bool,
    followup_title: Option<&str>,
    followup_area_id: Option<&str>,
    selected_option_id: Option<&str>,
    selected_option_label: Option<&str>,
) -> Result<Value, DbError> {
    let row = query_one_map(
        conn,
        "SELECT * FROM threads WHERE thread_id = ?",
        &[SqlValue::Text(thread_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Thread not found: {thread_id}")))?;

    let mut selected_label = selected_option_label.unwrap_or("").trim().to_string();
    let selected_id = selected_option_id.unwrap_or("").trim();
    if selected_label.is_empty() && !selected_id.is_empty() {
        if let Some(Value::Array(options)) = row
            .get("options_json")
            .and_then(Value::as_str)
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        {
            selected_label = options
                .iter()
                .find(|opt| {
                    opt.as_object()
                        .and_then(|obj| obj.get("id"))
                        .and_then(Value::as_str)
                        == Some(selected_id)
                })
                .and_then(|opt| opt.as_object().and_then(|obj| obj.get("label")).cloned())
                .and_then(|label| label.as_str().map(str::to_string))
                .unwrap_or_default();
        }
    }

    let resolution_input = resolution.trim();
    let res_clean = if !selected_label.is_empty() {
        if resolution_input.is_empty() {
            format!("[선택 확정] {selected_label}")
        } else if !resolution_input.contains(&selected_label) {
            format!("[선택: {selected_label}] {resolution_input}")
        } else {
            resolution_input.to_string()
        }
    } else {
        resolution_input.to_string()
    };
    if res_clean.is_empty() {
        return Err(DbError::Validation(
            "Resolution summary is required.".to_string(),
        ));
    }

    let row_project_id = map_str(&row, "project_id").unwrap_or("").to_string();
    let row_milestone_id = map_str(&row, "milestone_id").map(|s| s.to_string());
    let row_area_id = map_str(&row, "area_id").map(|s| s.to_string());
    let row_title = map_str(&row, "title").unwrap_or("").to_string();

    let decider = {
        let s = decided_by.trim();
        if s.is_empty() { "human" } else { s }
    };
    let ts = now_ms();
    let mut followup_task: Option<Value> = None;

    with_transaction(conn, |c| {
        c.execute(
            "UPDATE threads
             SET status = 'resolved',
                 resolution = ?1,
                 decided_by = ?2,
                 decided_at = ?3,
                 waiting_on = 'none',
                 updated_at = ?4
             WHERE thread_id = ?5",
            rusqlite::params![res_clean, decider, ts, ts, thread_id],
        )?;

        if create_followup_task {
            let target_area_id = match followup_area_id
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .or(row_area_id.clone())
            {
                Some(aid) => aid,
                None => {
                    let approved = query_one_map(
                        c,
                        "SELECT area_id FROM areas WHERE project_id = ? AND approved_by IS NOT NULL ORDER BY created_at ASC LIMIT 1",
                        &[SqlValue::Text(row_project_id.clone())],
                    )?
                    .ok_or_else(|| {
                        DbError::Validation(
                            "No approved area available for follow-up task.".to_string(),
                        )
                    })?;
                    map_str(&approved, "area_id").unwrap_or("").to_string()
                }
            };
            let title = followup_title
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("[후속] {row_title}"));

            let task_payload = json!({
                "project_id": row_project_id,
                "milestone_id": row_milestone_id,
                "area_id": target_area_id,
                "title": title,
                "priority": "P1",
                "status": "queued",
                "created_by": decider,
            });
            followup_task = Some(create_task(c, &task_payload)?);
        }
        Ok(())
    })?;

    let detail = get_thread_detail(conn, thread_id)?;
    Ok(json!({
        "thread": detail.get("thread").cloned().unwrap_or(Value::Null),
        "followup_task": followup_task,
    }))
}

// ---------------------------------------------------------------------------
// Thread Interactions (BB-05) & Task Comments
// ---------------------------------------------------------------------------

/// Return true when `author` names a human-side actor rather than an agent peer.
fn is_human_author(author: &str) -> bool {
    matches!(
        author.trim().to_ascii_lowercase().as_str(),
        "human" | "user" | "pm" | "owner" | "system"
    )
}

/// Generate an opaque `int-<hex>` interaction identifier.
fn new_interaction_id() -> String {
    let mut bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("int-{}", hex::encode(bytes))
}

/// Decode a raw `thread_interactions` row into its public JSON shape:
/// `payload_json`/`answers_json` are replaced by decoded `payload`/`answers`
/// objects plus a convenience `questions` array from the payload.
fn decode_interaction_row(mut row: Map<String, Value>) -> Value {
    let payload_raw = row
        .remove("payload_json")
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default();
    let answers_raw = row
        .remove("answers_json")
        .and_then(|v| v.as_str().map(String::from));
    let payload: Value = serde_json::from_str(&payload_raw).unwrap_or(Value::Null);
    let questions = payload
        .get("questions")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let answers = match answers_raw {
        None => Value::Null,
        Some(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
    };
    row.insert("payload".into(), payload);
    row.insert("questions".into(), questions);
    row.insert("answers".into(), answers);
    Value::Object(row)
}

/// Validate the `questions` array of a thread interaction payload.
///
/// Strict BB-05 rules:
/// - `questions`: 1..=10 items; each question must be an object with
///   `id` (non-empty, unique), `header` (trimmed, <= 32 chars), `prompt`
///   (trimmed non-empty, <= 2000 chars), optional booleans `multi_select`
///   (default false) / `allow_free_text` (default true), and `options`
///   with 2..=4 items each carrying non-empty unique `value`, non-empty
///   `label`, optional `description` string and optional `preview` string
///   (<= 4096 bytes).
pub fn validate_interaction_questions(questions: &Value) -> Result<(), DbError> {
    let Some(items) = questions.as_array() else {
        return Err(DbError::Validation(
            "questions must be a JSON array.".to_string(),
        ));
    };
    if items.is_empty() || items.len() > 10 {
        return Err(DbError::Validation(
            "questions must contain 1..=10 items.".to_string(),
        ));
    }

    let mut seen_question_ids: HashSet<String> = HashSet::new();
    for (qi, item) in items.iter().enumerate() {
        let Some(q) = item.as_object() else {
            return Err(DbError::Validation(format!(
                "questions[{qi}] must be a JSON object."
            )));
        };
        let qid = map_str(q, "id").map(str::trim).unwrap_or_default().to_string();
        if qid.is_empty() {
            return Err(DbError::Validation(format!(
                "questions[{qi}].id must be a non-empty string."
            )));
        }
        if !seen_question_ids.insert(qid.clone()) {
            return Err(DbError::Validation(format!(
                "questions[{qi}].id is duplicated: {qid}"
            )));
        }
        let header = map_str(q, "header").map(str::trim).unwrap_or_default().to_string();
        if header.is_empty() {
            return Err(DbError::Validation(format!(
                "questions[{qi}].header must be a non-empty string."
            )));
        }
        if header.chars().count() > 32 {
            return Err(DbError::Validation(format!(
                "questions[{qi}].header must be <= 32 characters (recommended <= 12)."
            )));
        }
        let prompt = map_str(q, "prompt").map(str::trim).unwrap_or_default().to_string();
        if prompt.is_empty() {
            return Err(DbError::Validation(format!(
                "questions[{qi}].prompt must be a non-empty string."
            )));
        }
        if prompt.chars().count() > 2000 {
            return Err(DbError::Validation(format!(
                "questions[{qi}].prompt must be <= 2000 characters."
            )));
        }
        for bool_key in ["multi_select", "allow_free_text"] {
            if let Some(v) = q.get(bool_key) {
                if !v.is_boolean() {
                    return Err(DbError::Validation(format!(
                        "questions[{qi}].{bool_key} must be a boolean."
                    )));
                }
            }
        }
        let Some(options) = q.get("options").and_then(Value::as_array) else {
            return Err(DbError::Validation(format!(
                "questions[{qi}].options must be a JSON array."
            )));
        };
        if options.len() < 2 || options.len() > 4 {
            return Err(DbError::Validation(format!(
                "questions[{qi}].options must contain 2..=4 items."
            )));
        }
        let mut seen_values: HashSet<String> = HashSet::new();
        for (oi, opt) in options.iter().enumerate() {
            let Some(o) = opt.as_object() else {
                return Err(DbError::Validation(format!(
                    "questions[{qi}].options[{oi}] must be a JSON object."
                )));
            };
            let value = map_str(o, "value").map(str::trim).unwrap_or_default().to_string();
            if value.is_empty() {
                return Err(DbError::Validation(format!(
                    "questions[{qi}].options[{oi}].value must be a non-empty string."
                )));
            }
            if !seen_values.insert(value.clone()) {
                return Err(DbError::Validation(format!(
                    "questions[{qi}].options[{oi}].value is duplicated: {value}"
                )));
            }
            let label = map_str(o, "label").map(str::trim).unwrap_or_default().to_string();
            if label.is_empty() {
                return Err(DbError::Validation(format!(
                    "questions[{qi}].options[{oi}].label must be a non-empty string."
                )));
            }
            for text_key in ["description", "preview"] {
                if let Some(v) = o.get(text_key) {
                    let Some(s) = v.as_str() else {
                        return Err(DbError::Validation(format!(
                            "questions[{qi}].options[{oi}].{text_key} must be a string."
                        )));
                    };
                    if text_key == "preview" && s.len() > 4096 {
                        return Err(DbError::Validation(format!(
                            "questions[{qi}].options[{oi}].preview must be <= 4096 bytes."
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Validate human `answers` against an interaction payload's `questions`.
///
/// Rules: every required question must be answered (non-empty `selected`
/// with valid option values, or trimmed non-empty `other_text` <= 4096
/// bytes); unknown question ids, unknown option values, duplicate answers,
/// non-array `selected`, and free-text on `allow_free_text: false` questions
/// are all rejected.
pub fn validate_interaction_answers(payload: &Value, answers: &Value) -> Result<(), DbError> {
    let questions: Vec<Value> = payload
        .get("questions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let Some(answer_items) = answers.as_array() else {
        return Err(DbError::Validation(
            "answers must be a JSON array.".to_string(),
        ));
    };

    let mut answered_ids: HashSet<String> = HashSet::new();
    for (ai, item) in answer_items.iter().enumerate() {
        let Some(a) = item.as_object() else {
            return Err(DbError::Validation(format!(
                "answers[{ai}] must be a JSON object."
            )));
        };
        let qid = map_str(a, "question_id")
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if qid.is_empty() {
            return Err(DbError::Validation(format!(
                "answers[{ai}].question_id must be a non-empty string."
            )));
        }
        let Some(question) = questions.iter().find(|q| {
            q.get("id")
                .and_then(Value::as_str)
                .map(|s| s.trim() == qid)
                .unwrap_or(false)
        }) else {
            return Err(DbError::Validation(format!(
                "answers[{ai}] references unknown question_id: {qid}"
            )));
        };
        if !answered_ids.insert(qid.clone()) {
            return Err(DbError::Validation(format!(
                "duplicate answer for question_id: {qid}"
            )));
        }

        let mut selected: Vec<String> = Vec::new();
        match a.get("selected") {
            None | Some(Value::Null) => {}
            Some(Value::Array(arr)) => {
                for v in arr {
                    let Some(s) = v.as_str() else {
                        return Err(DbError::Validation(format!(
                            "answers[{ai}].selected must be an array of strings."
                        )));
                    };
                    selected.push(s.trim().to_string());
                }
            }
            Some(_) => {
                return Err(DbError::Validation(format!(
                    "answers[{ai}].selected must be an array of strings."
                )));
            }
        }

        let allowed_values: Vec<String> = question
            .get("options")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|o| o.get("value").and_then(Value::as_str))
                    .map(str::trim)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        for sel in &selected {
            if !allowed_values.contains(sel) {
                return Err(DbError::Validation(format!(
                    "answers[{ai}] selects unknown option value '{sel}' for question '{qid}'."
                )));
            }
        }

        let other_text = match a.get("other_text") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(_) => {
                return Err(DbError::Validation(format!(
                    "answers[{ai}].other_text must be a string."
                )));
            }
        };
        if other_text.len() > 4096 {
            return Err(DbError::Validation(format!(
                "answers[{ai}].other_text must be <= 4096 bytes."
            )));
        }

        let has_selection = selected.iter().any(|s| !s.is_empty());
        let has_free_text = !other_text.trim().is_empty();
        if !has_selection && !has_free_text {
            return Err(DbError::Validation(format!(
                "question '{qid}' requires a non-empty selection or other_text."
            )));
        }
        let allow_free_text = question
            .get("allow_free_text")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if !has_selection && !allow_free_text {
            return Err(DbError::Validation(format!(
                "question '{qid}' does not allow free-text answers."
            )));
        }
        let multi_select = question
            .get("multi_select")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let distinct: HashSet<&String> = selected.iter().collect();
        if !multi_select && distinct.len() > 1 {
            return Err(DbError::Validation(format!(
                "question '{qid}' is single-select but received multiple values."
            )));
        }
    }

    for q in &questions {
        let qid = q
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if !qid.is_empty() && !answered_ids.contains(qid) {
            return Err(DbError::Validation(format!(
                "question '{qid}' is required but not answered."
            )));
        }
    }
    Ok(())
}

/// Create a `thread_interactions` row on `thread_id`.
///
/// Validates the thread exists, the payload's `questions` schema, the kind,
/// and (when provided) the task; generates an `int-<hex>` id, clamps
/// `timeout_sec` into `60..=604800`, and returns the decoded row JSON.
pub fn create_thread_interaction(
    conn: &Connection,
    thread_id: &str,
    task_id: Option<&str>,
    kind: Option<&str>,
    payload_json: &str,
    created_by: Option<&str>,
    timeout_sec: i64,
) -> Result<Value, DbError> {
    let thread_row = query_one_map(
        conn,
        "SELECT thread_id, task_id FROM threads WHERE thread_id = ?1",
        &[SqlValue::Text(thread_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Thread not found: {thread_id}")))?;

    let payload: Value = serde_json::from_str(payload_json)
        .map_err(|e| DbError::Validation(format!("payload_json is not valid JSON: {e}")))?;
    if !payload.is_object() {
        return Err(DbError::Validation(
            "payload_json must be a JSON object.".to_string(),
        ));
    }
    validate_interaction_questions(payload.get("questions").unwrap_or(&Value::Null))?;

    let kind_clean = kind
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("question_card");
    if !VALID_INTERACTION_KINDS.contains(&kind_clean) {
        return Err(DbError::Validation(format!(
            "Invalid interaction kind: {kind_clean}"
        )));
    }

    // Explicit task_id wins; otherwise inherit the thread's linked task.
    let effective_task_id: Option<String> =
        match task_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => {
                let exists = query_one_map(
                    conn,
                    "SELECT 1 AS x FROM tasks WHERE task_id = ?1",
                    &[SqlValue::Text(explicit.to_string())],
                )?;
                if exists.is_none() {
                    return Err(DbError::Validation(format!(
                        "Unknown task_id: {explicit}"
                    )));
                }
                Some(explicit.to_string())
            }
            None => map_str(&thread_row, "task_id")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        };

    let timeout_clamped =
        timeout_sec.clamp(INTERACTION_TIMEOUT_MIN_SEC, INTERACTION_TIMEOUT_MAX_SEC);
    let interaction_id = new_interaction_id();
    let creator = created_by
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("agent");
    let ts = now_ms();
    let expires_at = ts + timeout_clamped.saturating_mul(1000);
    let canonical_payload = serde_json::to_string(&payload)
        .map_err(|e| DbError::Validation(format!("payload encode failed: {e}")))?;

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO thread_interactions (
                interaction_id, thread_id, task_id, kind, payload_json,
                answers_json, status, created_by, created_at, expires_at,
                answered_by, answered_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, 'open', ?6, ?7, ?8, NULL, NULL)",
            rusqlite::params![
                interaction_id,
                thread_id,
                effective_task_id,
                kind_clean,
                canonical_payload,
                creator,
                ts,
                expires_at,
            ],
        )?;
        // Surface question cards as recent thread activity.
        c.execute(
            "UPDATE threads SET updated_at = ?1 WHERE thread_id = ?2",
            rusqlite::params![ts, thread_id],
        )?;
        Ok(())
    })?;

    get_thread_interaction(conn, &interaction_id, ts)?
        .ok_or_else(|| DbError::Conflict(format!("Interaction disappeared: {interaction_id}")))
}

/// List interactions filtered by project/thread/task and status, auto-marking
/// open rows whose `expires_at` deadline has passed as `expired` first.
pub fn list_interactions_scoped(
    conn: &Connection,
    project_id: Option<&str>,
    thread_id: Option<&str>,
    task_id: Option<&str>,
    status: Option<&str>,
    now_ms: i64,
) -> Result<Vec<Value>, DbError> {
    conn.execute(
        "UPDATE thread_interactions SET status = 'expired'
         WHERE status = 'open' AND expires_at <= ?1",
        rusqlite::params![now_ms],
    )?;

    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<SqlValue> = Vec::new();
    if let Some(pid) = project_id.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("th.project_id = ?".to_string());
        params.push(SqlValue::Text(pid.to_string()));
    }
    if let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("ti.thread_id = ?".to_string());
        params.push(SqlValue::Text(tid.to_string()));
    }
    if let Some(tkid) = task_id.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("(ti.task_id = ? OR th.task_id = ?)".to_string());
        params.push(SqlValue::Text(tkid.to_string()));
        params.push(SqlValue::Text(tkid.to_string()));
    }
    if let Some(st) = status.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("ti.status = ?".to_string());
        params.push(SqlValue::Text(st.to_string()));
    }
    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };

    let rows = query_maps(
        conn,
        &format!(
            "SELECT ti.* FROM thread_interactions ti
             LEFT JOIN threads th ON th.thread_id = ti.thread_id
             {where_sql}
             ORDER BY ti.created_at DESC, ti.interaction_id DESC"
        ),
        &params,
    )?;
    Ok(rows.into_iter().map(decode_interaction_row).collect())
}

/// List interactions for a thread (or all threads) with optional status filter.
pub fn list_thread_interactions(
    conn: &Connection,
    thread_id: Option<&str>,
    status: Option<&str>,
    now_ms: i64,
) -> Result<Vec<Value>, DbError> {
    list_interactions_scoped(conn, None, thread_id, None, status, now_ms)
}

/// Fetch a single interaction, auto-expiring it when its deadline has passed.
pub fn get_thread_interaction(
    conn: &Connection,
    interaction_id: &str,
    now_ms: i64,
) -> Result<Option<Value>, DbError> {
    conn.execute(
        "UPDATE thread_interactions SET status = 'expired'
         WHERE interaction_id = ?1 AND status = 'open' AND expires_at <= ?2",
        rusqlite::params![interaction_id, now_ms],
    )?;
    let row = query_one_map(
        conn,
        "SELECT * FROM thread_interactions WHERE interaction_id = ?1",
        &[SqlValue::Text(interaction_id.to_string())],
    )?;
    Ok(row.map(decode_interaction_row))
}

fn load_interaction_row(
    conn: &Connection,
    interaction_id: &str,
) -> Result<Option<Map<String, Value>>, DbError> {
    query_one_map(
        conn,
        "SELECT * FROM thread_interactions WHERE interaction_id = ?1",
        &[SqlValue::Text(interaction_id.to_string())],
    )
}

/// Reject transitions on missing / already-terminal / expired interactions.
fn ensure_interaction_open(
    conn: &Connection,
    row: &Map<String, Value>,
    interaction_id: &str,
    now_ms: i64,
) -> Result<(), DbError> {
    let status = map_str(row, "status").unwrap_or("");
    if status == "open" {
        let expires_at = map_i64(row, "expires_at").unwrap_or(0);
        if expires_at <= now_ms {
            let _ = conn.execute(
                "UPDATE thread_interactions SET status = 'expired' WHERE interaction_id = ?1",
                rusqlite::params![interaction_id],
            );
            return Err(DbError::Conflict(format!(
                "Interaction {interaction_id} expired at {expires_at}."
            )));
        }
        return Ok(());
    }
    Err(DbError::Conflict(format!(
        "Interaction {interaction_id} is already {status} (only open interactions can transition)."
    )))
}

/// Transition `open -> answered`, storing validated human answers.
/// Returns `NotFound` for missing ids and `Conflict` for terminal/expired rows.
pub fn answer_thread_interaction(
    conn: &Connection,
    interaction_id: &str,
    answers_json: &str,
    answered_by: &str,
    now_ms: i64,
) -> Result<Value, DbError> {
    let answers: Value = serde_json::from_str(answers_json)
        .map_err(|e| DbError::Validation(format!("answers_json is not valid JSON: {e}")))?;

    let row = load_interaction_row(conn, interaction_id)?
        .ok_or_else(|| DbError::NotFound(format!("Interaction not found: {interaction_id}")))?;
    ensure_interaction_open(conn, &row, interaction_id, now_ms)?;

    let payload: Value =
        serde_json::from_str(map_str(&row, "payload_json").unwrap_or("")).unwrap_or(Value::Null);
    validate_interaction_answers(&payload, &answers)?;

    let who = {
        let s = answered_by.trim();
        if s.is_empty() { "human" } else { s }
    };
    let thread_id = map_str(&row, "thread_id").unwrap_or("").to_string();
    let ts = now_ms;
    let canonical_answers = serde_json::to_string(&answers)
        .map_err(|e| DbError::Validation(format!("answers encode failed: {e}")))?;

    let changed = with_transaction(conn, |c| {
        let n = c.execute(
            "UPDATE thread_interactions
             SET status = 'answered', answers_json = ?1, answered_by = ?2, answered_at = ?3
             WHERE interaction_id = ?4 AND status = 'open'",
            rusqlite::params![canonical_answers, who, ts, interaction_id],
        )?;
        let _ = c.execute(
            "UPDATE threads SET updated_at = ?1 WHERE thread_id = ?2",
            rusqlite::params![ts, thread_id],
        );
        Ok(n)
    })?;
    if changed == 0 {
        return Err(DbError::Conflict(format!(
            "Interaction {interaction_id} is no longer open."
        )));
    }

    get_thread_interaction(conn, interaction_id, ts)?
        .ok_or_else(|| DbError::NotFound(format!("Interaction not found: {interaction_id}")))
}

/// Transition `open -> dismissed` (dismiss actor is recorded in the terminal
/// `answered_by`/`answered_at` columns).
pub fn dismiss_thread_interaction(
    conn: &Connection,
    interaction_id: &str,
    dismissed_by: &str,
    now_ms: i64,
) -> Result<Value, DbError> {
    let row = load_interaction_row(conn, interaction_id)?
        .ok_or_else(|| DbError::NotFound(format!("Interaction not found: {interaction_id}")))?;
    ensure_interaction_open(conn, &row, interaction_id, now_ms)?;

    let who = {
        let s = dismissed_by.trim();
        if s.is_empty() { "human" } else { s }
    };
    let thread_id = map_str(&row, "thread_id").unwrap_or("").to_string();
    let ts = now_ms;

    let changed = with_transaction(conn, |c| {
        let n = c.execute(
            "UPDATE thread_interactions
             SET status = 'dismissed', answered_by = ?1, answered_at = ?2
             WHERE interaction_id = ?3 AND status = 'open'",
            rusqlite::params![who, ts, interaction_id],
        )?;
        let _ = c.execute(
            "UPDATE threads SET updated_at = ?1 WHERE thread_id = ?2",
            rusqlite::params![ts, thread_id],
        );
        Ok(n)
    })?;
    if changed == 0 {
        return Err(DbError::Conflict(format!(
            "Interaction {interaction_id} is no longer open."
        )));
    }

    get_thread_interaction(conn, interaction_id, ts)?
        .ok_or_else(|| DbError::NotFound(format!("Interaction not found: {interaction_id}")))
}

fn task_assignee_peer(conn: &Connection, task_id: &str) -> Result<Option<String>, DbError> {
    let row = query_one_map(
        conn,
        "SELECT assignee_id FROM tasks WHERE task_id = ?1",
        &[SqlValue::Text(task_id.to_string())],
    )?;
    Ok(row
        .and_then(|r| map_str(&r, "assignee_id").map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty()))
}

fn push_candidate(raw_candidates: &mut Vec<String>, candidate: &str) {
    let candidate = candidate.trim();
    if !candidate.is_empty() && !raw_candidates.iter().any(|existing| existing == candidate) {
        raw_candidates.push(candidate.to_string());
    }
}

fn human_name_sql_list() -> String {
    HUMAN_THREAD_AUTHOR_NAMES
        .iter()
        .map(|name| format!("'{}'", name.replace("'", "''")))
        .collect::<Vec<_>>()
        .join(",")
}

fn resolve_registered_member_peer(
    conn: &Connection,
    candidate: &str,
) -> Result<Option<String>, DbError> {
    let candidate = candidate.trim();
    if candidate.is_empty() {
        return Ok(None);
    }
    let human_names = human_name_sql_list();
    let sql = format!(
        "SELECT peer_id FROM members
         WHERE active = 1
           AND lower(trim(role)) != 'reporter'
           AND lower(trim(peer_id)) NOT IN ({human_names})
           AND lower(trim(role)) NOT IN ({human_names})
           AND (
             lower(trim(peer_id)) = lower(?1)
             OR lower(trim(agent_id)) = lower(?1)
             OR lower(trim(display_name)) = lower(?1)
           )
         ORDER BY CASE
           WHEN lower(trim(peer_id)) = lower(?1) THEN 0
           WHEN lower(trim(agent_id)) = lower(?1) THEN 1
           ELSE 2
         END, created_at DESC
         LIMIT 1"
    );
    let row = query_one_map(conn, &sql, &[SqlValue::Text(candidate.to_string())])?;
    Ok(row.and_then(|r| map_str(&r, "peer_id").map(str::to_string)))
}

fn is_known_member_identity(conn: &Connection, candidate: &str) -> Result<bool, DbError> {
    let row = query_one_map(
        conn,
        "SELECT 1 AS x FROM members
         WHERE lower(trim(peer_id)) = lower(?1)
           OR lower(trim(agent_id)) = lower(?1)
           OR lower(trim(display_name)) = lower(?1)
         LIMIT 1",
        &[SqlValue::Text(candidate.trim().to_string())],
    )?;
    Ok(row.is_some())
}

fn find_project_active_agent_peer(
    conn: &Connection,
    project_id: &str,
) -> Result<Option<String>, DbError> {
    let project_id = project_id.trim();
    if project_id.is_empty() {
        return Ok(None);
    }
    let params = [SqlValue::Text(project_id.to_string())];
    let human_names = human_name_sql_list();
    let task_sql = format!(
        "SELECT m.peer_id
         FROM tasks t
         JOIN members m ON m.active = 1
           AND lower(trim(m.role)) != 'reporter'
           AND lower(trim(m.peer_id)) NOT IN ({human_names})
           AND lower(trim(m.role)) NOT IN ({human_names})
           AND (
             lower(trim(m.peer_id)) = lower(trim(t.assignee_id))
             OR lower(trim(m.agent_id)) = lower(trim(t.assignee_id))
             OR lower(trim(m.display_name)) = lower(trim(t.assignee_id))
           )
         WHERE t.project_id = ?1
           AND t.assignee_id IS NOT NULL
           AND trim(t.assignee_id) != ''
           AND t.status IN ('running', 'verifying', 'dispatched', 'accepted', 'queued')
         ORDER BY CASE t.status
           WHEN 'running' THEN 0
           WHEN 'verifying' THEN 1
           WHEN 'dispatched' THEN 2
           WHEN 'accepted' THEN 3
           ELSE 4
         END,
         t.updated_at DESC,
         t.task_id DESC,
         CASE
           WHEN lower(trim(m.peer_id)) = lower(trim(t.assignee_id)) THEN 0
           WHEN lower(trim(m.agent_id)) = lower(trim(t.assignee_id)) THEN 1
           ELSE 2
         END,
         m.created_at DESC
         LIMIT 1"
    );
    let task_row = query_one_map(conn, &task_sql, &params)?;
    if let Some(peer_id) = task_row.and_then(|r| map_str(&r, "peer_id").map(str::to_string)) {
        return Ok(Some(peer_id));
    }

    let project_sql = format!(
        "SELECT m.peer_id
         FROM project_members pm
         JOIN members m ON m.peer_id = pm.peer_id
           AND m.active = 1
           AND lower(trim(m.role)) != 'reporter'
           AND lower(trim(m.peer_id)) NOT IN ({human_names})
           AND lower(trim(m.role)) NOT IN ({human_names})
         WHERE pm.project_id = ?1
         ORDER BY pm.assigned_at DESC
         LIMIT 1"
    );
    let project_row = query_one_map(conn, &project_sql, &params)?;
    Ok(project_row.and_then(|r| map_str(&r, "peer_id").map(str::to_string)))
}

/// Resolve the most recent non-human peer on a thread for idle-agent wake:
/// registered active members win, then the project's active assignee/member,
/// then the first raw legacy candidate that is not a known blocked member.
pub fn find_last_agent_peer_for_thread(
    conn: &Connection,
    thread_id: &str,
) -> Result<Option<String>, DbError> {
    let thread = query_one_map(
        conn,
        "SELECT project_id, created_by, task_id FROM threads WHERE thread_id = ?1",
        &[SqlValue::Text(thread_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Thread not found: {thread_id}")))?;
    let project_id = map_str(&thread, "project_id").unwrap_or("").to_string();

    let placeholders = HUMAN_THREAD_AUTHOR_NAMES
        .iter()
        .map(|_| "?")
        .collect::<Vec<_>>()
        .join(",");
    let mut comment_params: Vec<SqlValue> = vec![SqlValue::Text(thread_id.to_string())];
    for name in HUMAN_THREAD_AUTHOR_NAMES {
        comment_params.push(SqlValue::Text(name.to_string()));
    }
    let comment_rows = query_maps(
        conn,
        &format!(
            "SELECT author FROM thread_comments
             WHERE thread_id = ? AND lower(trim(author)) NOT IN ({placeholders})
             ORDER BY created_at DESC, comment_id DESC"
        ),
        &comment_params,
    )?;

    let mut raw_candidates: Vec<String> = Vec::new();
    for row in &comment_rows {
        if let Some(author) = map_str(row, "author") {
            push_candidate(&mut raw_candidates, author);
        }
    }
    if let Some(creator) = map_str(&thread, "created_by")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        if !is_human_author(&creator) {
            push_candidate(&mut raw_candidates, &creator);
        }
    }
    if let Some(task_id) = map_str(&thread, "task_id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        if let Some(assignee) = task_assignee_peer(conn, &task_id)? {
            if !is_human_author(&assignee) {
                push_candidate(&mut raw_candidates, &assignee);
            }
        }
    }

    for candidate in &raw_candidates {
        if let Some(peer_id) = resolve_registered_member_peer(conn, candidate)? {
            return Ok(Some(peer_id));
        }
    }
    if let Some(peer_id) = find_project_active_agent_peer(conn, &project_id)? {
        return Ok(Some(peer_id));
    }
    for candidate in &raw_candidates {
        if !is_human_author(candidate) && !is_known_member_identity(conn, candidate)? {
            return Ok(Some(candidate.clone()));
        }
    }
    Ok(None)
}

/// Resolve the most recent non-human peer on a task for idle-agent wake:
/// registered active members win, then the project's active assignee/member,
/// then the first raw legacy candidate that is not a known blocked member.
pub fn find_last_agent_peer_for_task(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<String>, DbError> {
    let task_row = query_one_map(
        conn,
        "SELECT task_id, project_id FROM tasks WHERE task_id = ?1",
        &[SqlValue::Text(task_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))?;
    let project_id = map_str(&task_row, "project_id").unwrap_or("").to_string();

    let placeholders = HUMAN_THREAD_AUTHOR_NAMES
        .iter()
        .map(|_| "?")
        .collect::<Vec<_>>()
        .join(",");
    let mut comment_params: Vec<SqlValue> = vec![SqlValue::Text(task_id.to_string())];
    for name in HUMAN_THREAD_AUTHOR_NAMES {
        comment_params.push(SqlValue::Text(name.to_string()));
    }
    let comment_rows = query_maps(
        conn,
        &format!(
            "SELECT author FROM task_comments
             WHERE task_id = ? AND lower(trim(author)) NOT IN ({placeholders})
             ORDER BY created_at DESC, comment_id DESC"
        ),
        &comment_params,
    )?;

    let mut raw_candidates: Vec<String> = Vec::new();
    for row in &comment_rows {
        if let Some(author) = map_str(row, "author") {
            push_candidate(&mut raw_candidates, author);
        }
    }
    if let Some(assignee) = task_assignee_peer(conn, task_id)? {
        if !is_human_author(&assignee) {
            push_candidate(&mut raw_candidates, &assignee);
        }
    }

    for candidate in &raw_candidates {
        if let Some(peer_id) = resolve_registered_member_peer(conn, candidate)? {
            return Ok(Some(peer_id));
        }
    }
    if let Some(peer_id) = find_project_active_agent_peer(conn, &project_id)? {
        return Ok(Some(peer_id));
    }
    for candidate in &raw_candidates {
        if !is_human_author(candidate) && !is_known_member_identity(conn, candidate)? {
            return Ok(Some(candidate.clone()));
        }
    }
    Ok(None)
}

/// Insert a comment on a task (BB-06 task-comment surface).
pub fn add_task_comment(
    conn: &Connection,
    task_id: &str,
    author: &str,
    body: &str,
    mentions: Option<&[String]>,
    evidence_ref: Option<&str>,
    entry_kind: Option<&str>,
) -> Result<Value, DbError> {
    let body_clean = body.trim();
    if body_clean.is_empty() {
        return Err(DbError::Validation("Comment body is required.".to_string()));
    }
    let kind = match entry_kind {
        None | Some("") => "comment",
        Some(k) => {
            let k = k.trim();
            if k.is_empty() {
                "comment"
            } else if VALID_TASK_COMMENT_KINDS.contains(&k) {
                k
            } else {
                return Err(DbError::Validation(format!(
                    "Invalid entry_kind: {k} (allowed: worklog|comment|blocker|decision)"
                )));
            }
        }
    };
    let task_exists = query_one_map(
        conn,
        "SELECT 1 AS x FROM tasks WHERE task_id = ?1",
        &[SqlValue::Text(task_id.to_string())],
    )?;
    if task_exists.is_none() {
        return Err(DbError::NotFound(format!("Task not found: {task_id}")));
    }

    let comment_id = new_id("CMT-");
    let mentions_list: Vec<String> = mentions.map(|s| s.to_vec()).unwrap_or_default();
    let mentions_json = serde_json::to_string(&mentions_list).unwrap_or_else(|_| "[]".to_string());
    let author_clean = {
        let s = author.trim();
        if s.is_empty() { "human" } else { s }
    };
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO task_comments (
                comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                comment_id,
                task_id,
                author_clean,
                body_clean,
                mentions_json,
                evidence_ref,
                ts,
                kind,
            ],
        )?;
        if kind == "worklog" {
            c.execute(
                "UPDATE tasks
                    SET last_heartbeat = ?1,
                        updated_at = ?1
                  WHERE task_id = ?2
                    AND status IN ('running', 'verifying')",
                rusqlite::params![ts, task_id],
            )?;
        }
        Ok(())
    })?;

    Ok(json!({
        "comment_id": comment_id,
        "task_id": task_id,
        "author": author_clean,
        "body": body_clean,
        "mentions": mentions_list,
        "evidence_ref": evidence_ref,
        "created_at": ts,
        "entry_kind": kind,
    }))
}

pub fn list_inbox(conn: &Connection, project_id: Option<&str>) -> Result<Vec<Value>, DbError> {
    let mut items: Vec<Value> = Vec::new();
    let params: Vec<SqlValue> = match project_id.filter(|s| !s.is_empty()) {
        Some(pid) => vec![SqlValue::Text(pid.to_string())],
        None => Vec::new(),
    };
    let proj_filter_a = if params.is_empty() { "" } else { "AND a.project_id = ?" };
    let proj_filter_th = if params.is_empty() { "" } else { "AND th.project_id = ?" };
    let proj_filter_t = if params.is_empty() { "" } else { "AND t.project_id = ?" };

    let id_to_name = load_area_name_map(conn)?;

    // 1. area_approval
    let area_rows = query_maps(
        conn,
        &format!("SELECT a.* FROM areas a WHERE a.approved_by IS NULL {proj_filter_a}"),
        &params,
    )?;
    for a in area_rows {
        let globs_val = parse_json_str(a.get("scope_globs"), Value::Array(Vec::new()));
        let globs_joined = match &globs_val {
            Value::Array(arr) => arr
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            _ => String::new(),
        };
        let aid = map_str(&a, "area_id").unwrap_or("");
        let name = map_str(&a, "name").unwrap_or("");
        let branch = map_str(&a, "branch").unwrap_or("");
        let branch_mode = map_str(&a, "branch_mode").unwrap_or("");
        items.push(json!({
            "id": format!("inbox-area-{aid}"),
            "kind": "area_approval",
            "severity": "warn",
            "title": format!("영역 승인 대기: {name} ({branch})"),
            "subtitle": format!("scope: {globs_joined} · mode: {branch_mode}"),
            "ref_id": aid,
            "area_id": aid,
            "area_name": name,
            "created_at": a.get("created_at").cloned().unwrap_or(Value::Null),
            "meta": {
                "branch": branch,
                "branch_mode": branch_mode,
                "scope_globs": globs_val,
                "milestone_id": Value::Null,
                "milestone_title": Value::Null,
                "affected_areas": [name],
                "task_id": Value::Null,
                "task_title": Value::Null,
                "pr_number": Value::Null,
            },
        }));
    }

    // 2. thread (needs_human)
    let th_rows = query_maps(
        conn,
        &format!(
            "SELECT th.*,
                    a.name AS area_name,
                    ms.title AS milestone_title,
                    t.title AS task_title,
                    t.pr_number AS task_pr_number,
                    t.milestone_id AS task_milestone_id,
                    (SELECT COUNT(*) FROM thread_comments tc WHERE tc.thread_id = th.thread_id) AS comment_count
             FROM threads th
             LEFT JOIN areas a ON a.area_id = th.area_id
             LEFT JOIN tasks t ON t.task_id = th.task_id
             LEFT JOIN milestones ms ON ms.milestone_id = COALESCE(th.milestone_id, t.milestone_id)
             WHERE th.status = 'needs_human'
               AND COALESCE(th.waiting_on, '') != 'external' {proj_filter_th}"
        ),
        &params,
    )?;
    for th in th_rows {
        let related = parse_json_str(th.get("related_areas"), Value::Array(Vec::new()));
        let related_names: Vec<String> = match &related {
            Value::Array(arr) => arr
                .iter()
                .filter_map(|v| v.as_str())
                .map(|aid| id_to_name.get(aid).cloned().unwrap_or_else(|| aid.to_string()))
                .collect(),
            _ => Vec::new(),
        };
        let affected_areas: Vec<String> = if !related_names.is_empty() {
            related_names
        } else if let Some(aname) = map_str(&th, "area_name").filter(|s| !s.is_empty()) {
            vec![aname.to_string()]
        } else {
            Vec::new()
        };
        let tid = map_str(&th, "thread_id").unwrap_or("");
        let kind = map_str(&th, "kind").unwrap_or("");
        let severity = map_str(&th, "severity").filter(|s| !s.is_empty()).unwrap_or("warn");
        let comment_count = map_i64(&th, "comment_count").unwrap_or(0);
        let created_by = map_str(&th, "created_by").unwrap_or("");
        let area_name = map_str(&th, "area_name").filter(|s| !s.is_empty()).unwrap_or("공용");
        let created_at = map_i64(&th, "updated_at").or_else(|| map_i64(&th, "created_at"));
        let eff_ms_id = match th.get("milestone_id") {
            Some(v) if !v.is_null() => v.clone(),
            _ => th.get("task_milestone_id").cloned().unwrap_or(Value::Null),
        };
        items.push(json!({
            "id": format!("inbox-thread-{tid}"),
            "kind": "thread",
            "severity": severity,
            "title": map_str(&th, "title").unwrap_or(""),
            "subtitle": format!("{kind} · 코멘트 {comment_count}건 · 작성: {created_by}"),
            "ref_id": tid,
            "area_id": th.get("area_id").cloned().unwrap_or(Value::Null),
            "area_name": area_name,
            "created_at": created_at,
            "meta": {
                "thread_kind": kind,
                "milestone_id": eff_ms_id,
                "milestone_title": th.get("milestone_title").cloned().unwrap_or(Value::Null),
                "affected_areas": affected_areas,
                "task_id": th.get("task_id").cloned().unwrap_or(Value::Null),
                "task_title": th.get("task_title").cloned().unwrap_or(Value::Null),
                "pr_number": th.get("task_pr_number").cloned().unwrap_or(Value::Null),
                "comment_count": comment_count,
            },
        }));
    }

    // 3. blocked_task
    let blk_rows = query_maps(
        conn,
        &format!(
            "SELECT t.*,
                    a.name AS area_name,
                    m.display_name AS assignee_name,
                    ms.title AS milestone_title
             FROM tasks t
             LEFT JOIN areas a ON a.area_id = t.area_id
             LEFT JOIN members m ON m.peer_id = t.assignee_id
             LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
             WHERE t.status = 'blocked' {proj_filter_t}"
        ),
        &params,
    )?;
    for t in blk_rows {
        let prio = map_str(&t, "priority").unwrap_or("P1");
        let sev = if prio == "P0" { "critical" } else { "warn" };
        let tid = map_str(&t, "task_id").unwrap_or("");
        let aid = map_str(&t, "area_id").unwrap_or("");
        let area_label = map_str(&t, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
        let title = map_str(&t, "title").unwrap_or("");
        let assignee = map_str(&t, "assignee_name")
            .filter(|s| !s.is_empty())
            .unwrap_or("미배정");
        let attempt = map_i64(&t, "attempt").unwrap_or(0);
        let reworks = map_i64(&t, "reworks").unwrap_or(0);
        let created_at = map_i64(&t, "updated_at").or_else(|| map_i64(&t, "created_at"));
        let affected = if area_label.is_empty() {
            Vec::new()
        } else {
            vec![area_label]
        };
        items.push(json!({
            "id": format!("inbox-blocked-{tid}"),
            "kind": "blocked_task",
            "severity": sev,
            "title": format!("[{prio}] 막힘: {title}"),
            "subtitle": format!("담당: {assignee} · attempt {attempt} · reworks {reworks}"),
            "ref_id": tid,
            "area_id": aid,
            "area_name": area_label,
            "created_at": created_at,
            "meta": {
                "priority": prio,
                "attempt": attempt,
                "reworks": reworks,
                "milestone_id": t.get("milestone_id").cloned().unwrap_or(Value::Null),
                "milestone_title": t.get("milestone_title").cloned().unwrap_or(Value::Null),
                "affected_areas": affected,
                "task_id": tid,
                "task_title": title,
                "pr_number": t.get("pr_number").cloned().unwrap_or(Value::Null),
            },
        }));
    }

    // 4. merge_pr (verified tasks awaiting merge)
    let ver_rows = query_maps(
        conn,
        &format!(
            "SELECT t.*,
                    a.name AS area_name,
                    m.display_name AS assignee_name,
                    ms.title AS milestone_title
             FROM tasks t
             LEFT JOIN areas a ON a.area_id = t.area_id
             LEFT JOIN members m ON m.peer_id = t.assignee_id
             LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
             WHERE t.status = 'verified' {proj_filter_t}"
        ),
        &params,
    )?;
    let cutoff_24h = now_ms() - 24 * 3600 * 1000;
    for t in ver_rows {
        let updated_or_created = map_i64(&t, "updated_at")
            .or_else(|| map_i64(&t, "created_at"))
            .unwrap_or(0);
        let sla_breached = updated_or_created < cutoff_24h;
        let pr_label = match map_i64(&t, "pr_number") {
            Some(pr) if pr != 0 => format!("PR #{pr}"),
            _ => map_str(&t, "branch")
                .filter(|s| !s.is_empty())
                .unwrap_or("브랜치")
                .to_string(),
        };
        let tid = map_str(&t, "task_id").unwrap_or("");
        let aid = map_str(&t, "area_id").unwrap_or("");
        let area_label = map_str(&t, "area_name").filter(|s| !s.is_empty()).unwrap_or(aid);
        let title = map_str(&t, "title").unwrap_or("");
        let assignee = map_str(&t, "assignee_name")
            .filter(|s| !s.is_empty())
            .unwrap_or("미배정");
        let affected = if area_label.is_empty() {
            Vec::new()
        } else {
            vec![area_label]
        };
        items.push(json!({
            "id": format!("inbox-merge-{tid}"),
            "kind": "merge_pr",
            "severity": if sla_breached { "warn" } else { "info" },
            "title": format!("머지 승인 대기: {title} ({pr_label})"),
            "subtitle": format!("영역: {area_label} · 담당: {assignee}"),
            "ref_id": tid,
            "area_id": aid,
            "area_name": area_label,
            "created_at": updated_or_created,
            "meta": {
                "milestone_id": t.get("milestone_id").cloned().unwrap_or(Value::Null),
                "milestone_title": t.get("milestone_title").cloned().unwrap_or(Value::Null),
                "affected_areas": affected,
                "task_id": tid,
                "task_title": title,
                "pr_number": t.get("pr_number").cloned().unwrap_or(Value::Null),
                "branch": t.get("branch").cloned().unwrap_or(Value::Null),
                "sla_breached": sla_breached,
            },
        }));
    }

    items.sort_by(|a, b| {
        let sa = severity_rank(a.get("severity").and_then(|v| v.as_str()).unwrap_or(""));
        let sb = severity_rank(b.get("severity").and_then(|v| v.as_str()).unwrap_or(""));
        let ta = a.get("created_at").and_then(|v| v.as_i64()).unwrap_or(0);
        let tb = b.get("created_at").and_then(|v| v.as_i64()).unwrap_or(0);
        sa.cmp(&sb).then_with(|| tb.cmp(&ta))
    });

    Ok(items)
}

// ---------------------------------------------------------------------------
// Devices & Overview
// ---------------------------------------------------------------------------

pub fn list_devices(conn: &Connection) -> Result<Vec<Value>, DbError> {
    let dev_rows = query_maps(
        conn,
        "SELECT host_id, display_name, tailscale_ip, status, last_seen_at, created_at
         FROM devices ORDER BY created_at ASC",
        &[],
    )?;

    let placeholders = vec!["?"; ACTIVE_TASK_STATUSES.len()].join(",");
    let active_params: Vec<SqlValue> = ACTIVE_TASK_STATUSES
        .iter()
        .map(|s| SqlValue::Text((*s).to_string()))
        .collect();
    let mem_rows = query_maps(
        conn,
        &format!(
            "SELECT
                m.peer_id,
                m.host_id,
                m.agent_id,
                m.display_name,
                m.role,
                m.skills,
                m.capacity,
                m.active,
                m.created_at,
                (
                    SELECT COUNT(*)
                    FROM tasks t
                    WHERE t.assignee_id = m.peer_id
                      AND t.status IN ({placeholders})
                ) AS active_tasks
             FROM members m
             ORDER BY m.created_at ASC"
        ),
        &active_params,
    )?;

    let mut members_by_host: HashMap<String, Vec<Value>> = HashMap::new();
    for mut mr in mem_rows {
        let host_id = map_str(&mr, "host_id").unwrap_or("").to_string();
        let skills = parse_json_str(mr.get("skills"), Value::Array(Vec::new()));
        let active_tasks = map_i64(&mr, "active_tasks").unwrap_or(0);
        mr.insert("skills".into(), skills);
        mr.insert("active_tasks".into(), Value::from(active_tasks));
        members_by_host
            .entry(host_id)
            .or_default()
            .push(Value::Object(mr));
    }

    let mut devices = Vec::with_capacity(dev_rows.len());
    for mut dr in dev_rows {
        let host_id = map_str(&dr, "host_id").unwrap_or("").to_string();
        let mems = members_by_host.remove(&host_id).unwrap_or_default();
        dr.insert("members".into(), Value::Array(mems));
        devices.push(Value::Object(dr));
    }
    Ok(devices)
}

// ---------------------------------------------------------------------------
// Project roster (explicit project_members + inferred live participants)
// ---------------------------------------------------------------------------

/// List explicit `project_members` rows for a project, joined with live
/// member/device metadata.
pub fn list_project_members(conn: &Connection, project_id: &str) -> Result<Vec<Value>, DbError> {
    let rows = query_maps(
        conn,
        "SELECT pm.project_id, pm.peer_id, pm.project_role, pm.owned_area_ids_json,
                pm.notes, pm.assigned_at,
                m.display_name AS member_display_name, m.agent_id, m.role AS member_role,
                m.host_id, m.active AS member_active,
                d.display_name AS host_name, d.status AS host_status
         FROM project_members pm
         LEFT JOIN members m ON m.peer_id = pm.peer_id
         LEFT JOIN devices d ON d.host_id = m.host_id
         WHERE pm.project_id = ?
         ORDER BY pm.assigned_at ASC, pm.peer_id ASC",
        &[SqlValue::Text(project_id.to_string())],
    )?;
    let mut out = Vec::with_capacity(rows.len());
    for mut r in rows {
        let owned = parse_json_str(r.get("owned_area_ids_json"), Value::Array(Vec::new()));
        r.remove("owned_area_ids_json");
        r.insert("owned_area_ids".into(), owned);
        out.push(Value::Object(r));
    }
    Ok(out)
}

/// Insert or update an explicit project member assignment.
pub fn upsert_project_member(
    conn: &Connection,
    project_id: &str,
    peer_id: &str,
    project_role: &str,
    owned_area_ids: &[String],
    notes: &str,
) -> Result<Value, DbError> {
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!(
            "Project not found: {project_id}"
        )));
    }
    let peer = peer_id.trim();
    if peer.is_empty() {
        return Err(DbError::Validation("peer_id is required.".to_string()));
    }
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM members WHERE peer_id = ?",
        &[SqlValue::Text(peer.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!(
            "Unknown peer_id: {peer}"
        )));
    }
    let role = {
        let r = project_role.trim();
        if r.is_empty() {
            "contributor"
        } else if r.chars().count() > 64 {
            return Err(DbError::Validation(
                "project_role is too long (max 64 chars).".to_string(),
            ));
        } else {
            r
        }
    };
    if notes.chars().count() > 2000 {
        return Err(DbError::Validation(
            "notes is too long (max 2000 chars).".to_string(),
        ));
    }
    let mut owned: Vec<String> = owned_area_ids
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    owned.sort();
    owned.dedup();
    if !owned.is_empty() {
        let placeholders = vec!["?"; owned.len()].join(",");
        let mut params: Vec<SqlValue> = vec![SqlValue::Text(project_id.to_string())];
        for o in &owned {
            params.push(SqlValue::Text(o.clone()));
        }
        let valid_cnt: i64 = conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM areas WHERE project_id = ? AND area_id IN ({placeholders})"
            ),
            params_from_iter(params.iter()),
            |row| row.get(0),
        )?;
        if valid_cnt != owned.len() as i64 {
            return Err(DbError::Validation(format!(
                "owned_area_ids contains areas outside project '{project_id}'."
            )));
        }
    }

    let owned_json = serde_json::to_string(&owned).unwrap_or_else(|_| "[]".to_string());
    let ts = now_ms();
    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO project_members (
                project_id, peer_id, project_role, owned_area_ids_json, notes, assigned_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(project_id, peer_id) DO UPDATE SET
                project_role = excluded.project_role,
                owned_area_ids_json = excluded.owned_area_ids_json,
                notes = excluded.notes",
            rusqlite::params![project_id, peer, role, owned_json, notes.trim(), ts],
        )?;
        Ok(())
    })?;

    let listed = list_project_members(conn, project_id)?;
    for m in listed {
        if m.get("peer_id").and_then(Value::as_str) == Some(peer) {
            return Ok(m);
        }
    }
    Err(DbError::NotFound(format!(
        "Failed to retrieve project member: {peer}"
    )))
}

/// Delete an explicit project member assignment.
pub fn delete_project_member(
    conn: &Connection,
    project_id: &str,
    peer_id: &str,
) -> Result<Value, DbError> {
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM projects WHERE project_id = ?",
        &[SqlValue::Text(project_id.to_string())],
    )?
    .is_none()
    {
        return Err(DbError::NotFound(format!(
            "Project not found: {project_id}"
        )));
    }
    let peer = peer_id.trim();
    let deleted = with_transaction(conn, |c| {
        let n = c.execute(
            "DELETE FROM project_members WHERE project_id = ?1 AND peer_id = ?2",
            rusqlite::params![project_id, peer],
        )?;
        Ok(n)
    })?;
    if deleted == 0 {
        return Err(DbError::NotFound(format!(
            "Project member not found: {project_id}/{peer}"
        )));
    }
    Ok(json!({
        "ok": true,
        "project_id": project_id,
        "peer_id": peer,
        "deleted": true,
    }))
}

struct ParticipantAccum {
    projects: Vec<String>,
    project_role: Option<String>,
    owned_area_ids: Vec<String>,
    notes: String,
    explicit: bool,
}

fn record_participant(
    acc: &mut HashMap<String, ParticipantAccum>,
    members: &HashMap<String, Map<String, Value>>,
    peer_id: &str,
    project: &str,
    explicit: bool,
) {
    if !members.contains_key(peer_id) {
        return;
    }
    let entry = acc
        .entry(peer_id.to_string())
        .or_insert_with(|| ParticipantAccum {
            projects: Vec::new(),
            project_role: None,
            owned_area_ids: Vec::new(),
            notes: String::new(),
            explicit: false,
        });
    if !entry.projects.iter().any(|p| p == project) {
        entry.projects.push(project.to_string());
    }
    if explicit {
        entry.explicit = true;
    }
}

/// Unified roster of a project's participants (UXI-R02).
///
/// Combines explicit `project_members` rows with participants inferred from
/// live signals: `areas.owner_host_id` (all members of the owning host),
/// `tasks.assignee_id`, `tasks.verifier_id`, and `threads.created_by`.
/// When `project_id` is `None`, participants across ALL projects are returned,
/// each with the list of projects they participate in.
pub fn list_project_participants(
    conn: &Connection,
    project_id: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    let scope: Option<String> = project_id
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    // Load members + devices
    let member_rows = query_maps(
        conn,
        "SELECT m.peer_id, m.host_id, m.agent_id, m.display_name, m.role, m.active,
                d.display_name AS host_name, d.status AS host_status
         FROM members m LEFT JOIN devices d ON d.host_id = m.host_id
         ORDER BY m.created_at ASC",
        &[],
    )?;
    let mut members: HashMap<String, Map<String, Value>> = HashMap::new();
    let mut members_by_host: HashMap<String, Vec<String>> = HashMap::new();
    for mr in member_rows {
        let pid = map_str(&mr, "peer_id").unwrap_or("").to_string();
        let hid = map_str(&mr, "host_id").unwrap_or("").to_string();
        members_by_host.entry(hid).or_default().push(pid.clone());
        members.insert(pid, mr);
    }

    // Projects in scope
    let project_rows: Vec<Map<String, Value>> = match &scope {
        Some(pid) => {
            let row = query_one_map(
                conn,
                "SELECT project_id FROM projects WHERE project_id = ?",
                &[SqlValue::Text(pid.clone())],
            )?;
            row.map(|r| vec![r]).unwrap_or_default()
        }
        None => query_maps(conn, "SELECT project_id FROM projects ORDER BY created_at ASC", &[])?,
    };
    let scope_ids: Vec<String> = project_rows
        .iter()
        .filter_map(|r| map_str(r, "project_id").map(|s| s.to_string()))
        .collect();

    // Areas in scope (id -> {name, branch, owner_host_id, created_at})
    let (area_where, area_params) = match &scope {
        Some(pid) => (
            "WHERE project_id = ?",
            vec![SqlValue::Text(pid.clone())],
        ),
        None => ("", Vec::new()),
    };
    let area_rows = query_maps(
        conn,
        &format!(
            "SELECT area_id, project_id, name, branch, owner_host_id, created_at
             FROM areas {area_where} ORDER BY created_at ASC"
        ),
        &area_params,
    )?;

    let mut area_owner_hosts: HashMap<(String, String), String> = HashMap::new(); // (project, host)
    for a in &area_rows {
        if let (Some(aid), Some(pid), Some(host)) = (
            map_str(a, "area_id"),
            map_str(a, "project_id"),
            map_str(a, "owner_host_id").filter(|h| !h.is_empty()),
        ) {
            area_owner_hosts.insert((pid.to_string(), host.to_string()), aid.to_string());
        }
    }

    // Accumulate participants
    let mut acc: HashMap<String, ParticipantAccum> = HashMap::new();

    for pid in &scope_ids {
        // Explicit rows
        let explicit_rows = query_maps(
            conn,
            "SELECT peer_id, project_role, owned_area_ids_json, notes
             FROM project_members WHERE project_id = ?",
            &[SqlValue::Text(pid.clone())],
        )?;
        for er in explicit_rows {
            let peer = map_str(&er, "peer_id").unwrap_or("").to_string();
            record_participant(&mut acc, &members, &peer, pid, true);
            if let Some(entry) = acc.get_mut(&peer) {
                entry.project_role = map_str(&er, "project_role").map(|s| s.to_string());
                if let Value::Array(arr) =
                    parse_json_str(er.get("owned_area_ids_json"), Value::Array(Vec::new()))
                {
                    entry.owned_area_ids = arr
                        .into_iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect();
                }
                entry.notes = map_str(&er, "notes").unwrap_or("").to_string();
            }
        }

        // Inferred: area owner hosts -> all members of that host
        for ((owner_pid, host), _) in area_owner_hosts.iter() {
            if owner_pid == pid {
                if let Some(peers) = members_by_host.get(host) {
                    for peer in peers {
                        record_participant(&mut acc, &members, peer, pid, false);
                    }
                }
            }
        }

        // Inferred: task assignees / verifiers
        let task_rows = query_maps(
            conn,
            "SELECT DISTINCT assignee_id AS aid FROM tasks WHERE project_id = ? AND assignee_id IS NOT NULL
             UNION
             SELECT DISTINCT verifier_id AS aid FROM tasks WHERE project_id = ? AND verifier_id IS NOT NULL",
            &[SqlValue::Text(pid.clone()), SqlValue::Text(pid.clone())],
        )?;
        for tr in task_rows {
            if let Some(aid) = map_str(&tr, "aid").filter(|s| !s.is_empty()) {
                record_participant(&mut acc, &members, aid, pid, false);
            }
        }

        // Inferred: thread creators that map to members
        let thread_rows = query_maps(
            conn,
            "SELECT DISTINCT created_by FROM threads WHERE project_id = ?",
            &[SqlValue::Text(pid.clone())],
        )?;
        for thr in thread_rows {
            if let Some(creator) = map_str(&thr, "created_by").filter(|s| !s.is_empty()) {
                record_participant(&mut acc, &members, creator, pid, false);
            }
        }
    }

    // Active tasks per assignee
    let placeholders = vec!["?"; ACTIVE_TASK_STATUSES.len()].join(",");
    let active_params: Vec<SqlValue> = ACTIVE_TASK_STATUSES
        .iter()
        .map(|s| SqlValue::Text((*s).to_string()))
        .collect();
    let active_task_rows = query_maps(
        conn,
        &format!(
            "SELECT t.task_id, t.project_id, t.title, t.status, t.priority, t.assignee_id
             FROM tasks t
             WHERE t.status IN ({placeholders}) AND t.assignee_id IS NOT NULL
             ORDER BY t.sort_order ASC, t.created_at ASC"
        ),
        &active_params,
    )?;
    let mut active_tasks: HashMap<String, Vec<Value>> = HashMap::new();
    for tr in active_task_rows {
        let assignee = map_str(&tr, "assignee_id").unwrap_or("").to_string();
        let task_project = map_str(&tr, "project_id").unwrap_or("").to_string();
        let in_scope = scope
            .as_ref()
            .map(|s| s == &task_project)
            .unwrap_or(scope_ids.iter().any(|p| p == &task_project));
        if !in_scope {
            continue;
        }
        active_tasks.entry(assignee).or_default().push(json!({
            "task_id": map_str(&tr, "task_id").unwrap_or(""),
            "title": map_str(&tr, "title").unwrap_or(""),
            "status": map_str(&tr, "status").unwrap_or(""),
            "priority": map_str(&tr, "priority").unwrap_or("P1"),
        }));
    }

    // Assemble output
    let mut ordered_peers: Vec<String> = acc.keys().cloned().collect();
    ordered_peers.sort_by(|a, b| {
        let pa = members.get(a).and_then(|m| map_str(m, "display_name"));
        let pb = members.get(b).and_then(|m| map_str(m, "display_name"));
        let da = pa.unwrap_or(a);
        let db = pb.unwrap_or(b);
        da.cmp(db).then_with(|| a.cmp(b))
    });

    let mut out = Vec::with_capacity(ordered_peers.len());
    for peer in ordered_peers {
        let Some(entry) = acc.get(&peer) else { continue };
        let Some(m) = members.get(&peer) else { continue };
        let host_id = map_str(m, "host_id").unwrap_or("").to_string();

        // owned_areas: explicit owned_area_ids first, then host-owned areas in scope
        let mut owned_ids: Vec<String> = entry.owned_area_ids.clone();
        for a in &area_rows {
            let a_pid = map_str(a, "project_id").unwrap_or("");
            let a_id = map_str(a, "area_id").unwrap_or("");
            let owner = map_str(a, "owner_host_id").unwrap_or("");
            if owner == host_id
                && entry.projects.iter().any(|p| p == a_pid)
                && !owned_ids.iter().any(|x| x == a_id)
            {
                owned_ids.push(a_id.to_string());
            }
        }
        let owned_areas: Vec<Value> = owned_ids
            .iter()
            .filter_map(|aid| {
                area_rows
                    .iter()
                    .find(|a| map_str(a, "area_id") == Some(aid.as_str()))
                    .map(|a| {
                        json!({
                            "area_id": aid,
                            "name": map_str(a, "name").unwrap_or(""),
                            "branch": map_str(a, "branch").unwrap_or(""),
                        })
                    })
            })
            .collect();

        let tasks = active_tasks.remove(&peer).unwrap_or_default();
        let active_task_count = tasks.len();

        out.push(json!({
            "peer_id": peer,
            "display_name": m.get("display_name").cloned().unwrap_or(Value::Null),
            "host_id": m.get("host_id").cloned().unwrap_or(Value::Null),
            "host_name": m.get("host_name").cloned().unwrap_or(Value::Null),
            "host_status": m.get("host_status").cloned().unwrap_or(Value::Null),
            "agent_id": m.get("agent_id").cloned().unwrap_or(Value::Null),
            "role": m.get("role").cloned().unwrap_or(Value::Null),
            "active": m.get("active").cloned().unwrap_or(Value::Null),
            "project_role": entry.project_role.clone(),
            "source": if entry.explicit { "explicit" } else { "inferred" },
            "owned_areas": owned_areas,
            "active_tasks": tasks,
            "active_task_count": active_task_count,
            "project_ids": entry.projects.clone(),
            "notes": entry.notes.clone(),
        }));
    }
    Ok(out)
}

/// List devices annotated with project participation (UXI-R02).
///
/// Every host is annotated with `in_project: bool` (participation in the
/// scoped project) and `project_ids: Vec<String>` (all projects in which the
/// host or any of its members participates within the query scope).
pub fn list_devices_scoped(
    conn: &Connection,
    project_id: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    let participants = list_project_participants(conn, project_id)?;

    // host -> set of projects it participates in (via its members)
    let mut host_projects: HashMap<String, std::collections::BTreeSet<String>> = HashMap::new();
    for p in &participants {
        let hid = p.get("host_id").and_then(Value::as_str).unwrap_or("");
        if hid.is_empty() {
            continue;
        }
        if let Some(projects) = p.get("project_ids").and_then(Value::as_array) {
            for proj in projects.iter().filter_map(Value::as_str) {
                host_projects
                    .entry(hid.to_string())
                    .or_default()
                    .insert(proj.to_string());
            }
        }
    }

    // Areas owned directly by the host also count as host participation
    let (area_where, area_params) = match project_id.filter(|s| !s.is_empty()) {
        Some(pid) => (
            "WHERE project_id = ?",
            vec![SqlValue::Text(pid.to_string())],
        ),
        None => ("", Vec::new()),
    };
    let area_rows = query_maps(
        conn,
        &format!(
            "SELECT project_id, owner_host_id FROM areas {area_where}"
        ),
        &area_params,
    )?;
    for a in &area_rows {
        if let (Some(pid), Some(host)) = (
            map_str(a, "project_id"),
            map_str(a, "owner_host_id").filter(|h| !h.is_empty()),
        ) {
            host_projects
                .entry(host.to_string())
                .or_default()
                .insert(pid.to_string());
        }
    }

    let devices = list_devices(conn)?;
    let scope_pid = project_id.filter(|s| !s.is_empty());
    let mut out = Vec::with_capacity(devices.len());
    for mut d in devices {
        if let Some(obj) = d.as_object_mut() {
            let host_id = obj.get("host_id").and_then(Value::as_str).unwrap_or("").to_string();
            let projects: Vec<String> = host_projects
                .get(&host_id)
                .map(|set| set.iter().cloned().collect())
                .unwrap_or_default();
            let in_project = match scope_pid {
                Some(pid) => projects.iter().any(|p| p == pid),
                None => !projects.is_empty(),
            };
            obj.insert("in_project".into(), Value::from(in_project));
            obj.insert(
                "project_ids".into(),
                Value::Array(projects.into_iter().map(Value::from).collect()),
            );
        }
        out.push(d);
    }
    Ok(out)
}

pub fn create_device(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;
    let host_id = data_str_trimmed(obj, "host_id");
    let display_name = data_str_trimmed(obj, "display_name");
    if host_id.is_empty() {
        return Err(DbError::Validation("host_id is required.".to_string()));
    }
    if display_name.is_empty() {
        return Err(DbError::Validation("display_name is required.".to_string()));
    }
    if query_one_map(
        conn,
        "SELECT 1 AS x FROM devices WHERE host_id = ?",
        &[SqlValue::Text(host_id.clone())],
    )?
    .is_some()
    {
        return Err(DbError::Conflict(format!(
            "Device already exists: {host_id}"
        )));
    }

    let tailscale_ip = data_opt_str(obj, "tailscale_ip")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let raw_token = generate_urlsafe_token();
    let token_hash = hash_token(&raw_token);
    let ts = now_ms();

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO devices (
                host_id, display_name, tailscale_ip, token_hash,
                status, last_seen_at, created_at
            ) VALUES (?1, ?2, ?3, ?4, 'active', NULL, ?5)",
            rusqlite::params![host_id, display_name, tailscale_ip, token_hash, ts],
        )?;
        Ok(())
    })?;

    Ok(json!({
        "host_id": host_id,
        "display_name": display_name,
        "tailscale_ip": tailscale_ip,
        "status": "active",
        "created_at": ts,
        "token": raw_token,
    }))
}

pub fn rotate_device_token(conn: &Connection, host_id: &str) -> Result<Value, DbError> {
    let row = query_one_map(
        conn,
        "SELECT host_id, display_name, tailscale_ip, created_at FROM devices WHERE host_id = ?",
        &[SqlValue::Text(host_id.to_string())],
    )?
    .ok_or_else(|| DbError::NotFound(format!("Device not found: {host_id}")))?;

    let raw_token = generate_urlsafe_token();
    let token_hash = hash_token(&raw_token);

    with_transaction(conn, |c| {
        c.execute(
            "UPDATE devices SET token_hash = ?1, status = 'active' WHERE host_id = ?2",
            rusqlite::params![token_hash, host_id],
        )?;
        Ok(())
    })?;

    Ok(json!({
        "host_id": host_id,
        "display_name": row.get("display_name").cloned().unwrap_or(Value::Null),
        "tailscale_ip": row.get("tailscale_ip").cloned().unwrap_or(Value::Null),
        "status": "active",
        "token": raw_token,
    }))
}

pub fn create_enrollment_code(
    conn: &Connection,
    os: &str,
    display_name: &str,
    teamd_url: &str,
    ttl_ms: i64,
) -> Result<Value, DbError> {
    let os_trimmed = os.trim().to_ascii_lowercase();
    let normalized_os = if os_trimmed.is_empty() {
        "macos"
    } else {
        match os_trimmed.as_str() {
            "macos" => "macos",
            "linux" => "linux",
            "windows" => "windows",
            _ => {
                return Err(DbError::Validation(format!(
                    "Unsupported os '{os}': must be one of macos, linux, windows."
                )));
            }
        }
    };

    let display_name = display_name.trim();
    let teamd_url = teamd_url.trim();

    let mut rand_bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut rand_bytes);
    let raw_code = format!("enr_{}", hex::encode(rand_bytes));
    let code_hash = hash_token(&raw_code);
    let now = now_ms();
    let expires_at = now + ttl_ms.max(60_000);

    with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO enrollment_codes (
                code_hash, os, display_name, teamd_url,
                expires_at, used_at, used_by_host, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, ?6)",
            rusqlite::params![
                code_hash,
                normalized_os,
                display_name,
                teamd_url,
                expires_at,
                now
            ],
        )?;
        Ok(())
    })?;

    Ok(json!({
        "code": raw_code,
        "os": normalized_os,
        "display_name": display_name,
        "teamd_url": teamd_url,
        "expires_at": expires_at,
        "created_at": now,
    }))
}

pub fn validate_enrollment_code(conn: &Connection, raw_code: &str) -> Result<Value, DbError> {
    let trimmed = raw_code.trim();
    if trimmed.is_empty() {
        return Err(DbError::Validation(
            "Enrollment code is required.".to_string(),
        ));
    }

    let code_hash = hash_token(trimmed);
    let row = query_one_map(
        conn,
        "SELECT code_hash, os, display_name, teamd_url, expires_at, used_at, used_by_host, created_at
         FROM enrollment_codes
         WHERE code_hash = ?1",
        &[SqlValue::Text(code_hash)],
    )?
    .ok_or_else(|| DbError::NotFound("Enrollment code not found.".to_string()))?;

    if map_i64(&row, "used_at").is_some() {
        return Err(DbError::Conflict(
            "Enrollment code has already been used.".to_string(),
        ));
    }

    let expires_at = map_i64(&row, "expires_at").unwrap_or(0);
    if expires_at <= now_ms() {
        return Err(DbError::Validation(
            "Enrollment code has expired.".to_string(),
        ));
    }

    Ok(json!({
        "valid": true,
        "os": row.get("os").cloned().unwrap_or_else(|| json!("macos")),
        "display_name": row.get("display_name").cloned().unwrap_or_else(|| json!("")),
        "teamd_url": row.get("teamd_url").cloned().unwrap_or_else(|| json!("")),
        "expires_at": expires_at,
        "created_at": row.get("created_at").cloned().unwrap_or(Value::Null),
    }))
}

pub fn consume_enrollment_code_and_register(
    conn: &Connection,
    raw_code: &str,
    host_id: &str,
    display_name: Option<&str>,
    tailscale_ip: Option<&str>,
    peer_id: Option<&str>,
    role: Option<&str>,
) -> Result<Value, DbError> {
    let trimmed_code = raw_code.trim();
    if trimmed_code.is_empty() {
        return Err(DbError::Validation(
            "Enrollment code is required.".to_string(),
        ));
    }
    let host_id = host_id.trim();
    if host_id.is_empty() {
        return Err(DbError::Validation("host_id is required.".to_string()));
    }

    let code_hash = hash_token(trimmed_code);
    let tailscale_ip_clean = tailscale_ip
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let peer_id_clean = peer_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let effective_role = role
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("coder");

    with_transaction(conn, |c| {
        let now = now_ms();
        let row = query_one_map(
            c,
            "SELECT code_hash, os, display_name, teamd_url, expires_at, used_at, used_by_host, created_at
             FROM enrollment_codes
             WHERE code_hash = ?1",
            &[SqlValue::Text(code_hash.clone())],
        )?
        .ok_or_else(|| DbError::NotFound("Enrollment code not found.".to_string()))?;

        if map_i64(&row, "used_at").is_some() {
            return Err(DbError::Conflict(
                "Enrollment code has already been used.".to_string(),
            ));
        }

        let expires_at = map_i64(&row, "expires_at").unwrap_or(0);
        if expires_at <= now {
            return Err(DbError::Validation(
                "Enrollment code has expired.".to_string(),
            ));
        }

        let updated = c.execute(
            "UPDATE enrollment_codes
             SET used_at = ?1, used_by_host = ?2
             WHERE code_hash = ?3 AND used_at IS NULL",
            rusqlite::params![now, host_id, code_hash],
        )?;
        if updated == 0 {
            return Err(DbError::Conflict(
                "Enrollment code has already been used.".to_string(),
            ));
        }

        let code_display_name = map_str(&row, "display_name").unwrap_or("").trim();
        let effective_name = display_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                if !code_display_name.is_empty() {
                    Some(code_display_name)
                } else {
                    None
                }
            })
            .unwrap_or(host_id)
            .to_string();

        let raw_token = generate_urlsafe_token();
        let token_hash = hash_token(&raw_token);

        c.execute(
            "INSERT INTO devices (
                host_id, display_name, tailscale_ip, token_hash,
                status, last_seen_at, created_at
            ) VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?5)
            ON CONFLICT(host_id) DO UPDATE SET
                display_name = excluded.display_name,
                tailscale_ip = COALESCE(excluded.tailscale_ip, devices.tailscale_ip),
                token_hash = excluded.token_hash,
                status = 'active',
                last_seen_at = excluded.last_seen_at",
            rusqlite::params![
                host_id,
                effective_name,
                tailscale_ip_clean,
                token_hash,
                now
            ],
        )?;

        let effective_tailscale_ip = query_one_map(
            c,
            "SELECT tailscale_ip FROM devices WHERE host_id = ?1",
            &[SqlValue::Text(host_id.to_string())],
        )?
        .and_then(|r| r.get("tailscale_ip").cloned())
        .unwrap_or(Value::Null);

        if let Some(pid) = peer_id_clean.as_deref() {
            c.execute(
                "INSERT INTO members (
                    peer_id, host_id, agent_id, display_name,
                    role, skills, capacity, active, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, '[]', 1, 1, ?6)
                ON CONFLICT(peer_id) DO UPDATE SET
                    host_id = excluded.host_id,
                    agent_id = excluded.agent_id,
                    display_name = excluded.display_name,
                    role = excluded.role,
                    active = 1",
                rusqlite::params![pid, host_id, pid, effective_name, effective_role, now],
            )?;
        }

        Ok(json!({
            "ok": true,
            "host_id": host_id,
            "display_name": effective_name,
            "tailscale_ip": effective_tailscale_ip,
            "token": raw_token,
            "status": "active",
            "enrolled_at": now,
        }))
    })
}

pub fn unregister_device(
    conn: &Connection,
    host_id: &str,
    purge: bool,
) -> Result<Value, DbError> {
    let host_id = host_id.trim();
    if host_id.is_empty() {
        return Err(DbError::Validation("host_id is required.".to_string()));
    }

    with_transaction(conn, |c| {
        if query_one_map(
            c,
            "SELECT 1 AS x FROM devices WHERE host_id = ?1",
            &[SqlValue::Text(host_id.to_string())],
        )?
        .is_none()
        {
            return Err(DbError::NotFound(format!("Device not found: {host_id}")));
        }

        c.execute(
            "UPDATE devices SET token_hash = '', status = 'revoked' WHERE host_id = ?1",
            rusqlite::params![host_id],
        )?;
        c.execute(
            "UPDATE members SET active = 0 WHERE host_id = ?1",
            rusqlite::params![host_id],
        )?;

        let mut purged = false;
        if purge {
            c.execute(
                "UPDATE tasks
                 SET assignee_id = NULL
                 WHERE assignee_id IN (SELECT peer_id FROM members WHERE host_id = ?1)",
                rusqlite::params![host_id],
            )?;
            c.execute(
                "UPDATE tasks
                 SET verifier_id = NULL
                 WHERE verifier_id IN (SELECT peer_id FROM members WHERE host_id = ?1)",
                rusqlite::params![host_id],
            )?;
            c.execute(
                "UPDATE areas SET owner_host_id = NULL WHERE owner_host_id = ?1",
                rusqlite::params![host_id],
            )?;

            let _ = with_transaction(c, |sc| {
                sc.execute(
                    "DELETE FROM members WHERE host_id = ?1",
                    rusqlite::params![host_id],
                )?;
                Ok(())
            });

            match with_transaction(c, |sc| {
                sc.execute(
                    "DELETE FROM devices WHERE host_id = ?1",
                    rusqlite::params![host_id],
                )?;
                Ok(())
            }) {
                Ok(()) => {
                    purged = true;
                }
                Err(DbError::Sqlite(_)) => {
                    // Preserve device row as revoked if a non-nullable FK (e.g. evidence.reporter_host_id) references it.
                    purged = false;
                }
                Err(other) => return Err(other),
            }
        }

        Ok(json!({
            "ok": true,
            "host_id": host_id,
            "purged": purged,
            "status": if purged { "deleted" } else { "revoked" },
        }))
    })
}

pub fn get_overview(
    conn: &Connection,
    project_id: Option<&str>,
    milestone_id: Option<&str>,
) -> Result<Value, DbError> {
    let projects = list_projects(conn, false)?;
    let milestones = list_milestones(conn, project_id)?;
    let tasks = list_tasks(conn, project_id, milestone_id, None, None)?;
    let areas = list_areas(conn, project_id)?;
    let inbox = list_inbox(conn, project_id)?;
    let devices = list_devices(conn)?;

    let total_tasks = tasks.len();
    let done_tasks = tasks
        .iter()
        .filter(|t| t.get("status").and_then(|v| v.as_str()) == Some("done"))
        .count();
    let blocked_tasks = tasks
        .iter()
        .filter(|t| t.get("status").and_then(|v| v.as_str()) == Some("blocked"))
        .count();
    let active_tasks = tasks
        .iter()
        .filter(|t| {
            t.get("status")
                .and_then(|v| v.as_str())
                .map(|s| ACTIVE_TASK_STATUSES.contains(&s))
                .unwrap_or(false)
        })
        .count();
    let verified_tasks = tasks
        .iter()
        .filter(|t| t.get("status").and_then(|v| v.as_str()) == Some("verified"))
        .count();
    let pct = round_pct(done_tasks, total_tasks);

    let mut status_counts: BTreeMap<String, usize> = BTreeMap::new();
    for t in &tasks {
        if let Some(st) = t.get("status").and_then(|v| v.as_str()) {
            *status_counts.entry(st.to_string()).or_insert(0) += 1;
        }
    }

    let at_risk_milestones = milestones
        .iter()
        .filter(|m| m.get("status").and_then(|v| v.as_str()) == Some("at_risk"))
        .count();
    let drift_areas = areas
        .iter()
        .filter(|a| {
            a.get("branch_state").and_then(|v| v.as_str()) == Some("drift_warn")
                || a.get("area_violation").and_then(|v| v.as_i64()).unwrap_or(0) != 0
        })
        .count();
    let unapproved_areas = areas
        .iter()
        .filter(|a| a.get("approved_by").map(|v| v.is_null()).unwrap_or(true))
        .count();

    let inbox_counts = json!({
        "total": inbox.len(),
        "area_approval": inbox.iter().filter(|i| i.get("kind").and_then(|v| v.as_str()) == Some("area_approval")).count(),
        "thread": inbox.iter().filter(|i| i.get("kind").and_then(|v| v.as_str()) == Some("thread")).count(),
        "blocked_task": inbox.iter().filter(|i| i.get("kind").and_then(|v| v.as_str()) == Some("blocked_task")).count(),
        "merge_pr": inbox.iter().filter(|i| i.get("kind").and_then(|v| v.as_str()) == Some("merge_pr")).count(),
    });

    let online_devices = devices
        .iter()
        .filter(|d| d.get("status").and_then(|v| v.as_str()) == Some("active"))
        .count();

    let kpi = json!({
        "total_tasks": total_tasks,
        "done_tasks": done_tasks,
        "done": done_tasks,
        "total": total_tasks,
        "pct": pct,
        "at_risk_milestones": at_risk_milestones,
        "at_risk": at_risk_milestones,
        "inbox_count": inbox.len(),
        "drift_areas": drift_areas,
        "drift_count": drift_areas,
        "blocked_tasks": blocked_tasks,
        "active_tasks": active_tasks,
        "verified_tasks": verified_tasks,
        "unapproved_areas": unapproved_areas,
        "online_devices": online_devices,
        "total_devices": devices.len(),
    });

    let ms_summary: Vec<Value> = milestones
        .iter()
        .map(|m| {
            json!({
                "milestone_id": m.get("milestone_id").cloned().unwrap_or(Value::Null),
                "project_id": m.get("project_id").cloned().unwrap_or(Value::Null),
                "title": m.get("title").cloned().unwrap_or(Value::Null),
                "status": m.get("status").cloned().unwrap_or(Value::Null),
                "start_at": m.get("start_at").cloned().unwrap_or(Value::Null),
                "due_at": m.get("due_at").cloned().unwrap_or(Value::Null),
                "sort_order": m.get("sort_order").and_then(|v| v.as_i64()).unwrap_or(0),
                "pct": m.get("pct").cloned().unwrap_or(json!(0)),
                "done_count": m.get("done_count").cloned().unwrap_or(json!(0)),
                "total_count": m.get("total_count").cloned().unwrap_or(json!(0)),
            })
        })
        .collect();

    let telemetry = get_telemetry_summary(conn, project_id)?;
    let external_waiting_threads = if let Some(pid) = project_id.filter(|s| !s.is_empty()) {
        conn.query_row(
            "SELECT COUNT(*) FROM threads WHERE status NOT IN ('resolved', 'deferred') AND waiting_on = 'external' AND project_id = ?",
            rusqlite::params![pid],
            |r| r.get::<_, i64>(0),
        )?
    } else {
        conn.query_row(
            "SELECT COUNT(*) FROM threads WHERE status NOT IN ('resolved', 'deferred') AND waiting_on = 'external'",
            [],
            |r| r.get::<_, i64>(0),
        )?
    };

    Ok(json!({
        "filters": {
            "project_id": project_id,
            "milestone_id": milestone_id,
        },
        "kpi": kpi,
        "telemetry": telemetry,
        "inbox_counts": inbox_counts,
        "counts": {
            "external_waiting_threads": external_waiting_threads,
        },
        "task_counts_by_status": status_counts,
        "projects": projects,
        "milestones": ms_summary,
    }))
}

// ---------------------------------------------------------------------------
// Access control: app settings, one-time pairing codes, paired credentials
// ---------------------------------------------------------------------------

/// Default pairing-code lifetime (10 minutes).
pub const PAIRING_CODE_DEFAULT_TTL_SEC: i64 = 600;
/// Minimum pairing-code lifetime.
pub const PAIRING_CODE_MIN_TTL_SEC: i64 = 60;
/// Maximum pairing-code lifetime.
pub const PAIRING_CODE_MAX_TTL_SEC: i64 = 3600;

const SETTING_REQUIRE_SIGN_IN: &str = "require_sign_in";

/// Read the persisted `require_sign_in` policy flag (defaults to `false`).
pub fn get_require_sign_in(conn: &Connection) -> Result<bool, DbError> {
    use rusqlite::OptionalExtension;
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            rusqlite::params![SETTING_REQUIRE_SIGN_IN],
            |r| r.get(0),
        )
        .optional()?;
    Ok(matches!(raw.as_deref(), Some("1" | "true")))
}

/// Persist the `require_sign_in` policy flag.
pub fn set_require_sign_in(conn: &Connection, enabled: bool) -> Result<(), DbError> {
    conn.execute(
        "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        rusqlite::params![
            SETTING_REQUIRE_SIGN_IN,
            if enabled { "1" } else { "0" },
            now_ms()
        ],
    )?;
    Ok(())
}

/// Clamp a requested pairing TTL: non-positive -> 600s default, otherwise `60..=3600`.
pub fn clamp_pairing_ttl_sec(ttl_sec: i64) -> i64 {
    if ttl_sec <= 0 {
        PAIRING_CODE_DEFAULT_TTL_SEC
    } else {
        ttl_sec.clamp(PAIRING_CODE_MIN_TTL_SEC, PAIRING_CODE_MAX_TTL_SEC)
    }
}

/// Store a one-time pairing code (SHA-256 `code_hash` only; never the plaintext code).
pub fn create_pairing_code(
    conn: &Connection,
    code_hash: &str,
    created_by_cred_id: Option<&str>,
    label_hint: &str,
    ttl_sec: i64,
) -> Result<Value, DbError> {
    let code_hash = code_hash.trim();
    if code_hash.is_empty() {
        return Err(DbError::Validation("code_hash is required.".to_string()));
    }
    let ttl = clamp_pairing_ttl_sec(ttl_sec);
    let created_at = now_ms();
    let expires_at = created_at + ttl * 1000;
    let label: String = label_hint.trim().chars().take(80).collect();
    conn.execute(
        "INSERT INTO pairing_codes (
            code_hash, created_by_cred_id, label_hint, created_at, expires_at
         ) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![code_hash, created_by_cred_id, label, created_at, expires_at],
    )?;
    Ok(json!({
        "code_hash": code_hash,
        "created_by_cred_id": created_by_cred_id,
        "label_hint": label,
        "created_at": created_at,
        "expires_at": expires_at,
        "ttl_sec": ttl,
    }))
}

/// Read-only view of a pairing code row (used to evaluate the access-invariant kernel).
pub fn get_pairing_code(conn: &Connection, code_hash: &str) -> Result<Option<Value>, DbError> {
    use rusqlite::OptionalExtension;
    let row = conn
        .query_row(
            "SELECT created_by_cred_id, label_hint, created_at, expires_at, consumed_at, revoked_at
             FROM pairing_codes WHERE code_hash = ?1",
            rusqlite::params![code_hash],
            |r| {
                Ok(json!({
                    "created_by_cred_id": r.get::<_, Option<String>>(0)?,
                    "label_hint": r.get::<_, String>(1)?,
                    "created_at": r.get::<_, i64>(2)?,
                    "expires_at": r.get::<_, i64>(3)?,
                    "consumed_at": r.get::<_, Option<i64>>(4)?,
                    "revoked_at": r.get::<_, Option<i64>>(5)?,
                }))
            },
        )
        .optional()?;
    Ok(row)
}

/// Atomically consume a pairing code (single `UPDATE ... WHERE` guard).
///
/// Returns `None` if the code is unknown, already consumed, revoked, or expired.
pub fn consume_pairing_code(
    conn: &Connection,
    code_hash: &str,
    now_ms: i64,
) -> Result<Option<Value>, DbError> {
    let changed = conn.execute(
        "UPDATE pairing_codes SET consumed_at = ?2
         WHERE code_hash = ?1 AND consumed_at IS NULL AND revoked_at IS NULL AND expires_at > ?2",
        rusqlite::params![code_hash, now_ms],
    )?;
    if changed == 0 {
        return Ok(None);
    }
    Ok(get_pairing_code(conn, code_hash)?)
}

/// Revoke all outstanding (unconsumed) pairing codes; returns the number revoked.
pub fn revoke_pending_pairing_codes(conn: &Connection, now_ms: i64) -> Result<usize, DbError> {
    Ok(conn.execute(
        "UPDATE pairing_codes SET revoked_at = ?1
         WHERE consumed_at IS NULL AND revoked_at IS NULL",
        rusqlite::params![now_ms],
    )?)
}

fn access_credential_row(r: &Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "cred_id": r.get::<_, String>(0)?,
        "kind": r.get::<_, String>(1)?,
        "label": r.get::<_, String>(2)?,
        "origin": r.get::<_, String>(3)?,
        "dpop_jkt": r.get::<_, Option<String>>(4)?,
        "secure_only": r.get::<_, i64>(5)? != 0,
        "created_at": r.get::<_, i64>(6)?,
        "last_used_at": r.get::<_, Option<i64>>(7)?,
        "expires_at": r.get::<_, Option<i64>>(8)?,
        "revoked_at": r.get::<_, Option<i64>>(9)?,
    }))
}

const ACCESS_CREDENTIAL_COLS: &str = "cred_id, kind, label, origin, dpop_jkt, secure_only, \
     created_at, last_used_at, expires_at, revoked_at";

/// Insert a paired credential (only the SHA-256 `secret_hash` is stored).
#[allow(clippy::too_many_arguments)]
pub fn insert_access_credential(
    conn: &Connection,
    cred_id: &str,
    kind: &str,
    label: &str,
    origin: &str,
    secret_hash: &str,
    dpop_jkt: Option<&str>,
    secure_only: bool,
    expires_at: Option<i64>,
) -> Result<Value, DbError> {
    if cred_id.trim().is_empty() || secret_hash.trim().is_empty() {
        return Err(DbError::Validation(
            "cred_id and secret_hash are required.".to_string(),
        ));
    }
    if kind.trim().is_empty() {
        return Err(DbError::Validation("kind is required.".to_string()));
    }
    let label: String = label.trim().chars().take(80).collect();
    let origin: String = origin.trim().chars().take(200).collect();
    let created_at = now_ms();
    conn.execute(
        "INSERT INTO access_credentials (
            cred_id, kind, label, origin, secret_hash, dpop_jkt, secure_only,
            created_at, expires_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        rusqlite::params![
            cred_id,
            kind,
            label,
            origin,
            secret_hash,
            dpop_jkt,
            i64::from(secure_only),
            created_at,
            expires_at
        ],
    )?;
    Ok(json!({
        "cred_id": cred_id,
        "kind": kind,
        "label": label,
        "origin": origin,
        "dpop_jkt": dpop_jkt,
        "secure_only": secure_only,
        "created_at": created_at,
        "last_used_at": Value::Null,
        "expires_at": expires_at,
        "revoked_at": Value::Null,
    }))
}

/// Look up a credential (including revoked/expired rows) by `secret_hash`.
pub fn lookup_access_credential_by_secret_hash(
    conn: &Connection,
    secret_hash: &str,
) -> Result<Option<Value>, DbError> {
    use rusqlite::OptionalExtension;
    let sql = format!(
        "SELECT {ACCESS_CREDENTIAL_COLS} FROM access_credentials WHERE secret_hash = ?1"
    );
    Ok(conn
        .query_row(&sql, rusqlite::params![secret_hash], access_credential_row)
        .optional()?)
}

/// Record `last_used_at` for a credential.
pub fn touch_access_credential(
    conn: &Connection,
    cred_id: &str,
    now_ms: i64,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE access_credentials SET last_used_at = ?2 WHERE cred_id = ?1",
        rusqlite::params![cred_id, now_ms],
    )?;
    Ok(())
}

/// List all credentials (newest first), never exposing `secret_hash`.
pub fn list_access_credentials(conn: &Connection) -> Result<Vec<Value>, DbError> {
    let sql = format!(
        "SELECT {ACCESS_CREDENTIAL_COLS} FROM access_credentials ORDER BY created_at DESC, cred_id DESC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map([], access_credential_row)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Revoke a credential immediately. Returns `true` iff an active credential was revoked.
pub fn revoke_access_credential(
    conn: &Connection,
    cred_id: &str,
    now_ms: i64,
) -> Result<bool, DbError> {
    let changed = conn.execute(
        "UPDATE access_credentials SET revoked_at = ?2
         WHERE cred_id = ?1 AND revoked_at IS NULL",
        rusqlite::params![cred_id, now_ms],
    )?;
    Ok(changed > 0)
}

// ---------------------------------------------------------------------------
// MCP Gateway Registry (BB-10): connections, encrypted secrets, 3-tier ACL rules
// ---------------------------------------------------------------------------

const MCP_CONNECTION_COLS: &str =
    "conn_id, name, endpoint_url, transport, auth_kind, secret_ciphertext, secret_nonce, enabled, created_at, updated_at";
const MCP_ACL_RULE_COLS: &str = "rule_id, conn_id, project_id, scope_id, allow_tools_json, deny_tools_json, require_approval_tools_json, created_at, updated_at";

/// Decode an `mcp_connections` row into its PUBLIC JSON shape.
///
/// NEVER includes `secret_ciphertext` / `secret_nonce`; callers only learn
/// whether a secret is stored via the boolean `has_secret` field.
fn mcp_connection_public_row(row: &Map<String, Value>) -> Value {
    let has_secret = row
        .get("secret_ciphertext")
        .and_then(Value::as_str)
        .map(|s| !s.is_empty())
        .unwrap_or(false)
        && row
            .get("secret_nonce")
            .and_then(Value::as_str)
            .map(|s| !s.is_empty())
            .unwrap_or(false);
    json!({
        "conn_id": map_str(row, "conn_id").unwrap_or(""),
        "name": map_str(row, "name").unwrap_or(""),
        "endpoint_url": map_str(row, "endpoint_url").unwrap_or(""),
        "transport": map_str(row, "transport").unwrap_or("streamable_http"),
        "auth_kind": map_str(row, "auth_kind").unwrap_or("none"),
        "enabled": map_i64(row, "enabled").unwrap_or(0) != 0,
        "has_secret": has_secret,
        "created_at": map_i64(row, "created_at").unwrap_or(0),
        "updated_at": map_i64(row, "updated_at").unwrap_or(0),
    })
}

/// Decode an `mcp_acl_rules` row, replacing the `*_json` columns with decoded arrays.
fn mcp_acl_rule_public_row(row: &Map<String, Value>) -> Value {
    json!({
        "rule_id": map_str(row, "rule_id").unwrap_or(""),
        "conn_id": map_str(row, "conn_id").unwrap_or(""),
        "project_id": map_str(row, "project_id").unwrap_or("*"),
        "scope_id": map_str(row, "scope_id").unwrap_or("*"),
        "allow_tools": parse_json_str(row.get("allow_tools_json"), json!(["*"])),
        "deny_tools": parse_json_str(row.get("deny_tools_json"), json!([])),
        "require_approval_tools": parse_json_str(row.get("require_approval_tools_json"), json!([])),
        "created_at": map_i64(row, "created_at").unwrap_or(0),
        "updated_at": map_i64(row, "updated_at").unwrap_or(0),
    })
}

/// Validate an optional JSON array of tool-name entries against a default.
fn validate_mcp_tool_list(
    obj: &Map<String, Value>,
    key: &str,
    default: Vec<&str>,
) -> Result<Vec<String>, DbError> {
    match obj.get(key) {
        None | Some(Value::Null) => {
            Ok(default.into_iter().map(str::to_string).collect())
        }
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                let Some(s) = item.as_str() else {
                    return Err(DbError::Validation(format!(
                        "{key}[{i}] must be a string."
                    )));
                };
                let trimmed = s.trim();
                if trimmed.is_empty() || trimmed.len() > 128 {
                    return Err(DbError::Validation(format!(
                        "{key}[{i}] must be 1..=128 characters."
                    )));
                }
                if !trimmed.bytes().all(|b| b.is_ascii_graphic()) {
                    return Err(DbError::Validation(format!(
                        "{key}[{i}] contains disallowed characters."
                    )));
                }
                out.push(trimmed.to_string());
            }
            Ok(out)
        }
        Some(_) => Err(DbError::Validation(format!(
            "{key} must be a JSON array of tool names."
        ))),
    }
}

/// Validate an ACL scope column: either the `"*"` wildcard or an ASCII id.
fn validate_mcp_scope(obj: &Map<String, Value>, key: &str) -> Result<String, DbError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok("*".to_string()),
        Some(Value::String(s)) => {
            let raw = s.trim();
            if raw == "*" {
                return Ok("*".to_string());
            }
            if raw.len() <= 64 && is_valid_id_segment(raw) {
                Ok(raw.to_string())
            } else {
                Err(DbError::Validation(format!(
                    "{key} must be '*' or an ASCII [A-Za-z0-9._-] identifier."
                )))
            }
        }
        Some(_) => Err(DbError::Validation(format!(
            "{key} must be a string."
        ))),
    }
}

fn get_mcp_connection_row(
    conn: &Connection,
    conn_id: &str,
) -> Result<Option<Map<String, Value>>, DbError> {
    query_one_map(
        conn,
        &format!("SELECT {MCP_CONNECTION_COLS} FROM mcp_connections WHERE conn_id = ?1"),
        &[SqlValue::Text(conn_id.to_string())],
    )
}

/// Insert or update a central MCP gateway connection.
///
/// Secrets are accepted ONLY as pre-encrypted material (`secret_ciphertext` +
/// `secret_nonce`, produced by the server-side `GatewayKey`) — plaintext
/// secrets must never reach this layer. Omitting both fields keeps an existing
/// stored secret; pass `"clear_secret": true` to remove it. `auth_kind ==
/// "bearer"` requires a resulting (kept or newly set) secret.
///
/// Returns the PUBLIC connection row (no secret material, only `has_secret`).
pub fn upsert_mcp_connection(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;

    let conn_id = data_str_trimmed(obj, "conn_id");
    if !is_valid_id_segment(&conn_id) || conn_id.len() > 128 {
        return Err(DbError::Validation(
            "conn_id must be 1..=128 ASCII [A-Za-z0-9._-] characters.".to_string(),
        ));
    }
    let name = data_str_trimmed(obj, "name");
    if name.is_empty() || name.len() > 120 {
        return Err(DbError::Validation(
            "name must be 1..=120 characters.".to_string(),
        ));
    }
    let endpoint_url = data_str_trimmed(obj, "endpoint_url");
    if endpoint_url.is_empty()
        || endpoint_url.len() > 2048
        || !(endpoint_url.starts_with("http://") || endpoint_url.starts_with("https://"))
    {
        return Err(DbError::Validation(
            "endpoint_url must be an http(s) URL (<= 2048 chars).".to_string(),
        ));
    }

    let transport = match obj.get("transport") {
        None | Some(Value::Null) => "streamable_http".to_string(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(_) => {
            return Err(DbError::Validation("transport must be a string.".to_string()))
        }
    };
    if !VALID_MCP_TRANSPORTS.contains(&transport.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid transport: {transport} (expected {}).",
            VALID_MCP_TRANSPORTS.join("|")
        )));
    }

    let auth_kind = match obj.get("auth_kind") {
        None | Some(Value::Null) => "none".to_string(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(_) => {
            return Err(DbError::Validation(
                "auth_kind must be a string.".to_string(),
            ))
        }
    };
    if !VALID_MCP_AUTH_KINDS.contains(&auth_kind.as_str()) {
        return Err(DbError::Validation(format!(
            "Invalid auth_kind: {auth_kind} (expected {}).",
            VALID_MCP_AUTH_KINDS.join("|")
        )));
    }

    let enabled = match obj.get("enabled") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return Err(DbError::Validation("enabled must be a boolean.".to_string()))
        }
    };

    let secret_ciphertext = data_opt_str(obj, "secret_ciphertext").filter(|s| !s.is_empty());
    let secret_nonce = data_opt_str(obj, "secret_nonce").filter(|s| !s.is_empty());
    let clear_secret = matches!(obj.get("clear_secret"), Some(Value::Bool(true)));
    match (&secret_ciphertext, &secret_nonce) {
        (Some(_), None) | (None, Some(_)) => {
            return Err(DbError::Validation(
                "secret_ciphertext and secret_nonce must be provided together.".to_string(),
            ))
        }
        _ => {}
    }

    let existing = get_mcp_connection_row(conn, &conn_id)?;
    if existing.is_none() {
        let dupe = query_one_map(
            conn,
            "SELECT conn_id FROM mcp_connections WHERE name = ?1",
            &[SqlValue::Text(name.clone())],
        )?;
        if let Some(row) = dupe {
            return Err(DbError::Conflict(format!(
                "Connection name '{}' is already used by {}.",
                name,
                map_str(&row, "conn_id").unwrap_or("?")
            )));
        }
    }

    let ts = now_ms();
    let stored_ct: Option<String>;
    let stored_nonce: Option<String>;
    match (&secret_ciphertext, &secret_nonce) {
        (Some(ct), Some(nn)) => {
            stored_ct = Some(ct.clone());
            stored_nonce = Some(nn.clone());
        }
        _ if clear_secret => {
            stored_ct = None;
            stored_nonce = None;
        }
        _ => {
            stored_ct = existing
                .as_ref()
                .and_then(|row| map_str(row, "secret_ciphertext").map(String::from))
                .filter(|s| !s.is_empty());
            stored_nonce = existing
                .as_ref()
                .and_then(|row| map_str(row, "secret_nonce").map(String::from))
                .filter(|s| !s.is_empty());
        }
    }
    if auth_kind == "bearer" && stored_ct.is_none() {
        return Err(DbError::Validation(
            "auth_kind 'bearer' requires an encrypted secret (secret_ciphertext + secret_nonce)."
                .to_string(),
        ));
    }

    with_transaction(conn, |c| {
        if existing.is_some() {
            c.execute(
                "UPDATE mcp_connections SET name = ?2, endpoint_url = ?3, transport = ?4,
                 auth_kind = ?5, secret_ciphertext = ?6, secret_nonce = ?7, enabled = ?8,
                 updated_at = ?9 WHERE conn_id = ?1",
                rusqlite::params![
                    conn_id, name, endpoint_url, transport, auth_kind,
                    stored_ct, stored_nonce, enabled as i64, ts,
                ],
            )?;
        } else {
            c.execute(
                "INSERT INTO mcp_connections (
                    conn_id, name, endpoint_url, transport, auth_kind,
                    secret_ciphertext, secret_nonce, enabled, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                rusqlite::params![
                    conn_id, name, endpoint_url, transport, auth_kind,
                    stored_ct, stored_nonce, enabled as i64, ts,
                ],
            )?;
        }
        Ok(())
    })?;

    let row = get_mcp_connection_row(conn, &conn_id)?
        .ok_or_else(|| DbError::Conflict(format!("MCP connection disappeared: {conn_id}")))?;
    Ok(mcp_connection_public_row(&row))
}

/// List all MCP gateway connections in their PUBLIC shape.
///
/// NEVER returns `secret_ciphertext` / `secret_nonce` — only the boolean
/// `has_secret` marker so UIs can show that a secret exists without ever
/// touching the encrypted material itself.
pub fn list_mcp_connections(conn: &Connection) -> Result<Vec<Value>, DbError> {
    let rows = query_maps(
        conn,
        &format!(
            "SELECT {MCP_CONNECTION_COLS} FROM mcp_connections ORDER BY created_at ASC, name ASC"
        ),
        &[],
    )?;
    Ok(rows.iter().map(mcp_connection_public_row).collect())
}

/// Fetch a single connection in its PUBLIC shape (no secret material).
pub fn get_mcp_connection(conn: &Connection, conn_id: &str) -> Result<Option<Value>, DbError> {
    Ok(get_mcp_connection_row(conn, conn_id)?.as_ref().map(mcp_connection_public_row))
}

/// Fetch a single connection INCLUDING `secret_ciphertext` + `secret_nonce`.
///
/// INTERNAL: for the gateway's decrypt-before-forward path only. Never expose
/// this shape over HTTP/MCP responses.
pub fn get_mcp_connection_raw(conn: &Connection, conn_id: &str) -> Result<Option<Value>, DbError> {
    Ok(get_mcp_connection_row(conn, conn_id)?
        .map(|row| Value::Object(row.clone())))
}

/// Resolve a connection id: explicit `conn_id` first, then unique `name`.
pub fn find_mcp_connection_id(
    conn: &Connection,
    conn_id: Option<&str>,
    name: &str,
) -> Result<Option<String>, DbError> {
    if let Some(cid) = conn_id.map(str::trim).filter(|s| !s.is_empty()) {
        let row = get_mcp_connection_row(conn, cid)?;
        if row.is_some() {
            return Ok(Some(cid.to_string()));
        }
    }
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    let row = query_one_map(
        conn,
        "SELECT conn_id FROM mcp_connections WHERE name = ?1",
        &[SqlValue::Text(name.to_string())],
    )?;
    Ok(row.and_then(|m| map_str(&m, "conn_id").map(String::from)))
}

/// Delete a connection together with all of its ACL rules.
pub fn delete_mcp_connection(conn: &Connection, conn_id: &str) -> Result<Value, DbError> {
    let deleted = with_transaction(conn, |c| {
        c.execute(
            "DELETE FROM mcp_acl_rules WHERE conn_id = ?1",
            rusqlite::params![conn_id],
        )?;
        let n = c.execute(
            "DELETE FROM mcp_connections WHERE conn_id = ?1",
            rusqlite::params![conn_id],
        )?;
        Ok(n)
    })?;
    if deleted == 0 {
        return Err(DbError::NotFound(format!("MCP connection not found: {conn_id}")));
    }
    Ok(json!({ "deleted": true, "conn_id": conn_id }))
}

fn get_mcp_acl_rule_row(
    conn: &Connection,
    rule_id: &str,
) -> Result<Option<Map<String, Value>>, DbError> {
    query_one_map(
        conn,
        &format!("SELECT {MCP_ACL_RULE_COLS} FROM mcp_acl_rules WHERE rule_id = ?1"),
        &[SqlValue::Text(rule_id.to_string())],
    )
}

/// Insert or update a 3-tier ACL rule for a connection.
///
/// Tiers: `(project_id, scope_id)` exact > `(project_id, "*")` >
/// `("*", "*")`. `allow_tools` / `deny_tools` / `require_approval_tools`
/// are arrays of tool names supporting the `"*"` and `"prefix*"` wildcards.
pub fn upsert_mcp_acl_rule(conn: &Connection, data: &Value) -> Result<Value, DbError> {
    let obj = data_obj(data)?;

    let rule_id = data_str_trimmed(obj, "rule_id");
    let rule_id = if rule_id.is_empty() {
        new_id("MCPA-")
    } else {
        if !is_valid_id_segment(&rule_id) || rule_id.len() > 128 {
            return Err(DbError::Validation(
                "rule_id must be 1..=128 ASCII [A-Za-z0-9._-] characters.".to_string(),
            ));
        }
        rule_id
    };

    let conn_id = data_str_trimmed(obj, "conn_id");
    if !is_valid_id_segment(&conn_id) || conn_id.len() > 128 {
        return Err(DbError::Validation(
            "conn_id must be 1..=128 ASCII [A-Za-z0-9._-] characters.".to_string(),
        ));
    }
    if get_mcp_connection_row(conn, &conn_id)?.is_none() {
        return Err(DbError::Validation(format!(
            "Unknown conn_id: {conn_id}"
        )));
    }

    let project_id = validate_mcp_scope(obj, "project_id")?;
    let scope_id = validate_mcp_scope(obj, "scope_id")?;
    let allow_tools = validate_mcp_tool_list(obj, "allow_tools", vec!["*"])?;
    let deny_tools = validate_mcp_tool_list(obj, "deny_tools", vec![])?;
    let require_approval_tools =
        validate_mcp_tool_list(obj, "require_approval_tools", vec![])?;

    let allow_json = serde_json::to_string(&allow_tools)
        .map_err(|e| DbError::Validation(format!("allow_tools encode failed: {e}")))?;
    let deny_json = serde_json::to_string(&deny_tools)
        .map_err(|e| DbError::Validation(format!("deny_tools encode failed: {e}")))?;
    let approval_json = serde_json::to_string(&require_approval_tools)
        .map_err(|e| DbError::Validation(format!("require_approval_tools encode failed: {e}")))?;

    let ts = now_ms();
    let exists = get_mcp_acl_rule_row(conn, &rule_id)?.is_some();
    with_transaction(conn, |c| {
        if exists {
            c.execute(
                "UPDATE mcp_acl_rules SET conn_id = ?2, project_id = ?3, scope_id = ?4,
                 allow_tools_json = ?5, deny_tools_json = ?6, require_approval_tools_json = ?7,
                 updated_at = ?8 WHERE rule_id = ?1",
                rusqlite::params![
                    rule_id, conn_id, project_id, scope_id,
                    allow_json, deny_json, approval_json, ts,
                ],
            )?;
        } else {
            c.execute(
                "INSERT INTO mcp_acl_rules (
                    rule_id, conn_id, project_id, scope_id, allow_tools_json,
                    deny_tools_json, require_approval_tools_json, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                rusqlite::params![
                    rule_id, conn_id, project_id, scope_id,
                    allow_json, deny_json, approval_json, ts,
                ],
            )?;
        }
        Ok(())
    })?;

    let row = get_mcp_acl_rule_row(conn, &rule_id)?
        .ok_or_else(|| DbError::Conflict(format!("MCP ACL rule disappeared: {rule_id}")))?;
    Ok(mcp_acl_rule_public_row(&row))
}

/// List ACL rules, optionally scoped to a single connection.
pub fn list_mcp_acl_rules(
    conn: &Connection,
    conn_id: Option<&str>,
) -> Result<Vec<Value>, DbError> {
    let (sql, params): (String, Vec<SqlValue>) = match conn_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(cid) => (
            format!(
                "SELECT {MCP_ACL_RULE_COLS} FROM mcp_acl_rules WHERE conn_id = ?1 ORDER BY created_at ASC, rule_id ASC"
            ),
            vec![SqlValue::Text(cid.to_string())],
        ),
        None => (
            format!(
                "SELECT {MCP_ACL_RULE_COLS} FROM mcp_acl_rules ORDER BY created_at ASC, rule_id ASC"
            ),
            vec![],
        ),
    };
    let rows = query_maps(conn, &sql, &params)?;
    Ok(rows.iter().map(mcp_acl_rule_public_row).collect())
}

/// Delete an ACL rule by id.
pub fn delete_mcp_acl_rule(conn: &Connection, rule_id: &str) -> Result<Value, DbError> {
    let deleted = conn.execute(
        "DELETE FROM mcp_acl_rules WHERE rule_id = ?1",
        rusqlite::params![rule_id],
    )?;
    if deleted == 0 {
        return Err(DbError::NotFound(format!("MCP ACL rule not found: {rule_id}")));
    }
    Ok(json!({ "deleted": true, "rule_id": rule_id }))
}

#[cfg(test)]
mod onboarding_tests {
    use super::*;
    use std::path::Path;

    fn setup_db() -> Connection {
        let conn = connect(Path::new(":memory:")).expect("connect in-memory");
        init_db(&conn).expect("init_db");
        conn
    }

    #[test]
    fn test_is_safe_git_branch_ref_accepts_expected_and_rejects_unsafe_refs() {
        for branch in [
            "main",
            "HEAD",
            "area/docs",
            "area/backend",
            "feat/x",
            "release-1.2.3",
            "user_name/feature",
        ] {
            assert!(is_safe_git_branch_ref(branch), "expected valid ref: {branch}");
        }

        let too_long = "a".repeat(256);
        for branch in [
            "",
            "-output=/tmp/pwned",
            "--output=/tmp/pwned",
            "/main",
            ".main",
            "main/",
            "main.",
            "main.lock",
            "main..next",
            "main//next",
            "main@{next",
            "main\\next",
            "main next",
            "main\tnext",
            "main\nnext",
            "main\x1fnext",
            "main\x7fnext",
            "main~next",
            "main^next",
            "main:next",
            "main?next",
            "main*next",
            "main[next",
            "main@next",
            "메인",
            too_long.as_str(),
        ] {
            assert!(!is_safe_git_branch_ref(branch), "expected unsafe ref: {branch:?}");
        }
    }

    #[test]
    fn test_create_area_rejects_git_option_injection_branch() {
        let conn = setup_db();
        conn.execute(
            "INSERT INTO projects (project_id, repo, created_at) VALUES ('P-SEC', 'acme/sec', 1000)",
            [],
        )
        .unwrap();

        let err = create_area(
            &conn,
            &json!({
                "project_id": "P-SEC",
                "name": "evil",
                "scope_globs": ["src/**"],
                "branch": "--output=/tmp/pwned"
            }),
        )
        .unwrap_err();
        assert!(matches!(err, DbError::Validation(_)));
        assert!(err.to_string().contains("branch"), "{err}");

        for branch in ["main", "area/docs", "area/backend", "feat/x"] {
            let created = create_area(
                &conn,
                &json!({
                    "project_id": "P-SEC",
                    "name": format!("ok-{}", branch.replace('/', "-")),
                    "scope_globs": [format!("src/{}/**", branch.replace('/', "-"))],
                    "branch": branch
                }),
            )
            .unwrap_or_else(|e| panic!("expected branch {branch} to be accepted: {e}"));
            assert_eq!(created["branch"], branch);
        }
    }

    #[test]
    fn test_create_and_validate_enrollment_code() {
        let conn = setup_db();

        // Empty os defaults to macos, tiny ttl is clamped to >= 60_000 ms
        let created = create_enrollment_code(
            &conn,
            "",
            "Mac Studio M2",
            "https://teamd.tailnet.ts.net",
            1_000,
        )
        .expect("create_enrollment_code");

        let raw_code = created["code"].as_str().expect("code string");
        assert!(raw_code.starts_with("enr_"));
        assert_eq!(created["os"], "macos");
        assert_eq!(created["display_name"], "Mac Studio M2");
        assert_eq!(created["teamd_url"], "https://teamd.tailnet.ts.net");
        let created_at = created["created_at"].as_i64().unwrap();
        let expires_at = created["expires_at"].as_i64().unwrap();
        assert_eq!(expires_at - created_at, 60_000);

        // Only the SHA-256 hash is persisted, never the raw code
        let stored_hash: String = conn
            .query_row(
                "SELECT code_hash FROM enrollment_codes WHERE code_hash = ?1",
                rusqlite::params![hash_token(raw_code)],
                |r| r.get(0),
            )
            .expect("hash stored");
        assert_eq!(stored_hash, hash_token(raw_code));
        assert_ne!(stored_hash, raw_code);

        // Non-consuming validation can be called repeatedly
        let v1 = validate_enrollment_code(&conn, raw_code).expect("validate #1");
        let v2 = validate_enrollment_code(&conn, raw_code).expect("validate #2");
        assert_eq!(v1["valid"], true);
        assert_eq!(v2["valid"], true);
        assert_eq!(v1["os"], "macos");
        assert_eq!(v1["teamd_url"], "https://teamd.tailnet.ts.net");

        // linux & windows accepted; unsupported os rejected
        let linux = create_enrollment_code(&conn, "linux", "CI Box", "", 1_800_000).unwrap();
        assert_eq!(linux["os"], "linux");
        assert_eq!(
            linux["expires_at"].as_i64().unwrap() - linux["created_at"].as_i64().unwrap(),
            1_800_000
        );
        let win = create_enrollment_code(&conn, "windows", "Win GPU", "", 1_800_000).unwrap();
        assert_eq!(win["os"], "windows");

        let bad_os = create_enrollment_code(&conn, "freebsd", "BSD", "", 1_800_000).unwrap_err();
        assert!(matches!(bad_os, DbError::Validation(_)));

        // Unknown code -> NotFound
        let missing = validate_enrollment_code(&conn, "enr_nonexistent").unwrap_err();
        assert!(matches!(missing, DbError::NotFound(_)));
    }

    #[test]
    fn test_enrollment_code_ttl_expiration() {
        let conn = setup_db();
        let created = create_enrollment_code(
            &conn,
            "macos",
            "Expiring Mac",
            "https://teamd.local",
            1_800_000,
        )
        .unwrap();
        let raw_code = created["code"].as_str().unwrap();

        // Simulate 30-min TTL expiration by moving expires_at into the past
        let past = now_ms() - 1_000;
        conn.execute(
            "UPDATE enrollment_codes SET expires_at = ?1 WHERE code_hash = ?2",
            rusqlite::params![past, hash_token(raw_code)],
        )
        .unwrap();

        let val_err = validate_enrollment_code(&conn, raw_code).unwrap_err();
        assert!(matches!(val_err, DbError::Validation(_)));

        let consume_err = consume_enrollment_code_and_register(
            &conn,
            raw_code,
            "mac-expired",
            Some("Expired Host"),
            Some("100.64.0.99"),
            Some("mac-expired:coder"),
            Some("coder"),
        )
        .unwrap_err();
        assert!(matches!(consume_err, DbError::Validation(_)));

        // Ensure device was NOT created on failed consumption
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM devices WHERE host_id = 'mac-expired'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn test_consume_enrollment_code_single_use_and_auto_register() {
        let conn = setup_db();
        let created = create_enrollment_code(
            &conn,
            "linux",
            "Worker Node 1",
            "https://teamd.local",
            1_800_000,
        )
        .unwrap();
        let raw_code = created["code"].as_str().unwrap();

        let enrolled = consume_enrollment_code_and_register(
            &conn,
            raw_code,
            "worker-01",
            None, // falls back to enrollment code display_name
            Some("100.64.1.10"),
            Some("worker-01:coder"),
            Some("verifier"),
        )
        .expect("consume and register");

        assert_eq!(enrolled["ok"], true);
        assert_eq!(enrolled["host_id"], "worker-01");
        assert_eq!(enrolled["display_name"], "Worker Node 1");
        assert_eq!(enrolled["tailscale_ip"], "100.64.1.10");
        assert_eq!(enrolled["status"], "active");
        let token = enrolled["token"].as_str().expect("token");
        assert!(!token.is_empty());

        // Verify device row and hashed token
        let (stored_hash, stored_status): (String, String) = conn
            .query_row(
                "SELECT token_hash, status FROM devices WHERE host_id = 'worker-01'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored_hash, hash_token(token));
        assert_eq!(stored_status, "active");

        // Verify member row was upserted
        let (role, active): (String, i64) = conn
            .query_row(
                "SELECT role, active FROM members WHERE peer_id = 'worker-01:coder'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(role, "verifier");
        assert_eq!(active, 1);

        // Single-use: both validate and second consume must return Conflict
        let reval = validate_enrollment_code(&conn, raw_code).unwrap_err();
        assert!(matches!(reval, DbError::Conflict(_)));

        let reconsume = consume_enrollment_code_and_register(
            &conn,
            raw_code,
            "worker-02",
            Some("Hijack"),
            None,
            None,
            None,
        )
        .unwrap_err();
        assert!(matches!(reconsume, DbError::Conflict(_)));

        // Re-enrolling same host_id with a new code preserves tailscale_ip when None and rotates token
        let created2 =
            create_enrollment_code(&conn, "linux", "Worker Node 1 Renamed", "", 1_800_000).unwrap();
        let enrolled2 = consume_enrollment_code_and_register(
            &conn,
            created2["code"].as_str().unwrap(),
            "worker-01",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(enrolled2["display_name"], "Worker Node 1 Renamed");
        assert_eq!(enrolled2["tailscale_ip"], "100.64.1.10");
        assert_ne!(enrolled2["token"].as_str().unwrap(), token);
    }

    #[test]
    fn test_unregister_device_revoke_and_purge() {
        let conn = setup_db();

        // Register two devices via enrollment codes
        let c1 = create_enrollment_code(&conn, "macos", "Mac Revoke", "", 1_800_000).unwrap();
        consume_enrollment_code_and_register(
            &conn,
            c1["code"].as_str().unwrap(),
            "host-revoke",
            None,
            Some("100.64.2.1"),
            Some("host-revoke:coder"),
            None,
        )
        .unwrap();

        let c2 = create_enrollment_code(&conn, "linux", "Linux Purge", "", 1_800_000).unwrap();
        consume_enrollment_code_and_register(
            &conn,
            c2["code"].as_str().unwrap(),
            "host-purge",
            None,
            Some("100.64.2.2"),
            Some("host-purge:coder"),
            None,
        )
        .unwrap();

        // Create project, area owned by host-purge, and task assigned/verified by host-purge:coder
        let now = now_ms();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at) VALUES ('p1', 'P1', 'acme/p1', ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, owner_host_id, base_commit, created_at)
             VALUES ('a1', 'p1', 'core', '[\"src/**\"]', 'area/core', 'host-purge', 'abc123', ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, assignee_id, verifier_id, created_by, created_at, updated_at)
             VALUES ('t1', 'p1', 'a1', 'Task 1', 'host-purge:coder', 'host-purge:coder', 'human', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();

        // 1. Revoke (purge = false)
        let revoked = unregister_device(&conn, "host-revoke", false).expect("revoke");
        assert_eq!(revoked["ok"], true);
        assert_eq!(revoked["host_id"], "host-revoke");
        assert_eq!(revoked["purged"], false);
        assert_eq!(revoked["status"], "revoked");

        let (tok, status): (String, String) = conn
            .query_row(
                "SELECT token_hash, status FROM devices WHERE host_id = 'host-revoke'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(tok, "");
        assert_eq!(status, "revoked");

        let member_active: i64 = conn
            .query_row(
                "SELECT active FROM members WHERE peer_id = 'host-revoke:coder'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(member_active, 0);

        // 2. Purge (purge = true) unlinks tasks & areas and deletes members & device row
        let purged = unregister_device(&conn, "host-purge", true).expect("purge");
        assert_eq!(purged["ok"], true);
        assert_eq!(purged["host_id"], "host-purge");
        assert_eq!(purged["purged"], true);
        assert_eq!(purged["status"], "deleted");

        let dev_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM devices WHERE host_id = 'host-purge'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(dev_count, 0);

        let mem_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM members WHERE host_id = 'host-purge'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(mem_count, 0);

        let (assignee, verifier): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT assignee_id, verifier_id FROM tasks WHERE task_id = 't1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(assignee.is_none());
        assert!(verifier.is_none());

        let owner: Option<String> = conn
            .query_row(
                "SELECT owner_host_id FROM areas WHERE area_id = 'a1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(owner.is_none());

        // 3. Non-existent device -> NotFound
        let not_found = unregister_device(&conn, "host-purge", true).unwrap_err();
        assert!(matches!(not_found, DbError::NotFound(_)));
    }

    #[test]
    fn test_unregister_device_purge_fallback_when_evidence_exists_and_revoked_token_rejected() {
        let conn = setup_db();
        let c = create_enrollment_code(&conn, "macos", "Evidence Host", "", 1_800_000).unwrap();
        let enrolled = consume_enrollment_code_and_register(
            &conn,
            c["code"].as_str().unwrap(),
            "host-ev",
            None,
            None,
            Some("host-ev:coder"),
            None,
        )
        .unwrap();
        let token = enrolled["token"].as_str().unwrap();
        let bearer = format!("Bearer {token}");

        // Active token authenticates cleanly before unregister
        let authed =
            crate::evidence::authenticate_device(&conn, Some(&bearer)).expect("auth active");
        assert_eq!(authed["host_id"], "host-ev");

        // Attach an evidence row referencing reporter_host_id = 'host-ev' (NOT NULL FK)
        let now = now_ms();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at) VALUES ('p1', 'P1', 'acme/p1', ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, owner_host_id, base_commit, created_at)
             VALUES ('a1', 'p1', 'core', '[\"src/**\"]', 'area/core', 'host-ev', 'abc123', ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, assignee_id, created_by, created_at, updated_at)
             VALUES ('t1', 'p1', 'a1', 'Task 1', 'host-ev:coder', 'human', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status, target_head,
                decision, reporter_host_id, reporter_peer_id, verdict_sha256, payload_path,
                valid, reported_at, received_at
            ) VALUES ('ev1', 'idem1', 't1', 'f1', 'ok', 'abc123', 'pass', 'host-ev', 'host-ev:coder', 'sha', '/tmp/ev.json', 1, ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();

        // Purge falls back cleanly to revoked (preserving evidence row) and invalidates Bearer token
        let res = unregister_device(&conn, "host-ev", true).expect("unregister fallback");
        assert_eq!(res["ok"], true);
        assert_eq!(res["purged"], false);
        assert_eq!(res["status"], "revoked");

        let auth_after = crate::evidence::authenticate_device(&conn, Some(&bearer));
        assert!(auth_after.is_err());

        let ev_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM evidence WHERE evidence_id = 'ev1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ev_count, 1);
    }

    #[test]
    fn test_legacy_db_upgrade_adds_local_path_and_telemetry_columns_idempotently() {
        let conn = connect(Path::new(":memory:")).expect("connect");
        conn.execute_batch(
            "CREATE TABLE projects (
                project_id TEXT PRIMARY KEY,
                repo TEXT NOT NULL UNIQUE,
                default_branch TEXT NOT NULL DEFAULT 'main',
                ci_ready INTEGER NOT NULL DEFAULT 0,
                drift_warn_n INTEGER NOT NULL DEFAULT 20,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE evidence (
                evidence_id TEXT PRIMARY KEY,
                idempotency_key TEXT NOT NULL UNIQUE,
                task_id TEXT NOT NULL,
                fork_id TEXT NOT NULL,
                fork_status TEXT NOT NULL,
                target_head TEXT NOT NULL,
                decision TEXT NOT NULL,
                producer_model TEXT,
                merge_danger_door TEXT,
                merge_danger_rad TEXT,
                reporter_host_id TEXT NOT NULL,
                reporter_peer_id TEXT NOT NULL,
                verdict_sha256 TEXT NOT NULL,
                payload_path TEXT NOT NULL,
                valid INTEGER NOT NULL,
                reject_reason TEXT,
                reported_at INTEGER NOT NULL,
                received_at INTEGER NOT NULL
            );",
        )
        .unwrap();

        // Run init_db twice to verify idempotency
        init_db(&conn).expect("first init_db");
        init_db(&conn).expect("second init_db");

        let proj_cols = table_columns(&conn, "projects").unwrap();
        assert!(proj_cols.contains("local_path"));
        assert!(proj_cols.contains("remote_todos_json"));
        assert!(proj_cols.contains("remote_todos_synced_at"));

        let ev_cols = table_columns(&conn, "evidence").unwrap();
        for col in [
            "input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "cost_usd",
            "cost_status",
        ] {
            assert!(ev_cols.contains(col), "missing evidence.{col}");
        }
    }

    #[test]
    fn test_save_and_get_project_remote_todos() {
        let conn = setup_db();
        create_project(
            &conn,
            &json!({
                "project_id": "proj-remote-save",
                "repo": "acme/remote-save",
            }),
        )
        .expect("create project");

        assert!(get_project_remote_todos(&conn, "proj-remote-save")
            .expect("initial remote todos")
            .is_none());

        let summary = json!({
            "done": 3,
            "total": 5,
            "pct": 60,
            "sources": [{"path": "github:TODO.md", "done": 3, "total": 5}],
            "open_items": ["Remote open"],
        });
        let raw = serde_json::to_string(&summary).unwrap();
        save_project_remote_todos(&conn, "proj-remote-save", &raw, 123_456)
            .expect("save remote todos");

        let (parsed, synced_at) = get_project_remote_todos(&conn, "proj-remote-save")
            .expect("get remote todos")
            .expect("stored remote todos");
        assert_eq!(parsed, summary);
        assert_eq!(synced_at, 123_456);

        let (stored_json, stored_synced): (String, i64) = conn
            .query_row(
                "SELECT remote_todos_json, remote_todos_synced_at FROM projects WHERE project_id = 'proj-remote-save'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored_json, raw);
        assert_eq!(stored_synced, 123_456);

        let missing = save_project_remote_todos(&conn, "missing-project", &raw, 1).unwrap_err();
        assert!(matches!(missing, DbError::NotFound(_)));

        conn.execute(
            "UPDATE projects SET remote_todos_json = '{not-json' WHERE project_id = 'proj-remote-save'",
            [],
        )
        .unwrap();
        assert!(get_project_remote_todos(&conn, "proj-remote-save")
            .expect("invalid stored json")
            .is_none());
    }

    #[test]
    fn test_project_summary_remote_fallback_and_local_precedence() {
        let conn = setup_db();
        create_project(
            &conn,
            &json!({
                "project_id": "proj-remote-fallback",
                "repo": "acme/remote-fallback",
            }),
        )
        .expect("create project");

        let remote_summary = json!({
            "done": 3,
            "total": 5,
            "pct": 60,
            "sources": [{"path": "github:TODO.md", "done": 3, "total": 5}],
            "open_items": ["Remote open"],
            "source": "local"
        });
        let raw_remote = serde_json::to_string(&remote_summary).unwrap();
        save_project_remote_todos(&conn, "proj-remote-fallback", &raw_remote, 77_777)
            .expect("save remote");

        let remote_only = get_project(&conn, "proj-remote-fallback")
            .unwrap()
            .expect("project");
        assert_eq!(remote_only["summary"]["repo_todos"]["source"], "github");
        assert_eq!(remote_only["summary"]["repo_todos"]["done"], 3);
        assert_eq!(remote_only["summary"]["repo_todos"]["total"], 5);
        assert_eq!(
            remote_only["summary"]["repo_todos"]["open_items"],
            json!(["Remote open"])
        );

        let tmp_repo = std::env::temp_dir().join(format!(
            "teamd_remote_precedence_{}_{}",
            std::process::id(),
            new_id("")
        ));
        fs::create_dir_all(&tmp_repo).unwrap();
        fs::write(
            tmp_repo.join("TODO.md"),
            "- [x] Local done\n- [ ] Local open\n",
        )
        .unwrap();
        let local_path = tmp_repo.to_string_lossy().to_string();

        update_project(
            &conn,
            "proj-remote-fallback",
            &json!({ "local_path": local_path }),
        )
        .expect("set local path");
        let local_proj = get_project(&conn, "proj-remote-fallback")
            .unwrap()
            .expect("project");
        assert_eq!(local_proj["summary"]["repo_todos"]["source"], "local");
        assert_eq!(local_proj["summary"]["repo_todos"]["done"], 1);
        assert_eq!(local_proj["summary"]["repo_todos"]["total"], 2);
        assert_eq!(
            local_proj["summary"]["repo_todos"]["open_items"],
            json!(["Local open"])
        );

        let missing_local = tmp_repo.join("missing").to_string_lossy().to_string();
        update_project(
            &conn,
            "proj-remote-fallback",
            &json!({ "local_path": missing_local }),
        )
        .expect("set missing local path");
        let fallback_proj = get_project(&conn, "proj-remote-fallback")
            .unwrap()
            .expect("project");
        assert_eq!(fallback_proj["summary"]["repo_todos"]["source"], "github");
        assert_eq!(fallback_proj["summary"]["repo_todos"]["done"], 3);

        update_project(
            &conn,
            "proj-remote-fallback",
            &json!({ "local_path": "" }),
        )
        .expect("clear local path");
        let empty_local_proj = get_project(&conn, "proj-remote-fallback")
            .unwrap()
            .expect("project");
        assert_eq!(empty_local_proj["summary"]["repo_todos"]["source"], "github");

        conn.execute(
            "UPDATE projects SET remote_todos_json = 'not-json' WHERE project_id = 'proj-remote-fallback'",
            [],
        )
        .unwrap();
        let invalid_remote_proj = get_project(&conn, "proj-remote-fallback")
            .unwrap()
            .expect("project");
        assert!(invalid_remote_proj["summary"].get("repo_todos").is_none());

        let _ = fs::remove_dir_all(&tmp_repo);
    }

    #[test]
    fn test_projects_local_path_repo_todos_and_telemetry_overview() {
        let conn = setup_db();

        // Create a temporary repo with TODO.md and .sdd/specs/core/tasks.md
        let tmp_repo = std::env::temp_dir().join(format!(
            "teamd_proj_todos_{}_{}",
            std::process::id(),
            new_id("")
        ));
        fs::create_dir_all(tmp_repo.join(".sdd").join("specs").join("core")).unwrap();
        fs::write(
            tmp_repo.join("TODO.md"),
            "- [x] Wire telemetry\n- [ ] Ship UI panel\n```md\n- [ ] Ignored fenced\n```\n",
        )
        .unwrap();
        fs::write(
            tmp_repo.join(".sdd").join("specs").join("core").join("tasks.md"),
            "* [X] Add migration\n* [ ] Write release notes\n",
        )
        .unwrap();

        let repo_str = tmp_repo.to_string_lossy().to_string();

        // Create project with local_path
        let p1 = create_project(
            &conn,
            &json!({
                "project_id": "proj-alpha",
                "repo": "acme/alpha",
                "name": "Alpha",
                "local_path": repo_str,
            }),
        )
        .expect("create proj-alpha");
        assert_eq!(p1["local_path"], repo_str);
        assert_eq!(p1["summary"]["repo_todos"]["done"], 2);
        assert_eq!(p1["summary"]["repo_todos"]["total"], 4);
        assert_eq!(p1["summary"]["repo_todos"]["pct"], 50);
        assert_eq!(
            p1["summary"]["repo_todos"]["open_items"],
            json!(["Ship UI panel", "Write release notes"])
        );
        assert_eq!(p1["summary"]["telemetry"]["evidence_count"], 0);

        // Create second project without local_path (defaults to "")
        let p2 = create_project(
            &conn,
            &json!({
                "project_id": "proj-beta",
                "repo": "acme/beta",
            }),
        )
        .expect("create proj-beta");
        assert_eq!(p2["local_path"], "");
        assert!(p2["summary"].get("repo_todos").is_none());

        // Seed devices, areas, tasks, and evidence with telemetry for both projects
        let now = now_ms();
        conn.execute(
            "INSERT INTO devices (host_id, display_name, token_hash, status, created_at)
             VALUES ('h1', 'Host 1', 'hash', 'active', ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, approved_by, approved_at, created_at)
             VALUES ('a-alpha', 'proj-alpha', 'core', '[\"src/**\"]', 'area/core', 'abc', 'human', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, approved_by, approved_at, created_at)
             VALUES ('a-beta', 'proj-beta', 'core', '[\"src/**\"]', 'area/core', 'def', 'human', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, created_by, created_at, updated_at)
             VALUES ('T-A1', 'proj-alpha', 'a-alpha', 'Alpha Task', 'human', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, created_by, created_at, updated_at)
             VALUES ('T-B1', 'proj-beta', 'a-beta', 'Beta Task', 'human', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status, target_head,
                decision, reporter_host_id, reporter_peer_id, verdict_sha256, payload_path,
                valid, reported_at, received_at,
                input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_usd, cost_status
            ) VALUES
                ('EV-1', 'k1', 'T-A1', 'fk1', 'ok', '1111111', 'pass', 'h1', 'p1', 's1', '/tmp/1.json', 1, ?1, ?1, 1000, 400, 200, 50, 0.03, 'reported'),
                ('EV-2', 'k2', 'T-A1', 'fk2', 'ok', '2222222', 'rework', 'h1', 'p1', 's2', '/tmp/2.json', 1, ?1, ?1, 500, 100, 0, 0, 0.0, 'unknown'),
                ('EV-3', 'k3', 'T-B1', 'fk3', 'ok', '3333333', 'pass', 'h1', 'p1', 's3', '/tmp/3.json', 1, ?1, ?1, 2000, 800, 300, 100, 0.07, 'estimated')",
            rusqlite::params![now],
        )
        .unwrap();

        // Project-scoped telemetry summary
        let alpha_telem = get_telemetry_summary(&conn, Some("proj-alpha")).unwrap();
        assert_eq!(alpha_telem["total_input_tokens"], 1500);
        assert_eq!(alpha_telem["total_output_tokens"], 500);
        assert_eq!(alpha_telem["total_cache_tokens"], 250);
        assert!((alpha_telem["total_cost_usd"].as_f64().unwrap() - 0.03).abs() < 1e-9);
        assert_eq!(alpha_telem["evidence_count"], 2);
        assert_eq!(alpha_telem["cost_known_count"], 1);

        // Global telemetry summary & overview
        let ov_all = get_overview(&conn, None, None).unwrap();
        assert_eq!(ov_all["telemetry"]["total_input_tokens"], 3500);
        assert_eq!(ov_all["telemetry"]["total_output_tokens"], 1300);
        assert_eq!(ov_all["telemetry"]["total_cache_tokens"], 650);
        assert!((ov_all["telemetry"]["total_cost_usd"].as_f64().unwrap() - 0.10).abs() < 1e-9);
        assert_eq!(ov_all["telemetry"]["evidence_count"], 3);
        assert_eq!(ov_all["telemetry"]["cost_known_count"], 2);

        // Overview filtered by project_id + projects list carries per-project telemetry & repo_todos
        let ov_alpha = get_overview(&conn, Some("proj-alpha"), None).unwrap();
        assert_eq!(ov_alpha["telemetry"]["evidence_count"], 2);
        assert_eq!(ov_alpha["telemetry"]["total_input_tokens"], 1500);

        let projects = ov_alpha["projects"].as_array().unwrap();
        let alpha_proj = projects
            .iter()
            .find(|p| p["project_id"] == "proj-alpha")
            .unwrap();
        assert_eq!(alpha_proj["local_path"], repo_str);
        assert_eq!(alpha_proj["summary"]["repo_todos"]["done"], 2);
        assert_eq!(alpha_proj["summary"]["repo_todos"]["total"], 4);
        assert_eq!(alpha_proj["summary"]["telemetry"]["total_input_tokens"], 1500);
        assert_eq!(alpha_proj["summary"]["telemetry"]["cost_known_count"], 1);

        // update_project can clear or change local_path
        let updated = update_project(
            &conn,
            "proj-alpha",
            &json!({ "local_path": "/nonexistent/path/for/test" }),
        )
        .unwrap();
        assert_eq!(updated["local_path"], "/nonexistent/path/for/test");
        assert!(updated["summary"].get("repo_todos").is_none());

        let _ = fs::remove_dir_all(&tmp_repo);
    }
}
