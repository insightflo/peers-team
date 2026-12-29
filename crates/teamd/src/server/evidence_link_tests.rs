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

fn issue_console_cookie(hub: &TestHub) -> String {
    let (s, pair) = call_json(
        "POST",
        &format!("{}/api/access/pair", hub.base),
        Some(json!({})),
        Some(&hub.owner_token),
        &[],
    );
    assert_eq!(s, 201, "pair failed: {pair:?}");
    let code = pair["code"].as_str().unwrap();
    let resp = http_agent()
        .post(&format!("{}/api/access/exchange", hub.base))
        .set("Accept", "application/json")
        .send_json(json!({"code": code, "label": "console", "mode": "browser"}))
        .expect("exchange failed");
    assert_eq!(resp.status(), 200);
    resp.header("Set-Cookie")
        .expect("missing Set-Cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

fn call_console_json(
    hub: &TestHub,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let cookie = issue_console_cookie(hub);
    call_json(
        method,
        &format!("{}{path}", hub.base),
        body,
        None,
        &[
            ("Cookie", &cookie),
            ("Origin", &hub.base),
            ("Sec-Fetch-Site", "same-origin"),
        ],
    )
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
    let hub = start_link_hub(true);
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
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");

    // Rule 가: mismatched verifying-stage target_head -> 200 link_unconfirmed, verifying, no rework bump.
    let t_mismatch = create_task(&hub, "head mismatch task");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_mismatch}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({
            "task_id": t_mismatch,
            "fork_id": "fk-mismatch",
        }),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({
            "task_id": t_mismatch,
            "status": "verifying",
            "target_head": "1111111222233334"
        }),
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

#[test]
fn verified_task_allows_idempotent_pass_and_rework_via_fork_id() {
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");

    let tid = create_task(&hub, "verified resend and rework");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": tid, "fork_id": "fk-verified-flow"}),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({
            "task_id": tid,
            "status": "verifying",
            "target_head": "aaa1000200030004"
        }),
    );

    let pass_body = pass_payload_fork_only("fk-verified-flow", "aaa1000200030004", None);
    let (s, first_pass) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_body.clone()),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "initial pass failed: {first_pass:?}");
    assert_eq!(first_pass["task_status"], "verified");

    // Same pass resent after verified returns 200 with idempotent=true.
    let (s, resend) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_body),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "idempotent pass resend failed: {resend:?}");
    assert_eq!(resend["idempotent"], true);
    assert_eq!(resend["task_status"], "verified");

    // Rework submitted after verified returns 200 and moves the task back to running.
    let (s, rework) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(json!({
            "fork_id": "fk-verified-flow",
            "assignee_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "aaa1000200030004",
                "decision": "rework",
                "reason": "follow-up fix required",
                "producer_model": "google/gemini-verifier",
                "merge_danger": {"door": "two-way", "blast_radius": "server route"},
            }
        })),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "rework after verified failed: {rework:?}");
    assert_eq!(rework["task_status"], "running");
    assert_eq!(task_status(&hub, &tid), "running");
}

#[test]
fn done_and_cancelled_tasks_accept_late_fork_id_results_and_active_duplicates_409() {
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");

    let prepare_closed = |title: &str, fork: &str, head: &str, final_status: &str| -> String {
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
            json!({"task_id": tid, "status": "verifying", "target_head": head}),
        );
        if final_status == "done" {
            let (s, pass_r) = call_json(
                "POST",
                &format!("{}/evidence", hub.base),
                Some(pass_payload_fork_only(fork, head, None)),
                Some(&checker_tok),
                &[],
            );
            assert_eq!(s, 200, "{pass_r:?}");
        }
        let (s, tr) = call_console_json(
            &hub,
            "POST",
            &format!("/api/tasks/{tid}/transition"),
            Some(json!({"status": final_status, "close_reason": "closed for test"})),
        );
        assert_eq!(s, 200, "close to {final_status} failed: {tr:?}");
        tid
    };

    let t_done = prepare_closed("done task late result", "fk-done-late", "bbb1000200030004", "done");
    let (s, late_done) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(json!({
            "fork_id": "fk-done-late",
            "idempotency_key": "late-done-key-1",
            "assignee_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "bbb1000200030004",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["done.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "server route"},
            }
        })),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "late result for done task failed: {late_done:?}");
    assert_eq!(late_done["late"], true);
    assert_eq!(task_status(&hub, &t_done), "done");

    let t_cancelled = prepare_closed(
        "cancelled task late result",
        "fk-cancel-late",
        "ccc1000200030004",
        "cancelled",
    );
    let (s, late_cancelled) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-cancel-late", "ccc1000200030004", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "late result for cancelled task failed: {late_cancelled:?}");
    assert_eq!(late_cancelled["late"], true);
    assert_eq!(task_status(&hub, &t_cancelled), "cancelled");

    // Two active tasks sharing the same fork_id still return 409.
    let dup1 = create_task(&hub, "dup active 1");
    let dup2 = create_task(&hub, "dup active 2");
    for tid in [&dup1, &dup2] {
        mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));
        mcp_call(
            &hub.base,
            &coder_tok,
            "heartbeat",
            json!({"task_id": tid, "fork_id": "fk-active-dup"}),
        );
        mcp_call(
            &hub.base,
            &coder_tok,
            "claim_task",
            json!({"task_id": tid, "status": "verifying"}),
        );
    }
    let (s, dup_resp) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-active-dup", "ddd1000200030004", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 409, "active duplicate fork_id must return 409: {dup_resp:?}");
}

