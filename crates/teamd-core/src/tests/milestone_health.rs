use super::*;
use crate::db::{
    compute_milestone_health, now_ms, HEALTH_AT_RISK_BLOCKED_DAYS,
    HEALTH_AT_RISK_LOW_PROGRESS_DAYS, HEALTH_AT_RISK_REMAINING_RATIO,
};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn setup_health_project(conn: &Connection, project_id: &str) {
    create_project(
        conn,
        &json!({
            "project_id": project_id,
            "name": project_id,
            "repo": format!("acme/{project_id}"),
        }),
    )
    .expect("create project");
    create_area(
        conn,
        &json!({
            "project_id": project_id,
            "area_id": format!("{project_id}-area"),
            "name": "core",
            "scope_globs": ["crates/**"],
            "branch": "area/core",
        }),
    )
    .expect("create area");
    approve_area(conn, &format!("{project_id}-area"), "human").expect("approve area");
}

fn add_ms_task(
    conn: &Connection,
    project_id: &str,
    milestone_id: &str,
    task_id: &str,
    status: &str,
    priority: &str,
) {
    create_task(
        conn,
        &json!({
            "project_id": project_id,
            "area_id": format!("{project_id}-area"),
            "milestone_id": milestone_id,
            "task_id": task_id,
            "title": task_id,
            "status": status,
            "priority": priority,
        }),
    )
    .expect("create task");
}

fn find_ms<'a>(list: &'a [Value], id: &str) -> &'a Value {
    list.iter()
        .find(|m| m["milestone_id"] == id)
        .expect("milestone present")
}

fn reasons_of(v: &Value) -> Vec<&str> {
    v["health_reasons"]
        .as_array()
        .expect("health_reasons array")
        .iter()
        .filter_map(|r| r.as_str())
        .collect()
}

#[test]
fn repro_927013d_classifies_a_late_b_at_risk_c_done_and_updates_overview_counts() {
    let conn = setup_empty();
    let pid = "health-repro";
    let now = now_ms();
    setup_health_project(&conn, pid);

    // Milestone A: due 2 days ago, remaining countable tasks, human status stays 'active'
    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-A",
            "title": "A",
            "status": "active",
            "due_at": now - 2 * DAY_MS,
        }),
    )
    .expect("create A");
    add_ms_task(&conn, pid, "MS-A", "TA-1", "done", "P1");
    add_ms_task(&conn, pid, "MS-A", "TA-2", "running", "P1");

    // Milestone B: due in 3 days, 10 countable tasks with 1 done, 1 P0 blocked, human status stays 'active'
    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-B",
            "title": "B",
            "status": "active",
            "due_at": now + 3 * DAY_MS,
        }),
    )
    .expect("create B");
    add_ms_task(&conn, pid, "MS-B", "TB-0", "done", "P1");
    add_ms_task(&conn, pid, "MS-B", "TB-1", "blocked", "P0");
    for i in 2..10 {
        add_ms_task(&conn, pid, "MS-B", &format!("TB-{i}"), "queued", "P1");
    }

    // Milestone C: done finished 30 days ago
    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-C",
            "title": "C",
            "status": "done",
            "due_at": now - 30 * DAY_MS,
        }),
    )
    .expect("create C");
    add_ms_task(&conn, pid, "MS-C", "TC-1", "done", "P1");

    let ms = list_milestones(&conn, Some(pid)).expect("list_milestones");
    let a = find_ms(&ms, "MS-A");
    let b = find_ms(&ms, "MS-B");
    let c = find_ms(&ms, "MS-C");

    // A: late, human status untouched
    assert_eq!(a["status"], "active");
    assert_eq!(a["health"], "late");
    assert_eq!(a["days_overdue"], 2);
    assert_eq!(a["days_left"], -2);
    assert!(reasons_of(a).contains(&"마감 2일 지남"));

    // B: at_risk, both blocked and low-progress reasons populated, human status untouched
    assert_eq!(b["status"], "active");
    assert_eq!(b["health"], "at_risk");
    assert_eq!(b["days_left"], 3);
    assert_eq!(b["days_overdue"], 0);
    let b_reasons = reasons_of(b);
    assert!(b_reasons.contains(&"차단 과제 1건"));
    assert!(b_reasons.contains(&"마감 3일 남음 · 잔여 90%"));

    // C: done even though due date was 30 days ago
    assert_eq!(c["status"], "done");
    assert_eq!(c["health"], "done");
    assert!(c["days_left"].is_null());
    assert!(c["days_overdue"].is_null());

    // Overview KPI reflects derived health counts and exposes health per milestone
    let ov = get_overview(&conn, Some(pid), None).expect("get_overview");
    assert_eq!(ov["kpi"]["late_milestones"], 1);
    assert_eq!(ov["kpi"]["at_risk_milestones"], 1);
    assert_eq!(ov["kpi"]["at_risk"], 1);

    let ov_ms = ov["milestones"].as_array().expect("overview milestones");
    assert_eq!(find_ms(ov_ms, "MS-A")["health"], "late");
    assert_eq!(find_ms(ov_ms, "MS-B")["health"], "at_risk");
    assert_eq!(find_ms(ov_ms, "MS-C")["health"], "done");
    assert!(reasons_of(find_ms(ov_ms, "MS-A")).contains(&"마감 2일 지남"));
}

