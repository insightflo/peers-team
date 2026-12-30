//! Tests for v0.2.4 PR 5: human task assignment foundation.

use super::*;
use crate::db::{
    assign_task_to_human, check_not_human_assigned, create_person_and_invite,
    is_human_assignee, is_task_human_assigned, list_human_tasks, list_tasks_filtered,
    remove_person, require_assignee_for_running, set_person_projects, TaskFilter,
    OWNER_DISPLAY_NAME, OWNER_PERSON_ID,
};
use crate::state_machine::{assign_task, sweep_expired_leases};

#[test]
fn assign_owner_and_invited_person_and_filter_my_tasks() {
    let conn = setup_seeded();

    let invited = create_person_and_invite(&conn, "지민", &["peers-bridge".into()], Some(100))
        .expect("invite person");
    let jimin_id = invited["person_id"].as_str().unwrap().to_string();

    // Another project that jimin cannot access.
    create_project(
        &conn,
        &json!({"project_id": "priv-proj", "name": "Private", "repo": "acme/priv"}),
    )
    .unwrap();
    let priv_area = create_area(
        &conn,
        &json!({"project_id": "priv-proj", "name": "core", "scope_globs": ["src/**"], "branch": "area/core"}),
    )
    .unwrap();
    approve_area(&conn, priv_area["area_id"].as_str().unwrap(), "human").unwrap();

    // 1. Create task assigned to owner.
    let t_owner = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "대표 검토 할일",
            "assignee_kind": "human",
            "assignee_person_id": OWNER_PERSON_ID
        }),
    )
    .expect("create owner task");
    assert_eq!(t_owner["assignee_kind"], "human");
    assert_eq!(t_owner["assignee_person_id"], OWNER_PERSON_ID);
    assert!(t_owner["assignee_id"].is_null());
    assert_eq!(t_owner["assignee_name"], OWNER_DISPLAY_NAME);
    assert_eq!(t_owner["assignee_person"], OWNER_DISPLAY_NAME);
    assert!(is_human_assignee(&t_owner));
    assert!(is_task_human_assigned(&conn, t_owner["task_id"].as_str().unwrap()).unwrap());

    // 2. Create task unassigned, then assign to invited person via helper.
    let t_jimin = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "지민 확인 할일"
        }),
    )
    .expect("create task for jimin");
    assert!(t_jimin["assignee_kind"].is_null());
    assert!(t_jimin["assignee_person_id"].is_null());
    assert!(!is_human_assignee(&t_jimin));

    let jimin_task = assign_task_to_human(
        &conn,
        t_jimin["task_id"].as_str().unwrap(),
        &jimin_id,
        "human",
        Some(1),
    )
    .expect("assign to jimin");
    assert_eq!(jimin_task["assignee_kind"], "human");
    assert_eq!(jimin_task["assignee_person_id"], jimin_id);
    assert!(jimin_task["assignee_id"].is_null());
    assert_eq!(jimin_task["assignee_name"], "지민");
    assert_eq!(jimin_task["assignee_person"], "지민");
    assert_eq!(jimin_task["version"], 2);

    // 3. Reject assigning invited person to a project they cannot access.
    let t_priv = create_task(
        &conn,
        &json!({"project_id": "priv-proj", "area_id": priv_area["area_id"], "title": "비공개 할일"}),
    )
    .unwrap();
    let err_no_access = assign_task_to_human(
        &conn,
        t_priv["task_id"].as_str().unwrap(),
        &jimin_id,
        "human",
        None,
    )
    .unwrap_err();
    assert!(matches!(err_no_access, DbError::Validation(_)));
    assert!(err_no_access.to_string().contains("접근할 수 없는 사람"));

    // 4. Reject unknown person_id and simultaneous agent+human assignment.
    let err_unknown = assign_task_to_human(
        &conn,
        t_priv["task_id"].as_str().unwrap(),
        "PER-MISSING",
        "human",
        None,
    )
    .unwrap_err();
    assert!(matches!(err_unknown, DbError::Validation(_)));

    let err_both = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "충돌 담당자",
            "assignee_id": "mac-coder",
            "assignee_kind": "human",
            "assignee_person_id": OWNER_PERSON_ID
        }),
    )
    .unwrap_err();
    assert!(matches!(err_both, DbError::Validation(_)));

    // 5. "내 할일" filtering via list_human_tasks & list_tasks_filtered.
    let owner_tasks = list_human_tasks(&conn, OWNER_PERSON_ID, Some("peers-bridge"), None).unwrap();
    assert_eq!(owner_tasks.len(), 1);
    assert_eq!(owner_tasks[0]["task_id"], t_owner["task_id"]);

    let jimin_tasks = list_human_tasks(&conn, &jimin_id, Some("peers-bridge"), None).unwrap();
    assert_eq!(jimin_tasks.len(), 1);
    assert_eq!(jimin_tasks[0]["task_id"], t_jimin["task_id"]);

    let all_human = list_tasks_filtered(
        &conn,
        &TaskFilter {
            project_id: Some("peers-bridge"),
            assignee_kind: Some("human"),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(all_human.len(), 2);

    let agent_only = list_tasks_filtered(
        &conn,
        &TaskFilter {
            project_id: Some("peers-bridge"),
            assignee_kind: Some("agent"),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!agent_only.is_empty());
    assert!(agent_only.iter().all(|t| t["assignee_kind"] == "agent"));
}

#[test]
fn agent_cannot_claim_or_take_over_human_assigned_task_until_released() {
    let conn = setup_seeded();
    let t = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "사람 전용 할일",
            "assignee_kind": "human",
            "assignee_person_id": OWNER_PERSON_ID
        }),
    )
    .unwrap();
    let tid = t["task_id"].as_str().unwrap();

    // check_not_human_assigned rejects with Conflict.
    let guard_err = check_not_human_assigned(&conn, tid).unwrap_err();
    assert!(matches!(guard_err, DbError::Conflict(_)));
    let guard_msg = guard_err.to_string();
    assert!(guard_msg.contains("human"));
    assert!(guard_msg.contains(OWNER_DISPLAY_NAME));
    assert!(guard_msg.contains("Call next_task for other work."));
    assert!(guard_msg.contains("다른 할일은 next_task로 받으세요."));
    assert!(!guard_msg.contains("Release the assignee first"));

    // state_machine::assign_task rejects claiming a human-assigned task.
    let assign_err =
        assign_task(&conn, tid, "mac-coder", None, "mac-coder", None, Some(1_000)).unwrap_err();
    assert!(matches!(assign_err, DbError::Conflict(_)));

    // Agent actor calling transition_task with assignee_id cannot hijack a human-assigned task.
    let hijack_err =
        transition_task(&conn, tid, "running", "mac-coder", None, Some("mac-coder"), None)
            .unwrap_err();
    assert!(matches!(hijack_err, DbError::Conflict(_)));

    // Still assigned to owner untouched.
    let unchanged = get_task(&conn, tid).unwrap().unwrap();
    assert_eq!(unchanged["assignee_kind"], "human");
    assert_eq!(unchanged["assignee_person_id"], OWNER_PERSON_ID);
    assert!(unchanged["assignee_id"].is_null());

    // Once explicitly released (unassigned), agent assign_task succeeds.
    let released = update_task(
        &conn,
        tid,
        &json!({"assignee_person_id": null}),
        "human",
    )
    .unwrap();
    assert!(released["assignee_kind"].is_null());
    assert!(released["assignee_person_id"].is_null());
    assert!(released["assignee_id"].is_null());

    check_not_human_assigned(&conn, tid).expect("released task passes guard");
    let assigned =
        assign_task(&conn, tid, "mac-coder", None, "human", None, Some(2_000)).unwrap();
    assert_eq!(assigned["assignee_kind"], "agent");
    assert_eq!(assigned["assignee_id"], "mac-coder");
    assert!(assigned["assignee_person_id"].is_null());
}