#[test]
fn work_stage_commit_does_not_block_verifying_pass_and_shows_hint_for_self_created() {
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");

    // Case 1: Device-assigned task starts at commit A (stage=work), moves to verifying without
    // target_head, and pass with commit B verifies directly under rule 다 without rule 가 blocking.
    let t_assigned = create_task(&hub, "assigned work commit A then B");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_assigned}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({
            "task_id": t_assigned,
            "fork_id": "fk-stage-assigned",
            "target_head": "aaa1111000000001"
        }),
    );
    let (_, tr_res) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_assigned, "status": "verifying"}),
    );
    assert_eq!(
        tr_res["result"]["structuredContent"]["target_head_hint"],
        db::TARGET_HEAD_HINT,
        "verifying without verifying-stage target_head should show hint: {tr_res:?}"
    );
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let task = db::get_task(&conn, &t_assigned).unwrap().unwrap();
        assert_eq!(task["target_head_stage"], "work");
        // Mark fork_id_host as checker device to exercise rule 다 directly.
        conn.execute(
            "UPDATE tasks SET fork_id_host = 'dev-checker' WHERE task_id = ?1",
            rusqlite::params![&t_assigned],
        )
        .unwrap();
    }
    let (s, assigned_pass) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-stage-assigned", "bbb2222000000002", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{assigned_pass:?}");
    assert_eq!(assigned_pass["task_status"], "verified");

    // Case 2: Self-created task starts at commit A (stage=work), moves to verifying without
    // target_head -> target_head_hint shown -> pass B waits until B is recorded -> verified.
    let (s, created_res) = mcp_call(
        &hub.base,
        &coder_tok,
        "create_task",
        json!({
            "project_id": hub.project_id,
            "area_id": hub.area_id,
            "title": "self created work A then B",
            "status": "running",
        }),
    );
    assert_eq!(s, 200);
    let t_self = created_res["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_self}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({
            "task_id": t_self,
            "fork_id": "fk-stage-self",
            "target_head": "aaa1111000000003"
        }),
    );
    let (_, self_verifying) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_self, "status": "verifying"}),
    );
    assert_eq!(
        self_verifying["result"]["structuredContent"]["target_head_hint"],
        db::TARGET_HEAD_HINT
    );

    let (s, pending_self) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-stage-self", "bbb2222000000004", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{pending_self:?}");
    assert_eq!(pending_self["reject_reason"], "link_unconfirmed");
    assert_eq!(task_status(&hub, &t_self), "verifying");

    // Recording commit B on the verifying task promotes it to verified.
    let (s, hb_b) = mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": t_self, "target_head": "bbb2222000000004"}),
    );
    assert_eq!(s, 200, "{hb_b:?}");
    assert_eq!(task_status(&hub, &t_self), "verified");
    assert_eq!(hb_b["result"]["structuredContent"]["task"]["status"], "verified");
}