#[test]
fn unblocking_and_reaching_7_of_10_turns_b_on_track() {
    let conn = setup_empty();
    let pid = "health-recover";
    let now = now_ms();
    setup_health_project(&conn, pid);

    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-B",
            "title": "B",
            "status": "active",
            "due_at": now + 3 * DAY_MS,
        }),
    )
    .expect("create B");
    add_ms_task(&conn, pid, "MS-B", "TB-0", "done", "P1");
    add_ms_task(&conn, pid, "MS-B", "TB-1", "blocked", "P0");
    for i in 2..10 {
        add_ms_task(&conn, pid, "MS-B", &format!("TB-{i}"), "queued", "P1");
    }

    let before = list_milestones(&conn, Some(pid)).expect("list before");
    assert_eq!(before[0]["health"], "at_risk");

    // Unblock TB-1 and finish 6 more tasks (7/10 done -> remaining 30% <= 50%)
    conn.execute("UPDATE tasks SET status = 'done' WHERE task_id = 'TB-1'", [])
        .expect("unblock and finish TB-1");
    for i in 2..7 {
        conn.execute(
            "UPDATE tasks SET status = 'done' WHERE task_id = ?1",
            [format!("TB-{i}")],
        )
        .expect("finish task");
    }

    let after = list_milestones(&conn, Some(pid)).expect("list after");
    assert_eq!(after[0]["done_count"], 7);
    assert_eq!(after[0]["total_count"], 10);
    assert_eq!(after[0]["blocked_count"], 0);
    assert_eq!(after[0]["health"], "on_track");
    assert_eq!(after[0]["health_reasons"], json!([]));

    let ov = get_overview(&conn, Some(pid), None).expect("get_overview");
    assert_eq!(ov["kpi"]["at_risk_milestones"], 0);
    assert_eq!(ov["kpi"]["late_milestones"], 0);
}

#[test]
fn zero_task_milestone_past_due_is_late_with_reason_unless_done_or_cancelled() {
    let conn = setup_empty();
    let pid = "health-zero";
    let now = now_ms();
    setup_health_project(&conn, pid);

    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-PAST-EMPTY",
            "title": "Past Empty",
            "status": "active",
            "due_at": now - 2 * DAY_MS,
        }),
    )
    .expect("create past empty");
    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-PAST-EMPTY-DONE",
            "title": "Past Empty Done",
            "status": "done",
            "due_at": now - 2 * DAY_MS,
        }),
    )
    .expect("create past empty done");
    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-PAST-EMPTY-CANCELLED",
            "title": "Past Empty Cancelled",
            "status": "cancelled",
            "due_at": now - 2 * DAY_MS,
        }),
    )
    .expect("create past empty cancelled");
    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-FUTURE-EMPTY",
            "title": "Future Empty",
            "status": "planned",
            "due_at": now + 10 * DAY_MS,
        }),
    )
    .expect("create future empty");

    let ms = list_milestones(&conn, Some(pid)).expect("list_milestones");
    let past_empty = find_ms(&ms, "MS-PAST-EMPTY");
    assert_eq!(past_empty["health"], "late");
    assert!(reasons_of(past_empty).contains(&"할일 없이 마감이 지남"));
    assert_eq!(past_empty["days_overdue"], 2);
    assert_eq!(past_empty["days_left"], -2);
    assert_eq!(find_ms(&ms, "MS-PAST-EMPTY-DONE")["health"], "done");
    assert_eq!(
        find_ms(&ms, "MS-PAST-EMPTY-CANCELLED")["health"],
        "cancelled"
    );
    assert_eq!(find_ms(&ms, "MS-FUTURE-EMPTY")["health"], "on_track");

    let ov = get_overview(&conn, Some(pid), None).expect("get_overview");
    assert_eq!(ov["kpi"]["late_milestones"], 1);
    assert_eq!(ov["kpi"]["at_risk_milestones"], 0);
}

