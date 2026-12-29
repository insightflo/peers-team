use super::*;

fn setup_progress_project(conn: &Connection, project_id: &str) {
    create_project(
        conn,
        &json!({
            "project_id": project_id,
            "name": project_id,
            "repo": format!("acme/{project_id}"),
        }),
    )
    .expect("create project");
    for area_id in ["area-a", "area-b"] {
        create_area(
            conn,
            &json!({
                "project_id": project_id,
                "area_id": format!("{project_id}-{area_id}"),
                "name": area_id,
                "scope_globs": [format!("{area_id}/**")],
                "branch": format!("area/{area_id}"),
            }),
        )
        .expect("create area");
        approve_area(conn, &format!("{project_id}-{area_id}"), "human").expect("approve area");
    }
    create_milestone(
        conn,
        &json!({
            "project_id": project_id,
            "milestone_id": format!("{project_id}-m1"),
            "title": "M1",
        }),
    )
    .expect("create milestone");
}

fn add_task(
    conn: &Connection,
    project_id: &str,
    area_suffix: &str,
    milestone_id: Option<&str>,
    task_id: &str,
    status: &str,
) {
    create_task(
        conn,
        &json!({
            "project_id": project_id,
            "area_id": format!("{project_id}-{area_suffix}"),
            "milestone_id": milestone_id,
            "task_id": task_id,
            "title": task_id,
            "status": status,
        }),
    )
    .expect("create task");
}

#[test]
fn repro_a_human_closed_and_cancelled_is_1_of_1_100_pct() {
    let conn = setup_empty();
    let pid = "repro-a";
    let mid = "repro-a-m1";
    setup_progress_project(&conn, pid);

    add_task(&conn, pid, "area-a", Some(mid), "T-HC", "human_closed");
    add_task(&conn, pid, "area-b", Some(mid), "T-CAN", "cancelled");

    // Milestone counts and area breakdown
    let ms = list_milestones(&conn, Some(pid)).expect("list_milestones");
    assert_eq!(ms.len(), 1);
    assert_eq!(ms[0]["done_count"], 1);
    assert_eq!(ms[0]["total_count"], 1);
    assert_eq!(ms[0]["pct"], 100);
    let area_progress = ms[0]["area_progress"].as_array().expect("area_progress");
    assert_eq!(area_progress.len(), 1);
    assert_eq!(area_progress[0]["area_name"], "area-a");
    assert_eq!(area_progress[0]["done"], 1);
    assert_eq!(area_progress[0]["total"], 1);

    // Project summary
    let proj = get_project(&conn, pid).expect("get_project").expect("exists");
    assert_eq!(proj["summary"]["task_done"], 1);
    assert_eq!(proj["summary"]["task_total"], 1);
    assert_eq!(proj["summary"]["pct"], 100);

    // Overview KPI (both project-wide and milestone-filtered)
    let ov = get_overview(&conn, Some(pid), None).expect("get_overview");
    assert_eq!(ov["kpi"]["done_tasks"], 1);
    assert_eq!(ov["kpi"]["total_tasks"], 1);
    assert_eq!(ov["kpi"]["done"], 1);
    assert_eq!(ov["kpi"]["total"], 1);
    assert_eq!(ov["kpi"]["pct"], 100);
    assert_eq!(ov["task_counts_by_status"]["human_closed"], 1);
    assert_eq!(ov["task_counts_by_status"]["cancelled"], 1);
    assert_eq!(ov["milestones"][0]["done_count"], 1);
    assert_eq!(ov["milestones"][0]["total_count"], 1);
    assert_eq!(ov["milestones"][0]["pct"], 100);

    // Areas task_counts match milestone area_progress
    let areas = list_areas(&conn, Some(pid)).expect("list_areas");
    let area_a = areas.iter().find(|a| a["name"] == "area-a").expect("area-a");
    let area_b = areas.iter().find(|a| a["name"] == "area-b").expect("area-b");
    assert_eq!(area_a["task_counts"]["done"], 1);
    assert_eq!(area_a["task_counts"]["total"], 1);
    assert_eq!(area_b["task_counts"]["done"], 0);
    assert_eq!(area_b["task_counts"]["total"], 0);
}

#[test]
fn repro_b_mixed_statuses_is_4_of_5_80_pct() {
    let conn = setup_empty();
    let pid = "repro-b";
    let mid = "repro-b-m1";
    setup_progress_project(&conn, pid);

    add_task(&conn, pid, "area-a", Some(mid), "T-D1", "done");
    add_task(&conn, pid, "area-a", Some(mid), "T-D2", "done");
    add_task(&conn, pid, "area-a", Some(mid), "T-HC", "human_closed");
    add_task(&conn, pid, "area-b", Some(mid), "T-D3", "done");
    add_task(&conn, pid, "area-b", Some(mid), "T-VER", "verified");
    add_task(&conn, pid, "area-b", Some(mid), "T-CAN", "cancelled");

    let ms = list_milestones(&conn, Some(pid)).expect("list_milestones");
    assert_eq!(ms[0]["done_count"], 4);
    assert_eq!(ms[0]["total_count"], 5);
    assert_eq!(ms[0]["verified_count"], 1);
    assert_eq!(ms[0]["pct"], 80);

    let area_progress = ms[0]["area_progress"].as_array().expect("area_progress");
    let ap_a = area_progress.iter().find(|a| a["area_name"] == "area-a").expect("area-a");
    let ap_b = area_progress.iter().find(|a| a["area_name"] == "area-b").expect("area-b");
    assert_eq!((ap_a["done"].as_i64(), ap_a["total"].as_i64()), (Some(3), Some(3)));
    assert_eq!((ap_b["done"].as_i64(), ap_b["total"].as_i64()), (Some(1), Some(2)));

    let proj = get_project(&conn, pid).expect("get_project").expect("exists");
    assert_eq!(proj["summary"]["task_done"], 4);
    assert_eq!(proj["summary"]["task_total"], 5);
    assert_eq!(proj["summary"]["pct"], 80);

    let ov = get_overview(&conn, Some(pid), Some(mid)).expect("get_overview");
    assert_eq!(ov["kpi"]["done_tasks"], 4);
    assert_eq!(ov["kpi"]["total_tasks"], 5);
    assert_eq!(ov["kpi"]["verified_tasks"], 1);
    assert_eq!(ov["kpi"]["pct"], 80);
    assert_eq!(ov["task_counts_by_status"]["cancelled"], 1);

    let areas = list_areas(&conn, Some(pid)).expect("list_areas");
    let area_a = areas.iter().find(|a| a["name"] == "area-a").expect("area-a");
    let area_b = areas.iter().find(|a| a["name"] == "area-b").expect("area-b");
    assert_eq!((area_a["task_counts"]["done"].as_i64(), area_a["task_counts"]["total"].as_i64()), (Some(3), Some(3)));
    assert_eq!((area_b["task_counts"]["done"].as_i64(), area_b["task_counts"]["total"].as_i64()), (Some(1), Some(2)));
}

