use super::*;

// ---------------------------------------------------------------------------
// BB-02: access-control persistence (app_settings / pairing_codes / credentials)
// ---------------------------------------------------------------------------

#[test]
fn test_require_sign_in_defaults_false_and_round_trips() {
    let conn = setup_empty();
    assert!(!get_require_sign_in(&conn).unwrap());
    set_require_sign_in(&conn, true).unwrap();
    assert!(get_require_sign_in(&conn).unwrap());
    set_require_sign_in(&conn, true).unwrap(); // idempotent upsert
    assert!(get_require_sign_in(&conn).unwrap());
    set_require_sign_in(&conn, false).unwrap();
    assert!(!get_require_sign_in(&conn).unwrap());
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM app_settings", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1);
}

#[test]
fn test_pairing_ttl_is_clamped() {
    assert_eq!(clamp_pairing_ttl_sec(0), 600);
    assert_eq!(clamp_pairing_ttl_sec(-5), 600);
    assert_eq!(clamp_pairing_ttl_sec(1), 60);
    assert_eq!(clamp_pairing_ttl_sec(60), 60);
    assert_eq!(clamp_pairing_ttl_sec(900), 900);
    assert_eq!(clamp_pairing_ttl_sec(3600), 3600);
    assert_eq!(clamp_pairing_ttl_sec(999_999), 3600);

    let conn = setup_empty();
    let a = create_pairing_code(&conn, &hash_token("AAAA"), None, "x", 5).unwrap();
    assert_eq!(a["ttl_sec"], 60);
    let b = create_pairing_code(&conn, &hash_token("BBBB"), None, "x", 0).unwrap();
    assert_eq!(b["ttl_sec"], 600);
    assert_eq!(
        b["expires_at"].as_i64().unwrap() - b["created_at"].as_i64().unwrap(),
        600_000
    );
    let c = create_pairing_code(&conn, &hash_token("CCCC"), None, "x", 86_400).unwrap();
    assert_eq!(c["ttl_sec"], 3600);
}

