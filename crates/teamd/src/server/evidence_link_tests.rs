//! Integration tests for evidence link confirmation, scoped `fork_id` lookup,
//! `target_head` re-evaluation, metadata write rules, and owner confirmation endpoints.

use super::*;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::OnceLock;

static LINK_TEST_COUNTER: AtomicU64 = AtomicU64::new(0);
static AGENT: OnceLock<ureq::Agent> = OnceLock::new();

fn http_agent() -> ureq::Agent {
    AGENT
        .get_or_init(|| {
            ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(30))
                .build()
        })
        .clone()
}

fn call_json(
    method: &str,
    url: &str,
    body: Option<Value>,
    bearer: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> (u16, Value) {
    let mut req = http_agent()
        .request(method, url)
        .set("Accept", "application/json");
    if let Some(tok) = bearer {
        req = req.set("Authorization", &format!("Bearer {tok}"));
    }
    for (k, v) in extra_headers {
        req = req.set(k, v);
    }
    let resp = match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    };
    match resp {
        Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
        Err(ureq::Error::Status(status, r)) => (status, r.into_json().unwrap_or(Value::Null)),
        Err(e) => panic!("HTTP {method} {url} failed: {e}"),
    }
}

struct TestHub {
    handle: Option<ServerHandle>,
    base: String,
    dir: PathBuf,
    owner_token: String,
    project_id: String,
    area_id: String,
}

impl Drop for TestHub {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.shutdown();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start_link_hub(require_sign_in: bool) -> TestHub {
    let seq = LINK_TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "teamd-evlink-test-{}-{seq}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("teamd.db");
    let conn = db::connect(&db_path).unwrap();
    db::init_db(&conn).unwrap();
    let _ = db::set_require_sign_in(&conn, require_sign_in);
    let project = db::create_project(
        &conn,
        &json!({
            "project_id": "proj-link",
            "name": "Evidence Link Project",
            "repo": "insightflo/peers-team",
        }),
    )
    .unwrap();
    let project_id = project["project_id"].as_str().unwrap().to_string();
    let area = db::create_area(
        &conn,
        &json!({
            "project_id": project_id,
            "name": "server",
            "scope_globs": ["crates/teamd/**"],
        }),
    )
    .unwrap();
    let area_id = area["area_id"].as_str().unwrap().to_string();
    db::approve_area(&conn, &area_id, "owner").unwrap();
    drop(conn);

    let cfg = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path,
        seed: false,
        evidence_dir: dir.join("evidence"),
        web_dir: None,
        public_url: Some("https://hub.example.test".to_string()),
        github_token: None,
        broker_url: None,
        broker_token: None,
        watchdog_sec: 0,
        github_sync_sec: 0,
        require_cross_device: false,
        sse_keepalive_sec: 2,
        trust_proxy_headers: false,
        auth: AuthConfig::default(),
        relay_url: None,
        relay_key_file: None,
        ..ServerConfig::default()
    };
    let server = TeamServer::bind(cfg).unwrap();
    let handle = server.serve_in_background();
    let base = format!("http://{}", handle.addr());
    let owner_token = std::fs::read_to_string(dir.join(crate::auth::LOCAL_ACCESS_TOKEN_FILE))
        .expect("read local access token")
        .trim()
        .to_string();
    TestHub {
        handle: Some(handle),
        base,
        dir,
        owner_token,
        project_id,
        area_id,
    }
}

fn create_device_token(hub: &TestHub, host_id: &str) -> String {
    let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
    let dev = db::create_device(
        &conn,
        &json!({"host_id": host_id, "display_name": host_id}),
    )
    .unwrap();
    dev["token"].as_str().unwrap().to_string()
}

