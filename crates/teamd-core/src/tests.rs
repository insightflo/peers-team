use std::collections::HashSet;
use std::path::Path;

use rusqlite::Connection;
use serde_json::json;

use crate::db::{
    add_thread_comment, approve_area, archive_project, connect, create_area, create_device,
    create_milestone, create_project, create_task, create_thread, get_overview, get_project,
    get_task, get_task_timeline, get_thread_detail, get_wbs, globs_overlap, hash_token, init_db,
    list_areas, list_devices, list_devices_scoped, list_inbox, list_milestones, list_project_members,
    list_project_participants, list_projects, list_task_audit, list_tasks, list_threads, new_id,
    record_milestone_broadcast, resolve_thread, resolve_thread_with_options, rotate_device_token,
    transition_task, update_area, update_area_git_context, update_milestone, update_project,
    update_task, update_thread, upsert_project_member,
    delete_project_member, DbError,
};
use crate::db::{
    clamp_pairing_ttl_sec, consume_pairing_code, create_pairing_code, get_pairing_code,
    get_require_sign_in, insert_access_credential, list_access_credentials,
    lookup_access_credential_by_secret_hash, revoke_access_credential,
    revoke_pending_pairing_codes, set_require_sign_in, touch_access_credential,
};
use crate::db::{
    delete_mcp_acl_rule, delete_mcp_connection, find_mcp_connection_id,
    get_mcp_connection, get_mcp_connection_raw, list_mcp_acl_rules, list_mcp_connections,
    upsert_mcp_acl_rule, upsert_mcp_connection,
};
use crate::seed::seed_demo_data;

fn setup_seeded() -> Connection {
    let conn = connect(Path::new(":memory:")).expect("connect in-memory");
    init_db(&conn).expect("init_db");
    seed_demo_data(&conn, false).expect("seed_demo_data");
    conn
}

#[test]
fn test_schema_10_tables_wal_and_safe_migrations() {
    let tmp_path = std::env::temp_dir().join(format!("teamd_core_test_{}.db", new_id("")));
    let conn = connect(&tmp_path).expect("connect file db");
    init_db(&conn).expect("init_db");

    // Verify WAL mode on file-backed DB and foreign_keys=ON
    let journal: String = conn
        .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
        .expect("journal_mode");
    assert_eq!(journal.to_lowercase(), "wal");
    let fk: i64 = conn
        .query_row("PRAGMA foreign_keys;", [], |r| r.get(0))
        .expect("foreign_keys");
    assert_eq!(fk, 1);

    // Verify exact 10 domain tables + 3 access-control tables + 2 MCP gateway tables
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
        .expect("prepare");
    let tables: HashSet<String> = stmt
        .query_map([], |r| r.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("collect");

    let mut expected: HashSet<String> = [
        "projects",
        "milestones",
        "devices",
        "members",
        "areas",
        "tasks",
        "evidence",
        "task_audit",
        "threads",
        "thread_comments",
        "thread_interactions",
        "task_comments",
        "project_members",
        "enrollment_codes",
        "app_settings",
        "pairing_codes",
        "access_credentials",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    expected.insert("mcp_connections".to_string());
    expected.insert("mcp_acl_rules".to_string());
    assert_eq!(tables, expected);

    // Verify members table does NOT have denormalized active_tasks column
    let mut m_stmt = conn.prepare("PRAGMA table_info(members)").expect("table_info");
    let m_cols: HashSet<String> = m_stmt
        .query_map([], |r| r.get(1))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("collect");
    assert!(!m_cols.contains("active_tasks"));

    drop(stmt);
    drop(m_stmt);
    drop(conn);
    let _ = std::fs::remove_file(&tmp_path);
    let _ = std::fs::remove_file(format!("{}-wal", tmp_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", tmp_path.display()));

    // Verify safe ALTER TABLE migration on legacy schema missing newer columns
    let legacy = connect(Path::new(":memory:")).expect("connect legacy");
    legacy
        .execute_batch(
            "CREATE TABLE projects (
                project_id TEXT PRIMARY KEY,
                repo TEXT NOT NULL UNIQUE,
                default_branch TEXT NOT NULL DEFAULT 'main',
                ci_ready INTEGER NOT NULL DEFAULT 0,
                drift_warn_n INTEGER NOT NULL DEFAULT 20,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE milestones (
                milestone_id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                title TEXT NOT NULL,
                goal_criteria TEXT NOT NULL,
                due_at INTEGER,
                status TEXT NOT NULL DEFAULT 'planned',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE tasks (
                task_id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                milestone_id TEXT,
                area_id TEXT NOT NULL,
                parent_task_id TEXT,
                title TEXT NOT NULL,
                priority TEXT NOT NULL DEFAULT 'P1',
                due_at INTEGER,
                depends_on TEXT NOT NULL DEFAULT '[]',
                assignee_id TEXT,
                verifier_id TEXT,
                status TEXT NOT NULL DEFAULT 'queued',
                attempt INTEGER NOT NULL DEFAULT 0,
                broker_msg_id INTEGER,
                fork_id TEXT,
                target_head TEXT,
                branch TEXT,
                pr_number INTEGER,
                merge_sha TEXT,
                lease_until INTEGER,
                last_heartbeat INTEGER,
                reworks INTEGER NOT NULL DEFAULT 0,
                close_reason TEXT,
                created_by TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );",
        )
        .expect("create legacy");
    init_db(&legacy).expect("migrate legacy");

    let mut p_stmt = legacy.prepare("PRAGMA table_info(projects)").unwrap();
    let p_cols: HashSet<String> = p_stmt
        .query_map([], |r| r.get(1))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for col in [
        "name",
        "description",
        "status",
        "deploy_env",
        "deploy_url",
        "ruleset_ready",
        "merge_strategy",
        "updated_at",
    ] {
        assert!(p_cols.contains(col), "missing migrated projects.{col}");
    }
    drop(p_stmt);

    // UXI-R01: legacy tasks gain the additive detail columns
    let mut t_stmt = legacy.prepare("PRAGMA table_info(tasks)").unwrap();
    let t_cols: HashSet<String> = t_stmt
        .query_map([], |r| r.get(1))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    drop(t_stmt);
    for col in [
        "description",
        "spec_url",
        "spec_path",
        "issue_url",
        "issue_number",
        "acceptance_criteria_json",
    ] {
        assert!(t_cols.contains(col), "missing migrated tasks.{col}");
    }
}

#[test]
fn test_seed_idempotency_and_force_reset() {
    let conn = setup_seeded();
    assert_eq!(list_projects(&conn, true).unwrap().len(), 1);
    assert_eq!(list_milestones(&conn, None).unwrap().len(), 2);
    assert_eq!(list_areas(&conn, None).unwrap().len(), 5);
    assert_eq!(list_tasks(&conn, None, None, None, None).unwrap().len(), 8);
    assert_eq!(list_threads(&conn, None, None, None, None).unwrap().len(), 4);
    assert_eq!(list_devices(&conn).unwrap().len(), 3);

    // Calling seed_demo_data(false) again is a no-op
    seed_demo_data(&conn, false).unwrap();
    assert_eq!(list_tasks(&conn, None, None, None, None).unwrap().len(), 8);

    // Mutate and force-reset
    create_project(&conn, &json!({"repo": "acme/temp-proj"})).unwrap();
    assert_eq!(list_projects(&conn, true).unwrap().len(), 2);
    seed_demo_data(&conn, true).unwrap();
    assert_eq!(list_projects(&conn, true).unwrap().len(), 1);
    assert_eq!(list_tasks(&conn, None, None, None, None).unwrap().len(), 8);
}

#[test]
fn test_projects_crud_and_archive() {
    let conn = setup_seeded();
    let created = create_project(
        &conn,
        &json!({
            "repo": "insightflo/New_App",
            "name": "신규 앱",
            "ci_ready": true,
            "merge_strategy": "rebase"
        }),
    )
    .expect("create_project");
    assert_eq!(created["project_id"], "new-app");
    assert_eq!(created["name"], "신규 앱");
    assert_eq!(created["ci_ready"], 1);
    assert_eq!(created["merge_strategy"], "rebase");
    assert!(created["summary"].is_object());

    // Duplicate repo -> Conflict
    let err = create_project(&conn, &json!({"repo": "insightflo/New_App"})).unwrap_err();
    assert!(matches!(err, DbError::Conflict(_)));

    // Update project
    let updated = update_project(
        &conn,
        "new-app",
        &json!({"description": "설명", "drift_warn_n": 15, "ruleset_ready": 1}),
    )
    .expect("update_project");
    assert_eq!(updated["description"], "설명");
    assert_eq!(updated["drift_warn_n"], 15);
    assert_eq!(updated["ruleset_ready"], 1);

    // Soft archive hides from list_projects(false) but shows in list_projects(true)
    let arch = archive_project(&conn, "new-app", false).expect("soft archive");
    assert_eq!(arch["archived"], true);
    assert_eq!(arch["deleted"], false);
    assert_eq!(list_projects(&conn, false).unwrap().len(), 1);
    assert_eq!(list_projects(&conn, true).unwrap().len(), 2);

    // Hard delete succeeds when no tasks exist
    let del = archive_project(&conn, "new-app", true).expect("hard delete");
    assert_eq!(del["deleted"], true);
    assert!(get_project(&conn, "new-app").unwrap().is_none());

    // Hard delete blocked when tasks exist
    let err = archive_project(&conn, "peers-bridge", true).unwrap_err();
    assert!(matches!(err, DbError::Validation(_)));
}

#[test]
fn test_wbs_tree_date_inversion_and_cycle_guards() {
    let conn = setup_seeded();

    // WBS tree check: M1 has subtasks T-03 under T-02, T-05 under T-04
    let wbs = get_wbs(&conn, Some("peers-bridge")).expect("get_wbs");
    assert_eq!(wbs["project_id"], "peers-bridge");
    let milestones = wbs["milestones"].as_array().unwrap();
    assert_eq!(milestones.len(), 2);
    let m1_tasks = milestones[0]["tasks"].as_array().unwrap();
    assert_eq!(m1_tasks.len(), 4); // T-01, T-02(with T-03), T-04(with T-05), T-06
    let t02 = m1_tasks
        .iter()
        .find(|t| t["task_id"] == "T-02")
        .expect("T-02 root");
    assert_eq!(t02["children"].as_array().unwrap().len(), 1);
    assert_eq!(t02["children"][0]["task_id"], "T-03");
    assert!(!wbs["edges"].as_array().unwrap().is_empty());
    assert!(wbs["range"]["min_start_at"].is_i64());
    assert!(wbs["range"]["max_due_at"].is_i64());

    // Date inversion on create_milestone & update_milestone -> Validation
    let err = create_milestone(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "title": "역전 테스트",
            "start_at": 2000,
            "due_at": 1000
        }),
    )
    .unwrap_err();
    assert!(matches!(err, DbError::Validation(_)));

    let err = update_milestone(&conn, "M1", &json!({"start_at": 9_999_999_999_999i64, "due_at": 100}))
        .unwrap_err();
    assert!(matches!(err, DbError::Validation(_)));

    // Record milestone broadcast
    let bc = record_milestone_broadcast(&conn, "M1", 3, Some(1_700_000_000_000)).unwrap();
    assert_eq!(bc["notified_count"], 3);
    assert_eq!(bc["last_broadcast_at"], 1_700_000_000_000i64);

    // Date inversion on update_task -> Validation
    let err = update_task(&conn, "T-01", &json!({"start_at": 5000, "due_at": 1000}), "human")
        .unwrap_err();
    assert!(matches!(err, DbError::Validation(_)));

    // Self-parent -> Validation
    let err = update_task(&conn, "T-02", &json!({"parent_task_id": "T-02"}), "human").unwrap_err();
    assert!(matches!(err, DbError::Validation(_)));

    // Cyclic parent (T-03 is child of T-02, so setting T-02's parent to T-03 is cyclic) -> Validation
    let err = update_task(&conn, "T-02", &json!({"parent_task_id": "T-03"}), "human").unwrap_err();
    assert!(matches!(err, DbError::Validation(_)));

    // Valid schedule update writes task_audit
    let before_audit = list_task_audit(&conn, "T-07").unwrap().len();
    let updated = update_task(&conn, "T-07", &json!({"sort_order": 55}), "human").unwrap();
    assert_eq!(updated["sort_order"], 55);
    let after_audit = list_task_audit(&conn, "T-07").unwrap();
    assert_eq!(after_audit.len(), before_audit + 1);
    assert_eq!(after_audit.last().unwrap()["event"], "schedule_updated");
}

#[test]
fn test_glob_overlap_and_unapproved_area_block() {
    assert!(globs_overlap("src/api/**", "src/api/v2/**"));
    assert!(globs_overlap("src/api/v2/**", "src/api/**"));
    assert!(globs_overlap("**/*", "docs/**"));
    assert!(!globs_overlap("src/api/**", "src/web/**"));
    assert!(!globs_overlap("docs/**", ".github/**"));

    let conn = setup_seeded();

    // Overlapping glob rejected
    let err = create_area(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "name": "api-v2",
            "scope_globs": ["src/api/v2/**"]
        }),
    )
    .unwrap_err();
    assert!(matches!(err, DbError::Validation(_)));

    // Overly broad glob rejected
    let err = create_area(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "name": "all",
            "scope_globs": ["**/*"]
        }),
    )
    .unwrap_err();
    assert!(matches!(err, DbError::Validation(_)));

    // Creating task in unapproved area ('infra') fails with Validation
    let err = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "infra",
            "title": "CI 워크플로 수정"
        }),
    )
    .unwrap_err();
    assert!(matches!(err, DbError::Validation(_)));

    // After approval, creating task succeeds
    let approved = approve_area(&conn, "infra", "human").unwrap();
    assert_eq!(approved["approved_by"], "human");
    let task = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "infra",
            "title": "CI 워크플로 수정"
        }),
    )
    .unwrap();
    assert_eq!(task["area_id"], "infra");
    assert_eq!(task["branch"], "area/infra"); // direct mode
}

