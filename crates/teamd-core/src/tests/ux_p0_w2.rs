use super::*;
use crate::db::{
    canonical_request_hash, create_person_and_invite, get_idempotency_key, no_progress_inbox_ms,
    no_progress_warn_ms, now_ms, set_task_target_head, store_idempotency_key,
    DEFAULT_ALL_AREA_NAME,
};
use crate::state_machine::record_heartbeat_with_head;

#[test]
fn p0_602_last_progress_at_distinct_from_keepalive_heartbeat_and_no_progress_inbox() {
    let conn = setup_seeded();
    let now = now_ms();
    let old_progress = now - 150 * 60_000; // 150m ago (>= 30m label, >= 120m inbox)
    let warn_progress = now - 45 * 60_000; // 45m ago (>= 30m label, < 120m inbox)

    let created = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "진행 멈춤 감지 테스트",
            "status": "running",
            "assignee_id": "mac-coder"
        }),
    )
    .unwrap();
    let tid = created["task_id"].as_str().unwrap().to_string();
    assert!(created["last_progress_at"].as_i64().is_some());
    assert_eq!(created["no_progress"], false);

    // Move device last_seen_at to NOW (signal alive!), but age last_progress_at to 150m ago.
    conn.execute(
        "UPDATE devices SET last_seen_at = ?1 WHERE host_id = (SELECT host_id FROM members WHERE peer_id = 'mac-coder')",
        [now],
    )
    .unwrap();
    conn.execute(
        "UPDATE tasks SET last_progress_at = ?1, last_heartbeat = ?2, fork_id = 'fk-noprog-1', lease_until = ?3 WHERE task_id = ?4",
        rusqlite::params![old_progress, now - 60_000, now + 600_000, tid],
    )
    .unwrap();

    // Keep-alive heartbeat (same status, same fork_id, no head change) must NOT touch last_progress_at!
    let after_hb = record_heartbeat_with_head(
        &conn,
        &tid,
        "mac",
        "mac-coder",
        Some("fk-noprog-1"),
        Some("coding"),
        "coding",
        None,
        Some("mac"),
        false,
        None,
        None,
        Some(now),
    )
    .unwrap();
    assert_eq!(after_hb["last_heartbeat"], now);
    assert_eq!(
        after_hb["last_progress_at"], old_progress,
        "keep-alive heartbeat must NEVER overwrite last_progress_at"
    );
    assert_eq!(after_hb["device_silent"], false);
    assert_eq!(after_hb["no_progress"], true);
    assert!(after_hb["no_progress_minutes"].as_i64().unwrap() >= 150);
    assert!(after_hb["no_progress_reason"]
        .as_str()
        .unwrap()
        .contains("분째 소식 없음"));

    // Inbox emits `no_progress` at >= 120m with actions ["ask", "reassign"].
    let inbox = list_inbox(&conn, Some("peers-bridge")).unwrap();
    let item = inbox
        .iter()
        .find(|i| i["kind"] == "no_progress" && i["ref_id"] == tid)
        .expect("expected no_progress inbox item at 150m");
    assert!(item["title"].as_str().unwrap().contains("분째 소식 없음"));
    assert!(item["subtitle"].as_str().unwrap().contains("분째 소식 없음"));
    assert_eq!(item["meta"]["actions"], json!(["ask", "reassign"]));
    assert!(item["meta"]["no_progress_minutes"].as_i64().unwrap() >= 150);
    assert_eq!(item["meta"]["last_progress_at"], old_progress);

    // At 45m: warning label is true, inbox item is NOT emitted yet.
    conn.execute(
        "UPDATE tasks SET last_progress_at = ?1 WHERE task_id = ?2",
        rusqlite::params![warn_progress, tid],
    )
    .unwrap();
    let task_warn = get_task(&conn, &tid).unwrap().unwrap();
    assert_eq!(task_warn["no_progress"], true);
    assert!(task_warn["no_progress_minutes"].as_i64().unwrap() >= 45);
    assert_eq!(no_progress_warn_ms(), 30 * 60_000);
    assert_eq!(no_progress_inbox_ms(), 120 * 60_000);
    let inbox_warn = list_inbox(&conn, Some("peers-bridge")).unwrap();
    assert!(!inbox_warn
        .iter()
        .any(|i| i["kind"] == "no_progress" && i["ref_id"] == tid));

    // add_task_comment bumps last_progress_at and clears no_progress.
    add_task_comment(&conn, &tid, "mac-coder", "진행 중입니다", None, None, Some("comment"))
        .unwrap();
    let after_comment = get_task(&conn, &tid).unwrap().unwrap();
    assert!(after_comment["last_progress_at"].as_i64().unwrap() > warn_progress);
    assert_eq!(after_comment["no_progress"], false);

    // set_task_target_head bumps last_progress_at.
    conn.execute(
        "UPDATE tasks SET last_progress_at = ?1 WHERE task_id = ?2",
        rusqlite::params![old_progress, tid],
    )
    .unwrap();
    let changed = set_task_target_head(
        &conn,
        &tid,
        "deadbeef1234567",
        "mac-coder",
        Some("mac"),
        false,
        Some("work"),
        Some("agent"),
        now,
    )
    .unwrap();
    assert!(changed);
    let after_head = get_task(&conn, &tid).unwrap().unwrap();
    assert_eq!(after_head["last_progress_at"], now);

    // transition_task bumps last_progress_at.
    conn.execute(
        "UPDATE tasks SET last_progress_at = ?1 WHERE task_id = ?2",
        rusqlite::params![old_progress, tid],
    )
    .unwrap();
    let after_tr = transition_task(&conn, &tid, "verifying", "mac-coder", None, None, None).unwrap();
    assert!(after_tr["last_progress_at"].as_i64().unwrap() > old_progress);
    assert_eq!(after_tr["no_progress"], false);

    // verifying, blocked, and human-assigned tasks must NOT emit no_progress inbox items.
    conn.execute(
        "UPDATE tasks SET last_progress_at = ?1 WHERE task_id = ?2",
        rusqlite::params![old_progress, tid],
    )
    .unwrap();
    let inbox_ver = list_inbox(&conn, Some("peers-bridge")).unwrap();
    assert!(!inbox_ver
        .iter()
        .any(|i| i["kind"] == "no_progress" && i["ref_id"] == tid));

    let invited = create_person_and_invite(&conn, "민수", &["peers-bridge".into()], Some(10)).unwrap();
    let pid = invited["person_id"].as_str().unwrap();
    let ht = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "사람 할일",
            "status": "running",
            "assignee_kind": "human",
            "assignee_person_id": pid
        }),
    )
    .unwrap();
    let htid = ht["task_id"].as_str().unwrap();
    conn.execute(
        "UPDATE tasks SET last_progress_at = ?1 WHERE task_id = ?2",
        rusqlite::params![old_progress, htid],
    )
    .unwrap();
    let h_after = get_task(&conn, htid).unwrap().unwrap();
    assert_eq!(h_after["no_progress"], false);
    let inbox_h = list_inbox(&conn, Some("peers-bridge")).unwrap();
    assert!(!inbox_h
        .iter()
        .any(|i| i["kind"] == "no_progress" && i["ref_id"] == htid));
}