fn create_member_with_device(hub: &TestHub, name: &str, host_id: &str) -> (String, String) {
    let (s, inv) = call_json(
        "POST",
        &format!("{}/api/people/invite", hub.base),
        Some(json!({"display_name": name, "project_ids": [hub.project_id]})),
        Some(&hub.owner_token),
        &[],
    );
    assert_eq!(s, 201, "invite {name} failed: {inv:?}");
    let (s, joined) = call_json(
        "POST",
        &format!("{}/join/redeem", hub.base),
        Some(json!({
            "code": inv["code"].as_str().unwrap_or(""),
            "computer_name": host_id,
        })),
        None,
        &[],
    );
    assert_eq!(s, 201, "redeem {name} failed: {joined:?}");
    (
        joined["person_id"].as_str().unwrap().to_string(),
        joined["token"].as_str().unwrap().to_string(),
    )
}

fn create_task(hub: &TestHub, title: &str) -> String {
    let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
    let t = db::create_task(
        &conn,
        &json!({
            "project_id": hub.project_id,
            "area_id": hub.area_id,
            "title": title,
            "created_by": "human",
        }),
    )
    .unwrap();
    t["task_id"].as_str().unwrap().to_string()
}

fn mcp_call(base: &str, token: &str, tool: &str, arguments: Value) -> (u16, Value) {
    call_json(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": tool,
                "arguments": arguments,
            }
        })),
        Some(token),
        &[],
    )
}

fn pass_payload_fork_only(fork_id: &str, target_head: &str, branch: Option<&str>) -> Value {
    let mut obj = json!({
        "fork_id": fork_id,
        "assignee_model": "anthropic/claude-coder",
        "verdict": {
            "target_head": target_head,
            "decision": "pass",
            "producer_model": "google/gemini-verifier",
            "checked_commands": ["cargo test -p teamd"],
            "artifacts": ["test.log"],
            "merge_danger": {"door": "two-way", "blast_radius": "server route"},
        }
    });
    if let Some(b) = branch {
        obj["branch"] = json!(b);
    }
    obj
}

fn list_inbox(hub: &TestHub) -> Vec<Value> {
    let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
    db::list_inbox(&conn, Some(&hub.project_id)).unwrap()
}

