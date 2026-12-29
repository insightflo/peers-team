use super::*;
use crate::db::{
    create_device, evaluate_fork_id_link_rule, find_tasks_by_fork_id_for_reporter,
    is_meaningful_target_head, needs_target_head_hint, set_task_target_head, TARGET_HEAD_HINT,
};
use crate::evidence::{
    dismiss_unconfirmed_evidence, evidence_result_status_code, get_evidence, ingest_evidence,
    list_pending_link_evidence, mark_unconfirmed_evidence_confirmed, store_unconfirmed_evidence,
};
use crate::state_machine::{record_heartbeat_with_head, sweep_expired_leases};

fn setup_basic() -> Connection {
    let conn = setup_empty();
    create_project(&conn, &json!({"project_id": "proj-1", "repo": "acme/link-test"})).unwrap();
    create_area(
        &conn,
        &json!({
            "area_id": "area-core",
            "project_id": "proj-1",
            "name": "core",
            "scope_globs": ["crates/**"],
            "branch": "area/core"
        }),
    )
    .unwrap();
    approve_area(&conn, "area-core", "owner").unwrap();
    create_device(
        &conn,
        &json!({"host_id": "dev-owner-a", "display_name": "Owner A"}),
    )
    .unwrap();
    create_device(
        &conn,
        &json!({"host_id": "dev-owner-b", "display_name": "Owner B"}),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
         VALUES ('peer-a', 'dev-owner-a', 'codex', 'Peer A', 'coder', '[]', 2, 1, 1000),
                ('peer-b', 'dev-owner-b', 'claude', 'Peer B', 'coder', '[]', 2, 1, 1000)",
        [],
    )
    .unwrap();
    conn
}

