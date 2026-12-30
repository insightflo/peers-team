//! Web Push subscription storage, preferences, quiet hours, and task dedup helpers.

use super::*;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

/// Neutral lock-screen notification title (no sensitive task context).
pub const NEUTRAL_PUSH_LOCK_SCREEN_TITLE: &str = "Peers Team";

/// Neutral lock-screen notification body (no sensitive task context).
pub const NEUTRAL_PUSH_LOCK_SCREEN_BODY: &str = "확인할 일이 생겼어요";

/// Generic landing path opened when tapping a neutral push notification.
pub const NEUTRAL_PUSH_LOCK_SCREEN_URL: &str = "/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushSubscription {
    pub sub_id: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub person_id: Option<String>,
    pub host_id: Option<String>,
    pub user_agent: Option<String>,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_sent_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushSubscriptionInput {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub person_id: Option<String>,
    pub host_id: Option<String>,
    pub user_agent: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushPrefs {
    pub principal_key: String,
    pub enabled: bool,
    pub quiet_start_hour: Option<i64>,
    pub quiet_end_hour: Option<i64>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeutralPushPayload {
    pub title: String,
    pub body: String,
    pub url: String,
}

/// Build the neutral lock-screen Web Push payload contract.
///
/// Intentionally takes no task title/body/id so sensitive details never leak on lock screens.
pub fn neutral_lock_screen_payload() -> NeutralPushPayload {
    NeutralPushPayload {
        title: NEUTRAL_PUSH_LOCK_SCREEN_TITLE.to_string(),
        body: NEUTRAL_PUSH_LOCK_SCREEN_BODY.to_string(),
        url: NEUTRAL_PUSH_LOCK_SCREEN_URL.to_string(),
    }
}

fn require_non_empty(raw: &str, field: &str) -> Result<String, DbError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DbError::Validation(format!("{field} is required.")));
    }
    Ok(trimmed.to_string())
}

fn normalize_opt_str(raw: &Option<String>) -> Option<String> {
    raw.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn validate_hour(hour: i64, field: &str) -> Result<(), DbError> {
    if !(0..=23).contains(&hour) {
        return Err(DbError::Validation(format!(
            "{field} must be between 0 and 23."
        )));
    }
    Ok(())
}

fn row_to_push_subscription(row: &Row<'_>) -> rusqlite::Result<PushSubscription> {
    let enabled_i64: i64 = row.get(7)?;
    Ok(PushSubscription {
        sub_id: row.get(0)?,
        endpoint: row.get(1)?,
        p256dh: row.get(2)?,
        auth: row.get(3)?,
        person_id: row.get(4)?,
        host_id: row.get(5)?,
        user_agent: row.get(6)?,
        enabled: enabled_i64 != 0,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        last_sent_at: row.get(10)?,
    })
}

/// Insert or update a push subscription keyed by unique `endpoint`.
/// Preserves existing `sub_id`, `created_at`, and `last_sent_at` on update.
pub fn upsert_push_subscription(
    conn: &Connection,
    input: &PushSubscriptionInput,
) -> Result<PushSubscription, DbError> {
    let endpoint = require_non_empty(&input.endpoint, "endpoint")?;
    if !endpoint.starts_with("https://") && !endpoint.starts_with("http://") {
        return Err(DbError::Validation(
            "endpoint must start with https:// or http://.".to_string(),
        ));
    }
    let p256dh = require_non_empty(&input.p256dh, "p256dh")?;
    let auth = require_non_empty(&input.auth, "auth")?;
    let person_id = normalize_opt_str(&input.person_id);
    let host_id = normalize_opt_str(&input.host_id);
    let user_agent = normalize_opt_str(&input.user_agent);
    let now = now_ms();
    let new_sub_id = new_id("ps_");

    conn.execute(
        "INSERT INTO push_subscriptions (
            sub_id, endpoint, p256dh, auth, person_id, host_id, user_agent,
            enabled, created_at, updated_at, last_sent_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, NULL)
        ON CONFLICT(endpoint) DO UPDATE SET
            p256dh     = excluded.p256dh,
            auth       = excluded.auth,
            person_id  = excluded.person_id,
            host_id    = excluded.host_id,
            user_agent = excluded.user_agent,
            enabled    = excluded.enabled,
            updated_at = excluded.updated_at",
        rusqlite::params![
            new_sub_id,
            endpoint,
            p256dh,
            auth,
            person_id,
            host_id,
            user_agent,
            if input.enabled { 1i64 } else { 0i64 },
            now
        ],
    )?;

    let row = conn.query_row(
        "SELECT sub_id, endpoint, p256dh, auth, person_id, host_id, user_agent,
                enabled, created_at, updated_at, last_sent_at
         FROM push_subscriptions
         WHERE endpoint = ?1",
        rusqlite::params![endpoint],
        row_to_push_subscription,
    )?;
    Ok(row)
}

