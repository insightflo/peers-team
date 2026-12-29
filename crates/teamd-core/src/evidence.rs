//! Evidence ingestion, 6-point verification, device Bearer auth, and atomic disk persistence.
//!
//! Matches the Python reference implementation (`teamd/evidence.py`) and test suite
//! (`tests/test_evidence.py`) with 100% contract parity.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::db::{self, DbError};
use crate::state_machine::TERMINAL_STATES;

pub const KNOWN_MODEL_FAMILIES: &[&str] = &[
    "claude",
    "gemini",
    "gpt",
    "glm",
    "deepseek",
    "qwen",
    "llama",
    "mistral",
    "grok",
];
pub const VALID_DECISIONS: &[&str] = &["pass", "rework", "fail", "human"];
pub const VALID_DOORS: &[&str] = &["one-way", "two-way"];
pub const MAX_REWORKS_BEFORE_BLOCK: i64 = 2;
pub const MIN_HEAD_PREFIX_LEN: usize = 7;
pub const MAX_BLAST_RADIUS_LEN: usize = 500;

/// Errors returned by device authentication and evidence ingestion.
#[derive(Debug)]
pub enum EvidenceError {
    /// Device token authentication (401) or host binding mismatch (403).
    Auth { message: String, status_code: u16 },
    /// Malformed or missing required request parameters (400).
    Validation(String),
    /// Referenced task or record does not exist (404).
    NotFound(String),
    /// Filesystem error while persisting raw evidence payload (500).
    Io(std::io::Error),
    /// Underlying SQLite / `teamd_core::db` error.
    Db(DbError),
}

impl EvidenceError {
    pub fn unauthorized(message: impl Into<String>) -> Self {
        EvidenceError::Auth {
            message: message.into(),
            status_code: 401,
        }
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        EvidenceError::Auth {
            message: message.into(),
            status_code: 403,
        }
    }

    /// Map this error to its corresponding HTTP status code.
    pub fn status_code(&self) -> u16 {
        match self {
            EvidenceError::Auth { status_code, .. } => *status_code,
            EvidenceError::Validation(_) => 400,
            EvidenceError::NotFound(_) => 404,
            EvidenceError::Io(_) => 500,
            EvidenceError::Db(DbError::NotFound(_)) => 404,
            EvidenceError::Db(DbError::Validation(_)) => 400,
            EvidenceError::Db(DbError::Conflict(_)) => 409,
            EvidenceError::Db(DbError::Sqlite(_)) => 500,
        }
    }
}

impl fmt::Display for EvidenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvidenceError::Auth { message, .. } => write!(f, "{message}"),
            EvidenceError::Validation(msg) => write!(f, "{msg}"),
            EvidenceError::NotFound(msg) => write!(f, "{msg}"),
            EvidenceError::Io(err) => write!(f, "I/O error: {err}"),
            EvidenceError::Db(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for EvidenceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            EvidenceError::Io(err) => Some(err),
            EvidenceError::Db(err) => Some(err),
            _ => None,
        }
    }
}

impl From<DbError> for EvidenceError {
    fn from(err: DbError) -> Self {
        EvidenceError::Db(err)
    }
}

impl From<rusqlite::Error> for EvidenceError {
    fn from(err: rusqlite::Error) -> Self {
        EvidenceError::Db(DbError::Sqlite(err))
    }
}

impl From<std::io::Error> for EvidenceError {
    fn from(err: std::io::Error) -> Self {
        EvidenceError::Io(err)
    }
}

/// Return the lowercase SHA-256 hex digest of a raw device token.
pub fn hash_token(raw_token: &str) -> String {
    db::hash_token(raw_token)
}

/// Extract the raw token from an HTTP `Authorization: Bearer <token>` header.
pub fn extract_bearer_token(auth_header: Option<&str>) -> Option<&str> {
    let header = auth_header?.trim();
    if header.is_empty() {
        return None;
    }
    let mut parts = header.splitn(2, char::is_whitespace);
    let scheme = parts.next()?;
    let rest = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !rest.is_empty() {
        Some(rest)
    } else {
        None
    }
}

/// Look up a non-revoked (`active` or `offline`) device matching the given raw bearer token.
///
/// Mirrors Python `teamd.evidence.authenticate_device(conn, bearer_token)`, allowing
/// devices marked `offline` by broker sync to keep authenticating with their valid key
/// while keeping revoked keys, empty hashes, and removed people's devices rejected.
pub fn authenticate_device_token(
    conn: &Connection,
    bearer_token: &str,
) -> Result<Option<Value>, EvidenceError> {
    if bearer_token.is_empty() {
        return Ok(None);
    }
    let owner_digest = hash_token(bearer_token);
    if let Some(row) = conn
        .query_row(
            "SELECT d.host_id, d.display_name, d.tailscale_ip, d.token_hash, d.status,
                    d.last_seen_at, d.created_at, d.person_id
             FROM devices d
             WHERE d.token_hash = ?1
               AND d.token_hash != ''
               AND d.status IN ('active', 'offline')
               AND d.person_id IS NULL
             LIMIT 1",
            params![owner_digest],
            device_row_to_json,
        )
        .optional()?
    {
        return Ok(Some(row));
    }
    if bearer_token.starts_with(db::MEMBER_TOKEN_PREFIX) {
        let member_digest = db::hash_member_token(bearer_token);
        let row = conn
            .query_row(
                "SELECT d.host_id, d.display_name, d.tailscale_ip, d.token_hash, d.status,
                        d.last_seen_at, d.created_at, d.person_id
                 FROM devices d
                 JOIN people p ON p.person_id = d.person_id
                 WHERE d.token_hash = ?1
                   AND d.token_hash != ''
                   AND d.status IN ('active', 'offline')
                   AND p.status = 'active'
                 LIMIT 1",
                params![member_digest],
                device_row_to_json,
            )
            .optional()?;
        return Ok(row);
    }
    Ok(None)
}

/// Authenticate an HTTP `Authorization: Bearer <token>` header against non-revoked
/// (`active` or `offline`) devices.
///
/// Returns the matched device JSON object or `401 Unauthorized`.
pub fn authenticate_device(
    conn: &Connection,
    auth_header: Option<&str>,
) -> Result<Value, EvidenceError> {
    let token = extract_bearer_token(auth_header)
        .ok_or_else(|| EvidenceError::unauthorized("Invalid or revoked device token."))?;
    authenticate_device_token(conn, token)?
        .ok_or_else(|| EvidenceError::unauthorized("Invalid or revoked device token."))
}

/// Normalize a model identifier into its model family (matches `teamd/evidence.py` & `dgate verdict.rs`).
pub fn normalize_model_family(model: Option<&str>) -> Option<String> {
    let cleaned = model?.trim().to_ascii_lowercase();
    if cleaned.is_empty() {
        return None;
    }

    for family in KNOWN_MODEL_FAMILIES {
        if cleaned.contains(family) {
            return Some((*family).to_string());
        }
    }

    if cleaned.contains("devin") || cleaned.contains("swe-") || cleaned == "swe" {
        return Some("swe".to_string());
    }

    let last_segment = cleaned.rsplit('/').next().unwrap_or(&cleaned);
    let token = last_segment
        .split(|c| matches!(c, '-' | '_' | ':' | '.'))
        .next()
        .unwrap_or("");
    if token.is_empty() {
        Some(last_segment.to_string())
    } else {
        Some(token.to_string())
    }
}

/// Compare two git commit SHAs allowing full match or `>= 7`-char prefix match.
pub fn heads_match(doc_head: Option<&str>, expected_head: Option<&str>) -> bool {
    let (Some(raw_a), Some(raw_b)) = (doc_head, expected_head) else {
        return false;
    };
    let a = raw_a.trim().to_ascii_lowercase();
    let b = raw_b.trim().to_ascii_lowercase();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    a.len().min(b.len()) >= MIN_HEAD_PREFIX_LEN && (a.starts_with(&b) || b.starts_with(&a))
}

/// Map an `ingest_evidence` / `submit_evidence` result payload to its HTTP status code
/// (`200` when valid, idempotent, late, or pending link confirmation; `422` when rejected).
pub fn evidence_result_status_code(result: &Value) -> u16 {
    let valid = result.get("valid").and_then(Value::as_bool).unwrap_or(false);
    let idempotent = result
        .get("idempotent")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let late = result.get("late").and_then(Value::as_bool).unwrap_or(false);
    let pending_link = result
        .get("pending_link_confirmation")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if valid || idempotent || late || pending_link {
        200
    } else {
        422
    }
}

/// Authenticate (via `Authorization: Bearer <token>`), persist, verify (6-point rules),
/// and commit an evidence bundle.
pub fn submit_evidence(
    conn: &Connection,
    payload: &Value,
    auth_header: Option<&str>,
    evidence_dir: &Path,
    require_cross_device: bool,
    now: Option<i64>,
) -> Result<Value, EvidenceError> {
    let token = extract_bearer_token(auth_header).unwrap_or("");
    ingest_evidence(
        conn,
        payload,
        token,
        evidence_dir,
        require_cross_device,
        now,
    )
}

/// Compute the stored idempotency key for an evidence payload, matching `ingest_evidence`.
pub fn resolve_idempotency_key(
    conn: &Connection,
    task_id: &str,
    payload: &Value,
) -> Result<String, rusqlite::Error> {
    resolve_idempotency_key_for_reporter(conn, task_id, payload, None)
}

/// Compute the stored idempotency key with an optional member host prefix.
pub fn resolve_idempotency_key_for_reporter(
    conn: &Connection,
    task_id: &str,
    payload: &Value,
    member_host_id: Option<&str>,
) -> Result<String, rusqlite::Error> {
    let empty_obj = Value::Object(Map::new());
    let verdict = match payload.get("verdict") {
        Some(v) if v.is_object() => v,
        _ => &empty_obj,
    };
    let fork_id = first_truthy_string(&[verdict.get("fork_id"), payload.get("fork_id")])
        .unwrap_or_default();
    let target_head = first_truthy_string(&[
        verdict.get("target_head"),
        payload.get("target_head"),
        payload.get("head"),
    ])
    .unwrap_or_default();
    let verdict_sha256 = canonical_verdict_sha256(verdict);
    let mut idempotency_key = first_truthy_string(&[payload.get("idempotency_key")])
        .unwrap_or_else(|| format!("{fork_id}:{target_head}:{verdict_sha256}"));
    if let Some(host_id) = member_host_id {
        idempotency_key = format!("member:{host_id}:{idempotency_key}");
    }
    let is_taken: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM evidence WHERE idempotency_key = ?1 AND task_id != ?2)",
        params![idempotency_key, task_id],
        |row| row.get(0),
    )?;
    if is_taken {
        // Two tasks can share a commit and a verdict; each still needs its own evidence.
        idempotency_key = format!("{task_id}:{idempotency_key}");
    }
    Ok(idempotency_key)
}