#[test]
fn local_hub_pt_start_commit_is_overwritable_while_console_human_commit_is_protected() {
    let hub = start_link_hub(false);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");

    // Unauthenticated local `pt start` transition records source='pt' (not 'human').
    let t_pt = create_task(&hub, "pt start commit overwrite");
    let (s, pt_tr) = call_json(
        "POST",
        &format!("{}/api/tasks/{t_pt}/transition", hub.base),
        Some(json!({
            "status": "running",
            "target_head": "aaa1111222233330",
            "actor": "pt"
        })),
        None,
        &[],
    );
    assert_eq!(s, 200, "{pt_tr:?}");
    assert_eq!(pt_tr["target_head"], "aaa1111222233330");
    assert_eq!(pt_tr["target_head_source"], "pt");
    assert_eq!(pt_tr["target_head_stage"], "work");

    // Agent claims, records fork_id, and moves to verifying with commit B -> overwrites pt commit A.
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_pt}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": t_pt, "fork_id": "fk-pt-overwrite"}),
    );
    let (s, claim_v) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({
            "task_id": t_pt,
            "status": "verifying",
            "target_head": "bbb2222333344440"
        }),
    );
    assert_eq!(s, 200, "{claim_v:?}");
    assert_eq!(
        claim_v["result"]["structuredContent"]["target_head"],
        "bbb2222333344440"
    );
    assert_eq!(
        claim_v["result"]["structuredContent"]["target_head_stage"],
        "verifying"
    );

    let (s, pass_b) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-pt-overwrite", "bbb2222333344440", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{pass_b:?}");
    assert_eq!(pass_b["task_status"], "verified");

    // Console human commit stays protected from agent overwrite.
    let t_human = create_task(&hub, "console human commit protected");
    let (s, console_tr) = call_console_json(
        &hub,
        "POST",
        &format!("/api/tasks/{t_human}/transition"),
        Some(json!({
            "status": "running",
            "assignee_id": "dev-coder",
            "target_head": "ccc3333444455550",
        })),
    );
    assert_eq!(s, 200, "{console_tr:?}");
    assert_eq!(console_tr["target_head"], "ccc3333444455550");
    assert_eq!(console_tr["target_head_source"], "human");

    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_human}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({
            "task_id": t_human,
            "status": "verifying",
            "target_head": "ddd4444555566660"
        }),
    );
    let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
    let after = db::get_task(&conn, &t_human).unwrap().unwrap();
    assert_eq!(after["target_head"], "ccc3333444455550");
    assert_eq!(after["target_head_source"], "human");
}

#[test]
fn unassigned_agent_heartbeat_returns_korean_skip_notices() {
    let hub = start_link_hub(false);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let other_tok = create_device_token(&hub, "dev-other");

    let tid = create_task(&hub, "unassigned heartbeat notice");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));

    // MCP heartbeat by unassigned agent skips both fields and returns Korean notices.
    let (s, mcp_hb) = mcp_call(
        &hub.base,
        &other_tok,
        "heartbeat",
        json!({
            "task_id": tid,
            "fork_id": "fk-skip-mcp",
            "target_head": "1111222233334444",
        }),
    );
    assert_eq!(s, 200, "{mcp_hb:?}");
    let sc = &mcp_hb["result"]["structuredContent"];
    assert_eq!(sc["link_metadata_skipped"], true);
    assert_eq!(sc["fork_id_notice"], crate::mcp::claim::FORK_ID_SKIPPED_NOTICE);
    assert_eq!(sc["target_head_notice"], crate::mcp::claim::TARGET_HEAD_SKIPPED_NOTICE);

    // REST heartbeat by unassigned agent skips both fields and returns Korean notices.
    let (s, rest_hb) = call_json(
        "POST",
        &format!("{}/heartbeat", hub.base),
        Some(json!({
            "task_id": tid,
            "fork_id": "fk-skip-rest",
            "target_head": "5555666677778888",
        })),
        Some(&other_tok),
        &[],
    );
    assert_eq!(s, 200, "{rest_hb:?}");
    assert_eq!(rest_hb["link_metadata_skipped"], true);
    assert_eq!(rest_hb["fork_id_notice"], crate::mcp::claim::FORK_ID_SKIPPED_NOTICE);
    assert_eq!(rest_hb["target_head_notice"], crate::mcp::claim::TARGET_HEAD_SKIPPED_NOTICE);

    // Neither field was persisted.
    let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
    let task = db::get_task(&conn, &tid).unwrap().unwrap();
    assert!(task["fork_id"].is_null(), "fork_id must remain unset: {task:?}");
    assert!(task["target_head"].is_null(), "target_head must remain unset: {task:?}");
}