#[test]
fn test_transition_auto_blocker_and_thread_resolve_followup() {
    let conn = setup_seeded();

    // Transition T-05 (verifying) -> blocked creates auto blocker thread
    let blocked = transition_task(
        &conn,
        "T-05",
        "blocked",
        "mac-verifier",
        Some("외부 API 스펙 미확정"),
        None,
        None,
    )
    .expect("transition to blocked");
    assert_eq!(blocked["status"], "blocked");
    let auto_tid = blocked["auto_thread_id"]
        .as_str()
        .expect("auto_thread_id present")
        .to_string();

    let detail = get_thread_detail(&conn, &auto_tid).expect("thread detail");
    assert_eq!(detail["thread"]["kind"], "blocker");
    assert_eq!(detail["thread"]["severity"], "critical");
    assert_eq!(detail["thread"]["status"], "needs_human");
    assert_eq!(detail["thread"]["impact"]["task_id"], "T-05");
    assert_eq!(detail["comments"].as_array().unwrap().len(), 1);

    // Add comment & resolve with follow-up task
    let cmt = add_thread_comment(
        &conn,
        &auto_tid,
        "human",
        "스펙 확정됨",
        Some(&["area:api".to_string()]),
        None,
    )
    .unwrap();
    assert_eq!(cmt["thread_id"], auto_tid);

    let resolved = resolve_thread(
        &conn,
        &auto_tid,
        "v2 스펙 확정 및 후속 과제 등록",
        "human",
        true,
        Some("v2 스펙 반영"),
        None,
    )
    .expect("resolve_thread");
    assert_eq!(resolved["thread"]["status"], "resolved");
    let followup = &resolved["followup_task"];
    assert_eq!(followup["title"], "v2 스펙 반영");
    assert_eq!(followup["status"], "queued");
    assert!(get_task(&conn, followup["task_id"].as_str().unwrap())
        .unwrap()
        .is_some());

    // Manual thread creation with initial body
    let thr = create_thread(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "신규 협의",
            "body": "초기 코멘트"
        }),
    )
    .unwrap();
    assert_eq!(thr["comment_count"], 1);
}