#[test]
fn human_task_running_over_two_hours_never_triggers_silent_or_stuck() {
    let conn = setup_empty();
    let now = crate::db::now_ms();
    let three_hours_ago = now - 3 * 60 * 60 * 1000;

    create_project(
        &conn,
        &json!({"project_id": "p-hum", "name": "Human", "repo": "acme/hum"}),
    )
    .unwrap();
    let area = create_area(
        &conn,
        &json!({"project_id": "p-hum", "name": "ops", "scope_globs": ["ops/**"], "branch": "area/ops"}),
    )
    .unwrap();
    approve_area(&conn, area["area_id"].as_str().unwrap(), "human").unwrap();

    // Register a silent device too, to ensure human tasks never leak into its counts.
    conn.execute(
        "INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at)
         VALUES ('h-silent', 'Silent Mac', 'hash-s', 'active', ?1, ?1)",
        [three_hours_ago],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, capacity, active, created_at)
         VALUES ('p-silent', 'h-silent', 'ag', 'Silent Coder', 'coder', 1, 1, ?1)",
        [three_hours_ago],
    )
    .unwrap();

    let t = create_task(
        &conn,
        &json!({
            "project_id": "p-hum",
            "area_id": area["area_id"],
            "title": "오래 걸리는 사람 할일",
            "status": "running",
            "assignee_kind": "human",
            "assignee_person_id": OWNER_PERSON_ID
        }),
    )
    .unwrap();
    let tid = t["task_id"].as_str().unwrap();

    // Backdate timestamps > 2 hours and inject a stale lease_until to prove defense-in-depth.
    conn.execute(
        "UPDATE tasks SET created_at = ?1, updated_at = ?1, last_heartbeat = NULL, lease_until = ?1
         WHERE task_id = ?2",
        rusqlite::params![three_hours_ago, tid],
    )
    .unwrap();

    // Task view flags: NEVER silent / NEVER stuck.
    let task = get_task(&conn, tid).unwrap().unwrap();
    assert_eq!(task["assignee_kind"], "human");
    assert!(task["device_presence"].is_null());
    assert_eq!(task["device_silent"], false);
    assert!(task["device_silent_minutes"].is_null());
    assert_eq!(task["maybe_stuck"], false);
    assert!(task["stuck_reason"].is_null());

    // Overview: NOT in stuck_tasks, quiet_tasks == 0.
    let ov = get_overview(&conn, Some("p-hum"), None).unwrap();
    assert_eq!(ov["stuck_tasks"].as_array().unwrap().len(), 0);
    assert_eq!(ov["kpi"]["stuck_tasks"], 0);
    assert_eq!(ov["kpi"]["quiet_tasks"], 0);
    assert_eq!(ov["counts"]["stuck_tasks"], 0);
    assert_eq!(ov["counts"]["quiet_tasks"], 0);

    // Project summary: task_quiet_device == 0.
    let proj = get_project(&conn, "p-hum").unwrap().unwrap();
    assert_eq!(proj["summary"]["task_quiet_device"], 0);

    // Devices: silent member has 0 active_tasks & 0 quiet_tasks.
    let devs = list_devices(&conn).unwrap();
    assert_eq!(devs[0]["members"][0]["active_tasks"], 0);
    assert_eq!(devs[0]["members"][0]["quiet_tasks"], 0);

    // Lease sweep never requeues a human-assigned task even with expired lease_until.
    let swept = sweep_expired_leases(&conn, Some(now), None).unwrap();
    assert!(swept.is_empty(), "human task must not be swept: {swept:?}");
    assert_eq!(get_task(&conn, tid).unwrap().unwrap()["status"], "running");
}