/// Delete a push subscription by `sub_id` or `endpoint`. Returns true if a row was removed.
pub fn delete_push_subscription(conn: &Connection, id_or_endpoint: &str) -> Result<bool, DbError> {
    let key = require_non_empty(id_or_endpoint, "id_or_endpoint")?;
    let affected = conn.execute(
        "DELETE FROM push_subscriptions WHERE sub_id = ?1 OR endpoint = ?1",
        rusqlite::params![key],
    )?;
    Ok(affected > 0)
}

/// List push subscriptions with optional principal filters.
pub fn list_push_subscriptions(
    conn: &Connection,
    person_id: Option<&str>,
    host_id: Option<&str>,
    enabled_only: bool,
) -> Result<Vec<PushSubscription>, DbError> {
    let mut clauses: Vec<&str> = Vec::new();
    let mut params: Vec<SqlValue> = Vec::new();

    if let Some(pid) = person_id.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("person_id = ?");
        params.push(SqlValue::Text(pid.to_string()));
    }
    if let Some(hid) = host_id.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("host_id = ?");
        params.push(SqlValue::Text(hid.to_string()));
    }
    if enabled_only {
        clauses.push("enabled = 1");
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    };
    let sql = format!(
        "SELECT sub_id, endpoint, p256dh, auth, person_id, host_id, user_agent,
                enabled, created_at, updated_at, last_sent_at
         FROM push_subscriptions{where_sql}
         ORDER BY updated_at DESC, created_at DESC"
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(params_from_iter(params.iter()), row_to_push_subscription)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Record `last_sent_at` on a push subscription.
pub fn touch_push_subscription_sent(
    conn: &Connection,
    sub_id: &str,
    sent_at: i64,
) -> Result<bool, DbError> {
    let id = require_non_empty(sub_id, "sub_id")?;
    let affected = conn.execute(
        "UPDATE push_subscriptions SET last_sent_at = ?1, updated_at = ?2 WHERE sub_id = ?3",
        rusqlite::params![sent_at, sent_at, id],
    )?;
    Ok(affected > 0)
}

/// Load push preferences for a principal, falling back to enabled defaults with no quiet hours.
pub fn get_push_prefs(conn: &Connection, principal_key: &str) -> Result<PushPrefs, DbError> {
    let key = require_non_empty(principal_key, "principal_key")?;
    let existing = conn
        .query_row(
            "SELECT principal_key, enabled, quiet_start_hour, quiet_end_hour, updated_at
             FROM push_prefs
             WHERE principal_key = ?1",
            rusqlite::params![key],
            |row| {
                let enabled_i64: i64 = row.get(1)?;
                Ok(PushPrefs {
                    principal_key: row.get(0)?,
                    enabled: enabled_i64 != 0,
                    quiet_start_hour: row.get(2)?,
                    quiet_end_hour: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            },
        )
        .optional()?;

    Ok(existing.unwrap_or(PushPrefs {
        principal_key: key,
        enabled: true,
        quiet_start_hour: None,
        quiet_end_hour: None,
        updated_at: 0,
    }))
}

/// Upsert push preferences for a principal.
/// Quiet hours must either both be `Some(0..=23)` or both be `None`.
pub fn set_push_prefs(
    conn: &Connection,
    principal_key: &str,
    enabled: bool,
    quiet_start_hour: Option<i64>,
    quiet_end_hour: Option<i64>,
) -> Result<PushPrefs, DbError> {
    let key = require_non_empty(principal_key, "principal_key")?;
    match (quiet_start_hour, quiet_end_hour) {
        (Some(start), Some(end)) => {
            validate_hour(start, "quiet_start_hour")?;
            validate_hour(end, "quiet_end_hour")?;
        }
        (None, None) => {}
        _ => {
            return Err(DbError::Validation(
                "quiet_start_hour and quiet_end_hour must both be set or both be null.".to_string(),
            ));
        }
    }

    let now = now_ms();
    conn.execute(
        "INSERT INTO push_prefs (principal_key, enabled, quiet_start_hour, quiet_end_hour, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(principal_key) DO UPDATE SET
            enabled          = excluded.enabled,
            quiet_start_hour = excluded.quiet_start_hour,
            quiet_end_hour   = excluded.quiet_end_hour,
            updated_at       = excluded.updated_at",
        rusqlite::params![
            key,
            if enabled { 1i64 } else { 0i64 },
            quiet_start_hour,
            quiet_end_hour,
            now
        ],
    )?;

    Ok(PushPrefs {
        principal_key: key,
        enabled,
        quiet_start_hour,
        quiet_end_hour,
        updated_at: now,
    })
}

/// Return true if `local_hour` (0..=23) falls within `[quiet_start_hour, quiet_end_hour)`.
/// Supports wrap-around windows such as `22 -> 7`. Equal start/end means no quiet window.
pub fn is_in_quiet_hours(
    local_hour: i64,
    quiet_start_hour: Option<i64>,
    quiet_end_hour: Option<i64>,
) -> bool {
    let (Some(start), Some(end)) = (quiet_start_hour, quiet_end_hour) else {
        return false;
    };
    if !(0..=23).contains(&local_hour) || !(0..=23).contains(&start) || !(0..=23).contains(&end) {
        return false;
    }
    if start == end {
        return false;
    }
    if start < end {
        local_hour >= start && local_hour < end
    } else {
        local_hour >= start || local_hour < end
    }
}

/// Check whether a push notification should be sent for `(principal_key, task_id, event_kind)`
/// at the given `local_hour` (0..=23), enforcing enabled prefs, quiet hours, and dedup.
pub fn should_send_push_for_task(
    conn: &Connection,
    principal_key: &str,
    task_id: &str,
    event_kind: &str,
    local_hour: i64,
) -> Result<bool, DbError> {
    let principal = require_non_empty(principal_key, "principal_key")?;
    let task = require_non_empty(task_id, "task_id")?;
    let kind = require_non_empty(event_kind, "event_kind")?;
    validate_hour(local_hour, "local_hour")?;

    let prefs = get_push_prefs(conn, &principal)?;
    if !prefs.enabled {
        return Ok(false);
    }
    if is_in_quiet_hours(local_hour, prefs.quiet_start_hour, prefs.quiet_end_hour) {
        return Ok(false);
    }

    let already_sent: Option<i64> = conn
        .query_row(
            "SELECT sent_at FROM push_dedup
             WHERE principal_key = ?1 AND task_id = ?2 AND event_kind = ?3",
            rusqlite::params![principal, task, kind],
            |row| row.get(0),
        )
        .optional()?;
    Ok(already_sent.is_none())
}

/// Record that a push notification was sent for `(principal_key, task_id, event_kind)`.
/// Returns `true` if newly inserted, `false` if this task/event was already notified.
pub fn record_push_sent(
    conn: &Connection,
    principal_key: &str,
    task_id: &str,
    event_kind: &str,
    sent_at: i64,
) -> Result<bool, DbError> {
    let principal = require_non_empty(principal_key, "principal_key")?;
    let task = require_non_empty(task_id, "task_id")?;
    let kind = require_non_empty(event_kind, "event_kind")?;

    let affected = conn.execute(
        "INSERT OR IGNORE INTO push_dedup (principal_key, task_id, event_kind, sent_at)
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![principal, task, kind, sent_at],
    )?;
    Ok(affected > 0)
}