#[test]
fn unapproved_proposals_and_zero_task_milestones_are_consistent() {
    let conn = setup_empty();
    let pid = "prop-zero";
    let mid = "prop-zero-m1";
    let mid_empty = "prop-zero-m-empty";
    setup_progress_project(&conn, pid);
    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": mid_empty,
            "title": "Empty",
        }),
    )
    .expect("create empty milestone");

    // Seed a zero-task milestone and a milestone with 1 done, 1 unapproved queued proposal,
    // 1 unapproved done proposal (must NOT inflate numerator or denominator), and 1 approved queued proposal.
    add_task(&conn, pid, "area-a", Some(mid), "T-DONE", "done");
    add_task(&conn, pid, "area-a", Some(mid), "T-PROP-Q", "queued");
    add_task(&conn, pid, "area-a", Some(mid), "T-PROP-D", "done");
    add_task(&conn, pid, "area-b", Some(mid), "T-PROP-APP", "queued");
    add_task(&conn, pid, "area-b", Some(mid), "T-PROP-EMPTY-ID", "queued");

    conn.execute(
        "UPDATE tasks SET proposed_by_person_id = 'person-guest', approved_at = NULL
         WHERE task_id IN ('T-PROP-Q', 'T-PROP-D')",
        [],
    )
    .expect("mark unapproved proposals");
    conn.execute(
        "UPDATE tasks SET proposed_by_person_id = 'person-guest', approved_at = 123456
         WHERE task_id = 'T-PROP-APP'",
        [],
    )
    .expect("mark approved proposal");
    conn.execute(
        "UPDATE tasks SET proposed_by_person_id = '', approved_at = NULL
         WHERE task_id = 'T-PROP-EMPTY-ID'",
        [],
    )
    .expect("mark empty proposer id");

    // Countable: T-DONE (done), T-PROP-APP (queued), T-PROP-EMPTY-ID (queued) => 1 / 3 = 33%
    let ms = list_milestones(&conn, Some(pid)).expect("list_milestones");
    let m1 = ms.iter().find(|m| m["milestone_id"] == mid).expect("m1");
    let m_empty = ms.iter().find(|m| m["milestone_id"] == mid_empty).expect("m_empty");

    assert_eq!(m1["done_count"], 1);
    assert_eq!(m1["total_count"], 3);
    assert_eq!(m1["queued_count"], 2);
    assert_eq!(m1["pct"], 33);

    let ap = m1["area_progress"].as_array().expect("area_progress");
    let ap_a = ap.iter().find(|a| a["area_name"] == "area-a").expect("area-a");
    let ap_b = ap.iter().find(|a| a["area_name"] == "area-b").expect("area-b");
    assert_eq!((ap_a["done"].as_i64(), ap_a["total"].as_i64()), (Some(1), Some(1)));
    assert_eq!((ap_b["done"].as_i64(), ap_b["total"].as_i64()), (Some(0), Some(2)));

    // Zero-task milestone stays 0/0 at 0% (distinguishable from complete)
    assert_eq!(m_empty["done_count"], 0);
    assert_eq!(m_empty["total_count"], 0);
    assert_eq!(m_empty["pct"], 0);
    assert_eq!(m_empty["area_progress"], json!([]));

    let proj = get_project(&conn, pid).expect("get_project").expect("exists");
    assert_eq!(proj["summary"]["task_done"], 1);
    assert_eq!(proj["summary"]["task_total"], 3);
    assert_eq!(proj["summary"]["task_queued"], 2);
    assert_eq!(proj["summary"]["pct"], 33);

    let ov = get_overview(&conn, Some(pid), None).expect("get_overview");
    assert_eq!(ov["kpi"]["done_tasks"], 1);
    assert_eq!(ov["kpi"]["total_tasks"], 3);
    assert_eq!(ov["kpi"]["pct"], 33);

    let areas = list_areas(&conn, Some(pid)).expect("list_areas");
    let area_a = areas.iter().find(|a| a["name"] == "area-a").expect("area-a");
    let area_b = areas.iter().find(|a| a["name"] == "area-b").expect("area-b");
    assert_eq!((area_a["task_counts"]["done"].as_i64(), area_a["task_counts"]["total"].as_i64()), (Some(1), Some(1)));
    assert_eq!((area_b["task_counts"]["done"].as_i64(), area_b["task_counts"]["total"].as_i64()), (Some(0), Some(2)));
}