#[test]
fn unassigned_running_transition_contract() {
    let conn = setup_seeded();
    let t = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "담당자 없는 할일",
            "status": "queued"
        }),
    )
    .unwrap();
    let tid = t["task_id"].as_str().unwrap();

    // Strict guard rejects moving an unassigned task to running.
    let err = require_assignee_for_running(&conn, tid, None, None).unwrap_err();
    assert!(matches!(err, DbError::Validation(_)));
    assert!(err.to_string().contains("누가 할지"), "{err}");

    // Strict guard passes when an incoming agent or human assignee is provided.
    require_assignee_for_running(&conn, tid, Some("mac-coder"), None).unwrap();
    require_assignee_for_running(&conn, tid, None, Some(OWNER_PERSON_ID)).unwrap();

    // Once assigned to a human, guard passes with no incoming assignee.
    assign_task_to_human(&conn, tid, OWNER_PERSON_ID, "human", None).unwrap();
    require_assignee_for_running(&conn, tid, None, None).unwrap();

    // Human moving their own task to running keeps assignee & leaves lease_until NULL.
    let started = transition_task(&conn, tid, "running", "human", None, None, None).unwrap();
    assert_eq!(started["status"], "running");
    assert_eq!(started["assignee_kind"], "human");
    assert_eq!(started["assignee_person_id"], OWNER_PERSON_ID);
    assert!(started["lease_until"].is_null());
}