#[test]
fn open_local_hub_verifies_fork_id_pass_unless_verifying_head_mismatches() {
    let hub = start_link_hub(false);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");

    // Without verifying-stage head mismatch, unauthenticated local hub verifies directly.
    let t_open = create_task(&hub, "open hub pass without mismatch");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_open}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": t_open, "fork_id": "fk-open-pass"}),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_open, "status": "verifying"}),
    );
    let (s, open_res) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-open-pass", "eee1111222233339", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{open_res:?}");
    assert_eq!(open_res["valid"], true);
    assert_eq!(open_res["task_status"], "verified");

    // Verifying-stage target_head mismatch (rule 가) is still enforced on open local hub.
    let t_mismatch = create_task(&hub, "open hub verifying head mismatch");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_mismatch}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": t_mismatch, "fork_id": "fk-open-mismatch"}),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({
            "task_id": t_mismatch,
            "status": "verifying",
            "target_head": "1111000022220000",
        }),
    );
    let (s, mm_res) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-open-mismatch", "9999000088880000", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{mm_res:?}");
    assert_eq!(mm_res["reject_reason"], "link_unconfirmed");
    assert_eq!(task_status(&hub, &t_mismatch), "verifying");
}

#[test]
fn console_patch_target_head_saves_and_triggers_reevaluation() {
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");

    let tid = create_task(&hub, "console patch target_head");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": tid, "fork_id": "fk-patch-head"}),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid, "status": "verifying"}),
    );

    let (s, pending) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(pass_payload_fork_only("fk-patch-head", "eee5555666677778", None)),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{pending:?}");
    assert_eq!(pending["reject_reason"], "link_unconfirmed");
    assert_eq!(task_status(&hub, &tid), "verifying");

    let (s, patched) = call_console_json(
        &hub,
        "PATCH",
        &format!("/api/tasks/{tid}"),
        Some(json!({"target_head": "eee5555666677778"})),
    );
    assert_eq!(s, 200, "{patched:?}");
    assert_eq!(patched["target_head"], "eee5555666677778");
    assert_eq!(patched["target_head_source"], "human");
    assert_eq!(patched["target_head_stage"], "verifying");
    assert_eq!(patched["status"], "verified");
    assert_eq!(task_status(&hub, &tid), "verified");
    assert!(
        !list_inbox(&hub).iter().any(|item| item["kind"] == "link_unconfirmed" && item["task_id"] == tid),
        "inbox item must clear after PATCH re-evaluation"
    );
}

fn task_row(hub: &TestHub, task_id: &str) -> Value {
    let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
    db::get_task(&conn, task_id).unwrap().unwrap()
}

fn critical_blocker_threads(hub: &TestHub, task_id: &str) -> Vec<(String, String, String)> {
    let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT thread_id, kind, severity FROM threads
             WHERE task_id = ?1 AND kind = 'blocker' AND severity = 'critical'",
        )
        .unwrap();
    stmt.query_map([task_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

fn task_evidence_payload(
    task_id: &str,
    fork_id: Option<&str>,
    target_head: &str,
    decision: &str,
    idempotency_key: &str,
) -> Value {
    let mut obj = json!({
        "task_id": task_id,
        "idempotency_key": idempotency_key,
        "assignee_model": "anthropic/claude-coder",
        "target_head": target_head,
        "decision": decision,
        "producer_model": "google/gemini-verifier",
        "checked_commands": ["cargo test -p teamd"],
        "artifacts": ["test.log"],
        "merge_danger": {"door": "two-way", "blast_radius": "server route"},
    });
    if let Some(fk) = fork_id {
        obj["fork_id"] = json!(fk);
    }
    obj
}

fn reporter_decision_payload_fork_only(
    fork_id: &str,
    target_head: &str,
    decision: &str,
    branch: Option<&str>,
    idempotency_key: &str,
) -> Value {
    let mut obj = json!({
        "fork_id": fork_id,
        "idempotency_key": idempotency_key,
        "assignee_model": "anthropic/claude-coder",
        "verdict": {
            "target_head": target_head,
            "decision": decision,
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

#[test]
fn second_round_after_rework_via_reporter_without_new_target_head_verifies() {
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");
    let tid = create_task(&hub, "rework round 2 reporter without head");
    let fork_id = "fk-rw2-rep-nohead";
    let branch = format!("feat/{tid}-round2");

    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": tid, "fork_id": fork_id}),
    );
    let (s, v1) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid, "status": "verifying", "target_head": "aaa1111000001111"}),
    );
    assert_eq!(s, 200, "{v1:?}");
    assert_eq!(task_row(&hub, &tid)["target_head_stage"], "verifying");

    // Round 1 reporter rework lowers stage to work while keeping target_head A.
    let (s, rw) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(reporter_decision_payload_fork_only(
            fork_id,
            "aaa1111000001111",
            "rework",
            Some(&branch),
            "rw2-rep-nohead-1",
        )),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{rw:?}");
    assert_eq!(rw["task_status"], "running");
    let after_rework = task_row(&hub, &tid);
    assert_eq!(after_rework["target_head"], "aaa1111000001111");
    assert_eq!(after_rework["target_head_stage"], "work");

    // Round 2 verifying without target_head surfaces guidance hint and keeps stage=work.
    let (s, v2) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid, "status": "verifying"}),
    );
    assert_eq!(s, 200, "{v2:?}");
    let sc = &v2["result"]["structuredContent"];
    assert_eq!(sc["target_head_hint"], db::TARGET_HEAD_HINT);
    assert_eq!(sc["target_head_stage"], "work");

    // Reporter pass for commit B verifies cleanly instead of staying link_unconfirmed.
    let (s, pass_res) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(reporter_decision_payload_fork_only(
            fork_id,
            "bbb2222000002222",
            "pass",
            Some(&branch),
            "rw2-rep-nohead-2",
        )),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{pass_res:?}");
    assert_eq!(pass_res["valid"], true);
    assert_eq!(pass_res["task_status"], "verified");
    assert_ne!(pass_res["reject_reason"], "link_unconfirmed");
    assert!(critical_blocker_threads(&hub, &tid).is_empty());
}

