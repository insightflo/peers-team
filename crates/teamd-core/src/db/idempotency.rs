//! Server-side idempotency keys for mutation endpoints.

use super::*;
use rusqlite::OptionalExtension;

pub const MAX_IDEMPOTENCY_KEY_LEN: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyRecord {
    pub scope: String,
    pub key: String,
    pub request_hash: String,
    pub status_code: u16,
    pub response_json: String,
    pub created_at: i64,
}

fn canonicalize_json(value: &Value, drop_top_level_key: bool) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, v) in map {
                if drop_top_level_key && k == "idempotency_key" {
                    continue;
                }
                sorted.insert(k.clone(), canonicalize_json(v, false));
            }
            let mut out = Map::new();
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
        Value::Array(arr) => {
            Value::Array(arr.iter().map(|v| canonicalize_json(v, false)).collect())
        }
        other => other.clone(),
    }
}

/// Deterministic SHA-256 hex digest of a JSON request payload, ignoring a top-level
/// `idempotency_key` field and object key order.
pub fn canonical_request_hash(value: &Value) -> String {
    let canonical = canonicalize_json(value, true);
    let serialized = serde_json::to_string(&canonical).unwrap_or_default();
    let digest = Sha256::digest(serialized.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

pub fn get_idempotency_key(
    conn: &Connection,
    scope: &str,
    key: &str,
) -> Result<Option<IdempotencyRecord>, DbError> {
    let row = conn
        .query_row(
            "SELECT scope, key, request_hash, status_code, response_json, created_at
             FROM idempotency_keys
             WHERE scope = ?1 AND key = ?2",
            rusqlite::params![scope, key],
            |r| {
                let code_i64: i64 = r.get(3)?;
                Ok(IdempotencyRecord {
                    scope: r.get(0)?,
                    key: r.get(1)?,
                    request_hash: r.get(2)?,
                    status_code: code_i64.clamp(100, 599) as u16,
                    response_json: r.get(4)?,
                    created_at: r.get(5)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

pub fn store_idempotency_key(
    conn: &Connection,
    scope: &str,
    key: &str,
    request_hash: &str,
    status_code: u16,
    response_json: &str,
    created_at: i64,
) -> Result<(), DbError> {
    conn.execute(
        "INSERT INTO idempotency_keys (
            scope, key, request_hash, status_code, response_json, created_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            scope,
            key,
            request_hash,
            status_code as i64,
            response_json,
            created_at
        ],
    )?;
    Ok(())
}