fn task_status(hub: &TestHub, task_id: &str) -> String {
    let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
    db::get_task(&conn, task_id)
        .unwrap()
        .unwrap()["status"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn fork_link_rules_c_d_b_e_verify_directly() {
    let hub = start_link_hub(false);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");

    // Rule 다: device-assigned task claimed by agent on checker's device, fork_id recorded there.
    // To satisfy independent check, coder builds & hands over on dev-coder, while task records
    // fork_id_host = dev-checker via direct metadata (matching rule 다 for dev-checker).
    let t_rule_c = create_task(&hub, "rule c task");
    let (s, _) = mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_rule_c}));
    assert_eq!(s, 200);
    let (s, _) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_rule_c, "status": "verifying"}),
    );
    assert_eq!(s, 200);
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE tasks SET fork_id = 'fk-rule-c', fork_id_host = 'dev-checker', fork_id_at = ?1 WHERE task_id = ?2",
            rusqlite::params![db::now_ms(), &t_rule_c],
        )
        .unwrap();
    }
    let (s, body) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-rule-c", "aaa1111222233334", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "rule c should verify: {body:?}");
    assert_eq!(body["task_id"], t_rule_c);
    assert_eq!(body["task_status"], "verified");

    // Rule 라: human assigns task to checker's device, fork_id recorded after assignment.
    let t_rule_d = create_task(&hub, "rule d task");
    let (s, _) = mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_rule_d}));
    assert_eq!(s, 200);
    let (s, _) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_rule_d, "status": "verifying"}),
    );
    assert_eq!(s, 200);
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let now = db::now_ms();
        conn.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail) VALUES (?1, ?2, 'human', 'assigned', ?3)",
            rusqlite::params![&t_rule_d, now - 10, json!({"assignee_id": "dev-checker"}).to_string()],
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET fork_id = 'fk-rule-d', fork_id_at = ?1 WHERE task_id = ?2",
            rusqlite::params![now, &t_rule_d],
        )
        .unwrap();
    }
    let (s, body) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-rule-d", "bbb1111222233334", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "rule d should verify: {body:?}");
    assert_eq!(body["task_id"], t_rule_d);
    assert_eq!(body["task_status"], "verified");

    // Rule 나: agent-created task with fork_id + matching target_head.
    let (s, created_res) = mcp_call(
        &hub.base,
        &coder_tok,
        "create_task",
        json!({
            "project_id": hub.project_id,
            "area_id": hub.area_id,
            "title": "rule b task",
            "status": "running"
        }),
    );
    assert_eq!(s, 200);
    let t_rule_b = created_res["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, _) = mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_rule_b}));
    assert_eq!(s, 200);
    let (s, hb_res) = mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({
            "task_id": t_rule_b,
            "fork_id": "fk-rule-b",
            "target_head": "ccc1111222233334"
        }),
    );
    assert_eq!(s, 200);
    assert!(
        hb_res["result"]["structuredContent"]["target_head_hint"].is_null(),
        "no hint when meaningful target_head is present: {hb_res:?}"
    );
    let (s, _) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_rule_b, "status": "verifying"}),
    );
    assert_eq!(s, 200);
    let (s, body) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-rule-b", "ccc1111222233334", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "rule b should verify: {body:?}");
    assert_eq!(body["task_id"], t_rule_b);
    assert_eq!(body["task_status"], "verified");

    // Rule 마: branch contains the full task_id boundary-delimited.
    let t_rule_e = create_task(&hub, "rule e task");
    let (s, _) = mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_rule_e}));
    assert_eq!(s, 200);
    let (s, _) = mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": t_rule_e, "fork_id": "fk-rule-e"}),
    );
    assert_eq!(s, 200);
    let (s, _) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_rule_e, "status": "verifying"}),
    );
    assert_eq!(s, 200);
    let branch_name = format!("feat/{t_rule_e}-server");
    let (s, body) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only(
            "fk-rule-e",
            "ddd1111222233334",
            Some(&branch_name),
        )),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "rule e should verify: {body:?}");
    assert_eq!(body["task_id"], t_rule_e);
    assert_eq!(body["task_status"], "verified");
}

#[test]
fn pending_link_reevaluates_when_target_head_arrives_later() {
    let hub = start_link_hub(false);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");

    // Case 1: target_head written via MCP heartbeat triggers immediate re-evaluation.
    let tid = create_task(&hub, "deferred head heartbeat");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));
    let (s, hb_no_head) = mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": tid, "fork_id": "fk-deferred-hb"}),
    );
    assert_eq!(s, 200);
    assert_eq!(
        hb_no_head["result"]["structuredContent"]["target_head_hint"],
        db::TARGET_HEAD_HINT
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid, "status": "verifying"}),
    );

    let (s, body) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-deferred-hb", "eee1111222233334", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{body:?}");
    assert_eq!(body["pending_link_confirmation"], true);
    assert_eq!(body["valid"], false);
    assert_eq!(body["reject_reason"], "link_unconfirmed");
    assert_eq!(body["task_status"], "verifying");
    assert_eq!(task_status(&hub, &tid), "verifying");
    assert!(
        list_inbox(&hub).iter().any(|item| item["kind"] == "link_unconfirmed" && item["task_id"] == tid),
        "inbox must include link_unconfirmed entry"
    );

    let (s, hb_with_head) = mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": tid, "target_head": "eee1111222233334"}),
    );
    assert_eq!(s, 200, "{hb_with_head:?}");
    assert_eq!(task_status(&hub, &tid), "verified");
    assert_eq!(hb_with_head["result"]["structuredContent"]["task"]["status"], "verified");
    assert!(
        !list_inbox(&hub).iter().any(|item| item["kind"] == "link_unconfirmed" && item["task_id"] == tid),
        "inbox entry must clear after automatic confirmation"
    );

    // Case 2: target_head written via REST /transition on already-verifying task triggers re-evaluation.
    let tid2 = create_task(&hub, "deferred head transition");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid2}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": tid2, "fork_id": "fk-deferred-tr"}),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid2, "status": "verifying"}),
    );
    let (s, body2) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-deferred-tr", "fff1111222233334", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200);
    assert_eq!(body2["reject_reason"], "link_unconfirmed");
    assert_eq!(task_status(&hub, &tid2), "verifying");

    let (s, tr_body) = call_json(
        "POST",
        &format!("{}/api/tasks/{tid2}/transition", hub.base),
        Some(json!({"status": "verifying", "target_head": "fff1111222233334"})),
        Some(&hub.owner_token),
        &[],
    );
    assert_eq!(s, 200, "{tr_body:?}");
    assert_eq!(tr_body["status"], "verified");
    assert_eq!(task_status(&hub, &tid2), "verified");
}

