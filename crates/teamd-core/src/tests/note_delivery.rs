use super::*;
use crate::db::{ack_task_notes, comment_delivery_status, deliver_pending_task_notes};

fn seed_task(conn: &Connection) -> String {
    let proj = create_project(
        conn,
        &json!({"name": "note-delivery", "repo": "acme/note-delivery"}),
    )
    .expect("create_project");
    let pid = proj["project_id"].as_str().unwrap();
    let area = create_area(
        conn,
        &json!({
            "project_id": pid,
            "name": "core",
            "scope_globs": ["crates/teamd-core/**"],
            "branch": "area/core"
        }),
    )
    .expect("create_area");
    let aid = area["area_id"].as_str().unwrap();
    approve_area(conn, aid, "owner").expect("approve_area");
    let task = create_task(
        conn,
        &json!({
            "project_id": pid,
            "area_id": aid,
            "title": "Heartbeat direct note delivery",
            "created_by": "owner"
        }),
    )
    .expect("create_task");
    task["task_id"].as_str().unwrap().to_string()
}

#[test]
fn comment_delivery_status_progression() {
    assert_eq!(comment_delivery_status(None, None), "pending");
    assert_eq!(comment_delivery_status(Some(100), None), "delivered");
    assert_eq!(comment_delivery_status(Some(100), Some(200)), "read");
    assert_eq!(comment_delivery_status(None, Some(200)), "read");
}

#[test]
fn deliver_pending_notes_filters_and_is_idempotent() {
    let conn = setup_empty();
    let tid = seed_task(&conn);

    // Human direct note -> eligible.
    let c1 = add_task_comment(&conn, &tid, "owner", "캐시 키만 먼저 확인해줘", None, None, Some("comment"))
        .expect("human comment");
    assert_eq!(c1["delivery_status"], "pending");
    assert!(c1["delivered_at"].is_null());
    assert!(c1["read_at"].is_null());

    // Agent worklog -> skipped.
    add_task_comment(&conn, &tid, "owner", "내 진행 로그", None, None, Some("worklog"))
        .expect("worklog");

    // Recipient's own comment -> skipped (no echo).
    add_task_comment(&conn, &tid, "mac-coder", "제가 작성한 코멘트", None, None, Some("comment"))
        .expect("self comment");

    // Second eligible decision note.
    let c2 = add_task_comment(&conn, &tid, "human", "기존 인터페이스 유지", None, None, Some("decision"))
        .expect("decision note");

    // Ensure deterministic FIFO ordering even when both inserts land in the same millisecond.
    conn.execute(
        "UPDATE task_comments SET created_at = 1000 WHERE comment_id = ?1",
        [c1["comment_id"].as_str().unwrap()],
    )
    .expect("set c1 created_at");
    conn.execute(
        "UPDATE task_comments SET created_at = 2000 WHERE comment_id = ?1",
        [c2["comment_id"].as_str().unwrap()],
    )
    .expect("set c2 created_at");

    // First heartbeat with limit=1 delivers only c1 in FIFO order.
    let first = deliver_pending_task_notes(&conn, &tid, "mac-coder", 1).expect("deliver 1");
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["comment_id"], c1["comment_id"]);
    assert_eq!(first[0]["delivered_to"], "mac-coder");
    assert_eq!(first[0]["delivery_status"], "delivered");
    assert!(first[0]["delivered_at"].as_i64().is_some());

    // Second heartbeat delivers c2.
    let second = deliver_pending_task_notes(&conn, &tid, "mac-coder", 10).expect("deliver rest");
    assert_eq!(second.len(), 1);
    assert_eq!(second[0]["comment_id"], c2["comment_id"]);
    assert_eq!(second[0]["delivery_status"], "delivered");

    // Third heartbeat returns empty (idempotent).
    let third = deliver_pending_task_notes(&conn, &tid, "mac-coder", 10).expect("deliver none");
    assert!(third.is_empty());
}

