//! SQLite connection setup, schema DDL, and idempotent migrations.

use super::*;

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
  created_at     INTEGER NOT NULL,
  person_id      TEXT
);

CREATE TABLE IF NOT EXISTS people (
  person_id      TEXT PRIMARY KEY,
  display_name   TEXT NOT NULL,
  status         TEXT NOT NULL DEFAULT 'active',
  created_at     INTEGER NOT NULL,
  removed_at     INTEGER
);

CREATE TABLE IF NOT EXISTS person_projects (
  person_id      TEXT NOT NULL REFERENCES people(person_id),
  project_id     TEXT NOT NULL REFERENCES projects(project_id),
  granted_at     INTEGER NOT NULL,
  PRIMARY KEY (person_id, project_id)
);

CREATE TABLE IF NOT EXISTS person_invites (
  invite_id      TEXT PRIMARY KEY,
  person_id      TEXT NOT NULL REFERENCES people(person_id),
  code_hash      TEXT NOT NULL UNIQUE,
  expires_at     INTEGER NOT NULL,
  used_at        INTEGER,
  used_by_host   TEXT,
  revoked_at     INTEGER,
  created_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS person_sessions (
  token_hash     TEXT PRIMARY KEY,
  person_id      TEXT NOT NULL REFERENCES people(person_id),
  created_at     INTEGER NOT NULL,
  expires_at     INTEGER NOT NULL,
  revoked_at     INTEGER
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
  rejected_by     TEXT,
  rejected_at     INTEGER,
  rejected_reason TEXT,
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
  assignee_kind  TEXT NOT NULL DEFAULT 'agent',
  assignee_person_id TEXT,
  verifier_id    TEXT REFERENCES members(peer_id),
  status         TEXT NOT NULL DEFAULT 'queued',
  attempt        INTEGER NOT NULL DEFAULT 0,
  broker_msg_id  INTEGER,
  fork_id        TEXT,
  fork_id_host   TEXT,
  fork_id_at     INTEGER,
  target_head    TEXT,
  target_head_source TEXT,
  target_head_host TEXT,
  target_head_at INTEGER,
  target_head_stage TEXT,
  branch         TEXT,
  pr_number      INTEGER,
  merge_sha      TEXT,
  lease_until    INTEGER,
  last_heartbeat INTEGER,
  last_progress_at INTEGER,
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
  acceptance_criteria_json TEXT,
  proposed_by_person_id TEXT,
  approved_at    INTEGER,
  version        INTEGER NOT NULL DEFAULT 1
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
  cost_status       TEXT NOT NULL DEFAULT 'unknown',
  link_reviewed_by  TEXT,
  link_reviewed_at  INTEGER
);

CREATE TABLE IF NOT EXISTS task_audit (
  seq       INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id   TEXT NOT NULL,
  at        INTEGER NOT NULL,
  actor     TEXT NOT NULL,
  event     TEXT NOT NULL,
  detail    TEXT
);

CREATE TABLE IF NOT EXISTS milestone_audit (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  milestone_id TEXT NOT NULL,
  field        TEXT NOT NULL,
  old_value    TEXT,
  new_value    TEXT,
  actor        TEXT NOT NULL,
  at           INTEGER NOT NULL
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
  entry_kind     TEXT NOT NULL DEFAULT 'comment',
  delivered_at   INTEGER,
  delivered_to   TEXT,
  read_at        INTEGER,
  read_by        TEXT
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
CREATE INDEX IF NOT EXISTS idx_milestone_audit_ms ON milestone_audit(milestone_id, id);
CREATE INDEX IF NOT EXISTS idx_threads_project ON threads(project_id);
CREATE INDEX IF NOT EXISTS idx_threads_area ON threads(area_id);
CREATE INDEX IF NOT EXISTS idx_threads_status ON threads(status);
CREATE INDEX IF NOT EXISTS idx_thread_comments_thread ON thread_comments(thread_id, created_at);
CREATE INDEX IF NOT EXISTS idx_thread_interactions_thread
  ON thread_interactions(thread_id, status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_task_comments_task ON task_comments(task_id, created_at);
CREATE INDEX IF NOT EXISTS idx_enrollment_codes_expires ON enrollment_codes(expires_at);
CREATE INDEX IF NOT EXISTS idx_pairing_codes_expires ON pairing_codes(expires_at);
CREATE INDEX IF NOT EXISTS idx_person_sessions_person ON person_sessions(person_id);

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

CREATE TABLE IF NOT EXISTS idempotency_keys (
  scope         TEXT NOT NULL,
  key           TEXT NOT NULL,
  request_hash  TEXT NOT NULL,
  status_code   INTEGER NOT NULL,
  response_json TEXT NOT NULL,
  created_at    INTEGER NOT NULL,
  PRIMARY KEY (scope, key)
);

CREATE TABLE IF NOT EXISTS push_subscriptions (
  sub_id       TEXT PRIMARY KEY,
  endpoint     TEXT NOT NULL UNIQUE,
  p256dh       TEXT NOT NULL,
  auth         TEXT NOT NULL,
  person_id    TEXT,
  host_id      TEXT,
  user_agent   TEXT,
  enabled      INTEGER NOT NULL DEFAULT 1,
  created_at   INTEGER NOT NULL,
  updated_at   INTEGER NOT NULL,
  last_sent_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_push_subscriptions_person
  ON push_subscriptions(person_id);
CREATE INDEX IF NOT EXISTS idx_push_subscriptions_host
  ON push_subscriptions(host_id);

CREATE TABLE IF NOT EXISTS push_prefs (
  principal_key    TEXT PRIMARY KEY,
  enabled          INTEGER NOT NULL DEFAULT 1,
  quiet_start_hour INTEGER,
  quiet_end_hour   INTEGER,
  updated_at       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS push_dedup (
  principal_key TEXT NOT NULL,
  task_id       TEXT NOT NULL,
  event_kind    TEXT NOT NULL,
  sent_at       INTEGER NOT NULL,
  PRIMARY KEY (principal_key, task_id, event_kind)
);
"#;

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

pub(super) fn table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>, DbError> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<HashSet<_>, _>>()?;
    Ok(cols)
}

pub(super) fn table_column_nullable(conn: &Connection, table: &str, column: &str) -> Result<bool, DbError> {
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
    ensure_column(conn, "tasks", &task_cols, "proposed_by_person_id", "TEXT")?;
    ensure_column(conn, "tasks", &task_cols, "approved_at", "INTEGER")?;
    ensure_column(
        conn,
        "tasks",
        &task_cols,
        "version",
        "INTEGER NOT NULL DEFAULT 1",
    )?;
    ensure_column(
        conn,
        "tasks",
        &task_cols,
        "assignee_kind",
        "TEXT NOT NULL DEFAULT 'agent'",
    )?;
    ensure_column(conn, "tasks", &task_cols, "assignee_person_id", "TEXT")?;
    ensure_column(conn, "tasks", &task_cols, "fork_id_host", "TEXT")?;
    ensure_column(conn, "tasks", &task_cols, "fork_id_at", "INTEGER")?;
    ensure_column(conn, "tasks", &task_cols, "target_head_source", "TEXT")?;
    ensure_column(conn, "tasks", &task_cols, "target_head_host", "TEXT")?;
    ensure_column(conn, "tasks", &task_cols, "target_head_at", "INTEGER")?;
    ensure_column(conn, "tasks", &task_cols, "target_head_stage", "TEXT")?;
    ensure_column(conn, "tasks", &task_cols, "last_progress_at", "INTEGER")?;
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_tasks_assignee_person ON tasks(assignee_person_id, status);",
    )?;

    let dev_cols = table_columns(conn, "devices")?;
    ensure_column(conn, "devices", &dev_cols, "person_id", "TEXT")?;

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS people (
           person_id      TEXT PRIMARY KEY,
           display_name   TEXT NOT NULL,
           status         TEXT NOT NULL DEFAULT 'active',
           created_at     INTEGER NOT NULL,
           removed_at     INTEGER
         );
         CREATE TABLE IF NOT EXISTS person_projects (
           person_id      TEXT NOT NULL REFERENCES people(person_id),
           project_id     TEXT NOT NULL REFERENCES projects(project_id),
           granted_at     INTEGER NOT NULL,
           PRIMARY KEY (person_id, project_id)
         );
         CREATE TABLE IF NOT EXISTS person_invites (
           invite_id      TEXT PRIMARY KEY,
           person_id      TEXT NOT NULL REFERENCES people(person_id),
           code_hash      TEXT NOT NULL UNIQUE,
           expires_at     INTEGER NOT NULL,
           used_at        INTEGER,
           used_by_host   TEXT,
           revoked_at     INTEGER,
           created_at     INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS person_sessions (
           token_hash     TEXT PRIMARY KEY,
           person_id      TEXT NOT NULL REFERENCES people(person_id),
           created_at     INTEGER NOT NULL,
           expires_at     INTEGER NOT NULL,
           revoked_at     INTEGER
         );
         CREATE INDEX IF NOT EXISTS idx_devices_person ON devices(person_id);
         CREATE INDEX IF NOT EXISTS idx_person_invites_person ON person_invites(person_id);
         CREATE INDEX IF NOT EXISTS idx_person_sessions_person ON person_sessions(person_id);",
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
    ensure_column(conn, "evidence", &ev_cols, "link_reviewed_by", "TEXT")?;
    ensure_column(conn, "evidence", &ev_cols, "link_reviewed_at", "INTEGER")?;

    let comment_cols = table_columns(conn, "task_comments")?;
    ensure_column(
        conn,
        "task_comments",
        &comment_cols,
        "entry_kind",
        "TEXT NOT NULL DEFAULT 'comment'",
    )?;
    ensure_column(conn, "task_comments", &comment_cols, "delivered_at", "INTEGER")?;
    ensure_column(conn, "task_comments", &comment_cols, "delivered_to", "TEXT")?;
    ensure_column(conn, "task_comments", &comment_cols, "read_at", "INTEGER")?;
    ensure_column(conn, "task_comments", &comment_cols, "read_by", "TEXT")?;
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_task_comments_undelivered
           ON task_comments(task_id, created_at)
           WHERE delivered_at IS NULL;",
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
    ensure_column(conn, "areas", &area_cols, "rejected_by", "TEXT")?;
    ensure_column(conn, "areas", &area_cols, "rejected_at", "INTEGER")?;
    ensure_column(conn, "areas", &area_cols, "rejected_reason", "TEXT")?;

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
