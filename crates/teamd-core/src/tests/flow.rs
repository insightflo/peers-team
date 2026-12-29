use std::time::{Duration, Instant};

use super::*;

const MS_PER_DAY: i64 = 86_400_000;

/// Anchor UTC epoch ms for `2026-12-29T02:00:00Z` (11:00 KST on `2026-12-29`).
fn fixed_now_ms() -> i64 {
    // 2026-12-29 is 20816 days after 1970-01-01.
    // Verify via exact date calculation:
    days_from_civil(2026, 12, 29) * MS_PER_DAY + 2 * 3_600_000
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

fn setup_project_with_area(conn: &Connection, project_id: &str) {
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
            "name": "main",
            "scope_globs": ["src/**"],
            "branch": "area/main",
        }),
    )
    .expect("create area");
    approve_area(conn, &format!("{project_id}-area"), "human").expect("approve area");
}

fn insert_task_row(
    conn: &Connection,
    task_id: &str,
    project_id: &str,
    status: &str,
    created_at: i64,
    updated_at: i64,
    proposed_by_person_id: Option<&str>,
    approved_at: Option<i64>,
) {
    conn.execute(
        "INSERT INTO tasks (
            task_id, project_id, area_id, title, status,
            created_by, created_at, updated_at,
            proposed_by_person_id, approved_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, 'human', ?6, ?7, ?8, ?9)",
        rusqlite::params![
            task_id,
            project_id,
            format!("{project_id}-area"),
            task_id,
            status,
            created_at,
            updated_at,
            proposed_by_person_id,
            approved_at,
        ],
    )
    .expect("insert task");
}

fn insert_audit(conn: &Connection, task_id: &str, at: i64, event: &str, detail: &str) {
    conn.execute(
        "INSERT INTO task_audit (task_id, at, actor, event, detail)
         VALUES (?1, ?2, 'human', ?3, ?4)",
        rusqlite::params![task_id, at, event, detail],
    )
    .expect("insert task_audit");
}

fn day_values(flow: &Value, key: &str) -> Vec<i64> {
    flow["days"]
        .as_array()
        .expect("days array")
        .iter()
        .map(|d| d[key].as_i64().expect("numeric value"))
        .collect()
}

fn last_day(flow: &Value) -> &Value {
    flow["days"].as_array().expect("days array").last().expect("non-empty days")
}