/// Resolve a unique `task_id` from `tasks.fork_id`.
///
/// Returns `400` if `fork_id` is blank, `404` if no task matches, and `409`
/// if multiple tasks share the same `fork_id` (fail closed).
pub fn resolve_task_id_by_fork(
    conn: &Connection,
    fork_id: &str,
) -> Result<String, EvidenceError> {
    let trimmed = fork_id.trim();
    if trimmed.is_empty() {
        return Err(EvidenceError::Validation(
            "task_id is required.".to_string(),
        ));
    }
    let mut stmt =
        conn.prepare("SELECT task_id FROM tasks WHERE fork_id = ?1 ORDER BY task_id ASC LIMIT 2")?;
    let matches = stmt
        .query_map(params![trimmed], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    match matches.as_slice() {
        [task_id] => Ok(task_id.clone()),
        [] => Err(EvidenceError::NotFound(format!(
            "Task not found for fork_id: {trimmed}"
        ))),
        _ => Err(EvidenceError::Db(DbError::Conflict(format!(
            "Ambiguous fork_id '{trimmed}': matches multiple tasks; task_id is required."
        )))),
    }
}

/// Authenticate (via raw bearer token), persist, verify (6-point rules), and commit an evidence bundle.
///
/// Matches Python `teamd.evidence.ingest_evidence` 100%.
pub fn ingest_evidence(
    conn: &Connection,
    payload: &Value,
    bearer_token: &str,
    evidence_dir: &Path,
    require_cross_device: bool,
    now: Option<i64>,
) -> Result<Value, EvidenceError> {
    // 0) Device token authentication & host_id binding
    let device = authenticate_device_token(conn, bearer_token)?
        .ok_or_else(|| EvidenceError::unauthorized("Invalid or revoked device token."))?;
    let reporter_host_id = device
        .get("host_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    if let Some(payload_host_val) = payload.get("reporter_host_id") {
        if !payload_host_val.is_null() {
            let matches_host = payload_host_val
                .as_str()
                .map(|s| s == reporter_host_id)
                .unwrap_or(false);
            if !matches_host {
                return Err(EvidenceError::forbidden(format!(
                    "reporter_host_id mismatch: expected {reporter_host_id}, got {}",
                    value_to_string(payload_host_val)
                )));
            }
        }
    }

    let ts = now.unwrap_or_else(db::now_ms);
    let empty_obj = Value::Object(Map::new());
    let fork_id = {
        let verdict = match payload.get("verdict") {
            Some(v) if v.is_object() => v,
            _ => &empty_obj,
        };
        first_truthy_string(&[verdict.get("fork_id"), payload.get("fork_id")]).unwrap_or_default()
    };
    let raw_task_id = payload
        .get("task_id")
        .map(value_to_string)
        .unwrap_or_default()
        .trim()
        .to_string();
    let owned_payload = if raw_task_id.is_empty() {
        if fork_id.is_empty() {
            return Err(EvidenceError::Validation(
                "task_id is required.".to_string(),
            ));
        }
        let resolved = resolve_task_id_by_fork(conn, &fork_id)?;
        let mut normalized = payload.clone();
        if let Some(obj) = normalized.as_object_mut() {
            obj.insert("task_id".to_string(), json!(resolved));
        }
        Some((resolved, normalized))
    } else {
        None
    };
    let resolved_from_fork = owned_payload.is_some();
    let (task_id, payload) = match &owned_payload {
        Some((resolved, normalized)) => (resolved.clone(), normalized),
        None => (raw_task_id, payload),
    };
    let not_found_error = || {
        if resolved_from_fork {
            EvidenceError::NotFound(format!("Task not found for fork_id: {fork_id}"))
        } else {
            EvidenceError::NotFound(format!("Task not found: {task_id}"))
        }
    };

    let verdict = match payload.get("verdict") {
        Some(v) if v.is_object() => v,
        _ => &empty_obj,
    };

    let fork_status =
        first_truthy_string(&[payload.get("fork_status")]).unwrap_or_else(|| "ok".to_string());
    let target_head = first_truthy_string(&[
        verdict.get("target_head"),
        payload.get("target_head"),
        payload.get("head"),
    ])
    .unwrap_or_default();
    let decision = first_truthy_string(&[verdict.get("decision")]).unwrap_or_default();
    let producer_model = verdict
        .get("producer_model")
        .filter(|v| !v.is_null())
        .map(value_to_string);
    let assignee_model = first_truthy_string(&[
        payload.get("assignee_model"),
        verdict.get("assignee_model"),
        payload.get("coder_model"),
        verdict.get("coder_model"),
    ]);
    let member_person_id = device
        .get("person_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let reporter_peer_id = if member_person_id.is_some() {
        reporter_host_id.clone()
    } else {
        first_truthy_string(&[payload.get("reporter_peer_id")])
            .unwrap_or_else(|| reporter_host_id.clone())
    };
    let reported_at = payload
        .get("reported_at")
        .and_then(value_as_i64)
        .filter(|&v| v != 0)
        .unwrap_or(ts);

    let verdict_sha256 = canonical_verdict_sha256(verdict);
    let idempotency_key = resolve_idempotency_key_for_reporter(
        conn,
        &task_id,
        payload,
        member_person_id.is_some().then_some(reporter_host_id.as_str()),
    )?;
    let telemetry = extract_telemetry(payload);

    // Idempotency check (return cached result with zero duplicate audit/writes)
    let existing_ev: Option<(String, String, i64, Option<String>)> = conn
        .query_row(
            "SELECT evidence_id, task_id, valid, reject_reason
             FROM evidence
             WHERE idempotency_key = ?1
             LIMIT 1",
            params![idempotency_key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;

    if let Some((existing_id, existing_task_id, existing_valid, existing_reject)) = existing_ev {
        let task_meta: Option<(String, String)> = conn
            .query_row(
                "SELECT project_id, status FROM tasks WHERE task_id = ?1",
                params![existing_task_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some(person_id) = device.get("person_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let allowed = task_meta
                .as_ref()
                .map(|(pid, _)| db::person_can_access_project(conn, person_id, pid))
                .transpose()?
                .unwrap_or(false);
            if !allowed {
                return Err(not_found_error());
            }
        }
        let task_status = task_meta.map(|(_, s)| s);
        return Ok(json!({
            "ok": true,
            "idempotent": true,
            "evidence_id": existing_id,
            "task_id": existing_task_id,
            "task_status": task_status,
            "valid": existing_valid != 0,
            "reject_reason": existing_reject,
        }));
    }

    // 1) Task existence check
    let task = conn
        .query_row(
            "SELECT task_id, project_id, area_id, milestone_id, title, status,
                    fork_id, target_head, target_head_stage, target_head_source,
                    assignee_id, reworks, lease_until
             FROM tasks
             WHERE task_id = ?1",
            params![task_id],
            |row| {
                Ok(TaskSnapshot {
                    task_id: row.get(0)?,
                    project_id: row.get(1)?,
                    area_id: row.get(2)?,
                    milestone_id: row.get(3)?,
                    title: row.get(4)?,
                    status: row.get(5)?,
                    fork_id: row.get(6)?,
                    target_head: row.get(7)?,
                    target_head_stage: row.get(8)?,
                    target_head_source: row.get(9)?,
                    assignee_id: row.get(10)?,
                    reworks: row.get(11)?,
                    lease_until: row.get(12)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| EvidenceError::NotFound(format!("Task not found: {task_id}")))?;

    // Validate task_id before any filesystem write.
    validate_path_segment("task_id", &task_id)?;

    // 1b) Invited-member devices may submit evidence only for their own active tasks in shared
    // projects, and their evidence never passes a task on its own.
    if let Some(person_id) = member_person_id {
        if !db::person_can_access_project(conn, person_id, &task.project_id)? {
            return Err(not_found_error());
        }
        let prop_row: Option<(Option<String>, Option<i64>)> = conn
            .query_row(
                "SELECT proposed_by_person_id, approved_at FROM tasks WHERE task_id = ?1",
                params![task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((Some(proposer), None)) = prop_row {
            if !proposer.is_empty() && proposer != person_id {
                return Err(not_found_error());
            }
        }
        if TERMINAL_STATES.contains(&task.status.as_str()) || task.status == "verified" {
            return Err(EvidenceError::Db(DbError::Conflict(format!(
                "Task {task_id} is closed or already verified ({}).",
                task.status
            ))));
        }
        let owns_task = match task.assignee_id.as_deref().filter(|s| !s.is_empty()) {
            Some(aid) if aid == reporter_host_id => true,
            Some(aid) => {
                let assigned_host: Option<String> = conn
                    .query_row(
                        "SELECT host_id FROM members WHERE peer_id = ?1",
                        params![aid],
                        |r| r.get(0),
                    )
                    .optional()?;
                assigned_host.as_deref() == Some(reporter_host_id.as_str())
            }
            None => false,
        };
        if !owns_task {
            return Err(EvidenceError::forbidden(format!(
                "Task {task_id} is not assigned to your device."
            )));
        }

        let evidence_id = db::new_id("EV-");
        let payload_path = write_payload_atomic(evidence_dir, &task_id, &evidence_id, payload)?;
        let next_status = "verifying";
        let audit_detail = json!({
            "evidence_id": evidence_id,
            "person_id": person_id,
            "host_id": reporter_host_id,
            "decision": decision,
            "from": task.status,
            "to": next_status,
        })
        .to_string();
        db::with_transaction(conn, |c| {
            c.execute(
                "INSERT INTO evidence (
                    evidence_id, idempotency_key, task_id, fork_id, fork_status,
                    target_head, decision, producer_model, merge_danger_door,
                    merge_danger_rad, reporter_host_id, reporter_peer_id,
                    verdict_sha256, payload_path, valid, reject_reason,
                    reported_at, received_at,
                    input_tokens, output_tokens, cache_read_tokens,
                    cache_write_tokens, cost_usd, cost_status
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, NULL, ?9, ?10, ?11, ?12, 0, 'member_check_pending', ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
                params![
                    evidence_id,
                    idempotency_key,
                    task_id,
                    fork_id,
                    fork_status,
                    target_head,
                    decision,
                    producer_model,
                    reporter_host_id,
                    reporter_peer_id,
                    verdict_sha256,
                    payload_path,
                    reported_at,
                    ts,
                    telemetry.input_tokens,
                    telemetry.output_tokens,
                    telemetry.cache_read_tokens,
                    telemetry.cache_write_tokens,
                    telemetry.cost_usd,
                    telemetry.cost_status,
                ],
            )?;
            if next_status != task.status {
                c.execute(
                    "UPDATE tasks SET status = 'verifying', updated_at = ?1, version = version + 1 WHERE task_id = ?2",
                    params![ts, task_id],
                )?;
            }
            c.execute(
                "INSERT INTO task_audit (task_id, at, actor, event, detail)
                 VALUES (?1, ?2, ?3, 'member_evidence', ?4)",
                params![task_id, ts, reporter_peer_id, audit_detail],
            )?;
            Ok(())
        })?;
        return Ok(json!({
            "ok": true,
            "idempotent": false,
            "pending_owner_check": true,
            "evidence_id": evidence_id,
            "task_id": task_id,
            "task_status": next_status,
            "valid": false,
            "reject_reason": "member_check_pending",
            "payload_path": payload_path,
        }));
    }

    let evidence_id = db::new_id("EV-");
    let payload_path = write_payload_atomic(evidence_dir, &task_id, &evidence_id, payload)?;

    // 2) Task & commit binding: late evidence (old fork or closed task) must not mutate task
    let expected_fork_id = task.fork_id.as_deref().filter(|s| !s.is_empty());
    let fork_mismatch = expected_fork_id.is_some_and(|expected| fork_id != expected);
    if fork_mismatch || TERMINAL_STATES.contains(&task.status.as_str()) {
        let audit_detail = json!({
            "evidence_id": evidence_id,
            "expected_fork_id": expected_fork_id,
            "got_fork_id": fork_id,
            "task_status": task.status,
        })
        .to_string();
        db::with_transaction(conn, |c| {
            c.execute(
                "INSERT INTO evidence (
                    evidence_id, idempotency_key, task_id, fork_id, fork_status,
                    target_head, decision, producer_model, merge_danger_door,
                    merge_danger_rad, reporter_host_id, reporter_peer_id,
                    verdict_sha256, payload_path, valid, reject_reason,
                    reported_at, received_at,
                    input_tokens, output_tokens, cache_read_tokens,
                    cache_write_tokens, cost_usd, cost_status
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, NULL, ?9, ?10, ?11, ?12, 0, 'late_evidence', ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
                params![
                    evidence_id,
                    idempotency_key,
                    task_id,
                    fork_id,
                    fork_status,
                    target_head,
                    decision,
                    producer_model,
                    reporter_host_id,
                    reporter_peer_id,
                    verdict_sha256,
                    payload_path,
                    reported_at,
                    ts,
                    telemetry.input_tokens,
                    telemetry.output_tokens,
                    telemetry.cache_read_tokens,
                    telemetry.cache_write_tokens,
                    telemetry.cost_usd,
                    telemetry.cost_status,
                ],
            )?;
            c.execute(
                "INSERT INTO task_audit (task_id, at, actor, event, detail)
                 VALUES (?1, ?2, ?3, 'late_evidence', ?4)",
                params![task_id, ts, reporter_peer_id, audit_detail],
            )?;
            Ok(())
        })?;

        return Ok(json!({
            "ok": false,
            "idempotent": false,
            "late": true,
            "evidence_id": evidence_id,
            "task_id": task_id,
            "task_status": task.status,
            "valid": false,
            "reject_reason": "late_evidence",
            "payload_path": payload_path,
        }));
    }

    // Evaluate remaining verification rules (Rules 2b, 3, 4, 5)
    let (md_ok, md_door, md_rad) = validate_merge_danger(verdict);
    let mut reject_reason: Option<&'static str> = None;

    let pre_verifying_non_human_head = task.target_head_stage.as_deref() == Some("work")
        && task.target_head_source.as_deref() != Some("human");
    let mismatched_expected_head = if !pre_verifying_non_human_head {
        task.target_head
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .filter(|expected_head| !heads_match(Some(&target_head), Some(expected_head)))
    } else {
        None
    };
    let non_blocking_head_mismatch =
        mismatched_expected_head.filter(|_| task.target_head_source.as_deref() != Some("human"));
    if mismatched_expected_head.is_some() {
        reject_reason = Some("target_head_mismatch");
    } else if !md_ok {
        reject_reason = Some("missing_or_invalid_merge_danger");
    } else {
        let producer_family = normalize_model_family(producer_model.as_deref());
        let assignee_family = normalize_model_family(assignee_model.as_deref());
        if producer_family.is_none() {
            reject_reason = Some("missing_producer_model");
        } else if assignee_family.is_some() && producer_family == assignee_family {
            reject_reason = Some("same_model_family");
        } else if require_cross_device {
            if let Some(assignee_id) = task.assignee_id.as_deref().filter(|s| !s.is_empty()) {
                let assignee_host: Option<String> = conn
                    .query_row(
                        "SELECT host_id FROM members WHERE peer_id = ?1",
                        params![assignee_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if assignee_host.as_deref() == Some(reporter_host_id.as_str()) {
                    reject_reason = Some("same_device_verifier");
                }
            }
        }
    }

    if reject_reason.is_none() && !VALID_DECISIONS.contains(&decision.as_str()) {
        reject_reason = Some("invalid_decision");
    }

    if reject_reason.is_none() && decision == "pass" {
        let cmds_ok = verdict
            .get("checked_commands")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        let arts_ok = verdict
            .get("artifacts")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        if !cmds_ok || !arts_ok {
            reject_reason = Some("missing_pass_evidence");
        }
    }

    // Determine state transition, audit event, and auto-threads
    let valid: i64 = if reject_reason.is_none() { 1 } else { 0 };
    let new_status: &str;
    let mut new_reworks = task.reworks;
    let audit_event: &str;
    let mut audit_detail = Map::new();
    audit_detail.insert("evidence_id".to_string(), json!(evidence_id));
    audit_detail.insert("decision".to_string(), json!(decision));
    audit_detail.insert("from".to_string(), json!(task.status));

    let mut thread_spec: Option<AutoThreadSpec> = None;
    let mut non_blocking_mismatch = false;
    let mut mismatch_message: Option<String> = None;

    if valid == 0 {
        let reason_str = reject_reason.unwrap_or("unknown");
        if let Some(expected_head) = non_blocking_head_mismatch {
            // Non-human target_head mismatch keeps the task in its current state without opening
            // a blocker thread; surface both commits and next steps to the caller.
            non_blocking_mismatch = true;
            new_status = task.status.as_str();
            audit_event = "evidence_head_mismatch";
            audit_detail.insert("to".to_string(), json!(new_status));
            audit_detail.insert("reason".to_string(), json!(reason_str));
            audit_detail.insert("expected_target_head".to_string(), json!(expected_head));
            audit_detail.insert("got_target_head".to_string(), json!(target_head));
            audit_detail.insert("non_blocking".to_string(), json!(true));
            mismatch_message = Some(format!(
                "넘긴 커밋은 {expected_head}인데 {target_head}를 확인했어요. {expected_head}를 확인하거나, 맡은 에이전트에게 새 커밋을 target_head로 알려 달라고 하세요."
            ));
        } else {
            new_status = "blocked";
            audit_event = "evidence_rejected";
            audit_detail.insert("to".to_string(), json!("blocked"));
            audit_detail.insert("reason".to_string(), json!(reason_str));
            thread_spec = Some(AutoThreadSpec {
                kind: "blocker",
                severity: "critical",
                title: format!("[evidence_rejected:{reason_str}] {}", task.title),
                body: format!(
                    "증거 검증 거부({reason_str}). {}",
                    format_findings(verdict)
                ),
            });
        }
    } else if decision == "pass" {
        new_status = "verified";
        audit_event = "evidence_verified";
        audit_detail.insert("to".to_string(), json!("verified"));
        audit_detail.insert("door".to_string(), json!(md_door));
        if md_door.as_deref() == Some("one-way") {
            thread_spec = Some(AutoThreadSpec {
                kind: "risk",
                severity: "warn",
                title: format!("[one-way] {}", task.title),
                body: format!(
                    "one-way 변경 확인 필요: {}",
                    md_rad.as_deref().unwrap_or("")
                ),
            });
        }
    } else if decision == "rework" {
        new_reworks += 1;
        audit_event = "rework";
        audit_detail.insert("reworks".to_string(), json!(new_reworks));
        if new_reworks >= MAX_REWORKS_BEFORE_BLOCK {
            new_status = "blocked";
            audit_detail.insert("to".to_string(), json!("blocked"));
            thread_spec = Some(AutoThreadSpec {
                kind: "blocker",
                severity: "critical",
                title: format!("[rework>={MAX_REWORKS_BEFORE_BLOCK}] {}", task.title),
                body: format!(
                    "재작업 {new_reworks}회 도달로 차단됨.\n{}",
                    format_findings(verdict)
                ),
            });
        } else {
            new_status = "running";
            audit_detail.insert("to".to_string(), json!("running"));
        }
    } else {
        // decision in ("fail", "human")
        new_status = "blocked";
        audit_event = "evidence_blocked";
        audit_detail.insert("to".to_string(), json!("blocked"));
        thread_spec = Some(AutoThreadSpec {
            kind: "blocker",
            severity: "critical",
            title: format!("[{decision}] {}", task.title),
            body: format_findings(verdict),
        });
    }

    let audit_detail_json = Value::Object(audit_detail).to_string();
    let new_lease = db::lease_after_status_change(&task.status, new_status, task.lease_until, ts);
    let lowers_target_head_stage = db::should_lower_target_head_stage(&task.status, new_status);

    // 6) Single atomic SQLite transaction
    let auto_thread_id = db::with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status,
                target_head, decision, producer_model, merge_danger_door,
                merge_danger_rad, reporter_host_id, reporter_peer_id,
                verdict_sha256, payload_path, valid, reject_reason,
                reported_at, received_at,
                input_tokens, output_tokens, cache_read_tokens,
                cache_write_tokens, cost_usd, cost_status
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)",
            params![
                evidence_id,
                idempotency_key,
                task_id,
                fork_id,
                fork_status,
                target_head,
                decision,
                producer_model,
                md_door,
                md_rad,
                reporter_host_id,
                reporter_peer_id,
                verdict_sha256,
                payload_path,
                valid,
                reject_reason,
                reported_at,
                ts,
                telemetry.input_tokens,
                telemetry.output_tokens,
                telemetry.cache_read_tokens,
                telemetry.cache_write_tokens,
                telemetry.cost_usd,
                telemetry.cost_status,
            ],
        )?;
        if !non_blocking_mismatch {
            c.execute(
                "UPDATE tasks
                 SET status = ?1,
                     reworks = ?2,
                     lease_until = ?3,
                     target_head_stage = CASE
                         WHEN ?4 AND (target_head_source IS NULL OR target_head_source != 'human') AND target_head_stage = 'verifying' THEN 'work'
                         ELSE target_head_stage
                     END,
                     updated_at = ?5,
                     version = version + 1
                 WHERE task_id = ?6",
                params![
                    new_status,
                    new_reworks,
                    new_lease,
                    lowers_target_head_stage,
                    ts,
                    task_id
                ],
            )?;
        }
        c.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![task_id, ts, reporter_peer_id, audit_event, audit_detail_json],
        )?;

        let tid = if let Some(spec) = &thread_spec {
            Some(open_auto_thread(
                c,
                &task,
                spec,
                &evidence_id,
                "teamd",
                ts,
            )?)
        } else {
            None
        };
        Ok(tid)
    })?;

    let mut result = json!({
        "ok": valid != 0,
        "idempotent": false,
        "late": false,
        "evidence_id": evidence_id,
        "task_id": task_id,
        "task_status": new_status,
        "valid": valid != 0,
        "reject_reason": reject_reason,
        "payload_path": payload_path,
        "auto_thread_id": auto_thread_id,
        "reworks": new_reworks,
    });
    if non_blocking_mismatch {
        if let Some(obj) = result.as_object_mut() {
            obj.insert("non_blocking".to_string(), json!(true));
            if let Some(msg) = mismatch_message {
                obj.insert("message".to_string(), json!(msg));
            }
            if let Some(expected_head) = non_blocking_head_mismatch {
                obj.insert("expected_target_head".to_string(), json!(expected_head));
                obj.insert("got_target_head".to_string(), json!(target_head));
            }
        }
    }
    Ok(result)
}

/// Store evidence awaiting task-link confirmation without blocking the task or bumping reworks.
///
/// The evidence row is persisted with `valid = 0` and `reject_reason = 'link_unconfirmed'`.
/// Active/non-terminal tasks not yet in `verifying` (or `verified`) are moved to `verifying`.
#[allow(clippy::too_many_arguments)]
pub fn store_unconfirmed_evidence(
    conn: &Connection,
    payload: &Value,
    device: &Value,
    fork_id: &str,
    target_head: &str,
    decision: &str,
    evidence_dir: &Path,
    ts: i64,
) -> Result<Value, EvidenceError> {
    let task_id = payload
        .get("task_id")
        .map(value_to_string)
        .unwrap_or_default()
        .trim()
        .to_string();
    if task_id.is_empty() {
        return Err(EvidenceError::Validation(
            "task_id is required.".to_string(),
        ));
    }
    validate_path_segment("task_id", &task_id)?;

    let reporter_host_id = device
        .get("host_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let member_person_id = device
        .get("person_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let reporter_peer_id = if member_person_id.is_some() {
        reporter_host_id.clone()
    } else {
        first_truthy_string(&[payload.get("reporter_peer_id")])
            .unwrap_or_else(|| reporter_host_id.clone())
    };

    let idempotency_key = resolve_idempotency_key_for_reporter(
        conn,
        &task_id,
        payload,
        member_person_id
            .is_some()
            .then_some(reporter_host_id.as_str()),
    )?;

    let existing_ev: Option<(String, String, i64, Option<String>)> = conn
        .query_row(
            "SELECT evidence_id, task_id, valid, reject_reason
             FROM evidence
             WHERE idempotency_key = ?1
             LIMIT 1",
            params![idempotency_key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    if let Some((existing_id, existing_task_id, existing_valid, existing_reject)) = existing_ev {
        let task_status: Option<String> = conn
            .query_row(
                "SELECT status FROM tasks WHERE task_id = ?1",
                params![existing_task_id],
                |row| row.get(0),
            )
            .optional()?;
        return Ok(json!({
            "ok": true,
            "idempotent": true,
            "evidence_id": existing_id,
            "task_id": existing_task_id,
            "task_status": task_status,
            "valid": existing_valid != 0,
            "reject_reason": existing_reject,
            "pending_link_confirmation": existing_reject.as_deref() == Some("link_unconfirmed"),
        }));
    }

    let task_status: String = conn
        .query_row(
            "SELECT status FROM tasks WHERE task_id = ?1",
            params![task_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| EvidenceError::NotFound(format!("Task not found: {task_id}")))?;

    let empty_obj = Value::Object(Map::new());
    let verdict = match payload.get("verdict") {
        Some(v) if v.is_object() => v,
        _ => &empty_obj,
    };
    let fork_status =
        first_truthy_string(&[payload.get("fork_status")]).unwrap_or_else(|| "ok".to_string());
    let producer_model = verdict
        .get("producer_model")
        .filter(|v| !v.is_null())
        .map(value_to_string);
    let reported_at = payload
        .get("reported_at")
        .and_then(value_as_i64)
        .filter(|&v| v != 0)
        .unwrap_or(ts);
    let verdict_sha256 = canonical_verdict_sha256(verdict);
    let telemetry = extract_telemetry(payload);

    let evidence_id = db::new_id("EV-");
    let payload_path = write_payload_atomic(evidence_dir, &task_id, &evidence_id, payload)?;

    let move_to_verifying =
        task_status != "verifying" && task_status != "verified" && !TERMINAL_STATES.contains(&task_status.as_str());
    let next_status = if move_to_verifying {
        "verifying".to_string()
    } else {
        task_status.clone()
    };

    let audit_detail = json!({
        "evidence_id": evidence_id,
        "fork_id": fork_id,
        "target_head": target_head,
        "decision": decision,
        "host_id": reporter_host_id,
        "from": task_status,
        "to": next_status,
    })
    .to_string();

    db::with_transaction(conn, |c| {
        c.execute(
            "INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status,
                target_head, decision, producer_model, merge_danger_door,
                merge_danger_rad, reporter_host_id, reporter_peer_id,
                verdict_sha256, payload_path, valid, reject_reason,
                reported_at, received_at,
                input_tokens, output_tokens, cache_read_tokens,
                cache_write_tokens, cost_usd, cost_status
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, NULL, ?9, ?10, ?11, ?12, 0, 'link_unconfirmed', ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
            params![
                evidence_id,
                idempotency_key,
                task_id,
                fork_id,
                fork_status,
                target_head,
                decision,
                producer_model,
                reporter_host_id,
                reporter_peer_id,
                verdict_sha256,
                payload_path,
                reported_at,
                ts,
                telemetry.input_tokens,
                telemetry.output_tokens,
                telemetry.cache_read_tokens,
                telemetry.cache_write_tokens,
                telemetry.cost_usd,
                telemetry.cost_status,
            ],
        )?;
        if move_to_verifying {
            c.execute(
                "UPDATE tasks SET status = 'verifying', updated_at = ?1, version = version + 1 WHERE task_id = ?2",
                params![ts, task_id],
            )?;
        }
        c.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, ?3, 'evidence_link_unconfirmed', ?4)",
            params![task_id, ts, reporter_peer_id, audit_detail],
        )?;
        Ok(())
    })?;

    Ok(json!({
        "ok": true,
        "idempotent": false,
        "evidence_id": evidence_id,
        "task_id": task_id,
        "task_status": next_status,
        "valid": false,
        "reject_reason": "link_unconfirmed",
        "pending_link_confirmation": true,
        "payload_path": payload_path,
    }))
}

/// Return all pending `link_unconfirmed` evidence rows for `task_id` with parsed payload JSON.
pub fn list_pending_link_evidence(
    conn: &Connection,
    task_id: &str,
) -> Result<Vec<Value>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT evidence_id, idempotency_key, task_id, fork_id, fork_status,
                target_head, decision, producer_model, merge_danger_door,
                merge_danger_rad, reporter_host_id, reporter_peer_id,
                verdict_sha256, payload_path, valid, reject_reason,
                reported_at, received_at,
                input_tokens, output_tokens, cache_read_tokens,
                cache_write_tokens, cost_usd, cost_status,
                link_reviewed_by, link_reviewed_at
         FROM evidence
         WHERE task_id = ?1
           AND valid = 0
           AND reject_reason = 'link_unconfirmed'
         ORDER BY received_at DESC, evidence_id DESC",
    )?;
    let rows = stmt
        .query_map(params![task_id], evidence_row_to_json)?
        .collect::<Result<Vec<_>, _>>()?;

    let mut out = Vec::with_capacity(rows.len());
    for mut item in rows {
        let parsed_payload = item
            .get("payload_path")
            .and_then(Value::as_str)
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .unwrap_or(Value::Null);
        if let Some(obj) = item.as_object_mut() {
            obj.insert("payload".to_string(), parsed_payload);
        }
        out.push(item);
    }
    Ok(out)
}

/// Dismiss a pending `link_unconfirmed` evidence row while leaving the task in `verifying`.
pub fn dismiss_unconfirmed_evidence(
    conn: &Connection,
    task_id: &str,
    evidence_id: &str,
    actor: &str,
    ts: i64,
) -> Result<Value, DbError> {
    db::with_transaction(conn, |c| {
        let row: Option<(i64, Option<String>)> = c
            .query_row(
                "SELECT valid, reject_reason FROM evidence WHERE evidence_id = ?1 AND task_id = ?2",
                params![evidence_id, task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((valid, reject_reason)) = row else {
            return Err(DbError::NotFound(format!(
                "Evidence {evidence_id} not found for task {task_id}"
            )));
        };
        if valid != 0 || reject_reason.as_deref() != Some("link_unconfirmed") {
            return Err(DbError::Conflict(format!(
                "Evidence {evidence_id} is not pending link confirmation."
            )));
        }

        c.execute(
            "UPDATE evidence
             SET reject_reason = 'link_dismissed',
                 link_reviewed_by = ?1,
                 link_reviewed_at = ?2
             WHERE evidence_id = ?3 AND task_id = ?4",
            params![actor, ts, evidence_id, task_id],
        )?;
        let detail = json!({
            "evidence_id": evidence_id,
            "actor": actor,
        })
        .to_string();
        c.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, ?3, 'evidence_link_dismissed', ?4)",
            params![task_id, ts, actor, detail],
        )?;
        Ok(json!({
            "ok": true,
            "evidence_id": evidence_id,
            "task_id": task_id,
            "valid": false,
            "reject_reason": "link_dismissed",
            "link_reviewed_by": actor,
            "link_reviewed_at": ts,
        }))
    })
}

/// Mark a pending `link_unconfirmed` evidence row as confirmed and record reviewer metadata.
pub fn mark_unconfirmed_evidence_confirmed(
    conn: &Connection,
    task_id: &str,
    evidence_id: &str,
    actor: &str,
    ts: i64,
) -> Result<Value, DbError> {
    db::with_transaction(conn, |c| {
        let row: Option<(i64, Option<String>)> = c
            .query_row(
                "SELECT valid, reject_reason FROM evidence WHERE evidence_id = ?1 AND task_id = ?2",
                params![evidence_id, task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((valid, reject_reason)) = row else {
            return Err(DbError::NotFound(format!(
                "Evidence {evidence_id} not found for task {task_id}"
            )));
        };
        if valid != 0 || reject_reason.as_deref() != Some("link_unconfirmed") {
            return Err(DbError::Conflict(format!(
                "Evidence {evidence_id} is not pending link confirmation."
            )));
        }

        c.execute(
            "UPDATE evidence
             SET valid = 1,
                 reject_reason = NULL,
                 link_reviewed_by = ?1,
                 link_reviewed_at = ?2
             WHERE evidence_id = ?3 AND task_id = ?4",
            params![actor, ts, evidence_id, task_id],
        )?;
        let detail = json!({
            "evidence_id": evidence_id,
            "actor": actor,
        })
        .to_string();
        c.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, ?3, 'evidence_link_confirmed', ?4)",
            params![task_id, ts, actor, detail],
        )?;
        Ok(json!({
            "ok": true,
            "evidence_id": evidence_id,
            "task_id": task_id,
            "valid": true,
            "reject_reason": Value::Null,
            "link_reviewed_by": actor,
            "link_reviewed_at": ts,
        }))
    })
}

/// Return all submitted evidence records for a given task, newest first.
pub fn list_task_evidence(conn: &Connection, task_id: &str) -> Result<Vec<Value>, EvidenceError> {
    let mut stmt = conn.prepare(
        "SELECT evidence_id, idempotency_key, task_id, fork_id, fork_status,
                target_head, decision, producer_model, merge_danger_door,
                merge_danger_rad, reporter_host_id, reporter_peer_id,
                verdict_sha256, payload_path, valid, reject_reason,
                reported_at, received_at,
                input_tokens, output_tokens, cache_read_tokens,
                cache_write_tokens, cost_usd, cost_status,
                link_reviewed_by, link_reviewed_at
         FROM evidence
         WHERE task_id = ?1
         ORDER BY received_at DESC, evidence_id DESC",
    )?;
    let rows = stmt
        .query_map(params![task_id], evidence_row_to_json)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Return a single evidence record by `evidence_id`, or `None` if not found.
pub fn get_evidence(conn: &Connection, evidence_id: &str) -> Result<Option<Value>, EvidenceError> {
    let row = conn
        .query_row(
            "SELECT evidence_id, idempotency_key, task_id, fork_id, fork_status,
                    target_head, decision, producer_model, merge_danger_door,
                    merge_danger_rad, reporter_host_id, reporter_peer_id,
                    verdict_sha256, payload_path, valid, reject_reason,
                    reported_at, received_at,
                    input_tokens, output_tokens, cache_read_tokens,
                    cache_write_tokens, cost_usd, cost_status,
                    link_reviewed_by, link_reviewed_at
             FROM evidence
             WHERE evidence_id = ?1
             LIMIT 1",
            params![evidence_id],
            evidence_row_to_json,
        )
        .optional()?;
    Ok(row)
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

struct TaskSnapshot {
    task_id: String,
    project_id: String,
    area_id: String,
    milestone_id: Option<String>,
    title: String,
    status: String,
    fork_id: Option<String>,
    target_head: Option<String>,
    target_head_stage: Option<String>,
    target_head_source: Option<String>,
    assignee_id: Option<String>,
    reworks: i64,
    lease_until: Option<i64>,
}

struct AutoThreadSpec {
    kind: &'static str,
    severity: &'static str,
    title: String,
    body: String,
}

fn device_row_to_json(row: &Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "host_id": row.get::<_, String>(0)?,
        "display_name": row.get::<_, String>(1)?,
        "tailscale_ip": row.get::<_, Option<String>>(2)?,
        "token_hash": row.get::<_, String>(3)?,
        "status": row.get::<_, String>(4)?,
        "last_seen_at": row.get::<_, Option<i64>>(5)?,
        "created_at": row.get::<_, i64>(6)?,
        "person_id": row.get::<_, Option<String>>(7)?,
    }))
}

struct ExtractedTelemetry {
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    cost_usd: f64,
    cost_status: String,
}

fn value_as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        _ => None,
    }
}

fn extract_telemetry(payload: &Value) -> ExtractedTelemetry {
    let Some(t) = payload.get("telemetry").and_then(Value::as_object) else {
        return ExtractedTelemetry {
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: 0.0,
            cost_status: "unknown".to_string(),
        };
    };

    let input_tokens = t
        .get("input_tokens")
        .and_then(value_as_i64)
        .unwrap_or(0)
        .max(0);
    let output_tokens = t
        .get("output_tokens")
        .and_then(value_as_i64)
        .unwrap_or(0)
        .max(0);
    let cache_read_tokens = t
        .get("cache_read_tokens")
        .and_then(value_as_i64)
        .unwrap_or(0)
        .max(0);
    let cache_write_tokens = t
        .get("cache_write_tokens")
        .and_then(value_as_i64)
        .unwrap_or(0)
        .max(0);
    let cost_usd = t
        .get("cost_usd")
        .and_then(value_as_f64)
        .filter(|&v| v >= 0.0)
        .unwrap_or(0.0);
    let cost_status = t
        .get("cost_status")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "unknown".to_string());

    ExtractedTelemetry {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cost_usd,
        cost_status,
    }
}

fn evidence_row_to_json(row: &Row<'_>) -> rusqlite::Result<Value> {
    let valid_int: i64 = row.get(14)?;
    let input_tokens: i64 = row.get(18)?;
    let output_tokens: i64 = row.get(19)?;
    let cache_read_tokens: i64 = row.get(20)?;
    let cache_write_tokens: i64 = row.get(21)?;
    let cost_usd: f64 = row.get(22)?;
    let cost_status: String = row.get(23)?;
    let link_reviewed_by: Option<String> = row.get(24)?;
    let link_reviewed_at: Option<i64> = row.get(25)?;
    Ok(json!({
        "evidence_id": row.get::<_, String>(0)?,
        "idempotency_key": row.get::<_, String>(1)?,
        "task_id": row.get::<_, String>(2)?,
        "fork_id": row.get::<_, String>(3)?,
        "fork_status": row.get::<_, String>(4)?,
        "target_head": row.get::<_, String>(5)?,
        "decision": row.get::<_, String>(6)?,
        "producer_model": row.get::<_, Option<String>>(7)?,
        "merge_danger_door": row.get::<_, Option<String>>(8)?,
        "merge_danger_rad": row.get::<_, Option<String>>(9)?,
        "reporter_host_id": row.get::<_, String>(10)?,
        "reporter_peer_id": row.get::<_, String>(11)?,
        "verdict_sha256": row.get::<_, String>(12)?,
        "payload_path": row.get::<_, String>(13)?,
        "valid": valid_int != 0,
        "reject_reason": row.get::<_, Option<String>>(15)?,
        "reported_at": row.get::<_, i64>(16)?,
        "received_at": row.get::<_, i64>(17)?,
        "telemetry": {
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
            "cache_read_tokens": cache_read_tokens,
            "cache_write_tokens": cache_write_tokens,
            "cost_usd": cost_usd,
            "cost_status": cost_status,
        },
        "link_reviewed_by": link_reviewed_by,
        "link_reviewed_at": link_reviewed_at,
    }))
}

fn canonicalize_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<&String, Value> = map
                .iter()
                .map(|(k, v)| (k, canonicalize_json(v)))
                .collect();
            let mut out = Map::new();
            for (k, v) in sorted {
                out.insert(k.clone(), v);
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(canonicalize_json).collect()),
        other => other.clone(),
    }
}

pub fn canonical_verdict_sha256(verdict: &Value) -> String {
    let canonical = canonicalize_json(verdict);
    let encoded = serde_json::to_string(&canonical).unwrap_or_else(|_| "{}".to_string());
    let mut hasher = Sha256::new();
    hasher.update(encoded.as_bytes());
    hex::encode(hasher.finalize())
}

fn validate_path_segment(label: &str, value: &str) -> Result<(), EvidenceError> {
    if value.is_empty()
        || value == "."
        || value == ".."
        || value.contains('/')
        || value.contains('\\')
        || value.contains('\0')
        || value.contains(':')
        || value.contains("..")
    {
        return Err(EvidenceError::Validation(format!(
            "Invalid {label}: must be a single safe path segment."
        )));
    }
    Ok(())
}

pub fn write_payload_atomic(
    evidence_dir: &Path,
    task_id: &str,
    evidence_id: &str,
    payload: &Value,
) -> Result<String, EvidenceError> {
    validate_path_segment("task_id", task_id)?;
    validate_path_segment("evidence_id", evidence_id)?;
    let task_dir = evidence_dir.join(task_id);
    fs::create_dir_all(&task_dir)?;
    let target_path = task_dir.join(format!("{evidence_id}.json"));
    let tmp_path = task_dir.join(format!(".{evidence_id}.{}.tmp", std::process::id()));
    let serialized = serde_json::to_string_pretty(payload)
        .map_err(|e| EvidenceError::Validation(format!("Failed to serialize payload: {e}")))?;

    {
        let mut file = File::create(&tmp_path)?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp_path, &target_path)?;
    Ok(target_path.to_string_lossy().into_owned())
}

fn validate_merge_danger(verdict: &Value) -> (bool, Option<String>, Option<String>) {
    let Some(md) = verdict.get("merge_danger").and_then(Value::as_object) else {
        return (false, None, None);
    };
    let door_val = md.get("door");
    let door_str = door_val.and_then(Value::as_str);
    let Some(door) = door_str.filter(|d| VALID_DOORS.contains(d)) else {
        return (false, door_str.map(ToString::to_string), None);
    };
    let Some(blast_radius) = md.get("blast_radius").and_then(Value::as_str) else {
        return (false, Some(door.to_string()), None);
    };
    let stripped = blast_radius.trim();
    let char_len = stripped.chars().count();
    if !(1..=MAX_BLAST_RADIUS_LEN).contains(&char_len) {
        let truncated = if stripped.is_empty() {
            None
        } else {
            Some(stripped.chars().take(MAX_BLAST_RADIUS_LEN).collect())
        };
        return (false, Some(door.to_string()), truncated);
    }
    (true, Some(door.to_string()), Some(stripped.to_string()))
}

fn format_findings(verdict: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(reason) = verdict.get("reason").and_then(Value::as_str) {
        let trimmed = reason.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_string());
        }
    }
    if let Some(findings) = verdict.get("findings").and_then(Value::as_array) {
        if !findings.is_empty() {
            let rendered: Vec<String> = findings
                .iter()
                .map(|item| match item {
                    Value::String(s) => s.clone(),
                    Value::Object(_) => serde_json::to_string(item).unwrap_or_default(),
                    other => other.to_string(),
                })
                .collect();
            parts.push(format!("Findings: {}", rendered.join("; ")));
        }
    }
    if parts.is_empty() {
        "Automated verification triggered human review.".to_string()
    } else {
        parts.join("\n")
    }
}