#[test]
fn test_devices_live_active_tasks_and_overview_kpi_keys() {
    let conn = setup_seeded();

    // Seeded active tasks: a1-coder has T-05 (verifying) = 1; win-coder has T-06 (running) = 1; mac-coder = 0
    let devices = list_devices(&conn).unwrap();
    let find_active = |peer: &str| -> i64 {
        for d in &devices {
            for m in d["members"].as_array().unwrap() {
                if m["peer_id"] == peer {
                    return m["active_tasks"].as_i64().unwrap();
                }
            }
        }
        panic!("member {peer} not found");
    };
    assert_eq!(find_active("a1-coder"), 1);
    assert_eq!(find_active("win-coder"), 1);
    assert_eq!(find_active("mac-coder"), 0);

    // Transition T-07 to running assigned to a1-coder -> active_tasks becomes 2 immediately
    transition_task(&conn, "T-07", "running", "teamd", None, Some("a1-coder"), None).unwrap();
    let devices_after = list_devices(&conn).unwrap();
    let a1_active = devices_after
        .iter()
        .flat_map(|d| d["members"].as_array().unwrap())
        .find(|m| m["peer_id"] == "a1-coder")
        .unwrap()["active_tasks"]
        .as_i64()
        .unwrap();
    assert_eq!(a1_active, 2);

    // Create device & rotate token
    let dev = create_device(
        &conn,
        &json!({"host_id": "linux-ci", "display_name": "CI Runner", "tailscale_ip": "100.64.0.99"}),
    )
    .unwrap();
    let tok1 = dev["token"].as_str().unwrap().to_string();
    assert_eq!(tok1.len(), 32);
    let stored_hash1: String = conn
        .query_row(
            "SELECT token_hash FROM devices WHERE host_id = 'linux-ci'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored_hash1, hash_token(&tok1));

    let rot = rotate_device_token(&conn, "linux-ci").unwrap();
    let tok2 = rot["token"].as_str().unwrap().to_string();
    assert_ne!(tok1, tok2);
    let stored_hash2: String = conn
        .query_row(
            "SELECT token_hash FROM devices WHERE host_id = 'linux-ci'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored_hash2, hash_token(&tok2));

    // Overview KPI keys (both canonical & alias keys present and equal)
    let ov = get_overview(&conn, Some("peers-bridge"), None).unwrap();
    let kpi = &ov["kpi"];
    assert_eq!(kpi["done"], kpi["done_tasks"]);
    assert_eq!(kpi["total"], kpi["total_tasks"]);
    assert_eq!(kpi["at_risk"], kpi["at_risk_milestones"]);
    assert_eq!(kpi["drift_count"], kpi["drift_areas"]);
    assert_eq!(kpi["done"], 2);
    assert_eq!(kpi["total"], 8);
    assert_eq!(kpi["at_risk"], 1);
    assert_eq!(kpi["drift_count"], 1);

    // Inbox has all 4 kinds in seeded data
    let inbox = list_inbox(&conn, Some("peers-bridge")).unwrap();
    let kinds: HashSet<&str> = inbox
        .iter()
        .filter_map(|i| i["kind"].as_str())
        .collect();
    for k in ["area_approval", "thread", "blocked_task", "merge_pr"] {
        assert!(kinds.contains(k), "missing inbox kind: {k}");
    }
}

// ---------------------------------------------------------------------------
// BB-02: access-control persistence (app_settings / pairing_codes / credentials)
// ---------------------------------------------------------------------------

fn setup_empty() -> Connection {
    let conn = connect(Path::new(":memory:")).expect("connect in-memory");
    init_db(&conn).expect("init_db");
    conn
}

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
// BB-05/BB-06: thread_interactions (ask_user_question) unit tests
// ---------------------------------------------------------------------------

use serde_json::Value;

use crate::db::{
    add_task_comment, answer_thread_interaction, create_thread_interaction,
    dismiss_thread_interaction, find_last_agent_peer_for_task, find_last_agent_peer_for_thread,
    get_thread_interaction, list_interactions_scoped, list_thread_interactions,
    validate_interaction_answers, validate_interaction_questions, INTERACTION_TIMEOUT_DEFAULT_SEC,
    INTERACTION_TIMEOUT_MAX_SEC, INTERACTION_TIMEOUT_MIN_SEC,
};

fn sample_questions() -> Value {
    json!([
        {
            "id": "q1",
            "header": "배포 방향",
            "prompt": "v2 스키마를 이번 마일스톤에 병행 배포할까요?",
            "multi_select": false,
            "allow_free_text": true,
            "options": [
                {"value": "yes", "label": "병행 배포"},
                {"value": "no", "label": "보류"}
            ]
        },
        {
            "id": "q2",
            "header": "리스크",
            "prompt": "감수 가능한 리스크를 모두 고르세요.",
            "multi_select": true,
            "options": [
                {"value": "perf", "label": "성능", "description": "응답 지연 증가"},
                {"value": "compat", "label": "하위 호환"},
                {"value": "ops", "label": "운영 부담"}
            ]
        }
    ])
}

fn interaction_payload() -> String {
    serde_json::to_string(&json!({"questions": sample_questions()})).unwrap()
}

#[test]
fn test_thread_interaction_crud_expiry_answer_and_dismiss() {
    let conn = setup_seeded();
    // Timestamps anchored to wall-clock now: interactions expire relative to
    // real now_ms(), so far-future "now" values would sweep them to expired.
    let now = crate::db::now_ms();

    // Create on a seeded thread; task_id is inherited from the thread (T-05).
    let created = create_thread_interaction(
        &conn,
        "THR-03",
        None,
        None,
        &interaction_payload(),
        None,
        INTERACTION_TIMEOUT_DEFAULT_SEC,
    )
    .unwrap();
    let iid = created["interaction_id"].as_str().unwrap().to_string();
    assert!(iid.starts_with("int-"), "id prefix: {iid}");
    assert_eq!(created["thread_id"], "THR-03");
    assert_eq!(created["task_id"], "T-05");
    assert_eq!(created["kind"], "question_card");
    assert_eq!(created["status"], "open");
    assert_eq!(created["created_by"], "agent");
    assert_eq!(created["questions"].as_array().unwrap().len(), 2);
    assert_eq!(
        created["questions"][0]["options"].as_array().unwrap().len(),
        2
    );
    assert!(created["answers"].is_null());
    let created_at = created["created_at"].as_i64().unwrap();
    let expires_at = created["expires_at"].as_i64().unwrap();
    assert!(expires_at > created_at);

    // Explicit task_id overrides the thread's linked task.
    let override_case = create_thread_interaction(
        &conn,
        "THR-03",
        Some("T-06"),
        Some("approval_gate"),
        &interaction_payload(),
        Some("a1-coder"),
        600,
    )
    .unwrap();
    assert_eq!(override_case["task_id"], "T-06");
    assert_eq!(override_case["kind"], "approval_gate");
    assert_eq!(override_case["created_by"], "a1-coder");
    let override_id = override_case["interaction_id"].as_str().unwrap().to_string();

    // Unknown task / thread / kind are rejected.
    assert!(matches!(
        create_thread_interaction(&conn, "THR-03", Some("T-999"), None, &interaction_payload(), None, 1800),
        Err(DbError::Validation(_))
    ));
    assert!(matches!(
        create_thread_interaction(&conn, "THR-999", None, None, &interaction_payload(), None, 1800),
        Err(DbError::NotFound(_))
    ));
    assert!(matches!(
        create_thread_interaction(&conn, "THR-03", None, Some("bogus_kind"), &interaction_payload(), None, 1800),
        Err(DbError::Validation(_))
    ));

    // timeout_sec is clamped to [60, 604800].
    let low = create_thread_interaction(&conn, "THR-03", None, None, &interaction_payload(), None, 5)
        .unwrap();
    assert_eq!(
        low["expires_at"].as_i64().unwrap() - low["created_at"].as_i64().unwrap(),
        INTERACTION_TIMEOUT_MIN_SEC * 1000
    );
    let high = create_thread_interaction(
        &conn,
        "THR-03",
        None,
        None,
        &interaction_payload(),
        None,
        INTERACTION_TIMEOUT_MAX_SEC * 10,
    )
    .unwrap();
    assert_eq!(
        high["expires_at"].as_i64().unwrap() - high["created_at"].as_i64().unwrap(),
        INTERACTION_TIMEOUT_MAX_SEC * 1000
    );

    // Listing by thread and status.
    let all_open = list_thread_interactions(&conn, Some("THR-03"), Some("open"), now)
        .unwrap();
    assert_eq!(all_open.len(), 4);
    assert!(all_open
        .iter()
        .all(|i| i["thread_id"] == "THR-03" && i["status"] == "open"));

    // Scoped listing filters by thread/task/status.
    let scoped = list_interactions_scoped(
        &conn,
        None,
        Some("THR-03"),
        Some("T-06"),
        Some("open"),
        now,
    )
    .unwrap();
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0]["interaction_id"], override_id.as_str());

    // Answer with valid selections.
    let answers = json!([
        {"question_id": "q1", "selected": ["yes"]},
        {"question_id": "q2", "selected": ["perf", "ops"]}
    ]);
    let answered = answer_thread_interaction(
        &conn,
        &iid,
        &serde_json::to_string(&answers).unwrap(),
        "human",
        now + 1_000,
    )
    .unwrap();
    assert_eq!(answered["status"], "answered");
    assert_eq!(answered["answered_by"], "human");
    assert_eq!(answered["answered_at"], now + 1_000);
    assert_eq!(answered["answers"].as_array().unwrap().len(), 2);
    assert_eq!(answered["answers"][0]["selected"][0], "yes");

    // Double answer is rejected with Conflict (409 at HTTP layer).
    assert!(matches!(
        answer_thread_interaction(&conn, &iid, "[]", "human", now + 2_000),
        Err(DbError::Conflict(_))
    ));

    // Missing interaction -> NotFound.
    assert!(matches!(
        answer_thread_interaction(&conn, "int-does-not-exist", "[]", "human", now),
        Err(DbError::NotFound(_))
    ));

    // get_thread_interaction decodes payload/answers.
    let fetched = get_thread_interaction(&conn, &iid, now + 3_000)
        .unwrap()
        .expect("fetch answered");
    assert_eq!(fetched["status"], "answered");
    assert_eq!(fetched["questions"].as_array().unwrap().len(), 2);
    assert!(get_thread_interaction(&conn, "int-none", 1).unwrap().is_none());

    // Dismiss the second interaction, then verify terminal transitions fail.
    let dismissed = dismiss_thread_interaction(&conn, &override_id, "human", now + 4_000)
        .unwrap();
    assert_eq!(dismissed["status"], "dismissed");
    assert_eq!(dismissed["answered_by"], "human");
    assert!(matches!(
        dismiss_thread_interaction(&conn, &override_id, "human", now + 5_000),
        Err(DbError::Conflict(_))
    ));
    assert!(matches!(
        answer_thread_interaction(&conn, &override_id, "[]", "human", now + 5_000),
        Err(DbError::Conflict(_))
    ));

    // Expiry sweep: backdate a fresh open interaction, then verify reads mark
    // it expired and reject answering.
    let expiring = create_thread_interaction(
        &conn,
        "THR-03",
        None,
        None,
        &interaction_payload(),
        None,
        60,
    )
    .unwrap();
    let expiring_id = expiring["interaction_id"].as_str().unwrap().to_string();
    conn.execute(
        "UPDATE thread_interactions SET expires_at = 1 WHERE interaction_id = ?1",
        rusqlite::params![expiring_id],
    )
    .unwrap();
    let expired_view = get_thread_interaction(&conn, &expiring_id, now + 6_000)
        .unwrap()
        .expect("expired fetch");
    assert_eq!(expired_view["status"], "expired");
    assert!(matches!(
        answer_thread_interaction(&conn, &expiring_id, "[]", "human", now + 6_000),
        Err(DbError::Conflict(_))
    ));
    assert!(matches!(
        dismiss_thread_interaction(&conn, &expiring_id, "human", now + 6_000),
        Err(DbError::Conflict(_))
    ));
    let still_open = list_thread_interactions(&conn, Some("THR-03"), Some("open"), now + 6_000)
        .unwrap();
    assert!(still_open
        .iter()
        .all(|i| i["interaction_id"].as_str().unwrap() != expiring_id));
    let expired_list = list_thread_interactions(
        &conn,
        Some("THR-03"),
        Some("expired"),
        now + 6_000,
    )
    .unwrap();
    assert!(expired_list
        .iter()
        .any(|i| i["interaction_id"].as_str().unwrap() == expiring_id));

    // Thread detail now carries interactions.
    let detail = get_thread_detail(&conn, "THR-03").unwrap();
    let interactions = detail["interactions"].as_array().unwrap();
    assert!(interactions.len() >= 4);
    assert!(interactions
        .iter()
        .any(|i| i["status"] == "answered" && i["interaction_id"] == iid.as_str()));
}