#[test]
fn cancelled_milestone_is_cancelled_health_and_excluded_from_late_and_at_risk_counts() {
    let conn = setup_empty();
    let pid = "health-cancelled";
    let now = now_ms();
    setup_health_project(&conn, pid);

    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-CANCELLED-PAST",
            "title": "Cancelled Past",
            "status": "cancelled",
            "due_at": now - 5 * DAY_MS,
        }),
    )
    .expect("create cancelled past");
    add_ms_task(&conn, pid, "MS-CANCELLED-PAST", "TC-1", "running", "P0");
    add_ms_task(&conn, pid, "MS-CANCELLED-PAST", "TC-2", "blocked", "P0");

    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-CANCELLED-DONE-TASKS",
            "title": "Cancelled Done Tasks",
            "status": "cancelled",
            "due_at": now + 1 * DAY_MS,
        }),
    )
    .expect("create cancelled done tasks");
    add_ms_task(&conn, pid, "MS-CANCELLED-DONE-TASKS", "TC-3", "done", "P1");

    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-CANCELLED-NODATE",
            "title": "Cancelled No Date",
            "status": "cancelled",
        }),
    )
    .expect("create cancelled nodate");

    let ms = list_milestones(&conn, Some(pid)).expect("list_milestones");
    for id in [
        "MS-CANCELLED-PAST",
        "MS-CANCELLED-DONE-TASKS",
        "MS-CANCELLED-NODATE",
    ] {
        let m = find_ms(&ms, id);
        assert_eq!(m["health"], "cancelled");
        assert!(m["days_left"].is_null());
        assert!(m["days_overdue"].is_null());
    }

    let ov = get_overview(&conn, Some(pid), None).expect("get_overview");
    assert_eq!(ov["kpi"]["late_milestones"], 0);
    assert_eq!(ov["kpi"]["at_risk_milestones"], 0);
    assert_eq!(ov["kpi"]["at_risk"], 0);
}

#[test]
fn archived_project_milestones_excluded_from_overview_unless_explicitly_selected() {
    let conn = setup_empty();
    let active_pid = "health-active-proj";
    let arch_pid = "health-archived-proj";
    let now = now_ms();
    setup_health_project(&conn, active_pid);
    setup_health_project(&conn, arch_pid);

    // Active project: 1 on-track milestone with 1 queued task
    create_milestone(
        &conn,
        &json!({
            "project_id": active_pid,
            "milestone_id": "MS-ACT",
            "title": "Active MS",
            "status": "active",
            "due_at": now + 10 * DAY_MS,
        }),
    )
    .expect("create active ms");
    add_ms_task(&conn, active_pid, "MS-ACT", "TA-1", "queued", "P1");

    // Archived project: 1 past-due milestone with 1 blocked task
    create_milestone(
        &conn,
        &json!({
            "project_id": arch_pid,
            "milestone_id": "MS-ARCH",
            "title": "Archived MS",
            "status": "active",
            "due_at": now - 3 * DAY_MS,
        }),
    )
    .expect("create archived ms");
    add_ms_task(&conn, arch_pid, "MS-ARCH", "TX-1", "blocked", "P0");
    archive_project(&conn, arch_pid, false).expect("archive project");

    // Global overview (None and empty string) excludes archived project
    for filter in [None, Some("")] {
        let ov_all = get_overview(&conn, filter, None).expect("get_overview global");
        assert_eq!(ov_all["kpi"]["late_milestones"], 0);
        assert_eq!(ov_all["kpi"]["at_risk_milestones"], 0);
        assert_eq!(ov_all["kpi"]["total_tasks"], 1);
        assert_eq!(ov_all["kpi"]["blocked_tasks"], 0);
        let ms_ids: Vec<&str> = ov_all["milestones"]
            .as_array()
            .expect("milestones array")
            .iter()
            .filter_map(|m| m["milestone_id"].as_str())
            .collect();
        assert_eq!(ms_ids, vec!["MS-ACT"]);
    }

    // Explicit selection keeps archived project's milestones and KPI intact
    let ov_arch = get_overview(&conn, Some(arch_pid), None).expect("get_overview archived");
    assert_eq!(ov_arch["kpi"]["late_milestones"], 1);
    assert_eq!(ov_arch["kpi"]["total_tasks"], 1);
    assert_eq!(ov_arch["kpi"]["blocked_tasks"], 1);
    let arch_ms = ov_arch["milestones"].as_array().expect("milestones array");
    assert_eq!(arch_ms.len(), 1);
    assert_eq!(arch_ms[0]["milestone_id"], "MS-ARCH");
    assert_eq!(arch_ms[0]["health"], "late");
}

