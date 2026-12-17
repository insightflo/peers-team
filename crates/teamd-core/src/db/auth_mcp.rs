//! Sign-in settings, pairing codes, access credentials, and MCP gateway connections with ACL rules.

use super::*;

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
