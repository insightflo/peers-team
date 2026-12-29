use super::*;
use crate::db::{
    create_device, evaluate_fork_id_link_rule, find_tasks_by_fork_id_for_reporter,
    is_meaningful_target_head, needs_target_head_hint, set_task_target_head, TARGET_HEAD_HINT,
};
use crate::evidence::{
    dismiss_unconfirmed_evidence, evidence_result_status_code, get_evidence,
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
        Some(2000),
    )
    .unwrap();
    assert_eq!(hb_same["fork_id_host"], "dev-owner-a");
    assert_eq!(hb_same["fork_id_at"], 1000);
    assert_eq!(hb_same["target_head"], "bbbbbbb2222222");
    let audits = list_task_audit(&conn, tid).unwrap();
    let head_update = audits
        .iter()
        .find(|a| a["event"] == "target_head_updated")
        .expect("target_head_updated audit");
    assert_eq!(head_update["detail"]["previous"], "aaaaaaa1111111");
    assert_eq!(head_update["detail"]["next"], "bbbbbbb2222222");
    assert_eq!(head_update["detail"]["source"], "agent");
    assert_eq!(head_update["detail"]["host_id"], "dev-owner-b");

    // Requeue clears fork_id metadata and agent-set target_head.
    let requeued = transition_task(&conn, tid, "requeued", "human", None, None, None).unwrap();
    assert!(requeued["fork_id"].is_null());
    assert!(requeued["fork_id_host"].is_null());
    assert!(requeued["fork_id_at"].is_null());
    assert!(requeued["target_head"].is_null());
    assert!(requeued["target_head_source"].is_null());
    assert!(requeued["target_head_host"].is_null());
    assert!(requeued["target_head_at"].is_null());

    // Human-set target_head cannot be overwritten by an agent and survives fork_id clear.
    transition_task(&conn, tid, "dispatched", "human", None, Some("peer-a"), None).unwrap();
    assert!(set_task_target_head(
        &conn,
        tid,
        "ccccccc3333333",
        "owner",
        None,
        true,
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
        Some(4000),
    )
    .unwrap();
    assert_eq!(after_agent["target_head"], "ccccccc3333333");
    assert_eq!(after_agent["target_head_source"], "human");
    assert_eq!(after_agent["fork_id_host"], "dev-owner-a");

    // Clearing fork_id via transition keeps human target_head intact.
    let back_to_queue = transition_task(&conn, tid, "queued", "human", None, None, None).unwrap();
    assert!(back_to_queue["fork_id"].is_null());
    assert!(back_to_queue["fork_id_host"].is_null());
    assert!(back_to_queue["fork_id_at"].is_null());
    assert_eq!(back_to_queue["target_head"], "ccccccc3333333");
    assert_eq!(back_to_queue["target_head_source"], "human");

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

    // Releasing a host's active task clears agent head and preserves human head.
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
        "UPDATE tasks SET fork_id_host = 'dev-owner-a', fork_id_at = 7000, target_head_source = 'agent', target_head_host = 'dev-owner-a', target_head_at = 7000 WHERE task_id = ?1",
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

    // Agent cannot set target_head on verified or terminal tasks.
    transition_task(&conn, tid, "verified", "human", None, None, None).unwrap();
    assert!(!set_task_target_head(
        &conn,
        tid,
        "fffffff6666666",
        "peer-a",
        Some("dev-owner-a"),
        false,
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
        9001,
    )
    .unwrap());
    assert_eq!(get_task(&conn, tid).unwrap().unwrap()["target_head"], "fffffff6666666");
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

    // Resolving one owner task removes link_conflict automatically.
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

    // 가: meaningful target_head mismatch -> false (even if fork_id_host matches!)
    conn.execute(
        "UPDATE tasks SET target_head = '1111111aaaaaaaa', fork_id_host = 'dev-owner-a', fork_id_at = 2000 WHERE task_id = ?1",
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
    // Empty or no-code evidence head against meaningful task target_head -> false
    assert!(!evaluate_fork_id_link_rule(&conn, &t_ga, "dev-owner-a", "no-code", None).unwrap());
    assert!(!evaluate_fork_id_link_rule(&conn, &t_ga, "dev-owner-a", "", None).unwrap());

    // 나: meaningful target_head match (prefix or full) -> true
    assert!(evaluate_fork_id_link_rule(&conn, &t_ga, "dev-owner-b", "1111111", None).unwrap());
    assert!(
        evaluate_fork_id_link_rule(&conn, &t_ga, "dev-owner-b", "1111111aaaaaaaa", None).unwrap()
    );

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

    // Inbox surfaces link_unconfirmed.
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
