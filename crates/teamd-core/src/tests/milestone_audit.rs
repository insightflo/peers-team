use super::*;
use rusqlite::params;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const BASE_DUE: i64 = 1_766_880_000_000; // 2025-12-28T00:00:00Z

fn setup_audit_project(conn: &Connection, project_id: &str) {
    create_project(
        conn,
        &json!({
            "project_id": project_id,
            "name": project_id,
            "repo": format!("acme/{project_id}"),
        }),
    )
    .expect("create project");
}

fn find_ms<'a>(list: &'a [Value], id: &str) -> &'a Value {
    list.iter()
        .find(|m| m["milestone_id"] == id)
        .expect("milestone present")
}

#[test]
fn pushing_due_date_twice_records_two_oldest_first_changes_and_preserves_first_due_at() {
    let conn = setup_empty();
    let pid = "ms-audit-twice";
    setup_audit_project(&conn, pid);

    let due1 = BASE_DUE;
    let due2 = BASE_DUE + 3 * DAY_MS;
    let due3 = BASE_DUE + 8 * DAY_MS;

    let created = create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "M-TWICE",
            "title": "Release",
            "start_at": due1 - 10 * DAY_MS,
            "due_at": due1,
            "status": "active",
        }),
    )
    .expect("create milestone");
    assert_eq!(created["due_changes"], json!([]));
    assert!(created["first_due_at"].is_null());

    update_milestone(
        &conn,
        "M-TWICE",
        &json!({ "due_at": due2, "actor": "owner" }),
    )
    .expect("first push");
    let after_second = update_milestone(
        &conn,
        "M-TWICE",
        &json!({ "due_at": due3, "actor": "pm" }),
    )
    .expect("second push");

    let changes = after_second["due_changes"].as_array().expect("due_changes array");
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["field"], "due_at");
    assert_eq!(changes[0]["old_value"], due1.to_string());
    assert_eq!(changes[0]["new_value"], due2.to_string());
    assert_eq!(changes[0]["actor"], "owner");
    assert!(changes[0]["at"].as_i64().unwrap_or(0) > 0);

    assert_eq!(changes[1]["field"], "due_at");
    assert_eq!(changes[1]["old_value"], due2.to_string());
    assert_eq!(changes[1]["new_value"], due3.to_string());
    assert_eq!(changes[1]["actor"], "pm");
    assert!(changes[1]["at"].as_i64().unwrap_or(0) >= changes[0]["at"].as_i64().unwrap_or(0));

    assert_eq!(after_second["first_due_at"], due1.to_string());

    // Overview and WBS expose the same fields.
    let listed = list_milestones(&conn, Some(pid)).expect("list_milestones");
    assert_eq!(find_ms(&listed, "M-TWICE")["due_changes"], after_second["due_changes"]);
    assert_eq!(find_ms(&listed, "M-TWICE")["first_due_at"], due1.to_string());

    let ov = get_overview(&conn, Some(pid), None).expect("get_overview");
    let ov_ms = ov["milestones"].as_array().expect("overview milestones");
    assert_eq!(find_ms(ov_ms, "M-TWICE")["due_changes"], after_second["due_changes"]);
    assert_eq!(find_ms(ov_ms, "M-TWICE")["first_due_at"], due1.to_string());

    let wbs = get_wbs(&conn, Some(pid)).expect("get_wbs");
    let wbs_ms = wbs["milestones"].as_array().expect("wbs milestones");
    assert_eq!(find_ms(wbs_ms, "M-TWICE")["due_changes"], after_second["due_changes"]);
    assert_eq!(find_ms(wbs_ms, "M-TWICE")["first_due_at"], due1.to_string());
}