#[test]
fn second_round_after_rework_via_reporter_with_explicit_target_head_verifies() {
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");
    let tid = create_task(&hub, "rework round 2 reporter with head");
    let fork_id = "fk-rw2-rep-head";
    let branch = format!("feat/{tid}-round2");

    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": tid, "fork_id": fork_id}),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid, "status": "verifying", "target_head": "aaa1111000003333"}),
    );

    let (s, rw) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(reporter_decision_payload_fork_only(
            fork_id,
            "aaa1111000003333",
            "rework",
            Some(&branch),
            "rw2-rep-head-1",
        )),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{rw:?}");
    assert_eq!(task_row(&hub, &tid)["target_head_stage"], "work");

    let (s, v2) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid, "status": "verifying", "target_head": "bbb2222000004444"}),
    );
    assert_eq!(s, 200, "{v2:?}");
    assert_eq!(task_row(&hub, &tid)["target_head"], "bbb2222000004444");
    assert_eq!(task_row(&hub, &tid)["target_head_stage"], "verifying");

    let (s, pass_res) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(reporter_decision_payload_fork_only(
            fork_id,
            "bbb2222000004444",
            "pass",
            None,
            "rw2-rep-head-2",
        )),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{pass_res:?}");
    assert_eq!(pass_res["valid"], true);
    assert_eq!(pass_res["task_status"], "verified");
    assert!(critical_blocker_threads(&hub, &tid).is_empty());
}

#[test]
fn second_round_after_rework_via_submit_evidence_without_new_target_head_verifies() {
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");
    let tid = create_task(&hub, "rework round 2 submit_evidence without head");

    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": tid, "fork_id": "fk-rw2-mcp-nohead"}),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid, "status": "verifying", "target_head": "aaa1111000005555"}),
    );

    let (s, rw) = mcp_call(
        &hub.base,
        &checker_tok,
        "submit_evidence",
        task_evidence_payload(
            &tid,
            Some("fk-rw2-mcp-nohead"),
            "aaa1111000005555",
            "rework",
            "rw2-mcp-nohead-1",
        ),
    );
    assert_eq!(s, 200, "{rw:?}");
    assert_eq!(rw["result"]["structuredContent"]["task_status"], "running");
    assert_eq!(task_row(&hub, &tid)["target_head_stage"], "work");

    let (s, v2) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid, "status": "verifying"}),
    );
    assert_eq!(s, 200, "{v2:?}");
    let v2_sc = &v2["result"]["structuredContent"];
    assert_eq!(v2_sc["target_head_hint"], db::TARGET_HEAD_HINT);
    assert_eq!(v2_sc["target_head_stage"], "work");

    let (s, pass_res) = mcp_call(
        &hub.base,
        &checker_tok,
        "submit_evidence",
        task_evidence_payload(
            &tid,
            Some("fk-rw2-mcp-nohead"),
            "bbb2222000006666",
            "pass",
            "rw2-mcp-nohead-2",
        ),
    );
    assert_eq!(s, 200, "{pass_res:?}");
    let pass_sc = &pass_res["result"]["structuredContent"];
    assert_eq!(pass_sc["valid"], true, "{pass_res:?}");
    assert_eq!(pass_sc["task_status"], "verified");
    assert!(pass_sc["auto_thread_id"].is_null());
    assert!(critical_blocker_threads(&hub, &tid).is_empty());
}

