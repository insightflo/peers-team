use super::*;
use crate::db::{
    create_person_and_invite, list_inbox_at, redeem_person_invite, unregister_device,
    STALLED_ASSIGNMENT_MS,
};

fn add_device_and_member(
    conn: &Connection,
    host_id: &str,
    member_id: &str,
    display_name: &str,
    last_seen_at: Option<i64>,
) {
    let now = crate::db::now_ms();
    conn.execute(
        "INSERT INTO devices (host_id, display_name, token_hash, status, last_seen_at, created_at)
         VALUES (?1, ?2, ?3, 'active', ?4, ?5)",
        rusqlite::params![host_id, display_name, format!("tok-{host_id}"), last_seen_at, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
         VALUES (?1, ?2, ?1, ?3, 'coder', '[]', 1, 1, ?4)",
        rusqlite::params![member_id, host_id, display_name, now],
    )
    .unwrap();
}

fn make_task(conn: &Connection, title: &str, status: &str, assignee: Option<&str>) -> String {
    let t = create_task(
        conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": title,
            "assignee_id": assignee,
        }),
    )
    .unwrap();
    let tid = t["task_id"].as_str().unwrap().to_string();
    if status != "queued" {
        conn.execute(
            "UPDATE tasks SET status = ?1, assignee_id = ?2 WHERE task_id = ?3",
            rusqlite::params![status, assignee, tid],
        )
        .unwrap();
    }
    tid
}

fn assert_release_matrix(conn: &Connection, host_id: &str, member_id: &str) {
    let t_queued = make_task(conn, "queued task", "queued", Some(member_id));
    let t_requeued = make_task(conn, "requeued task", "requeued", Some(member_id));
    let t_dispatched = make_task(conn, "dispatched task", "dispatched", Some(member_id));
    let t_accepted = make_task(conn, "accepted task", "accepted", Some(member_id));
    let t_running = make_task(conn, "running task", "running", Some(member_id));
    let t_blocked = make_task(conn, "blocked task", "blocked", Some(member_id));
    let t_verifying = make_task(conn, "verifying task", "verifying", Some(member_id));
    let t_verified = make_task(conn, "verified task", "verified", Some(member_id));
    let t_done = make_task(conn, "done task", "done", Some(member_id));
    let t_cancelled = make_task(conn, "cancelled task", "cancelled", Some(member_id));

    // Record a worker claim heartbeat so self-approval audit trail must survive release.
    conn.execute(
        "INSERT INTO task_audit (task_id, at, actor, event, detail)
         VALUES (?1, ?2, ?3, 'heartbeat', ?4)",
        rusqlite::params![
            t_running,
            crate::db::now_ms(),
            member_id,
            json!({"host_id": host_id, "phase": "claimed", "via": "mcp"}).to_string(),
        ],
    )
    .unwrap();

    unregister_device(conn, host_id, false).unwrap();

    // queued / requeued / blocked keep status and clear assignee_id.
    for (tid, expected_status) in [
        (&t_queued, "queued"),
        (&t_requeued, "requeued"),
        (&t_blocked, "blocked"),
    ] {
        let row = get_task(conn, tid).unwrap().unwrap();
        assert_eq!(row["status"], expected_status, "task {tid} status");
        assert!(row["assignee_id"].is_null(), "task {tid} assignee must be cleared");
        let audits = list_task_audit(conn, tid).unwrap();
        assert!(
            audits.iter().any(|a| {
                a["event"] == "computer_disconnected"
                    && a["detail"]["previous_assignee_id"] == member_id
                    && a["detail"]["host_id"] == host_id
            }),
            "expected computer_disconnected audit with previous_assignee_id for {tid}: {audits:?}"
        );
    }

    // dispatched / accepted / running transition to queued and clear assignee_id.
    for tid in [&t_dispatched, &t_accepted, &t_running] {
        let row = get_task(conn, tid).unwrap().unwrap();
        assert_eq!(row["status"], "queued", "task {tid} must become queued");
        assert!(row["assignee_id"].is_null(), "task {tid} assignee must be cleared");
        let audits = list_task_audit(conn, tid).unwrap();
        assert!(
            audits.iter().any(|a| {
                a["event"] == "computer_disconnected"
                    && a["detail"]["previous_assignee_id"] == member_id
                    && a["detail"]["to"] == "queued"
            }),
            "expected computer_disconnected audit for {tid}: {audits:?}"
        );
    }

    // Self-approval claim heartbeat history is preserved intact after release.
    let run_audits = list_task_audit(conn, &t_running).unwrap();
    assert!(run_audits.iter().any(|a| {
        a["event"] == "heartbeat"
            && a["detail"]["phase"] == "claimed"
            && a["detail"]["host_id"] == host_id
    }));

    // verifying / verified / done / cancelled stay untouched.
    for (tid, expected_status) in [
        (&t_verifying, "verifying"),
        (&t_verified, "verified"),
        (&t_done, "done"),
        (&t_cancelled, "cancelled"),
    ] {
        let row = get_task(conn, tid).unwrap().unwrap();
        assert_eq!(row["status"], expected_status, "task {tid} status");
        assert_eq!(row["assignee_id"], member_id, "task {tid} assignee must stay");
    }
}

