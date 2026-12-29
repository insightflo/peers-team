use super::*;
use crate::db::{compute_device_presence, now_ms, PRESENCE_ONLINE_MS, PRESENCE_SLOW_MS};

const MIN_MS: i64 = 60 * 1000;

fn setup_presence_project(conn: &Connection, project_id: &str) {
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

fn add_device_with_member(
    conn: &Connection,
    host_id: &str,
    peer_id: &str,
    last_seen_at: Option<i64>,
) {
    create_device(
        conn,
        &json!({
            "host_id": host_id,
            "display_name": host_id,
        }),
    )
    .expect("create device");
    conn.execute(
        "UPDATE devices SET last_seen_at = ?1 WHERE host_id = ?2",
        rusqlite::params![last_seen_at, host_id],
    )
    .expect("set last_seen_at");
    conn.execute(
        "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
         VALUES (?1, ?2, ?1, ?1, 'coder', '[]', 2, 1, ?3)",
        rusqlite::params![peer_id, host_id, now_ms()],
    )
    .expect("insert member");
}

fn find_device<'a>(devices: &'a [Value], host_id: &str) -> &'a Value {
    devices
        .iter()
        .find(|d| d["host_id"] == host_id)
        .expect("device present")
}

#[test]
fn repro_927013d_five_devices_one_silent_50m_and_recovery_on_signal() {
    let conn = setup_empty();
    let pid = "presence-repro";
    let now = now_ms();
    setup_presence_project(&conn, pid);

    for i in 1..=4 {
        add_device_with_member(&conn, &format!("dev-{i}"), &format!("peer-{i}"), Some(now - 30_000));
    }
    let silent_at = now - 50 * MIN_MS;
    add_device_with_member(&conn, "dev-5", "peer-5", Some(silent_at));

    create_task(
        &conn,
        &json!({
            "project_id": pid,
            "area_id": format!("{pid}-area"),
            "task_id": "T-SILENT",
            "title": "silent task with lease left",
            "status": "running",
            "assignee_id": "peer-5",
        }),
    )
    .expect("create silent task");
    conn.execute(
        "UPDATE tasks
         SET last_heartbeat = ?1, updated_at = ?1, lease_until = ?2
         WHERE task_id = 'T-SILENT'",
        rusqlite::params![silent_at, now + 10 * MIN_MS],
    )
    .expect("set stale heartbeat with remaining lease");

    // Device list reflects derived presence without mutating devices.status
    let devices = list_devices(&conn).expect("list_devices");
    let dev5 = find_device(&devices, "dev-5");
    assert_eq!(dev5["status"], "active");
    assert_eq!(dev5["presence"], "silent");
    assert_eq!(dev5["silent_minutes"], 50);
    assert!(dev5["age_ms"].as_i64().unwrap() >= 50 * MIN_MS);
    let m5 = &dev5["members"].as_array().unwrap()[0];
    assert_eq!(m5["active_tasks"], 1);
    assert_eq!(m5["quiet_tasks"], 1);

    let dev1 = find_device(&devices, "dev-1");
    assert_eq!(dev1["presence"], "online");
    assert!(dev1["silent_minutes"].is_null());
    assert_eq!(dev1["members"][0]["quiet_tasks"], 0);

    // Task flags mark silent device task as quiet/maybe_stuck
    let task = get_task(&conn, "T-SILENT").expect("get_task").expect("exists");
    assert_eq!(task["device_presence"], "silent");
    assert_eq!(task["device_silent"], true);
    assert_eq!(task["device_silent_minutes"], 50);
    assert_eq!(task["maybe_stuck"], true);
    assert_eq!(task["stuck_reason"], "50분째 신호 없음");

    // Overview counts: 4/5 online, 1 silent, task moved out of live working into stuck_tasks
    let ov = get_overview(&conn, Some(pid), None).expect("get_overview");
    assert_eq!(ov["kpi"]["online_devices"], 4);
    assert_eq!(ov["kpi"]["slow_devices"], 0);
    assert_eq!(ov["kpi"]["silent_devices"], 1);
    assert_eq!(ov["kpi"]["never_devices"], 0);
    assert_eq!(ov["kpi"]["total_devices"], 5);
    assert_eq!(ov["kpi"]["active_tasks"], 1);
    assert_eq!(ov["kpi"]["live_working_tasks"], 0);
    assert_eq!(ov["kpi"]["stuck_tasks"], 1);
    assert_eq!(ov["kpi"]["quiet_tasks"], 1);
    assert_eq!(ov["counts"]["stuck_tasks"], 1);
    assert_eq!(ov["counts"]["quiet_tasks"], 1);

    let stuck = ov["stuck_tasks"].as_array().expect("stuck_tasks array");
    assert_eq!(stuck.len(), 1);
    assert_eq!(stuck[0]["task_id"], "T-SILENT");
    assert_eq!(stuck[0]["device_silent"], true);
    assert_eq!(stuck[0]["device_silent_minutes"], 50);
    assert_eq!(stuck[0]["maybe_stuck"], true);
    assert_eq!(stuck[0]["stuck_reason"], "50분째 신호 없음");

    let proj_summary = &ov["projects"][0]["summary"];
    assert_eq!(proj_summary["task_live_working"], 0);
    assert_eq!(proj_summary["task_stale_active"], 1);
    assert_eq!(proj_summary["task_quiet_device"], 1);

    // Signal arrives on dev-5 -> immediately online 5/5, silent 0, task live again
    let fresh = now_ms();
    conn.execute(
        "UPDATE devices SET last_seen_at = ?1 WHERE host_id = 'dev-5'",
        [fresh],
    )
    .expect("refresh dev-5 signal");

    let ov_after = get_overview(&conn, Some(pid), None).expect("get_overview after signal");
    assert_eq!(ov_after["kpi"]["online_devices"], 5);
    assert_eq!(ov_after["kpi"]["silent_devices"], 0);
    assert_eq!(ov_after["kpi"]["total_devices"], 5);
    assert_eq!(ov_after["kpi"]["live_working_tasks"], 1);
    assert_eq!(ov_after["kpi"]["stuck_tasks"], 0);
    assert_eq!(ov_after["kpi"]["quiet_tasks"], 0);
    assert_eq!(ov_after["stuck_tasks"].as_array().unwrap().len(), 0);
    assert_eq!(ov_after["projects"][0]["summary"]["task_live_working"], 1);
    assert_eq!(ov_after["projects"][0]["summary"]["task_quiet_device"], 0);

    let task_after = get_task(&conn, "T-SILENT").expect("get_task").expect("exists");
    assert_eq!(task_after["device_presence"], "online");
    assert_eq!(task_after["device_silent"], false);
    assert!(task_after["device_silent_minutes"].is_null());
    assert_eq!(task_after["maybe_stuck"], false);
    assert!(task_after["stuck_reason"].is_null());
}