#[test]
fn test_thread_interaction_question_and_answer_validation() {
    let valid = sample_questions();

    // --- questions schema ---
    for bad in [
        json!(null),
        json!("not-array"),
        json!([]),
        json!([{}]),
    ] {
        assert!(
            matches!(validate_interaction_questions(&bad), Err(DbError::Validation(_))),
            "expected Validation error for {bad}"
        );
    }

    // 11 questions exceeds maxItems 10.
    let too_many = Value::Array(
        (0..11)
            .map(|i| {
                json!({
                    "id": format!("q{i}"),
                    "header": "h",
                    "prompt": "p",
                    "options": [
                        {"value": "a", "label": "A"},
                        {"value": "b", "label": "B"}
                    ]
                })
            })
            .collect(),
    );
    assert!(matches!(
        validate_interaction_questions(&too_many),
        Err(DbError::Validation(_))
    ));

    let make_q = |mutator: Value| -> Value {
        let mut q = json!({
            "id": "q1",
            "header": "header",
            "prompt": "prompt",
            "options": [
                {"value": "a", "label": "A"},
                {"value": "b", "label": "B"}
            ]
        });
        if let Some(obj) = mutator.as_object() {
            for (k, v) in obj {
                q[k] = v.clone();
            }
        }
        json!([q])
    };

    // header > 32 chars
    let long_header = "한".repeat(33);
    assert!(matches!(
        validate_interaction_questions(&make_q(json!({"header": long_header}))),
        Err(DbError::Validation(_))
    ));
    // empty / missing prompt, over-long prompt
    assert!(matches!(
        validate_interaction_questions(&make_q(json!({"prompt": "   "}))),
        Err(DbError::Validation(_))
    ));
    let long_prompt = "p".repeat(2001);
    assert!(matches!(
        validate_interaction_questions(&make_q(json!({"prompt": long_prompt}))),
        Err(DbError::Validation(_))
    ));
    // empty id
    assert!(matches!(
        validate_interaction_questions(&make_q(json!({"id": " "}))),
        Err(DbError::Validation(_))
    ));
    // non-boolean multi_select
    assert!(matches!(
        validate_interaction_questions(&make_q(json!({"multi_select": "yes"}))),
        Err(DbError::Validation(_))
    ));
    // 1 option and 5 options
    let one_opt = json!([{
        "id": "q1", "header": "h", "prompt": "p",
        "options": [{"value": "a", "label": "A"}]
    }]);
    assert!(matches!(
        validate_interaction_questions(&one_opt),
        Err(DbError::Validation(_))
    ));
    let five_opts = json!([{
        "id": "q1", "header": "h", "prompt": "p",
        "options": [
            {"value": "a", "label": "A"}, {"value": "b", "label": "B"},
            {"value": "c", "label": "C"}, {"value": "d", "label": "D"},
            {"value": "e", "label": "E"}
        ]
    }]);
    assert!(matches!(
        validate_interaction_questions(&five_opts),
        Err(DbError::Validation(_))
    ));
    // duplicate option values + missing label
    let dup_values = json!([{
        "id": "q1", "header": "h", "prompt": "p",
        "options": [
            {"value": "a", "label": "A"}, {"value": "a", "label": "A2"}
        ]
    }]);
    assert!(matches!(
        validate_interaction_questions(&dup_values),
        Err(DbError::Validation(_))
    ));
    let no_label = json!([{
        "id": "q1", "header": "h", "prompt": "p",
        "options": [{"value": "a"}, {"value": "b", "label": "B"}]
    }]);
    assert!(matches!(
        validate_interaction_questions(&no_label),
        Err(DbError::Validation(_))
    ));
    // preview > 4096 bytes
    let big_preview = "x".repeat(4097);
    let big_prev_q = json!([{
        "id": "q1", "header": "h", "prompt": "p",
        "options": [
            {"value": "a", "label": "A", "preview": big_preview},
            {"value": "b", "label": "B"}
        ]
    }]);
    assert!(matches!(
        validate_interaction_questions(&big_prev_q),
        Err(DbError::Validation(_))
    ));
    // duplicate question ids
    let dup_arr = json!([make_q(json!({})), make_q(json!({}))]);
    assert!(matches!(
        validate_interaction_questions(&dup_arr),
        Err(DbError::Validation(_))
    ));

    // --- answers validation ---
    let payload = json!({"questions": valid});
    // valid full answer set
    let ok_answers = json!([
        {"question_id": "q1", "selected": ["yes"]},
        {"question_id": "q2", "selected": ["perf"]}
    ]);
    assert!(validate_interaction_answers(&payload, &ok_answers).is_ok());
    // free text alone is fine when allow_free_text defaults true
    let free_text = json!([
        {"question_id": "q1", "other_text": "직접 답변"},
        {"question_id": "q2", "selected": ["ops"]}
    ]);
    assert!(validate_interaction_answers(&payload, &free_text).is_ok());
    // non-array answers
    assert!(matches!(
        validate_interaction_answers(&payload, &json!({"x": 1})),
        Err(DbError::Validation(_))
    ));
    // unknown question id
    let unknown_q = json!([{"question_id": "qX", "selected": ["yes"]}, {"question_id": "q2", "selected": ["ops"]}]);
    assert!(matches!(
        validate_interaction_answers(&payload, &unknown_q),
        Err(DbError::Validation(_))
    ));
    // unknown option value
    let unknown_opt = json!([
        {"question_id": "q1", "selected": ["maybe"]},
        {"question_id": "q2", "selected": ["ops"]}
    ]);
    assert!(matches!(
        validate_interaction_answers(&payload, &unknown_opt),
        Err(DbError::Validation(_))
    ));
    // empty selection + empty other_text
    let empty_answer = json!([
        {"question_id": "q1", "selected": [], "other_text": "   "},
        {"question_id": "q2", "selected": ["ops"]}
    ]);
    assert!(matches!(
        validate_interaction_answers(&payload, &empty_answer),
        Err(DbError::Validation(_))
    ));
    // single-select receiving multiple values
    let multi_on_single = json!([
        {"question_id": "q1", "selected": ["yes", "no"]},
        {"question_id": "q2", "selected": ["ops"]}
    ]);
    assert!(matches!(
        validate_interaction_answers(&payload, &multi_on_single),
        Err(DbError::Validation(_))
    ));
    // missing required question
    let partial = json!([{"question_id": "q1", "selected": ["yes"]}]);
    assert!(matches!(
        validate_interaction_answers(&payload, &partial),
        Err(DbError::Validation(_))
    ));
    // duplicate answer rows for one question
    let dup_answers = json!([
        {"question_id": "q1", "selected": ["yes"]},
        {"question_id": "q1", "selected": ["no"]},
        {"question_id": "q2", "selected": ["ops"]}
    ]);
    assert!(matches!(
        validate_interaction_answers(&payload, &dup_answers),
        Err(DbError::Validation(_))
    ));
    // free text rejected when the question disallows it
    let no_free = json!({"questions": [
        {
            "id": "q1", "header": "h", "prompt": "p",
            "allow_free_text": false,
            "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}]
        }
    ]});
    let free_on_closed = json!([{"question_id": "q1", "other_text": "직접 답변"}]);
    assert!(matches!(
        validate_interaction_answers(&no_free, &free_on_closed),
        Err(DbError::Validation(_))
    ));
    // other_text > 4096 bytes
    let big_other = json!([
        {"question_id": "q1", "other_text": "x".repeat(4097)},
        {"question_id": "q2", "selected": ["ops"]}
    ]);
    assert!(matches!(
        validate_interaction_answers(&payload, &big_other),
        Err(DbError::Validation(_))
    ));
}

#[test]
fn test_find_last_agent_peer_for_thread_and_task() {
    let conn = setup_seeded();

    // THR-03: latest comment author is a1-coder (non-human) -> a1-coder.
    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-03").unwrap(),
        Some("a1-coder".to_string())
    );

    // A newer human comment must not change the peer (humans are skipped).
    add_thread_comment(&conn, "THR-03", "human", "사람 답장", None, None).unwrap();
    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-03").unwrap(),
        Some("a1-coder".to_string())
    );

    // A newer agent comment wins over older ones.
    add_thread_comment(&conn, "THR-03", "win-coder", "후속 처리 시작", None, None).unwrap();
    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-03").unwrap(),
        Some("win-coder".to_string())
    );

    // Human names are case/whitespace-insensitively skipped ("Human", " PM ").
    add_thread_comment(&conn, "THR-03", "  Human  ", "대소문자 무시", None, None).unwrap();
    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-03").unwrap(),
        Some("win-coder".to_string())
    );

    // Missing thread -> NotFound.
    assert!(matches!(
        find_last_agent_peer_for_thread(&conn, "THR-999"),
        Err(DbError::NotFound(_))
    ));

    // Thread with only human comments falls back to a non-human created_by,
    // then to the linked task's assignee.
    let human_thread = create_thread(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "사람 전용 스레드",
            "body": "human 작성",
            "task_id": "T-04"
        }),
    )
    .unwrap();
    let human_tid = human_thread["thread_id"].as_str().unwrap().to_string();
    // create_thread records created_by... the initial body comment author
    // determines the fallback chain; check the actual resolved value.
    let peer = find_last_agent_peer_for_thread(&conn, &human_tid).unwrap();
    // Either a non-human creator or the T-04 assignee (a1-coder) is acceptable.
    assert!(
        matches!(peer.as_deref(), Some("a1-coder") | None),
        "unexpected peer: {peer:?}"
    );

    // Task-side lookup: T-05 (THR-03 thread link, assignee a1-coder) —
    // after an agent task comment, that author wins; human task comments are
    // skipped and the assignee is the fallback.
    assert!(matches!(
        find_last_agent_peer_for_task(&conn, "T-999"),
        Err(DbError::NotFound(_))
    ));
    add_task_comment(&conn, "T-05", "human", "사람 확인", None, None, None).unwrap();
    let task_peer = find_last_agent_peer_for_task(&conn, "T-05").unwrap();
    assert!(
        matches!(task_peer.as_deref(), Some("a1-coder") | None),
        "unexpected task peer: {task_peer:?}"
    );
    add_task_comment(&conn, "T-05", "mac-coder", "과제 코멘트", None, None, None).unwrap();
    assert_eq!(
        find_last_agent_peer_for_task(&conn, "T-05").unwrap(),
        Some("mac-coder".to_string())
    );
}