fn open_auto_thread(
    conn: &Connection,
    task: &TaskSnapshot,
    spec: &AutoThreadSpec,
    evidence_id: &str,
    actor: &str,
    ts: i64,
) -> Result<String, DbError> {
    if spec.kind == "blocker" {
        let existing: Option<String> = conn
            .query_row(
                "SELECT thread_id FROM threads
                 WHERE task_id = ?1
                   AND kind = 'blocker'
                   AND status IN ('open', 'needs_human')
                 LIMIT 1",
                params![task.task_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(thread_id) = existing {
            conn.execute(
                "INSERT INTO thread_comments (
                    comment_id, thread_id, author, body, mentions, evidence_ref, created_at
                ) VALUES (?1, ?2, ?3, ?4, '[]', ?5, ?6)",
                params![db::new_id("CMT-"), thread_id, actor, spec.body, evidence_id, ts],
            )?;
            conn.execute(
                "UPDATE threads SET updated_at = ?1 WHERE thread_id = ?2",
                params![ts, thread_id],
            )?;
            return Ok(thread_id);
        }
    }

    let thread_id = db::new_id("THR-");
    let related_areas = json!([task.area_id]).to_string();
    conn.execute(
        "INSERT INTO threads (
            thread_id, project_id, area_id, related_areas, milestone_id,
            task_id, kind, severity, status, title, created_by,
            created_at, updated_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'needs_human', ?9, 'teamd', ?10, ?11)",
        params![
            thread_id,
            task.project_id,
            task.area_id,
            related_areas,
            task.milestone_id,
            task.task_id,
            spec.kind,
            spec.severity,
            spec.title,
            ts,
            ts,
        ],
    )?;
    conn.execute(
        "INSERT INTO thread_comments (
            comment_id, thread_id, author, body, mentions, evidence_ref, created_at
        ) VALUES (?1, ?2, ?3, ?4, '[]', ?5, ?6)",
        params![db::new_id("CMT-"), thread_id, actor, spec.body, evidence_id, ts],
    )?;
    Ok(thread_id)
}