#[test]
fn revoked_devices_are_excluded_from_all_counts() {
    let conn = setup_empty();
    let now = now_ms();

    add_device_with_member(&conn, "dev-online", "p-online", Some(now - 10_000));
    add_device_with_member(&conn, "dev-slow", "p-slow", Some(now - 5 * MIN_MS));
    add_device_with_member(&conn, "dev-silent", "p-silent", Some(now - 25 * MIN_MS));
    add_device_with_member(&conn, "dev-never", "p-never", None);

    for (host, seen) in [
        ("rev-online", Some(now)),
        ("rev-slow", Some(now - 5 * MIN_MS)),
        ("rev-silent", Some(now - 30 * MIN_MS)),
        ("rev-never", None),
    ] {
        add_device_with_member(&conn, host, &format!("p-{host}"), seen);
        conn.execute(
            "UPDATE devices SET status = 'revoked' WHERE host_id = ?1",
            [host],
        )
        .expect("revoke device");
    }

    let devices = list_devices(&conn).expect("list_devices");
    assert_eq!(find_device(&devices, "rev-online")["presence"], "revoked");
    assert!(find_device(&devices, "rev-online")["age_ms"].is_null());
    assert!(find_device(&devices, "rev-online")["silent_minutes"].is_null());
    assert_eq!(find_device(&devices, "dev-slow")["presence"], "slow");
    assert_eq!(find_device(&devices, "dev-silent")["presence"], "silent");
    assert_eq!(find_device(&devices, "dev-never")["presence"], "never");

    let ov = get_overview(&conn, None, None).expect("get_overview");
    assert_eq!(ov["kpi"]["total_devices"], 4);
    assert_eq!(ov["kpi"]["online_devices"], 1);
    assert_eq!(ov["kpi"]["slow_devices"], 1);
    assert_eq!(ov["kpi"]["silent_devices"], 1);
    assert_eq!(ov["kpi"]["never_devices"], 1);
}