#[test]
fn mismatched_head_and_other_device_fork_stay_unconfirmed_and_rework_fail_unchanged() {
    let hub = start_link_hub(false);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");

    // Rule 가: mismatched target_head -> 200 link_unconfirmed, verifying, no rework bump.
    let t_mismatch = create_task(&hub, "head mismatch task");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_mismatch}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({
            "task_id": t_mismatch,
            "fork_id": "fk-mismatch",
            "target_head": "1111111222233334"
        }),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_mismatch, "status": "verifying"}),
    );
    let (s, body) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-mismatch", "9999999888877776", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{body:?}");
    assert_eq!(body["pending_link_confirmation"], true);
    assert_eq!(body["reject_reason"], "link_unconfirmed");
    assert_eq!(task_status(&hub, &t_mismatch), "verifying");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let reworks: i64 = db::get_task(&conn, &t_mismatch).unwrap().unwrap()["reworks"]
            .as_i64()
            .unwrap();
        assert_eq!(reworks, 0);
    }

    // Rule 바: fork_id written by another device, no target_head, no branch match -> link_unconfirmed.
    let t_other = create_task(&hub, "other device fork task");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_other}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": t_other, "fork_id": "fk-other-host"}),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_other, "status": "verifying"}),
    );
    let (s, body) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-other-host", "2222222333344445", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{body:?}");
    assert_eq!(body["reject_reason"], "link_unconfirmed");
    assert_eq!(task_status(&hub, &t_other), "verifying");

    // Rework decision on fork_id-only still follows existing ingest_evidence flow.
    let (s, rw_body) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(json!({
            "fork_id": "fk-other-host",
            "assignee_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "2222222333344445",
                "decision": "rework",
                "reason": "needs adjustment",
                "producer_model": "google/gemini-verifier",
                "merge_danger": {"door": "two-way", "blast_radius": "server route"},
            }
        })),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{rw_body:?}");
    assert_eq!(rw_body["task_status"], "running");

    // Fail decision on fork_id-only still moves task to blocked.
    let (s, fail_body) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(json!({
            "fork_id": "fk-other-host",
            "assignee_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "2222222333344445",
                "decision": "fail",
                "reason": "check failed",
                "producer_model": "google/gemini-verifier",
                "merge_danger": {"door": "two-way", "blast_radius": "server route"},
            }
        })),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{fail_body:?}");
    assert_eq!(fail_body["task_status"], "blocked");

    // Explicit task_id pass remains unchanged even when task has no target_head.
    let t_explicit = create_task(&hub, "explicit task id pass");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_explicit}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_explicit, "status": "verifying"}),
    );
    let (s, exp_body) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(json!({
            "task_id": t_explicit,
            "fork_id": "fk-explicit-pass",
            "assignee_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "3333333444455556",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "server route"},
            }
        })),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{exp_body:?}");
    assert_eq!(exp_body["task_status"], "verified");
    assert_eq!(exp_body["valid"], true);
}