#[test]
fn version_increments_on_human_assign_reassign_and_release_with_cas() {
    let conn = setup_seeded();
    let invited = create_person_and_invite(&conn, "하늘", &["peers-bridge".into()], Some(10))
        .unwrap();
    let haneul_id = invited["person_id"].as_str().unwrap().to_string();

    let created = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "버전 증가 확인"
        }),
    )
    .unwrap();
    let tid = created["task_id"].as_str().unwrap();
    assert_eq!(created["version"], 1);

    // 1. Assign to owner (1 -> 2).
    let v2 = assign_task_to_human(&conn, tid, OWNER_PERSON_ID, "human", Some(1)).unwrap();
    assert_eq!(v2["version"], 2);

    // Stale CAS fails with Conflict and preserves owner.
    let stale = assign_task_to_human(&conn, tid, &haneul_id, "human", Some(1)).unwrap_err();
    assert!(matches!(stale, DbError::Conflict(_)));
    assert_eq!(
        get_task(&conn, tid).unwrap().unwrap()["assignee_person_id"],
        OWNER_PERSON_ID
    );

    // 2. Reassign to invited person (2 -> 3).
    let v3 = assign_task_to_human(&conn, tid, &haneul_id, "human", Some(2)).unwrap();
    assert_eq!(v3["version"], 3);
    assert_eq!(v3["assignee_person_id"], haneul_id);

    // 3. Reassign to agent via update_task (3 -> 4), clearing human fields.
    let v4 = update_task(
        &conn,
        tid,
        &json!({"expected_version": 3, "assignee_id": "mac-coder"}),
        "human",
    )
    .unwrap();
    assert_eq!(v4["version"], 4);
    assert_eq!(v4["assignee_kind"], "agent");
    assert_eq!(v4["assignee_id"], "mac-coder");
    assert!(v4["assignee_person_id"].is_null());

    // 4. Reassign back to human via update_task (4 -> 5), clearing agent & lease.
    conn.execute(
        "UPDATE tasks SET lease_until = 9999999999999 WHERE task_id = ?1",
        [tid],
    )
    .unwrap();
    let v5 = update_task(
        &conn,
        tid,
        &json!({
            "expected_version": 4,
            "assignee_kind": "human",
            "assignee_person_id": OWNER_PERSON_ID
        }),
        "human",
    )
    .unwrap();
    assert_eq!(v5["version"], 5);
    assert_eq!(v5["assignee_kind"], "human");
    assert_eq!(v5["assignee_person_id"], OWNER_PERSON_ID);
    assert!(v5["assignee_id"].is_null());
    assert!(v5["lease_until"].is_null());

    // 5. Release (5 -> 6).
    let v6 = update_task(
        &conn,
        tid,
        &json!({"expected_version": 5, "assignee_person_id": null}),
        "human",
    )
    .unwrap();
    assert_eq!(v6["version"], 6);
    assert!(v6["assignee_kind"].is_null());
    assert!(v6["assignee_person_id"].is_null());
    assert!(v6["assignee_id"].is_null());
}

#[test]
fn remove_person_and_unshare_release_active_human_tasks_keep_closed_history() {
    let conn = setup_seeded();
    create_project(
        &conn,
        &json!({"project_id": "other-proj", "name": "Other", "repo": "acme/other"}),
    )
    .unwrap();
    let other_area = create_area(
        &conn,
        &json!({"project_id": "other-proj", "name": "web", "scope_globs": ["web/**"], "branch": "area/web"}),
    )
    .unwrap();
    approve_area(&conn, other_area["area_id"].as_str().unwrap(), "human").unwrap();

    let invited = create_person_and_invite(
        &conn,
        "민수",
        &["peers-bridge".into(), "other-proj".into()],
        Some(10),
    )
    .unwrap();
    let pid = invited["person_id"].as_str().unwrap().to_string();

    let t_run = create_task(
        &conn,
        &json!({"project_id": "peers-bridge", "area_id": "api", "title": "민수 진행중", "status": "running", "assignee_kind": "human", "assignee_person_id": pid}),
    )
    .unwrap();
    let t_other = create_task(
        &conn,
        &json!({"project_id": "other-proj", "area_id": other_area["area_id"], "title": "민수 타프로젝트", "status": "running", "assignee_kind": "human", "assignee_person_id": pid}),
    )
    .unwrap();
    let t_done = create_task(
        &conn,
        &json!({"project_id": "peers-bridge", "area_id": "api", "title": "민수 완료", "status": "done", "assignee_kind": "human", "assignee_person_id": pid}),
    )
    .unwrap();

    // Unshare other-proj -> t_other requeued & released, t_run stays assigned.
    let un = set_person_projects(&conn, &pid, &["peers-bridge".into()], Some(50)).unwrap();
    assert_eq!(un["released_tasks"], 1);
    let after_other = get_task(&conn, t_other["task_id"].as_str().unwrap()).unwrap().unwrap();
    assert_eq!(after_other["status"], "queued");
    assert!(after_other["assignee_kind"].is_null());
    assert!(after_other["assignee_person_id"].is_null());
    assert_eq!(
        get_task(&conn, t_run["task_id"].as_str().unwrap()).unwrap().unwrap()["assignee_person_id"],
        pid
    );

    // Remove person -> t_run requeued & released, t_done preserved for history.
    let rm = remove_person(&conn, &pid, Some(100)).unwrap();
    assert_eq!(rm["released_tasks"], 1);
    let after_run = get_task(&conn, t_run["task_id"].as_str().unwrap()).unwrap().unwrap();
    assert_eq!(after_run["status"], "queued");
    assert!(after_run["assignee_kind"].is_null());
    assert!(after_run["assignee_person_id"].is_null());

    let after_done = get_task(&conn, t_done["task_id"].as_str().unwrap()).unwrap().unwrap();
    assert_eq!(after_done["status"], "done");
    assert_eq!(after_done["assignee_kind"], "human");
    assert_eq!(after_done["assignee_person_id"], pid);
}