#[test]
fn never_and_slow_classifications_and_non_active_task_exclusion() {
    let conn = setup_empty();
    let pid = "presence-states";
    let now = now_ms();
    setup_presence_project(&conn, pid);

    add_device_with_member(&conn, "dev-null", "p-null", None);
    add_device_with_member(&conn, "dev-zero", "p-zero", Some(0));
    add_device_with_member(&conn, "dev-neg", "p-neg", Some(-5000));
    add_device_with_member(&conn, "dev-slow", "p-slow", Some(now - 5 * MIN_MS));
    add_device_with_member(&conn, "dev-silent", "p-silent", Some(now - 20 * MIN_MS));

    create_task(
        &conn,
        &json!({
            "project_id": pid,
            "area_id": format!("{pid}-area"),
            "task_id": "T-NEVER",
            "title": "never seen device task",
            "status": "running",
            "assignee_id": "p-null",
        }),
    )
    .expect("create never task");
    create_task(
        &conn,
        &json!({
            "project_id": pid,
            "area_id": format!("{pid}-area"),
            "task_id": "T-SLOW",
            "title": "slow device task",
            "status": "running",
            "assignee_id": "p-slow",
        }),
    )
    .expect("create slow task");
    create_task(
        &conn,
        &json!({
            "project_id": pid,
            "area_id": format!("{pid}-area"),
            "task_id": "T-DONE-SILENT",
            "title": "done task on silent device",
            "status": "done",
            "assignee_id": "p-silent",
        }),
    )
    .expect("create done task");

    let devices = list_devices(&conn).expect("list_devices");
    for h in ["dev-null", "dev-zero", "dev-neg"] {
        let d = find_device(&devices, h);
        assert_eq!(d["presence"], "never");
        assert!(d["age_ms"].is_null());
        assert!(d["silent_minutes"].is_null());
    }
    let d_slow = find_device(&devices, "dev-slow");
    assert_eq!(d_slow["presence"], "slow");
    assert!(d_slow["silent_minutes"].is_null());
    assert!(d_slow["age_ms"].as_i64().unwrap() > PRESENCE_ONLINE_MS);
    assert!(d_slow["age_ms"].as_i64().unwrap() <= PRESENCE_SLOW_MS);

    let t_never = get_task(&conn, "T-NEVER").expect("get_task").expect("exists");
    assert_eq!(t_never["device_presence"], "never");
    assert_eq!(t_never["device_silent"], false);
    assert!(t_never["device_silent_minutes"].is_null());
    assert_eq!(t_never["maybe_stuck"], false);
    assert!(t_never["stuck_reason"].is_null());

    let t_slow = get_task(&conn, "T-SLOW").expect("get_task").expect("exists");
    assert_eq!(t_slow["device_presence"], "slow");
    assert_eq!(t_slow["device_silent"], false);
    assert_eq!(t_slow["maybe_stuck"], false);

    let t_done = get_task(&conn, "T-DONE-SILENT").expect("get_task").expect("exists");
    assert_eq!(t_done["device_presence"], "silent");
    assert_eq!(t_done["device_silent"], false);
    assert_eq!(t_done["maybe_stuck"], false);
    assert!(t_done["stuck_reason"].is_null());

    let ov = get_overview(&conn, Some(pid), None).expect("get_overview");
    assert_eq!(ov["kpi"]["total_devices"], 5);
    assert_eq!(ov["kpi"]["online_devices"], 0);
    assert_eq!(ov["kpi"]["slow_devices"], 1);
    assert_eq!(ov["kpi"]["silent_devices"], 1);
    assert_eq!(ov["kpi"]["never_devices"], 3);
    assert_eq!(ov["kpi"]["live_working_tasks"], 2);
    assert_eq!(ov["kpi"]["stuck_tasks"], 0);
    assert_eq!(ov["kpi"]["quiet_tasks"], 0);
    assert!(ov["stuck_tasks"].as_array().unwrap().is_empty());
}