#[test]
fn unregister_owner_device_releases_tasks_and_audits_previous_assignee() {
    let conn = setup_seeded();
    add_device_and_member(&conn, "owner-mac", "owner-mac", "Owner Mac", Some(100));
    assert_release_matrix(&conn, "owner-mac", "owner-mac");
}

#[test]
fn unregister_invited_member_device_releases_tasks_and_audits_previous_assignee() {
    let conn = setup_seeded();
    let invite =
        create_person_and_invite(&conn, "Minji", &["peers-bridge".into()], Some(100)).unwrap();
    let redeemed =
        redeem_person_invite(&conn, invite["code"].as_str().unwrap(), "Minji Mac", Some(200))
            .unwrap();
    let host_id = redeemed["host_id"].as_str().unwrap().to_string();
    let member_id = format!("{host_id}:coder");
    conn.execute(
        "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
         VALUES (?1, ?2, ?1, 'Minji Coder', 'coder', '[]', 1, 1, 200)",
        rusqlite::params![member_id, host_id],
    )
    .unwrap();

    assert_release_matrix(&conn, &host_id, &member_id);
}

#[test]
fn stalled_assignment_respects_60m_threshold_deps_presence_and_dedup() {
    let conn = setup_seeded();
    let now: i64 = 10_000_000_000;
    let min = 60_000i64;

    // Silent device last seen 2h ago; never-seen device with NULL last_seen_at; online device.
    add_device_and_member(
        &conn,
        "silent-host",
        "silent-peer",
        "Claude Silent",
        Some(now - 120 * min),
    );
    add_device_and_member(&conn, "never-host", "never-peer", "Codex Never", None);
    add_device_and_member(
        &conn,
        "online-host",
        "online-peer",
        "Gemini Online",
        Some(now - 30_000),
    );

    // 1. Assigned 59 min ago on silent device -> NOT stalled yet.
    let t_59 = make_task(&conn, "assigned 59m ago", "queued", Some("silent-peer"));
    conn.execute(
        "UPDATE tasks SET created_at = ?1, updated_at = ?1 WHERE task_id = ?2",
        rusqlite::params![now - 59 * min, t_59],
    )
    .unwrap();
    conn.execute("DELETE FROM task_audit WHERE task_id = ?1", [&t_59]).unwrap();

    // 2. Assigned 61 min ago on silent device -> stalled (1 row).
    let t_61 = make_task(&conn, "assigned 61m ago", "requeued", Some("silent-peer"));
    conn.execute(
        "UPDATE tasks SET created_at = ?1, updated_at = ?1 WHERE task_id = ?2",
        rusqlite::params![now - 61 * min, t_61],
    )
    .unwrap();
    conn.execute("DELETE FROM task_audit WHERE task_id = ?1", [&t_61]).unwrap();

    // 3. Assigned 2h ago, but device was seen 20 min ago -> max(assigned_at, last_seen_at) = 20m -> NOT stalled.
    add_device_and_member(
        &conn,
        "recent-silent",
        "recent-peer",
        "Recent Silent",
        Some(now - 20 * min),
    );
    let t_recent = make_task(&conn, "seen 20m ago", "queued", Some("recent-peer"));
    conn.execute(
        "UPDATE tasks SET created_at = ?1, updated_at = ?1 WHERE task_id = ?2",
        rusqlite::params![now - 120 * min, t_recent],
    )
    .unwrap();
    conn.execute("DELETE FROM task_audit WHERE task_id = ?1", [&t_recent]).unwrap();

    // 4. Never-seen device assigned 61 min ago -> stalled.
    let t_never = make_task(&conn, "never seen task", "queued", Some("never-peer"));
    conn.execute(
        "UPDATE tasks SET created_at = ?1, updated_at = ?1 WHERE task_id = ?2",
        rusqlite::params![now - 61 * min, t_never],
    )
    .unwrap();
    conn.execute("DELETE FROM task_audit WHERE task_id = ?1", [&t_never]).unwrap();

    // 5. Assigned 61 min ago on silent device, but blocked by unfinished dependency -> NOT stalled.
    let dep = make_task(&conn, "unfinished dep", "running", Some("online-peer"));
    let t_dep = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "waiting on dep",
            "assignee_id": "silent-peer",
            "depends_on": [dep],
        }),
    )
    .unwrap();
    let t_dep_id = t_dep["task_id"].as_str().unwrap().to_string();
    conn.execute(
        "UPDATE tasks SET created_at = ?1, updated_at = ?1 WHERE task_id = ?2",
        rusqlite::params![now - 61 * min, t_dep_id],
    )
    .unwrap();
    conn.execute("DELETE FROM task_audit WHERE task_id = ?1", [&t_dep_id]).unwrap();

    // 6. Human-assigned task 2h old -> NEVER stalled.
    let t_human = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "human task",
            "assignee_kind": "human",
            "assignee_person_id": "owner",
        }),
    )
    .unwrap();
    let t_human_id = t_human["task_id"].as_str().unwrap().to_string();
    conn.execute(
        "UPDATE tasks SET created_at = ?1, updated_at = ?1 WHERE task_id = ?2",
        rusqlite::params![now - 120 * min, t_human_id],
    )
    .unwrap();

    // Verify exact 59m vs 61m boundary using assigned_at audit row.
    conn.execute(
        "INSERT INTO task_audit (task_id, at, actor, event, detail)
         VALUES (?1, ?2, 'human', 'assigned', ?3)",
        rusqlite::params![t_59, now - STALLED_ASSIGNMENT_MS + min, json!({"assignee_id": "silent-peer"}).to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task_audit (task_id, at, actor, event, detail)
         VALUES (?1, ?2, 'human', 'assigned', ?3)",
        rusqlite::params![t_61, now - STALLED_ASSIGNMENT_MS - min, json!({"assignee_id": "silent-peer"}).to_string()],
    )
    .unwrap();

    let inbox = list_inbox_at(&conn, Some("peers-bridge"), now).unwrap();
    let stalled: Vec<&Value> = inbox
        .iter()
        .filter(|i| i["kind"] == "stalled_assignment")
        .collect();
    let stalled_ids: Vec<&str> = stalled
        .iter()
        .filter_map(|i| i["task_id"].as_str())
        .collect();

    assert!(stalled_ids.contains(&t_61.as_str()), "61m silent task must appear: {stalled_ids:?}");
    assert!(stalled_ids.contains(&t_never.as_str()), "61m never-seen task must appear: {stalled_ids:?}");
    assert!(!stalled_ids.contains(&t_59.as_str()), "59m task must not appear: {stalled_ids:?}");
    assert!(!stalled_ids.contains(&t_recent.as_str()), "recently seen task must not appear: {stalled_ids:?}");
    assert!(!stalled_ids.contains(&t_dep_id.as_str()), "dep-blocked task must not appear: {stalled_ids:?}");
    assert!(!stalled_ids.contains(&t_human_id.as_str()), "human task must never appear: {stalled_ids:?}");
    assert_eq!(stalled.len(), 2, "must deduplicate cleanly to 1 row per task: {stalled:?}");

    let row_61 = stalled.iter().find(|i| i["task_id"] == t_61).unwrap();
    assert_eq!(
        row_61["title"],
        "Claude Silent에게 맡긴 할일이 시작되지 않았어요"
    );

    // Completing dependency surfaces t_dep_id; starting t_61 removes it; device return removes t_never.
    conn.execute("UPDATE tasks SET status = 'done' WHERE task_id = ?1", [&dep]).unwrap();
    conn.execute("UPDATE tasks SET status = 'running' WHERE task_id = ?1", [&t_61]).unwrap();
    conn.execute(
        "UPDATE devices SET last_seen_at = ?1 WHERE host_id = 'never-host'",
        [now - 10_000],
    )
    .unwrap();

    let inbox_after = list_inbox_at(&conn, Some("peers-bridge"), now).unwrap();
    let stalled_after: Vec<&str> = inbox_after
        .iter()
        .filter(|i| i["kind"] == "stalled_assignment")
        .filter_map(|i| i["task_id"].as_str())
        .collect();
    assert_eq!(stalled_after, vec![t_dep_id.as_str()]);
}