#[test]
fn legacy_db_migration_adds_assignee_columns_idempotently() {
    let conn = connect(Path::new(":memory:")).unwrap();
    conn.execute_batch(
        "CREATE TABLE projects (
           project_id TEXT PRIMARY KEY,
           repo TEXT NOT NULL UNIQUE,
           default_branch TEXT NOT NULL DEFAULT 'main',
           ci_ready INTEGER NOT NULL DEFAULT 0,
           drift_warn_n INTEGER NOT NULL DEFAULT 20,
           created_at INTEGER NOT NULL
         );
         CREATE TABLE areas (
           area_id TEXT PRIMARY KEY,
           project_id TEXT NOT NULL,
           name TEXT NOT NULL,
           scope_globs TEXT NOT NULL,
           branch TEXT NOT NULL,
           branch_mode TEXT NOT NULL DEFAULT 'two_tier',
           approved_by TEXT,
           created_at INTEGER NOT NULL,
           UNIQUE(project_id, name)
         );
         CREATE TABLE tasks (
           task_id TEXT PRIMARY KEY,
           project_id TEXT NOT NULL,
           milestone_id TEXT,
           area_id TEXT NOT NULL,
           title TEXT NOT NULL,
           priority TEXT NOT NULL DEFAULT 'P1',
           depends_on TEXT NOT NULL DEFAULT '[]',
           assignee_id TEXT,
           status TEXT NOT NULL DEFAULT 'queued',
           attempt INTEGER NOT NULL DEFAULT 0,
           reworks INTEGER NOT NULL DEFAULT 0,
           created_by TEXT NOT NULL,
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         INSERT INTO projects (project_id, repo, created_at) VALUES ('p1', 'acme/p1', 1);
         INSERT INTO areas (area_id, project_id, name, scope_globs, branch, approved_by, created_at)
           VALUES ('a1', 'p1', 'core', '[]', 'area/core', 'human', 1);
         INSERT INTO tasks (task_id, project_id, area_id, title, assignee_id, created_by, created_at, updated_at)
           VALUES ('T-UN', 'p1', 'a1', 'unassigned', NULL, 'human', 1, 1);
         INSERT INTO tasks (task_id, project_id, area_id, title, assignee_id, created_by, created_at, updated_at)
           VALUES ('T-AG', 'p1', 'a1', 'agent assigned', 'mac-coder', 'human', 1, 1);",
    )
    .unwrap();

    init_db(&conn).unwrap();
    init_db(&conn).unwrap();

    let t_un = get_task(&conn, "T-UN").unwrap().unwrap();
    assert!(t_un["assignee_kind"].is_null());
    assert!(t_un["assignee_person_id"].is_null());
    assert!(!is_human_assignee(&t_un));

    let t_ag = get_task(&conn, "T-AG").unwrap().unwrap();
    assert_eq!(t_ag["assignee_kind"], "agent");
    assert!(t_ag["assignee_person_id"].is_null());
    assert!(!is_human_assignee(&t_ag));
}

#[test]
fn create_task_rejects_agent_kind_with_person_id() {
    let conn = setup_seeded();

    let err = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "잘못된 담당자 조합",
            "assignee_kind": "agent",
            "assignee_person_id": OWNER_PERSON_ID
        }),
    )
    .unwrap_err();
    assert!(
        matches!(err, DbError::Validation(_)),
        "expected DbError::Validation, got {err:?}"
    );
    assert_eq!(
        err.to_string(),
        "assignee_kind='agent'일 때는 assignee_person_id를 지정할 수 없습니다."
    );
}