#[test]
fn scoped_fork_id_isolates_invited_member_from_owner_pass() {
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");
    let (_pid, member_tok) = create_member_with_device(&hub, "Member Lee", "dev-member");

    let owner_task = create_task(&hub, "owner scoped task");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": owner_task}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({
            "task_id": owner_task,
            "fork_id": "fk-shared-name",
            "target_head": "abc1234567890def"
        }),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": owner_task, "status": "verifying"}),
    );

    // Invited member claims their own task and records the same fork_id via REST heartbeat.
    let member_task = create_task(&hub, "member scoped task");
    mcp_call(&hub.base, &member_tok, "claim_task", json!({"task_id": member_task}));
    let (s, hb_m) = call_json(
        "POST",
        &format!("{}/heartbeat", hub.base),
        Some(json!({"task_id": member_task, "fork_id": "fk-shared-name"})),
        Some(&member_tok),
        &[],
    );
    assert_eq!(s, 200, "{hb_m:?}");
    assert!(
        hb_m["target_head_hint"].as_str() == Some(db::TARGET_HEAD_HINT),
        "REST heartbeat should return target_head_hint when fork_id is set without target_head: {hb_m:?}"
    );

    // Owner-side checker pass matches ONLY the owner task (no 409 conflict).
    let (s, body) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-shared-name", "abc1234567890def", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "owner pass should not conflict with member fork_id: {body:?}");
    assert_eq!(body["task_id"], owner_task);
    assert_eq!(body["task_status"], "verified");
    assert_eq!(task_status(&hub, &member_task), "running");
}

#[test]
fn unassigned_device_metadata_writes_are_ignored_and_self_check_stays_refused() {
    let hub = start_link_hub(false);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let other_tok = create_device_token(&hub, "dev-other");

    let tid = create_task(&hub, "metadata authority task");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));

    // Another device calling MCP heartbeat or REST heartbeat does not overwrite fork_id or target_head.
    let (s, _) = mcp_call(
        &hub.base,
        &other_tok,
        "heartbeat",
        json!({
            "task_id": tid,
            "fork_id": "fk-other-attempt",
            "target_head": "deadbeef12345678"
        }),
    );
    assert_eq!(s, 200);
    let (s, _) = call_json(
        "POST",
        &format!("{}/heartbeat", hub.base),
        Some(json!({
            "task_id": tid,
            "fork_id": "fk-other-rest",
            "target_head": "deadbeef87654321"
        })),
        Some(&other_tok),
        &[],
    );
    assert_eq!(s, 200);
    let (s, _) = call_json(
        "POST",
        &format!("{}/api/tasks/{tid}/transition", hub.base),
        Some(json!({
            "status": "running",
            "target_head": "deadbeef00001111"
        })),
        Some(&other_tok),
        &[],
    );
    assert_eq!(s, 200);
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let task = db::get_task(&conn, &tid).unwrap().unwrap();
        assert!(task["fork_id"].is_null(), "other device must not record fork_id: {task:?}");
        assert!(
            task["target_head"].is_null(),
            "other device must not record target_head: {task:?}"
        );
    }

    // Coder records fork_id + target_head and moves task to verifying; self-pass is still refused (409).
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({
            "task_id": tid,
            "fork_id": "fk-coder-own",
            "target_head": "cafebabe12345678"
        }),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid, "status": "verifying"}),
    );
    let (s, body) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-coder-own", "cafebabe12345678", None)),
        Some(&coder_tok),
        &[],
    );
    assert_eq!(s, 409, "self-check must remain refused: {body:?}");
}