#[test]
fn verifying_task_on_silent_device_is_not_flagged_maybe_stuck() {
    let conn = setup_empty();
    let pid = "presence-verifying";
    let now = now_ms();
    setup_presence_project(&conn, pid);

    let silent_at = now - 30 * MIN_MS;
    add_device_with_member(&conn, "dev-silent", "p-silent", Some(silent_at));

    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-VER",
            "title": "MS Verifying",
            "status": "active",
        }),
    )
    .expect("create milestone");

    for (tid, status) in [
        ("T-DISP", "dispatched"),
        ("T-ACC", "accepted"),
        ("T-RUN", "running"),
        ("T-VER", "verifying"),
    ] {
        create_task(
            &conn,
            &json!({
                "project_id": pid,
                "area_id": format!("{pid}-area"),
                "milestone_id": "MS-VER",
                "task_id": tid,
                "title": tid,
                "status": status,
                "assignee_id": "p-silent",
            }),
        )
        .expect("create task");
    }

    for tid in ["T-DISP", "T-ACC", "T-RUN"] {
        let t = get_task(&conn, tid).expect("get_task").expect("exists");
        assert_eq!(t["device_presence"], "silent");
        assert_eq!(t["device_silent"], true, "{tid} should be device_silent");
        assert_eq!(t["maybe_stuck"], true, "{tid} should be maybe_stuck");
        assert_eq!(t["stuck_reason"], "30분째 신호 없음");
    }

    let t_ver = get_task(&conn, "T-VER").expect("get_task").expect("exists");
    assert_eq!(t_ver["device_presence"], "silent");
    assert_eq!(t_ver["device_silent"], false);
    assert!(t_ver["device_silent_minutes"].is_null());
    assert_eq!(t_ver["maybe_stuck"], false);
    assert!(t_ver["stuck_reason"].is_null());

    // Member active_tasks keeps all 4, while quiet_tasks excludes verifying
    let devices = list_devices(&conn).expect("list_devices");
    let m = &find_device(&devices, "dev-silent")["members"][0];
    assert_eq!(m["active_tasks"], 4);
    assert_eq!(m["quiet_tasks"], 3);

    let ov = get_overview(&conn, Some(pid), None).expect("get_overview");
    assert_eq!(ov["kpi"]["active_tasks"], 4);
    assert_eq!(ov["kpi"]["live_working_tasks"], 1);
    assert_eq!(ov["kpi"]["stuck_tasks"], 3);
    assert_eq!(ov["kpi"]["quiet_tasks"], 3);
    assert_eq!(ov["counts"]["stuck_tasks"], 3);
    assert_eq!(ov["counts"]["quiet_tasks"], 3);
    assert_eq!(ov["projects"][0]["summary"]["task_running"], 4);
    assert_eq!(ov["projects"][0]["summary"]["task_quiet_device"], 3);
    assert_eq!(ov["projects"][0]["summary"]["task_live_working"], 1);
    assert_eq!(ov["projects"][0]["summary"]["task_live_verifying"], 1);

    let stuck_ids: Vec<&str> = ov["stuck_tasks"]
        .as_array()
        .expect("stuck_tasks array")
        .iter()
        .filter_map(|t| t["task_id"].as_str())
        .collect();
    assert!(!stuck_ids.contains(&"T-VER"));
    assert_eq!(stuck_ids.len(), 3);

    let ms = list_milestones(&conn, Some(pid)).expect("list_milestones");
    assert_eq!(ms[0]["running_count"], 4);
}