#[test]
fn ack_task_notes_marks_read_and_preserves_monotonic_timestamps() {
    let conn = setup_empty();
    let tid = seed_task(&conn);

    let c1 = add_task_comment(&conn, &tid, "owner", "첫 번째 지시", None, None, Some("comment"))
        .expect("c1");
    let c1_id = c1["comment_id"].as_str().unwrap().to_string();

    let delivered = deliver_pending_task_notes(&conn, &tid, "mac-coder", 10).expect("deliver");
    assert_eq!(delivered.len(), 1);
    let delivered_at = delivered[0]["delivered_at"].as_i64().unwrap();

    // Direct ack on an undelivered note also stamps delivered_at.
    let c2 = add_task_comment(&conn, &tid, "owner", "두 번째 지시", None, None, Some("comment"))
        .expect("c2");
    let c2_id = c2["comment_id"].as_str().unwrap().to_string();

    let acked = ack_task_notes(&conn, &tid, "mac-coder", &[c1_id.clone(), c2_id.clone()])
        .expect("ack");
    assert_eq!(acked.len(), 2);
    let a1 = acked.iter().find(|v| v["comment_id"] == c1_id.as_str()).unwrap();
    let a2 = acked.iter().find(|v| v["comment_id"] == c2_id.as_str()).unwrap();

    assert_eq!(a1["delivery_status"], "read");
    assert_eq!(a1["delivered_at"].as_i64().unwrap(), delivered_at);
    assert!(a1["read_at"].as_i64().is_some());
    assert_eq!(a1["read_by"], "mac-coder");

    assert_eq!(a2["delivery_status"], "read");
    assert!(a2["delivered_at"].as_i64().is_some());
    assert!(a2["read_at"].as_i64().is_some());

    // Re-ack preserves original timestamps.
    let first_read_at = a1["read_at"].as_i64().unwrap();
    let reacked = ack_task_notes(&conn, &tid, "other-host", std::slice::from_ref(&c1_id)).expect("reack");
    assert_eq!(reacked[0]["read_at"].as_i64().unwrap(), first_read_at);
    assert_eq!(reacked[0]["read_by"], "mac-coder");

    // Timeline exposes delivery_status and timestamps.
    let timeline = get_task_timeline(&conn, &tid).expect("timeline");
    let tl_c1 = timeline
        .iter()
        .find(|v| v["comment_id"] == c1_id.as_str())
        .expect("c1 in timeline");
    assert_eq!(tl_c1["delivery_status"], "read");
    assert_eq!(tl_c1["delivered_to"], "mac-coder");
    assert_eq!(tl_c1["read_by"], "mac-coder");

    // Unknown task returns NotFound.
    let err = ack_task_notes(&conn, "T-MISSING", "mac-coder", &[c1_id]).unwrap_err();
    assert!(matches!(err, DbError::NotFound(_)));
}

#[test]
fn legacy_task_comments_schema_migrates_delivery_columns() {
    let conn = connect(Path::new(":memory:")).expect("connect");
    conn.execute_batch(
        "CREATE TABLE tasks (
            task_id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL DEFAULT '',
            milestone_id TEXT,
            area_id TEXT NOT NULL DEFAULT '',
            assignee_id TEXT,
            title TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'queued',
            created_by TEXT NOT NULL DEFAULT 'owner',
            created_at INTEGER NOT NULL DEFAULT 0,
            updated_at INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE task_comments (
            comment_id TEXT PRIMARY KEY,
            task_id TEXT NOT NULL,
            author TEXT NOT NULL,
            body TEXT NOT NULL,
            mentions TEXT NOT NULL DEFAULT '[]',
            evidence_ref TEXT,
            created_at INTEGER NOT NULL
         );
         INSERT INTO task_comments (comment_id, task_id, author, body, created_at)
         VALUES ('CMT-OLD', 'T-1', 'owner', 'legacy note', 1000);",
    )
    .expect("legacy schema");

    init_db(&conn).expect("migrate legacy schema");
    let got = deliver_pending_task_notes(&conn, "T-1", "mac-coder", 5).expect("deliver migrated");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["comment_id"], "CMT-OLD");
    assert_eq!(got[0]["delivery_status"], "delivered");
}