#[test]
fn inbox_blocked_task_resolves_human_assignee_name() {
    let conn = setup_seeded();
    let invited = create_person_and_invite(&conn, "지민", &["peers-bridge".into()], Some(10))
        .expect("invite person");
    let jimin_id = invited["person_id"].as_str().unwrap().to_string();

    let t_owner = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "막힘 대표 확인",
            "status": "blocked",
            "assignee_kind": "human",
            "assignee_person_id": OWNER_PERSON_ID
        }),
    )
    .unwrap();
    let t_jimin = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "막힘 지민 확인",
            "status": "blocked",
            "assignee_kind": "human",
            "assignee_person_id": jimin_id
        }),
    )
    .unwrap();

    let inbox = list_inbox(&conn, Some("peers-bridge")).unwrap();
    let owner_item = inbox
        .iter()
        .find(|i| i["kind"] == "blocked_task" && i["ref_id"] == t_owner["task_id"])
        .expect("owner blocked_task inbox item");
    let owner_sub = owner_item["subtitle"].as_str().unwrap();
    assert!(
        owner_sub.contains(&format!("담당: {OWNER_DISPLAY_NAME}")),
        "expected owner name in subtitle, got: {owner_sub}"
    );
    assert!(!owner_sub.contains("미배정"), "unexpected 미배정 in: {owner_sub}");

    let jimin_item = inbox
        .iter()
        .find(|i| i["kind"] == "blocked_task" && i["ref_id"] == t_jimin["task_id"])
        .expect("jimin blocked_task inbox item");
    let jimin_sub = jimin_item["subtitle"].as_str().unwrap();
    assert!(
        jimin_sub.contains("담당: 지민"),
        "expected invited person name in subtitle, got: {jimin_sub}"
    );
    assert!(!jimin_sub.contains("미배정"), "unexpected 미배정 in: {jimin_sub}");
}

#[test]
fn inbox_merge_pr_wait_resolves_human_assignee_name() {
    let conn = setup_seeded();
    let invited = create_person_and_invite(&conn, "하늘", &["peers-bridge".into()], Some(10))
        .expect("invite person");
    let haneul_id = invited["person_id"].as_str().unwrap().to_string();

    let t_owner = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "완료 확인 대표",
            "status": "verified",
            "assignee_kind": "human",
            "assignee_person_id": OWNER_PERSON_ID
        }),
    )
    .unwrap();
    let t_haneul = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "완료 확인 하늘",
            "status": "verified",
            "assignee_kind": "human",
            "assignee_person_id": haneul_id
        }),
    )
    .unwrap();

    let inbox = list_inbox(&conn, Some("peers-bridge")).unwrap();
    let owner_item = inbox
        .iter()
        .find(|i| i["kind"] == "merge_pr" && i["ref_id"] == t_owner["task_id"])
        .expect("owner merge_pr inbox item");
    let owner_sub = owner_item["subtitle"].as_str().unwrap();
    assert!(
        owner_sub.contains(&format!("담당: {OWNER_DISPLAY_NAME}")),
        "expected owner name in subtitle, got: {owner_sub}"
    );
    assert!(!owner_sub.contains("미배정"), "unexpected 미배정 in: {owner_sub}");

    let haneul_item = inbox
        .iter()
        .find(|i| i["kind"] == "merge_pr" && i["ref_id"] == t_haneul["task_id"])
        .expect("haneul merge_pr inbox item");
    let haneul_sub = haneul_item["subtitle"].as_str().unwrap();
    assert!(
        haneul_sub.contains("담당: 하늘"),
        "expected invited person name in subtitle, got: {haneul_sub}"
    );
    assert!(!haneul_sub.contains("미배정"), "unexpected 미배정 in: {haneul_sub}");
}