#[test]
fn silent_device_with_two_active_tasks_keeps_status_only_active_counts() {
    let conn = setup_empty();
    let pid = "presence-status-counts";
    let now = now_ms();
    setup_presence_project(&conn, pid);

    add_device_with_member(&conn, "dev-on", "p-on", Some(now - 10_000));
    add_device_with_member(&conn, "dev-sil", "p-sil", Some(now - 25 * MIN_MS));

    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "MS-CNT",
            "title": "MS Counts",
            "status": "active",
        }),
    )
    .expect("create milestone");

    for (tid, status, assignee) in [
        ("T-ON-1", "running", "p-on"),
        ("T-ON-2", "running", "p-on"),
        ("T-SIL-1", "running", "p-sil"),
        ("T-SIL-2", "dispatched", "p-sil"),
    ] {
        create_task(
            &conn,
            &json!({
                "project_id": pid,
                "area_id": format!("{pid}-area"),
                "milestone_id": "MS-CNT",
                "task_id": tid,
                "title": tid,
                "status": status,
                "assignee_id": assignee,
            }),
        )
        .expect("create task");
    }

    let ov = get_overview(&conn, Some(pid), None).expect("get_overview");
    assert_eq!(ov["kpi"]["active_tasks"], 4);
    assert_eq!(ov["kpi"]["live_working_tasks"], 2);
    assert_eq!(ov["kpi"]["stuck_tasks"], 2);
    assert_eq!(ov["kpi"]["quiet_tasks"], 2);
    assert_eq!(ov["projects"][0]["summary"]["task_running"], 4);
    assert_eq!(ov["projects"][0]["summary"]["task_live_working"], 2);
    assert_eq!(ov["projects"][0]["summary"]["task_quiet_device"], 2);

    let ms = list_milestones(&conn, Some(pid)).expect("list_milestones");
    assert_eq!(ms[0]["running_count"], 4);

    let devices = list_devices(&conn).expect("list_devices");
    assert!(find_device(&devices, "dev-on")["silent_minutes"].is_null());
    assert_eq!(find_device(&devices, "dev-sil")["silent_minutes"], 25);
}

#[test]
fn presence_threshold_boundaries_match_constants() {
    let now = 10_000_000_000i64;
    assert_eq!(compute_device_presence("active", None, now).presence, "never");
    assert_eq!(compute_device_presence("active", Some(0), now).presence, "never");
    assert_eq!(compute_device_presence("active", Some(-1), now).presence, "never");

    // Slightly future timestamp clamps age to 0 -> online
    let future = compute_device_presence("active", Some(now + 5_000), now);
    assert_eq!(future.presence, "online");
    assert_eq!(future.age_ms, Some(0));

    // Exact 2m boundary is online; 2m + 1ms is slow
    assert_eq!(
        compute_device_presence("active", Some(now - PRESENCE_ONLINE_MS), now).presence,
        "online"
    );
    assert_eq!(
        compute_device_presence("active", Some(now - PRESENCE_ONLINE_MS - 1), now).presence,
        "slow"
    );

    // Exact 10m boundary is slow; 10m + 1ms is silent (10 minutes)
    assert_eq!(
        compute_device_presence("active", Some(now - PRESENCE_SLOW_MS), now).presence,
        "slow"
    );
    let just_silent = compute_device_presence("active", Some(now - PRESENCE_SLOW_MS - 1), now);
    assert_eq!(just_silent.presence, "silent");
    assert_eq!(just_silent.silent_minutes, Some(10));

    assert_eq!(
        compute_device_presence("revoked", Some(now), now).presence,
        "revoked"
    );
}