#[test]
fn p0_1001_default_all_area_on_project_create_no_overlap_and_lazy_task_fallback() {
    let conn = setup_empty();
    let proj = create_project(
        &conn,
        &json!({
            "project_id": "solo-app",
            "repo": "acme/solo-app",
            "default_branch": "main",
            "name": "Solo App"
        }),
    )
    .unwrap();
    assert_eq!(proj["project_id"], "solo-app");

    let areas = list_areas(&conn, Some("solo-app")).unwrap();
    assert_eq!(areas.len(), 1);
    let all_area = &areas[0];
    assert_eq!(all_area["name"], DEFAULT_ALL_AREA_NAME);
    assert_eq!(all_area["area_id"], "solo-app-all");
    assert_eq!(all_area["scope_globs"], json!(["**"]));
    assert_eq!(all_area["branch"], "main");
    assert_eq!(all_area["branch_mode"], "direct");
    assert_eq!(all_area["approved_by"], "system");
    assert!(all_area["approved_at"].as_i64().is_some());

    // Creating specific areas alongside "전체" must NOT trigger overlap errors.
    let api_area = create_area(
        &conn,
        &json!({
            "project_id": "solo-app",
            "name": "api",
            "scope_globs": ["api/**"]
        }),
    )
    .expect("specific area must not overlap default 전체 area");
    let _web_area = create_area(
        &conn,
        &json!({
            "project_id": "solo-app",
            "name": "web",
            "scope_globs": ["web/**"]
        }),
    )
    .expect("web area must not overlap default 전체 area");

    // Updating a specific area still ignores "전체", while still rejecting overlap with another specific area.
    let api_id = api_area["area_id"].as_str().unwrap();
    update_area(&conn, api_id, &json!({ "scope_globs": ["src/api/**"] }))
        .expect("updating api area must not overlap default 전체");
    let err = create_area(
        &conn,
        &json!({
            "project_id": "solo-app",
            "name": "api-sub",
            "scope_globs": ["src/api/v2/**"]
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("overlap"), "{err}");

    // create_task with empty/omitted area_id resolves to "전체".
    let t1 = create_task(
        &conn,
        &json!({
            "project_id": "solo-app",
            "title": "기본 영역 작업"
        }),
    )
    .unwrap();
    assert_eq!(t1["area_id"], "solo-app-all");
    assert_eq!(t1["area_name"], "전체");

    // Legacy project inserted without any areas gets "전체" lazily created by create_task.
    conn.execute(
        "INSERT INTO projects (project_id, name, repo, default_branch, status, created_at)
         VALUES ('legacy-proj', 'Legacy', 'acme/legacy', 'develop', 'active', 1000)",
        [],
    )
    .unwrap();
    assert_eq!(list_areas(&conn, Some("legacy-proj")).unwrap().len(), 0);
    let t_legacy = create_task(
        &conn,
        &json!({
            "project_id": "legacy-proj",
            "area_id": "",
            "title": "레거시 기본 영역 작업"
        }),
    )
    .unwrap();
    assert_eq!(t_legacy["area_id"], "legacy-proj-all");
    assert_eq!(t_legacy["area_name"], "전체");
    assert_eq!(t_legacy["branch"], "develop");
}

#[test]
fn p0_901_idempotency_key_hash_and_storage_roundtrip() {
    let conn = setup_empty();
    let h1 = canonical_request_hash(&json!({"b": 2, "a": 1, "idempotency_key": "k-1"}));
    let h2 = canonical_request_hash(&json!({"a": 1, "b": 2, "idempotency_key": "k-2"}));
    let h3 = canonical_request_hash(&json!({"a": 1, "b": 3}));
    assert_eq!(h1, h2);
    assert_ne!(h1, h3);

    assert!(get_idempotency_key(&conn, "POST /api/tasks:owner", "abc")
        .unwrap()
        .is_none());
    store_idempotency_key(
        &conn,
        "POST /api/tasks:owner",
        "abc",
        &h1,
        201,
        r#"{"task_id":"T-1"}"#,
        12345,
    )
    .unwrap();
    let rec = get_idempotency_key(&conn, "POST /api/tasks:owner", "abc")
        .unwrap()
        .unwrap();
    assert_eq!(rec.request_hash, h1);
    assert_eq!(rec.status_code, 201);
    assert_eq!(rec.response_json, r#"{"task_id":"T-1"}"#);
    assert_eq!(rec.created_at, 12345);
}