#[test]
fn updating_with_same_due_date_does_not_add_audit_row() {
    let conn = setup_empty();
    let pid = "ms-audit-noop";
    setup_audit_project(&conn, pid);

    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "M-NOOP",
            "title": "Noop",
            "due_at": BASE_DUE,
            "status": "planned",
        }),
    )
    .expect("create milestone");

    let updated = update_milestone(
        &conn,
        "M-NOOP",
        &json!({
            "title": "Noop Renamed",
            "due_at": BASE_DUE,
            "status": "planned",
            "start_at": Value::Null,
        }),
    )
    .expect("noop update");

    assert_eq!(updated["due_changes"], json!([]));
    assert!(updated["first_due_at"].is_null());

    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM milestone_audit WHERE milestone_id = ?1",
            params!["M-NOOP"],
            |r| r.get(0),
        )
        .expect("count audit rows");
    assert_eq!(count, 0);
}

#[test]
fn start_at_and_status_changes_log_without_polluting_due_changes() {
    let conn = setup_empty();
    let pid = "ms-audit-other-fields";
    setup_audit_project(&conn, pid);

    let start1 = BASE_DUE - 10 * DAY_MS;
    let start2 = BASE_DUE - 5 * DAY_MS;
    create_milestone(
        &conn,
        &json!({
            "project_id": pid,
            "milestone_id": "M-FIELDS",
            "title": "Fields",
            "start_at": start1,
            "due_at": BASE_DUE,
            "status": "planned",
        }),
    )
    .expect("create milestone");

    let updated = update_milestone(
        &conn,
        "M-FIELDS",
        &json!({ "start_at": start2, "status": "active" }),
    )
    .expect("update start_at and status");

    assert_eq!(updated["due_changes"], json!([]));
    assert!(updated["first_due_at"].is_null());

    let mut stmt = conn
        .prepare(
            "SELECT field, old_value, new_value, actor FROM milestone_audit WHERE milestone_id = ?1 ORDER BY id ASC",
        )
        .expect("prepare");
    let rows: Vec<(String, Option<String>, Option<String>, String)> = stmt
        .query_map(params!["M-FIELDS"], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .expect("query")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect");

    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0],
        ("status".to_string(), Some("planned".to_string()), Some("active".to_string()), "human".to_string())
    );
    assert_eq!(
        rows[1],
        ("start_at".to_string(), Some(start1.to_string()), Some(start2.to_string()), "human".to_string())
    );
}

#[test]
fn legacy_v024_db_without_milestone_audit_returns_empty_due_changes_and_null_first_due_at() {
    let conn = connect(Path::new(":memory:")).expect("connect");
    // Simulate a v0.2.4 database created before milestone_audit existed.
    conn.execute_batch(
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
           project_id TEXT NOT NULL REFERENCES projects(project_id),
           title TEXT NOT NULL,
           goal_criteria TEXT NOT NULL,
           due_at INTEGER,
           status TEXT NOT NULL DEFAULT 'planned',
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         INSERT INTO projects (project_id, repo, created_at) VALUES ('legacy-p', 'acme/legacy', 1);
         INSERT INTO milestones (milestone_id, project_id, title, goal_criteria, due_at, status, created_at, updated_at)
         VALUES ('M-OLD', 'legacy-p', 'Old Goal', '', 1766880000000, 'active', 1, 1);",
    )
    .expect("seed v0.2.4 schema");

    init_db(&conn).expect("upgrade via init_db");

    let list = list_milestones(&conn, Some("legacy-p")).expect("list legacy milestones");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["due_changes"], json!([]));
    assert!(list[0]["first_due_at"].is_null());

    // Subsequent due_at update starts recording history cleanly.
    let new_due = BASE_DUE + 5 * DAY_MS;
    let updated = update_milestone(&conn, "M-OLD", &json!({ "due_at": new_due }))
        .expect("update legacy milestone");
    let changes = updated["due_changes"].as_array().expect("due_changes");
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["old_value"], BASE_DUE.to_string());
    assert_eq!(changes[0]["new_value"], new_due.to_string());
    assert_eq!(updated["first_due_at"], BASE_DUE.to_string());
}