fn temp_evidence_dir(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("teamd_ev_link_{label}_{}", new_id("")));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn test_evidence_link_schema_additive_migration() {
    let legacy = connect(Path::new(":memory:")).unwrap();
    legacy
        .execute_batch(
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
                project_id TEXT NOT NULL,
                title TEXT NOT NULL,
                goal_criteria TEXT NOT NULL,
                due_at INTEGER,
                status TEXT NOT NULL DEFAULT 'planned',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE tasks (
                task_id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                milestone_id TEXT,
                area_id TEXT NOT NULL,
                parent_task_id TEXT,
                title TEXT NOT NULL,
                priority TEXT NOT NULL DEFAULT 'P1',
                due_at INTEGER,
                depends_on TEXT NOT NULL DEFAULT '[]',
                assignee_id TEXT,
                verifier_id TEXT,
                status TEXT NOT NULL DEFAULT 'queued',
                attempt INTEGER NOT NULL DEFAULT 0,
                broker_msg_id INTEGER,
                fork_id TEXT,
                target_head TEXT,
                branch TEXT,
                pr_number INTEGER,
                merge_sha TEXT,
                lease_until INTEGER,
                last_heartbeat INTEGER,
                reworks INTEGER NOT NULL DEFAULT 0,
                close_reason TEXT,
                created_by TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE evidence (
                evidence_id TEXT PRIMARY KEY,
                idempotency_key TEXT NOT NULL UNIQUE,
                task_id TEXT NOT NULL,
                fork_id TEXT NOT NULL,
                fork_status TEXT NOT NULL,
                target_head TEXT NOT NULL,
                decision TEXT NOT NULL,
                producer_model TEXT,
                merge_danger_door TEXT,
                merge_danger_rad TEXT,
                reporter_host_id TEXT NOT NULL,
                reporter_peer_id TEXT NOT NULL,
                verdict_sha256 TEXT NOT NULL,
                payload_path TEXT NOT NULL,
                valid INTEGER NOT NULL,
                reject_reason TEXT,
                reported_at INTEGER NOT NULL,
                received_at INTEGER NOT NULL
            );",
        )
        .unwrap();

    init_db(&legacy).unwrap();

    let mut t_stmt = legacy.prepare("PRAGMA table_info(tasks)").unwrap();
    let t_cols: HashSet<String> = t_stmt
        .query_map([], |r| r.get(1))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for col in [
        "fork_id_host",
        "fork_id_at",
        "target_head_source",
        "target_head_host",
        "target_head_at",
        "target_head_stage",
    ] {
        assert!(t_cols.contains(col), "missing migrated tasks.{col}");
    }

    let mut e_stmt = legacy.prepare("PRAGMA table_info(evidence)").unwrap();
    let e_cols: HashSet<String> = e_stmt
        .query_map([], |r| r.get(1))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for col in ["link_reviewed_by", "link_reviewed_at"] {
        assert!(e_cols.contains(col), "missing migrated evidence.{col}");
    }
}

#[test]
fn test_target_head_normalization_and_hint() {
    assert!(!TARGET_HEAD_HINT.is_empty());
    assert_eq!(is_meaningful_target_head(None), None);
    assert_eq!(is_meaningful_target_head(Some("")), None);
    assert_eq!(is_meaningful_target_head(Some("   ")), None);
    assert_eq!(is_meaningful_target_head(Some("no-code")), None);
    assert_eq!(is_meaningful_target_head(Some("  NO-CODE ")), None);
    assert_eq!(
        is_meaningful_target_head(Some(" abcdef123456 ")),
        Some("abcdef123456".to_string())
    );

    assert!(!needs_target_head_hint(&json!({"fork_id": "", "target_head": null})));
    assert!(needs_target_head_hint(&json!({"fork_id": "fk-1", "target_head": null})));
    assert!(needs_target_head_hint(&json!({"fork_id": "fk-1", "target_head": "no-code"})));
    assert!(!needs_target_head_hint(&json!({"fork_id": "fk-1", "target_head": "1234567890"})));
    // On verifying, start-stage non-human target_head still triggers the hint.
    assert!(needs_target_head_hint(&json!({
        "fork_id": "fk-1",
        "status": "verifying",
        "target_head": "1234567890",
        "target_head_stage": "work",
        "target_head_source": "agent"
    })));
    assert!(needs_target_head_hint(&json!({
        "fork_id": "fk-1",
        "status": "verifying",
        "target_head": "1234567890",
        "target_head_stage": null,
        "target_head_source": "pt"
    })));
    assert!(!needs_target_head_hint(&json!({
        "fork_id": "fk-1",
        "status": "verifying",
        "target_head": "1234567890",
        "target_head_stage": "verifying",
        "target_head_source": "agent"
    })));
    assert!(!needs_target_head_hint(&json!({
        "fork_id": "fk-1",
        "status": "verifying",
        "target_head": "1234567890",
        "target_head_stage": "work",
        "target_head_source": "human"
    })));
    assert!(!needs_target_head_hint(&json!({
        "fork_id": "fk-1",
        "status": "running",
        "target_head": "1234567890",
        "target_head_stage": "work",
        "target_head_source": "agent"
    })));
}

#[test]
fn test_target_head_source_precedence_and_clear_rules() {
    let conn = setup_basic();
    let task = create_task(
        &conn,
        &json!({
            "project_id": "proj-1",
            "area_id": "area-core",
            "title": "link metadata task",
            "status": "dispatched",
            "assignee_id": "peer-a"
        }),
    )
    .unwrap();
    let tid = task["task_id"].as_str().unwrap();

    // Agent records fork_id and initial target_head via record_heartbeat_with_head.
    let hb1 = record_heartbeat_with_head(
        &conn,
        tid,
        "dev-owner-a",
        "peer-a",
        Some("fk-link-1"),
        Some("coding"),
        "coding",
        Some("aaaaaaa1111111"),
        Some("dev-owner-a"),
        false,
        None,
        None,
        Some(1000),
    )
    .unwrap();
    assert_eq!(hb1["status"], "running");
    assert_eq!(hb1["fork_id"], "fk-link-1");
    assert_eq!(hb1["fork_id_host"], "dev-owner-a");
    assert_eq!(hb1["fork_id_at"], 1000);
    assert_eq!(hb1["target_head"], "aaaaaaa1111111");
    assert_eq!(hb1["target_head_source"], "agent");
    assert_eq!(hb1["target_head_host"], "dev-owner-a");
    assert_eq!(hb1["target_head_at"], 1000);
    assert_eq!(hb1["target_head_stage"], "work");

    // Repeating heartbeat from another host with same fork_id does not rewrite fork_id_host.
    let hb_same = record_heartbeat_with_head(
        &conn,
        tid,
        "dev-owner-b",
        "peer-b",
        Some("fk-link-1"),
        Some("coding"),
        "coding",
        Some("bbbbbbb2222222"),
        Some("dev-owner-b"),
        false,
        None,
        None,
        Some(2000),
    )
    .unwrap();
    assert_eq!(hb_same["fork_id_host"], "dev-owner-a");
    assert_eq!(hb_same["fork_id_at"], 1000);
    assert_eq!(hb_same["target_head"], "bbbbbbb2222222");
    assert_eq!(hb_same["target_head_stage"], "work");
    let audits = list_task_audit(&conn, tid).unwrap();
    let head_update = audits
        .iter()
        .find(|a| a["event"] == "target_head_updated")
        .expect("target_head_updated audit");
    assert_eq!(head_update["detail"]["previous"], "aaaaaaa1111111");
    assert_eq!(head_update["detail"]["next"], "bbbbbbb2222222");
    assert_eq!(head_update["detail"]["source"], "agent");
    assert_eq!(head_update["detail"]["stage"], "work");
    assert_eq!(head_update["detail"]["host_id"], "dev-owner-b");

    // Requeue clears fork_id metadata and agent-set target_head (including stage).
    let requeued = transition_task(&conn, tid, "requeued", "human", None, None, None).unwrap();
    assert!(requeued["fork_id"].is_null());
    assert!(requeued["fork_id_host"].is_null());
    assert!(requeued["fork_id_at"].is_null());
    assert!(requeued["target_head"].is_null());
    assert!(requeued["target_head_source"].is_null());
    assert!(requeued["target_head_host"].is_null());
    assert!(requeued["target_head_at"].is_null());
    assert!(requeued["target_head_stage"].is_null());

    // Human-set target_head cannot be overwritten by an agent and survives fork_id clear.
    transition_task(&conn, tid, "dispatched", "human", None, Some("peer-a"), None).unwrap();
    assert!(set_task_target_head(
        &conn,
        tid,
        "ccccccc3333333",
        "owner",
        None,
        true,
        None,
        None,
        3000,
    )
    .unwrap());
    let after_agent = record_heartbeat_with_head(
        &conn,
        tid,
        "dev-owner-a",
        "peer-a",
        Some("fk-link-2"),
        Some("coding"),
        "coding",
        Some("ddddddd4444444"),
        Some("dev-owner-a"),
        false,
        Some("verifying"),
        None,
        Some(4000),
    )
    .unwrap();
    assert_eq!(after_agent["target_head"], "ccccccc3333333");
    assert_eq!(after_agent["target_head_source"], "human");
    assert_eq!(after_agent["target_head_stage"], "work");
    assert_eq!(after_agent["fork_id_host"], "dev-owner-a");

    // Clearing fork_id via transition keeps human target_head intact.
    let back_to_queue = transition_task(&conn, tid, "queued", "human", None, None, None).unwrap();
    assert!(back_to_queue["fork_id"].is_null());
    assert!(back_to_queue["fork_id_host"].is_null());
    assert!(back_to_queue["fork_id_at"].is_null());
    assert_eq!(back_to_queue["target_head"], "ccccccc3333333");
    assert_eq!(back_to_queue["target_head_source"], "human");
    assert_eq!(back_to_queue["target_head_stage"], "work");

    // Clearing fork_id via lease expiry also preserves human target_head.
    transition_task(&conn, tid, "dispatched", "human", None, Some("peer-a"), None).unwrap();
    record_heartbeat_with_head(
        &conn,
        tid,
        "dev-owner-a",
        "peer-a",
        Some("fk-link-3"),
        Some("coding"),
        "coding",
        None,
        Some("dev-owner-a"),
        false,
        None,
        None,
        Some(5000),
    )
    .unwrap();
    conn.execute(
        "UPDATE tasks SET lease_until = 5001 WHERE task_id = ?1",
        [tid],
    )
    .unwrap();
    let swept = sweep_expired_leases(&conn, Some(6000), None).unwrap();
    assert!(!swept.is_empty());
    let after_sweep = get_task(&conn, tid).unwrap().unwrap();
    assert!(after_sweep["fork_id"].is_null());
    assert!(after_sweep["fork_id_host"].is_null());
    assert!(after_sweep["fork_id_at"].is_null());
    assert_eq!(after_sweep["target_head"], "ccccccc3333333");
    assert_eq!(after_sweep["target_head_source"], "human");

    // Releasing a host's active task clears agent head/stage and preserves human head.
    let agent_task = create_task(
        &conn,
        &json!({
            "project_id": "proj-1",
            "area_id": "area-core",
            "title": "agent head task",
            "status": "running",
            "assignee_id": "peer-a",
            "fork_id": "fk-rel-1",
            "target_head": "eeeeeee5555555"
        }),
    )
    .unwrap();
    let atid = agent_task["task_id"].as_str().unwrap();
    conn.execute(
        "UPDATE tasks SET fork_id_host = 'dev-owner-a', fork_id_at = 7000, target_head_source = 'agent', target_head_host = 'dev-owner-a', target_head_at = 7000, target_head_stage = 'work' WHERE task_id = ?1",
        [atid],
    )
    .unwrap();
    let released = crate::db::release_host_tasks_tx(
        &conn,
        "dev-owner-a",
        None,
        None,
        "device_released",
        8000,
    )
    .unwrap();
    assert!(released >= 1);
    let after_rel = get_task(&conn, atid).unwrap().unwrap();
    assert!(after_rel["fork_id"].is_null());
    assert!(after_rel["fork_id_host"].is_null());
    assert!(after_rel["fork_id_at"].is_null());
    assert!(after_rel["target_head"].is_null());
    assert!(after_rel["target_head_stage"].is_null());

    // Agent cannot set target_head on verified or terminal tasks.
    transition_task(&conn, tid, "verified", "human", None, None, None).unwrap();
    assert!(!set_task_target_head(
        &conn,
        tid,
        "fffffff6666666",
        "peer-a",
        Some("dev-owner-a"),
        false,
        Some("verifying"),
        None,
        9000,
    )
    .unwrap());
    // Human may still update target_head on verified task.
    assert!(set_task_target_head(
        &conn,
        tid,
        "fffffff6666666",
        "owner",
        None,
        true,
        Some("verifying"),
        None,
        9001,
    )
    .unwrap());
    let final_t = get_task(&conn, tid).unwrap().unwrap();
    assert_eq!(final_t["target_head"], "fffffff6666666");
    assert_eq!(final_t["target_head_stage"], "verifying");

    // pt-source start commit A can be overwritten by agent moving to verifying with commit B,
    // and promoting the same commit from 'work' to 'verifying' updates target_head_stage.
    let pt_task = create_task(
        &conn,
        &json!({
            "project_id": "proj-1",
            "area_id": "area-core",
            "title": "pt start commit task",
            "status": "running",
            "assignee_id": "peer-a",
            "fork_id": "fk-pt-1",
            "created_by": "pt",
            "target_head": "11111110000000"
        }),
    )
    .unwrap();
    let pt_tid = pt_task["task_id"].as_str().unwrap();
    assert_eq!(pt_task["target_head_source"], "pt");
    assert_eq!(pt_task["target_head_stage"], "work");
    assert!(set_task_target_head(
        &conn,
        pt_tid,
        "22222220000000",
        "peer-a",
        Some("dev-owner-a"),
        false,
        Some("verifying"),
        None,
        9500,
    )
    .unwrap());
    let after_pt = get_task(&conn, pt_tid).unwrap().unwrap();
    assert_eq!(after_pt["target_head"], "22222220000000");
    assert_eq!(after_pt["target_head_source"], "agent");
    assert_eq!(after_pt["target_head_stage"], "verifying");

    // Same commit promoted from 'work' to 'verifying' updates stage even when hash is unchanged.
    let same_hash_task = create_task(
        &conn,
        &json!({
            "project_id": "proj-1",
            "area_id": "area-core",
            "title": "promote stage task",
            "status": "running",
            "assignee_id": "peer-a",
            "fork_id": "fk-stage-1",
            "created_by": "peer-a",
            "target_head": "33333330000000"
        }),
    )
    .unwrap();
    let stid = same_hash_task["task_id"].as_str().unwrap();
    assert_eq!(same_hash_task["target_head_source"], "agent");
    assert_eq!(same_hash_task["target_head_stage"], "work");
    transition_task(&conn, stid, "verifying", "peer-a", None, None, None).unwrap();
    assert!(set_task_target_head(
        &conn,
        stid,
        "33333330000000",
        "peer-a",
        None,
        false,
        None,
        None,
        9600,
    )
    .unwrap());
    assert_eq!(
        get_task(&conn, stid).unwrap().unwrap()["target_head_stage"],
        "verifying"
    );

    // Default create_task (human creator) records target_head_source = 'human' and stage = 'work'.
    let human_created = create_task(
        &conn,
        &json!({
            "project_id": "proj-1",
            "area_id": "area-core",
            "title": "human created head task",
            "status": "queued",
            "target_head": "44444440000000"
        }),
    )
    .unwrap();
    assert_eq!(human_created["target_head_source"], "human");
    assert_eq!(human_created["target_head_stage"], "work");
}

#[test]
fn test_scoped_fork_id_lookup_isolation_and_conflict() {
    let conn = setup_basic();
    conn.execute(
        "INSERT INTO people (person_id, display_name, status, created_at)
         VALUES ('p-alice', 'Alice', 'active', 1000),
                ('p-bob', 'Bob', 'active', 1000)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO devices (host_id, display_name, token_hash, status, created_at, person_id)
         VALUES ('dev-alice', 'Alice Mac', 'h1', 'active', 1000, 'p-alice'),
                ('dev-bob', 'Bob Mac', 'h2', 'active', 1000, 'p-bob')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
         VALUES ('peer-alice', 'dev-alice', 'codex', 'Alice Peer', 'coder', '[]', 2, 1, 1000),
                ('peer-bob', 'dev-bob', 'claude', 'Bob Peer', 'coder', '[]', 2, 1, 1000)",
        [],
    )
    .unwrap();

    // Two active owner tasks sharing fork_id -> conflict visible to owner only.
    let t_own_1 = create_task(
        &conn,
        &json!({"project_id": "proj-1", "area_id": "area-core", "title": "owner 1", "status": "running", "assignee_id": "peer-a", "fork_id": "fk-shared"}),
    )
    .unwrap();
    let t_own_2 = create_task(
        &conn,
        &json!({"project_id": "proj-1", "area_id": "area-core", "title": "owner 2", "status": "verifying", "assignee_id": "peer-b", "fork_id": "fk-shared"}),
    )
    .unwrap();
    // Alice task with same fork_id via member device.
    let t_alice = create_task(
        &conn,
        &json!({"project_id": "proj-1", "area_id": "area-core", "title": "alice task", "status": "running", "assignee_id": "peer-alice", "fork_id": "fk-shared"}),
    )
    .unwrap();
    // Bob task with same fork_id via fork_id_host only.
    let t_bob = create_task(
        &conn,
        &json!({"project_id": "proj-1", "area_id": "area-core", "title": "bob task", "status": "running", "fork_id": "fk-shared"}),
    )
    .unwrap();
    conn.execute(
        "UPDATE tasks SET fork_id_host = 'dev-bob' WHERE task_id = ?1",
        [t_bob["task_id"].as_str().unwrap()],
    )
    .unwrap();
    // Terminal owner task should be excluded.
    create_task(
        &conn,
        &json!({"project_id": "proj-1", "area_id": "area-core", "title": "done owner", "status": "done", "assignee_id": "peer-a", "fork_id": "fk-shared"}),
    )
    .unwrap();
    // Verified owner task should be excluded.
    create_task(
        &conn,
        &json!({"project_id": "proj-1", "area_id": "area-core", "title": "verified owner", "status": "verified", "assignee_id": "peer-a", "fork_id": "fk-shared"}),
    )
    .unwrap();

    let owner_matches = find_tasks_by_fork_id_for_reporter(&conn, "fk-shared", None).unwrap();
    let owner_ids: HashSet<&str> = owner_matches
        .iter()
        .filter_map(|t| t["task_id"].as_str())
        .collect();
    assert_eq!(owner_ids.len(), 2);
    assert!(owner_ids.contains(t_own_1["task_id"].as_str().unwrap()));
    assert!(owner_ids.contains(t_own_2["task_id"].as_str().unwrap()));

    let alice_matches =
        find_tasks_by_fork_id_for_reporter(&conn, "fk-shared", Some("p-alice")).unwrap();
    assert_eq!(alice_matches.len(), 1);
    assert_eq!(alice_matches[0]["task_id"], t_alice["task_id"]);

    let bob_matches =
        find_tasks_by_fork_id_for_reporter(&conn, "fk-shared", Some("p-bob")).unwrap();
    assert_eq!(bob_matches.len(), 1);
    assert_eq!(bob_matches[0]["task_id"], t_bob["task_id"]);

    // Verify link_conflict inbox alert appears for owner group, not Alice/Bob singletons.
    let inbox = list_inbox(&conn, Some("proj-1")).unwrap();
    let conflicts: Vec<&Value> = inbox
        .iter()
        .filter(|i| i["kind"] == "link_conflict")
        .collect();
    assert_eq!(conflicts.len(), 1);
    let ids: HashSet<&str> = conflicts[0]["meta"]["conflicting_task_ids"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(ids, owner_ids);

    // Resolving one owner task leaves 1 active + 1 finished -> returns only the 1 active (no 409).
    transition_task(
        &conn,
        t_own_1["task_id"].as_str().unwrap(),
        "verified",
        "human",
        None,
        None,
        None,
    )
    .unwrap();
    let inbox_after = list_inbox(&conn, Some("proj-1")).unwrap();
    assert!(inbox_after.iter().all(|i| i["kind"] != "link_conflict"));
    let one_active = find_tasks_by_fork_id_for_reporter(&conn, "fk-shared", None).unwrap();
    assert_eq!(one_active.len(), 1);
    assert_eq!(one_active[0]["task_id"], t_own_2["task_id"]);

    // With 0 active matches, falls back to the latest finished task in the same owner scope.
    let f_old = create_task(
        &conn,
        &json!({"project_id": "proj-1", "area_id": "area-core", "title": "old done", "status": "done", "assignee_id": "peer-a", "fork_id": "fk-fin-only"}),
    )
    .unwrap();
    let f_mid = create_task(
        &conn,
        &json!({"project_id": "proj-1", "area_id": "area-core", "title": "mid cancelled", "status": "cancelled", "assignee_id": "peer-a", "fork_id": "fk-fin-only"}),
    )
    .unwrap();
    let f_latest = create_task(
        &conn,
        &json!({"project_id": "proj-1", "area_id": "area-core", "title": "latest verified", "status": "verified", "assignee_id": "peer-a", "fork_id": "fk-fin-only"}),
    )
    .unwrap();
    conn.execute(
        "UPDATE tasks SET updated_at = 1000 WHERE task_id = ?1",
        [f_old["task_id"].as_str().unwrap()],
    )
    .unwrap();
    conn.execute(
        "UPDATE tasks SET updated_at = 2000 WHERE task_id = ?1",
        [f_mid["task_id"].as_str().unwrap()],
    )
    .unwrap();
    conn.execute(
        "UPDATE tasks SET updated_at = 3000 WHERE task_id = ?1",
        [f_latest["task_id"].as_str().unwrap()],
    )
    .unwrap();
    // Finished task in Alice's scope with even newer updated_at must not leak to owner.
    let f_alice = create_task(
        &conn,
        &json!({"project_id": "proj-1", "area_id": "area-core", "title": "alice done", "status": "done", "assignee_id": "peer-alice", "fork_id": "fk-fin-only"}),
    )
    .unwrap();
    conn.execute(
        "UPDATE tasks SET updated_at = 9000 WHERE task_id = ?1",
        [f_alice["task_id"].as_str().unwrap()],
    )
    .unwrap();

    let fin_owner = find_tasks_by_fork_id_for_reporter(&conn, "fk-fin-only", None).unwrap();
    assert_eq!(fin_owner.len(), 1);
    assert_eq!(fin_owner[0]["task_id"], f_latest["task_id"]);
    assert_eq!(fin_owner[0]["status"], "verified");

    // Promote cancelled task to newest -> returns cancelled task.
    conn.execute(
        "UPDATE tasks SET updated_at = 4000 WHERE task_id = ?1",
        [f_mid["task_id"].as_str().unwrap()],
    )
    .unwrap();
    let fin_cancelled = find_tasks_by_fork_id_for_reporter(&conn, "fk-fin-only", None).unwrap();
    assert_eq!(fin_cancelled.len(), 1);
    assert_eq!(fin_cancelled[0]["task_id"], f_mid["task_id"]);
    assert_eq!(fin_cancelled[0]["status"], "cancelled");

    // Promote done task to newest -> returns done task.
    conn.execute(
        "UPDATE tasks SET updated_at = 5000 WHERE task_id = ?1",
        [f_old["task_id"].as_str().unwrap()],
    )
    .unwrap();
    let fin_done = find_tasks_by_fork_id_for_reporter(&conn, "fk-fin-only", None).unwrap();
    assert_eq!(fin_done.len(), 1);
    assert_eq!(fin_done[0]["task_id"], f_old["task_id"]);
    assert_eq!(fin_done[0]["status"], "done");
}

#[test]
fn test_evaluate_fork_id_link_rules_ga_through_ba() {
    let conn = setup_basic();
    let base_task = create_task(
        &conn,
        &json!({
            "project_id": "proj-1",
            "area_id": "area-core",
            "title": "rule check",
            "status": "verifying",
            "assignee_id": "peer-a",
            "fork_id": "fk-rules"
        }),
    )
    .unwrap();
    let tid = base_task["task_id"].as_str().unwrap();

    // 가: meaningful verifying-stage target_head mismatch -> false (even if fork_id_host matches!)
    conn.execute(
        "UPDATE tasks SET target_head = '1111111aaaaaaaa', target_head_stage = 'verifying', target_head_source = 'agent', fork_id_host = 'dev-owner-a', fork_id_at = 2000 WHERE task_id = ?1",
        [tid],
    )
    .unwrap();
    let t_ga = get_task(&conn, tid).unwrap().unwrap();
    assert!(!evaluate_fork_id_link_rule(
        &conn,
        &t_ga,
        "dev-owner-a",
        "2222222bbbbbbbb",
        Some(&format!("feat/{tid}")),
    )
    .unwrap());
    // Empty or no-code evidence head against meaningful verifying target_head -> false
    assert!(!evaluate_fork_id_link_rule(&conn, &t_ga, "dev-owner-a", "no-code", None).unwrap());
    assert!(!evaluate_fork_id_link_rule(&conn, &t_ga, "dev-owner-a", "", None).unwrap());

    // 나: meaningful target_head match (prefix or full) -> true
    assert!(evaluate_fork_id_link_rule(&conn, &t_ga, "dev-owner-b", "1111111", None).unwrap());
    assert!(
        evaluate_fork_id_link_rule(&conn, &t_ga, "dev-owner-b", "1111111aaaaaaaa", None).unwrap()
    );

    // Create-time/work-stage human-authored target_head does NOT trigger rule 가 (treated as
    // pre-verifying), while still protected from agent overwrite.
    conn.execute(
        "UPDATE tasks SET target_head = '1111111aaaaaaaa', target_head_stage = 'work', target_head_source = 'human', fork_id_host = 'dev-owner-a', fork_id_at = 2000 WHERE task_id = ?1",
        [tid],
    )
    .unwrap();
    assert!(!set_task_target_head(
        &conn,
        tid,
        "2222222bbbbbbbb",
        "peer-a",
        Some("dev-owner-a"),
        false,
        Some("verifying"),
        Some("agent"),
        2500,
    )
    .unwrap());
    let t_human_work = get_task(&conn, tid).unwrap().unwrap();
    assert_eq!(t_human_work["target_head"], "1111111aaaaaaaa");
    assert_eq!(t_human_work["target_head_source"], "human");
    assert_eq!(t_human_work["target_head_stage"], "work");
    assert!(evaluate_fork_id_link_rule(
        &conn,
        &t_human_work,
        "dev-owner-a",
        "2222222bbbbbbbb",
        Some(&format!("feat/{tid}")),
    )
    .unwrap());
    assert!(!evaluate_fork_id_link_rule(
        &conn,
        &t_human_work,
        "dev-owner-b",
        "2222222bbbbbbbb",
        Some("feat/unrelated-branch"),
    )
    .unwrap());

    // Verifying-stage human-authored target_head mismatch DOES trigger rule 가.
    conn.execute(
        "UPDATE tasks SET target_head_stage = 'verifying' WHERE task_id = ?1",
        [tid],
    )
    .unwrap();
    let t_human_verifying = get_task(&conn, tid).unwrap().unwrap();
    assert!(!evaluate_fork_id_link_rule(
        &conn,
        &t_human_verifying,
        "dev-owner-a",
        "2222222bbbbbbbb",
        Some(&format!("feat/{tid}")),
    )
    .unwrap());

    // Earlier-stage ('work' / NULL) non-human target_head mismatch does NOT trigger rule 가;
    // equal head still satisfies rule 나, and mismatch falls through to 다–바.
    for (stage_sql, source_sql) in [("'work'", "'agent'"), ("'work'", "'pt'"), ("NULL", "NULL")] {
        conn.execute(
            &format!(
                "UPDATE tasks SET target_head = '1111111aaaaaaaa', target_head_stage = {stage_sql}, target_head_source = {source_sql}, fork_id_host = 'dev-owner-a', fork_id_at = 2000 WHERE task_id = ?1"
            ),
            [tid],
        )
        .unwrap();
        let t_work = get_task(&conn, tid).unwrap().unwrap();
        assert!(evaluate_fork_id_link_rule(&conn, &t_work, "dev-owner-b", "1111111", None).unwrap());
        // Mismatch falls through to rule 다 (fork_id_host matches dev-owner-a -> true).
        assert!(evaluate_fork_id_link_rule(
            &conn,
            &t_work,
            "dev-owner-a",
            "2222222bbbbbbbb",
            None,
        )
        .unwrap());
        // Mismatch from another host with no matching 다/라/마 falls through to rule 바 (false).
        assert!(!evaluate_fork_id_link_rule(
            &conn,
            &t_work,
            "dev-owner-b",
            "2222222bbbbbbbb",
            Some("feat/unrelated-branch"),
        )
        .unwrap());
    }

    // Clear target_head to "no-code" so rules 다–바 apply.
    conn.execute(
        "UPDATE tasks SET target_head = 'no-code', fork_id_host = 'dev-owner-a', fork_id_at = 2000 WHERE task_id = ?1",
        [tid],
    )
    .unwrap();
    let t_da = get_task(&conn, tid).unwrap().unwrap();
    // 다: fork_id_host == reporter_host_id -> true
    assert!(evaluate_fork_id_link_rule(&conn, &t_da, "dev-owner-a", "no-code", None).unwrap());

    // 라: human assignment to reporter_host_id with fork_id_at >= assigned_at -> true
    conn.execute(
        "UPDATE tasks SET fork_id_host = NULL, fork_id_at = 2000 WHERE task_id = ?1",
        [tid],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task_audit (task_id, at, actor, event, detail)
         VALUES (?1, 1500, 'human', 'assigned', ?2)",
        rusqlite::params![tid, json!({"assignee_id": "peer-b"}).to_string()],
    )
    .unwrap();
    let t_ra = get_task(&conn, tid).unwrap().unwrap();
    assert!(evaluate_fork_id_link_rule(&conn, &t_ra, "dev-owner-b", "no-code", None).unwrap());
    assert!(!evaluate_fork_id_link_rule(&conn, &t_ra, "dev-owner-a", "no-code", None).unwrap());

    // Earlier fork_id_at (< assigned_at) does not satisfy rule 라.
    conn.execute(
        "UPDATE tasks SET fork_id_at = 1000 WHERE task_id = ?1",
        [tid],
    )
    .unwrap();
    let t_ra_old = get_task(&conn, tid).unwrap().unwrap();
    assert!(!evaluate_fork_id_link_rule(&conn, &t_ra_old, "dev-owner-b", "", None).unwrap());

    // 마: evidence_branch contains full task_id -> true (and rejects partial prefix collision)
    assert!(evaluate_fork_id_link_rule(
        &conn,
        &t_ra_old,
        "dev-owner-a",
        "",
        Some(&format!("feat/{tid}-followup")),
    )
    .unwrap());
    assert!(!evaluate_fork_id_link_rule(
        &conn,
        &t_ra_old,
        "dev-owner-a",
        "",
        Some(&format!("feat/{tid}EXTRA")),
    )
    .unwrap());

    // 바: otherwise -> false
    assert!(!evaluate_fork_id_link_rule(
        &conn,
        &t_ra_old,
        "dev-owner-a",
        "",
        Some("feat/unrelated-branch"),
    )
    .unwrap());
}

#[test]
fn test_unconfirmed_evidence_inbox_dismiss_and_confirm() {
    let conn = setup_basic();
    let ev_dir = temp_evidence_dir("pending");
    let task = create_task(
        &conn,
        &json!({
            "project_id": "proj-1",
            "area_id": "area-core",
            "title": "pending link task",
            "status": "running",
            "assignee_id": "peer-a",
            "fork_id": "fk-pend-1"
        }),
    )
    .unwrap();
    let tid = task["task_id"].as_str().unwrap();
    let device = json!({"host_id": "dev-owner-b", "person_id": null});
    let payload = json!({
        "task_id": tid,
        "fork_id": "fk-pend-1",
        "target_head": "1234567abcdef",
        "reporter_peer_id": "peer-b",
        "verdict": {
            "fork_id": "fk-pend-1",
            "target_head": "1234567abcdef",
            "decision": "pass",
            "producer_model": "claude-sonnet-4",
            "merge_danger": {"door": "two-way", "blast_radius": "small"},
            "checked_commands": ["cargo test"],
            "artifacts": ["stdout"]
        }
    });

    let stored = store_unconfirmed_evidence(
        &conn,
        &payload,
        &device,
        "fk-pend-1",
        "1234567abcdef",
        "pass",
        &ev_dir,
        5000,
    )
    .unwrap();
    assert_eq!(evidence_result_status_code(&stored), 200);
    assert_eq!(stored["valid"], false);
    assert_eq!(stored["reject_reason"], "link_unconfirmed");
    assert_eq!(stored["pending_link_confirmation"], true);
    assert_eq!(stored["task_status"], "verifying");
    let eid = stored["evidence_id"].as_str().unwrap().to_string();

    // Task stays verifying and reworks is not incremented.
    let t_after = get_task(&conn, tid).unwrap().unwrap();
    assert_eq!(t_after["status"], "verifying");
    assert_eq!(t_after["reworks"], 0);

    // Idempotent retry returns 200 with same evidence_id.
    let retry = store_unconfirmed_evidence(
        &conn,
        &payload,
        &device,
        "fk-pend-1",
        "1234567abcdef",
        "pass",
        &ev_dir,
        5001,
    )
    .unwrap();
    assert_eq!(retry["idempotent"], true);
    assert_eq!(retry["evidence_id"], eid);
    assert_eq!(evidence_result_status_code(&retry), 200);

    // list_pending_link_evidence includes parsed payload.
    let pending = list_pending_link_evidence(&conn, tid).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["evidence_id"], eid);
    assert_eq!(pending[0]["payload"]["verdict"]["decision"], "pass");

    // Mark tid overdue so check_task would fire if link_unconfirmed did not suppress it.
    conn.execute(
        "UPDATE tasks SET lease_until = 1 WHERE task_id = ?1",
        [tid],
    )
    .unwrap();

    // Inbox surfaces link_unconfirmed and suppresses check_task for the same task_id.
    let inbox = list_inbox(&conn, Some("proj-1")).unwrap();
    let item = inbox
        .iter()
        .find(|i| i["kind"] == "link_unconfirmed")
        .expect("link_unconfirmed inbox item");
    assert_eq!(item["severity"], "warn");
    assert_eq!(item["meta"]["task_id"], tid);
    assert_eq!(item["meta"]["evidence_id"], eid);
    assert_eq!(item["meta"]["reporter_host_id"], "dev-owner-b");
    assert_eq!(item["meta"]["fork_id"], "fk-pend-1");
    assert!(inbox
        .iter()
        .all(|i| !(i["kind"] == "check_task" && i["ref_id"] == tid)));

    // Multiple link_unconfirmed rows for the same (task_id, fork_id) emit only the newest one.
    let payload_dup = json!({
        "task_id": tid,
        "idempotency_key": "idem-dup-newer",
        "fork_id": "fk-pend-1",
        "target_head": "1234567abcdef",
        "verdict": {
            "fork_id": "fk-pend-1",
            "target_head": "1234567abcdef",
            "decision": "pass",
            "producer_model": "claude-sonnet-4"
        }
    });
    let stored_dup = store_unconfirmed_evidence(
        &conn,
        &payload_dup,
        &device,
        "fk-pend-1",
        "1234567abcdef",
        "pass",
        &ev_dir,
        5500,
    )
    .unwrap();
    let eid_dup = stored_dup["evidence_id"].as_str().unwrap().to_string();
    let other_verifying = create_task(
        &conn,
        &json!({
            "project_id": "proj-1",
            "area_id": "area-core",
            "title": "other verifying task",
            "status": "verifying",
            "assignee_id": "peer-a",
            "lease_until": 1
        }),
    )
    .unwrap();
    let other_tid = other_verifying["task_id"].as_str().unwrap();

    let inbox_dedup = list_inbox(&conn, Some("proj-1")).unwrap();
    let unconf_items: Vec<&Value> = inbox_dedup
        .iter()
        .filter(|i| i["kind"] == "link_unconfirmed" && i["meta"]["task_id"] == tid)
        .collect();
    assert_eq!(unconf_items.len(), 1);
    assert_eq!(unconf_items[0]["meta"]["evidence_id"], eid_dup);
    assert!(inbox_dedup
        .iter()
        .all(|i| !(i["kind"] == "check_task" && i["ref_id"] == tid)));
    assert!(inbox_dedup
        .iter()
        .any(|i| i["kind"] == "check_task" && i["ref_id"] == other_tid));

    // Dismiss the newer duplicate first so the older row becomes visible again, then dismiss it.
    dismiss_unconfirmed_evidence(&conn, tid, &eid_dup, "owner", 5600).unwrap();

    // Dismissing leaves task verifying, sets reviewer metadata, and clears inbox item.
    let dismissed = dismiss_unconfirmed_evidence(&conn, tid, &eid, "owner", 6000).unwrap();
    assert_eq!(dismissed["reject_reason"], "link_dismissed");
    assert_eq!(dismissed["link_reviewed_by"], "owner");
    assert_eq!(dismissed["link_reviewed_at"], 6000);
    assert_eq!(get_task(&conn, tid).unwrap().unwrap()["status"], "verifying");
    let ev_row = get_evidence(&conn, &eid).unwrap().unwrap();
    assert_eq!(ev_row["reject_reason"], "link_dismissed");
    assert_eq!(ev_row["link_reviewed_by"], "owner");
    assert!(list_pending_link_evidence(&conn, tid).unwrap().is_empty());
    assert!(list_inbox(&conn, Some("proj-1"))
        .unwrap()
        .iter()
        .all(|i| i["kind"] != "link_unconfirmed"));

    // Confirming a second pending evidence row marks valid=1 and clears inbox item.
    let payload2 = json!({
        "task_id": tid,
        "idempotency_key": "idem-second",
        "fork_id": "fk-pend-1",
        "target_head": "8901234abcdef",
        "verdict": {
            "fork_id": "fk-pend-1",
            "target_head": "8901234abcdef",
            "decision": "pass",
            "producer_model": "claude-sonnet-4"
        }
    });
    let stored2 = store_unconfirmed_evidence(
        &conn,
        &payload2,
        &device,
        "fk-pend-1",
        "8901234abcdef",
        "pass",
        &ev_dir,
        7000,
    )
    .unwrap();
    let eid2 = stored2["evidence_id"].as_str().unwrap();
    assert!(list_inbox(&conn, Some("proj-1"))
        .unwrap()
        .iter()
        .any(|i| i["kind"] == "link_unconfirmed" && i["meta"]["evidence_id"] == eid2));
    let confirmed = mark_unconfirmed_evidence_confirmed(&conn, tid, eid2, "owner", 8000).unwrap();
    assert_eq!(confirmed["valid"], true);
    assert!(confirmed["reject_reason"].is_null());
    assert_eq!(confirmed["link_reviewed_by"], "owner");
    assert!(list_inbox(&conn, Some("proj-1"))
        .unwrap()
        .iter()
        .all(|i| i["kind"] != "link_unconfirmed"));

    // Also disappears when task leaves verifying.
    let payload3 = json!({
        "task_id": tid,
        "idempotency_key": "idem-third",
        "fork_id": "fk-pend-1",
        "target_head": "9999999abcdef",
        "verdict": {"decision": "pass"}
    });
    store_unconfirmed_evidence(
        &conn,
        &payload3,
        &device,
        "fk-pend-1",
        "9999999abcdef",
        "pass",
        &ev_dir,
        8500,
    )
    .unwrap();
    transition_task(&conn, tid, "done", "human", None, None, None).unwrap();
    assert!(list_inbox(&conn, Some("proj-1"))
        .unwrap()
        .iter()
        .all(|i| i["kind"] != "link_unconfirmed"));

    let _ = std::fs::remove_dir_all(&ev_dir);
}

#[test]
fn test_ingest_evidence_skips_mismatch_only_for_pre_verifying_non_human_head() {
    let conn = setup_basic();
    let ev_dir = temp_evidence_dir("head_stage_mismatch");
    let dev_b = create_device(
        &conn,
        &json!({"host_id": "dev-verifier", "display_name": "Verifier"}),
    )
    .unwrap();
    let token_b = dev_b["token"].as_str().unwrap().to_string();

    let make_payload = |tid: &str, fork_id: &str, idem: &str| {
        json!({
            "task_id": tid,
            "idempotency_key": idem,
            "fork_id": fork_id,
            "target_head": "bbbbbbb2222222",
            "reporter_peer_id": "peer-b",
            "verdict": {
                "fork_id": fork_id,
                "target_head": "bbbbbbb2222222",
                "decision": "pass",
                "producer_model": "claude-sonnet-4",
                "merge_danger": {"door": "two-way", "blast_radius": "small"},
                "checked_commands": ["cargo test"],
                "artifacts": ["stdout"]
            }
        })
    };

    // work + non-human ('agent', 'pt'): must NOT fail with target_head_mismatch.
    for (idx, source) in ["agent", "pt"].iter().enumerate() {
        let fork_id = format!("fk-work-ok-{idx}");
        let task = create_task(
            &conn,
            &json!({
                "project_id": "proj-1",
                "area_id": "area-core",
                "title": format!("work {source} head"),
                "status": "verifying",
                "assignee_id": "peer-a",
                "fork_id": fork_id,
                "target_head": "aaaaaaa1111111"
            }),
        )
        .unwrap();
        let tid = task["task_id"].as_str().unwrap();
        conn.execute(
            "UPDATE tasks SET target_head_stage = 'work', target_head_source = ?1 WHERE task_id = ?2",
            rusqlite::params![source, tid],
        )
        .unwrap();
        let res = ingest_evidence(
            &conn,
            &make_payload(tid, &fork_id, &format!("idem-work-ok-{idx}")),
            &token_b,
            &ev_dir,
            false,
            Some(9000 + idx as i64),
        )
        .unwrap();
        assert_eq!(res["valid"], json!(true), "source={source}: {res}");
        assert!(res["reject_reason"].is_null(), "source={source}: {res}");
        assert_eq!(evidence_result_status_code(&res), 200);
    }

    // work + human and verifying + human: must still block with 422 target_head_mismatch.
    for (idx, stage) in [Some("work"), Some("verifying")].iter().enumerate() {
        let fork_id = format!("fk-reject-human-{idx}");
        let task = create_task(
            &conn,
            &json!({
                "project_id": "proj-1",
                "area_id": "area-core",
                "title": format!("reject human {idx}"),
                "status": "verifying",
                "assignee_id": "peer-a",
                "fork_id": fork_id,
                "target_head": "aaaaaaa1111111"
            }),
        )
        .unwrap();
        let tid = task["task_id"].as_str().unwrap();
        conn.execute(
            "UPDATE tasks SET target_head_stage = ?1, target_head_source = 'human' WHERE task_id = ?2",
            rusqlite::params![stage, tid],
        )
        .unwrap();
        let res = ingest_evidence(
            &conn,
            &make_payload(tid, &fork_id, &format!("idem-reject-human-{idx}")),
            &token_b,
            &ev_dir,
            false,
            Some(9100 + idx as i64),
        )
        .unwrap();
        assert_eq!(res["valid"], json!(false), "stage={stage:?}: {res}");
        assert_eq!(
            res["reject_reason"],
            json!("target_head_mismatch"),
            "stage={stage:?}: {res}"
        );
        assert_eq!(res["task_status"], json!("blocked"), "stage={stage:?}: {res}");
        assert!(res["auto_thread_id"].is_string(), "stage={stage:?}: {res}");
        assert_eq!(evidence_result_status_code(&res), 422);
    }

    // verifying + non-human ('agent') and legacy (NULL, NULL): non-blocking mismatch keeps verifying.
    for (idx, (stage, source)) in [(Some("verifying"), Some("agent")), (None, None)]
        .iter()
        .enumerate()
    {
        let fork_id = format!("fk-nonblock-{idx}");
        let task = create_task(
            &conn,
            &json!({
                "project_id": "proj-1",
                "area_id": "area-core",
                "title": format!("nonblock {idx}"),
                "status": "verifying",
                "assignee_id": "peer-a",
                "fork_id": fork_id,
                "target_head": "aaaaaaa1111111"
            }),
        )
        .unwrap();
        let tid = task["task_id"].as_str().unwrap();
        conn.execute(
            "UPDATE tasks SET target_head_stage = ?1, target_head_source = ?2 WHERE task_id = ?3",
            rusqlite::params![stage, source, tid],
        )
        .unwrap();
        let res = ingest_evidence(
            &conn,
            &make_payload(tid, &fork_id, &format!("idem-nonblock-{idx}")),
            &token_b,
            &ev_dir,
            false,
            Some(9150 + idx as i64),
        )
        .unwrap();
        assert_eq!(
            res["valid"],
            json!(false),
            "stage={stage:?} source={source:?}: {res}"
        );
        assert_eq!(
            res["reject_reason"],
            json!("target_head_mismatch"),
            "stage={stage:?} source={source:?}: {res}"
        );
        assert_eq!(res["non_blocking"], json!(true), "{res}");
        assert_eq!(res["task_status"], json!("verifying"), "{res}");
        assert!(res["auto_thread_id"].is_null(), "{res}");
        assert_eq!(evidence_result_status_code(&res), 422);
    }

    let _ = std::fs::remove_dir_all(&ev_dir);
}

fn make_verdict_payload(tid: &str, fork_id: &str, head: &str, decision: &str, idem: &str) -> Value {
    json!({
        "task_id": tid,
        "idempotency_key": idem,
        "fork_id": fork_id,
        "target_head": head,
        "reporter_peer_id": "peer-b",
        "verdict": {
            "fork_id": fork_id,
            "target_head": head,
            "decision": decision,
            "producer_model": "claude-sonnet-4",
            "merge_danger": {"door": "two-way", "blast_radius": "small"},
            "checked_commands": ["cargo test"],
            "artifacts": ["stdout"]
        }
    })
}

fn count_task_threads(conn: &rusqlite::Connection, task_id: &str) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM threads WHERE task_id = ?1",
        [task_id],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn test_rework_from_verifying_lowers_stage_and_second_round_pass_verifies() {
    let conn = setup_basic();
    let ev_dir = temp_evidence_dir("rework_stage_downgrade");
    let dev_b = create_device(
        &conn,
        &json!({"host_id": "dev-verifier", "display_name": "Verifier"}),
    )
    .unwrap();
    let token_b = dev_b["token"].as_str().unwrap().to_string();

    let task = create_task(
        &conn,
        &json!({
            "project_id": "proj-1",
            "area_id": "area-core",
            "title": "rework stage downgrade",
            "status": "verifying",
            "assignee_id": "peer-a",
            "fork_id": "fk-rework-stage",
            "target_head": "aaaaaaa1111111"
        }),
    )
    .unwrap();
    let tid = task["task_id"].as_str().unwrap();
    conn.execute(
        "UPDATE tasks
         SET target_head_source = 'agent',
             target_head_stage = 'verifying',
             fork_id_host = 'dev-owner-a',
             fork_id_at = 1000
         WHERE task_id = ?1",
        [tid],
    )
    .unwrap();

    // First round: rework on commit A lowers stage to 'work' while keeping target_head = A.
    let rework_res = ingest_evidence(
        &conn,
        &make_verdict_payload(tid, "fk-rework-stage", "aaaaaaa1111111", "rework", "idem-rw-1"),
        &token_b,
        &ev_dir,
        false,
        Some(9200),
    )
    .unwrap();
    assert_eq!(rework_res["valid"], json!(true));
    assert_eq!(rework_res["task_status"], json!("running"));

    let after_rework = get_task(&conn, tid).unwrap().unwrap();
    assert_eq!(after_rework["status"], json!("running"));
    assert_eq!(after_rework["target_head"], json!("aaaaaaa1111111"));
    assert_eq!(after_rework["target_head_stage"], json!("work"));
    assert_eq!(after_rework["target_head_source"], json!("agent"));

    // Returning to verifying without updating target_head emits the hint and allows rule 다.
    let back_verifying =
        transition_task(&conn, tid, "verifying", "peer-a", None, None, None).unwrap();
    assert!(needs_target_head_hint(&back_verifying));
    assert!(evaluate_fork_id_link_rule(
        &conn,
        &back_verifying,
        "dev-owner-a",
        "bbbbbbb2222222",
        None,
    )
    .unwrap());

    // Second round: pass on commit B verifies cleanly.
    let pass_res = ingest_evidence(
        &conn,
        &make_verdict_payload(tid, "fk-rework-stage", "bbbbbbb2222222", "pass", "idem-rw-2"),
        &token_b,
        &ev_dir,
        false,
        Some(9201),
    )
    .unwrap();
    assert_eq!(pass_res["valid"], json!(true), "{pass_res}");
    assert_eq!(pass_res["task_status"], json!("verified"), "{pass_res}");
    assert!(pass_res["reject_reason"].is_null());

    let _ = std::fs::remove_dir_all(&ev_dir);
}

#[test]
fn test_fail_from_verifying_lowers_stage_only_for_non_human_source() {
    let conn = setup_basic();
    let ev_dir = temp_evidence_dir("fail_stage_downgrade");
    let dev_b = create_device(
        &conn,
        &json!({"host_id": "dev-verifier", "display_name": "Verifier"}),
    )
    .unwrap();
    let token_b = dev_b["token"].as_str().unwrap().to_string();

    for (idx, (source, expected_stage)) in [
        ("agent", "work"),
        ("pt", "work"),
        ("human", "verifying"),
    ]
    .iter()
    .enumerate()
    {
        let fork_id = format!("fk-fail-stage-{idx}");
        let task = create_task(
            &conn,
            &json!({
                "project_id": "proj-1",
                "area_id": "area-core",
                "title": format!("fail stage {source}"),
                "status": "verifying",
                "assignee_id": "peer-a",
                "fork_id": fork_id,
                "target_head": "aaaaaaa1111111"
            }),
        )
        .unwrap();
        let tid = task["task_id"].as_str().unwrap();
        conn.execute(
            "UPDATE tasks SET target_head_source = ?1, target_head_stage = 'verifying' WHERE task_id = ?2",
            rusqlite::params![source, tid],
        )
        .unwrap();

        let res = ingest_evidence(
            &conn,
            &make_verdict_payload(tid, &fork_id, "aaaaaaa1111111", "fail", &format!("idem-fail-{idx}")),
            &token_b,
            &ev_dir,
            false,
            Some(9300 + idx as i64),
        )
        .unwrap();
        assert_eq!(res["task_status"], json!("blocked"));

        let after = get_task(&conn, tid).unwrap().unwrap();
        assert_eq!(after["target_head"], json!("aaaaaaa1111111"));
        assert_eq!(after["target_head_stage"], json!(expected_stage), "source={source}");
    }

    let _ = std::fs::remove_dir_all(&ev_dir);
}

#[test]
fn test_human_transition_verifying_to_running_lowers_stage_only_for_non_human_source() {
    let conn = setup_basic();

    for (idx, (source, expected_stage)) in [
        ("agent", "work"),
        ("pt", "work"),
        ("human", "verifying"),
    ]
    .iter()
    .enumerate()
    {
        let task = create_task(
            &conn,
            &json!({
                "project_id": "proj-1",
                "area_id": "area-core",
                "title": format!("transition stage {source}"),
                "status": "verifying",
                "assignee_id": "peer-a",
                "fork_id": format!("fk-tr-stage-{idx}"),
                "target_head": "aaaaaaa1111111"
            }),
        )
        .unwrap();
        let tid = task["task_id"].as_str().unwrap();
        conn.execute(
            "UPDATE tasks SET target_head_source = ?1, target_head_stage = 'verifying' WHERE task_id = ?2",
            rusqlite::params![source, tid],
        )
        .unwrap();

        let after = transition_task(&conn, tid, "running", "human", None, None, None).unwrap();
        assert_eq!(after["status"], json!("running"));
        assert_eq!(after["target_head"], json!("aaaaaaa1111111"));
        assert_eq!(
            after["target_head_stage"],
            json!(expected_stage),
            "source={source}"
        );

        // Moving back to queued keeps the existing clear rule for non-human sources.
        let queued = transition_task(&conn, tid, "queued", "human", None, None, None).unwrap();
        if *source == "human" {
            assert_eq!(queued["target_head"], json!("aaaaaaa1111111"));
            assert_eq!(queued["target_head_stage"], json!("verifying"));
        } else {
            assert!(queued["target_head"].is_null());
            assert!(queued["target_head_stage"].is_null());
        }
    }
}

#[test]
fn test_late_rework_on_verified_task_lowers_stage_for_non_human_source() {
    let conn = setup_basic();
    let ev_dir = temp_evidence_dir("late_rework_verified");
    let dev_b = create_device(
        &conn,
        &json!({"host_id": "dev-verifier", "display_name": "Verifier"}),
    )
    .unwrap();
    let token_b = dev_b["token"].as_str().unwrap().to_string();

    for (idx, (source, expected_stage)) in [("agent", "work"), ("human", "verifying")]
        .iter()
        .enumerate()
    {
        let fork_id = format!("fk-late-rw-{idx}");
        let task = create_task(
            &conn,
            &json!({
                "project_id": "proj-1",
                "area_id": "area-core",
                "title": format!("late rework {source}"),
                "status": "verified",
                "assignee_id": "peer-a",
                "fork_id": fork_id,
                "target_head": "aaaaaaa1111111"
            }),
        )
        .unwrap();
        let tid = task["task_id"].as_str().unwrap();
        conn.execute(
            "UPDATE tasks SET target_head_source = ?1, target_head_stage = 'verifying' WHERE task_id = ?2",
            rusqlite::params![source, tid],
        )
        .unwrap();

        let res = ingest_evidence(
            &conn,
            &make_verdict_payload(tid, &fork_id, "aaaaaaa1111111", "rework", &format!("idem-late-rw-{idx}")),
            &token_b,
            &ev_dir,
            false,
            Some(9400 + idx as i64),
        )
        .unwrap();
        assert_eq!(res["valid"], json!(true));
        assert_eq!(res["task_status"], json!("running"));

        let after = get_task(&conn, tid).unwrap().unwrap();
        assert_eq!(after["status"], json!("running"));
        assert_eq!(after["target_head"], json!("aaaaaaa1111111"));
        assert_eq!(after["target_head_stage"], json!(expected_stage), "source={source}");
    }

    let _ = std::fs::remove_dir_all(&ev_dir);
}

#[test]
fn test_ingest_mismatch_non_human_verifying_stays_verifying_without_thread() {
    let conn = setup_basic();
    let ev_dir = temp_evidence_dir("mismatch_non_blocking");
    let dev_b = create_device(
        &conn,
        &json!({"host_id": "dev-verifier", "display_name": "Verifier"}),
    )
    .unwrap();
    let token_b = dev_b["token"].as_str().unwrap().to_string();

    let expected_head = "aaaaaaa1111111";
    let got_head = "bbbbbbb2222222";
    let expected_msg = format!(
        "넘긴 커밋은 {expected_head}인데 {got_head}를 확인했어요. {expected_head}를 확인하거나, 맡은 에이전트에게 새 커밋을 target_head로 알려 달라고 하세요."
    );

    for (idx, source) in ["agent", "pt"].iter().enumerate() {
        let fork_id = format!("fk-nb-msg-{idx}");
        let task = create_task(
            &conn,
            &json!({
                "project_id": "proj-1",
                "area_id": "area-core",
                "title": format!("non-blocking mismatch {source}"),
                "status": "verifying",
                "assignee_id": "peer-a",
                "fork_id": fork_id,
                "target_head": expected_head
            }),
        )
        .unwrap();
        let tid = task["task_id"].as_str().unwrap();
        conn.execute(
            "UPDATE tasks SET target_head_source = ?1, target_head_stage = 'verifying' WHERE task_id = ?2",
            rusqlite::params![source, tid],
        )
        .unwrap();

        let res = ingest_evidence(
            &conn,
            &make_verdict_payload(tid, &fork_id, got_head, "pass", &format!("idem-nb-{idx}")),
            &token_b,
            &ev_dir,
            false,
            Some(9500 + idx as i64),
        )
        .unwrap();

        assert_eq!(res["ok"], json!(false));
        assert_eq!(res["valid"], json!(false));
        assert_eq!(res["reject_reason"], json!("target_head_mismatch"));
        assert_eq!(res["non_blocking"], json!(true));
        assert_eq!(res["task_status"], json!("verifying"));
        assert!(res["auto_thread_id"].is_null());
        assert_eq!(res["expected_target_head"], json!(expected_head));
        assert_eq!(res["got_target_head"], json!(got_head));
        assert_eq!(res["message"], json!(expected_msg));
        assert_eq!(evidence_result_status_code(&res), 422);

        let after = get_task(&conn, tid).unwrap().unwrap();
        assert_eq!(after["status"], json!("verifying"));
        assert_eq!(after["target_head"], json!(expected_head));
        assert_eq!(after["target_head_stage"], json!("verifying"));
        assert_eq!(count_task_threads(&conn, tid), 0);

        let ev_id = res["evidence_id"].as_str().unwrap();
        let stored = get_evidence(&conn, ev_id).unwrap().unwrap();
        assert_eq!(stored["valid"], json!(false));
        assert_eq!(stored["reject_reason"], json!("target_head_mismatch"));
    }

    let _ = std::fs::remove_dir_all(&ev_dir);
}

#[test]
fn test_ingest_mismatch_human_source_blocks_with_critical_thread() {
    let conn = setup_basic();
    let ev_dir = temp_evidence_dir("mismatch_human_blocking");
    let dev_b = create_device(
        &conn,
        &json!({"host_id": "dev-verifier", "display_name": "Verifier"}),
    )
    .unwrap();
    let token_b = dev_b["token"].as_str().unwrap().to_string();

    let task = create_task(
        &conn,
        &json!({
            "project_id": "proj-1",
            "area_id": "area-core",
            "title": "human mismatch blocking",
            "status": "verifying",
            "assignee_id": "peer-a",
            "fork_id": "fk-human-mm",
            "target_head": "aaaaaaa1111111"
        }),
    )
    .unwrap();
    let tid = task["task_id"].as_str().unwrap();
    conn.execute(
        "UPDATE tasks SET target_head_source = 'human', target_head_stage = 'verifying' WHERE task_id = ?1",
        [tid],
    )
    .unwrap();

    let res = ingest_evidence(
        &conn,
        &make_verdict_payload(tid, "fk-human-mm", "bbbbbbb2222222", "pass", "idem-human-mm"),
        &token_b,
        &ev_dir,
        false,
        Some(9600),
    )
    .unwrap();

    assert_eq!(res["ok"], json!(false));
    assert_eq!(res["valid"], json!(false));
    assert_eq!(res["reject_reason"], json!("target_head_mismatch"));
    assert_eq!(res["task_status"], json!("blocked"));
    assert!(res.get("non_blocking").is_none());
    let thread_id = res["auto_thread_id"].as_str().expect("blocker thread id");
    assert_eq!(evidence_result_status_code(&res), 422);

    let after = get_task(&conn, tid).unwrap().unwrap();
    assert_eq!(after["status"], json!("blocked"));

    let (kind, severity): (String, String) = conn
        .query_row(
            "SELECT kind, severity FROM threads WHERE thread_id = ?1",
            [thread_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(kind, "blocker");
    assert_eq!(severity, "critical");

    let _ = std::fs::remove_dir_all(&ev_dir);
}