#[test]
fn second_round_after_rework_via_submit_evidence_with_explicit_target_head_verifies() {
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");
    let tid = create_task(&hub, "rework round 2 submit_evidence with head");

    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": tid, "fork_id": "fk-rw2-mcp-head"}),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid, "status": "verifying", "target_head": "aaa1111000007777"}),
    );

    let (s, rw) = mcp_call(
        &hub.base,
        &checker_tok,
        "submit_evidence",
        task_evidence_payload(
            &tid,
            Some("fk-rw2-mcp-head"),
            "aaa1111000007777",
            "rework",
            "rw2-mcp-head-1",
        ),
    );
    assert_eq!(s, 200, "{rw:?}");
    assert_eq!(task_row(&hub, &tid)["target_head_stage"], "work");

    let (s, v2) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid, "status": "verifying", "target_head": "bbb2222000008888"}),
    );
    assert_eq!(s, 200, "{v2:?}");
    assert_eq!(task_row(&hub, &tid)["target_head_stage"], "verifying");

    let (s, pass_res) = mcp_call(
        &hub.base,
        &checker_tok,
        "submit_evidence",
        task_evidence_payload(
            &tid,
            Some("fk-rw2-mcp-head"),
            "bbb2222000008888",
            "pass",
            "rw2-mcp-head-2",
        ),
    );
    assert_eq!(s, 200, "{pass_res:?}");
    let pass_sc = &pass_res["result"]["structuredContent"];
    assert_eq!(pass_sc["valid"], true, "{pass_res:?}");
    assert_eq!(pass_sc["task_status"], "verified");
    assert!(pass_sc["auto_thread_id"].is_null());
    assert!(critical_blocker_threads(&hub, &tid).is_empty());
}

#[test]
fn human_transition_verifying_to_running_allows_new_commit_pass() {
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");

    // Reporter path after human verifying -> running transition.
    let t_rep = create_task(&hub, "human verifying to running reporter");
    let fk_rep = "fk-hum-run-rep";
    let br_rep = format!("feat/{t_rep}-v2");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_rep}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": t_rep, "fork_id": fk_rep}),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_rep, "status": "verifying", "target_head": "aaa1111000009991"}),
    );
    let (s, back_rep) = call_console_json(
        &hub,
        "POST",
        &format!("/api/tasks/{t_rep}/transition"),
        Some(json!({"status": "running"})),
    );
    assert_eq!(s, 200, "{back_rep:?}");
    assert_eq!(back_rep["target_head_stage"], "work");
    let (s, v2_rep) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_rep, "status": "verifying"}),
    );
    assert_eq!(s, 200, "{v2_rep:?}");
    assert_eq!(
        v2_rep["result"]["structuredContent"]["target_head_hint"],
        db::TARGET_HEAD_HINT
    );
    let (s, rep_pass) = call_json(
        "POST",
        &format!("{}/evidence", hub.base),
        Some(reporter_decision_payload_fork_only(
            fk_rep,
            "bbb2222000009992",
            "pass",
            Some(&br_rep),
            "hum-run-rep-pass",
        )),
        Some(&checker_tok),
        &[],
    );
    assert_eq!(s, 200, "{rep_pass:?}");
    assert_eq!(rep_pass["valid"], true);
    assert_eq!(rep_pass["task_status"], "verified");
    assert!(critical_blocker_threads(&hub, &t_rep).is_empty());

    // submit_evidence path after human verifying -> running transition.
    let t_mcp = create_task(&hub, "human verifying to running submit_evidence");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": t_mcp}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "heartbeat",
        json!({"task_id": t_mcp, "fork_id": "fk-hum-run-mcp"}),
    );
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_mcp, "status": "verifying", "target_head": "aaa1111000009993"}),
    );
    let (s, back_mcp) = call_console_json(
        &hub,
        "POST",
        &format!("/api/tasks/{t_mcp}/transition"),
        Some(json!({"status": "running"})),
    );
    assert_eq!(s, 200, "{back_mcp:?}");
    assert_eq!(back_mcp["target_head_stage"], "work");
    let (s, v2_mcp) = mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": t_mcp, "status": "verifying"}),
    );
    assert_eq!(s, 200, "{v2_mcp:?}");
    assert_eq!(
        v2_mcp["result"]["structuredContent"]["target_head_hint"],
        db::TARGET_HEAD_HINT
    );
    let (s, mcp_pass) = mcp_call(
        &hub.base,
        &checker_tok,
        "submit_evidence",
        task_evidence_payload(
            &t_mcp,
            Some("fk-hum-run-mcp"),
            "bbb2222000009994",
            "pass",
            "hum-run-mcp-pass",
        ),
    );
    assert_eq!(s, 200, "{mcp_pass:?}");
    let mcp_sc = &mcp_pass["result"]["structuredContent"];
    assert_eq!(mcp_sc["valid"], true, "{mcp_pass:?}");
    assert_eq!(mcp_sc["task_status"], "verified");
    assert!(mcp_sc["auto_thread_id"].is_null());
    assert!(critical_blocker_threads(&hub, &t_mcp).is_empty());
}

