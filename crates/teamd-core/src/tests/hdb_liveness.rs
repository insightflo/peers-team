use super::*;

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
    assert_eq!(summary["task_total"], 6);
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

#[test]
fn test_manual_restart_does_not_inherit_the_expired_lease() {
    let conn = setup_seeded();
    let created = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "사람이 다시 시작한 과제"
        }),
    )
    .expect("create task");
    let task_id = created["task_id"].as_str().unwrap().to_string();
    // An agent held this task once and its lease expired long ago.
    conn.execute(
        "UPDATE tasks SET status = 'running', assignee_id = 'a1-coder', attempt = 1, lease_until = 1
         WHERE task_id = ?1",
        [&task_id],
    )
    .unwrap();

    let parked = transition_task(&conn, &task_id, "queued", "human", None, None, None).unwrap();
    assert!(parked["lease_until"].is_null());
    assert!(parked["assignee_id"].is_null());
    let restarted = transition_task(&conn, &task_id, "running", "human", None, None, None).unwrap();
    assert!(restarted["lease_until"].is_null());

    crate::state_machine::sweep_expired_leases(&conn, None, None).unwrap();
    let kept = get_task(&conn, &task_id).unwrap().unwrap();
    assert_eq!(kept["status"], "running");
    assert_eq!(kept["attempt"], 1);
    assert!(kept["assignee_id"].is_null());
}

#[test]
fn test_moving_between_active_statuses_renews_the_lease() {
    let conn = setup_seeded();
    let created = create_task(
        &conn,
        &json!({"project_id": "peers-bridge", "area_id": "api", "title": "검증 단계로 옮긴 과제"}),
    )
    .expect("create task");
    let task_id = created["task_id"].as_str().unwrap().to_string();
    conn.execute(
        "UPDATE tasks SET status = 'running', lease_until = 1 WHERE task_id = ?1",
        [&task_id],
    )
    .unwrap();

    let before = crate::db::now_ms();
    let verifying =
        transition_task(&conn, &task_id, "verifying", "human", None, None, None).unwrap();
    let lease = verifying["lease_until"].as_i64().expect("renewed lease");
    assert!(lease >= before + crate::state_machine::TTL_VERIFYING_MS);

    // Editing priority without changing status is not a sign of life.
    let same =
        transition_task(&conn, &task_id, "verifying", "human", None, None, Some("P0")).unwrap();
    assert_eq!(same["lease_until"].as_i64(), Some(lease));
}

#[test]
fn finished_work_waits_for_its_check_instead_of_being_done_again() {
    let conn = setup_seeded();
    let task = create_task(
        &conn,
        &json!({"project_id": "peers-bridge", "area_id": "api", "title": "checked late"}),
    )
    .unwrap();
    let task_id = task["task_id"].as_str().unwrap().to_string();
    conn.execute(
        "UPDATE tasks SET status = 'verifying', assignee_id = 'a1-coder', lease_until = 1
         WHERE task_id = ?1",
        [&task_id],
    )
    .unwrap();
    let overdue = |conn: &Connection| {
        list_inbox(conn, None)
            .unwrap()
            .iter()
            .filter(|i| i["kind"] == "check_task" && i["ref_id"] == json!(task_id))
            .count()
    };

    let swept = crate::state_machine::sweep_expired_leases(&conn, None, None).unwrap();
    assert!(swept.iter().all(|e| e["task_id"] != json!(task_id)), "{swept:?}");
    let kept = get_task(&conn, &task_id).unwrap().unwrap();
    assert_eq!(kept["status"], "verifying");
    assert_eq!(kept["assignee_id"], "a1-coder");
    assert_eq!(kept["attempt"], 0);
    assert_eq!(overdue(&conn), 1, "the person sees that the check is missing");

    // A task nobody holds a lease on counts from its last change.
    conn.execute("UPDATE tasks SET lease_until = NULL WHERE task_id = ?1", [&task_id]).unwrap();
    assert_eq!(overdue(&conn), 0);
    conn.execute("UPDATE tasks SET updated_at = 1 WHERE task_id = ?1", [&task_id]).unwrap();
    assert_eq!(overdue(&conn), 1);
}