#[test]
fn inbox_member_check_resolves_human_assignee_name() {
    let conn = setup_seeded();
    let now = crate::db::now_ms();
    let invited = create_person_and_invite(&conn, "민수", &["peers-bridge".into()], Some(10))
        .expect("invite person");
    let minsu_id = invited["person_id"].as_str().unwrap().to_string();

    conn.execute(
        "INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at, person_id)
         VALUES ('h-member', 'Member Mac', 'hash-m', 'active', ?1, ?1, ?2)",
        rusqlite::params![now, minsu_id],
    )
    .unwrap();

    let t = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "팀원 확인 민수",
            "status": "verifying",
            "assignee_kind": "human",
            "assignee_person_id": minsu_id
        }),
    )
    .unwrap();
    let tid = t["task_id"].as_str().unwrap();

    conn.execute(
        "INSERT INTO evidence (
            evidence_id, idempotency_key, task_id, fork_id, fork_status, target_head,
            decision, reporter_host_id, reporter_peer_id, verdict_sha256, payload_path,
            valid, reject_reason, reported_at, received_at
         ) VALUES (
            'EV-MC-1', 'idem-mc-1', ?1, 'fork-1', 'clean', 'head-1',
            'approve', 'h-member', 'p-member', 'sha-1', '/tmp/ev1.json',
            0, 'member_check_pending', ?2, ?2
         )",
        rusqlite::params![tid, now],
    )
    .unwrap();

    let inbox = list_inbox(&conn, Some("peers-bridge")).unwrap();
    let item = inbox
        .iter()
        .find(|i| i["kind"] == "member_check" && i["ref_id"] == tid)
        .expect("member_check inbox item");
    let sub = item["subtitle"].as_str().unwrap();
    assert!(
        sub.contains("담당: 민수"),
        "expected invited person name in subtitle, got: {sub}"
    );
    assert!(!sub.contains("미배정"), "unexpected 미배정 in: {sub}");
}

#[test]
fn inbox_check_task_resolves_human_assignee_name() {
    let conn = setup_seeded();
    let old = crate::db::now_ms() - teamd_invariants::TTL_VERIFYING_MS - 60_000;

    let t_owner = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "검증 기다림 대표",
            "status": "verifying",
            "assignee_kind": "human",
            "assignee_person_id": OWNER_PERSON_ID
        }),
    )
    .unwrap();
    let t_missing_person = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "검증 기다림 폴백",
            "status": "verifying",
            "assignee_kind": "human",
            "assignee_person_id": OWNER_PERSON_ID
        }),
    )
    .unwrap();
    let owner_tid = t_owner["task_id"].as_str().unwrap();
    let fallback_tid = t_missing_person["task_id"].as_str().unwrap();

    conn.execute(
        "UPDATE tasks SET updated_at = ?1, lease_until = NULL WHERE task_id = ?2",
        rusqlite::params![old, owner_tid],
    )
    .unwrap();
    conn.execute(
        "UPDATE tasks SET updated_at = ?1, lease_until = NULL, assignee_person_id = 'PER-GHOST' WHERE task_id = ?2",
        rusqlite::params![old, fallback_tid],
    )
    .unwrap();

    let inbox = list_inbox(&conn, Some("peers-bridge")).unwrap();
    let owner_item = inbox
        .iter()
        .find(|i| i["kind"] == "check_task" && i["ref_id"] == owner_tid)
        .expect("owner check_task inbox item");
    let owner_sub = owner_item["subtitle"].as_str().unwrap();
    assert!(
        owner_sub.contains(&format!("담당: {OWNER_DISPLAY_NAME}")),
        "expected owner name in subtitle, got: {owner_sub}"
    );
    assert!(!owner_sub.contains("미배정"), "unexpected 미배정 in: {owner_sub}");

    let fallback_item = inbox
        .iter()
        .find(|i| i["kind"] == "check_task" && i["ref_id"] == fallback_tid)
        .expect("fallback check_task inbox item");
    let fallback_sub = fallback_item["subtitle"].as_str().unwrap();
    assert!(
        fallback_sub.contains("담당: PER-GHOST"),
        "expected person_id fallback in subtitle, got: {fallback_sub}"
    );
    assert!(!fallback_sub.contains("미배정"), "unexpected 미배정 in: {fallback_sub}");
}