#[test]
fn missing_due_date_returns_no_date_unless_done_or_human_at_risk() {
    let conn = setup_empty();
    let pid = "health-nodate";
    setup_health_project(&conn, pid);

    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-ND",
            "title": "No date",
            "status": "active",
        }),
    )
    .expect("create nd");
    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-ND-RISK",
            "title": "No date human at_risk",
            "status": "at_risk",
        }),
    )
    .expect("create nd risk");
    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-ND-DONE",
            "title": "No date done",
            "status": "active",
        }),
    )
    .expect("create nd done");
    add_ms_task(&conn, pid, "MS-ND-DONE", "TND-1", "done", "P1");

    let ms = list_milestones(&conn, Some(pid)).expect("list_milestones");
    let nd = find_ms(&ms, "MS-ND");
    let nd_risk = find_ms(&ms, "MS-ND-RISK");
    let nd_done = find_ms(&ms, "MS-ND-DONE");

    assert_eq!(nd["health"], "no_date");
    assert!(nd["days_left"].is_null());
    assert!(nd["days_overdue"].is_null());
    assert!(reasons_of(nd).contains(&"마감일 미설정"));

    assert_eq!(nd_risk["health"], "at_risk");
    assert!(reasons_of(nd_risk).contains(&"담당자 위험 표시"));

    assert_eq!(nd_done["health"], "done");
    assert_eq!(nd_done["status"], "active");

    let ov = get_overview(&conn, Some(pid), None).expect("get_overview");
    assert_eq!(ov["kpi"]["at_risk_milestones"], 1);
    assert_eq!(ov["kpi"]["late_milestones"], 0);
}

#[test]
fn compute_milestone_health_respects_threshold_constants() {
    let now = 1_700_000_000_000i64;

    // Boundary: blocked at exactly HEALTH_AT_RISK_BLOCKED_DAYS -> at_risk; +1 day -> on_track
    let h_blocked_in = compute_milestone_health(
        "active",
        Some(now + HEALTH_AT_RISK_BLOCKED_DAYS * DAY_MS),
        4,
        2,
        1,
        now,
    );
    assert_eq!(h_blocked_in.health, "at_risk");
    let h_blocked_out = compute_milestone_health(
        "active",
        Some(now + (HEALTH_AT_RISK_BLOCKED_DAYS + 1) * DAY_MS),
        4,
        2,
        1,
        now,
    );
    assert_eq!(h_blocked_out.health, "on_track");

    // Boundary: remaining_ratio == 0.5 -> on_track; > 0.5 at LOW_PROGRESS_DAYS -> at_risk
    assert_eq!(HEALTH_AT_RISK_REMAINING_RATIO, 0.5);
    let h_half = compute_milestone_health(
        "active",
        Some(now + HEALTH_AT_RISK_LOW_PROGRESS_DAYS * DAY_MS),
        10,
        5,
        0,
        now,
    );
    assert_eq!(h_half.health, "on_track");
    let h_over_half = compute_milestone_health(
        "active",
        Some(now + HEALTH_AT_RISK_LOW_PROGRESS_DAYS * DAY_MS),
        10,
        4,
        0,
        now,
    );
    assert_eq!(h_over_half.health, "at_risk");
    assert!(h_over_half
        .health_reasons
        .contains(&"마감 3일 남음 · 잔여 60%".to_string()));
}
