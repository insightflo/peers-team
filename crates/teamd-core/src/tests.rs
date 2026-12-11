use std::collections::HashSet;
use std::path::Path;

use rusqlite::Connection;
use serde_json::json;

use crate::db::{
    add_thread_comment, approve_area, archive_project, connect, create_area, create_device,
    create_milestone, create_project, create_task, create_thread, get_overview, get_project,
    get_task, get_thread_detail, get_wbs, globs_overlap, hash_token, init_db, list_areas,
    list_devices, list_inbox, list_milestones, list_projects, list_task_audit, list_tasks,
    list_threads, new_id, record_milestone_broadcast, resolve_thread, rotate_device_token,
    transition_task, update_milestone, update_project, update_task, DbError,
};
use crate::db::{
    clamp_pairing_ttl_sec, consume_pairing_code, create_pairing_code, get_pairing_code,
    get_require_sign_in, insert_access_credential, list_access_credentials,
    lookup_access_credential_by_secret_hash, revoke_access_credential,
    revoke_pending_pairing_codes, set_require_sign_in, touch_access_credential,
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

    // Verify exact 10 domain tables + 3 access-control tables
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
        .expect("prepare");
    let tables: HashSet<String> = stmt
        .query_map([], |r| r.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("collect");

    let expected: HashSet<String> = [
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
        "enrollment_codes",
        "app_settings",
        "pairing_codes",
        "access_credentials",
    ]
    .into_iter()
    .map(String::from)
    .collect();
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