#[test]
fn test_find_last_agent_peer_resolves_alias_and_project_assignee_fallback() {
    let conn = setup_seeded();

    conn.execute(
        "INSERT INTO members (
            peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at
        ) VALUES (?1, 'a1', ?2, ?3, 'openbot', '[]', 1, 1, 100)",
        rusqlite::params!["251ucf1b", "hackathon-agent", "해커톤"],
    )
    .unwrap();

    create_project(&conn, &json!({"project_id": "p-df", "repo": "acme/df-wake"})).unwrap();
    let area = create_area(
        &conn,
        &json!({
            "project_id": "p-df",
            "area_id": "df-area",
            "name": "DF 영역",
            "scope_globs": ["df/**"],
            "branch": "area/df"
        }),
    )
    .unwrap();
    approve_area(&conn, area["area_id"].as_str().unwrap(), "human").unwrap();

    create_task(
        &conn,
        &json!({
            "project_id": "p-df",
            "area_id": "df-area",
            "task_id": "T-DF03",
            "title": "취소된 노출 본실행",
            "status": "cancelled"
        }),
    )
    .unwrap();
    create_task(
        &conn,
        &json!({
            "project_id": "p-df",
            "area_id": "df-area",
            "task_id": "T-DF05",
            "title": "실행 중인 후속 과제",
            "status": "running",
            "assignee_id": "251ucf1b"
        }),
    )
    .unwrap();

    create_thread(
        &conn,
        &json!({
            "project_id": "p-df",
            "area_id": "df-area",
            "task_id": "T-DF03",
            "thread_id": "THR-DF03",
            "kind": "decision",
            "title": "[차단] DF-03 Exposure 본실행",
            "created_by": "hackathon-bot",
            "body": "브로커 별칭으로 남긴 차단 보고"
        }),
    )
    .unwrap();

    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-DF03").unwrap(),
        Some("251ucf1b".to_string())
    );

    add_thread_comment(&conn, "THR-DF03", "해커톤", "표시 이름으로 남긴 댓글", None, None).unwrap();
    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-DF03").unwrap(),
        Some("251ucf1b".to_string())
    );

    create_project(&conn, &json!({"project_id": "p-roster", "repo": "acme/df-roster"})).unwrap();
    for (peer_id, role, active) in [
        ("roster-active", "coder", 1),
        ("roster-inactive", "coder", 0),
        ("roster-reporter", "reporter", 1),
    ] {
        conn.execute(
            "INSERT INTO members (
                peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at
            ) VALUES (?1, 'a1', ?1, ?1, ?2, '[]', 1, ?3, 100)",
            rusqlite::params![peer_id, role, active],
        )
        .unwrap();
    }
    for (peer_id, assigned_at) in [
        ("roster-active", 100),
        ("roster-inactive", 200),
        ("roster-reporter", 300),
    ] {
        conn.execute(
            "INSERT INTO project_members (
                project_id, peer_id, project_role, owned_area_ids_json, notes, assigned_at
            ) VALUES ('p-roster', ?1, 'contributor', '[]', '', ?2)",
            rusqlite::params![peer_id, assigned_at],
        )
        .unwrap();
    }
    create_thread(
        &conn,
        &json!({
            "project_id": "p-roster",
            "thread_id": "THR-ROSTER",
            "title": "프로젝트 멤버 fallback",
            "created_by": "human"
        }),
    )
    .unwrap();

    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-ROSTER").unwrap(),
        Some("roster-active".to_string())
    );
}


fn insert_wake_test_member(conn: &Connection, peer_id: &str, role: &str, active: i64, created_at: i64) {
    conn.execute(
        "INSERT OR IGNORE INTO devices (
            host_id, display_name, token_hash, status, created_at
        ) VALUES ('wake-host', 'Wake test host', 'wake-token', 'active', 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO members (
            peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at
        ) VALUES (?1, 'wake-host', ?1, ?1, ?2, '[]', 1, ?3, ?4)",
        rusqlite::params![peer_id, role, active, created_at],
    )
    .unwrap();
}

fn create_wake_test_project(conn: &Connection, project_id: &str) -> String {
    create_project(
        conn,
        &json!({
            "project_id": project_id,
            "repo": format!("acme/{project_id}")
        }),
    )
    .unwrap();
    let area_id = format!("{project_id}-area");
    create_area(
        conn,
        &json!({
            "project_id": project_id,
            "area_id": area_id,
            "name": format!("{project_id} area"),
            "scope_globs": [format!("{project_id}/**")],
            "branch": format!("area/{project_id}")
        }),
    )
    .unwrap();
    approve_area(conn, &area_id, "human").unwrap();
    area_id
}

fn create_wake_test_task(
    conn: &Connection,
    project_id: &str,
    area_id: &str,
    task_id: &str,
    status: &str,
    assignee_id: Option<&str>,
) {
    let mut data = json!({
        "project_id": project_id,
        "area_id": area_id,
        "task_id": task_id,
        "title": format!("{task_id} title"),
        "status": status
    });
    if let Some(assignee) = assignee_id {
        data["assignee_id"] = json!(assignee);
    }
    create_task(conn, &data).unwrap();
}

fn insert_thread_comment_at(
    conn: &Connection,
    thread_id: &str,
    comment_id: &str,
    author: &str,
    created_at: i64,
) {
    conn.execute(
        "INSERT INTO thread_comments (
            comment_id, thread_id, author, body, mentions, created_at
        ) VALUES (?1, ?2, ?3, 'wake test comment', '[]', ?4)",
        rusqlite::params![comment_id, thread_id, author, created_at],
    )
    .unwrap();
}

fn insert_task_comment_at(
    conn: &Connection,
    task_id: &str,
    comment_id: &str,
    author: &str,
    created_at: i64,
) {
    conn.execute(
        "INSERT INTO task_comments (
            comment_id, task_id, author, body, mentions, created_at
        ) VALUES (?1, ?2, ?3, 'wake test comment', '[]', ?4)",
        rusqlite::params![comment_id, task_id, author, created_at],
    )
    .unwrap();
}

#[test]
fn test_find_last_agent_peer_scans_full_comment_history_before_project_fallback() {
    let conn = setup_empty();
    insert_wake_test_member(&conn, "251ucf1b", "coder", 1, 100);
    insert_wake_test_member(&conn, "other-active", "coder", 1, 200);
    insert_wake_test_member(&conn, "scan-reporter", "reporter", 1, 300);
    insert_wake_test_member(&conn, "scan-inactive", "coder", 0, 400);
    let area_id = create_wake_test_project(&conn, "p-scan");

    create_wake_test_task(&conn, "p-scan", &area_id, "T-SCAN", "cancelled", None);
    create_wake_test_task(
        &conn,
        "p-scan",
        &area_id,
        "T-DISTRACT",
        "running",
        Some("other-active"),
    );
    create_thread(
        &conn,
        &json!({
            "project_id": "p-scan",
            "area_id": area_id,
            "task_id": "T-SCAN",
            "thread_id": "THR-SCAN",
            "title": "full scan thread",
            "created_by": "human"
        }),
    )
    .unwrap();

    for (suffix, author, created_at) in [
        ("1", "251ucf1b", 100),
        ("2", "hackathon-bot", 200),
        ("3", "scan-reporter", 300),
        ("4", "scan-inactive", 400),
    ] {
        insert_thread_comment_at(
            &conn,
            "THR-SCAN",
            &format!("thr-scan-{suffix}"),
            author,
            created_at,
        );
        insert_task_comment_at(
            &conn,
            "T-SCAN",
            &format!("task-scan-{suffix}"),
            author,
            created_at,
        );
    }

    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-SCAN").unwrap(),
        Some("251ucf1b".to_string())
    );
    assert_eq!(
        find_last_agent_peer_for_task(&conn, "T-SCAN").unwrap(),
        Some("251ucf1b".to_string())
    );
}

#[test]
fn test_find_last_agent_peer_never_returns_human_assignee() {
    let conn = setup_empty();
    insert_wake_test_member(&conn, "human", "owner", 1, 100);
    let area_id = create_wake_test_project(&conn, "p-human-wake");
    create_wake_test_task(
        &conn,
        "p-human-wake",
        &area_id,
        "T-HUMAN-WAKE",
        "running",
        Some("human"),
    );
    create_thread(
        &conn,
        &json!({
            "project_id": "p-human-wake",
            "area_id": area_id,
            "task_id": "T-HUMAN-WAKE",
            "thread_id": "THR-HUMAN-WAKE",
            "title": "human assignee thread",
            "created_by": "human"
        }),
    )
    .unwrap();

    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-HUMAN-WAKE").unwrap(),
        None
    );
    assert_eq!(
        find_last_agent_peer_for_task(&conn, "T-HUMAN-WAKE").unwrap(),
        None
    );
}