#[test]
fn transition_to_queued_or_requeued_clears_agent_assignee_keeps_human_and_respects_explicit() {
    let conn = setup_seeded();
    add_device_and_member(&conn, "agent-a", "agent-a", "Agent A", Some(100));
    add_device_and_member(&conn, "agent-b", "agent-b", "Agent B", Some(100));

    // 1. Agent running -> queued clears assignee and logs previous_assignee_id.
    let t_q = make_task(&conn, "agent run to queued", "running", Some("agent-a"));
    conn.execute(
        "INSERT INTO task_audit (task_id, at, actor, event, detail)
         VALUES (?1, ?2, 'agent-a', 'heartbeat', ?3)",
        rusqlite::params![
            t_q,
            crate::db::now_ms(),
            json!({"host_id": "agent-a", "phase": "claimed", "via": "mcp"}).to_string(),
        ],
    )
    .unwrap();
    let after_q = transition_task(&conn, &t_q, "queued", "human", None, None, None).unwrap();
    assert_eq!(after_q["status"], "queued");
    assert!(after_q["assignee_id"].is_null());
    let q_audits = list_task_audit(&conn, &t_q).unwrap();
    assert!(q_audits.iter().any(|a| {
        a["event"] == "transition"
            && a["detail"]["to"] == "queued"
            && a["detail"]["previous_assignee_id"] == "agent-a"
            && a["detail"]["assignee_id"].is_null()
    }));
    // Self-approval claim heartbeat stays in audit history.
    assert!(q_audits.iter().any(|a| {
        a["event"] == "heartbeat"
            && a["detail"]["phase"] == "claimed"
            && a["detail"]["host_id"] == "agent-a"
    }));

    // 2. Agent running -> requeued clears assignee and logs previous_assignee_id.
    let t_rq = make_task(&conn, "agent run to requeued", "running", Some("agent-a"));
    let after_rq = transition_task(&conn, &t_rq, "requeued", "human", None, None, None).unwrap();
    assert_eq!(after_rq["status"], "requeued");
    assert!(after_rq["assignee_id"].is_null());
    let rq_audits = list_task_audit(&conn, &t_rq).unwrap();
    assert!(rq_audits.iter().any(|a| {
        a["event"] == "transition"
            && a["detail"]["to"] == "requeued"
            && a["detail"]["previous_assignee_id"] == "agent-a"
    }));

    // 3. Explicit new assignee overrides clearing.
    let t_exp = make_task(&conn, "explicit reassign", "running", Some("agent-a"));
    let after_exp =
        transition_task(&conn, &t_exp, "queued", "human", None, Some("agent-b"), None).unwrap();
    assert_eq!(after_exp["status"], "queued");
    assert_eq!(after_exp["assignee_id"], "agent-b");
    let exp_audits = list_task_audit(&conn, &t_exp).unwrap();
    assert!(exp_audits.iter().any(|a| {
        a["event"] == "transition"
            && a["detail"]["previous_assignee_id"] == "agent-a"
            && a["detail"]["assignee_id"] == "agent-b"
    }));

    // 4. Human-assigned task keeps its human assignee on transition to queued/requeued.
    let t_human = create_task(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "human assigned",
            "assignee_kind": "human",
            "assignee_person_id": "owner",
        }),
    )
    .unwrap();
    let t_human_id = t_human["task_id"].as_str().unwrap().to_string();
    transition_task(&conn, &t_human_id, "running", "human", None, None, None).unwrap();
    let h_after = transition_task(&conn, &t_human_id, "queued", "human", None, None, None).unwrap();
    assert_eq!(h_after["status"], "queued");
    assert_eq!(h_after["assignee_kind"], "human");
    assert_eq!(h_after["assignee_person_id"], "owner");
    let h_after_rq =
        transition_task(&conn, &t_human_id, "requeued", "human", None, None, None).unwrap();
    assert_eq!(h_after_rq["status"], "requeued");
    assert_eq!(h_after_rq["assignee_kind"], "human");
    assert_eq!(h_after_rq["assignee_person_id"], "owner");
}
