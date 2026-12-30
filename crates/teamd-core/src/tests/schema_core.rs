use super::*;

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
    expected.insert("people".to_string());
    expected.insert("person_projects".to_string());
    expected.insert("person_invites".to_string());
    expected.insert("milestone_audit".to_string());
    expected.insert("person_sessions".to_string());
    expected.insert("idempotency_keys".to_string());
    expected.insert("push_subscriptions".to_string());
    expected.insert("push_prefs".to_string());
    expected.insert("push_dedup".to_string());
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
        "version",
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
fn test_reject_restore_and_approve_area() {
    let conn = setup_seeded();

    // Missing area returns NotFound
    assert!(matches!(
        reject_area(&conn, "no-such-area", "human", Some("nope")).unwrap_err(),
        DbError::NotFound(_)
    ));
    assert!(matches!(
        restore_area(&conn, "no-such-area").unwrap_err(),
        DbError::NotFound(_)
    ));

    // Reject unapproved area ('infra') with whitespace-padded reason
    let rejected = reject_area(&conn, "infra", "  owner ", Some("  not needed yet  ")).unwrap();
    assert_eq!(rejected["rejected_by"], "owner");
    assert!(rejected["rejected_at"].is_i64());
    assert_eq!(rejected["rejected_reason"], "not needed yet");

    // Blank actor defaults to "human", blank reason clears to null
    let re_rejected = reject_area(&conn, "infra", "   ", Some("   ")).unwrap();
    assert_eq!(re_rejected["rejected_by"], "human");
    assert!(re_rejected["rejected_reason"].is_null());

    // Restore clears rejection metadata
    let restored = restore_area(&conn, "infra").unwrap();
    assert!(restored["rejected_by"].is_null());
    assert!(restored["rejected_at"].is_null());
    assert!(restored["rejected_reason"].is_null());

    // Approving a rejected area clears rejection metadata
    let _ = reject_area(&conn, "infra", "human", Some("defer")).unwrap();
    let approved = approve_area(&conn, "infra", "human").unwrap();
    assert_eq!(approved["approved_by"], "human");
    assert!(approved["rejected_by"].is_null());
    assert!(approved["rejected_at"].is_null());
    assert!(approved["rejected_reason"].is_null());

    // Rejecting an already-approved area returns Conflict
    assert!(matches!(
        reject_area(&conn, "infra", "human", Some("too late")).unwrap_err(),
        DbError::Conflict(_)
    ));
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
fn test_unified_inbox_merges_auto_blocker_thread_and_surfaces_block_reason() {
    let conn = setup_empty();
    create_project(
        &conn,
        &json!({
            "project_id": "p-ibx",
            "name": "Inbox Unify",
            "repo": "acme/inbox-unify"
        }),
    )
    .unwrap();
    let area = create_area(
        &conn,
        &json!({
            "project_id": "p-ibx",
            "area_id": "core",
            "name": "core",
            "scope_globs": ["crates/**"],
            "branch": "area/core"
        }),
    )
    .unwrap();
    approve_area(&conn, area["area_id"].as_str().unwrap(), "human").unwrap();

    let task = create_task(
        &conn,
        &json!({
            "project_id": "p-ibx",
            "area_id": "core",
            "title": "막힌 핵심 과제",
            "pr_number": 77,
            "status": "running"
        }),
    )
    .unwrap();
    let task_id = task["task_id"].as_str().unwrap().to_string();
    assert!(get_task(&conn, &task_id).unwrap().unwrap()["block_reason"].is_null());

    // Hub auto-creates a `teamd` blocker thread when transitioning to blocked.
    let blocked = transition_task(
        &conn,
        &task_id,
        "blocked",
        "mac-coder",
        Some("외부 API 키 발급 대기"),
        None,
        None,
    )
    .unwrap();
    let auto_thread_id = blocked["auto_thread_id"]
        .as_str()
        .expect("auto blocker thread")
        .to_string();
    assert_eq!(blocked["block_reason"], json!("외부 API 키 발급 대기"));

    // A distinct decision request on the SAME task must NOT be merged.
    let decision = create_thread(
        &conn,
        &json!({
            "project_id": "p-ibx",
            "area_id": "core",
            "task_id": task_id,
            "kind": "decision",
            "severity": "warn",
            "status": "needs_human",
            "created_by": "human",
            "title": "배포 창 확정"
        }),
    )
    .unwrap();
    let decision_id = decision["thread_id"].as_str().unwrap().to_string();

    // Exact repro: 1 blocked task (with auto blocker thread + PR #77) + 1 decision thread = 2.
    let inbox = list_inbox(&conn, Some("p-ibx")).unwrap();
    assert_eq!(inbox.len(), 2, "unexpected inbox: {inbox:?}");

    let blk_item = inbox
        .iter()
        .find(|i| i["kind"] == "blocked_task")
        .expect("blocked_task item");
    assert_eq!(blk_item["ref_id"], json!(task_id));
    assert_eq!(blk_item["task_id"], json!(task_id));
    assert_eq!(blk_item["thread_id"], json!(auto_thread_id));
    assert_eq!(blk_item["linked_thread_ids"], json!([auto_thread_id]));
    assert_eq!(blk_item["block_reason"], json!("외부 API 키 발급 대기"));
    assert_eq!(blk_item["meta"]["task_id"], json!(task_id));
    assert_eq!(blk_item["meta"]["thread_id"], json!(auto_thread_id));
    assert_eq!(blk_item["meta"]["linked_thread_ids"], json!([auto_thread_id]));
    assert_eq!(blk_item["meta"]["pr_number"], json!(77));
    assert_eq!(blk_item["meta"]["block_reason"], json!("외부 API 키 발급 대기"));
    assert!(blk_item["subtitle"]
        .as_str()
        .unwrap_or("")
        .contains("외부 API 키 발급 대기"));

    let dec_item = inbox
        .iter()
        .find(|i| i["kind"] == "thread")
        .expect("decision thread item");
    assert_eq!(dec_item["ref_id"], json!(decision_id));
    assert_eq!(dec_item["meta"]["thread_kind"], json!("decision"));

    let ov = get_overview(&conn, Some("p-ibx"), None).unwrap();
    assert_eq!(ov["kpi"]["inbox_count"], json!(2));
    assert_eq!(ov["inbox_counts"]["total"], json!(2));
    assert_eq!(ov["inbox_counts"]["blocked_task"], json!(1));
    assert_eq!(ov["inbox_counts"]["thread"], json!(1));

    let listed = list_tasks(&conn, Some("p-ibx"), None, None, None).unwrap();
    assert_eq!(listed[0]["block_reason"], json!("외부 API 키 발급 대기"));

    // Unblock: inbox drops to 1 (decision only), block_reason clears to null,
    // auto blocker thread resolves, and audit history retains original reason.
    transition_task(&conn, &task_id, "queued", "human", None, None, None).unwrap();

    let inbox_after = list_inbox(&conn, Some("p-ibx")).unwrap();
    assert_eq!(inbox_after.len(), 1, "unexpected inbox after unblock: {inbox_after:?}");
    assert_eq!(inbox_after[0]["kind"], json!("thread"));
    assert_eq!(inbox_after[0]["ref_id"], json!(decision_id));

    let ov_after = get_overview(&conn, Some("p-ibx"), None).unwrap();
    assert_eq!(ov_after["kpi"]["inbox_count"], json!(1));

    let task_after = get_task(&conn, &task_id).unwrap().unwrap();
    assert!(task_after["block_reason"].is_null());
    let listed_after = list_tasks(&conn, Some("p-ibx"), None, None, None).unwrap();
    assert!(listed_after[0]["block_reason"].is_null());

    let auto_thread_after = get_thread_detail(&conn, &auto_thread_id).unwrap();
    assert_eq!(auto_thread_after["thread"]["status"], json!("resolved"));

    let audits = list_task_audit(&conn, &task_id).unwrap();
    assert!(audits.iter().any(|a| {
        a["event"] == "transition"
            && a["detail"]["to"] == "blocked"
            && a["detail"]["close_reason"] == "외부 API 키 발급 대기"
    }));
}

#[test]
fn test_unified_inbox_keeps_verifying_check_task_and_linked_decision_separate() {
    let conn = setup_empty();
    create_project(
        &conn,
        &json!({
            "project_id": "p-chk",
            "name": "Check Decision",
            "repo": "acme/check-decision"
        }),
    )
    .unwrap();
    let area = create_area(
        &conn,
        &json!({
            "project_id": "p-chk",
            "area_id": "core",
            "name": "core",
            "scope_globs": ["crates/**"],
            "branch": "area/core"
        }),
    )
    .unwrap();
    approve_area(&conn, area["area_id"].as_str().unwrap(), "human").unwrap();

    let task = create_task(
        &conn,
        &json!({
            "project_id": "p-chk",
            "area_id": "core",
            "title": "검증 대기 과제",
            "status": "verifying",
            "lease_until": 1
        }),
    )
    .unwrap();
    let task_id = task["task_id"].as_str().unwrap().to_string();

    let decision = create_thread(
        &conn,
        &json!({
            "project_id": "p-chk",
            "area_id": "core",
            "task_id": task_id,
            "kind": "decision",
            "severity": "warn",
            "status": "needs_human",
            "created_by": "human",
            "title": "API 호환성 승인 요청"
        }),
    )
    .unwrap();
    let decision_id = decision["thread_id"].as_str().unwrap().to_string();

    let inbox = list_inbox(&conn, Some("p-chk")).unwrap();
    assert_eq!(inbox.len(), 2, "unexpected inbox: {inbox:?}");
    assert!(inbox
        .iter()
        .any(|i| i["kind"] == "check_task" && i["ref_id"] == json!(task_id)));
    assert!(inbox.iter().any(|i| {
        i["kind"] == "thread"
            && i["ref_id"] == json!(decision_id)
            && i["meta"]["task_id"] == json!(task_id)
    }));
}

#[test]
fn test_unified_inbox_keeps_manual_blocker_thread_separate_from_blocked_task() {
    let conn = setup_empty();
    create_project(
        &conn,
        &json!({
            "project_id": "p-man",
            "name": "Manual Blocker",
            "repo": "acme/manual-blocker"
        }),
    )
    .unwrap();
    let area = create_area(
        &conn,
        &json!({
            "project_id": "p-man",
            "area_id": "core",
            "name": "core",
            "scope_globs": ["crates/**"],
            "branch": "area/core"
        }),
    )
    .unwrap();
    approve_area(&conn, area["area_id"].as_str().unwrap(), "human").unwrap();

    let task = create_task(
        &conn,
        &json!({
            "project_id": "p-man",
            "area_id": "core",
            "title": "수동 차단 스레드 과제",
            "pr_number": 88,
            "status": "running"
        }),
    )
    .unwrap();
    let task_id = task["task_id"].as_str().unwrap().to_string();

    let manual = create_thread(
        &conn,
        &json!({
            "project_id": "p-man",
            "area_id": "core",
            "task_id": task_id,
            "kind": "blocker",
            "severity": "critical",
            "status": "needs_human",
            "created_by": "human",
            "title": "사람이 연 별도 차단 요청"
        }),
    )
    .unwrap();
    let manual_id = manual["thread_id"].as_str().unwrap().to_string();

    let blocked = transition_task(
        &conn,
        &task_id,
        "blocked",
        "mac-coder",
        Some("승인 보류"),
        None,
        None,
    )
    .unwrap();
    assert!(blocked.get("auto_thread_id").is_none_or(Value::is_null));
    assert_eq!(blocked["block_reason"], json!("승인 보류"));

    let inbox = list_inbox(&conn, Some("p-man")).unwrap();
    assert_eq!(inbox.len(), 2, "unexpected inbox: {inbox:?}");
    assert!(inbox.iter().any(|i| i["kind"] == "blocked_task" && i["ref_id"] == json!(task_id)));
    assert!(inbox.iter().any(|i| i["kind"] == "thread" && i["ref_id"] == json!(manual_id)));

    // Unblocking must NOT auto-close the human-created blocker thread.
    transition_task(&conn, &task_id, "queued", "human", None, None, None).unwrap();
    assert!(get_task(&conn, &task_id).unwrap().unwrap()["block_reason"].is_null());
    assert_eq!(
        get_thread_detail(&conn, &manual_id).unwrap()["thread"]["status"],
        json!("needs_human")
    );
    let inbox_after = list_inbox(&conn, Some("p-man")).unwrap();
    assert_eq!(inbox_after.len(), 1);
    assert_eq!(inbox_after[0]["ref_id"], json!(manual_id));
}

#[test]
fn test_cancel_while_blocked_closes_auto_blocker_and_notifies_downstream() {
    let conn = setup_empty();
    create_project(
        &conn,
        &json!({
            "project_id": "p-cblk",
            "name": "Cancel Blocked",
            "repo": "acme/cancel-blocked"
        }),
    )
    .unwrap();
    let area = create_area(
        &conn,
        &json!({
            "project_id": "p-cblk",
            "area_id": "core",
            "name": "core",
            "scope_globs": ["crates/**"],
            "branch": "area/core"
        }),
    )
    .unwrap();
    approve_area(&conn, area["area_id"].as_str().unwrap(), "human").unwrap();

    let upstream = create_task(
        &conn,
        &json!({
            "project_id": "p-cblk",
            "area_id": "core",
            "title": "상위 과제",
            "status": "running"
        }),
    )
    .unwrap();
    let up_id = upstream["task_id"].as_str().unwrap().to_string();

    let downstream = create_task(
        &conn,
        &json!({
            "project_id": "p-cblk",
            "area_id": "core",
            "title": "하위 대기 과제",
            "depends_on": [up_id],
            "status": "queued"
        }),
    )
    .unwrap();
    let down_id = downstream["task_id"].as_str().unwrap().to_string();

    // Block upstream (auto-creates teamd blocker thread).
    let blocked = transition_task(
        &conn,
        &up_id,
        "blocked",
        "mac-coder",
        Some("외부 확인 대기"),
        None,
        None,
    )
    .unwrap();
    let auto_thread_id = blocked["auto_thread_id"].as_str().unwrap().to_string();

    // Cancel while blocked: MUST both resolve auto blocker thread AND emit 1 downstream notification.
    transition_task(
        &conn,
        &up_id,
        "cancelled",
        "human",
        Some("요구사항 철회"),
        None,
        None,
    )
    .unwrap();

    let thr_after = get_thread_detail(&conn, &auto_thread_id).unwrap();
    assert_eq!(thr_after["thread"]["status"], json!("resolved"));

    let notif_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM task_audit WHERE task_id = ?1 AND event = 'dependency_cancelled'",
            [&down_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(notif_count, 1, "expected 1 dependency_cancelled audit record");

    let down_comments: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM task_comments WHERE task_id = ?1",
            [&down_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(down_comments, 1, "expected 1 downstream notification comment");

    let down_after = get_task(&conn, &down_id).unwrap().unwrap();
    assert_eq!(down_after["cancelled_dependencies"], json!([up_id]));
}

#[test]
fn test_block_without_reason_returns_none_even_after_previous_block() {
    let conn = setup_empty();
    create_project(
        &conn,
        &json!({
            "project_id": "p-br",
            "name": "Block Reason Reset",
            "repo": "acme/block-reason-reset"
        }),
    )
    .unwrap();
    let area = create_area(
        &conn,
        &json!({
            "project_id": "p-br",
            "area_id": "core",
            "name": "core",
            "scope_globs": ["crates/**"],
            "branch": "area/core"
        }),
    )
    .unwrap();
    approve_area(&conn, area["area_id"].as_str().unwrap(), "human").unwrap();

    let task = create_task(
        &conn,
        &json!({
            "project_id": "p-br",
            "area_id": "core",
            "title": "사유 없는 차단 테스트",
            "status": "running"
        }),
    )
    .unwrap();
    let task_id = task["task_id"].as_str().unwrap().to_string();

    // First block with an explicit reason + a blocker comment from the previous block.
    transition_task(
        &conn,
        &task_id,
        "blocked",
        "mac-coder",
        Some("이전 차단 사유"),
        None,
        None,
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task_comments (comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind)
         VALUES ('CMT-OLD-BLK', ?1, 'mac-coder', '이전 블록 코멘트', '[]', NULL, ?2, 'blocker')",
        rusqlite::params![task_id, crate::db::now_ms()],
    )
    .unwrap();

    // Also add a manual blocker thread from the previous block.
    create_thread(
        &conn,
        &json!({
            "project_id": "p-br",
            "area_id": "core",
            "task_id": task_id,
            "kind": "blocker",
            "severity": "critical",
            "status": "needs_human",
            "created_by": "human",
            "title": "이전 수동 블로커 스레드"
        }),
    )
    .unwrap();

    // Unblock, then re-block WITHOUT any reason.
    transition_task(&conn, &task_id, "running", "human", None, None, None).unwrap();
    let reblocked = transition_task(&conn, &task_id, "blocked", "human", None, None, None).unwrap();

    assert!(
        reblocked["block_reason"].is_null(),
        "block without reason must return None, got: {:?}",
        reblocked["block_reason"]
    );
    let fetched = get_task(&conn, &task_id).unwrap().unwrap();
    assert!(fetched["block_reason"].is_null());

    // A blocker comment added strictly AFTER entering the current blocked state MUST surface.
    conn.execute(
        "INSERT INTO task_comments (comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind)
         VALUES ('CMT-NEW-BLK', ?1, 'human', '새 차단 코멘트', '[]', NULL, ?2, 'blocker')",
        rusqlite::params![task_id, crate::db::now_ms() + 1000],
    )
    .unwrap();
    let fetched_after = get_task(&conn, &task_id).unwrap().unwrap();
    assert_eq!(fetched_after["block_reason"], json!("새 차단 코멘트"));
}