#[test]
fn test_pairing_code_stores_only_hash_and_rejects_duplicates() {
    let conn = setup_empty();
    let h = hash_token("ABCD-EFGH");
    create_pairing_code(&conn, &h, Some("cred-1"), "laptop", 600).unwrap();
    let stored: String = conn
        .query_row("SELECT code_hash FROM pairing_codes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, h);
    assert_eq!(stored.len(), 64);
    assert!(!stored.contains("ABCD"));
    assert!(create_pairing_code(&conn, &h, None, "", 600).is_err());
    assert!(matches!(
        create_pairing_code(&conn, "  ", None, "", 600),
        Err(DbError::Validation(_))
    ));
    let row = get_pairing_code(&conn, &h).unwrap().unwrap();
    assert_eq!(row["created_by_cred_id"], "cred-1");
    assert_eq!(row["label_hint"], "laptop");
    assert!(row["consumed_at"].is_null());
    assert!(get_pairing_code(&conn, "nope").unwrap().is_none());
}

#[test]
fn test_pairing_code_single_use_atomic_consume() {
    let conn = setup_empty();
    let h = hash_token("ONCE-ONLY");
    let created = create_pairing_code(&conn, &h, None, "phone", 600).unwrap();
    let t = created["created_at"].as_i64().unwrap() + 1;
    let first = consume_pairing_code(&conn, &h, t).unwrap().expect("first consume");
    assert_eq!(first["label_hint"], "phone");
    assert_eq!(first["consumed_at"], t);
    assert!(consume_pairing_code(&conn, &h, t).unwrap().is_none());
    assert!(consume_pairing_code(&conn, &h, t + 5).unwrap().is_none());
    assert!(consume_pairing_code(&conn, "unknown-hash", t).unwrap().is_none());
}

#[test]
fn test_pairing_code_expiry_boundary_and_revoke() {
    let conn = setup_empty();
    let h = hash_token("EXPIRES");
    let created = create_pairing_code(&conn, &h, None, "", 600).unwrap();
    let exp = created["expires_at"].as_i64().unwrap();
    // exactly at expiry -> rejected (strict `expires_at > now`)
    assert!(consume_pairing_code(&conn, &h, exp).unwrap().is_none());
    assert!(consume_pairing_code(&conn, &h, exp + 1).unwrap().is_none());
    // one ms before expiry -> accepted
    assert!(consume_pairing_code(&conn, &h, exp - 1).unwrap().is_some());

    let h2 = hash_token("REVOKED");
    let c2 = create_pairing_code(&conn, &h2, None, "", 600).unwrap();
    assert_eq!(
        revoke_pending_pairing_codes(&conn, c2["created_at"].as_i64().unwrap()).unwrap(),
        1
    );
    assert!(consume_pairing_code(&conn, &h2, c2["created_at"].as_i64().unwrap() + 1)
        .unwrap()
        .is_none());
}

#[test]
fn test_access_credential_lifecycle_and_immediate_revoke() {
    let conn = setup_empty();
    let secret_hash = hash_token("raw-secret-1");
    let inserted = insert_access_credential(
        &conn,
        "cred-A",
        "browser_session",
        "Mac Safari",
        "http://localhost",
        &secret_hash,
        None,
        false,
        Some(4_102_444_800_000),
    )
    .unwrap();
    assert_eq!(inserted["cred_id"], "cred-A");
    assert!(inserted.get("secret_hash").is_none());

    let dpop = insert_access_credential(
        &conn,
        "cred-B",
        "cli_dpop",
        "pt",
        "",
        &hash_token("raw-secret-2"),
        Some("jkt-123"),
        true,
        None,
    )
    .unwrap();
    assert_eq!(dpop["dpop_jkt"], "jkt-123");
    assert_eq!(dpop["secure_only"], true);

    // secret_hash is UNIQUE
    assert!(insert_access_credential(
        &conn, "cred-C", "browser_session", "", "", &secret_hash, None, false, None
    )
    .is_err());

    let found = lookup_access_credential_by_secret_hash(&conn, &secret_hash)
        .unwrap()
        .expect("found");
    assert_eq!(found["cred_id"], "cred-A");
    assert!(found["revoked_at"].is_null());
    assert!(found["last_used_at"].is_null());
    assert!(lookup_access_credential_by_secret_hash(&conn, "zzz").unwrap().is_none());

    touch_access_credential(&conn, "cred-A", 1234).unwrap();
    let touched = lookup_access_credential_by_secret_hash(&conn, &secret_hash)
        .unwrap()
        .unwrap();
    assert_eq!(touched["last_used_at"], 1234);

    let listed = list_access_credentials(&conn).unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|c| c.get("secret_hash").is_none()));

    assert!(revoke_access_credential(&conn, "cred-A", 5555).unwrap());
    assert!(!revoke_access_credential(&conn, "cred-A", 6666).unwrap()); // already revoked
    assert!(!revoke_access_credential(&conn, "missing", 6666).unwrap());
    let revoked = lookup_access_credential_by_secret_hash(&conn, &secret_hash)
        .unwrap()
        .unwrap();
    assert_eq!(revoked["revoked_at"], 5555); // first revocation timestamp is preserved
}

#[test]
fn test_access_credential_validation_errors() {
    let conn = setup_empty();
    assert!(matches!(
        insert_access_credential(&conn, "", "k", "", "", "h", None, false, None),
        Err(DbError::Validation(_))
    ));
    assert!(matches!(
        insert_access_credential(&conn, "c", "  ", "", "", "h", None, false, None),
        Err(DbError::Validation(_))
    ));
}

// ---------------------------------------------------------------------------
// BB-10: MCP gateway registry (mcp_connections / mcp_acl_rules)
// ---------------------------------------------------------------------------

fn setup_mcp_db() -> Connection {
    let conn = connect(Path::new(":memory:")).expect("connect in-memory");
    init_db(&conn).expect("init_db");
    conn
}

fn make_mcp_conn_data(conn_id: &str, secret: Option<(&str, &str)>) -> serde_json::Value {
    let mut data = json!({
        "conn_id": conn_id,
        "name": format!("ctx-{conn_id}"),
        "endpoint_url": "https://mcp.example.com/mcp",
        "transport": "streamable_http",
        "auth_kind": "none",
        "enabled": true,
    });
    if let Some((ct, nonce)) = secret {
        data["secret_ciphertext"] = json!(ct);
        data["secret_nonce"] = json!(nonce);
        data["auth_kind"] = json!("bearer");
    }
    data
}