#[test]
fn submit_evidence_commit_mismatch_non_human_stays_verifying_with_message() {
    let expected_a = "aaaa111122223333";
    let got_b = "bbbb444455556666";
    let expected_msg = format!(
        "넘긴 커밋은 {expected_a}인데 {got_b}를 확인했어요. {expected_a}를 확인하거나, 맡은 에이전트에게 새 커밋을 target_head로 알려 달라고 하세요."
    );

    // 1) Agent-authored verifying target_head via MCP claim_task -> MCP submit_evidence.
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");
    let tid = create_task(&hub, "agent commit mismatch non-blocking");
    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));
    mcp_call(
        &hub.base,
        &coder_tok,
        "claim_task",
        json!({"task_id": tid, "status": "verifying", "target_head": expected_a}),
    );
    assert_eq!(task_row(&hub, &tid)["target_head_source"], "agent");
    assert_eq!(task_row(&hub, &tid)["target_head_stage"], "verifying");

    let (s, mcp_res) = mcp_call(
        &hub.base,
        &checker_tok,
        "submit_evidence",
        task_evidence_payload(&tid, None, got_b, "pass", "mm-agent-mcp"),
    );
    assert_eq!(s, 200, "{mcp_res:?}");
    let sc = &mcp_res["result"]["structuredContent"];
    assert_eq!(sc["ok"], false, "{sc:?}");
    assert_eq!(sc["valid"], false, "{sc:?}");
    assert_eq!(sc["reject_reason"], "target_head_mismatch");
    assert_eq!(sc["task_status"], "verifying");
    assert!(sc["auto_thread_id"].is_null());
    assert_eq!(sc["non_blocking"], true);
    assert_eq!(sc["expected_target_head"], expected_a);
    assert_eq!(sc["got_target_head"], got_b);
    assert_eq!(sc["message"], expected_msg);
    assert_eq!(task_status(&hub, &tid), "verifying");
    assert!(critical_blocker_threads(&hub, &tid).is_empty());

    // 2) Member MCP submit_evidence returns member_check_pending and strips sensitive fields.
    let (_member_pid, member_tok) = create_member_with_device(&hub, "member-one", "mem-host-1");
    let t_member = create_task(&hub, "member commit submission stays verifying");
    let (s, mc_run) = mcp_call(
        &hub.base,
        &member_tok,
        "claim_task",
        json!({"task_id": t_member, "status": "running"}),
    );
    assert_eq!(s, 200, "{mc_run:?}");
    assert_eq!(mc_run["result"]["isError"], false, "{mc_run:?}");
    let (s, mc) = mcp_call(
        &hub.base,
        &member_tok,
        "claim_task",
        json!({"task_id": t_member, "status": "verifying", "target_head": expected_a}),
    );
    assert_eq!(s, 200, "{mc:?}");
    assert_eq!(mc["result"]["isError"], false, "{mc:?}");
    let (s, mem_res) = mcp_call(
        &hub.base,
        &member_tok,
        "submit_evidence",
        task_evidence_payload(&t_member, None, got_b, "pass", "mm-member-mcp"),
    );
    assert_eq!(s, 200, "{mem_res:?}");
    let mem_sc = &mem_res["result"]["structuredContent"];
    assert_eq!(mem_sc["reject_reason"], "member_check_pending", "{mem_res:?}");
    assert_eq!(mem_sc["pending_owner_check"], true);
    assert_eq!(mem_sc["task_status"], "verifying");
    assert!(mem_sc["payload_path"].is_null());
    assert_eq!(task_status(&hub, &t_member), "verifying");
    assert!(critical_blocker_threads(&hub, &t_member).is_empty());

    // 3) Local pt-authored verifying target_head -> HTTP POST /evidence returns 422 with message.
    let open_hub = start_link_hub(false);
    let open_coder = create_device_token(&open_hub, "open-coder");
    let open_checker = create_device_token(&open_hub, "open-checker");
    let t_pt = create_task(&open_hub, "pt commit mismatch http 422");
    mcp_call(&open_hub.base, &open_coder, "claim_task", json!({"task_id": t_pt}));
    let (s, tr) = call_json(
        "POST",
        &format!("{}/api/tasks/{t_pt}/transition", open_hub.base),
        Some(json!({"status": "verifying", "target_head": expected_a, "actor": "pt"})),
        None,
        &[],
    );
    assert_eq!(s, 200, "{tr:?}");
    assert_eq!(tr["target_head_source"], "pt");
    let (s, http_res) = call_json(
        "POST",
        &format!("{}/evidence", open_hub.base),
        Some(json!({
            "task_id": t_pt,
            "idempotency_key": "mm-pt-http",
            "assignee_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": got_b,
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test -p teamd"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "server route"},
            }
        })),
        Some(&open_checker),
        &[],
    );
    assert_eq!(s, 422, "{http_res:?}");
    assert_eq!(http_res["ok"], false);
    assert_eq!(http_res["valid"], false);
    assert_eq!(http_res["reject_reason"], "target_head_mismatch");
    assert_eq!(http_res["task_status"], "verifying");
    assert!(http_res["auto_thread_id"].is_null());
    assert_eq!(http_res["non_blocking"], true);
    assert_eq!(http_res["expected_target_head"], expected_a);
    assert_eq!(http_res["got_target_head"], got_b);
    assert_eq!(http_res["message"], expected_msg);
    assert_eq!(task_status(&open_hub, &t_pt), "verifying");
    assert!(critical_blocker_threads(&open_hub, &t_pt).is_empty());
}