#[test]
fn last_day_matches_overview_including_archived_and_exclusions() {
    let conn = setup_empty();
    let now = fixed_now_ms();
    setup_project_with_area(&conn, "active-proj");
    setup_project_with_area(&conn, "archived-proj");

    // Active project tasks covering every countable/non-countable category.
    insert_task_row(&conn, "T-Q", "active-proj", "queued", now - 5 * MS_PER_DAY, now - 5 * MS_PER_DAY, None, None);
    insert_task_row(&conn, "T-RUN", "active-proj", "running", now - 4 * MS_PER_DAY, now - 4 * MS_PER_DAY, None, None);
    insert_audit(&conn, "T-RUN", now - 3 * MS_PER_DAY, "transition", r#"{"from":"queued","to":"running"}"#);

    insert_task_row(&conn, "T-DONE-AUDIT", "active-proj", "done", now - 6 * MS_PER_DAY, now - 2 * MS_PER_DAY, None, None);
    insert_audit(&conn, "T-DONE-AUDIT", now - 2 * MS_PER_DAY, "transition", r#"{"from":"running","to":"done"}"#);

    // Created directly as done (no transition audit -> must reconcile!).
    insert_task_row(&conn, "T-DONE-NOAUDIT", "active-proj", "done", now - 3 * MS_PER_DAY, now - 3 * MS_PER_DAY, None, None);

    // Human-closed counts as done.
    insert_task_row(&conn, "T-HC", "active-proj", "human_closed", now - 3 * MS_PER_DAY, now - 1 * MS_PER_DAY, None, None);
    insert_audit(&conn, "T-HC", now - 1 * MS_PER_DAY, "transition", r#"{"from":"queued","to":"human_closed"}"#);

    // Cancelled is excluded from total and done.
    insert_task_row(&conn, "T-CAN", "active-proj", "cancelled", now - 4 * MS_PER_DAY, now - 1 * MS_PER_DAY, None, None);
    insert_audit(&conn, "T-CAN", now - 1 * MS_PER_DAY, "transition", r#"{"from":"queued","to":"cancelled"}"#);

    // Unapproved proposals (even if marked done) must be excluded.
    insert_task_row(&conn, "T-PROP-OPEN", "active-proj", "queued", now - 2 * MS_PER_DAY, now - 2 * MS_PER_DAY, Some("person-1"), None);
    insert_task_row(&conn, "T-PROP-DONE", "active-proj", "done", now - 2 * MS_PER_DAY, now - 2 * MS_PER_DAY, Some("person-1"), None);

    // Approved proposal counts.
    insert_task_row(&conn, "T-PROP-APP", "active-proj", "queued", now - 5 * MS_PER_DAY, now - 1 * MS_PER_DAY, Some("person-1"), Some(now - 1 * MS_PER_DAY));

    // Archived project tasks.
    insert_task_row(&conn, "T-ARCH-1", "archived-proj", "done", now - 8 * MS_PER_DAY, now - 8 * MS_PER_DAY, None, None);
    insert_task_row(&conn, "T-ARCH-2", "archived-proj", "queued", now - 8 * MS_PER_DAY, now - 8 * MS_PER_DAY, None, None);
    archive_project(&conn, "archived-proj", false).expect("archive project");

    // Global scope (excludes archived project).
    let ov_all = get_overview(&conn, None, None).expect("overview all");
    let flow_all = get_team_flow_at(&conn, None, Some(14), Some(540), None, None, now).expect("flow all");
    let last_all = last_day(&flow_all);
    assert_eq!(last_all["total"], ov_all["kpi"]["total"]);
    assert_eq!(last_all["done"], ov_all["kpi"]["done"]);
    assert_eq!(last_all["total"], 6);
    assert_eq!(last_all["done"], 3);

    // Explicit active project scope.
    let ov_active = get_overview(&conn, Some("active-proj"), None).expect("overview active");
    let flow_active = get_team_flow_at(&conn, Some("active-proj"), Some(14), Some(540), None, None, now).expect("flow active");
    let last_active = last_day(&flow_active);
    assert_eq!(last_active["total"], ov_active["kpi"]["total"]);
    assert_eq!(last_active["done"], ov_active["kpi"]["done"]);

    // Explicit archived project scope matches get_overview (includes it when explicitly passed).
    let ov_arch = get_overview(&conn, Some("archived-proj"), None).expect("overview archived");
    let flow_arch = get_team_flow_at(&conn, Some("archived-proj"), Some(14), Some(540), None, None, now).expect("flow archived");
    let last_arch = last_day(&flow_arch);
    assert_eq!(last_arch["total"], ov_arch["kpi"]["total"]);
    assert_eq!(last_arch["done"], ov_arch["kpi"]["done"]);
    assert_eq!(last_arch["total"], 2);
    assert_eq!(last_arch["done"], 1);
}

#[test]
fn reopen_and_redone_gives_1_0_1_sequence() {
    let conn = setup_empty();
    let now = fixed_now_ms();
    setup_project_with_area(&conn, "proj");

    // Task A: created 10 days ago, done 3 days ago, reopened yesterday, redone today.
    insert_task_row(&conn, "T-A", "proj", "done", now - 10 * MS_PER_DAY, now, None, None);
    insert_audit(&conn, "T-A", now - 3 * MS_PER_DAY, "transition", r#"{"from":"running","to":"done"}"#);
    insert_audit(&conn, "T-A", now - 1 * MS_PER_DAY, "transition", r#"{"from":"done","to":"running"}"#);
    insert_audit(&conn, "T-A", now - 1000, "transition", r#"{"from":"running","to":"done"}"#);

    // Nested "to" inside "changes" must be ignored.
    insert_task_row(&conn, "T-NESTED", "proj", "queued", now - 10 * MS_PER_DAY, now - 2 * MS_PER_DAY, None, None);
    insert_audit(
        &conn,
        "T-NESTED",
        now - 2 * MS_PER_DAY,
        "updated",
        r#"{"changes":{"note":{"from":"a","to":"done"}}}"#,
    );

    // Reopened and still open -> must NOT count as done on today or in last7.done.
    insert_task_row(&conn, "T-REOPENED", "proj", "queued", now - 10 * MS_PER_DAY, now - 1 * MS_PER_DAY, None, None);
    insert_audit(&conn, "T-REOPENED", now - 4 * MS_PER_DAY, "transition", r#"{"from":"running","to":"done"}"#);
    insert_audit(&conn, "T-REOPENED", now - 1 * MS_PER_DAY, "transition", r#"{"from":"done","to":"queued"}"#);

    // Escaped JSON string in top-level "to" should still parse as "done".
    insert_task_row(&conn, "T-ESC", "proj", "done", now - 10 * MS_PER_DAY, now - 2 * MS_PER_DAY, None, None);
    insert_audit(&conn, "T-ESC", now - 2 * MS_PER_DAY, "transition", r#"{"from":"running","to":"do\u006ee"}"#);

    // Isolate T-A via a separate project for the exact 1, 0, 1 assertion.
    setup_project_with_area(&conn, "reopen-only");
    insert_task_row(&conn, "T-SEQ", "reopen-only", "done", now - 10 * MS_PER_DAY, now, None, None);
    insert_audit(&conn, "T-SEQ", now - 3 * MS_PER_DAY, "transition", r#"{"from":"running","to":"done"}"#);
    insert_audit(&conn, "T-SEQ", now - 1 * MS_PER_DAY, "transition", r#"{"from":"done","to":"running"}"#);
    insert_audit(&conn, "T-SEQ", now - 1000, "transition", r#"{"from":"running","to":"done"}"#);

    let flow_seq = get_team_flow_at(&conn, Some("reopen-only"), Some(5), Some(540), None, None, now).expect("flow_seq");
    let done_seq = day_values(&flow_seq, "done");
    let total_seq = day_values(&flow_seq, "total");
    // Days: [today-4, today-3, today-2, today-1, today]
    assert_eq!(done_seq, vec![0, 1, 1, 0, 1]);
    assert_eq!(&done_seq[2..], &[1, 0, 1]);
    assert_eq!(total_seq, vec![1, 1, 1, 1, 1]);
    assert_eq!(flow_seq["last7"]["done"], 1);
    assert_eq!(flow_seq["last7"]["created"], 0);

    let flow_proj = get_team_flow_at(&conn, Some("proj"), Some(5), Some(540), None, None, now).expect("flow_proj");
    assert_eq!(last_day(&flow_proj)["total"], 4);
    assert_eq!(last_day(&flow_proj)["done"], 2); // T-A and T-ESC only
    assert_eq!(flow_proj["last7"]["done"], 2);
}

#[test]
fn cancelled_and_proposals_lifecycle() {
    let conn = setup_empty();
    let now = fixed_now_ms();
    setup_project_with_area(&conn, "proj");

    // Task created 5 days ago, done 4 days ago, cancelled 2 days ago.
    insert_task_row(&conn, "T-CAN", "proj", "cancelled", now - 5 * MS_PER_DAY, now - 2 * MS_PER_DAY, None, None);
    insert_audit(&conn, "T-CAN", now - 4 * MS_PER_DAY, "transition", r#"{"from":"queued","to":"done"}"#);
    insert_audit(&conn, "T-CAN", now - 2 * MS_PER_DAY, "transition", r#"{"from":"done","to":"cancelled"}"#);

    // Unapproved proposal (excluded across all days).
    insert_task_row(&conn, "T-PROP-UNAPP", "proj", "done", now - 5 * MS_PER_DAY, now - 4 * MS_PER_DAY, Some("person-guest"), None);

    // Approved proposal created 6 days ago, completed 5 days ago (pre-approval), approved 2 days ago.
    insert_task_row(
        &conn,
        "T-PROP-APP",
        "proj",
        "done",
        now - 6 * MS_PER_DAY,
        now - 2 * MS_PER_DAY,
        Some("person-guest"),
        Some(now - 2 * MS_PER_DAY),
    );
    insert_audit(&conn, "T-PROP-APP", now - 5 * MS_PER_DAY, "transition", r#"{"from":"queued","to":"done"}"#);

    // Ask for 6 days: [today-5, today-4, today-3, today-2, today-1, today]
    let flow = get_team_flow_at(&conn, Some("proj"), Some(6), Some(540), None, None, now).expect("flow");
    let totals = day_values(&flow, "total");
    let dones = day_values(&flow, "done");

    // today-5: T-CAN open (1, 0)
    // today-4: T-CAN done (1, 1)
    // today-3: T-CAN done (1, 1)
    // today-2: T-CAN cancelled (-1, -1), T-PROP-APP enters as done (+1, +1) => (1, 1)
    assert_eq!(totals, vec![1, 1, 1, 1, 1, 1]);
    assert_eq!(dones, vec![0, 1, 1, 1, 1, 1]);

    // Check separately with only T-CAN to prove total drops on cancel day.
    setup_project_with_area(&conn, "can-only");
    insert_task_row(&conn, "T-C", "can-only", "cancelled", now - 5 * MS_PER_DAY, now - 2 * MS_PER_DAY, None, None);
    insert_audit(&conn, "T-C", now - 4 * MS_PER_DAY, "transition", r#"{"from":"queued","to":"done"}"#);
    insert_audit(&conn, "T-C", now - 2 * MS_PER_DAY, "transition", r#"{"from":"done","to":"cancelled"}"#);
    let flow_can = get_team_flow_at(&conn, Some("can-only"), Some(6), Some(540), None, None, now).expect("flow_can");
    assert_eq!(day_values(&flow_can, "total"), vec![1, 1, 1, 0, 0, 0]);
    assert_eq!(day_values(&flow_can, "done"), vec![0, 1, 1, 0, 0, 0]);

    // Check separately with only T-PROP-APP to prove entry on approved_at day.
    setup_project_with_area(&conn, "prop-only");
    insert_task_row(
        &conn,
        "T-P",
        "prop-only",
        "done",
        now - 6 * MS_PER_DAY,
        now - 2 * MS_PER_DAY,
        Some("person-guest"),
        Some(now - 2 * MS_PER_DAY),
    );
    insert_audit(&conn, "T-P", now - 5 * MS_PER_DAY, "transition", r#"{"from":"queued","to":"done"}"#);
    let flow_prop = get_team_flow_at(&conn, Some("prop-only"), Some(6), Some(540), None, None, now).expect("flow_prop");
    assert_eq!(day_values(&flow_prop, "total"), vec![0, 0, 0, 1, 1, 1]);
    assert_eq!(day_values(&flow_prop, "done"), vec![0, 0, 0, 1, 1, 1]);
    assert_eq!(flow_prop["last7"]["created"], 1);
    assert_eq!(flow_prop["last7"]["done"], 1);
}

#[test]
fn timezone_bucket_boundary_kst_vs_utc_and_clamping() {
    let conn = setup_empty();
    // 2026-12-29T02:00:00Z (11:00 KST on 2026-12-29)
    let now = fixed_now_ms();
    setup_project_with_area(&conn, "tz-proj");

    // 2026-12-28T16:00:00Z == 2026-12-29T01:00:00+09:00
    let task_ts = days_from_civil(2026, 12, 28) * MS_PER_DAY + 16 * 3_600_000;
    insert_task_row(&conn, "T-TZ", "tz-proj", "queued", task_ts, task_ts, None, None);

    let flow_kst = get_team_flow_at(&conn, Some("tz-proj"), Some(2), Some(540), None, None, now).expect("flow kst");
    let days_kst = flow_kst["days"].as_array().unwrap();
    assert_eq!(days_kst[0]["date"], "2026-12-28");
    assert_eq!(days_kst[0]["total"], 0);
    assert_eq!(days_kst[1]["date"], "2026-12-29");
    assert_eq!(days_kst[1]["total"], 1);

    let flow_utc = get_team_flow_at(&conn, Some("tz-proj"), Some(2), Some(0), None, None, now).expect("flow utc");
    let days_utc = flow_utc["days"].as_array().unwrap();
    assert_eq!(days_utc[0]["date"], "2026-12-28");
    assert_eq!(days_utc[0]["total"], 1);
    assert_eq!(days_utc[1]["date"], "2026-12-29");
    assert_eq!(days_utc[1]["total"], 1);

    // Clamping checks.
    assert_eq!(
        get_team_flow_at(&conn, Some("tz-proj"), Some(0), None, None, None, now)
            .unwrap()["days"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        get_team_flow_at(&conn, Some("tz-proj"), Some(999), None, None, None, now)
            .unwrap()["days"]
            .as_array()
            .unwrap()
            .len(),
        90
    );
    assert_eq!(
        get_team_flow_at(&conn, Some("tz-proj"), None, None, None, None, now)
            .unwrap()["days"]
            .as_array()
            .unwrap()
            .len(),
        14
    );
    // Extreme negative tz_offset clamps to -840 (UTC-14): 2026-12-29T02:00Z -> 2026-12-28T12:00-14:00.
    let flow_min_tz = get_team_flow_at(&conn, Some("tz-proj"), Some(1), Some(-9999), None, None, now).unwrap();
    assert_eq!(flow_min_tz["days"][0]["date"], "2026-12-28");
    // Extreme positive tz_offset clamps to +840 (UTC+14): 2026-12-29T02:00Z -> 2026-12-29T16:00+14:00.
    let flow_max_tz = get_team_flow_at(&conn, Some("tz-proj"), Some(1), Some(9999), None, None, now).unwrap();
    assert_eq!(flow_max_tz["days"][0]["date"], "2026-12-29");
}

#[test]
fn scoped_member_visibility() {
    let conn = setup_empty();
    let now = fixed_now_ms();
    setup_project_with_area(&conn, "proj-a");
    setup_project_with_area(&conn, "proj-b");

    conn.execute(
        "INSERT INTO people (person_id, display_name, status, created_at)
         VALUES ('person-alice', 'Alice', 'active', ?1)",
        [now],
    )
    .expect("insert person");
    conn.execute(
        "INSERT INTO person_projects (person_id, project_id, granted_at)
         VALUES ('person-alice', 'proj-a', ?1)",
        [now],
    )
    .expect("grant proj-a");

    insert_task_row(&conn, "TA-1", "proj-a", "done", now - 2 * MS_PER_DAY, now - 1 * MS_PER_DAY, None, None);
    insert_task_row(&conn, "TA-PROP", "proj-a", "queued", now - 1 * MS_PER_DAY, now - 1 * MS_PER_DAY, Some("person-alice"), None);
    insert_task_row(&conn, "TB-1", "proj-b", "done", now - 2 * MS_PER_DAY, now - 1 * MS_PER_DAY, None, None);
    insert_task_row(&conn, "TB-2", "proj-b", "queued", now - 2 * MS_PER_DAY, now - 2 * MS_PER_DAY, None, None);

    let mut allowed = HashSet::new();
    allowed.insert("proj-a".to_string());

    // Explicit allowed_projects excludes proj-b and unapproved proposal TA-PROP.
    let flow_allowed = get_team_flow_at(&conn, None, Some(7), Some(540), Some(&allowed), Some("person-alice"), now).unwrap();
    assert_eq!(last_day(&flow_allowed)["total"], 1);
    assert_eq!(last_day(&flow_allowed)["done"], 1);

    // Explicitly asking for disallowed proj-b returns zeros (no leak).
    let flow_denied = get_team_flow_at(&conn, Some("proj-b"), Some(7), Some(540), Some(&allowed), Some("person-alice"), now).unwrap();
    assert_eq!(last_day(&flow_denied)["total"], 0);
    assert_eq!(last_day(&flow_denied)["done"], 0);

    // Passing person_id without allowed_projects resolves person_allowed_projects.
    let flow_person = get_team_flow_at(&conn, None, Some(7), Some(540), None, Some("person-alice"), now).unwrap();
    assert_eq!(last_day(&flow_person)["total"], 1);
    assert_eq!(last_day(&flow_person)["done"], 1);

    // Empty allowed set returns zeros.
    let empty_allowed = HashSet::new();
    let flow_empty = get_team_flow_at(&conn, None, Some(7), Some(540), Some(&empty_allowed), Some("person-alice"), now).unwrap();
    assert_eq!(last_day(&flow_empty)["total"], 0);
    assert_eq!(last_day(&flow_empty)["done"], 0);
}

#[test]
fn perf_1000_tasks_20000_audit_rows_under_200ms() {
    let conn = setup_empty();
    let now = fixed_now_ms();
    setup_project_with_area(&conn, "perf-proj");

    conn.execute_batch("BEGIN IMMEDIATE;").expect("begin");
    {
        let mut t_stmt = conn
            .prepare(
                "INSERT INTO tasks (
                    task_id, project_id, area_id, title, status,
                    created_by, created_at, updated_at
                ) VALUES (?1, 'perf-proj', 'perf-proj-area', ?1, ?2, 'human', ?3, ?4)",
            )
            .expect("prepare task insert");
        let mut a_stmt = conn
            .prepare(
                "INSERT INTO task_audit (task_id, at, actor, event, detail)
                 VALUES (?1, ?2, 'agent', 'transition', ?3)",
            )
            .expect("prepare audit insert");

        for i in 0..1000usize {
            let tid = format!("T-{i:04}");
            let created_at = now - ((i % 30) as i64 + 1) * MS_PER_DAY;
            let final_status = match i % 5 {
                0 | 1 => "done",
                2 => "human_closed",
                3 => "cancelled",
                _ => "running",
            };
            t_stmt
                .execute(rusqlite::params![tid, final_status, created_at, now])
                .expect("insert perf task");

            // 20 audit rows per task => 20,000 rows total.
            for j in 0..20usize {
                let ev_at = created_at + ((j as i64) * 3_600_000).min(now - created_at);
                let detail = if j == 19 {
                    format!(r#"{{"from":"running","to":"{final_status}"}}"#)
                } else if j % 4 == 0 {
                    r#"{"from":"queued","to":"running"}"#.to_string()
                } else if j % 4 == 1 {
                    r#"{"from":"running","to":"done"}"#.to_string()
                } else if j % 4 == 2 {
                    r#"{"from":"done","to":"requeued"}"#.to_string()
                } else {
                    r#"{"changes":{"title":{"from":"a","to":"b"}}}"#.to_string()
                };
                a_stmt
                    .execute(rusqlite::params![tid, ev_at, detail])
                    .expect("insert perf audit");
            }
        }
    }
    conn.execute_batch("COMMIT;").expect("commit");

    let start = Instant::now();
    let flow = get_team_flow_at(&conn, Some("perf-proj"), Some(30), Some(540), None, None, now)
        .expect("perf flow");
    let elapsed = start.elapsed();
    let elapsed_ms = elapsed.as_secs_f64() * 1000.0;
    println!("get_team_flow (1000 tasks, 20000 audits): {elapsed_ms:.2} ms");

    let last = last_day(&flow);
    assert_eq!(last["total"], 800); // 1000 - 200 cancelled
    assert_eq!(last["done"], 600); // done (400) + human_closed (200)
    assert!(
        elapsed < Duration::from_millis(200),
        "expected < 200ms, got {elapsed_ms:.2} ms"
    );
}