#[test]
fn owner_only_confirm_and_dismiss_link_endpoints() {
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");
    let (pid, _member_tok) = create_member_with_device(&hub, "Member Park", "dev-member");
    let me_session_token = {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let (tok, _) = db::create_person_session(&conn, &pid, db::now_ms()).unwrap();
        tok
    };
    let me_cookie = format!("{ME_SESSION_COOKIE_NAME}={me_session_token}");

    let prepare_pending = |title: &str, fork: &str, head: &str| -> (String, String) {
        let tid = create_task(&hub, title);
        mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));
        mcp_call(
            &hub.base,
            &coder_tok,
            "heartbeat",
            json!({"task_id": tid, "fork_id": fork}),
        );
        mcp_call(
            &hub.base,
            &coder_tok,
            "claim_task",
            json!({"task_id": tid, "status": "verifying"}),
        );
        let (s, body) = call_json(
            "POST",
            &format!("{}/evidence", hub.base),
            Some(pass_payload_fork_only(fork, head, None)),
            Some(&checker_tok),
            &[],
        );
        assert_eq!(s, 200, "{body:?}");
        assert_eq!(body["reject_reason"], "link_unconfirmed");
        (tid, body["evidence_id"].as_str().unwrap().to_string())
    };

    let (tid_confirm, ev_confirm) =
        prepare_pending("confirm link task", "fk-confirm-1", "aaa9999111122223");
    let (tid_dismiss, ev_dismiss) =
        prepare_pending("dismiss link task", "fk-dismiss-1", "bbb9999111122223");

    // Device token rejected (401 when sign-in is required; 403 on open hub).
    let (s, _) = call_json(
        "POST",
        &format!("{}/api/tasks/{tid_confirm}/evidence/{ev_confirm}/confirm-link", hub.base),
        Some(json!({})),
        Some(&checker_tok),
        &[],
    );
    assert!(matches!(s, 401 | 403), "expected 401 or 403 for device token, got {s}");
    let (s, _) = call_json(
        "POST",
        &format!("{}/api/tasks/{tid_dismiss}/evidence/{ev_dismiss}/dismiss-link", hub.base),
        Some(json!({})),
        Some(&checker_tok),
        &[],
    );
    assert!(matches!(s, 401 | 403), "expected 401 or 403 for device token, got {s}");

    // Unauthenticated rejected (401).
    let (s, _) = call_json(
        "POST",
        &format!("{}/api/tasks/{tid_confirm}/evidence/{ev_confirm}/confirm-link", hub.base),
        Some(json!({})),
        None,
        &[],
    );
    assert_eq!(s, 401);

    // Invited member web session cookie rejected (401).
    let (s, _) = call_json(
        "POST",
        &format!("{}/api/tasks/{tid_confirm}/evidence/{ev_confirm}/confirm-link", hub.base),
        Some(json!({})),
        None,
        &[("Cookie", &me_cookie)],
    );
    assert_eq!(s, 401);

    // Owner confirm-link promotes task to verified and removes inbox item.
    let (s, c_body) = call_json(
        "POST",
        &format!("{}/api/tasks/{tid_confirm}/evidence/{ev_confirm}/confirm-link", hub.base),
        Some(json!({})),
        Some(&hub.owner_token),
        &[],
    );
    assert_eq!(s, 200, "{c_body:?}");
    assert_eq!(c_body["valid"], true);
    assert_eq!(c_body["task_status"], "verified");
    assert_eq!(task_status(&hub, &tid_confirm), "verified");
    assert!(
        !list_inbox(&hub).iter().any(|item| item["ref_id"] == ev_confirm),
        "confirmed evidence must leave inbox"
    );

    // Owner dismiss-link removes only that evidence item and leaves task in verifying.
    let (s, d_body) = call_json(
        "POST",
        &format!("{}/api/tasks/{tid_dismiss}/evidence/{ev_dismiss}/dismiss-link", hub.base),
        Some(json!({})),
        Some(&hub.owner_token),
        &[],
    );
    assert_eq!(s, 200, "{d_body:?}");
    assert_eq!(d_body["reject_reason"], "link_dismissed");
    assert_eq!(task_status(&hub, &tid_dismiss), "verifying");
    assert!(
        !list_inbox(&hub).iter().any(|item| item["ref_id"] == ev_dismiss),
        "dismissed evidence must leave inbox"
    );
}