#[test]
fn submit_evidence_commit_mismatch_human_target_head_blocks_with_critical_thread() {
    let hub = start_link_hub(true);
    let coder_tok = create_device_token(&hub, "dev-coder");
    let checker_tok = create_device_token(&hub, "dev-checker");
    let tid = create_task(&hub, "human commit mismatch blocks");
    let expected_a = "cccc111122223333";
    let got_b = "dddd444455556666";

    mcp_call(&hub.base, &coder_tok, "claim_task", json!({"task_id": tid}));
    let (s, tr) = call_console_json(
        &hub,
        "POST",
        &format!("/api/tasks/{tid}/transition"),
        Some(json!({"status": "verifying", "target_head": expected_a})),
    );
    assert_eq!(s, 200, "{tr:?}");
    assert_eq!(tr["target_head_source"], "human");
    assert_eq!(tr["target_head_stage"], "verifying");

    let (s, res) = mcp_call(
        &hub.base,
        &checker_tok,
        "submit_evidence",
        task_evidence_payload(&tid, None, got_b, "pass", "mm-human-mcp"),
    );
    assert_eq!(s, 200, "{res:?}");
    let sc = &res["result"]["structuredContent"];
    assert_eq!(sc["ok"], false, "{sc:?}");
    assert_eq!(sc["valid"], false, "{sc:?}");
    assert_eq!(sc["reject_reason"], "target_head_mismatch");
    assert_eq!(sc["task_status"], "blocked");
    assert!(sc["non_blocking"].is_null(), "human mismatch must stay blocking: {sc:?}");
    let thread_id = sc["auto_thread_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .expect("human mismatch must open a blocker thread");
    assert_eq!(task_status(&hub, &tid), "blocked");
    let threads = critical_blocker_threads(&hub, &tid);
    assert!(
        threads.iter().any(|(id, kind, sev)| id == thread_id && kind == "blocker" && sev == "critical"),
        "expected critical blocker thread {thread_id}, got: {threads:?}"
    );
}