#[test]
fn inbox_me_web_verifying_surfaces_immediately_without_duplicate_check_task() {
    let conn = setup_seeded();
    let now = crate::db::now_ms();
    let invited = create_person_and_invite(&conn, "서연", &["peers-bridge".into()], Some(10))
        .expect("invite person");
    let seoyeon_id = invited["person_id"].as_str().unwrap().to_string();

    let t = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "다 했어요 즉시 확인",
            "status": "verifying",
            "assignee_kind": "human",
            "assignee_person_id": seoyeon_id
        }),
    )
    .unwrap();
    let tid = t["task_id"].as_str().unwrap();

    // Stamp latest transition to verifying via me_web ("다 했어요"), matching people.rs / claim.rs.
    let me_web_detail = json!({
        "from": "running",
        "to": "verifying",
        "via": "me_web",
        "person_id": seoyeon_id
    })
    .to_string();
    conn.execute(
        "INSERT INTO task_audit (task_id, at, actor, event, detail)
         VALUES (?1, ?2, ?3, 'transition', ?4)",
        rusqlite::params![tid, now, seoyeon_id, me_web_detail],
    )
    .unwrap();
    conn.execute(
        "UPDATE tasks SET updated_at = ?1, lease_until = NULL WHERE task_id = ?2",
        rusqlite::params![now, tid],
    )
    .unwrap();

    // 1. Appears immediately (no 30-minute wait) as member_check, not check_task.
    let inbox_now = list_inbox(&conn, Some("peers-bridge")).unwrap();
    let mc_item = inbox_now
        .iter()
        .find(|i| i["kind"] == "member_check" && i["ref_id"] == tid)
        .expect("me_web verifying task should appear immediately as member_check");
    assert_eq!(mc_item["severity"], "warn");
    let sub = mc_item["subtitle"].as_str().unwrap();
    assert!(
        sub.contains("담당: 서연"),
        "expected assignee name in subtitle, got: {sub}"
    );
    assert!(
        sub.contains("서연님이 다 했대요"),
        "expected me_web subtitle message, got: {sub}"
    );
    assert_eq!(mc_item["meta"]["me_done"], true);
    assert_eq!(mc_item["meta"]["member_name"], "서연");
    assert!(
        !inbox_now
            .iter()
            .any(|i| i["kind"] == "check_task" && i["ref_id"] == tid),
        "me_web verifying task must not also appear as check_task"
    );

    // 2. Even after TTL_VERIFYING_MS (30+ minutes), still member_check and NOT duplicated in check_task.
    let old = now - teamd_invariants::TTL_VERIFYING_MS - 60_000;
    conn.execute(
        "UPDATE tasks SET updated_at = ?1, lease_until = NULL WHERE task_id = ?2",
        rusqlite::params![old, tid],
    )
    .unwrap();
    let inbox_old = list_inbox(&conn, Some("peers-bridge")).unwrap();
    let mc_count = inbox_old
        .iter()
        .filter(|i| i["kind"] == "member_check" && i["ref_id"] == tid)
        .count();
    assert_eq!(mc_count, 1, "expected exactly one member_check entry after TTL");
    assert!(
        !inbox_old
            .iter()
            .any(|i| i["kind"] == "check_task" && i["ref_id"] == tid),
        "me_web verifying task must not duplicate into check_task after TTL"
    );

    // 3. Sent back to running and re-entered verifying by an agent (not me_web):
    // stale me_web row must NOT keep forcing member_check.
    let back_to_running = json!({
        "from": "verifying",
        "to": "running"
    })
    .to_string();
    let agent_verifying = json!({
        "from": "running",
        "to": "verifying"
    })
    .to_string();
    conn.execute(
        "INSERT INTO task_audit (task_id, at, actor, event, detail)
         VALUES (?1, ?2, 'agent-1', 'transition', ?3)",
        rusqlite::params![tid, now + 1, back_to_running],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task_audit (task_id, at, actor, event, detail)
         VALUES (?1, ?2, 'agent-1', 'transition', ?3)",
        rusqlite::params![tid, now + 2, agent_verifying],
    )
    .unwrap();
    conn.execute(
        "UPDATE tasks SET updated_at = ?1, lease_until = NULL WHERE task_id = ?2",
        rusqlite::params![now + 2, tid],
    )
    .unwrap();
    let inbox_reentered = list_inbox(&conn, Some("peers-bridge")).unwrap();
    assert!(
        !inbox_reentered
            .iter()
            .any(|i| i["kind"] == "member_check" && i["ref_id"] == tid),
        "stale me_web audit row must not trigger member_check after non-me_web verifying transition"
    );
    assert!(
        !inbox_reentered
            .iter()
            .any(|i| i["kind"] == "check_task" && i["ref_id"] == tid),
        "non-me_web verifying task should wait TTL before appearing as check_task"
    );

    // Once TTL elapses for the non-me_web verifying transition, it shows up as check_task only.
    conn.execute(
        "UPDATE tasks SET updated_at = ?1, lease_until = NULL WHERE task_id = ?2",
        rusqlite::params![old, tid],
    )
    .unwrap();
    let inbox_reentered_old = list_inbox(&conn, Some("peers-bridge")).unwrap();
    assert!(
        !inbox_reentered_old
            .iter()
            .any(|i| i["kind"] == "member_check" && i["ref_id"] == tid)
    );
    assert!(
        inbox_reentered_old
            .iter()
            .any(|i| i["kind"] == "check_task" && i["ref_id"] == tid)
    );
}
