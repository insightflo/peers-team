//! Invited people, single-use join links, project-scoped sharing, and removal.
//!
//! Devices with `person_id IS NULL` belong to the hub owner. Invited people receive
//! project-scoped credentials stored with the [`MEMBER_TOKEN_MARK`] hash prefix.

use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{generate_urlsafe_token, hash_token, new_id, now_ms, with_transaction, DbError};

/// Prefix on raw bearer tokens issued to invited-member devices.
pub const MEMBER_TOKEN_PREFIX: &str = "ptm_";

/// Hash-storage prefix separating member device token hashes from owner device hashes.
pub const MEMBER_TOKEN_MARK: &str = "ptm:";

/// Prefix on raw web session tokens issued to invited people (`teamd_me_session`).
pub const PERSON_SESSION_TOKEN_PREFIX: &str = "pts_";

/// Default lifetime of a web session for an invited person (30 days in ms).
pub const PERSON_SESSION_TTL_MS: i64 = 30 * 86_400_000;

/// Lifetime of a single-use person invite link (7 days).
pub const PERSON_INVITE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;

const GENERIC_INVITE_ERR: &str = "Invalid or expired invite link.";

/// Hash a member device token with the [`MEMBER_TOKEN_MARK`] prefix.
pub fn hash_member_token(raw_token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw_token.as_bytes());
    format!("{MEMBER_TOKEN_MARK}{}", hex::encode(hasher.finalize()))
}

fn hash_invite_code(raw_code: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw_code.trim().as_bytes());
    hex::encode(hasher.finalize())
}

fn generate_member_host_id(display_name: &str) -> String {
    let slug: String = display_name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('-');
    let prefix = if trimmed.is_empty() {
        "member".to_string()
    } else {
        trimmed.chars().take(18).collect()
    };
    let suffix: String = generate_urlsafe_token()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(6)
        .collect();
    format!("m-{prefix}-{suffix}")
}

fn validate_project_ids(conn: &Connection, project_ids: &[String]) -> Result<Vec<String>, DbError> {
    let mut out: Vec<String> = Vec::new();
    for raw in project_ids {
        let pid = raw.trim();
        if pid.is_empty() {
            continue;
        }
        let exists: Option<String> = conn
            .query_row(
                "SELECT project_id FROM projects WHERE project_id = ?1",
                [pid],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(DbError::NotFound(format!("Project not found: {pid}")));
        }
        if !out.iter().any(|existing| existing == pid) {
            out.push(pid.to_string());
        }
    }
    if out.is_empty() {
        return Err(DbError::Validation(
            "Select at least one project to share.".to_string(),
        ));
    }
    Ok(out)
}

fn insert_invite_tx(
    conn: &Connection,
    person_id: &str,
    ts: i64,
) -> Result<(String, String, i64), DbError> {
    conn.execute(
        "UPDATE person_invites
         SET revoked_at = ?1
         WHERE person_id = ?2 AND used_at IS NULL AND revoked_at IS NULL",
        params![ts, person_id],
    )?;
    let invite_id = new_id("INV-");
    let raw_code = generate_urlsafe_token();
    let code_hash = hash_invite_code(&raw_code);
    let expires_at = ts.saturating_add(PERSON_INVITE_TTL_MS);
    conn.execute(
        "INSERT INTO person_invites (
            invite_id, person_id, code_hash, expires_at, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![invite_id, person_id, code_hash, expires_at, ts],
    )?;
    Ok((invite_id, raw_code, expires_at))
}

fn is_blank_name_char(c: char) -> bool {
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

fn has_forbidden_name_char(c: char) -> bool {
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

fn validate_person_name<'a>(raw: &'a str, label: &str) -> Result<&'a str, DbError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().all(is_blank_name_char) {
        return Err(DbError::Validation(format!("{label}을 입력해 주세요.")));
    }
    if name.chars().count() > 80 {
        return Err(DbError::Validation(format!(
            "{label}은 80자 이하로 입력해 주세요."
        )));
    }
    if name.chars().any(has_forbidden_name_char) {
        return Err(DbError::Validation(format!(
            "{label}에 제어 문자나 보이지 않는 서식 문자를 포함할 수 없습니다."
        )));
    }
    Ok(name)
}

/// Create an invited person, grant initial projects, and issue a 7-day single-use invite code.
pub fn create_person_and_invite(
    conn: &Connection,
    display_name: &str,
    project_ids: &[String],
    ts: Option<i64>,
) -> Result<Value, DbError> {
    let name = validate_person_name(display_name, "표시 이름")?;
    let validated_projects = validate_project_ids(conn, project_ids)?;
    let now = ts.unwrap_or_else(now_ms);
    let person_id = new_id("PER-");

    let (invite_id, code, expires_at) = with_transaction(conn, |tx| {
        tx.execute(
            "INSERT INTO people (person_id, display_name, status, created_at)
             VALUES (?1, ?2, 'active', ?3)",
            params![person_id, name, now],
        )?;
        for pid in &validated_projects {
            tx.execute(
                "INSERT INTO person_projects (person_id, project_id, granted_at)
                 VALUES (?1, ?2, ?3)",
                params![person_id, pid, now],
            )?;
        }
        insert_invite_tx(tx, &person_id, now)
    })?;

    Ok(json!({
        "person_id": person_id,
        "display_name": name,
        "status": "active",
        "project_ids": validated_projects,
        "invite_id": invite_id,
        "code": code,
        "expires_at": expires_at,
    }))
}

/// Revoke any unused invite for `person_id` and issue a fresh 7-day single-use link.
pub fn regenerate_person_invite(
    conn: &Connection,
    person_id: &str,
    ts: Option<i64>,
) -> Result<Value, DbError> {
    let now = ts.unwrap_or_else(now_ms);
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM people WHERE person_id = ?1",
            [person_id],
            |r| r.get(0),
        )
        .optional()?;
    match status.as_deref() {
        None => return Err(DbError::NotFound(format!("Person not found: {person_id}"))),
        Some("active") => {}
        Some(_) => {
            return Err(DbError::Conflict(
                "Cannot create an invite for a removed person.".to_string(),
            ))
        }
    }
    let (invite_id, code, expires_at) =
        with_transaction(conn, |tx| insert_invite_tx(tx, person_id, now))?;
    Ok(json!({
        "invite_id": invite_id,
        "person_id": person_id,
        "code": code,
        "expires_at": expires_at,
    }))
}

type InviteRow = (String, String, String, i64, Option<i64>, Option<i64>, String);