#[test]
fn test_mcp_connection_crud_and_secret_isolation() {
    let conn = setup_mcp_db();

    // 1. Create with encrypted secret material.
    let created = upsert_mcp_connection(
        &conn,
        &make_mcp_conn_data("MCPC-1", Some(("ct-blob-xyz", "nonce-abc"))),
    )
    .expect("upsert connection");
    assert_eq!(created["conn_id"], "MCPC-1");
    assert_eq!(created["has_secret"], true);
    // Public shape NEVER includes the encrypted secret material.
    assert!(created.get("secret_ciphertext").is_none());
    assert!(created.get("secret_nonce").is_none());

    // 2. list_mcp_connections: has_secret only, zero ciphertext/nonce leak.
    let listed = list_mcp_connections(&conn).expect("list connections");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["has_secret"], true);
    let serialized = serde_json::to_string(&listed).unwrap();
    assert!(!serialized.contains("ct-blob-xyz"));
    assert!(!serialized.contains("nonce-abc"));
    assert!(!serialized.contains("secret_ciphertext"));
    assert!(!serialized.contains("secret_nonce"));

    // 3. get_mcp_connection (public) vs get_mcp_connection_raw (internal).
    let public = get_mcp_connection(&conn, "MCPC-1").unwrap().unwrap();
    assert!(public.get("secret_ciphertext").is_none());
    let raw = get_mcp_connection_raw(&conn, "MCPC-1").unwrap().unwrap();
    assert_eq!(raw["secret_ciphertext"], "ct-blob-xyz");
    assert_eq!(raw["secret_nonce"], "nonce-abc");

    // 4. find_mcp_connection_id: by conn_id first, then by name.
    assert_eq!(
        find_mcp_connection_id(&conn, Some("MCPC-1"), "whatever").unwrap(),
        Some("MCPC-1".to_string())
    );
    assert_eq!(
        find_mcp_connection_id(&conn, None, "ctx-MCPC-1").unwrap(),
        Some("MCPC-1".to_string())
    );
    assert_eq!(
        find_mcp_connection_id(&conn, Some("MCPC-404"), "unknown").unwrap(),
        None
    );

    // 5. Upsert without secret fields keeps the stored secret; other fields update.
    let mut update = make_mcp_conn_data("MCPC-1", None);
    update["enabled"] = json!(false);
    let updated = upsert_mcp_connection(&conn, &update).expect("update connection");
    assert_eq!(updated["has_secret"], true);
    assert_eq!(updated["enabled"], false);
    assert_eq!(updated["name"], "ctx-MCPC-1");
    assert_eq!(
        get_mcp_connection_raw(&conn, "MCPC-1").unwrap().unwrap()["secret_ciphertext"],
        "ct-blob-xyz"
    );

    // 6. clear_secret removes it and allows auth_kind none.
    let mut cleared = make_mcp_conn_data("MCPC-1", None);
    cleared["clear_secret"] = json!(true);
    cleared["auth_kind"] = json!("none");
    let cleared = upsert_mcp_connection(&conn, &cleared).expect("clear secret");
    assert_eq!(cleared["has_secret"], false);

    // 7. bearer without any secret -> validation error.
    let mut bearer_no_secret = make_mcp_conn_data("MCPC-2", None);
    bearer_no_secret["auth_kind"] = json!("bearer");
    let err = upsert_mcp_connection(&conn, &bearer_no_secret).unwrap_err();
    assert!(matches!(err, DbError::Validation(_)), "{err:?}");

    // 8. Validation guards: bad conn_id, name dup, bad transport, bad endpoint.
    let bad = make_mcp_conn_data("../evil", None);
    assert!(matches!(
        upsert_mcp_connection(&conn, &bad),
        Err(DbError::Validation(_))
    ));
    let mut dup = make_mcp_conn_data("MCPC-9", None);
    dup["name"] = json!("ctx-MCPC-1");
    assert!(matches!(
        upsert_mcp_connection(&conn, &dup),
        Err(DbError::Conflict(_))
    ));
    let mut bad_transport = make_mcp_conn_data("MCPC-3", None);
    bad_transport["transport"] = json!("raw_tcp");
    assert!(upsert_mcp_connection(&conn, &bad_transport).is_err());
    let mut bad_url = make_mcp_conn_data("MCPC-4", None);
    bad_url["endpoint_url"] = json!("file:///etc/passwd");
    assert!(upsert_mcp_connection(&conn, &bad_url).is_err());

    // 9. delete_mcp_connection removes the row (and its rules, checked below).
    let deleted = delete_mcp_connection(&conn, "MCPC-1").expect("delete connection");
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["conn_id"], "MCPC-1");
    assert!(list_mcp_connections(&conn).unwrap().is_empty());
    assert!(matches!(
        delete_mcp_connection(&conn, "MCPC-1"),
        Err(DbError::NotFound(_))
    ));
}