#[test]
fn test_find_last_agent_peer_blocks_known_reporter_and_inactive_raw_fallback() {
    let conn = setup_empty();
    insert_wake_test_member(&conn, "wake-reporter", "reporter", 1, 100);
    insert_wake_test_member(&conn, "wake-inactive", "coder", 0, 200);
    let area_id = create_wake_test_project(&conn, "p-blocked-wake");

    for (suffix, author) in [("reporter", "wake-reporter"), ("inactive", "wake-inactive")] {
        let task_id = format!("T-BLOCKED-{suffix}");
        let thread_id = format!("THR-BLOCKED-{suffix}");
        create_wake_test_task(
            &conn,
            "p-blocked-wake",
            &area_id,
            &task_id,
            "cancelled",
            None,
        );
        create_thread(
            &conn,
            &json!({
                "project_id": "p-blocked-wake",
                "area_id": area_id,
                "task_id": task_id,
                "thread_id": thread_id,
                "title": format!("blocked raw fallback {suffix}"),
                "created_by": "human"
            }),
        )
        .unwrap();
        insert_thread_comment_at(
            &conn,
            &thread_id,
            &format!("thr-blocked-{suffix}"),
            author,
            100,
        );
        insert_task_comment_at(
            &conn,
            &task_id,
            &format!("task-blocked-{suffix}"),
            author,
            100,
        );

        assert_eq!(
            find_last_agent_peer_for_thread(&conn, &thread_id).unwrap(),
            None,
            "{author} must not leak through thread raw fallback"
        );
        assert_eq!(
            find_last_agent_peer_for_task(&conn, &task_id).unwrap(),
            None,
            "{author} must not leak through task raw fallback"
        );
    }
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


/// UXI-R01: opening a legacy (pre-UXI) production DB with the current schema
/// preserves every existing row, backfills valid defaults for the additive
/// columns, and enables the new CRUD surfaces (git context, timeline,
/// project members, participants) — zero data loss, zero destructive DDL.
#[test]
fn test_legacy_db_additive_migration_preserves_rows() {
    let tmp_path = std::env::temp_dir().join(format!(
        "teamd_core_legacy_{}.db",
        new_id("")
    ));

    // 1. Create the OLD schema (no UXI columns, no project_members table).
    {
        let legacy = connect(&tmp_path).expect("connect legacy");
        legacy
            .execute_batch(
                "PRAGMA foreign_keys=ON;
                CREATE TABLE projects (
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
                CREATE TABLE devices (
                    host_id      TEXT PRIMARY KEY,
                    display_name TEXT NOT NULL,
                    tailscale_ip TEXT,
                    token_hash   TEXT NOT NULL,
                    status       TEXT NOT NULL DEFAULT 'active',
                    last_seen_at INTEGER,
                    created_at   INTEGER NOT NULL
                );
                CREATE TABLE members (
                    peer_id      TEXT PRIMARY KEY,
                    host_id      TEXT NOT NULL REFERENCES devices(host_id),
                    agent_id     TEXT NOT NULL,
                    display_name TEXT NOT NULL,
                    role         TEXT NOT NULL DEFAULT 'coder',
                    skills       TEXT NOT NULL DEFAULT '[]',
                    capacity     INTEGER NOT NULL DEFAULT 1,
                    active       INTEGER NOT NULL DEFAULT 1,
                    created_at   INTEGER NOT NULL
                );
                CREATE TABLE areas (
                    area_id        TEXT PRIMARY KEY,
                    project_id     TEXT NOT NULL REFERENCES projects(project_id),
                    name           TEXT NOT NULL,
                    scope_globs    TEXT NOT NULL,
                    branch         TEXT NOT NULL,
                    branch_mode    TEXT NOT NULL DEFAULT 'two_tier',
                    owner_host_id  TEXT REFERENCES devices(host_id),
                    base_commit    TEXT NOT NULL,
                    merge_order    TEXT NOT NULL DEFAULT '[]',
                    branch_state   TEXT NOT NULL DEFAULT 'provisioned',
                    head_sha       TEXT,
                    ahead_by       INTEGER NOT NULL DEFAULT 0,
                    behind_by      INTEGER NOT NULL DEFAULT 0,
                    open_pr_number INTEGER,
                    ci_status      TEXT,
                    mergeable_state TEXT,
                    area_violation INTEGER NOT NULL DEFAULT 0,
                    last_synced_at INTEGER,
                    approved_by    TEXT,
                    approved_at    INTEGER,
                    created_at     INTEGER NOT NULL,
                    UNIQUE(project_id, name)
                );
                CREATE TABLE tasks (
                    task_id        TEXT PRIMARY KEY,
                    project_id     TEXT NOT NULL REFERENCES projects(project_id),
                    milestone_id   TEXT,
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
                    updated_at     INTEGER NOT NULL
                );
                CREATE TABLE task_audit (
                    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
                    task_id TEXT NOT NULL,
                    at      INTEGER NOT NULL,
                    actor   TEXT NOT NULL,
                    event   TEXT NOT NULL,
                    detail  TEXT
                );
                CREATE TABLE task_comments (
                    comment_id   TEXT PRIMARY KEY,
                    task_id      TEXT NOT NULL,
                    author       TEXT NOT NULL,
                    body         TEXT NOT NULL,
                    mentions     TEXT NOT NULL DEFAULT '[]',
                    evidence_ref TEXT,
                    created_at   INTEGER NOT NULL
                );
                ",
            )
            .expect("create legacy schema");

        // 2. Insert legacy production rows: project, device, member, area,
        //    task, audit, comment.
        let ts = 1_700_000_000_000i64;
        legacy
            .execute(
                "INSERT INTO projects (project_id, repo, default_branch, ci_ready, drift_warn_n, created_at)
                 VALUES ('PRJ-L', 'legacy/old-repo', 'main', 1, 25, ?1)",
                [ts],
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at)
                 VALUES ('HOST-L', 'Legacy Host', 'x', 'active', ?1, ?1)",
                [ts],
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, created_at)
                 VALUES ('PEER-L', 'HOST-L', 'legacy-agent', 'Legacy Peer', 'coder', ?1)",
                [ts],
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, owner_host_id,
                    base_commit, branch_state, approved_by, approved_at, created_at)
                 VALUES ('AREA-L', 'PRJ-L', 'legacy', 'src/legacy/**', 'area/legacy', 'HOST-L',
                    'deadbeef', 'active', 'human', ?1, ?1)",
                [ts],
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO tasks (task_id, project_id, area_id, title, priority, status, assignee_id,
                    created_by, created_at, updated_at)
                 VALUES ('T-L', 'PRJ-L', 'AREA-L', '레거시 과제', 'P1', 'running', 'PEER-L',
                    'human', ?1, ?1)",
                [ts],
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO task_audit (task_id, at, actor, event, detail)
                 VALUES ('T-L', ?1, 'human', 'created', '{\"status\": \"queued\"}')",
                [ts],
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO task_comments (comment_id, task_id, author, body, created_at)
                 VALUES ('CMT-L', 'T-L', 'PEER-L', '레거시 코멘트', ?1)",
                [ts],
            )
            .unwrap();
    } // drop -> WAL checkpoint on close

    // 3. Reopen with the CURRENT schema runner (idempotent migration).
    let conn = connect(&tmp_path).expect("reopen legacy db");
    init_db(&conn).expect("migrate legacy db");

    // 4. All legacy rows survive intact.
    let projects = list_projects(&conn, true).unwrap();
    let proj = projects
        .iter()
        .find(|p| p["project_id"].as_str() == Some("PRJ-L"))
        .expect("legacy project survived");
    assert_eq!(proj["repo"].as_str(), Some("legacy/old-repo"));
    assert_eq!(proj["drift_warn_n"], 25);

    let devices = list_devices(&conn).unwrap();
    let dev = devices
        .iter()
        .find(|d| d["host_id"].as_str() == Some("HOST-L"))
        .expect("legacy device survived");
    assert_eq!(dev["display_name"].as_str(), Some("Legacy Host"));

    let areas = list_areas(&conn, Some("PRJ-L")).unwrap();
    let area = areas
        .iter()
        .find(|a| a["area_id"].as_str() == Some("AREA-L"))
        .expect("legacy area survived");
    assert_eq!(area["branch"].as_str(), Some("area/legacy"));

    let task = get_task(&conn, "T-L").unwrap().expect("legacy task survived");
    assert_eq!(task["title"].as_str(), Some("레거시 과제"));
    assert_eq!(task["assignee_id"].as_str(), Some("PEER-L"));
    assert_eq!(task["status"].as_str(), Some("running"));

    // 5. New columns have valid defaults (no NULLs, no broken JSON).
    assert_eq!(task["description"].as_str(), Some(""));
    assert!(task["spec_path"].is_null() && task["spec_url"].is_null());
    assert!(task["issue_url"].is_null() && task["issue_number"].is_null());
    assert_eq!(task["acceptance_criteria"].as_array().map(Vec::len), Some(0));
    assert_eq!(task["checklist_done"], 0);
    assert_eq!(task["checklist_total"], 0);

    assert_eq!(area["pr_additions"], 0);
    assert_eq!(area["pr_deletions"], 0);
    assert_eq!(area["pr_changed_files"], 0);
    assert_eq!(area["recent_commits"].as_array().map(Vec::len), Some(0));
    assert_eq!(area["pr_files"].as_array().map(Vec::len), Some(0));
    assert_eq!(area["ci_checks"].as_array().map(Vec::len), Some(0));

    // 6. New CRUD surfaces work on the migrated DB.
    // 6a. Timeline merges the legacy comment (entry_kind default "comment")
    //     with the legacy audit row, chronologically.
    let timeline = get_task_timeline(&conn, "T-L").unwrap();
    assert!(timeline.len() >= 2, "{timeline:?}");
    let types: Vec<&str> = timeline.iter().filter_map(|e| e["type"].as_str()).collect();
    assert!(types.contains(&"comment"), "{types:?}");
    assert!(types.contains(&"audit"), "{types:?}");
    let legacy_comment = timeline
        .iter()
        .find(|e| e["comment_id"].as_str() == Some("CMT-L"))
        .expect("legacy comment in timeline");
    assert_eq!(legacy_comment["entry_kind"].as_str(), Some("comment"));
    assert_eq!(legacy_comment["body"].as_str(), Some("레거시 코멘트"));

    // 6b. A newly added typed comment works alongside legacy rows.
    let new_comment = add_task_comment(
        &conn,
        "T-L",
        "PEER-L",
        "마이그레이션 후 신규 워크로그",
        None,
        None,
        Some("worklog"),
    )
    .unwrap();
    assert_eq!(new_comment["entry_kind"].as_str(), Some("worklog"));

    // 6c. Area git context persists on the migrated area.
    let commits = json!([{
        "sha": "abc1234def567890abc1234def567890abc12345",
        "short_sha": "abc1234",
        "message": "legacy: 컨텍스트 저장 확인",
        "author": "Legacy Peer",
        "date": "2023-11-14T22:13:20Z",
        "url": "https://example.com/commit/abc1234"
    }]);
    let pr_files = json!([{
        "filename": "src/legacy/a.ts",
        "status": "modified",
        "additions": 10,
        "deletions": 2,
        "violation": false,
    }]);
    let ci_checks = json!([{
        "name": "legacy-check",
        "status": "completed",
        "conclusion": "success",
        "url": "https://example.com/check",
    }]);
    update_area_git_context(
        &conn,
        "AREA-L",
        Some(commits.as_array().unwrap()),
        Some("legacy PR"),
        Some("레거시 맥락 요약입니다."),
        Some(12),
        Some(3),
        Some(2),
        Some(pr_files.as_array().unwrap()),
        Some(ci_checks.as_array().unwrap()),
    )
    .unwrap();
    let areas = list_areas(&conn, Some("PRJ-L")).unwrap();
    let area = areas
        .iter()
        .find(|a| a["area_id"].as_str() == Some("AREA-L"))
        .unwrap();
    assert_eq!(area["pr_title"].as_str(), Some("legacy PR"));
    assert_eq!(area["pr_additions"], 12);
    assert_eq!(area["recent_commits"].as_array().map(Vec::len), Some(1));

    // 6d. Project member CRUD + unified participants work on the migrated DB.
    let member = upsert_project_member(
        &conn,
        "PRJ-L",
        "PEER-L",
        "레거시 리드",
        &["AREA-L".to_string()],
        "마이그레이션된 멤버",
    )
    .unwrap();
    assert_eq!(member["project_role"].as_str(), Some("레거시 리드"));
    assert_eq!(member["owned_area_ids"], json!(["AREA-L"]));
    let listed = list_project_members(&conn, "PRJ-L").unwrap();
    assert_eq!(listed.len(), 1);

    let participants = list_project_participants(&conn, Some("PRJ-L")).unwrap();
    let peer = participants
        .iter()
        .find(|p| p["peer_id"].as_str() == Some("PEER-L"))
        .expect("PEER-L is an explicit participant");
    assert_eq!(peer["source"].as_str(), Some("explicit"));
    assert_eq!(peer["project_ids"], json!(["PRJ-L"]));
    assert!(peer["owned_areas"].as_array().unwrap().iter().any(|a| a["area_id"] == json!("AREA-L")));

    let scoped = list_devices_scoped(&conn, Some("PRJ-L")).unwrap();
    let host = scoped
        .iter()
        .find(|d| d["host_id"].as_str() == Some("HOST-L"))
        .expect("legacy host scoped");
    assert_eq!(host["in_project"], true);
    assert_eq!(host["project_ids"], json!(["PRJ-L"]));

    let deleted = delete_project_member(&conn, "PRJ-L", "PEER-L").unwrap();
    assert_eq!(deleted["ok"], true);
    assert!(list_project_members(&conn, "PRJ-L").unwrap().is_empty());
    // Still an inferred participant via tasks.assignee_id.
    let participants = list_project_participants(&conn, Some("PRJ-L")).unwrap();
    assert!(participants
        .iter()
        .any(|p| p["peer_id"].as_str() == Some("PEER-L") && p["source"].as_str() == Some("inferred")));

    drop(conn);
    let _ = std::fs::remove_file(&tmp_path);
    let _ = std::fs::remove_file(format!("{}-wal", tmp_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", tmp_path.display()));
}

#[test]
fn test_hdb_decision_brief_waiting_on_and_option_resolve() {
    let conn = setup_seeded();

    let area = create_area(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "AREA-HDB-DECISION",
            "name": "HDB 결정 영역",
            "scope_globs": ["hdb/decision/**"],
            "branch": "area/hdb-decision"
        }),
    )
    .expect("create AREA-prefixed area");
    approve_area(&conn, area["area_id"].as_str().unwrap(), "human").unwrap();

    let created = create_thread(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "AREA-HDB-DECISION",
            "related_areas": ["AREA-HDB-DECISION"],
            "kind": "decision",
            "severity": "warn",
            "status": "needs_human",
            "title": "HDB 결정 브리프",
            "decision_question": "외부 승인 전에 계속 진행할까요?",
            "context_summary": "외부 벤더 확인이 필요하지만 내부 구현은 시작할 수 있습니다.",
            "options": [
                {"id": "opt-wait", "label": "승인 대기", "detail": "벤더 답변 후 착수", "recommended": false},
                {"id": "opt-start", "label": "내부 구현 선행", "detail": "인터페이스만 고정하고 시작", "recommended": true}
            ],
            "recommendation": "내부 구현 선행",
            "approve_effect": "인터페이스 계약을 먼저 확정합니다.",
            "reject_effect": "벤더 답변까지 구현을 보류합니다.",
            "waiting_on": "human"
        }),
    )
    .expect("create decision brief thread");
    let thread_id = created["thread_id"].as_str().unwrap().to_string();
    assert_eq!(created["decision_question"], "외부 승인 전에 계속 진행할까요?");
    assert_eq!(created["context_summary"], "외부 벤더 확인이 필요하지만 내부 구현은 시작할 수 있습니다.");
    assert_eq!(created["recommendation"], "내부 구현 선행");
    assert_eq!(created["approve_effect"], "인터페이스 계약을 먼저 확정합니다.");
    assert_eq!(created["reject_effect"], "벤더 답변까지 구현을 보류합니다.");
    assert_eq!(created["waiting_on"], "human");
    assert_eq!(created["related_area_names"], json!(["HDB 결정 영역"]));
    let options = created["options"].as_array().expect("options array");
    assert_eq!(options.len(), 2);
    assert_eq!(options[1]["recommended"], true);

    assert!(list_inbox(&conn, Some("peers-bridge"))
        .unwrap()
        .iter()
        .any(|item| item["ref_id"].as_str() == Some(thread_id.as_str())));
    let external_before = get_overview(&conn, Some("peers-bridge"), None).unwrap()["counts"]
        ["external_waiting_threads"]
        .as_i64()
        .unwrap();

    let updated = update_thread(
        &conn,
        &thread_id,
        &json!({
            "waiting_on": "external",
            "waiting_reason": "벤더 API 승인 회신 대기"
        }),
    )
    .expect("move decision to external waiting");
    assert_eq!(updated["waiting_on"], "external");
    assert_eq!(updated["waiting_reason"], "벤더 API 승인 회신 대기");
    assert_eq!(updated["status"], "open");
    assert!(!list_inbox(&conn, Some("peers-bridge"))
        .unwrap()
        .iter()
        .any(|item| item["ref_id"].as_str() == Some(thread_id.as_str())));
    let external_after = get_overview(&conn, Some("peers-bridge"), None).unwrap()["counts"]
        ["external_waiting_threads"]
        .as_i64()
        .unwrap();
    assert_eq!(external_after, external_before + 1);

    let resolved = resolve_thread_with_options(
        &conn,
        &thread_id,
        "인터페이스를 고정하고 내부 구현을 시작합니다.",
        "human",
        false,
        None,
        None,
        Some("opt-start"),
        None,
    )
    .expect("resolve with selected option");
    let thread = &resolved["thread"];
    assert_eq!(thread["status"], "resolved");
    assert_eq!(thread["waiting_on"], "none");
    assert!(thread["resolution"]
        .as_str()
        .unwrap()
        .contains("내부 구현 선행"));
}