fn load_valid_invite(
    conn: &Connection,
    raw_code: &str,
    now: i64,
) -> Result<(String, String, String, i64), DbError> {
    let code = raw_code.trim();
    if code.is_empty() {
        return Err(DbError::NotFound(GENERIC_INVITE_ERR.to_string()));
    }
    let code_hash = hash_invite_code(code);
    let row: Option<InviteRow> = conn
        .query_row(
            "SELECT i.invite_id, i.person_id, p.display_name, i.expires_at,
                    i.used_at, i.revoked_at, p.status
             FROM person_invites i
             JOIN people p ON p.person_id = i.person_id
             WHERE i.code_hash = ?1
             LIMIT 1",
            [code_hash],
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
        .optional()?;
    let Some((invite_id, person_id, display_name, expires_at, used_at, revoked_at, status)) = row
    else {
        return Err(DbError::NotFound(GENERIC_INVITE_ERR.to_string()));
    };
    if status != "active" || used_at.is_some() || revoked_at.is_some() || expires_at <= now {
        return Err(DbError::NotFound(GENERIC_INVITE_ERR.to_string()));
    }
    Ok((invite_id, person_id, display_name, expires_at))
}

fn list_person_project_summaries(conn: &Connection, person_id: &str) -> Result<Vec<Value>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT pr.project_id, pr.name, pr.repo
         FROM person_projects pp
         JOIN projects pr ON pr.project_id = pp.project_id
         WHERE pp.person_id = ?1
         ORDER BY pr.project_id",
    )?;
    let rows = stmt
        .query_map([person_id], |r| {
            Ok(json!({
                "project_id": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "repo": r.get::<_, String>(2)?,
            }))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Preview the person and shared projects for a valid invite code.
///
/// Returns the same generic error for unknown, used, expired, or revoked codes.
pub fn preview_person_invite(
    conn: &Connection,
    raw_code: &str,
    ts: Option<i64>,
) -> Result<Value, DbError> {
    let now = ts.unwrap_or_else(now_ms);
    let (_invite_id, person_id, display_name, expires_at) = load_valid_invite(conn, raw_code, now)?;
    let projects = list_person_project_summaries(conn, &person_id)?;
    Ok(json!({
        "person_id": person_id,
        "display_name": display_name,
        "projects": projects,
        "expires_at": expires_at,
    }))
}

/// Consume a single-use invite code and register a project-scoped member device.
///
/// Returns the same generic error for unknown, used, expired, or revoked codes.
pub fn redeem_person_invite(
    conn: &Connection,
    raw_code: &str,
    computer_name: &str,
    ts: Option<i64>,
) -> Result<Value, DbError> {
    let comp = validate_person_name(computer_name, "컴퓨터 이름")?;
    let now = ts.unwrap_or_else(now_ms);
    let raw_token = format!("{MEMBER_TOKEN_PREFIX}{}", generate_urlsafe_token());
    let token_hash = hash_member_token(&raw_token);

    with_transaction(conn, |tx| {
        let (invite_id, person_id, person_name, _expires_at) =
            load_valid_invite(tx, raw_code, now)?;
        let mut host_id = generate_member_host_id(comp);
        while tx
            .query_row(
                "SELECT 1 FROM devices WHERE host_id = ?1",
                [&host_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            host_id = generate_member_host_id(comp);
        }
        tx.execute(
            "INSERT INTO devices (
                host_id, display_name, tailscale_ip, token_hash, status, last_seen_at, created_at, person_id
             ) VALUES (?1, ?2, NULL, ?3, 'active', ?4, ?4, ?5)",
            params![host_id, comp, token_hash, now, person_id],
        )?;
        tx.execute(
            "INSERT INTO members (
                peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at
             ) VALUES (?1, ?1, ?1, ?2, 'coder', '[]', 1, 1, ?3)",
            params![host_id, comp, now],
        )?;
        let changed = tx.execute(
            "UPDATE person_invites
             SET used_at = ?1, used_by_host = ?2
             WHERE invite_id = ?3 AND used_at IS NULL AND revoked_at IS NULL",
            params![now, host_id, invite_id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(GENERIC_INVITE_ERR.to_string()));
        }
        let projects = list_person_project_summaries(tx, &person_id)?;
        Ok(json!({
            "person_id": person_id,
            "person_name": person_name,
            "host_id": host_id,
            "display_name": comp,
            "token": raw_token,
            "projects": projects,
        }))
    })
}

fn generate_person_session_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("{PERSON_SESSION_TOKEN_PREFIX}{}", hex::encode(bytes))
}

/// Create a 30-day web session for an active invited person.
///
/// Only the SHA-256 hex digest of the raw token is persisted in `person_sessions`.
pub fn create_person_session(
    conn: &Connection,
    person_id: &str,
    now_ms: i64,
) -> Result<(String, Value), DbError> {
    let person_row: Option<(String, String)> = conn
        .query_row(
            "SELECT display_name, status FROM people WHERE person_id = ?1",
            [person_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((display_name, status)) = person_row else {
        return Err(DbError::NotFound(format!("Person not found: {person_id}")));
    };
    if status != "active" {
        return Err(DbError::Conflict(
            "Cannot create a session for a removed person.".to_string(),
        ));
    }

    let raw_token = generate_person_session_token();
    let token_hash = hash_token(&raw_token);
    let expires_at = now_ms.saturating_add(PERSON_SESSION_TTL_MS);
    conn.execute(
        "INSERT INTO person_sessions (token_hash, person_id, created_at, expires_at, revoked_at)
         VALUES (?1, ?2, ?3, ?4, NULL)",
        params![token_hash, person_id, now_ms, expires_at],
    )?;
    let allowed_projects = person_allowed_projects(conn, person_id)?;
    Ok((
        raw_token,
        json!({
            "person_id": person_id,
            "display_name": display_name,
            "allowed_projects": allowed_projects,
            "created_at": now_ms,
            "expires_at": expires_at,
            "revoked_at": Value::Null,
        }),
    ))
}

/// Authenticate a raw `teamd_me_session` token against `person_sessions`.
///
/// Verifies SHA-256 hash match, not revoked, not expired, and `people.status == 'active'`,
/// returning live `allowed_projects` so share changes take effect immediately.
pub fn authenticate_person_session(
    conn: &Connection,
    raw_token: &str,
    now_ms: i64,
) -> Result<Option<Value>, DbError> {
    let raw = raw_token.trim();
    if raw.is_empty() || !raw.starts_with(PERSON_SESSION_TOKEN_PREFIX) {
        return Ok(None);
    }
    let token_hash = hash_token(raw);
    let row: Option<(String, String, String, i64, i64, Option<i64>)> = conn
        .query_row(
            "SELECT s.person_id, p.display_name, p.status, s.created_at, s.expires_at, s.revoked_at
             FROM person_sessions s
             JOIN people p ON p.person_id = s.person_id
             WHERE s.token_hash = ?1
             LIMIT 1",
            [token_hash],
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
        )
        .optional()?;
    let Some((person_id, display_name, status, created_at, expires_at, revoked_at)) = row else {
        return Ok(None);
    };
    if status != "active" || revoked_at.is_some() || expires_at <= now_ms {
        return Ok(None);
    }
    let allowed_projects = person_allowed_projects(conn, &person_id)?;
    Ok(Some(json!({
        "person_id": person_id,
        "display_name": display_name,
        "allowed_projects": allowed_projects,
        "created_at": created_at,
        "expires_at": expires_at,
    })))
}

/// Revoke a single web session by raw token. Returns `true` iff an active session was revoked.
pub fn revoke_person_session(
    conn: &Connection,
    raw_token: &str,
    now_ms: i64,
) -> Result<bool, DbError> {
    let raw = raw_token.trim();
    if raw.is_empty() {
        return Ok(false);
    }
    let token_hash = hash_token(raw);
    let changed = conn.execute(
        "UPDATE person_sessions
         SET revoked_at = ?1
         WHERE token_hash = ?2 AND revoked_at IS NULL",
        params![now_ms, token_hash],
    )?;
    Ok(changed > 0)
}

/// Revoke all active web sessions belonging to `person_id`.
pub fn revoke_all_person_sessions(
    conn: &Connection,
    person_id: &str,
    now_ms: i64,
) -> Result<usize, DbError> {
    let changed = conn.execute(
        "UPDATE person_sessions
         SET revoked_at = ?1
         WHERE person_id = ?2 AND revoked_at IS NULL",
        params![now_ms, person_id],
    )?;
    Ok(changed)
}

/// Consume a single-use invite code for a web session (`/me`) instead of a device token.
///
/// Marks the invite used, verifies the person is active, inserts only the SHA-256 hash
/// of the new session token into `person_sessions`, and returns `(raw_token, session_meta)`.
pub fn redeem_person_invite_for_web_session(
    conn: &Connection,
    raw_code: &str,
    ts: Option<i64>,
) -> Result<(String, Value), DbError> {
    let now = ts.unwrap_or_else(now_ms);
    with_transaction(conn, |tx| {
        let (invite_id, person_id, display_name, _expires_at) =
            load_valid_invite(tx, raw_code, now)?;
        let changed = tx.execute(
            "UPDATE person_invites
             SET used_at = ?1, used_by_host = 'web'
             WHERE invite_id = ?2 AND used_at IS NULL AND revoked_at IS NULL",
            params![now, invite_id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(GENERIC_INVITE_ERR.to_string()));
        }
        let (raw_token, mut meta) = create_person_session(tx, &person_id, now)?;
        let projects = list_person_project_summaries(tx, &person_id)?;
        if let Some(obj) = meta.as_object_mut() {
            obj.insert("display_name".into(), Value::String(display_name));
            obj.insert("projects".into(), Value::Array(projects));
        }
        Ok((raw_token, meta))
    })
}

/// Return true when at least one active invited person exists.
pub fn has_active_people(conn: &Connection) -> Result<bool, DbError> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM people WHERE status = 'active')",
        [],
        |r| r.get(0),
    )?;
    Ok(exists)
}