#[test]
fn test_mcp_acl_rules_crud_and_cascade_delete() {
    let conn = setup_mcp_db();
    upsert_mcp_connection(&conn, &make_mcp_conn_data("MCPC-1", None))
        .expect("create connection");

    // 1. Default rule: project '*', scope '*', allow ['*'].
    let rule = upsert_mcp_acl_rule(&conn, &json!({"conn_id": "MCPC-1"})).expect("default rule");
    let rule_id = rule["rule_id"].as_str().unwrap().to_string();
    assert!(rule_id.starts_with("MCPA-"));
    assert_eq!(rule["conn_id"], "MCPC-1");
    assert_eq!(rule["project_id"], "*");
    assert_eq!(rule["scope_id"], "*");
    assert_eq!(rule["allow_tools"], json!(["*"]));
    assert_eq!(rule["deny_tools"], json!([]));
    assert_eq!(rule["require_approval_tools"], json!([]));

    // 2. Explicit 3-tier rule with tool lists; upsert by same rule_id updates.
    let updated = upsert_mcp_acl_rule(
        &conn,
        &json!({
            "rule_id": rule_id,
            "conn_id": "MCPC-1",
            "project_id": "peers-bridge",
            "scope_id": "THR-123",
            "allow_tools": ["read_*", "list_files"],
            "deny_tools": ["drop_*"],
            "require_approval_tools": ["deploy_prod"],
        }),
    )
    .expect("update rule");
    assert_eq!(updated["rule_id"], rule_id);
    assert_eq!(updated["project_id"], "peers-bridge");
    assert_eq!(updated["scope_id"], "THR-123");
    assert_eq!(updated["allow_tools"], json!(["read_*", "list_files"]));
    assert_eq!(updated["deny_tools"], json!(["drop_*"]));
    assert_eq!(updated["require_approval_tools"], json!(["deploy_prod"]));

    // 3. list_mcp_acl_rules: global + per-connection filtering.
    upsert_mcp_acl_rule(
        &conn,
        &json!({"conn_id": "MCPC-1", "project_id": "other"}),
    )
    .expect("second rule");
    upsert_mcp_connection(&conn, &make_mcp_conn_data("MCPC-2", None)).expect("second conn");
    upsert_mcp_acl_rule(&conn, &json!({"conn_id": "MCPC-2"})).expect("rule on conn 2");
    let all = list_mcp_acl_rules(&conn, None).unwrap();
    assert_eq!(all.len(), 3);
    let only1 = list_mcp_acl_rules(&conn, Some("MCPC-1")).unwrap();
    assert_eq!(only1.len(), 2);
    assert!(only1.iter().all(|r| r["conn_id"] == "MCPC-1"));

    // 4. Validation guards: unknown conn_id, bad scope, non-string tool list.
    assert!(matches!(
        upsert_mcp_acl_rule(&conn, &json!({"conn_id": "MCPC-404"})),
        Err(DbError::Validation(_))
    ));
    assert!(matches!(
        upsert_mcp_acl_rule(&conn, &json!({"conn_id": "MCPC-1", "project_id": "../evil"})),
        Err(DbError::Validation(_))
    ));
    assert!(matches!(
        upsert_mcp_acl_rule(&conn, &json!({"conn_id": "MCPC-1", "allow_tools": ["ok", 42]})),
        Err(DbError::Validation(_))
    ));
    assert!(matches!(
        upsert_mcp_acl_rule(&conn, &json!({"conn_id": "MCPC-1", "deny_tools": "read_all"})),
        Err(DbError::Validation(_))
    ));

    // 5. delete rule; second delete -> NotFound.
    let deleted = delete_mcp_acl_rule(&conn, &rule_id).expect("delete rule");
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["rule_id"], rule_id);
    assert!(matches!(
        delete_mcp_acl_rule(&conn, &rule_id),
        Err(DbError::NotFound(_))
    ));

    // 6. Deleting a connection cascades its ACL rules away.
    delete_mcp_connection(&conn, "MCPC-1").expect("delete conn 1");
    let remaining = list_mcp_acl_rules(&conn, None).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["conn_id"], "MCPC-2");
}