#[test]
fn test_hdb_task_hygiene_dedup_worklog_and_cross_project_milestone() {
    let conn = setup_seeded();

    let other_project = create_project(&conn, &json!({"repo": "acme/hdb-other"}))
        .expect("create second project");
    let other_project_id = other_project["project_id"].as_str().unwrap().to_string();
    create_milestone(
        &conn,
        &json!({
            "project_id": other_project_id,
            "milestone_id": "MS-HDB-OTHER",
            "title": "다른 프로젝트 마일스톤"
        }),
    )
    .expect("create cross-project milestone");

    let err = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "milestone_id": "MS-HDB-OTHER",
            "title": "교차 프로젝트 마일스톤 생성 차단"
        }),
    )
    .expect_err("create_task must reject a foreign milestone");
    assert!(err.to_string().contains("does not belong"), "{err}");

    let task = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "milestone_id": "M1",
            "title": "HDB 위생 검증 과제",
            "assignee_id": "a1-coder",
            "description": "중복 blocked 스레드와 작업 로그를 검증합니다."
        }),
    )
    .expect("create hygiene task");
    let task_id = task["task_id"].as_str().unwrap().to_string();
    let err = update_task(
        &conn,
        &task_id,
        &json!({"milestone_id": "MS-HDB-OTHER"}),
        "human",
    )
    .expect_err("update_task must reject a foreign milestone");
    assert!(err.to_string().contains("does not belong"), "{err}");

    create_thread(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "task_id": task_id,
            "kind": "blocker",
            "severity": "critical",
            "status": "needs_human",
            "title": "기존 차단 스레드",
            "body": "같은 과제의 열린 차단 스레드"
        }),
    )
    .expect("create pre-existing blocker thread");
    let count_blocker_threads = |conn: &Connection, task_id: &str| -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM threads WHERE task_id = ? AND kind = 'blocker' AND status IN ('open', 'needs_human')",
            [task_id],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(count_blocker_threads(&conn, &task_id), 1);

    let blocked = transition_task(
        &conn,
        &task_id,
        "blocked",
        "human",
        Some("외부 벤더 승인 대기"),
        None,
        None,
    )
    .expect("transition to blocked");
    assert_eq!(blocked["status"], "blocked");
    assert!(blocked.get("auto_thread_id").is_none_or(Value::is_null));
    assert_eq!(count_blocker_threads(&conn, &task_id), 1);

    let timeline = get_task_timeline(&conn, &task_id).expect("task timeline");
    assert!(timeline.iter().any(|entry| {
        entry["type"].as_str() == Some("worklog")
            && entry["body"]
                .as_str()
                .unwrap_or("")
                .contains("외부 벤더 승인 대기")
    }), "missing blocked close-reason worklog: {timeline:?}");

    let listed = list_tasks(&conn, Some("peers-bridge"), None, None, None).unwrap();
    let listed_task = listed
        .iter()
        .find(|t| t["task_id"].as_str() == Some(task_id.as_str()))
        .expect("created task in list_tasks");
    assert_eq!(listed_task["assignee_name"], "A1 코더");
    assert_eq!(listed_task["milestone_title"], "v0.2 분산 검증 파이프라인");

    let updated_area = update_area(
        &conn,
        "api",
        &json!({"description": "사람이 읽을 수 있는 API 영역 설명"}),
    )
    .expect("update area description");
    assert_eq!(updated_area["description"], "사람이 읽을 수 있는 API 영역 설명");
    let persisted = list_areas(&conn, Some("peers-bridge"))
        .unwrap()
        .into_iter()
        .find(|a| a["area_id"].as_str() == Some("api"))
        .expect("api area");
    assert_eq!(persisted["description"], "사람이 읽을 수 있는 API 영역 설명");
}