/// Return true when `person_id` is active and has access to `project_id`.
pub fn person_can_access_project(
    conn: &Connection,
    person_id: &str,
    project_id: &str,
) -> Result<bool, DbError> {
    let ok: bool = conn.query_row(
        "SELECT EXISTS(
            SELECT 1
            FROM people p
            JOIN person_projects pp ON pp.person_id = p.person_id
            WHERE p.person_id = ?1 AND p.status = 'active' AND pp.project_id = ?2
         )",
        params![person_id, project_id],
        |r| r.get(0),
    )?;
    Ok(ok)
}

/// Return all project IDs shared with an active `person_id`.
pub fn person_allowed_projects(conn: &Connection, person_id: &str) -> Result<Vec<String>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT pp.project_id
         FROM people p
         JOIN person_projects pp ON pp.person_id = p.person_id
         WHERE p.person_id = ?1 AND p.status = 'active'
         ORDER BY pp.project_id",
    )?;
    let rows = stmt
        .query_map([person_id], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn release_person_tasks_tx(
    conn: &Connection,
    person_id: &str,
    only_projects: Option<&[String]>,
    audit_event: &str,
    ts: i64,
) -> Result<usize, DbError> {
    let mut affected = 0usize;

    let mut stmt = conn.prepare("SELECT host_id FROM devices WHERE person_id = ?1")?;
    let hosts: Vec<String> = stmt
        .query_map([person_id], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for host in hosts {
        affected += release_host_tasks_tx(conn, &host, Some(person_id), only_projects, audit_event, ts)?;
    }

    // Also release active tasks assigned directly to this person as a human assignee.
    let mut hstmt = conn.prepare(
        "SELECT task_id, project_id, status
         FROM tasks
         WHERE assignee_kind = 'human'
           AND assignee_person_id = ?1
           AND status IN ('queued', 'dispatched', 'accepted', 'running', 'blocked')",
    )?;
    let human_rows: Vec<(String, String, String)> = hstmt
        .query_map([person_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    for (task_id, proj_id, status) in human_rows {
        if let Some(filter) = only_projects {
            if !filter.iter().any(|p| p == &proj_id) {
                continue;
            }
        }
        let next_status = if matches!(status.as_str(), "blocked" | "queued") {
            status.as_str()
        } else {
            "queued"
        };
        if matches!(status.as_str(), "blocked" | "queued") {
            conn.execute(
                "UPDATE tasks
                 SET assignee_kind = 'agent', assignee_person_id = NULL, assignee_id = NULL,
                     lease_until = NULL, updated_at = ?1, version = version + 1
                 WHERE task_id = ?2",
                params![ts, task_id],
            )?;
        } else {
            conn.execute(
                "UPDATE tasks
                 SET status = 'queued', assignee_kind = 'agent', assignee_person_id = NULL,
                     assignee_id = NULL, lease_until = NULL,
                     fork_id = NULL, fork_id_host = NULL, fork_id_at = NULL,
                     target_head = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head END,
                     target_head_source = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head_source END,
                     target_head_host = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head_host END,
                     target_head_at = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head_at END,
                     target_head_stage = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head_stage END,
                     updated_at = ?1, version = version + 1
                 WHERE task_id = ?2",
                params![ts, task_id],
            )?;
        }
        let detail = json!({
            "from": status,
            "to": next_status,
            "person_id": person_id,
            "assignee_kind": "human",
        })
        .to_string();
        conn.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, 'teamd', ?3, ?4)",
            params![task_id, ts, audit_event, detail],
        )?;
        affected += 1;
    }

    Ok(affected)
}

pub(crate) fn release_host_tasks_tx(
    conn: &Connection,
    host_id: &str,
    person_id: Option<&str>,
    only_projects: Option<&[String]>,
    audit_event: &str,
    ts: i64,
) -> Result<usize, DbError> {
    let mut affected = 0usize;
    let mut tstmt = conn.prepare(
        "SELECT t.task_id, t.project_id, t.status, t.assignee_id
         FROM tasks t
         LEFT JOIN members m ON m.peer_id = t.assignee_id
         WHERE (t.assignee_id = ?1 OR m.host_id = ?1)
           AND (t.assignee_kind IS NULL OR t.assignee_kind != 'human')
           AND t.status IN ('queued', 'requeued', 'dispatched', 'accepted', 'running', 'blocked')",
    )?;
    let rows: Vec<(String, String, String, Option<String>)> = tstmt
        .query_map([host_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    for (task_id, proj_id, status, prev_assignee) in rows {
        if let Some(filter) = only_projects {
            if !filter.iter().any(|p| p == &proj_id) {
                continue;
            }
        }
        let keep_status = matches!(status.as_str(), "queued" | "requeued" | "blocked");
        if keep_status {
            conn.execute(
                "UPDATE tasks SET assignee_id = NULL, lease_until = NULL, updated_at = ?1, version = version + 1
                 WHERE task_id = ?2",
                params![ts, task_id],
            )?;
        } else {
            conn.execute(
                "UPDATE tasks
                 SET status = 'queued', assignee_id = NULL, lease_until = NULL,
                     fork_id = NULL, fork_id_host = NULL, fork_id_at = NULL,
                     target_head = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head END,
                     target_head_source = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head_source END,
                     target_head_host = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head_host END,
                     target_head_at = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head_at END,
                     target_head_stage = CASE WHEN target_head_source IS NULL OR target_head_source != 'human' THEN NULL ELSE target_head_stage END,
                     updated_at = ?1, version = version + 1
                 WHERE task_id = ?2",
                params![ts, task_id],
            )?;
        }
        let mut detail = serde_json::Map::new();
        detail.insert("from".into(), Value::from(status.as_str()));
        detail.insert(
            "to".into(),
            Value::from(if keep_status { status.as_str() } else { "queued" }),
        );
        detail.insert("host_id".into(), Value::from(host_id));
        if let Some(pid) = person_id.filter(|s| !s.is_empty()) {
            detail.insert("person_id".into(), Value::from(pid));
        }
        if let Some(prev) = prev_assignee.as_deref().filter(|s| !s.is_empty()) {
            detail.insert("previous_assignee_id".into(), Value::from(prev));
        }
        conn.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, 'teamd', ?3, ?4)",
            params![task_id, ts, audit_event, Value::Object(detail).to_string()],
        )?;
        affected += 1;
    }
    Ok(affected)
}

/// Replace the shared project list for `person_id`, immediately releasing active tasks in unshared projects.
pub fn set_person_projects(
    conn: &Connection,
    person_id: &str,
    project_ids: &[String],
    ts: Option<i64>,
) -> Result<Value, DbError> {
    let now = ts.unwrap_or_else(now_ms);
    let exists: Option<String> = conn
        .query_row(
            "SELECT status FROM people WHERE person_id = ?1",
            [person_id],
            |r| r.get(0),
        )
        .optional()?;
    match exists.as_deref() {
        None => return Err(DbError::NotFound(format!("Person not found: {person_id}"))),
        Some("active") => {}
        Some(_) => {
            return Err(DbError::Conflict(
                "Cannot change projects for a removed person.".to_string(),
            ))
        }
    }
    let validated = validate_project_ids(conn, project_ids)?;
    let (removed_projects, released_tasks) = with_transaction(conn, |tx| {
        let current = person_allowed_projects(tx, person_id)?;
        let removed: Vec<String> = current
            .into_iter()
            .filter(|pid| !validated.iter().any(|v| v == pid))
            .collect();
        tx.execute("DELETE FROM person_projects WHERE person_id = ?1", [person_id])?;
        for pid in &validated {
            tx.execute(
                "INSERT INTO person_projects (person_id, project_id, granted_at)
                 VALUES (?1, ?2, ?3)",
                params![person_id, pid, now],
            )?;
        }
        let released = if removed.is_empty() {
            0
        } else {
            release_person_tasks_tx(tx, person_id, Some(&removed), "unshared_requeued", now)?
        };
        Ok((removed, released))
    })?;
    Ok(json!({
        "person_id": person_id,
        "project_ids": validated,
        "removed_project_ids": removed_projects,
        "released_tasks": released_tasks,
    }))
}

/// Remove a person: revoke all devices and unused invites, release active tasks, keep history intact.
pub fn remove_person(
    conn: &Connection,
    person_id: &str,
    ts: Option<i64>,
) -> Result<Value, DbError> {
    let now = ts.unwrap_or_else(now_ms);
    let exists: Option<String> = conn
        .query_row(
            "SELECT status FROM people WHERE person_id = ?1",
            [person_id],
            |r| r.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Err(DbError::NotFound(format!("Person not found: {person_id}")));
    }

    let (revoked_devices, revoked_invites, revoked_sessions, released_tasks) =
        with_transaction(conn, |tx| {
            tx.execute(
                "UPDATE people SET status = 'removed', removed_at = ?1 WHERE person_id = ?2",
                params![now, person_id],
            )?;
            let dev_n = tx.execute(
                "UPDATE devices SET token_hash = '', status = 'revoked' WHERE person_id = ?1 AND status != 'revoked'",
                [person_id],
            )?;
            tx.execute(
                "UPDATE members SET active = 0 WHERE host_id IN (SELECT host_id FROM devices WHERE person_id = ?1)",
                [person_id],
            )?;
            let inv_n = tx.execute(
                "UPDATE person_invites
                 SET revoked_at = ?1
                 WHERE person_id = ?2 AND used_at IS NULL AND revoked_at IS NULL",
                params![now, person_id],
            )?;
            let sess_n = revoke_all_person_sessions(tx, person_id, now)?;
            let released =
                release_person_tasks_tx(tx, person_id, None, "person_removed_requeued", now)?;
            Ok((dev_n, inv_n, sess_n, released))
        })?;

    Ok(json!({
        "person_id": person_id,
        "status": "removed",
        "revoked_devices": revoked_devices,
        "revoked_invites": revoked_invites,
        "revoked_sessions": revoked_sessions,
        "released_tasks": released_tasks,
    }))
}

/// List all people (active and removed) with shared projects, devices, and latest invite status.
pub fn list_people(conn: &Connection, ts: Option<i64>) -> Result<Vec<Value>, DbError> {
    let now = ts.unwrap_or_else(now_ms);
    let mut stmt = conn.prepare(
        "SELECT person_id, display_name, status, created_at, removed_at
         FROM people
         ORDER BY status = 'removed', created_at DESC",
    )?;
    let rows: Vec<(String, String, String, i64, Option<i64>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
        .collect::<Result<Vec<_>, _>>()?;

    let mut out = Vec::with_capacity(rows.len());
    for (person_id, display_name, status, created_at, removed_at) in rows {
        let projects = list_person_project_summaries(conn, &person_id)?;
        let mut dstmt = conn.prepare(
            "SELECT host_id, display_name, status, last_seen_at, created_at
             FROM devices
             WHERE person_id = ?1
             ORDER BY created_at DESC",
        )?;
        let devices: Vec<Value> = dstmt
            .query_map([&person_id], |r| {
                Ok(json!({
                    "host_id": r.get::<_, String>(0)?,
                    "display_name": r.get::<_, String>(1)?,
                    "status": r.get::<_, String>(2)?,
                    "last_seen_at": r.get::<_, Option<i64>>(3)?,
                    "created_at": r.get::<_, i64>(4)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let invite: Option<Value> = conn
            .query_row(
                "SELECT invite_id, expires_at, used_at, used_by_host, revoked_at, created_at
                 FROM person_invites
                 WHERE person_id = ?1
                 ORDER BY created_at DESC
                 LIMIT 1",
                [&person_id],
                |r| {
                    let invite_id: String = r.get(0)?;
                    let expires_at: i64 = r.get(1)?;
                    let used_at: Option<i64> = r.get(2)?;
                    let used_by_host: Option<String> = r.get(3)?;
                    let revoked_at: Option<i64> = r.get(4)?;
                    let inv_created_at: i64 = r.get(5)?;
                    let state = if used_at.is_some() {
                        "used"
                    } else if revoked_at.is_some() {
                        "revoked"
                    } else if expires_at <= now {
                        "expired"
                    } else {
                        "pending"
                    };
                    Ok(json!({
                        "invite_id": invite_id,
                        "status": state,
                        "expires_at": expires_at,
                        "used_at": used_at,
                        "used_by_host": used_by_host,
                        "revoked_at": revoked_at,
                        "created_at": inv_created_at,
                    }))
                },
            )
            .optional()?;

        out.push(json!({
            "person_id": person_id,
            "display_name": display_name,
            "status": status,
            "created_at": created_at,
            "removed_at": removed_at,
            "projects": projects,
            "devices": devices,
            "invite": invite,
        }));
    }
    Ok(out)
}

/// Return true when `task` is an unapproved proposal created by an invited person.
pub fn is_unapproved_proposal(task: &Value) -> bool {
    let proposed = task
        .get("proposed_by_person_id")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    let approved = task.get("approved_at").and_then(Value::as_i64).is_some();
    proposed && !approved
}

/// Reject assignment or dispatch of an unapproved member task proposal unless assigned to the proposer.
pub fn check_not_a_proposal(
    conn: &Connection,
    task_id: &str,
    assignee_host: Option<&str>,
) -> Result<(), DbError> {
    let row: Option<(Option<String>, Option<i64>)> = conn
        .query_row(
            "SELECT proposed_by_person_id, approved_at FROM tasks WHERE task_id = ?1",
            [task_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((Some(proposer), None)) = row else {
        return Ok(());
    };
    if proposer.is_empty() {
        return Ok(());
    }
    if let Some(host) = assignee_host {
        let host_person: Option<String> = conn
            .query_row(
                "SELECT person_id FROM devices WHERE host_id = ?1",
                [host],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        if host_person.as_deref() == Some(proposer.as_str()) {
            return Ok(());
        }
    }
    Err(DbError::Conflict(format!(
        "Task {task_id} is an unapproved proposal. Approve it before assigning or dispatching."
    )))
}

/// Approve a member-proposed task so it enters normal team visibility and assignment.
pub fn approve_task_proposal(
    conn: &Connection,
    task_id: &str,
    actor: &str,
    ts: Option<i64>,
) -> Result<Value, DbError> {
    let now = ts.unwrap_or_else(now_ms);
    with_transaction(conn, |tx| {
        let row: Option<(Option<String>, Option<i64>)> = tx
            .query_row(
                "SELECT proposed_by_person_id, approved_at FROM tasks WHERE task_id = ?1",
                [task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((proposed_by, approved_at)) = row else {
            return Err(DbError::NotFound(format!("Task not found: {task_id}")));
        };
        if proposed_by.is_none() || approved_at.is_some() {
            return super::get_task(tx, task_id)?
                .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")));
        }
        tx.execute(
            "UPDATE tasks SET approved_at = ?1, updated_at = ?1 WHERE task_id = ?2",
            params![now, task_id],
        )?;
        let detail = json!({"proposed_by_person_id": proposed_by}).to_string();
        tx.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail)
             VALUES (?1, ?2, ?3, 'proposal_approved', ?4)",
            params![task_id, now, actor, detail],
        )?;
        super::get_task(tx, task_id)?
            .ok_or_else(|| DbError::NotFound(format!("Task not found: {task_id}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{connect, create_task, init_db, transition_task};
    use crate::seed::seed_demo_data;

    fn setup() -> Connection {
        let conn = connect(std::path::Path::new(":memory:")).unwrap();
        init_db(&conn).unwrap();
        seed_demo_data(&conn, false).unwrap();
        conn
    }

    #[test]
    fn invite_lifecycle_single_use_expiry_and_regeneration() {
        let conn = setup();
        let t0 = 1_700_000_000_000i64;
        let created =
            create_person_and_invite(&conn, "Alice", &["peers-bridge".to_string()], Some(t0))
                .unwrap();
        let pid = created["person_id"].as_str().unwrap();
        let code1 = created["code"].as_str().unwrap();

        let prev = preview_person_invite(&conn, code1, Some(t0 + 1000)).unwrap();
        assert_eq!(prev["display_name"], "Alice");
        assert_eq!(prev["projects"].as_array().unwrap().len(), 1);

        // Regenerating invalidates previous code.
        let regen = regenerate_person_invite(&conn, pid, Some(t0 + 2000)).unwrap();
        let code2 = regen["code"].as_str().unwrap();
        assert_ne!(code1, code2);
        let e_old = preview_person_invite(&conn, code1, Some(t0 + 3000)).unwrap_err();
        let e_bad = preview_person_invite(&conn, "wrong-code", Some(t0 + 3000)).unwrap_err();
        assert_eq!(e_old.to_string(), e_bad.to_string());

        // Expired code returns same generic error.
        let e_exp =
            preview_person_invite(&conn, code2, Some(t0 + 2000 + PERSON_INVITE_TTL_MS + 1))
                .unwrap_err();
        assert_eq!(e_exp.to_string(), e_bad.to_string());

        // Redeem once works; second redeem returns same generic error.
        let joined = redeem_person_invite(&conn, code2, "Alice MacBook", Some(t0 + 5000)).unwrap();
        let tok = joined["token"].as_str().unwrap();
        assert!(tok.starts_with(MEMBER_TOKEN_PREFIX));
        let e_used =
            redeem_person_invite(&conn, code2, "Second Laptop", Some(t0 + 6000)).unwrap_err();
        assert_eq!(e_used.to_string(), e_bad.to_string());
    }

    #[test]
    fn remove_person_and_unshare_release_tasks_and_keep_history() {
        let conn = setup();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at)
             VALUES ('secret-proj', 'Secret', 'acme/secret', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, approved_by, approved_at, created_at)
             VALUES ('sec-api', 'secret-proj', 'api', '[\"src/**\"]', 'area/api', 'human', 1, 1)",
            [],
        )
        .unwrap();

        let inv = create_person_and_invite(
            &conn,
            "Bob",
            &["peers-bridge".to_string(), "secret-proj".to_string()],
            Some(100),
        )
        .unwrap();
        let pid = inv["person_id"].as_str().unwrap();
        let joined =
            redeem_person_invite(&conn, inv["code"].as_str().unwrap(), "Bob PC", Some(200))
                .unwrap();
        let host = joined["host_id"].as_str().unwrap();

        let t_run = create_task(
            &conn,
            &json!({"project_id": "peers-bridge", "area_id": "api", "title": "run"}),
        )
        .unwrap()["task_id"]
            .as_str()
            .unwrap()
            .to_string();
        let t_blk = create_task(
            &conn,
            &json!({"project_id": "peers-bridge", "area_id": "api", "title": "blk"}),
        )
        .unwrap()["task_id"]
            .as_str()
            .unwrap()
            .to_string();
        let t_sec = create_task(
            &conn,
            &json!({"project_id": "secret-proj", "area_id": "sec-api", "title": "sec"}),
        )
        .unwrap()["task_id"]
            .as_str()
            .unwrap()
            .to_string();
        let t_done = create_task(
            &conn,
            &json!({"project_id": "peers-bridge", "area_id": "api", "title": "done"}),
        )
        .unwrap()["task_id"]
            .as_str()
            .unwrap()
            .to_string();

        transition_task(&conn, &t_run, "running", host, None, Some(host), None).unwrap();
        transition_task(&conn, &t_blk, "blocked", host, None, Some(host), None).unwrap();
        transition_task(&conn, &t_sec, "running", host, None, Some(host), None).unwrap();
        transition_task(&conn, &t_done, "done", "human", None, Some(host), None).unwrap();

        // Unshare secret-proj -> t_sec immediately requeued, t_run stays running.
        let un = set_person_projects(&conn, pid, &["peers-bridge".to_string()], Some(300)).unwrap();
        assert_eq!(un["released_tasks"], 1);
        assert_eq!(
            super::super::get_task(&conn, &t_sec).unwrap().unwrap()["status"],
            "queued"
        );
        assert_eq!(
            super::super::get_task(&conn, &t_run).unwrap().unwrap()["status"],
            "running"
        );

        // Remove person -> running requeued, blocked stays blocked with empty assignee, done untouched.
        assert!(has_active_people(&conn).unwrap());
        let rm = remove_person(&conn, pid, Some(400)).unwrap();
        assert_eq!(rm["revoked_devices"], 1);
        assert!(!has_active_people(&conn).unwrap());
        assert_eq!(
            super::super::get_task(&conn, &t_run).unwrap().unwrap()["status"],
            "queued"
        );
        let blk = super::super::get_task(&conn, &t_blk).unwrap().unwrap();
        assert_eq!(blk["status"], "blocked");
        assert!(blk["assignee_id"].is_null());
        let done = super::super::get_task(&conn, &t_done).unwrap().unwrap();
        assert_eq!(done["status"], "done");
        assert_eq!(done["assignee_id"], host);
    }

    #[test]
    fn member_token_hash_uses_prefix_and_is_distinct_from_owner_hash() {
        let raw = "ptm_example_token";
        assert_ne!(hash_member_token(raw), crate::evidence::hash_token(raw));
        assert!(hash_member_token(raw).starts_with(MEMBER_TOKEN_MARK));
    }

    #[test]
    fn member_evidence_stays_verifying_and_inbox_separates_member_check_and_proposal() {
        let conn = setup();
        let inv = create_person_and_invite(&conn, "Cara", &["peers-bridge".to_string()], Some(10))
            .unwrap();
        let joined =
            redeem_person_invite(&conn, inv["code"].as_str().unwrap(), "Cara Mac", Some(20))
                .unwrap();
        let raw_tok = joined["token"].as_str().unwrap();
        let host = joined["host_id"].as_str().unwrap();
        let person_id = joined["person_id"].as_str().unwrap();

        let authed = crate::evidence::authenticate_device_token(&conn, raw_tok)
            .unwrap()
            .expect("member token authenticates");
        assert_eq!(authed["person_id"], person_id);

        // Propose a task and verify it surfaces as task_proposal in inbox.
        let t_prop = create_task(
            &conn,
            &json!({"project_id": "peers-bridge", "area_id": "api", "title": "Cara 제안"}),
        )
        .unwrap()["task_id"]
            .as_str()
            .unwrap()
            .to_string();
        conn.execute(
            "UPDATE tasks SET proposed_by_person_id = ?1 WHERE task_id = ?2",
            params![person_id, t_prop],
        )
        .unwrap();

        // Submit member pass evidence -> archived, task stays verifying, surfaced as member_check (NOT check_task).
        let t_ver = create_task(
            &conn,
            &json!({"project_id": "peers-bridge", "area_id": "api", "title": "Cara 검증 대기"}),
        )
        .unwrap()["task_id"]
            .as_str()
            .unwrap()
            .to_string();
        conn.execute(
            "UPDATE tasks SET status = 'verifying', assignee_id = ?1, lease_until = 1 WHERE task_id = ?2",
            params![host, t_ver],
        )
        .unwrap();

        let ev_dir = std::env::temp_dir().join(format!("teamd_core_member_ev_{}", std::process::id()));
        let payload = json!({
            "schema_version": 2,
            "task_id": t_ver,
            "fork_id": "fk_cara_1",
            "idempotency_key": "cara-ev-1",
            "verdict": {
                "fork_id": "fk_cara_1",
                "target_head": "a".repeat(40),
                "decision": "pass",
                "reason": "looks good",
                "producer_model": "openai/gpt-5",
                "merge_danger": {"door": "two-way", "blast_radius": "low"},
                "checked_commands": [{"cmd": "cargo test", "exit_code": 0}],
                "artifacts": [{"path": "out.log", "sha256": "b".repeat(64)}]
            },
            "reporter": {"host_id": host, "peer_id": host}
        });
        let res = crate::evidence::ingest_evidence(&conn, &payload, raw_tok, &ev_dir, false, Some(100))
            .unwrap();
        let _ = std::fs::remove_dir_all(&ev_dir);
        assert_eq!(res["pending_owner_check"], true);
        assert_eq!(res["task_status"], "verifying");
        assert_eq!(
            super::super::get_task(&conn, &t_ver).unwrap().unwrap()["status"],
            "verifying"
        );

        let inbox = super::super::list_inbox(&conn, Some("peers-bridge")).unwrap();
        assert!(inbox.iter().any(|i| i["kind"] == "task_proposal" && i["ref_id"] == t_prop));
        assert!(inbox.iter().any(|i| i["kind"] == "member_check" && i["ref_id"] == t_ver));
        assert!(!inbox.iter().any(|i| i["kind"] == "check_task" && i["ref_id"] == t_ver));

        // After approval, task_proposal disappears from inbox.
        approve_task_proposal(&conn, &t_prop, "human", Some(200)).unwrap();
        let inbox2 = super::super::list_inbox(&conn, Some("peers-bridge")).unwrap();
        assert!(!inbox2.iter().any(|i| i["kind"] == "task_proposal" && i["ref_id"] == t_prop));

        // After removal, member token immediately fails authentication.
        remove_person(&conn, person_id, Some(300)).unwrap();
        assert!(crate::evidence::authenticate_device_token(&conn, raw_tok)
            .unwrap()
            .is_none());
    }

    #[test]
    fn member_guards_cover_rotate_enroll_disconnect_archive_proposal_and_names() {
        let conn = super::super::connect(std::path::Path::new(":memory:")).unwrap();
        super::super::init_db(&conn).unwrap();
        crate::seed::seed_demo_data(&conn, false).unwrap();
        conn.execute(
            "UPDATE areas SET approved_by = 'human', approved_at = 1 WHERE area_id = 'api'",
            [],
        )
        .unwrap();

        // Name length bounds on invite and redeem.
        let long_name = "a".repeat(81);
        assert!(create_person_and_invite(&conn, &long_name, &["peers-bridge".into()], Some(10))
            .is_err());
        let inv = create_person_and_invite(&conn, "Bob", &["peers-bridge".into()], Some(10)).unwrap();
        let pid = inv["person_id"].as_str().unwrap();
        let code = inv["code"].as_str().unwrap();
        assert!(redeem_person_invite(&conn, code, &long_name, Some(20)).is_err());
        let dev1 = redeem_person_invite(&conn, code, "bob-laptop", Some(20)).unwrap();
        let host1 = dev1["host_id"].as_str().unwrap();
        let tok1 = dev1["token"].as_str().unwrap();

        // Second device for the same person via a fresh invite.
        let inv2 = regenerate_person_invite(&conn, pid, Some(25)).unwrap();
        let dev2 = redeem_person_invite(&conn, inv2["code"].as_str().unwrap(), "bob-desk", Some(30)).unwrap();
        let host2 = dev2["host_id"].as_str().unwrap();
        let tok2 = dev2["token"].as_str().unwrap();

        // Rotating a member device token keeps the ptm: hash mark and ptm_ token prefix.
        let rot = super::super::rotate_device_token(&conn, host1).unwrap();
        let new_tok = rot["token"].as_str().unwrap();
        assert!(new_tok.starts_with(MEMBER_TOKEN_PREFIX), "{new_tok}");
        let stored_hash: String = conn
            .query_row("SELECT token_hash FROM devices WHERE host_id = ?1", [host1], |r| r.get(0))
            .unwrap();
        assert!(stored_hash.starts_with(MEMBER_TOKEN_MARK), "{stored_hash}");
        assert!(crate::evidence::authenticate_device_token(&conn, tok1).unwrap().is_none());
        assert!(crate::evidence::authenticate_device_token(&conn, new_tok).unwrap().is_some());

        // Enrollment code cannot replace an existing member host_id.
        let ec = super::super::create_enrollment_code(&conn, "macos", "x", "http://127.0.0.1:8787", 60_000)
            .unwrap();
        let enroll_err = super::super::consume_enrollment_code_and_register(
            &conn,
            ec["code"].as_str().unwrap(),
            host1,
            Some("stolen"),
            None,
            None,
            Some("coder"),
        );
        assert!(enroll_err.is_err(), "enrollment must reject member host_id");

        // Disconnecting one device releases only that device's active task and clears fork_id.
        let t1 = super::super::create_task(
            &conn,
            &json!({"project_id": "peers-bridge", "area_id": "api", "title": "on dev1", "fork_id": "fk-old"}),
        )
        .unwrap();
        let t1_id = t1["task_id"].as_str().unwrap();
        super::super::transition_task(&conn, t1_id, "running", host1, None, Some(host1), None).unwrap();
        let t2 = super::super::create_task(
            &conn,
            &json!({"project_id": "peers-bridge", "area_id": "api", "title": "on dev2"}),
        )
        .unwrap();
        let t2_id = t2["task_id"].as_str().unwrap();
        super::super::transition_task(&conn, t2_id, "running", host2, None, Some(host2), None).unwrap();

        super::super::unregister_device(&conn, host1, false).unwrap();
        let after1 = super::super::get_task(&conn, t1_id).unwrap().unwrap();
        assert_eq!(after1["status"], "queued");
        assert!(after1["assignee_id"].is_null());
        assert!(after1["fork_id"].is_null());
        let after2 = super::super::get_task(&conn, t2_id).unwrap().unwrap();
        assert_eq!(after2["status"], "running");
        assert!(crate::evidence::authenticate_device_token(&conn, tok2).unwrap().is_some());

        // Proposal cannot be assigned to another device until approved.
        let prop = super::super::create_task(
            &conn,
            &json!({"project_id": "peers-bridge", "area_id": "api", "title": "member proposal"}),
        )
        .unwrap();
        let prop_id = prop["task_id"].as_str().unwrap();
        conn.execute(
            "UPDATE tasks SET proposed_by_person_id = ?1, approved_at = NULL WHERE task_id = ?2",
            params![pid, prop_id],
        )
        .unwrap();
        assert!(check_not_a_proposal(&conn, prop_id, Some("mac-coder")).is_err());
        assert!(check_not_a_proposal(&conn, prop_id, None).is_err());
        assert!(check_not_a_proposal(&conn, prop_id, Some(host2)).is_ok());
        // Direct assign_task guard (state_machine.rs) must also refuse unapproved proposal.
        assert!(crate::state_machine::assign_task(
            &conn,
            prop_id,
            "mac-coder",
            None,
            "human",
            None,
            Some(45),
        )
        .is_err());

        // Control characters rejected in names.
        assert!(create_person_and_invite(&conn, "Bad\nName", &["peers-bridge".into()], Some(46)).is_err());
        let inv_ctl = create_person_and_invite(&conn, "CtlTest", &["peers-bridge".into()], Some(47)).unwrap();
        assert!(redeem_person_invite(&conn, inv_ctl["code"].as_str().unwrap(), "pc\x07one", Some(48)).is_err());

        // Deleting a project removes its shares so a new project with the same id stays private.
        super::super::create_project(
            &conn,
            &json!({"project_id": "reused-id", "name": "Old", "repo": "acme/old"}),
        )
        .unwrap();
        set_person_projects(&conn, pid, &["peers-bridge".into(), "reused-id".into()], Some(40)).unwrap();
        assert!(person_can_access_project(&conn, pid, "reused-id").unwrap());
        super::super::archive_project(&conn, "reused-id", true).unwrap();
        super::super::create_project(
            &conn,
            &json!({"project_id": "reused-id", "name": "New", "repo": "acme/new"}),
        )
        .unwrap();
        assert!(!person_can_access_project(&conn, pid, "reused-id").unwrap());

        // Unsafe path segments are rejected with validation error before lookup/writes.
        let ev_dir = std::env::temp_dir().join(format!("teamd_path_guard_{}", now_ms()));
        let err = crate::evidence::write_payload_atomic(&ev_dir, "../bad", "EV-1", &json!({})).unwrap_err();
        assert!(err.to_string().contains("single safe path segment"), "{err}");
        let _ = std::fs::remove_dir_all(&ev_dir);
    }

    #[test]
    fn names_reject_bidi_zero_width_and_filler_only_but_allow_zwj_and_zwnj() {
        let conn = setup();

        // Invisible filler-only / whitespace-only names rejected as empty (Korean UX error).
        for empty in [
            "   ",
            "\u{3164}\u{3164}",
            "\u{115F}\u{1160}\u{FFA0}\u{2800}",
            " \u{3164} ",
            "\u{200D}",
            "\u{200C}",
            "\u{00AD}",
            "\u{034F}",
            "\u{FE0F}",
            "\u{00AD}\u{034F}\u{FE0F}",
        ] {
            let err = create_person_and_invite(&conn, empty, &["peers-bridge".into()], Some(10))
                .unwrap_err();
            assert!(err.to_string().contains("입력해 주세요"), "{empty:?} -> {err}");
        }

        // Bidi, ZWSP, BOM, ALM, MVS, and word-joiner range remain rejected (Korean UX error).
        for bad in [
            "alice\u{202E}bob",
            "alice\u{200B}bob",
            "alice\u{200E}bob",
            "alice\u{200F}bob",
            "alice\u{061C}bob",
            "alice\u{180E}bob",
            "alice\u{2060}bob",
            "\u{FEFF}alice",
        ] {
            let err = create_person_and_invite(&conn, bad, &["peers-bridge".into()], Some(10))
                .unwrap_err();
            assert!(err.to_string().contains("서식 문자"), "{bad:?} -> {err}");
        }

        // Over-length name returns Korean validation message.
        let long_err =
            create_person_and_invite(&conn, &"가".repeat(81), &["peers-bridge".into()], Some(10))
                .unwrap_err();
        assert!(long_err.to_string().contains("80자 이하"), "{long_err}");

        // ZWJ emoji sequence and Persian name with ZWNJ are accepted on both invite and redeem.
        let emoji_inv =
            create_person_and_invite(&conn, "👩‍💻", &["peers-bridge".into()], Some(10)).unwrap();
        assert_eq!(emoji_inv["display_name"], "👩‍💻");
        let emoji_dev =
            redeem_person_invite(&conn, emoji_inv["code"].as_str().unwrap(), "👩‍💻", Some(20))
                .unwrap();
        assert_eq!(emoji_dev["display_name"], "👩‍💻");

        let persian = "علی\u{200C}رضا";
        let persian_inv =
            create_person_and_invite(&conn, persian, &["peers-bridge".into()], Some(10)).unwrap();
        assert_eq!(persian_inv["display_name"], persian);
        let code = persian_inv["code"].as_str().unwrap();

        for bad_pc in ["\u{3164}\u{3164}", "\u{2800}", "\u{00AD}", "\u{034F}", "\u{FE0F}"] {
            let err = redeem_person_invite(&conn, code, bad_pc, Some(20)).unwrap_err();
            assert!(err.to_string().contains("입력해 주세요"), "{bad_pc:?} -> {err}");
        }
        for bad_pc in ["pc\u{202E}1", "pc\u{200B}1", "\u{FEFF}pc1"] {
            let err = redeem_person_invite(&conn, code, bad_pc, Some(20)).unwrap_err();
            assert!(err.to_string().contains("서식 문자"), "{bad_pc:?} -> {err}");
        }
        let persian_dev = redeem_person_invite(&conn, code, persian, Some(20)).unwrap();
        assert_eq!(persian_dev["display_name"], persian);
    }

    #[test]
    fn person_sessions_hash_only_expiry_revoke_remove_and_live_projects() {
        let conn = setup();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at)
             VALUES ('extra-proj', 'Extra', 'acme/extra', 1)",
            [],
        )
        .unwrap();
        let t0 = 1_700_000_000_000i64;
        let inv = create_person_and_invite(
            &conn,
            "Dana",
            &["peers-bridge".to_string(), "extra-proj".to_string()],
            Some(t0),
        )
        .unwrap();
        let pid = inv["person_id"].as_str().unwrap();
        let code = inv["code"].as_str().unwrap();

        // Redeem invite for web session -> single-use, hash-only in DB.
        let (tok1, meta1) = redeem_person_invite_for_web_session(&conn, code, Some(t0 + 10)).unwrap();
        assert!(tok1.starts_with(PERSON_SESSION_TOKEN_PREFIX));
        assert_eq!(meta1["person_id"], pid);
        assert_eq!(meta1["display_name"], "Dana");
        assert_eq!(meta1["expires_at"], t0 + 10 + PERSON_SESSION_TTL_MS);
        assert_eq!(
            meta1["allowed_projects"],
            json!(["extra-proj", "peers-bridge"])
        );
        // Same invite cannot be redeemed again (neither web nor device).
        assert!(redeem_person_invite_for_web_session(&conn, code, Some(t0 + 20)).is_err());
        assert!(redeem_person_invite(&conn, code, "Dana PC", Some(t0 + 20)).is_err());

        // Plaintext token MUST NOT appear in DB; stored hash MUST equal SHA-256 hex.
        let stored_hash: String = conn
            .query_row(
                "SELECT token_hash FROM person_sessions WHERE person_id = ?1",
                [pid],
                |r| r.get(0),
            )
            .unwrap();
        assert_ne!(stored_hash, tok1);
        assert_eq!(stored_hash, hash_token(&tok1));
        assert_eq!(stored_hash.len(), 64);

        // Valid auth returns person info + live allowed_projects.
        let authed = authenticate_person_session(&conn, &tok1, t0 + 100)
            .unwrap()
            .expect("session should authenticate");
        assert_eq!(authed["person_id"], pid);
        assert_eq!(authed["display_name"], "Dana");
        assert_eq!(
            authed["allowed_projects"],
            json!(["extra-proj", "peers-bridge"])
        );

        // Wrong token or wrong prefix fails cleanly.
        assert!(authenticate_person_session(&conn, "pts_nonexistent", t0 + 100)
            .unwrap()
            .is_none());
        assert!(authenticate_person_session(&conn, "ptm_wrong_prefix", t0 + 100)
            .unwrap()
            .is_none());

        // Unsharing a project is reflected immediately in authenticate_person_session.
        set_person_projects(&conn, pid, &["peers-bridge".to_string()], Some(t0 + 200)).unwrap();
        let authed_after_unshare = authenticate_person_session(&conn, &tok1, t0 + 201)
            .unwrap()
            .expect("still active");
        assert_eq!(
            authed_after_unshare["allowed_projects"],
            json!(["peers-bridge"])
        );

        // Expired session returns None (at exact expiry boundary and beyond).
        assert!(authenticate_person_session(&conn, &tok1, t0 + 10 + PERSON_SESSION_TTL_MS)
            .unwrap()
            .is_none());
        assert!(authenticate_person_session(&conn, &tok1, t0 + 10 + PERSON_SESSION_TTL_MS + 1)
            .unwrap()
            .is_none());

        // Single-session revoke returns true once, false second time, and blocks auth.
        assert!(revoke_person_session(&conn, &tok1, t0 + 300).unwrap());
        assert!(!revoke_person_session(&conn, &tok1, t0 + 301).unwrap());
        assert!(authenticate_person_session(&conn, &tok1, t0 + 301)
            .unwrap()
            .is_none());

        // remove_person revokes all remaining sessions immediately.
        let (tok2, _) = create_person_session(&conn, pid, t0 + 400).unwrap();
        let (tok3, _) = create_person_session(&conn, pid, t0 + 401).unwrap();
        assert!(authenticate_person_session(&conn, &tok2, t0 + 402)
            .unwrap()
            .is_some());
        assert!(authenticate_person_session(&conn, &tok3, t0 + 402)
            .unwrap()
            .is_some());
        let rm = remove_person(&conn, pid, Some(t0 + 500)).unwrap();
        assert_eq!(rm["revoked_sessions"], 2);
        assert!(authenticate_person_session(&conn, &tok2, t0 + 501)
            .unwrap()
            .is_none());
        assert!(authenticate_person_session(&conn, &tok3, t0 + 501)
            .unwrap()
            .is_none());
        // Cannot create a new session for a removed person.
        assert!(create_person_session(&conn, pid, t0 + 600).is_err());
    }

    #[test]
    fn init_db_upgrades_024_db_without_person_sessions() {
        let conn = connect(std::path::Path::new(":memory:")).unwrap();
        init_db(&conn).unwrap();
        conn.execute_batch("DROP TABLE person_sessions;").unwrap();
        // Simulate reopening a 0.2.4 database with the new binary.
        init_db(&conn).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM person_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}