fn value_to_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn value_as_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn first_truthy_string(candidates: &[Option<&Value>]) -> Option<String> {
    for cand in candidates {
        let Some(val) = cand else {
            continue;
        };
        match val {
            Value::Null => continue,
            Value::Bool(false) => continue,
            Value::String(s) if s.trim().is_empty() => continue,
            Value::String(s) => return Some(s.trim().to_string()),
            Value::Number(n) if n.as_i64() == Some(0) => continue,
            other => return Some(other.to_string()),
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Unit tests (porting tests/test_evidence.py + Bearer auth & get_evidence)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seed::seed_demo_data;
    use std::path::PathBuf;

    struct TestEnv {
        root: PathBuf,
        evidence_dir: PathBuf,
        conn: Connection,
        task_id: String,
        fork_id: String,
        target_head: String,
    }

    impl TestEnv {
        fn new(label: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "teamd_evidence_test_{label}_{}_{}",
                std::process::id(),
                db::new_id("")
            ));
            fs::create_dir_all(&root).unwrap();
            let db_path = root.join("teamd_evidence_test.db");
            let evidence_dir = root.join("evidence");
            let conn = db::connect(&db_path).unwrap();
            db::init_db(&conn).unwrap();
            seed_demo_data(&conn, true).unwrap();

            let task_id = "T-EV-01".to_string();
            let fork_id = "fk_ev_01_current".to_string();
            let target_head = "abcdef1234567890abcdef1234567890abcdef12".to_string();
            let ts: i64 = 1_730_000_000_000;
            db::with_transaction(&conn, |c| {
                c.execute(
                    "INSERT INTO tasks (
                        task_id, project_id, milestone_id, area_id, title,
                        priority, assignee_id, status, attempt, fork_id,
                        target_head, branch, reworks, created_by, created_at, updated_at
                    ) VALUES (
                        ?1, 'peers-bridge', 'M1', 'api', '증거 검증 테스트 과제',
                        'P1', 'a1-coder', 'verifying', 1, ?2, ?3, 'task/T-EV-01', 0,
                        'human', ?4, ?5
                    )",
                    params![task_id, fork_id, target_head, ts, ts],
                )?;
                Ok(())
            })
            .unwrap();

            Self {
                root,
                evidence_dir,
                conn,
                task_id,
                fork_id,
                target_head,
            }
        }

        fn make_payload(&self) -> Value {
            json!({
                "schema": 2,
                "task_id": self.task_id,
                "fork_id": self.fork_id,
                "fork_status": "ok",
                "target_head": self.target_head,
                "verdict": {
                    "schema_version": 1,
                    "fork_id": self.fork_id,
                    "target_head": self.target_head,
                    "decision": "pass",
                    "reason": "All checks passed.",
                    "findings": [],
                    "checked_commands": ["cargo test -p teamd-core"],
                    "artifacts": ["crates/teamd-core/src/evidence.rs"],
                    "merge_danger": {
                        "door": "two-way",
                        "blast_radius": "Isolated module addition; easily reversible."
                    },
                    "producer_model": "openai/gpt-5.4"
                },
                "assignee_model": "anthropic/claude-opus-4",
                "reporter_peer_id": "a1-verifier",
                "reported_at": 1_730_000_001_000_i64
            })
        }
    }

    impl Drop for TestEnv {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn test_normalize_model_family_and_heads_match() {
        assert_eq!(
            normalize_model_family(Some("anthropic/claude-opus-4")).as_deref(),
            Some("claude")
        );
        assert_eq!(
            normalize_model_family(Some("google/gemini-2.5-pro")).as_deref(),
            Some("gemini")
        );
        assert_eq!(
            normalize_model_family(Some("openai/gpt-5.4")).as_deref(),
            Some("gpt")
        );
        assert_eq!(
            normalize_model_family(Some("zhipu/glm-4")).as_deref(),
            Some("glm")
        );
        assert_eq!(
            normalize_model_family(Some("deepseek-r1")).as_deref(),
            Some("deepseek")
        );
        assert_eq!(
            normalize_model_family(Some("qwen2.5-coder")).as_deref(),
            Some("qwen")
        );
        assert_eq!(
            normalize_model_family(Some("meta/llama-3.3-70b")).as_deref(),
            Some("llama")
        );
        assert_eq!(
            normalize_model_family(Some("mistral-large")).as_deref(),
            Some("mistral")
        );
        assert_eq!(
            normalize_model_family(Some("xai/grok-3")).as_deref(),
            Some("grok")
        );
        assert_eq!(
            normalize_model_family(Some("cognition/devin-v2")).as_deref(),
            Some("swe")
        );
        assert_eq!(
            normalize_model_family(Some("swe-agent-1.0")).as_deref(),
            Some("swe")
        );
        assert_eq!(
            normalize_model_family(Some("custom/phi3-mini")).as_deref(),
            Some("phi3")
        );
        assert_eq!(normalize_model_family(None), None);
        assert_eq!(normalize_model_family(Some("   ")), None);

        let target = "abcdef1234567890abcdef1234567890abcdef12";
        assert!(heads_match(Some(target), Some(target)));
        assert!(heads_match(Some("abcdef1"), Some(target)));
        assert!(heads_match(Some(target), Some("ABCDEF123")));
        assert!(!heads_match(Some("abcdef"), Some(target))); // < 7 chars
        assert!(!heads_match(Some("1234567"), Some(target)));
        assert!(!heads_match(None, Some(target)));
    }

    #[test]
    fn test_valid_two_way_pass_and_idempotent_replay() {
        let env = TestEnv::new("two_way_pass");
        let payload = env.make_payload();

        let res1 = submit_evidence(
            &env.conn,
            &payload,
            Some("Bearer dev-token-a1-demo"),
            &env.evidence_dir,
            false,
            Some(1_730_000_002_000),
        )
        .unwrap();

        assert_eq!(res1["ok"], json!(true));
        assert_eq!(res1["idempotent"], json!(false));
        assert_eq!(res1["valid"], json!(true));
        assert_eq!(res1["task_status"], json!("verified"));
        assert!(res1["auto_thread_id"].is_null());
        assert_eq!(evidence_result_status_code(&res1), 200);

        let disk_path = PathBuf::from(res1["payload_path"].as_str().unwrap());
        assert!(disk_path.exists());
        assert_eq!(
            disk_path.parent().unwrap().file_name().unwrap(),
            env.task_id.as_str()
        );
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(&disk_path).unwrap()).unwrap();
        assert_eq!(saved["task_id"], json!(env.task_id));

        let audits = db::list_task_audit(&env.conn, &env.task_id).unwrap();
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0]["event"], json!("evidence_verified"));

        let ev_list = list_task_evidence(&env.conn, &env.task_id).unwrap();
        assert_eq!(ev_list.len(), 1);
        assert_eq!(ev_list[0]["valid"], json!(true));

        let ev_one = get_evidence(&env.conn, res1["evidence_id"].as_str().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(ev_one["evidence_id"], res1["evidence_id"]);
        assert_eq!(ev_one["valid"], json!(true));

        // Idempotent replay should return cached result without duplicating audit or evidence
        let res2 = submit_evidence(
            &env.conn,
            &payload,
            Some("Bearer dev-token-a1-demo"),
            &env.evidence_dir,
            false,
            Some(1_730_000_003_000),
        )
        .unwrap();
        assert_eq!(res2["ok"], json!(true));
        assert_eq!(res2["idempotent"], json!(true));
        assert_eq!(res2["evidence_id"], res1["evidence_id"]);
        assert_eq!(res2["task_status"], json!("verified"));
        assert_eq!(evidence_result_status_code(&res2), 200);
        assert_eq!(db::list_task_audit(&env.conn, &env.task_id).unwrap().len(), 1);
        assert_eq!(list_task_evidence(&env.conn, &env.task_id).unwrap().len(), 1);
    }

    #[test]
    fn test_one_way_pass_auto_opens_risk_needs_human_thread() {
        let env = TestEnv::new("one_way_risk");
        let mut payload = env.make_payload();
        payload["verdict"]["merge_danger"] = json!({
            "door": "one-way",
            "blast_radius": "Drops legacy column in production SQLite."
        });

        let res = ingest_evidence(
            &env.conn,
            &payload,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap();
        assert_eq!(res["ok"], json!(true));
        assert_eq!(res["task_status"], json!("verified"));
        let thread_id = res["auto_thread_id"].as_str().expect("risk thread expected");

        let detail = db::get_thread_detail(&env.conn, thread_id).unwrap();
        let thread = &detail["thread"];
        assert_eq!(thread["kind"], json!("risk"));
        assert_eq!(thread["severity"], json!("warn"));
        assert_eq!(thread["status"], json!("needs_human"));
        assert_eq!(thread["area_id"], json!("api"));
        assert_eq!(thread["task_id"], json!(env.task_id));
    }

    #[test]
    fn test_missing_merge_danger_rejected_and_blocks_task() {
        let env = TestEnv::new("missing_md");
        let mut payload = env.make_payload();
        payload["verdict"].as_object_mut().unwrap().remove("merge_danger");

        let res = ingest_evidence(
            &env.conn,
            &payload,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap();
        assert_eq!(res["ok"], json!(false));
        assert_eq!(res["valid"], json!(false));
        assert_eq!(res["reject_reason"], json!("missing_or_invalid_merge_danger"));
        assert_eq!(res["task_status"], json!("blocked"));
        assert_eq!(evidence_result_status_code(&res), 422);

        let thread_id = res["auto_thread_id"]
            .as_str()
            .expect("blocker thread expected");
        let thread = &db::get_thread_detail(&env.conn, thread_id).unwrap()["thread"];
        assert_eq!(thread["kind"], json!("blocker"));
        assert_eq!(thread["status"], json!("needs_human"));
    }

    #[test]
    fn test_same_model_family_rejected_and_blocks_task() {
        let env = TestEnv::new("same_family");
        let mut payload = env.make_payload();
        payload["assignee_model"] = json!("anthropic/claude-opus-4");
        payload["verdict"]["producer_model"] = json!("claude-sonnet-4-5");

        let res = ingest_evidence(
            &env.conn,
            &payload,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap();
        assert_eq!(res["ok"], json!(false));
        assert_eq!(res["valid"], json!(false));
        assert_eq!(res["reject_reason"], json!("same_model_family"));
        assert_eq!(res["task_status"], json!("blocked"));
        assert_eq!(evidence_result_status_code(&res), 422);
    }

    #[test]
    fn test_phase2_cross_device_verification() {
        let env = TestEnv::new("cross_device");
        let mut same_host_payload = env.make_payload();
        same_host_payload["idempotency_key"] = json!("idem-same-host");

        let res_fail = ingest_evidence(
            &env.conn,
            &same_host_payload,
            "dev-token-a1-demo",
            &env.evidence_dir,
            true,
            None,
        )
        .unwrap();
        assert_eq!(res_fail["ok"], json!(false));
        assert_eq!(res_fail["valid"], json!(false));
        assert_eq!(res_fail["reject_reason"], json!("same_device_verifier"));
        assert_eq!(res_fail["task_status"], json!("blocked"));

        db::with_transaction(&env.conn, |c| {
            c.execute(
                "UPDATE tasks SET status = 'verifying' WHERE task_id = ?1",
                params![env.task_id],
            )?;
            Ok(())
        })
        .unwrap();

        let mut diff_host_payload = env.make_payload();
        diff_host_payload["idempotency_key"] = json!("idem-diff-host");
        diff_host_payload["reporter_peer_id"] = json!("mac-verifier");

        let res_ok = ingest_evidence(
            &env.conn,
            &diff_host_payload,
            "dev-token-mac-demo",
            &env.evidence_dir,
            true,
            None,
        )
        .unwrap();
        assert_eq!(res_ok["ok"], json!(true));
        assert_eq!(res_ok["valid"], json!(true));
        assert_eq!(res_ok["task_status"], json!("verified"));
    }

    #[test]
    fn test_rework_once_stays_running_then_twice_blocks_with_findings() {
        let env = TestEnv::new("rework_twice");
        let mut p1 = env.make_payload();
        p1["idempotency_key"] = json!("rework-1");
        p1["verdict"]["decision"] = json!("rework");
        p1["verdict"]["reason"] = json!("Missing edge case test.");
        p1["verdict"]["findings"] = json!(["Add null check in parser"]);

        let r1 = ingest_evidence(
            &env.conn,
            &p1,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap();
        assert_eq!(r1["ok"], json!(true));
        assert_eq!(r1["task_status"], json!("running"));
        assert_eq!(r1["reworks"], json!(1));
        assert!(r1["auto_thread_id"].is_null());

        let audits1 = db::list_task_audit(&env.conn, &env.task_id).unwrap();
        assert_eq!(audits1.last().unwrap()["event"], json!("rework"));

        let mut p2 = env.make_payload();
        p2["idempotency_key"] = json!("rework-2");
        p2["verdict"]["decision"] = json!("rework");
        p2["verdict"]["reason"] = json!("Still failing boundary check.");
        p2["verdict"]["findings"] = json!(["Handle empty payload"]);

        let r2 = ingest_evidence(
            &env.conn,
            &p2,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap();
        assert_eq!(r2["ok"], json!(true));
        assert_eq!(r2["task_status"], json!("blocked"));
        assert_eq!(r2["reworks"], json!(2));
        let thread_id = r2["auto_thread_id"].as_str().unwrap();

        let detail = db::get_thread_detail(&env.conn, thread_id).unwrap();
        assert_eq!(detail["thread"]["kind"], json!("blocker"));
        assert_eq!(detail["thread"]["status"], json!("needs_human"));
        assert!(detail["comments"][0]["body"]
            .as_str()
            .unwrap()
            .contains("Handle empty payload"));
    }

    #[test]
    fn test_fail_and_human_decisions_block_immediately() {
        let env = TestEnv::new("fail_human");
        let mut payload = env.make_payload();
        payload["verdict"]["decision"] = json!("fail");
        payload["verdict"]["reason"] = json!("Security regression detected.");
        payload["verdict"]["findings"] = json!(["SQL injection vector"]);

        let res = ingest_evidence(
            &env.conn,
            &payload,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap();
        assert_eq!(res["ok"], json!(true));
        assert_eq!(res["task_status"], json!("blocked"));
        assert!(res["auto_thread_id"].is_string());
    }

    #[test]
    fn test_late_evidence_for_old_fork_id_preserves_task_state() {
        let env = TestEnv::new("late_evidence");
        db::with_transaction(&env.conn, |c| {
            c.execute(
                "UPDATE tasks SET status = 'running' WHERE task_id = ?1",
                params![env.task_id],
            )?;
            Ok(())
        })
        .unwrap();

        let mut stale = env.make_payload();
        stale["fork_id"] = json!("fk_old_reassigned");
        stale["verdict"]["fork_id"] = json!("fk_old_reassigned");

        let res = ingest_evidence(
            &env.conn,
            &stale,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap();
        assert_eq!(res["ok"], json!(false));
        assert_eq!(res["late"], json!(true));
        assert_eq!(res["valid"], json!(false));
        assert_eq!(res["reject_reason"], json!("late_evidence"));
        assert_eq!(res["task_status"], json!("running"));
        assert_eq!(evidence_result_status_code(&res), 200);

        let task = db::get_task(&env.conn, &env.task_id).unwrap().unwrap();
        assert_eq!(task["status"], json!("running"));
        assert_eq!(task["fork_id"], json!(env.fork_id));

        let audits = db::list_task_audit(&env.conn, &env.task_id).unwrap();
        assert_eq!(audits.last().unwrap()["event"], json!("late_evidence"));
    }

    #[test]
    fn test_same_verdict_for_another_task_is_not_a_replay() {
        let env = TestEnv::new("two_tasks");
        env.conn
            .execute(
                "INSERT INTO tasks (task_id, project_id, milestone_id, area_id, title, status,
                                    created_by, created_at, updated_at)
                 VALUES ('T-EV-02', 'peers-bridge', 'M1', 'api', 'second', 'verifying', 'human', 1, 1)",
                [],
            )
            .unwrap();
        let submit = |task_id: &str| {
            let mut payload = env.make_payload();
            payload["task_id"] = json!(task_id);
            let token = "dev-token-a1-demo";
            ingest_evidence(&env.conn, &payload, token, &env.evidence_dir, false, None).unwrap()
        };
        for task_id in [env.task_id.as_str(), "T-EV-02"] {
            let first = submit(task_id);
            assert_eq!(first["task_id"], json!(task_id));
            assert_eq!(first["idempotent"], json!(false));
            assert_eq!(first["task_status"], json!("verified"));
            let replay = submit(task_id);
            assert_eq!(replay["idempotent"], json!(true));
            assert_eq!(replay["evidence_id"], first["evidence_id"]);
        }
    }

    #[test]
    fn test_restarted_blocked_task_accepts_evidence_of_its_next_run() {
        let env = TestEnv::new("restart");
        let mut payload = env.make_payload();
        payload["verdict"]["decision"] = json!("fail");
        let token = "dev-token-a1-demo";
        ingest_evidence(&env.conn, &payload, token, &env.evidence_dir, false, None).unwrap();

        let to = |status: &str| {
            db::transition_task(&env.conn, &env.task_id, status, "a1-coder", None, None, None).unwrap()
        };
        // A person who overrules the verdict keeps the run, a new start does not.
        assert_eq!(to("verifying")["fork_id"], json!(env.fork_id));
        to("blocked");
        assert_eq!(to("running")["fork_id"], Value::Null);
    }

    #[test]
    fn test_requeued_task_accepts_evidence_of_its_next_run() {
        let env = TestEnv::new("next_run");
        let submit = |fork_id: &str, decision: &str| {
            let mut payload = env.make_payload();
            payload["fork_id"] = json!(fork_id);
            payload["verdict"]["fork_id"] = json!(fork_id);
            payload["verdict"]["decision"] = json!(decision);
            let token = "dev-token-a1-demo";
            ingest_evidence(&env.conn, &payload, token, &env.evidence_dir, false, None).unwrap()
        };
        assert_eq!(submit(&env.fork_id, "fail")["task_status"], json!("blocked"));

        // A person puts the task back in the queue, and the next run starts.
        let transition = |status: &str| {
            db::transition_task(&env.conn, &env.task_id, status, "human", None, None, None).unwrap()
        };
        assert_eq!(transition("queued")["fork_id"], Value::Null);
        let audits = db::list_task_audit(&env.conn, &env.task_id).unwrap();
        assert_eq!(audits.last().unwrap()["detail"]["previous_fork_id"], json!(env.fork_id));
        transition("dispatched");
        let beat = crate::state_machine::record_heartbeat(
            &env.conn, &env.task_id, "a1", "a1-coder", Some("fk_second"), None, "coding", None,
        )
        .unwrap();
        assert_eq!(beat["fork_id"], json!("fk_second"));

        assert_eq!(submit(&env.fork_id, "pass")["reject_reason"], json!("late_evidence"));
        assert_eq!(submit("fk_second", "pass")["task_status"], json!("verified"));
    }

    #[test]
    fn test_evidence_for_closed_task_is_archived_without_reopening_it() {
        let env = TestEnv::new("closed_task");
        for status in TERMINAL_STATES {
            for decision in ["pass", "rework", "fail"] {
                db::transition_task(&env.conn, &env.task_id, status, "human", None, None, None)
                    .unwrap();
                let mut payload = env.make_payload();
                payload["idempotency_key"] = json!(format!("closed:{status}:{decision}"));
                payload["verdict"]["decision"] = json!(decision);

                let res = ingest_evidence(
                    &env.conn,
                    &payload,
                    "dev-token-a1-demo",
                    &env.evidence_dir,
                    false,
                    None,
                )
                .unwrap();
                assert_eq!(res["late"], json!(true), "{status}/{decision}");
                assert_eq!(res["reject_reason"], json!("late_evidence"));
                assert_eq!(res["task_status"], json!(status));
                assert_eq!(evidence_result_status_code(&res), 200);

                let task = db::get_task(&env.conn, &env.task_id).unwrap().unwrap();
                assert_eq!(task["status"], json!(status), "{status}/{decision}");
                assert_eq!(task["reworks"], json!(0));
                let audits = db::list_task_audit(&env.conn, &env.task_id).unwrap();
                assert_eq!(audits.last().unwrap()["event"], json!("late_evidence"));
            }
        }
        let archived = list_task_evidence(&env.conn, &env.task_id).unwrap();
        assert_eq!(archived.len(), 9);
    }

    #[test]
    fn test_rework_verdict_starts_a_fresh_running_lease() {
        let env = TestEnv::new("rework_lease");
        let now: i64 = 1_730_000_002_000;
        env.conn
            .execute(
                "UPDATE tasks SET lease_until = ?1 WHERE task_id = ?2",
                params![now + 1, env.task_id],
            )
            .unwrap();

        let mut payload = env.make_payload();
        payload["verdict"]["decision"] = json!("rework");
        ingest_evidence(
            &env.conn,
            &payload,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            Some(now),
        )
        .unwrap();

        let task = db::get_task(&env.conn, &env.task_id).unwrap().unwrap();
        assert_eq!(task["status"], json!("running"));
        assert_eq!(
            task["lease_until"],
            json!(now + crate::state_machine::TTL_RUNNING_CODING_MS)
        );
    }

    #[test]
    fn test_invalid_revoked_token_and_host_mismatch_raise_auth_error() {
        let env = TestEnv::new("auth_errors");
        let payload = env.make_payload();

        // Bad Bearer header & bad token -> 401
        let err_missing = authenticate_device(&env.conn, None).unwrap_err();
        assert_eq!(err_missing.status_code(), 401);

        let err_bad_scheme =
            authenticate_device(&env.conn, Some("Basic dev-token-a1-demo")).unwrap_err();
        assert_eq!(err_bad_scheme.status_code(), 401);

        let err1 = ingest_evidence(
            &env.conn,
            &payload,
            "wrong-token",
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap_err();
        assert_eq!(err1.status_code(), 401);

        // Revoke a1 device
        db::with_transaction(&env.conn, |c| {
            c.execute("UPDATE devices SET status = 'revoked' WHERE host_id = 'a1'", [])?;
            Ok(())
        })
        .unwrap();
        assert!(authenticate_device_token(&env.conn, "dev-token-a1-demo")
            .unwrap()
            .is_none());
        let err2 = submit_evidence(
            &env.conn,
            &payload,
            Some("Bearer dev-token-a1-demo"),
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap_err();
        assert_eq!(err2.status_code(), 401);

        // Host mismatch with active mac token -> 403
        let mut mismatch_payload = env.make_payload();
        mismatch_payload["reporter_host_id"] = json!("a1");
        let err3 = submit_evidence(
            &env.conn,
            &mismatch_payload,
            Some("Bearer dev-token-mac-demo"),
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap_err();
        assert_eq!(err3.status_code(), 403);
    }

    #[test]
    fn test_offline_device_accepts_valid_key_and_rejects_invalid_or_revoked() {
        let env = TestEnv::new("offline_key_auth");

        // Owner device marked offline with valid non-revoked key -> accepted.
        env.conn
            .execute("UPDATE devices SET status = 'offline' WHERE host_id = 'a1'", [])
            .unwrap();
        let dev = authenticate_device(&env.conn, Some("Bearer dev-token-a1-demo"))
            .expect("offline device with valid key must authenticate");
        assert_eq!(dev["host_id"], json!("a1"));
        assert_eq!(dev["status"], json!("offline"));

        // Wrong or empty token for offline device -> 401.
        let err_wrong = authenticate_device(&env.conn, Some("Bearer wrong-token")).unwrap_err();
        assert_eq!(err_wrong.status_code(), 401);
        let err_empty = authenticate_device(&env.conn, Some("Bearer ")).unwrap_err();
        assert_eq!(err_empty.status_code(), 401);

        // Unknown non-active/non-offline status -> 401 (fail closed).
        env.conn
            .execute(
                "UPDATE devices SET status = 'suspended' WHERE host_id = 'a1'",
                [],
            )
            .unwrap();
        assert_eq!(
            authenticate_device(&env.conn, Some("Bearer dev-token-a1-demo"))
                .unwrap_err()
                .status_code(),
            401
        );

        // Offline device with empty token_hash -> 401.
        env.conn
            .execute(
                "UPDATE devices SET status = 'offline', token_hash = '' WHERE host_id = 'a1'",
                [],
            )
            .unwrap();
        assert_eq!(
            authenticate_device(&env.conn, Some("Bearer dev-token-a1-demo"))
                .unwrap_err()
                .status_code(),
            401
        );

        // Revoked device with old token hash still present -> 401.
        let a1_hash = hash_token("dev-token-a1-demo");
        env.conn
            .execute(
                "UPDATE devices SET status = 'revoked', token_hash = ?1 WHERE host_id = 'a1'",
                params![a1_hash],
            )
            .unwrap();
        assert_eq!(
            authenticate_device(&env.conn, Some("Bearer dev-token-a1-demo"))
                .unwrap_err()
                .status_code(),
            401
        );

        // Member device marked offline with active person and valid member token -> accepted.
        let inv = db::create_person_and_invite(
            &env.conn,
            "Alex",
            &["peers-bridge".to_string()],
            Some(10),
        )
        .unwrap();
        let joined = db::redeem_person_invite(
            &env.conn,
            inv["code"].as_str().unwrap(),
            "Alex Laptop",
            Some(20),
        )
        .unwrap();
        let member_tok = joined["token"].as_str().unwrap();
        let member_host = joined["host_id"].as_str().unwrap();
        let member_person = joined["person_id"].as_str().unwrap();

        env.conn
            .execute(
                "UPDATE devices SET status = 'offline' WHERE host_id = ?1",
                params![member_host],
            )
            .unwrap();
        let member_dev = authenticate_device(&env.conn, Some(&format!("Bearer {member_tok}")))
            .expect("offline member device with valid key must authenticate");
        assert_eq!(member_dev["host_id"], json!(member_host));
        assert_eq!(member_dev["status"], json!("offline"));

        // Wrong token for offline member device -> 401.
        assert_eq!(
            authenticate_device(
                &env.conn,
                Some(&format!("Bearer {}wrong", db::MEMBER_TOKEN_PREFIX))
            )
            .unwrap_err()
            .status_code(),
            401
        );

        // Removed person's offline device -> 401.
        env.conn
            .execute(
                "UPDATE people SET status = 'removed' WHERE person_id = ?1",
                params![member_person],
            )
            .unwrap();
        assert_eq!(
            authenticate_device(&env.conn, Some(&format!("Bearer {member_tok}")))
                .unwrap_err()
                .status_code(),
            401
        );

        // Active person but revoked member device -> 401.
        env.conn
            .execute(
                "UPDATE people SET status = 'active' WHERE person_id = ?1",
                params![member_person],
            )
            .unwrap();
        env.conn
            .execute(
                "UPDATE devices SET status = 'revoked' WHERE host_id = ?1",
                params![member_host],
            )
            .unwrap();
        assert_eq!(
            authenticate_device(&env.conn, Some(&format!("Bearer {member_tok}")))
                .unwrap_err()
                .status_code(),
            401
        );
    }

    #[test]
    fn test_target_head_mismatch_and_empty_pass_evidence() {
        let env = TestEnv::new("head_and_empty_pass");
        env.conn
            .execute(
                "UPDATE tasks SET target_head_source = 'human' WHERE task_id = ?1",
                params![env.task_id],
            )
            .unwrap();

        let mut bad_head = env.make_payload();
        bad_head["idempotency_key"] = json!("bad-head");
        bad_head["target_head"] = json!("deadbeefdeadbeef");
        bad_head["verdict"]["target_head"] = json!("deadbeefdeadbeef");

        let r1 = ingest_evidence(
            &env.conn,
            &bad_head,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap();
        assert_eq!(r1["valid"], json!(false));
        assert_eq!(r1["reject_reason"], json!("target_head_mismatch"));
        assert_eq!(r1["task_status"], json!("blocked"));
        assert_eq!(evidence_result_status_code(&r1), 422);

        let mut empty_cmds = env.make_payload();
        empty_cmds["idempotency_key"] = json!("empty-cmds");
        empty_cmds["verdict"]["checked_commands"] = json!([]);

        let r2 = ingest_evidence(
            &env.conn,
            &empty_cmds,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap();
        assert_eq!(r2["valid"], json!(false));
        assert_eq!(r2["reject_reason"], json!("missing_pass_evidence"));
        assert_eq!(r2["task_status"], json!("blocked"));
        assert_eq!(evidence_result_status_code(&r2), 422);
    }

    #[test]
    fn test_validation_not_found_and_blocker_thread_deduplication() {
        let env = TestEnv::new("edge_cases");

        // 400 on missing task_id (with no fork_id fallback)
        let mut missing_tid = env.make_payload();
        missing_tid["task_id"] = json!("   ");
        missing_tid["fork_id"] = json!("");
        missing_tid["verdict"]["fork_id"] = json!("");
        let err_400 = submit_evidence(
            &env.conn,
            &missing_tid,
            Some("Bearer dev-token-a1-demo"),
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap_err();
        assert_eq!(err_400.status_code(), 400);

        // 404 on unknown task_id
        let mut unknown_tid = env.make_payload();
        unknown_tid["task_id"] = json!("T-DOES-NOT-EXIST");
        let err_404 = submit_evidence(
            &env.conn,
            &unknown_tid,
            Some("Bearer dev-token-a1-demo"),
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap_err();
        assert_eq!(err_404.status_code(), 404);

        // Over-500-char Korean blast_radius rejected -> opens blocker thread
        let mut long_rad = env.make_payload();
        long_rad["idempotency_key"] = json!("long-rad");
        long_rad["verdict"]["merge_danger"] = json!({
            "door": "two-way",
            "blast_radius": "가".repeat(MAX_BLAST_RADIUS_LEN + 1)
        });
        let r1 = ingest_evidence(
            &env.conn,
            &long_rad,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            Some(1_730_000_010_000),
        )
        .unwrap();
        assert_eq!(r1["reject_reason"], json!("missing_or_invalid_merge_danger"));
        let tid1 = r1["auto_thread_id"].as_str().unwrap().to_string();

        // Second rejection (missing producer_model) deduplicates into the same blocker thread
        let mut no_producer = env.make_payload();
        no_producer["idempotency_key"] = json!("no-producer");
        no_producer["verdict"]
            .as_object_mut()
            .unwrap()
            .remove("producer_model");
        let r2 = ingest_evidence(
            &env.conn,
            &no_producer,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            Some(1_730_000_020_000),
        )
        .unwrap();
        assert_eq!(r2["reject_reason"], json!("missing_producer_model"));
        assert_eq!(r2["auto_thread_id"].as_str(), Some(tid1.as_str()));

        let detail = db::get_thread_detail(&env.conn, &tid1).unwrap();
        assert_eq!(detail["comments"].as_array().unwrap().len(), 2);

        // Invalid decision rejected
        let mut bad_dec = env.make_payload();
        bad_dec["idempotency_key"] = json!("bad-dec");
        bad_dec["verdict"]["decision"] = json!("ship_it");
        let r3 = ingest_evidence(
            &env.conn,
            &bad_dec,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            Some(1_730_000_030_000),
        )
        .unwrap();
        assert_eq!(r3["reject_reason"], json!("invalid_decision"));
    }

    #[test]
    fn test_evidence_telemetry_persistence_defaults_late_and_aggregation() {
        let env = TestEnv::new("telemetry_persist");

        // 1) Valid pass evidence with explicit telemetry
        let mut p1 = env.make_payload();
        p1["idempotency_key"] = json!("telem-1");
        p1["telemetry"] = json!({
            "input_tokens": 4200,
            "output_tokens": 950,
            "cache_read_tokens": 1100,
            "cache_write_tokens": 150,
            "cost_usd": 0.085,
            "cost_status": "reported"
        });
        let r1 = ingest_evidence(
            &env.conn,
            &p1,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            Some(1_730_000_100_000),
        )
        .unwrap();
        assert_eq!(r1["valid"], json!(true));

        // 2) Evidence without telemetry -> defaults safely to 0 / 0.0 / "unknown"
        let mut p2 = env.make_payload();
        p2["idempotency_key"] = json!("telem-2");
        p2["verdict"]["decision"] = json!("rework");
        let r2 = ingest_evidence(
            &env.conn,
            &p2,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            Some(1_730_000_200_000),
        )
        .unwrap();
        assert_eq!(r2["valid"], json!(true));

        // 3) Late evidence with estimated telemetry -> also persisted
        let mut p3 = env.make_payload();
        p3["idempotency_key"] = json!("telem-3-late");
        p3["fork_id"] = json!("fk_old_fork");
        p3["verdict"]["fork_id"] = json!("fk_old_fork");
        p3["telemetry"] = json!({
            "input_tokens": 800,
            "output_tokens": 250,
            "cache_read_tokens": 0,
            "cache_write_tokens": 50,
            "cost_usd": 0.015,
            "cost_status": "estimated"
        });
        let r3 = ingest_evidence(
            &env.conn,
            &p3,
            "dev-token-a1-demo",
            &env.evidence_dir,
            false,
            Some(1_730_000_300_000),
        )
        .unwrap();
        assert_eq!(r3["late"], json!(true));

        // Verify list_task_evidence returns telemetry on every row (newest first)
        let rows = list_task_evidence(&env.conn, &env.task_id).unwrap();
        assert_eq!(rows.len(), 3);

        assert_eq!(rows[0]["telemetry"]["input_tokens"], json!(800));
        assert_eq!(rows[0]["telemetry"]["output_tokens"], json!(250));
        assert_eq!(rows[0]["telemetry"]["cache_write_tokens"], json!(50));
        assert!((rows[0]["telemetry"]["cost_usd"].as_f64().unwrap() - 0.015).abs() < 1e-9);
        assert_eq!(rows[0]["telemetry"]["cost_status"], json!("estimated"));

        assert_eq!(rows[1]["telemetry"]["input_tokens"], json!(0));
        assert_eq!(rows[1]["telemetry"]["output_tokens"], json!(0));
        assert_eq!(rows[1]["telemetry"]["cost_usd"], json!(0.0));
        assert_eq!(rows[1]["telemetry"]["cost_status"], json!("unknown"));

        assert_eq!(rows[2]["telemetry"]["input_tokens"], json!(4200));
        assert_eq!(rows[2]["telemetry"]["output_tokens"], json!(950));
        assert_eq!(rows[2]["telemetry"]["cache_read_tokens"], json!(1100));
        assert_eq!(rows[2]["telemetry"]["cache_write_tokens"], json!(150));
        assert!((rows[2]["telemetry"]["cost_usd"].as_f64().unwrap() - 0.085).abs() < 1e-9);
        assert_eq!(rows[2]["telemetry"]["cost_status"], json!("reported"));

        // Verify get_evidence also includes telemetry
        let ev1 = get_evidence(&env.conn, r1["evidence_id"].as_str().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(ev1["telemetry"]["input_tokens"], json!(4200));
        assert_eq!(ev1["telemetry"]["cost_status"], json!("reported"));

        // Verify db::get_telemetry_summary aggregates across all persisted rows
        let summary = db::get_telemetry_summary(&env.conn, Some("peers-bridge")).unwrap();
        assert_eq!(summary["total_input_tokens"], json!(5000));
        assert_eq!(summary["total_output_tokens"], json!(1200));
        assert_eq!(summary["total_cache_tokens"], json!(1300));
        assert!((summary["total_cost_usd"].as_f64().unwrap() - 0.10).abs() < 1e-9);
        assert_eq!(summary["evidence_count"], json!(3));
        assert_eq!(summary["cost_known_count"], json!(2));

        // Unrelated project sees zeroes
        let empty = db::get_telemetry_summary(&env.conn, Some("other-project")).unwrap();
        assert_eq!(empty["evidence_count"], json!(0));
        assert_eq!(empty["total_input_tokens"], json!(0));
        assert_eq!(empty["total_cost_usd"], json!(0.0));
    }

    #[test]
    fn test_resolve_task_id_by_fork_single_match_and_normalized_payload() {
        let env = TestEnv::new("fork_lookup_single");
        assert_eq!(
            resolve_task_id_by_fork(&env.conn, &env.fork_id).unwrap(),
            env.task_id
        );

        // Empty task_id resolves via top-level fork_id and writes normalized task_id to disk
        let mut empty_tid = env.make_payload();
        empty_tid["task_id"] = json!("");
        let res = submit_evidence(
            &env.conn,
            &empty_tid,
            Some("Bearer dev-token-a1-demo"),
            &env.evidence_dir,
            false,
            Some(1_730_000_002_000),
        )
        .unwrap();
        assert_eq!(res["ok"], json!(true));
        assert_eq!(res["valid"], json!(true));
        assert_eq!(res["idempotent"], json!(false));
        assert_eq!(res["task_id"], json!(env.task_id));
        assert_eq!(res["task_status"], json!("verified"));

        let disk_path = PathBuf::from(res["payload_path"].as_str().unwrap());
        assert_eq!(
            disk_path.parent().unwrap().file_name().unwrap(),
            env.task_id.as_str()
        );
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(&disk_path).unwrap()).unwrap();
        assert_eq!(saved["task_id"], json!(env.task_id));

        // Omitted task_id with verdict.fork_id only hits the same idempotent record
        let mut omitted_tid = env.make_payload();
        omitted_tid.as_object_mut().unwrap().remove("task_id");
        omitted_tid.as_object_mut().unwrap().remove("fork_id");
        let replay = submit_evidence(
            &env.conn,
            &omitted_tid,
            Some("Bearer dev-token-a1-demo"),
            &env.evidence_dir,
            false,
            Some(1_730_000_003_000),
        )
        .unwrap();
        assert_eq!(replay["ok"], json!(true));
        assert_eq!(replay["idempotent"], json!(true));
        assert_eq!(replay["evidence_id"], res["evidence_id"]);
        assert_eq!(replay["task_id"], json!(env.task_id));
        assert_eq!(list_task_evidence(&env.conn, &env.task_id).unwrap().len(), 1);
    }

    #[test]
    fn test_resolve_task_id_by_fork_not_found_and_empty_both() {
        let env = TestEnv::new("fork_lookup_missing");

        // Zero matching fork_id -> 404
        let err_missing_fork = resolve_task_id_by_fork(&env.conn, "fk_no_such_task").unwrap_err();
        assert_eq!(err_missing_fork.status_code(), 404);

        let mut unknown_fork = env.make_payload();
        unknown_fork.as_object_mut().unwrap().remove("task_id");
        unknown_fork["fork_id"] = json!("fk_no_such_task");
        unknown_fork["verdict"]["fork_id"] = json!("fk_no_such_task");
        let err_ingest_404 = submit_evidence(
            &env.conn,
            &unknown_fork,
            Some("Bearer dev-token-a1-demo"),
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap_err();
        assert_eq!(err_ingest_404.status_code(), 404);

        // Both task_id and fork_id empty -> exact existing 400 error
        let mut both_empty = env.make_payload();
        both_empty["task_id"] = json!("   ");
        both_empty["fork_id"] = json!("");
        both_empty["verdict"]["fork_id"] = json!("");
        let err_400 = submit_evidence(
            &env.conn,
            &both_empty,
            Some("Bearer dev-token-a1-demo"),
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap_err();
        assert_eq!(err_400.status_code(), 400);
        assert_eq!(err_400.to_string(), "task_id is required.");
    }

    #[test]
    fn test_resolve_task_id_by_fork_ambiguous_fails_closed() {
        let env = TestEnv::new("fork_lookup_ambiguous");
        env.conn
            .execute(
                "INSERT INTO tasks (
                    task_id, project_id, milestone_id, area_id, title,
                    status, fork_id, created_by, created_at, updated_at
                ) VALUES (
                    'T-EV-DUP', 'peers-bridge', 'M1', 'api', 'duplicate fork task',
                    'verifying', ?1, 'human', 1, 1
                )",
                params![env.fork_id],
            )
            .unwrap();

        let err_helper = resolve_task_id_by_fork(&env.conn, &env.fork_id).unwrap_err();
        assert_eq!(err_helper.status_code(), 409);
        assert!(err_helper.to_string().contains("ambiguous") || err_helper.to_string().contains("Ambiguous"));
        assert!(err_helper.to_string().contains("task_id is required"));

        let mut payload = env.make_payload();
        payload.as_object_mut().unwrap().remove("task_id");
        let err_ingest = submit_evidence(
            &env.conn,
            &payload,
            Some("Bearer dev-token-a1-demo"),
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap_err();
        assert_eq!(err_ingest.status_code(), 409);

        // Neither task was mutated and no evidence was persisted
        assert!(list_task_evidence(&env.conn, &env.task_id).unwrap().is_empty());
        assert!(list_task_evidence(&env.conn, "T-EV-DUP").unwrap().is_empty());
        assert!(!env.evidence_dir.exists());
    }

    #[test]
    fn test_evidence_verdict_ingestion_increments_task_version() {
        let env = TestEnv::new("verdict_increments_version");
        let v_before: i64 = env
            .conn
            .query_row(
                "SELECT version FROM tasks WHERE task_id = ?1",
                params![env.task_id],
                |r| r.get(0),
            )
            .unwrap();
        let payload = env.make_payload();
        let res = submit_evidence(
            &env.conn,
            &payload,
            Some("Bearer dev-token-a1-demo"),
            &env.evidence_dir,
            false,
            None,
        )
        .unwrap();
        assert_eq!(res["ok"], true);
        let v_after: i64 = env
            .conn
            .query_row(
                "SELECT version FROM tasks WHERE task_id = ?1",
                params![env.task_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(v_after, v_before + 1);
    }
}