#[test]
fn test_project_summary_live_working_vs_stale_running_and_worklog_touch() {
    let conn = setup_empty();
    create_project(
        &conn,
        &json!({
            "project_id": "live-proj",
            "repo": "acme/live-proj",
            "name": "Live Liveness"
        }),
    )
    .expect("create project");
    create_area(
        &conn,
        &json!({
            "project_id": "live-proj",
            "area_id": "live-area",
            "name": "live-area",
            "scope_globs": ["src/live/**"],
            "branch": "area/live-area"
        }),
    )
    .expect("create area");
    approve_area(&conn, "live-area", "human").expect("approve area");

    let now = crate::db::now_ms();
    let stale_at = now - 20 * 60 * 1000;
    let task = create_task(
        &conn,
        &json!({
            "project_id": "live-proj",
            "area_id": "live-area",
            "task_id": "T-LIVE-STALE",
            "title": "stale running task",
            "status": "running"
        }),
    )
    .expect("create running task");
    assert_eq!(task["status"], "running");
    conn.execute(
        "UPDATE tasks SET updated_at = ?1, last_heartbeat = NULL, lease_until = NULL WHERE task_id = ?2",
        rusqlite::params![stale_at, "T-LIVE-STALE"],
    )
    .expect("make task stale");

    let summary = get_project(&conn, "live-proj")
        .expect("get project")
        .expect("project exists")["summary"]
        .clone();
    assert_eq!(summary["task_running"], 1);
    assert_eq!(summary["task_live_working"], 0);
    assert_eq!(summary["last_active_at"], stale_at);

    let before_worklog = crate::db::now_ms();
    add_task_comment(
        &conn,
        "T-LIVE-STALE",
        "mac-coder",
        "worklog: still making progress",
        None,
        None,
        Some("worklog"),
    )
    .expect("add worklog");
    let (heartbeat, updated): (Option<i64>, i64) = conn
        .query_row(
            "SELECT last_heartbeat, updated_at FROM tasks WHERE task_id = ?1",
            ["T-LIVE-STALE"],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("read touched liveness");
    assert!(heartbeat.expect("heartbeat touched") >= before_worklog);
    assert!(updated >= before_worklog);
    let summary = get_project(&conn, "live-proj")
        .expect("get project")
        .expect("project exists")["summary"]
        .clone();
    assert_eq!(summary["task_live_working"], 1);
    assert!(summary["last_active_at"].as_i64().unwrap() >= before_worklog);

    conn.execute(
        "UPDATE tasks SET updated_at = ?1, last_heartbeat = NULL, lease_until = NULL WHERE task_id = ?2",
        rusqlite::params![stale_at, "T-LIVE-STALE"],
    )
    .expect("restale task");
    add_task_comment(
        &conn,
        "T-LIVE-STALE",
        "mac-coder",
        "ordinary comment only",
        None,
        None,
        Some("comment"),
    )
    .expect("add ordinary comment");
    let (heartbeat, updated): (Option<i64>, i64) = conn
        .query_row(
            "SELECT last_heartbeat, updated_at FROM tasks WHERE task_id = ?1",
            ["T-LIVE-STALE"],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("read non-worklog liveness");
    assert!(heartbeat.is_none());
    assert_eq!(updated, stale_at);
    let summary = get_project(&conn, "live-proj")
        .expect("get project")
        .expect("project exists")["summary"]
        .clone();
    assert_eq!(summary["task_live_working"], 0);

    let lease_until = crate::db::now_ms() + 5 * 60 * 1000;
    conn.execute(
        "UPDATE tasks SET lease_until = ?1 WHERE task_id = ?2",
        rusqlite::params![lease_until, "T-LIVE-STALE"],
    )
    .expect("set active lease");
    let summary = get_project(&conn, "live-proj")
        .expect("get project")
        .expect("project exists")["summary"]
        .clone();
    assert_eq!(summary["task_live_working"], 1);
    assert_eq!(summary["last_active_at"], stale_at);
}

#[test]
fn test_project_summary_disaggregated_liveness_counts_and_clock_skew_bounds() {
    let conn = setup_empty();
    create_project(
        &conn,
        &json!({
            "project_id": "live-counts",
            "repo": "acme/live-counts",
            "name": "Live Counts"
        }),
    )
    .expect("create project");
    create_area(
        &conn,
        &json!({
            "project_id": "live-counts",
            "area_id": "live-counts-area",
            "name": "live-counts-area",
            "scope_globs": ["src/counts/**"],
            "branch": "area/live-counts-area"
        }),
    )
    .expect("create area");
    approve_area(&conn, "live-counts-area", "human").expect("approve area");

    for (task_id, status) in [
        ("T-RUN-LIVE", "running"),
        ("T-VER-LIVE", "verifying"),
        ("T-RUN-STALE", "running"),
        ("T-DISPATCHED", "dispatched"),
        ("T-ACCEPTED", "accepted"),
        ("T-QUEUED", "queued"),
        ("T-CANCELLED", "cancelled"),
    ] {
        create_task(
            &conn,
            &json!({
                "project_id": "live-counts",
                "area_id": "live-counts-area",
                "task_id": task_id,
                "title": task_id,
                "status": status
            }),
        )
        .expect("create liveness mix task");
    }

    let now = crate::db::now_ms();
    let fresh = now - 60_000;
    let stale = now - 20 * 60 * 1000;
    let run_lease_until = now + 5 * 60 * 1000;
    let verifying_lease_until = now + 8 * 60 * 1000;
    let set_liveness =
        |task_id: &str, heartbeat: Option<i64>, updated_at: i64, lease_until: Option<i64>| {
            conn.execute(
                "UPDATE tasks
                SET last_heartbeat = ?1, updated_at = ?2, lease_until = ?3
              WHERE task_id = ?4",
                rusqlite::params![heartbeat, updated_at, lease_until, task_id],
            )
            .expect("set task liveness");
        };
    set_liveness("T-RUN-LIVE", Some(fresh), stale, Some(run_lease_until));
    set_liveness("T-VER-LIVE", None, fresh, Some(verifying_lease_until));
    set_liveness("T-RUN-STALE", Some(stale), stale, None);

    let summary = get_project(&conn, "live-counts")
        .expect("get project")
        .expect("project exists")["summary"]
        .clone();
    assert_eq!(summary["task_total"], 7);
    assert_eq!(summary["task_live_running"], 1);
    assert_eq!(summary["task_live_verifying"], 1);
    assert_eq!(summary["task_live_working"], 2);
    assert_eq!(summary["task_stale_active"], 1);
    assert_eq!(summary["task_assigned_waiting"], 2);
    assert_eq!(summary["task_queued"], 1);
    assert_eq!(summary["live_lease_until"], verifying_lease_until);
    assert_eq!(summary["last_active_at"], fresh);

    let bogus_future = crate::db::now_ms() + 60 * 60 * 1000;
    set_liveness("T-RUN-STALE", Some(bogus_future), bogus_future, None);
    let summary = get_project(&conn, "live-counts")
        .expect("get project")
        .expect("project exists")["summary"]
        .clone();
    assert_eq!(summary["task_live_running"], 1);
    assert_eq!(summary["task_live_verifying"], 1);
    assert_eq!(summary["task_live_working"], 2);
    assert_eq!(summary["task_stale_active"], 1);
    assert_eq!(summary["last_active_at"], fresh);

    set_liveness("T-RUN-LIVE", Some(0), 0, None);
    set_liveness("T-VER-LIVE", Some(-500), -500, None);
    set_liveness("T-RUN-STALE", Some(0), -500, None);
    let summary = get_project(&conn, "live-counts")
        .expect("get project")
        .expect("project exists")["summary"]
        .clone();
    assert_eq!(summary["task_live_working"], 0);
    assert_eq!(summary["task_stale_active"], 3);
    assert!(summary["last_active_at"].is_null());
    assert!(summary["live_lease_until"].is_null());

    set_liveness("T-RUN-STALE", Some(bogus_future), bogus_future, None);
    let before_worklog = crate::db::now_ms();
    add_task_comment(
        &conn,
        "T-RUN-STALE",
        "mac-coder",
        "worklog: repair corrupted heartbeat",
        None,
        None,
        Some("worklog"),
    )
    .expect("add repairing worklog");
    let after_worklog = crate::db::now_ms();
    let (heartbeat, updated): (Option<i64>, i64) = conn
        .query_row(
            "SELECT last_heartbeat, updated_at FROM tasks WHERE task_id = ?1",
            ["T-RUN-STALE"],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("read repaired liveness");
    let heartbeat = heartbeat.expect("heartbeat repaired");
    assert!(heartbeat >= before_worklog);
    assert!(heartbeat <= after_worklog);
    assert_eq!(updated, heartbeat);
    let summary = get_project(&conn, "live-counts")
        .expect("get project")
        .expect("project exists")["summary"]
        .clone();
    assert_eq!(summary["task_live_working"], 1);
    assert_eq!(summary["last_active_at"], heartbeat);
}
