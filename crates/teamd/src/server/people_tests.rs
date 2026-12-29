//! Adversarial verification tests for the invited-member surface (TEAM-02).
//!
//! A hidden project is filled with a unique sentinel word, so every response a member
//! device can provoke is scanned for that word: if any tool, route, or error text leaks
//! hidden content, the scan fails. The tests also pin the remaining member guarantees —
//! REST route gating, close-status refusals, actor/author spoofing, proposal approval,
//! removal/unshare requeueing, invite-link lifecycle, and masked cross-project
//! dependencies.

use super::*;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::OnceLock;

/// Sentinel that appears only inside the hidden project's data.
const SENTINEL: &str = "SECRET_SENTINEL_94827";

/// IDs that do not exist anywhere in the hub.
const GHOST_PROJECT: &str = "ghost-project-94827";
const GHOST_TASK: &str = "T-GHOST-94827";
const GHOST_THREAD: &str = "THR-GHOST-94827";
const GHOST_AREA: &str = "ghost-area-94827";

/// `next_task`/`get_task_timeline` masks dependencies with this label, not real IDs.
const MASKED_DEP: &str = "work outside your projects";

/// Generic join-link error text shared by every failed preview/redeem.
const GENERIC_INVITE_ERR: &str = "유효하지 않거나 만료된 초대 링크입니다.";

static PEOPLE_TEST_COUNTER: AtomicU64 = AtomicU64::new(0);
static AGENT: OnceLock<ureq::Agent> = OnceLock::new();

fn agent() -> ureq::Agent {
    AGENT
        .get_or_init(|| {
            ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(30))
                .build()
        })
        .clone()
}

fn pj(method: &str, url: &str, body: Option<Value>, bearer: Option<&str>) -> (u16, Value) {
    let mut req = agent().request(method, url).set("Accept", "application/json");
    if let Some(tok) = bearer {
        req = req.set("Authorization", &format!("Bearer {tok}"));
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

struct Hub {
    handle: ServerHandle,
    base: String,
    dir: PathBuf,
    /// Loopback owner credential for owner REST management calls.
    owner_token: String,
    /// Machine device token with no `person_id`: an owner's agent.
    owner_agent_token: String,
    hidden_project: String,
    hidden_area: String,
    hidden_task: String,
    hidden_thread: String,
}

struct Member {
    token: String,
    host: String,
    person_id: String,
}

fn pj_headers(
    method: &str,
    url: &str,
    body: Option<Value>,
    bearer: Option<&str>,
    headers: &[(&str, &str)],
) -> (u16, Value) {
    let mut req = agent().request(method, url).set("Accept", "application/json");
    if let Some(tok) = bearer {
        req = req.set("Authorization", &format!("Bearer {tok}"));
    }
    for (k, v) in headers {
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

fn spawn_hub_with_public_url(public_url: Option<String>) -> (ServerHandle, PathBuf) {
    let id = PEOPLE_TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!("teamd_p2_test_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let server = TeamServer::bind(ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir.join("teamd.db"),
        seed: true,
        evidence_dir: dir.join("evidence"),
        public_url,
        watchdog_sec: 0,
        github_sync_sec: 0,
        ..ServerConfig::default()
    })
    .expect("bind member test server");
    (server.serve_in_background(), dir)
}

fn spawn_hub() -> (ServerHandle, PathBuf) {
    spawn_hub_with_public_url(Some("https://hub.example".to_string()))
}

/// Insert a project with one pre-approved area straight into the hub database.
fn insert_project(
    hub: &Hub,
    project_id: &str,
    name: &str,
    repo: &str,
    description: &str,
    area_id: &str,
) {
    let conn = db::connect(&hub.dir.join("teamd.db")).expect("open hub db");
    conn.execute(
        "INSERT INTO projects (project_id, name, repo, description, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![project_id, name, repo, description, db::now_ms()],
    )
    .expect("insert project");
    conn.execute(
        "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, approved_by, approved_at, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'human', 1, 1)",
        rusqlite::params![area_id, project_id, "secret area", "[\"src/**\"]", "area/secret"],
    )
    .expect("insert area");
}

fn create_task_in(hub: &Hub, project_id: &str, area_id: &str, title: &str) -> String {
    let conn = db::connect(&hub.dir.join("teamd.db")).expect("open hub db");
    let task = db::create_task(
        &conn,
        &json!({"project_id": project_id, "area_id": area_id, "title": title}),
    )
    .expect("create test task");
    task["task_id"].as_str().unwrap().to_string()
}

/// Start the hub with the sentinel-filled hidden project, an owner agent device, and
/// the owner credential — all while sign-in is still off.
fn setup_hub() -> Hub {
    let (handle, dir) = spawn_hub();
    let base = format!("http://{}", handle.addr());

    let hidden_project = "secret-sentinel-94827".to_string();
    let hidden_area = "sec-sentinel-94827".to_string();
    let hidden_task;
    let hidden_thread;
    {
        let conn = db::connect(&dir.join("teamd.db")).expect("open hub db");
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, description, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                &hidden_project,
                format!("{SENTINEL} hidden project"),
                "acme/secret-94827",
                format!("Everything in here mentions {SENTINEL}."),
                db::now_ms()
            ],
        )
        .expect("insert hidden project");
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, approved_by, approved_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'human', 1, 1)",
            rusqlite::params![
                &hidden_area,
                &hidden_project,
                "secret area",
                "[\"src/**\"]",
                "area/secret"
            ],
        )
        .expect("insert hidden area");
        hidden_task = db::create_task(
            &conn,
            &json!({
                "project_id": &hidden_project,
                "area_id": &hidden_area,
                "title": format!("{SENTINEL} hidden task"),
                "description": format!("{SENTINEL} work item"),
            }),
        )
        .expect("create hidden task")["task_id"]
            .as_str()
            .unwrap()
            .to_string();
        hidden_thread = db::create_thread(
            &conn,
            &json!({
                "project_id": &hidden_project,
                "title": format!("{SENTINEL} hidden decision"),
                "created_by": "owner-agent",
            }),
        )
        .expect("create hidden thread")["thread_id"]
            .as_str()
            .unwrap()
            .to_string();
    }

    // The owner's agent device must be enrolled before sign-in is turned on.
    let (s, issued) = pj(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"display_name": "owner-agent-94827"})),
        None,
    );
    assert_eq!(s, 201, "mcp-token enrollment failed: {issued:?}");
    let owner_agent_token = issued["token"].as_str().unwrap().to_string();

    let owner_token = std::fs::read_to_string(dir.join(crate::auth::LOCAL_ACCESS_TOKEN_FILE))
        .expect("read local access token")
        .trim()
        .to_string();

    Hub {
        handle,
        base,
        dir,
        owner_token,
        owner_agent_token,
        hidden_project,
        hidden_area,
        hidden_task,
        hidden_thread,
    }
}

fn enable_sign_in(hub: &Hub) {
    let (s, body) = pj(
        "PUT",
        &format!("{}/api/access/require-sign-in", hub.base),
        Some(json!({"enabled": true})),
        Some(&hub.owner_token),
    );
    assert_eq!(s, 200, "enable sign-in failed: {body:?}");
}

/// Invite a person (via the owner credential) and redeem the join link.
fn invite_member(hub: &Hub, display_name: &str, projects: &[&str]) -> Member {
    let (s, inv) = pj(
        "POST",
        &format!("{}/api/people/invite", hub.base),
        Some(json!({"display_name": display_name, "project_ids": projects})),
        Some(&hub.owner_token),
    );
    assert_eq!(s, 201, "invite {display_name} failed: {inv:?}");
    let (s, joined) = pj(
        "POST",
        &format!("{}/join/redeem", hub.base),
        Some(json!({
            "code": inv["code"].as_str().unwrap_or(""),
            "computer_name": display_name,
        })),
        None,
    );
    assert_eq!(s, 201, "redeem for {display_name} failed: {joined:?}");
    Member {
        token: joined["token"].as_str().unwrap().to_string(),
        host: joined["host_id"].as_str().unwrap().to_string(),
        person_id: joined["person_id"].as_str().unwrap().to_string(),
    }
}

fn setup_member_hub(projects: &[&str]) -> (Hub, Member) {
    let hub = setup_hub();
    enable_sign_in(&hub);
    let member = invite_member(&hub, "Mia Member", projects);
    (hub, member)
}

// ---------------------------------------------------------------------------
// MCP call helpers
// ---------------------------------------------------------------------------

fn mcp_call(base: &str, bearer: &str, params: Value) -> (u16, Value) {
    pj(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": params,
        })),
        Some(bearer),
    )
}

fn mcp_tool(base: &str, bearer: &str, tool: &str, args: Value) -> Value {
    let (s, resp) = mcp_call(base, bearer, json!({"name": tool, "arguments": args}));
    assert_eq!(s, 200, "tools/call {tool} returned HTTP {s}: {resp:?}");
    resp
}

fn mcp_meta(base: &str, bearer: &str, tool: &str, args: Value) -> Value {
    let (s, resp) = mcp_call(
        base,
        bearer,
        json!({"name": "team_call_tool", "arguments": {"name": tool, "arguments": args}}),
    );
    assert_eq!(s, 200, "team_call_tool → {tool} returned HTTP {s}: {resp:?}");
    resp
}

/// Assert the call produced a tool error and return its text.
fn tool_err(resp: &Value, label: &str) -> String {
    assert_eq!(
        resp["result"]["isError"],
        json!(true),
        "{label}: expected an error result, got {resp:?}"
    );
    resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

/// Assert the tool call succeeded.
fn tool_ok(resp: &Value, label: &str) {
    assert_eq!(
        resp["result"]["isError"],
        json!(false),
        "{label}: expected success, got {resp:?}"
    );
}

/// Scan a serialized response for content the member must never see.
fn assert_no_leak(label: &str, resp: &Value, forbidden: &[&str]) {
    let text = serde_json::to_string(resp).unwrap_or_default();
    for word in forbidden {
        assert!(
            !text.contains(word),
            "{label}: leaked forbidden content {word:?}: {text}"
        );
    }
}

/// Replace each caller-known ID with a placeholder so error texts can be compared
/// byte-for-byte: a hidden real ID must produce exactly the same error as a missing one,
/// apart from echoing back the very string the caller sent.
fn mask_ids(text: &str, ids: &[&str]) -> String {
    let mut out = text.to_string();
    for &id in ids {
        out = out.replace(id, "<ID>");
    }
    out
}

/// Arguments that aim every tool at the given resource IDs.
fn sweep_args(name: &str, project: &str, task: &str, thread: &str, area: &str) -> Value {
    match name {
        "team_overview" | "next_task" | "check_decisions" | "list_project_members"
        | "update_project" => json!({"project_id": project}),
        "list_tasks" => json!({"project_id": project, "status": "queued"}),
        "claim_task" | "heartbeat" | "update_task" | "log_task_entry" | "get_task_timeline" => {
            json!({"task_id": task, "status": "running", "title": "x", "body": "x"})
        }
        "submit_evidence" => json!({"task_id": task, "decision": "pass", "reason": "x"}),
        "open_decision" | "ask_user_question" => json!({"project_id": project, "title": "x"}),
        "create_task" => json!({"project_id": project, "area_id": "api", "title": "x"}),
        "update_decision" => json!({"thread_id": thread, "title": "x"}),
        "gateway_list_connections" => json!({}),
        "gateway_call_tool" => {
            json!({"name": "team_overview", "arguments": {"project_id": project}})
        }
        "list_area_commits" => json!({"area_id": area}),
        "update_area" => json!({"area_id": area, "description": "x"}),
        "assign_project_member" => json!({"project_id": project, "peer_id": "some-peer"}),
        other => panic!("unmapped tool in sentinel sweep: {other}"),
    }
}

// ---------------------------------------------------------------------------
// (1) Every MCP tool must hide the sentinel project and treat hidden real IDs
//     exactly like missing IDs — both directly and via team_call_tool.
// ---------------------------------------------------------------------------

#[test]
fn member_tools_hide_sentinel_project_and_match_missing_id_errors() {
    let hub = setup_hub();
    enable_sign_in(&hub);
    let mia = invite_member(&hub, "Mia Member", &["peers-bridge"]);
    let base = hub.base.clone();

    let hidden_ids = [
        hub.hidden_project.as_str(),
        hub.hidden_task.as_str(),
        hub.hidden_thread.as_str(),
        hub.hidden_area.as_str(),
    ];
    let ghost_ids = [GHOST_PROJECT, GHOST_TASK, GHOST_THREAD, GHOST_AREA];

    for &tool in crate::mcp::MCP_TOOL_NAMES {
        let hidden_args =
            sweep_args(tool, hidden_ids[0], hidden_ids[1], hidden_ids[2], hidden_ids[3]);
        let ghost_args = sweep_args(tool, ghost_ids[0], ghost_ids[1], ghost_ids[2], ghost_ids[3]);

        // Direct tools/call with the hidden project's real IDs: error, no sentinel.
        let resp = mcp_tool(&base, &mia.token, tool, hidden_args.clone());
        let err_hidden = tool_err(&resp, &format!("{tool} (hidden)"));
        assert_no_leak(&format!("{tool} hidden"), &resp, &[SENTINEL]);

        // Direct tools/call with nonexistent IDs: the same kind of error.
        let resp = mcp_tool(&base, &mia.token, tool, ghost_args.clone());
        let err_ghost = tool_err(&resp, &format!("{tool} (missing)"));
        assert_no_leak(&format!("{tool} missing"), &resp, &[SENTINEL]);

        // Masking only the ID the caller itself supplied, the two errors are identical.
        assert_eq!(
            mask_ids(&err_hidden, &hidden_ids),
            mask_ids(&err_ghost, &ghost_ids),
            "{tool}: error for a hidden real ID differs from a missing ID"
        );

        // The same two probes through the team_call_tool meta-tool.
        let resp = mcp_meta(&base, &mia.token, tool, hidden_args);
        let meta_err_hidden = tool_err(&resp, &format!("{tool} via meta (hidden)"));
        assert_no_leak(&format!("{tool} meta hidden"), &resp, &[SENTINEL]);

        let resp = mcp_meta(&base, &mia.token, tool, ghost_args);
        let meta_err_ghost = tool_err(&resp, &format!("{tool} via meta (missing)"));
        assert_no_leak(&format!("{tool} meta missing"), &resp, &[SENTINEL]);
        assert_eq!(
            mask_ids(&meta_err_hidden, &hidden_ids),
            mask_ids(&meta_err_ghost, &ghost_ids),
            "{tool} via meta: error for a hidden real ID differs from a missing ID"
        );
    }

    // Unscoped listing calls succeed for the shared project but never mention the
    // hidden project, its tasks, or its threads.
    let unscoped_forbidden = [
        SENTINEL,
        hub.hidden_project.as_str(),
        hub.hidden_task.as_str(),
        hub.hidden_thread.as_str(),
        "acme/secret-94827",
    ];
    for (tool, args) in [
        ("team_overview", json!({})),
        ("list_tasks", json!({})),
        ("next_task", json!({})),
        ("check_decisions", json!({})),
    ] {
        let resp = mcp_tool(&base, &mia.token, tool, args);
        tool_ok(&resp, tool);
        assert_no_leak(tool, &resp, &unscoped_forbidden);
    }

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

// ---------------------------------------------------------------------------
// (2) Member devices only reach /mcp, /heartbeat, /evidence, and /join;
//     everything else answers 403 member_route_forbidden. Heartbeats about
//     hidden tasks are 404, exactly like missing tasks.
// ---------------------------------------------------------------------------

#[test]
fn member_rest_routes_forbidden_and_heartbeat_scoped_to_shared_tasks() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let member = mia.token.clone();

    let forbidden_routes: &[(&str, &str)] = &[
        ("GET", "/api/team/stream"),
        ("GET", "/api/projects"),
        ("GET", "/api/tasks"),
        ("GET", "/api/tasks/T-01"),
        ("GET", "/api/threads"),
        ("GET", "/api/inbox"),
        ("GET", "/api/wbs"),
        ("GET", "/api/areas"),
        ("GET", "/api/people"),
        ("GET", "/api/auth/me"),
        ("GET", "/api/devices/installer"),
        ("GET", "/health"),
        ("POST", "/api/tasks"),
        ("POST", "/api/people/invite"),
        ("POST", "/api/tasks/T-01/approve-proposal"),
        ("PUT", "/api/people/PER-NOT-REAL/projects"),
        ("PUT", "/api/access/require-sign-in"),
        ("PATCH", "/api/tasks/T-01"),
        ("DELETE", "/api/people/PER-NOT-REAL"),
    ];
    for (method, path) in forbidden_routes {
        let (s, body) = pj(method, &format!("{base}{path}"), None, Some(&member));
        assert_eq!(s, 403, "{method} {path} for a member returned {s}: {body:?}");
        assert_eq!(
            body["code"], "member_route_forbidden",
            "{method} {path}: {body:?}"
        );
        assert!(
            body["error"]
                .as_str()
                .unwrap_or("")
                .contains("Invited member devices"),
            "{method} {path}: {body:?}"
        );
    }

    // The member's own routes stay open.
    let resp = agent()
        .get(&format!("{base}/join"))
        .set("Authorization", &format!("Bearer {member}"))
        .call()
        .expect("GET /join for member");
    assert_eq!(resp.status(), 200);
    assert!(
        resp.header("Content-Type")
            .unwrap_or("")
            .starts_with("text/html")
    );
    let (s, hb) = pj(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({})),
        Some(&member),
    );
    assert_eq!(s, 200, "member heartbeat ping failed: {hb:?}");
    assert_eq!(hb["ok"], true);

    // A heartbeat about a hidden task is 404 with the same body as for a missing task.
    let (s, hidden_body) = pj(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": hub.hidden_task})),
        Some(&member),
    );
    assert_eq!(s, 404, "heartbeat for hidden task: {hidden_body:?}");
    let (s, ghost_body) = pj(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": GHOST_TASK})),
        Some(&member),
    );
    assert_eq!(s, 404, "heartbeat for missing task: {ghost_body:?}");
    assert_eq!(
        mask_ids(hidden_body["error"].as_str().unwrap_or(""), &[hub.hidden_task.as_str()]),
        mask_ids(ghost_body["error"].as_str().unwrap_or(""), &[GHOST_TASK]),
        "heartbeat error for a hidden task differs from a missing task"
    );
    assert!(!format!("{hidden_body:?}").contains(SENTINEL));

    // A heartbeat about an unassigned shared task is rejected; once claimed it succeeds.
    let t = create_task_in(&hub, "peers-bridge", "api", "heartbeat target");
    let (s, hb_unowned) = pj(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": t})),
        Some(&member),
    );
    assert_eq!(s, 403, "member heartbeat for unassigned task should fail: {hb_unowned:?}");
    let resp = mcp_tool(&base, &member, "claim_task", json!({"task_id": t, "status": "running"}));
    tool_ok(&resp, "member claim shared task for heartbeat");
    let (s, hb) = pj(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": t, "peer_id": "spoofed-owner"})),
        Some(&member),
    );
    assert_eq!(s, 200, "member heartbeat for own shared task failed: {hb:?}");
    assert_eq!(hb["task_id"], t.as_str());

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

// ---------------------------------------------------------------------------
// (3) Members can never close tasks (verified/done/cancelled/human_closed),
//     and their evidence always parks a task in verifying, never verified.
// ---------------------------------------------------------------------------

#[test]
fn member_cannot_close_tasks_and_evidence_stays_verifying() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let ty = invite_member(&hub, "Ty Member", &["peers-bridge"]);
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();

    let t_mia = create_task_in(&hub, "peers-bridge", "api", "mia own work");
    let t_ty = create_task_in(&hub, "peers-bridge", "api", "ty own work");

    let resp = mcp_tool(
        &base,
        &mia.token,
        "claim_task",
        json!({"task_id": t_mia, "status": "running"}),
    );
    tool_ok(&resp, "mia claim");
    assert_eq!(resp["result"]["structuredContent"]["status"], "running");
    assert_eq!(
        resp["result"]["structuredContent"]["assignee_id"],
        mia.host.as_str()
    );

    let resp = mcp_tool(
        &base,
        &ty.token,
        "claim_task",
        json!({"task_id": t_ty, "status": "running"}),
    );
    tool_ok(&resp, "ty claim");

    // Taking over another member's task is refused.
    let resp = mcp_tool(
        &base,
        &mia.token,
        "claim_task",
        json!({"task_id": t_ty, "status": "running"}),
    );
    let err = tool_err(&resp, "mia claims ty's task");
    assert!(err.contains("belongs to another member"), "{err}");

    // No closing status is accepted — on their own task or another member's.
    for tid in [&t_mia, &t_ty] {
        for status in ["verified", "done", "cancelled", "human_closed"] {
            let resp = mcp_tool(
                &base,
                &mia.token,
                "claim_task",
                json!({"task_id": tid, "status": status}),
            );
            let err = tool_err(&resp, &format!("claim {status} on {tid}"));
            assert!(
                err.contains("Invited members cannot set status"),
                "claim {status} on {tid}: {err}"
            );

            let resp = mcp_meta(
                &base,
                &mia.token,
                "claim_task",
                json!({"task_id": tid, "status": status}),
            );
            let err = tool_err(&resp, &format!("team_call_tool claim {status} on {tid}"));
            assert!(
                err.contains("Invited members cannot set status"),
                "team_call_tool claim {status} on {tid}: {err}"
            );
        }
    }

    // REST mutation routes are blocked at the gate before any task logic.
    let (s, body) = pj(
        "PATCH",
        &format!("{base}/api/tasks/{t_mia}"),
        Some(json!({"status": "done"})),
        Some(&mia.token),
    );
    assert_eq!(s, 403, "member PATCH task returned {s}: {body:?}");
    assert_eq!(body["code"], "member_route_forbidden");

    // Member submit_evidence stores the evidence but parks the task in verifying.
    let resp = mcp_tool(
        &base,
        &mia.token,
        "submit_evidence",
        json!({
            "task_id": t_mia,
            "decision": "pass",
            "reason": "mia re-checked her work",
            "producer_model": "zai/glm-5",
            "fork_id": "fk-mia-own",
        }),
    );
    tool_ok(&resp, "member submit_evidence");
    let sc = &resp["result"]["structuredContent"];
    assert_eq!(sc["task_status"], "verifying", "{resp:?}");
    assert_eq!(sc["reject_reason"], "member_check_pending");
    assert_eq!(sc["pending_owner_check"], true);

    // The REST evidence route behaves the same way.
    let (s, body) = pj(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_mia,
            "fork_id": "fk-mia-rest",
            "verdict": {
                "decision": "pass",
                "reason": "mia second check over REST",
                "producer_model": "zai/glm-5",
            },
        })),
        Some(&mia.token),
    );
    assert_eq!(s, 422, "member REST evidence returned {s}: {body:?}");
    assert_eq!(body["task_status"], "verifying", "{body:?}");
    assert_eq!(body["reject_reason"], "member_check_pending");

    // The task is never verified, and the evidence is archived for the owner.
    let (_, task) = pj(
        "GET",
        &format!("{base}/api/tasks/{t_mia}"),
        None,
        Some(&owner),
    );
    assert_eq!(task["status"], "verifying", "{task:?}");
    let (_, ev) = pj(
        "GET",
        &format!("{base}/api/tasks/{t_mia}/evidence"),
        None,
        Some(&owner),
    );
    let count = ev["evidence"].as_array().map(Vec::len).unwrap_or(0);
    assert_eq!(count, 2, "expected both member evidence rows: {ev:?}");

    // Members are never asked to verify anyone's work.
    let resp = mcp_tool(&base, &mia.token, "next_task", json!({"project_id": "peers-bridge"}));
    tool_ok(&resp, "member next_task");
    assert_eq!(
        resp["result"]["structuredContent"]["tasks_to_check"],
        json!([]),
        "member next_task must never offer check work: {resp:?}"
    );

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

// ---------------------------------------------------------------------------
// (4) Spoofed actor/author/created_by are ignored; members cannot edit
//     other people's tasks, decisions, or already-decided threads.
// ---------------------------------------------------------------------------

#[test]
fn member_cannot_spoof_actor_or_edit_others_work() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let ty = invite_member(&hub, "Ty Member", &["peers-bridge"]);
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();

    // claim_task ignores a spoofed `actor`.
    let t_mia = create_task_in(&hub, "peers-bridge", "api", "mia claimed work");
    let resp = mcp_tool(
        &base,
        &mia.token,
        "claim_task",
        json!({"task_id": t_mia, "status": "running", "actor": "mac-coder"}),
    );
    tool_ok(&resp, "mia claim with spoofed actor");
    let (_, audit) = pj(
        "GET",
        &format!("{base}/api/tasks/{t_mia}/audit"),
        None,
        Some(&owner),
    );
    let entries = audit["audit"].as_array().unwrap();
    assert!(
        !entries.iter().any(|e| e["actor"] == "mac-coder"),
        "spoofed actor recorded in audit: {entries:?}"
    );
    assert!(
        entries
            .iter()
            .any(|e| e["actor"] == mia.host.as_str() && e["event"] == "transition"),
        "claim not recorded under the member's host: {entries:?}"
    );

    // log_task_entry ignores a spoofed `author`.
    let resp = mcp_tool(
        &base,
        &mia.token,
        "log_task_entry",
        json!({"task_id": t_mia, "body": "progress note", "author": "human"}),
    );
    tool_ok(&resp, "mia worklog with spoofed author");
    let (_, timeline) = pj(
        "GET",
        &format!("{base}/api/tasks/{t_mia}/timeline"),
        None,
        Some(&owner),
    );
    let entries = timeline["entries"].as_array().unwrap();
    assert!(
        !entries.iter().any(|c| c["author"] == "human" || c["author"] == "mac-coder"),
        "spoofed author recorded in timeline: {entries:?}"
    );
    assert!(
        entries
            .iter()
            .any(|c| c["author"] == mia.host.as_str() && c["type"] == "worklog"),
        "worklog not recorded under the member's host: {entries:?}"
    );

    // create_task ignores spoofed created_by/assignee/verifier/status.
    let resp = mcp_tool(
        &base,
        &mia.token,
        "create_task",
        json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "mia proposal",
            "created_by": "mac-coder",
            "assignee_id": "mac-coder",
            "verifier_id": "mac-coder",
            "status": "done",
        }),
    );
    tool_ok(&resp, "member create_task");
    let sc = &resp["result"]["structuredContent"];
    assert_eq!(sc["created_by"], mia.host.as_str(), "{resp:?}");
    assert_eq!(sc["status"], "queued", "{resp:?}");
    assert!(sc["assignee_id"].is_null(), "{resp:?}");
    assert!(sc["verifier_id"].is_null(), "{resp:?}");
    assert_eq!(sc["proposed_by_person_id"], mia.person_id.as_str(), "{resp:?}");
    assert!(sc["approved_at"].is_null(), "{resp:?}");

    // open_decision ignores a spoofed created_by.
    let resp = mcp_tool(
        &base,
        &mia.token,
        "open_decision",
        json!({
            "project_id": "peers-bridge",
            "title": "mia decision",
            "created_by": "human",
        }),
    );
    tool_ok(&resp, "member open_decision");
    let mia_thread = resp["result"]["structuredContent"]["thread_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, threads) = pj(
        "GET",
        &format!("{base}/api/threads?project_id=peers-bridge"),
        None,
        Some(&owner),
    );
    let th = threads["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["thread_id"] == json!(mia_thread))
        .unwrap_or_else(|| panic!("mia thread missing from owner list: {threads:?}"));
    assert_eq!(th["created_by"], mia.host.as_str(), "{th:?}");

    // Members cannot edit another member's task or an owner's task.
    let t_ty = create_task_in(&hub, "peers-bridge", "api", "ty work");
    let resp = mcp_tool(
        &base,
        &ty.token,
        "claim_task",
        json!({"task_id": t_ty, "status": "running"}),
    );
    tool_ok(&resp, "ty claim");
    for tid in [&t_ty, "T-01"] {
        let resp = mcp_tool(
            &base,
            &mia.token,
            "update_task",
            json!({"task_id": tid, "title": "hijacked"}),
        );
        let err = tool_err(&resp, &format!("mia updates {tid}"));
        assert!(
            err.contains("You can only edit your own unapproved proposal"),
            "update {tid}: {err}"
        );
    }

    // Members cannot edit other people's decisions.
    let resp = mcp_tool(
        &base,
        &ty.token,
        "open_decision",
        json!({"project_id": "peers-bridge", "title": "ty decision"}),
    );
    tool_ok(&resp, "ty open_decision");
    let ty_thread = resp["result"]["structuredContent"]["thread_id"]
        .as_str()
        .unwrap()
        .to_string();
    let resp = mcp_tool(
        &base,
        &mia.token,
        "update_decision",
        json!({"thread_id": ty_thread, "title": "hijacked"}),
    );
    let err = tool_err(&resp, "mia updates ty's decision");
    assert!(err.contains("You can only update your own decisions"), "{err}");

    // The owner decides mia's thread; after that mia cannot touch it anymore.
    let (s, body) = pj(
        "POST",
        &format!("{base}/api/threads/{mia_thread}/resolve"),
        Some(json!({"resolution": "approved", "decided_by": "human"})),
        Some(&owner),
    );
    assert_eq!(s, 200, "resolve mia thread failed: {body:?}");
    let resp = mcp_tool(
        &base,
        &mia.token,
        "update_decision",
        json!({"thread_id": mia_thread, "title": "after the decision"}),
    );
    let err = tool_err(&resp, "mia updates her decided thread");
    assert!(
        err.contains("Cannot modify a decision that the owner already decided"),
        "{err}"
    );

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

// ---------------------------------------------------------------------------
// (5) A member's task proposal is invisible and unclaimable for the owner's
//     agents until the owner approves it.
// ---------------------------------------------------------------------------

#[test]
fn member_proposal_hidden_from_owner_agent_until_approved() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let owner_agent = hub.owner_agent_token.clone();
    let owner = hub.owner_token.clone();

    let resp = mcp_tool(
        &base,
        &mia.token,
        "create_task",
        json!({"project_id": "peers-bridge", "area_id": "api", "title": "mia proposal"}),
    );
    tool_ok(&resp, "member proposal");
    let proposal = resp["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        resp["result"]["structuredContent"]["status"],
        "queued"
    );
    assert!(resp["result"]["structuredContent"]["approved_at"].is_null());

    // Mia sees her own pending proposal in list_tasks, not as actionable work in next_task.
    let resp = mcp_tool(&base, &mia.token, "list_tasks", json!({}));
    tool_ok(&resp, "mia list_tasks");
    assert!(
        resp["result"]["structuredContent"]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == json!(proposal)),
        "mia cannot see her own proposal in list_tasks: {resp:?}"
    );
    let resp = mcp_tool(&base, &mia.token, "next_task", json!({}));
    tool_ok(&resp, "mia next_task");
    let sc = &resp["result"]["structuredContent"];
    for key in ["actionable_tasks", "tasks_to_check", "waiting_tasks"] {
        let arr = sc[key].as_array().unwrap();
        assert!(
            !arr.iter().any(|t| t["task_id"] == json!(proposal)),
            "{key} exposes the unapproved proposal {proposal} to proposer: {sc:?}"
        );
    }

    // The owner's agent is neither offered the proposal nor allowed to claim it.
    let resp = mcp_tool(
        &base,
        &owner_agent,
        "next_task",
        json!({"project_id": "peers-bridge"}),
    );
    tool_ok(&resp, "owner agent next_task");
    let sc = &resp["result"]["structuredContent"];
    for key in ["actionable_tasks", "tasks_to_check", "waiting_tasks"] {
        let arr = sc[key].as_array().unwrap();
        assert!(
            !arr.iter().any(|t| t["task_id"] == json!(proposal)),
            "{key} exposes the unapproved proposal {proposal}: {sc:?}"
        );
    }

    let resp = mcp_tool(
        &base,
        &owner_agent,
        "claim_task",
        json!({"task_id": proposal, "status": "running"}),
    );
    let err = tool_err(&resp, "owner agent claims proposal");
    assert!(
        err.contains("proposal awaiting owner approval"),
        "claim before approval: {err}"
    );

    // The owner approves; from then on it is normal, claimable work.
    let (s, task) = pj(
        "POST",
        &format!("{base}/api/tasks/{proposal}/approve-proposal"),
        None,
        Some(&owner),
    );
    assert_eq!(s, 200, "approve-proposal failed: {task:?}");
    assert!(task["approved_at"].as_i64().is_some(), "{task:?}");

    let resp = mcp_tool(
        &base,
        &owner_agent,
        "next_task",
        json!({"project_id": "peers-bridge"}),
    );
    tool_ok(&resp, "owner agent next_task after approval");
    let sc = &resp["result"]["structuredContent"];
    assert!(
        sc["actionable_tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == json!(proposal)),
        "approved proposal not actionable: {sc:?}"
    );

    let resp = mcp_tool(
        &base,
        &owner_agent,
        "claim_task",
        json!({"task_id": proposal, "status": "running"}),
    );
    tool_ok(&resp, "owner agent claims approved proposal");

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn unapproved_proposal_rejects_direct_non_cancel_transitions() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();

    let resp = mcp_tool(
        &base,
        &mia.token,
        "create_task",
        json!({"project_id": "peers-bridge", "area_id": "api", "title": "proposal transition check"}),
    );
    tool_ok(&resp, "create proposal");
    let proposal = resp["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();

    for status in ["queued", "running", "verifying", "verified", "done", "human_closed"] {
        let (code, body) = pj(
            "POST",
            &format!("{base}/api/tasks/{proposal}/transition"),
            Some(json!({"status": status, "actor": "human"})),
            Some(&owner),
        );
        assert_eq!(code, 409, "expected 409 for {status}, got {code}: {body:?}");
        let err = body["error"].as_str().unwrap_or("");
        assert!(
            err.contains("approve-proposal"),
            "expected approve-proposal guidance for {status}, got: {body:?}"
        );
    }

    // Approving enables normal transitions.
    let (code, approved) = pj(
        "POST",
        &format!("{base}/api/tasks/{proposal}/approve-proposal"),
        None,
        Some(&owner),
    );
    assert_eq!(code, 200, "approve-proposal failed: {approved:?}");
    let (code, moved) = pj(
        "POST",
        &format!("{base}/api/tasks/{proposal}/transition"),
        Some(json!({"status": "running", "actor": "human"})),
        Some(&owner),
    );
    assert_eq!(code, 200, "transition after approval failed: {moved:?}");
    assert_eq!(moved["status"], "running");

    // Cancelling an unapproved proposal remains allowed so owners can dismiss it.
    let resp = mcp_tool(
        &base,
        &mia.token,
        "create_task",
        json!({"project_id": "peers-bridge", "area_id": "api", "title": "proposal to cancel"}),
    );
    tool_ok(&resp, "create second proposal");
    let to_cancel = resp["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, cancelled) = pj(
        "POST",
        &format!("{base}/api/tasks/{to_cancel}/transition"),
        Some(json!({"status": "cancelled", "actor": "human"})),
        Some(&owner),
    );
    assert_eq!(code, 200, "cancel unapproved proposal failed: {cancelled:?}");
    assert_eq!(cancelled["status"], "cancelled");

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn unapproved_proposal_rejected_in_member_claim_tasks_to_check_and_evidence() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let owner_agent = hub.owner_agent_token.clone();

    // Create an unapproved member proposal.
    let resp = mcp_tool(
        &base,
        &mia.token,
        "create_task",
        json!({"project_id": "peers-bridge", "area_id": "api", "title": "proposal gating check"}),
    );
    tool_ok(&resp, "create proposal");
    let proposal = resp["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();

    // (1) Member MCP claim_task rejects running and verifying on an unapproved proposal.
    for status in ["running", "verifying"] {
        let resp = mcp_tool(
            &base,
            &mia.token,
            "claim_task",
            json!({"task_id": proposal, "status": status}),
        );
        let err = tool_err(&resp, &format!("member claim_task {status}"));
        assert!(
            err.contains("approval"),
            "expected approval error for member claim_task {status}, got: {err}"
        );
    }

    // Place the unapproved proposal in verifying directly in SQLite for tasks_to_check coverage.
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE tasks SET status = 'verifying', assignee_id = ?1 WHERE task_id = ?2",
            rusqlite::params![mia.host, proposal],
        )
        .unwrap();
    }

    // (2) Owner next_task excludes unapproved proposals from tasks_to_check.
    let resp = mcp_tool(
        &base,
        &owner_agent,
        "next_task",
        json!({"project_id": "peers-bridge"}),
    );
    tool_ok(&resp, "owner next_task");
    let to_check = resp["result"]["structuredContent"]["tasks_to_check"]
        .as_array()
        .unwrap();
    assert!(
        !to_check.iter().any(|t| t["task_id"] == json!(proposal)),
        "tasks_to_check must exclude unapproved proposal {proposal}: {to_check:?}"
    );

    // (3a) Member MCP submit_evidence rejects unapproved proposals (pass and fail).
    for decision in ["pass", "fail"] {
        let resp = mcp_tool(
            &base,
            &mia.token,
            "submit_evidence",
            json!({
                "task_id": proposal,
                "decision": decision,
                "reason": "proposal check",
                "producer_model": "zai/glm-5",
                "coder_model": "anthropic/claude",
                "fork_id": format!("fk-mem-{decision}"),
            }),
        );
        let err = tool_err(&resp, &format!("member submit_evidence {decision}"));
        assert!(
            err.contains("approve-proposal"),
            "expected approve-proposal error for member submit_evidence {decision}, got: {err}"
        );
    }

    // (3b) Owner MCP submit_evidence rejects unapproved proposals (pass and fail).
    for decision in ["pass", "fail"] {
        let resp = mcp_tool(
            &base,
            &owner_agent,
            "submit_evidence",
            json!({
                "task_id": proposal,
                "decision": decision,
                "reason": "owner proposal check",
                "producer_model": "google/gemini",
                "coder_model": "anthropic/claude",
                "fork_id": format!("fk-own-{decision}"),
            }),
        );
        let err = tool_err(&resp, &format!("owner submit_evidence {decision}"));
        assert!(
            err.contains("approve-proposal"),
            "expected approve-proposal error for owner submit_evidence {decision}, got: {err}"
        );
    }

    // (3c) REST POST /evidence rejects unapproved proposals with 409 for both owner and member.
    for (label, tok) in [("owner", &owner_agent), ("member", &mia.token)] {
        for decision in ["pass", "fail"] {
            let (code, body) = pj(
                "POST",
                &format!("{base}/evidence"),
                Some(json!({
                    "task_id": proposal,
                    "fork_id": format!("fk-rest-{label}-{decision}"),
                    "verdict": {
                        "decision": decision,
                        "reason": "rest proposal check",
                        "producer_model": "google/gemini",
                        "coder_model": "anthropic/claude",
                    },
                })),
                Some(tok),
            );
            assert_eq!(
                code, 409,
                "expected 409 for {label} POST /evidence {decision}, got {code}: {body:?}"
            );
            let err = body["error"].as_str().unwrap_or("");
            assert!(
                err.contains("approve-proposal"),
                "expected approve-proposal guidance for {label} POST /evidence {decision}, got: {body:?}"
            );
        }
    }

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn member_next_task_excludes_unapproved_proposal_until_approved() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();

    let resp = mcp_tool(
        &base,
        &mia.token,
        "create_task",
        json!({"project_id": "peers-bridge", "area_id": "api", "title": "pending proposal"}),
    );
    tool_ok(&resp, "member creates proposal");
    let proposal = resp["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(resp["result"]["structuredContent"]["approved_at"].is_null());

    // Proposer can still inspect the pending proposal in list_tasks.
    let resp = mcp_tool(
        &base,
        &mia.token,
        "list_tasks",
        json!({"project_id": "peers-bridge"}),
    );
    tool_ok(&resp, "member list_tasks before approval");
    assert!(
        resp["result"]["structuredContent"]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == json!(proposal)),
        "proposer should still see unapproved proposal in list_tasks: {resp:?}"
    );

    // Unapproved proposal must not be offered as actionable work in next_task.
    let resp = mcp_tool(
        &base,
        &mia.token,
        "next_task",
        json!({"project_id": "peers-bridge"}),
    );
    tool_ok(&resp, "member next_task before approval");
    let sc = &resp["result"]["structuredContent"];
    for key in ["actionable_tasks", "tasks_to_check", "waiting_tasks"] {
        assert!(
            !sc[key]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["task_id"] == json!(proposal)),
            "{key} must exclude unapproved proposal {proposal}: {sc:?}"
        );
    }

    // Once approved by the owner, the member sees it as actionable work in next_task.
    let (s, approved) = pj(
        "POST",
        &format!("{base}/api/tasks/{proposal}/approve-proposal"),
        None,
        Some(&owner),
    );
    assert_eq!(s, 200, "approve-proposal failed: {approved:?}");
    assert!(approved["approved_at"].as_i64().is_some(), "{approved:?}");

    let resp = mcp_tool(
        &base,
        &mia.token,
        "next_task",
        json!({"project_id": "peers-bridge"}),
    );
    tool_ok(&resp, "member next_task after approval");
    let sc = &resp["result"]["structuredContent"];
    assert!(
        sc["actionable_tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == json!(proposal)),
        "approved proposal must be actionable in member next_task: {sc:?}"
    );

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

// ---------------------------------------------------------------------------
// (6) Removing a person or unsharing a project takes effect immediately:
//     tokens die with 401, active tasks requeue, history and audit stay.
// ---------------------------------------------------------------------------

#[test]
fn person_removal_and_unshare_requeue_and_revoke_access() {
    let hub = setup_hub();
    insert_project(
        &hub,
        "unshare-proj-94827",
        "Unshare target",
        "acme/unshare-94827",
        "Project that will be unshared.",
        "uns-api-94827",
    );
    enable_sign_in(&hub);
    let mia = invite_member(&hub, "Mia Member", &["peers-bridge", "unshare-proj-94827"]);
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();
    let member = mia.token.clone();
    let person_id = mia.person_id.clone();

    let t_pb_run = create_task_in(&hub, "peers-bridge", "api", "pb running work");
    let t_pb_blk = create_task_in(&hub, "peers-bridge", "api", "pb blocked work");
    let t_pb_done = create_task_in(&hub, "peers-bridge", "api", "pb done work");
    let t_un_run = create_task_in(&hub, "unshare-proj-94827", "uns-api-94827", "unshared work");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).expect("open hub db");
        for (tid, status, actor) in [
            (&t_pb_run, "running", mia.host.as_str()),
            (&t_pb_blk, "blocked", mia.host.as_str()),
            (&t_un_run, "running", mia.host.as_str()),
            (&t_pb_done, "running", mia.host.as_str()),
            (&t_pb_done, "done", "human"),
        ] {
            db::transition_task(
                &conn,
                tid,
                status,
                actor,
                None,
                Some(mia.host.as_str()),
                None,
            )
            .unwrap();
        }
    }

    // Before the change, the member sees the soon-to-be-unshared project.
    let resp = mcp_tool(&base, &member, "list_tasks", json!({}));
    tool_ok(&resp, "member list_tasks before unshare");
    assert!(resp.to_string().contains(&t_un_run), "{resp:?}");

    // Unsharing hides the project and requeues its active task.
    let (s, body) = pj(
        "PUT",
        &format!("{base}/api/people/{person_id}/projects"),
        Some(json!({"project_ids": ["peers-bridge"]})),
        Some(&owner),
    );
    assert_eq!(s, 200, "unshare failed: {body:?}");
    assert_eq!(body["released_tasks"], 1, "{body:?}");

    let resp = mcp_tool(&base, &member, "list_tasks", json!({}));
    tool_ok(&resp, "member list_tasks after unshare");
    assert!(
        !resp.to_string().contains(&t_un_run),
        "unshared task still visible: {resp:?}"
    );
    let resp = mcp_tool(
        &base,
        &member,
        "team_overview",
        json!({"project_id": "unshare-proj-94827"}),
    );
    let err = tool_err(&resp, "member overview of unshared project");
    assert!(err.contains("Project not found"), "{err}");
    let (s, hb) = pj(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": t_un_run})),
        Some(&member),
    );
    assert_eq!(s, 404, "heartbeat for unshared task: {hb:?}");
    let (_, task) = pj(
        "GET",
        &format!("{base}/api/tasks/{t_un_run}"),
        None,
        Some(&owner),
    );
    assert_eq!(task["status"], "queued", "{task:?}");
    let (_, task) = pj(
        "GET",
        &format!("{base}/api/tasks/{t_pb_run}"),
        None,
        Some(&owner),
    );
    assert_eq!(task["status"], "running", "{task:?}");

    // Removing the person kills the token immediately.
    let (s, body) = pj(
        "DELETE",
        &format!("{base}/api/people/{person_id}"),
        None,
        Some(&owner),
    );
    assert_eq!(s, 200, "remove person failed: {body:?}");
    assert_eq!(body["revoked_devices"], 1, "{body:?}");
    assert_eq!(body["released_tasks"], 2, "{body:?}");

    let (s, resp) = mcp_call(&base, &member, json!({"name": "team_overview", "arguments": {}}));
    assert_eq!(s, 401, "removed member MCP call returned {s}: {resp:?}");
    assert!(
        resp["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("Invalid or revoked MCP device Bearer token"),
        "{resp:?}"
    );
    let (s, hb) = pj("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&member));
    assert_eq!(s, 401, "removed member heartbeat returned {s}: {hb:?}");
    assert!(
        hb["error"].as_str().unwrap_or("").contains("Invalid or revoked device token"),
        "{hb:?}"
    );

    // Running work went back to the queue; blocked work stays blocked without an
    // assignee; finished work and its audit trail are untouched.
    let (_, task) = pj(
        "GET",
        &format!("{base}/api/tasks/{t_pb_run}"),
        None,
        Some(&owner),
    );
    assert_eq!(task["status"], "queued", "{task:?}");
    assert!(task["assignee_id"].is_null(), "{task:?}");
    let (_, task) = pj(
        "GET",
        &format!("{base}/api/tasks/{t_pb_blk}"),
        None,
        Some(&owner),
    );
    assert_eq!(task["status"], "blocked", "{task:?}");
    assert!(task["assignee_id"].is_null(), "{task:?}");
    let (_, task) = pj(
        "GET",
        &format!("{base}/api/tasks/{t_pb_done}"),
        None,
        Some(&owner),
    );
    assert_eq!(task["status"], "done", "{task:?}");
    assert_eq!(task["assignee_id"], mia.host.as_str(), "{task:?}");

    // The requeue decisions are audited, and earlier audit names survive.
    for (tid, event) in [(&t_un_run, "unshared_requeued"), (&t_pb_run, "person_removed_requeued"), (&t_pb_blk, "person_removed_requeued")] {
        let (_, audit) = pj(
            "GET",
            &format!("{base}/api/tasks/{tid}/audit"),
            None,
            Some(&owner),
        );
        let entries = audit["audit"].as_array().unwrap();
        assert!(
            entries.iter().any(|e| e["event"] == event),
            "{tid} missing {event} audit: {entries:?}"
        );
    }
    let (_, audit) = pj(
        "GET",
        &format!("{base}/api/tasks/{t_pb_done}/audit"),
        None,
        Some(&owner),
    );
    let entries = audit["audit"].as_array().unwrap();
    assert!(
        !entries.iter().any(|e| e["event"] == "person_removed_requeued"),
        "done task was touched by removal: {entries:?}"
    );
    assert!(
        entries.iter().any(|e| e["actor"] == mia.host.as_str()),
        "original audit names were lost: {entries:?}"
    );

    // The person shows up as removed, their invite is gone, and with no active
    // people left, sign-in can be turned off again.
    let (_, people) = pj("GET", &format!("{base}/api/people"), None, Some(&owner));
    let entry = people["people"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["person_id"] == json!(person_id))
        .unwrap_or_else(|| panic!("removed person missing from list: {people:?}"));
    assert_eq!(entry["status"], "removed", "{entry:?}");
    let (s, body) = pj(
        "POST",
        &format!("{base}/api/people/{person_id}/invite"),
        None,
        Some(&owner),
    );
    assert_eq!(s, 409, "invite for removed person returned {s}: {body:?}");
    let (s, body) = pj(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": false})),
        Some(&owner),
    );
    assert_eq!(s, 200, "disabling sign-in after removal: {body:?}");

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

// ---------------------------------------------------------------------------
// (7) Invite links are single-use, revoked on regeneration, expiring after
//     7 days, indistinguishable in every failure, and rate-limited.
// ---------------------------------------------------------------------------

#[test]
fn invite_lifecycle_single_use_revoked_expired_and_rate_limited() {
    let hub = setup_hub();
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();

    // Inviting people requires sign-in to be on first.
    let (s, body) = pj(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({"display_name": "Early Bird", "project_ids": ["peers-bridge"]})),
        Some(&owner),
    );
    assert_eq!(s, 409, "invite with sign-in off returned {s}: {body:?}");
    assert_eq!(body["code"], "turn_on_sign_in_first", "{body:?}");

    enable_sign_in(&hub);

    // Invite validation: unknown project and empty name are rejected.
    let (s, body) = pj(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({"display_name": "Ghost Hunter", "project_ids": [GHOST_PROJECT]})),
        Some(&owner),
    );
    assert_eq!(s, 404, "invite with unknown project returned {s}: {body:?}");
    let (s, body) = pj(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({"display_name": "   ", "project_ids": ["peers-bridge"]})),
        Some(&owner),
    );
    assert_eq!(s, 400, "invite with empty name returned {s}: {body:?}");

    // A real invite.
    let (s, inv) = pj(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({"display_name": "Mia Member", "project_ids": ["peers-bridge"]})),
        Some(&owner),
    );
    assert_eq!(s, 201, "invite failed: {inv:?}");
    let code1 = inv["code"].as_str().unwrap().to_string();
    let person_id = inv["person_id"].as_str().unwrap().to_string();
    assert!(inv["join_url"].as_str().unwrap().contains("/join#"), "{inv:?}");
    assert!(
        inv["expires_at"].as_i64().unwrap() > db::now_ms(),
        "invite must expire 7 days out: {inv:?}"
    );

    // Sign-in cannot be turned off while an invited person is active.
    let (s, body) = pj(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": false})),
        Some(&owner),
    );
    assert_eq!(s, 409, "disable sign-in with people returned {s}: {body:?}");
    assert_eq!(body["code"], "people_need_sign_in", "{body:?}");

    // Redeem once, successfully.
    let (s, joined) = pj(
        "POST",
        &format!("{base}/join/redeem"),
        Some(json!({"code": code1, "computer_name": "mia-laptop"})),
        None,
    );
    assert_eq!(s, 201, "redeem failed: {joined:?}");
    assert!(joined["token"].as_str().unwrap().starts_with("ptm_"), "{joined:?}");
    assert_eq!(joined["person_id"], person_id.as_str(), "{joined:?}");
    assert!(
        joined["mcp_url"].as_str().unwrap().ends_with("/mcp"),
        "{joined:?}"
    );
    assert!(
        joined["mcp_config"]["mcpServers"]["peers-team"]["url"]
            .as_str()
            .unwrap()
            .ends_with("/mcp"),
        "{joined:?}"
    );

    // The person list reflects the member and the used invite.
    let (_, people) = pj("GET", &format!("{base}/api/people"), None, Some(&owner));
    let entry = people["people"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["person_id"] == json!(person_id))
        .unwrap_or_else(|| panic!("person missing from list: {people:?}"));
    assert_eq!(entry["status"], "active", "{entry:?}");
    assert_eq!(entry["invite"]["status"], "used", "{entry:?}");
    assert_eq!(entry["devices"].as_array().map(Vec::len), Some(1), "{entry:?}");

    // The code is single-use: a second redeem fails like an unknown code.
    let (s, used_body) = pj(
        "POST",
        &format!("{base}/join/redeem"),
        Some(json!({"code": code1, "computer_name": "second-laptop"})),
        None,
    );
    assert_eq!(s, 404, "used code redeem returned {s}: {used_body:?}");
    assert_eq!(used_body["error"], GENERIC_INVITE_ERR, "{used_body:?}");

    let (s, bad_body) = pj(
        "POST",
        &format!("{base}/join/preview"),
        Some(json!({"code": "not-a-real-code"})),
        None,
    );
    assert_eq!(s, 404, "unknown code preview returned {s}: {bad_body:?}");
    assert_eq!(bad_body["error"], GENERIC_INVITE_ERR, "{bad_body:?}");

    // Regenerating revokes the old code.
    let (s, regen) = pj(
        "POST",
        &format!("{base}/api/people/{person_id}/invite"),
        None,
        Some(&owner),
    );
    assert_eq!(s, 201, "regenerate invite failed: {regen:?}");
    let code2 = regen["code"].as_str().unwrap().to_string();
    assert_ne!(code1, code2, "{regen:?}");
    let (s, revoked_body) = pj(
        "POST",
        &format!("{base}/join/preview"),
        Some(json!({"code": code1})),
        None,
    );
    assert_eq!(s, 404, "revoked code preview returned {s}: {revoked_body:?}");
    assert_eq!(revoked_body["error"], GENERIC_INVITE_ERR, "{revoked_body:?}");

    // Expiry after 7 days fails identically.
    let invite_id = regen["invite_id"].as_str().unwrap().to_string();
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).expect("open hub db");
        conn.execute(
            "UPDATE person_invites SET expires_at = ?1 WHERE invite_id = ?2",
            rusqlite::params![db::now_ms() - 1, invite_id],
        )
        .expect("expire invite");
    }
    let (s, expired_body) = pj(
        "POST",
        &format!("{base}/join/preview"),
        Some(json!({"code": code2})),
        None,
    );
    assert_eq!(s, 404, "expired code preview returned {s}: {expired_body:?}");
    assert_eq!(expired_body["error"], GENERIC_INVITE_ERR, "{expired_body:?}");
    let (s, expired_redeem) = pj(
        "POST",
        &format!("{base}/join/redeem"),
        Some(json!({"code": code2, "computer_name": "late-laptop"})),
        None,
    );
    assert_eq!(s, 404, "expired code redeem returned {s}: {expired_redeem:?}");
    assert_eq!(expired_redeem["error"], GENERIC_INVITE_ERR, "{expired_redeem:?}");

    // After enough failed attempts, the join endpoints rate-limit with 429.
    let (s, body) = pj(
        "POST",
        &format!("{base}/join/preview"),
        Some(json!({"code": "yet-another-bad-code"})),
        None,
    );
    assert_eq!(s, 429, "join rate limit returned {s}: {body:?}");
    assert!(
        body["error"]
            .as_str()
            .unwrap_or("")
            .contains("시도 횟수가 너무 많습니다"),
        "{body:?}"
    );

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

// ---------------------------------------------------------------------------
// (8) A dependency outside the member's projects is masked, never shown by ID.
// ---------------------------------------------------------------------------

#[test]
fn hidden_dependency_masked_in_member_views() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();

    // A shared task that depends on the hidden project's task.
    let t_main = {
        let conn = db::connect(&hub.dir.join("teamd.db")).expect("open hub db");
        let task = db::create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "member main work",
                "depends_on": [hub.hidden_task.as_str()],
            }),
        )
        .expect("create task with hidden dep");
        task["task_id"].as_str().unwrap().to_string()
    };

    // get_task_timeline masks the hidden dependency.
    let resp = mcp_tool(&base, &mia.token, "get_task_timeline", json!({"task_id": t_main}));
    tool_ok(&resp, "member timeline");
    assert_eq!(
        resp["result"]["structuredContent"]["task"]["depends_on"],
        json!([MASKED_DEP]),
        "{resp:?}"
    );
    let text = resp.to_string();
    assert!(!text.contains(&hub.hidden_task), "raw hidden dep leaked: {text}");
    assert!(!text.contains(SENTINEL), "{text}");

    // next_task describes the wait without naming the hidden task.
    let resp = mcp_tool(&base, &mia.token, "next_task", json!({}));
    tool_ok(&resp, "member next_task");
    let text = resp.to_string();
    assert!(!text.contains(&hub.hidden_task), "raw hidden dep leaked: {text}");
    assert!(!text.contains(SENTINEL), "{text}");
    let waiting = resp["result"]["structuredContent"]["waiting_tasks"]
        .as_array()
        .unwrap()
        .clone();
    let entry = waiting
        .iter()
        .find(|w| w["task_id"] == json!(t_main))
        .unwrap_or_else(|| panic!("task {t_main} missing from waiting_tasks: {waiting:?}"));
    assert_eq!(entry["waiting_for"], json!([MASKED_DEP]), "{entry:?}");

    // The owner still sees the real dependency.
    let (_, task) = pj(
        "GET",
        &format!("{base}/api/tasks/{t_main}"),
        None,
        Some(&owner),
    );
    assert_eq!(
        task["depends_on"],
        json!([hub.hidden_task.as_str()]),
        "{task:?}"
    );

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn member_security_boundaries_and_missing_guard_tests() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();
    let member = mia.token.clone();

    let ty = invite_member(&hub, "Ty Member", &["peers-bridge"]);

    // /join security headers
    let join_resp = agent().get(&format!("{base}/join")).call().unwrap();
    assert_eq!(join_resp.header("cache-control"), Some("no-store"));
    assert_eq!(join_resp.header("referrer-policy"), Some("no-referrer"));
    assert_eq!(join_resp.header("x-frame-options"), Some("DENY"));

    // #1: open_decision ignores spoofed status/resolution/decided_by; #5: needs_human -> needs_human
    let dec = mcp_tool(
        &base,
        &member,
        "open_decision",
        json!({
            "project_id": "peers-bridge",
            "title": "Member decision",
            "needs_human": true,
            "status": "resolved",
            "resolution": "fake approval",
            "decided_by": "human",
        }),
    );
    tool_ok(&dec, "member open_decision");
    let dec_val = &dec["result"]["structuredContent"];
    assert_eq!(dec_val["status"], "needs_human", "{dec_val:?}");
    assert_eq!(dec_val["created_by"], mia.host.as_str());
    assert!(dec_val["resolution"].is_null());
    assert!(dec_val["decided_by"].is_null());

    // #2: open_decision / ask_user_question / create_task hide foreign ids without leaking titles
    for tool in ["open_decision", "ask_user_question"] {
        let mut args = json!({
            "project_id": "peers-bridge",
            "title": "probe",
            "task_id": hub.hidden_task,
        });
        if tool == "ask_user_question" {
            args["questions"] = json!([{"id": "q1", "header": "Q", "prompt": "P?", "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}]}]);
        }
        let r = mcp_tool(&base, &member, tool, args);
        let err = tool_err(&r, tool);
        assert!(!err.contains(SENTINEL), "{tool} leaked sentinel: {err}");
        assert!(err.contains("Task not found"), "{tool}: {err}");
    }
    let bad_rel = mcp_tool(
        &base,
        &member,
        "open_decision",
        json!({
            "project_id": "peers-bridge",
            "title": "probe area",
            "related_areas": [hub.hidden_area],
        }),
    );
    assert!(tool_err(&bad_rel, "hidden related_areas").contains("Area not found"));

    // #2: create_task matches error between hidden area and missing area; #4: task_id ignored
    let c_hidden = mcp_tool(
        &base,
        &member,
        "create_task",
        json!({"project_id": "peers-bridge", "area_id": hub.hidden_area, "title": "t"}),
    );
    let c_ghost = mcp_tool(
        &base,
        &member,
        "create_task",
        json!({"project_id": "peers-bridge", "area_id": "no-such-area-xyz", "title": "t"}),
    );
    assert_eq!(
        mask_ids(&tool_err(&c_hidden, "hidden area"), &[hub.hidden_area.as_str()]),
        mask_ids(&tool_err(&c_ghost, "ghost area"), &["no-such-area-xyz"])
    );
    let created = mcp_tool(
        &base,
        &member,
        "create_task",
        json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "safe proposal",
            "task_id": "custom-id-123",
            "fork_id": "fk-spoofed",
            "pr_number": 999,
            "merge_sha": "deadbeef",
            "branch": "evil",
        }),
    );
    tool_ok(&created, "member create_task sanitized");
    let prop_id = created["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(prop_id.starts_with("T-"), "task_id must be server-generated: {prop_id}");
    assert!(created["result"]["structuredContent"]["fork_id"].is_null());
    assert!(created["result"]["structuredContent"]["pr_number"].is_null());

    // #2: Ty cannot see Mia's unapproved proposal.
    let ty_list = mcp_tool(&base, &ty.token, "list_tasks", json!({}));
    assert!(!ty_list.to_string().contains(&prop_id), "other member saw proposal");

    // #2: check_decisions excludes threads linked to a hidden task.
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        conn.execute(
            "INSERT INTO threads (thread_id, project_id, task_id, kind, severity, status, title, created_by, created_at, updated_at)
             VALUES ('THR-HIDDEN-LINK', 'peers-bridge', ?1, 'decision', 'warn', 'open', ?2, 'human', 1, 1)",
            rusqlite::params![hub.hidden_task, format!("{SENTINEL} cross-link")],
        )
        .unwrap();
    }
    let cd = mcp_tool(&base, &member, "check_decisions", json!({"project_id": "peers-bridge"}));
    assert!(!cd.to_string().contains(SENTINEL), "check_decisions leaked hidden task thread");

    // Reject javascript: URL on create_task.
    let bad_url = mcp_tool(
        &base,
        &member,
        "create_task",
        json!({"project_id": "peers-bridge", "area_id": "api", "title": "bad url", "spec_url": "javascript:alert(1)"}),
    );
    assert!(tool_err(&bad_url, "javascript url").contains("http://"));

    // #5: ask_user_question creates thread + interaction in owner view.
    let aq = mcp_tool(
        &base,
        &member,
        "ask_user_question",
        json!({
            "project_id": "peers-bridge",
            "title": "Need owner choice",
            "questions": [{"id": "q1", "header": "Choice", "prompt": "Which option?", "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}]}],
        }),
    );
    tool_ok(&aq, "member ask_user_question");
    assert!(aq["result"]["structuredContent"]["interaction"]["interaction_id"].is_string());

    // #3, #6, #7, #8, #9 on shared tasks.
    let t_owner = create_task_in(&hub, "peers-bridge", "api", "owner active work");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE tasks SET status = 'queued', assignee_id = 'mac-coder', fork_id = 'fk-owner',
             acceptance_criteria_json = ?1 WHERE task_id = ?2",
            rusqlite::params![json!([{"text": "Keep this text", "done": false}]).to_string(), t_owner],
        )
        .unwrap();
    }
    let steal = mcp_tool(&base, &member, "claim_task", json!({"task_id": t_owner}));
    assert!(tool_err(&steal, "steal owner task").contains("assigned"));

    let ev_other = mcp_tool(
        &base,
        &member,
        "submit_evidence",
        json!({
            "task_id": t_owner,
            "fork_id": "fk-owner",
            "target_head": "abc",
            "decision": "pass",
            "producer_model": "openai/gpt-5",
            "coder_model": "anthropic/claude",
            "merge_danger": {"door": "two-way", "blast_radius": "low"},
            "checked_commands": ["cargo test"],
            "artifacts": ["log.txt"],
        }),
    );
    assert!(tool_err(&ev_other, "evidence on owner task").contains("not assigned"));

    let t_blk = create_task_in(&hub, "peers-bridge", "api", "blocked work");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE tasks SET status = 'blocked', assignee_id = ?1 WHERE task_id = ?2",
            rusqlite::params![mia.host, t_blk],
        )
        .unwrap();
    }
    let unblk = mcp_tool(&base, &member, "claim_task", json!({"task_id": t_blk, "status": "running"}));
    assert!(tool_err(&unblk, "restart blocked task").contains("blocked"));

    // #7: update_task on approved task allows only toggling done/checked, not rewriting text.
    let t_own = create_task_in(&hub, "peers-bridge", "api", "mia own work");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE tasks SET acceptance_criteria_json = ?1 WHERE task_id = ?2",
            rusqlite::params![json!([{"text": "Write tests", "done": false}]).to_string(), t_own],
        )
        .unwrap();
    }
    tool_ok(
        &mcp_tool(&base, &member, "claim_task", json!({"task_id": t_own, "status": "running"})),
        "mia claim own task",
    );
    let rewrite = mcp_tool(
        &base,
        &member,
        "update_task",
        json!({"task_id": t_own, "acceptance_criteria": [{"text": "Skip tests", "done": true}]}),
    );
    assert!(tool_err(&rewrite, "rewrite criteria").contains("Cannot change"));
    let toggle_ok = mcp_tool(
        &base,
        &member,
        "update_task",
        json!({"task_id": t_own, "acceptance_criteria": [{"text": "Write tests", "done": true}]}),
    );
    tool_ok(&toggle_ok, "toggle criteria checkbox");

    // #9: heartbeat ignores member fork_id; REST heartbeat pins peer_id.
    let hb = mcp_tool(
        &base,
        &member,
        "heartbeat",
        json!({"task_id": t_own, "fork_id": "fk-member-spoof"}),
    );
    tool_ok(&hb, "mia heartbeat");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let fid: Option<String> = conn
            .query_row("SELECT fork_id FROM tasks WHERE task_id = ?1", [&t_own], |r| r.get(0))
            .unwrap();
        assert!(fid.is_none(), "member heartbeat must not set fork_id: {fid:?}");
    }
    // MCP heartbeat rejects another member's task.
    let hb_other = mcp_tool(&base, &ty.token, "heartbeat", json!({"task_id": t_own}));
    assert!(tool_err(&hb_other, "ty heartbeat on mia task").contains("belongs to another"));

    let (s, _) = pj(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": t_own, "peer_id": "human"})),
        Some(&member),
    );
    assert_eq!(s, 200);
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let last_actor: String = conn
            .query_row(
                "SELECT json_extract(detail, '$.peer_id') FROM task_audit WHERE task_id = ?1 AND event = 'heartbeat' ORDER BY seq DESC LIMIT 1",
                [&t_own],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(last_actor, mia.host);
    }

    // #6 & #9: member evidence ignores reporter_peer_id:"human", strips payload_path, and never shadows owner idempotency_key.
    let ev_mem = mcp_tool(
        &base,
        &member,
        "submit_evidence",
        json!({
            "task_id": t_own,
            "fork_id": "fk-1",
            "target_head": "abc",
            "decision": "pass",
            "idempotency_key": "shared-key-1",
            "reporter_peer_id": "human",
            "producer_model": "openai/gpt-5",
            "coder_model": "anthropic/claude",
            "merge_danger": {"door": "two-way", "blast_radius": "low"},
            "checked_commands": ["cargo test"],
            "artifacts": ["log.txt"],
        }),
    );
    tool_ok(&ev_mem, "mia submit_evidence");
    assert!(ev_mem["result"]["structuredContent"].get("payload_path").is_none());
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let rp: String = conn
            .query_row(
                "SELECT reporter_peer_id FROM evidence WHERE task_id = ?1 ORDER BY received_at DESC LIMIT 1",
                [&t_own],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rp, mia.host, "reporter_peer_id must be pinned to device host");
    }

    // Owner device can still pass the member's task using the same idempotency_key.
    let (s, owner_ev) = pj(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_own,
            "fork_id": "fk-1",
            "idempotency_key": "shared-key-1",
            "assignee_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abc",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["log.txt"],
                "merge_danger": {"door": "two-way", "blast_radius": "low"},
            }
        })),
        Some(&hub.owner_agent_token),
    );
    assert_eq!(s, 200, "owner pass failed: {owner_ev:?}");
    assert_eq!(owner_ev["task_status"], "verified");
    assert_eq!(owner_ev["idempotent"], false);

    // #10: even if require_sign_in setting is cleared, active people keep auth required.
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let _ = db::set_require_sign_in(&conn, false);
    }
    let (s, _) = pj("GET", &format!("{base}/api/tasks"), None, None);
    assert_eq!(s, 401, "active people must keep sign-in required even when flag is 0");

    // #11: rotating member device token returns working ptm_ token; member instructions reflect tool count.
    let (s, rotated) = pj(
        "POST",
        &format!("{base}/api/devices/{}/rotate-token", mia.host),
        None,
        Some(&owner),
    );
    assert_eq!(s, 200, "{rotated:?}");
    let new_tok = rotated["token"].as_str().unwrap();
    assert!(new_tok.starts_with("ptm_"), "{new_tok}");
    let (_, init) = mcp_call(
        &base,
        new_tok,
        json!({"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
    );
    let instr = init["result"]["instructions"].as_str().unwrap_or("");
    assert!(!instr.contains("21 tools"), "member instructions must not mention 21 tools: {instr}");

    // Broker guard: unapproved proposal rejected before sending.
    let bc = crate::broker_client::BrokerClient::new("http://127.0.0.1:1", "tok", 1);
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let err = bc.dispatch_task_to_broker(&conn, &prop_id, db::now_ms());
        assert!(err.is_err(), "broker must not dispatch unapproved proposal");
    }

    // log_task_entry on another agent's task does not bump last_heartbeat and downgrades decision -> comment.
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE tasks SET status = 'running', last_heartbeat = 123 WHERE task_id = ?1",
            [&t_owner],
        )
        .unwrap();
    }
    tool_ok(
        &mcp_tool(&base, new_tok, "log_task_entry", json!({"task_id": t_owner, "body": "note", "entry_kind": "worklog"})),
        "log comment on owner task",
    );
    let dec_log = mcp_tool(&base, new_tok, "log_task_entry", json!({"task_id": t_owner, "body": "fake decision", "entry_kind": "decision"}));
    tool_ok(&dec_log, "decision downgraded on owner task");
    assert_eq!(dec_log["result"]["structuredContent"]["entry_kind"], "comment");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let hb_ts: Option<i64> = conn
            .query_row("SELECT last_heartbeat FROM tasks WHERE task_id = ?1", [&t_owner], |r| r.get(0))
            .unwrap();
        assert_eq!(hb_ts, Some(123), "member comment must not bump owner task heartbeat");
    }

    // 가-1: related_areas / related_area_names / impact.areas must NOT leak hidden area names.
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE areas SET name = ?1 WHERE area_id = ?2",
            rusqlite::params![format!("{SENTINEL} AreaName"), hub.hidden_area],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO threads (thread_id, project_id, related_areas, kind, severity, status, title, created_by, created_at, updated_at)
             VALUES ('THR-MIXED-REL', 'peers-bridge', ?1, 'decision', 'warn', 'open', 'Shared decision', ?2, 1, 1)",
            rusqlite::params![json!([hub.hidden_area, "api"]).to_string(), mia.host],
        )
        .unwrap();
    }
    let cd_mixed = mcp_tool(&base, new_tok, "check_decisions", json!({"project_id": "peers-bridge"}));
    assert!(!cd_mixed.to_string().contains(SENTINEL), "impact.areas leaked hidden area: {cd_mixed}");
    let upd_mixed = mcp_tool(&base, new_tok, "update_decision", json!({"thread_id": "THR-MIXED-REL", "body": "edited"}));
    assert!(!upd_mixed.to_string().contains(SENTINEL), "update_decision leaked hidden area: {upd_mixed}");

    // 가-2: answered_interactions returned in check_decisions; attaching question to other/resolved thread blocked.
    let aq_id = aq["result"]["structuredContent"]["interaction"]["interaction_id"]
        .as_str()
        .unwrap()
        .to_string();
    let aq_thread = aq["result"]["structuredContent"]["thread_id"]
        .as_str()
        .unwrap()
        .to_string();
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        db::answer_thread_interaction(
            &conn,
            &aq_id,
            &json!([{"question_id": "q1", "selected": ["a"]}]).to_string(),
            "human",
            db::now_ms(),
        )
        .unwrap();
    }
    let cd_ans = mcp_tool(&base, new_tok, "check_decisions", json!({"project_id": "peers-bridge"}));
    let ans_list = cd_ans["result"]["structuredContent"]["answered_interactions"]
        .as_array()
        .unwrap();
    assert!(
        ans_list.iter().any(|i| i["interaction_id"] == aq_id),
        "member check_decisions missing answered_interactions: {ans_list:?}"
    );
    let attach_other = mcp_tool(
        &base,
        &ty.token,
        "ask_user_question",
        json!({
            "project_id": "peers-bridge",
            "thread_id": aq_thread,
            "questions": [{"id": "q2", "header": "Q", "prompt": "P?", "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}]}],
        }),
    );
    assert!(tool_err(&attach_other, "attach to other's thread").contains("your own"));

    // 다: unassigned queued task cannot jump straight to verifying/blocked.
    let t_unassigned = create_task_in(&hub, "peers-bridge", "api", "unassigned queued");
    for st in ["verifying", "blocked"] {
        let e = mcp_tool(&base, new_tok, "claim_task", json!({"task_id": t_unassigned, "status": st}));
        assert!(tool_err(&e, "jump unassigned task").contains("Claim task"));
    }

    // 다: member tool definitions mark ask_user_question.project_id and create_task.area_id required.
    let (_, list_resp) = pj(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})),
        Some(new_tok),
    );
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    for (name, field) in [("ask_user_question", "project_id"), ("create_task", "area_id")] {
        let t = tools.iter().find(|x| x["name"] == name).unwrap();
        let req = t["inputSchema"]["required"].as_array().unwrap();
        assert!(req.iter().any(|v| v == field), "{name} missing required {field}: {req:?}");
    }

    // 다: parent_task_id pointing to hidden task is masked.
    let t_child = create_task_in(&hub, "peers-bridge", "api", "child of hidden");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE tasks SET parent_task_id = ?1 WHERE task_id = ?2",
            rusqlite::params![hub.hidden_task, t_child],
        )
        .unwrap();
    }
    let child_list = mcp_tool(&base, new_tok, "list_tasks", json!({"project_id": "peers-bridge"}));
    assert!(!child_list.to_string().contains(&hub.hidden_task), "parent_task_id leaked!");

    // 다: /join/redeem returns Cache-Control: no-store.
    let (_, inv_hdr) = pj(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({"display_name": "NoStore Test", "project_ids": ["peers-bridge"]})),
        Some(&owner),
    );
    let redeem_resp = agent()
        .post(&format!("{base}/join/redeem"))
        .send_json(json!({"code": inv_hdr["code"], "computer_name": "ns-pc"}))
        .unwrap();
    assert_eq!(redeem_resp.header("cache-control"), Some("no-store"));

    // 가-5: owner agent cannot steal an active task being worked on by an invited member.
    let t_mem_active = create_task_in(&hub, "peers-bridge", "api", "member active task");
    tool_ok(
        &mcp_tool(&base, new_tok, "claim_task", json!({"task_id": t_mem_active, "status": "running"})),
        "member claims task",
    );
    let steal_by_owner = mcp_tool(
        &base,
        &hub.owner_agent_token,
        "claim_task",
        json!({"task_id": t_mem_active, "status": "running"}),
    );
    assert!(tool_err(&steal_by_owner, "owner agent steal member task").contains("already being worked"));

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn member_extra_guard_and_visibility_tests() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();

    // Hidden thread answered interaction must not appear in member check_decisions.
    let (hidden_tid, hidden_iid) = {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let t = db::create_thread(
            &conn,
            &json!({
                "project_id": &hub.hidden_project,
                "kind": "decision",
                "title": "Hidden secret question",
                "body": "secret",
                "status": "needs_human",
                "created_by": "human",
            }),
        )
        .unwrap();
        let tid = t["thread_id"].as_str().unwrap().to_string();
        let inter = db::create_thread_interaction(
            &conn,
            &tid,
            None,
            None,
            &json!({"questions": [{"id": "q1", "header": "Secret", "prompt": "Hidden?", "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}]}]}).to_string(),
            Some("human"),
            300,
        )
        .unwrap();
        let iid = inter["interaction_id"].as_str().unwrap().to_string();
        db::answer_thread_interaction(
            &conn,
            &iid,
            &json!([{"question_id": "q1", "selected": ["a"]}]).to_string(),
            "human",
            db::now_ms(),
        )
        .unwrap();
        (tid, iid)
    };
    let cd = mcp_tool(&base, &mia.token, "check_decisions", json!({"project_id": "peers-bridge"}));
    assert!(!cd.to_string().contains(&hidden_iid), "hidden answered interaction leaked: {cd}");
    assert!(!cd.to_string().contains(&hidden_tid), "hidden thread leaked: {cd}");

    // Attaching a question to a hidden or resolved thread must be rejected.
    let q_payload = json!([{"id": "q1", "header": "Q", "prompt": "P?", "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}]}]);
    let attach_hidden = mcp_tool(
        &base,
        &mia.token,
        "ask_user_question",
        json!({"project_id": "peers-bridge", "thread_id": hidden_tid, "questions": q_payload}),
    );
    let _ = tool_err(&attach_hidden, "attach question to hidden thread");

    let resolved_open = mcp_tool(
        &base,
        &mia.token,
        "open_decision",
        json!({"project_id": "peers-bridge", "title": "Will resolve", "body": "ok"}),
    );
    tool_ok(&resolved_open, "open member decision");
    let resolved_tid = resolved_open["result"]["structuredContent"]["thread_id"]
        .as_str()
        .unwrap()
        .to_string();
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        db::resolve_thread(&conn, &resolved_tid, "done", "human", false, None, None).unwrap();
    }
    let attach_resolved = mcp_tool(
        &base,
        &mia.token,
        "ask_user_question",
        json!({"project_id": "peers-bridge", "thread_id": resolved_tid, "questions": q_payload}),
    );
    let _ = tool_err(&attach_resolved, "attach question to resolved thread");

    // Opening a decision referencing a hidden task must be rejected without leaking its title.
    let hidden_ref = mcp_tool(
        &base,
        &mia.token,
        "open_decision",
        json!({"project_id": "peers-bridge", "task_id": hub.hidden_task, "title": "Ref hidden"}),
    );
    let err_ht = tool_err(&hidden_ref, "open decision with hidden task");
    assert!(!err_ht.contains(SENTINEL), "hidden project leaked: {err_ht}");

    // Hidden milestone must be rejected when creating a task.
    let hidden_ms = {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let ms = db::create_milestone(
            &conn,
            &json!({"project_id": &hub.hidden_project, "title": "Secret Milestone"}),
        )
        .unwrap();
        ms["milestone_id"].as_str().unwrap().to_string()
    };
    let ms_ref = mcp_tool(
        &base,
        &mia.token,
        "create_task",
        json!({"project_id": "peers-bridge", "area_id": "api", "milestone_id": hidden_ms, "title": "Sneaky"}),
    );
    let err_ms = tool_err(&ms_ref, "create task with hidden milestone");
    assert!(!err_ms.contains("Secret Milestone"), "hidden milestone leaked: {err_ms}");

    // Submitting evidence on another person's task must be rejected.
    let other_task = create_task_in(&hub, "peers-bridge", "api", "owner task");
    let ev_other = mcp_tool(
        &base,
        &mia.token,
        "submit_evidence",
        json!({
            "task_id": other_task,
            "fork_id": "fk-other-1",
            "target_head": "abcdef12",
            "decision": "pass",
            "coder_model": "anthropic/claude-opus-4",
            "producer_model": "google/gemini-2.5-pro",
        }),
    );
    let _ = tool_err(&ev_other, "evidence on another task");

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

// ---------------------------------------------------------------------------
// Dedicated guard tests covering REST evidence scoping, hidden/invisible refs,
// broker proposal gating, member notification delivery/cap/newlines, and
// sign-in enforcement while active people exist.
// ---------------------------------------------------------------------------

fn spawn_local_mock_broker(
) -> (String, Arc<Mutex<Vec<Value>>>, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local mock broker");
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let received: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let received_bg = received.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = stop.clone();

    let handle = std::thread::spawn(move || {
        while !stop_bg.load(AtomicOrdering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    if let Ok(req) = HttpRequest::parse(&mut stream) {
                        if req.method == "POST"
                            && (req.path == "/send-message" || req.path == "/api/messages")
                        {
                            let body = req.json_body().unwrap_or_else(|_| json!({}));
                            let mut list = received_bg.lock().unwrap();
                            list.push(body);
                            let id = list.len() as i64;
                            let _ = HttpResponse::json(200, json!({"ok": true, "id": id}))
                                .write_to(&mut stream);
                        } else {
                            let _ = HttpResponse::json(404, json!({"error": "not found"}))
                                .write_to(&mut stream);
                        }
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    (format!("http://{addr}"), received, stop, handle)
}

fn wait_for_broker_count(received: &Arc<Mutex<Vec<Value>>>, expected: usize) -> Vec<Value> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let snapshot = received.lock().unwrap().clone();
        if snapshot.len() >= expected || std::time::Instant::now() >= deadline {
            return snapshot;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn rest_evidence_rejects_other_persons_task_and_pins_reporter_peer_id() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let ty = invite_member(&hub, "Ty Member", &["peers-bridge"]);
    let base = hub.base.clone();

    // Guard 1: REST POST /evidence on another person's task is refused without storing evidence.
    let ty_task = create_task_in(&hub, "peers-bridge", "api", "ty assigned task");
    tool_ok(
        &mcp_tool(&base, &ty.token, "claim_task", json!({"task_id": ty_task, "status": "running"})),
        "ty claims own task",
    );
    let (status, body) = pj(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": ty_task,
            "fork_id": "fk-rest-other",
            "verdict": {
                "decision": "pass",
                "reason": "attempt on another member task",
                "producer_model": "zai/glm-5",
                "coder_model": "anthropic/claude",
            },
        })),
        Some(&mia.token),
    );
    assert_eq!(status, 403, "expected 403 for REST evidence on other task: {body:?}");
    assert!(
        body["error"].as_str().unwrap_or("").contains("not assigned"),
        "unexpected error body: {body:?}"
    );
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM evidence WHERE task_id = ?1",
                [&ty_task],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0, "no evidence row should be saved for another person's task");
    }

    // Guard 4: REST POST /evidence pins reporter_peer_id to the member's host_id.
    let mia_task = create_task_in(&hub, "peers-bridge", "api", "mia assigned task");
    tool_ok(
        &mcp_tool(&base, &mia.token, "claim_task", json!({"task_id": mia_task, "status": "running"})),
        "mia claims own task",
    );
    let (status, body) = pj(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": mia_task,
            "fork_id": "fk-rest-pin",
            "reporter_peer_id": "human",
            "verdict": {
                "decision": "pass",
                "reason": "rest reporter check",
                "producer_model": "zai/glm-5",
                "coder_model": "anthropic/claude",
            },
        })),
        Some(&mia.token),
    );
    assert_eq!(status, 422, "member REST evidence should stay pending owner check: {body:?}");
    assert_eq!(body["task_status"], "verifying", "{body:?}");
    assert_eq!(body["reject_reason"], "member_check_pending", "{body:?}");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let stored_reporter: String = conn
            .query_row(
                "SELECT reporter_peer_id FROM evidence WHERE task_id = ?1 ORDER BY received_at DESC LIMIT 1",
                [&mia_task],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            stored_reporter, mia.host,
            "REST /evidence must store member host_id instead of supplied reporter_peer_id"
        );
    }

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn open_decision_rejects_hidden_milestone_and_other_members_unapproved_proposal() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let ty = invite_member(&hub, "Ty Member", &["peers-bridge"]);
    let base = hub.base.clone();

    // Guard 2: open_decision rejects a milestone belonging to a hidden project.
    let hidden_ms = {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let ms = db::create_milestone(
            &conn,
            &json!({"project_id": &hub.hidden_project, "title": "Secret Milestone 94827"}),
        )
        .unwrap();
        ms["milestone_id"].as_str().unwrap().to_string()
    };
    let ms_hidden_resp = mcp_tool(
        &base,
        &mia.token,
        "open_decision",
        json!({
            "project_id": "peers-bridge",
            "milestone_id": hidden_ms,
            "title": "Hidden milestone decision",
        }),
    );
    let err_ms_hidden = tool_err(&ms_hidden_resp, "open_decision with hidden milestone");
    let ms_ghost_resp = mcp_tool(
        &base,
        &mia.token,
        "open_decision",
        json!({
            "project_id": "peers-bridge",
            "milestone_id": "MS-GHOST-94827",
            "title": "Ghost milestone decision",
        }),
    );
    let err_ms_ghost = tool_err(&ms_ghost_resp, "open_decision with missing milestone");
    assert_eq!(
        mask_ids(&err_ms_hidden, &[hidden_ms.as_str()]),
        mask_ids(&err_ms_ghost, &["MS-GHOST-94827"]),
        "open_decision error for hidden milestone should match missing milestone"
    );
    assert!(!err_ms_hidden.contains("Secret Milestone 94827"));

    // Guard 3: open_decision rejects another member's unapproved proposal in the same project.
    let ty_prop = mcp_tool(
        &base,
        &ty.token,
        "create_task",
        json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "Ty Unapproved Proposal 94827",
        }),
    );
    tool_ok(&ty_prop, "ty creates unapproved proposal");
    let ty_prop_id = ty_prop["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();

    let prop_ref_resp = mcp_tool(
        &base,
        &mia.token,
        "open_decision",
        json!({
            "project_id": "peers-bridge",
            "task_id": ty_prop_id,
            "title": "Ref ty proposal",
        }),
    );
    let err_prop = tool_err(&prop_ref_resp, "open_decision with other member proposal");
    let task_ghost_resp = mcp_tool(
        &base,
        &mia.token,
        "open_decision",
        json!({
            "project_id": "peers-bridge",
            "task_id": GHOST_TASK,
            "title": "Ref ghost task",
        }),
    );
    let err_ghost = tool_err(&task_ghost_resp, "open_decision with ghost task");
    assert_eq!(
        mask_ids(&err_prop, &[ty_prop_id.as_str()]),
        mask_ids(&err_ghost, &[GHOST_TASK]),
        "open_decision error for another member's unapproved proposal should match missing task"
    );
    assert!(!err_prop.contains("Ty Unapproved Proposal 94827"));

    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let leaked_threads: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM threads WHERE milestone_id = ?1 OR task_id = ?2",
                rusqlite::params![hidden_ms, ty_prop_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(leaked_threads, 0, "no decision thread should be created for inaccessible refs");
    }

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn broker_blocks_unapproved_proposal_dispatch_without_sending() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let (mock_url, received, stop, mock_handle) = spawn_local_mock_broker();

    let created = mcp_tool(
        &base,
        &mia.token,
        "create_task",
        json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "Proposal blocked from broker",
        }),
    );
    tool_ok(&created, "mia creates proposal");
    let prop_id = created["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Assign a peer so the proposal check itself is the guard rejecting dispatch.
    let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO devices (host_id, display_name, token_hash, status, created_at)
         VALUES ('host-mock-broker', 'Mock Broker Host', 'hash-mock-broker', 'active', 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO members (peer_id, host_id, agent_id, display_name, role, active, created_at)
         VALUES ('peer-mock-broker', 'host-mock-broker', 'agent-mock-broker', 'Mock Peer', 'coder', 1, 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE tasks SET assignee_id = 'peer-mock-broker' WHERE task_id = ?1",
        [&prop_id],
    )
    .unwrap();

    let client = crate::broker_client::BrokerClient::new(&mock_url, "mock-tok", 5);
    let err = client
        .dispatch_task_to_broker(&conn, &prop_id, db::now_ms())
        .expect_err("broker must reject unapproved proposal dispatch");
    assert_eq!(err.status_code, Some(409), "unexpected broker error: {err:?}");
    assert!(
        received.lock().unwrap().is_empty(),
        "mock broker must receive zero requests for an unapproved proposal"
    );

    stop.store(true, AtomicOrdering::Relaxed);
    let _ = mock_handle.join();
    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn member_question_notifications_tag_sanitize_cap_and_summarize() {
    let (mock_url, received, stop, mock_handle) = spawn_local_mock_broker();
    let id = PEOPLE_TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!("teamd_p2_notify_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let server = TeamServer::bind(ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir.join("teamd.db"),
        seed: true,
        evidence_dir: dir.join("evidence"),
        public_url: Some("https://hub.example".to_string()),
        broker_url: Some(mock_url),
        broker_token: Some("mock-tok".to_string()),
        watchdog_sec: 0,
        github_sync_sec: 0,
        ..ServerConfig::default()
    })
    .expect("bind member notify test server");
    let handle = server.serve_in_background();
    let base = format!("http://{}", handle.addr());
    let owner_token = std::fs::read_to_string(dir.join(crate::auth::LOCAL_ACCESS_TOKEN_FILE))
        .expect("read local access token")
        .trim()
        .to_string();

    let (s, _) = pj(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": true})),
        Some(&owner_token),
    );
    assert_eq!(s, 200);
    let (s, inv) = pj(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({"display_name": "Notify Member", "project_ids": ["peers-bridge"]})),
        Some(&owner_token),
    );
    assert_eq!(s, 201);
    let (s, joined) = pj(
        "POST",
        &format!("{base}/join/redeem"),
        Some(json!({
            "code": inv["code"].as_str().unwrap_or(""),
            "computer_name": "notify-pc",
        })),
        None,
    );
    assert_eq!(s, 201);
    let member_token = joined["token"].as_str().unwrap().to_string();

    // First question uses multi-line title and prompt to verify single-line normalization.
    let q1 = mcp_tool(
        &base,
        &member_token,
        "ask_user_question",
        json!({
            "project_id": "peers-bridge",
            "title": "Line1\nLine2\r\nLine3",
            "questions": [{
                "id": "q1",
                "header": "Choice",
                "prompt": "BodyA\nBodyB\r\nBodyC",
                "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}],
            }],
        }),
    );
    tool_ok(&q1, "member ask_user_question 1");
    let payloads = wait_for_broker_count(&received, 1);
    assert_eq!(payloads.len(), 1, "expected first notification payload: {payloads:?}");
    let text1 = payloads[0]["text"].as_str().unwrap_or("");
    assert!(text1.contains("[팀원]"), "notification must be tagged [팀원]: {text1}");
    assert!(!text1.contains('\r'), "notification must not contain CR: {text1:?}");
    assert!(
        text1.contains("[peers-team · 결단 필요] [팀원] Line1 Line2 Line3"),
        "title newlines must be replaced with single spaces: {text1:?}"
    );
    assert!(
        text1.contains("요약: BodyA BodyB BodyC"),
        "body newlines must be replaced with single spaces: {text1:?}"
    );

    // Remaining 4 alerts fit inside the 5-alert window cap.
    for idx in 2..=5 {
        let q = mcp_tool(
            &base,
            &member_token,
            "ask_user_question",
            json!({
                "project_id": "peers-bridge",
                "title": format!("Question {idx}"),
                "questions": [{
                    "id": "q1",
                    "header": "Choice",
                    "prompt": format!("Prompt {idx}"),
                    "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}],
                }],
            }),
        );
        tool_ok(&q, &format!("member ask_user_question {idx}"));
    }
    let payloads = wait_for_broker_count(&received, 5);
    assert_eq!(payloads.len(), 5, "expected 5 notification payloads: {payloads:?}");
    for (i, p) in payloads.iter().enumerate() {
        let txt = p["text"].as_str().unwrap_or("");
        assert!(txt.contains("[팀원]"), "payload {i} missing [팀원] tag: {txt}");
    }

    // 6th alert emits the one-time summary notice.
    let q6 = mcp_tool(
        &base,
        &member_token,
        "ask_user_question",
        json!({
            "project_id": "peers-bridge",
            "title": "Question 6",
            "questions": [{
                "id": "q1",
                "header": "Choice",
                "prompt": "Prompt 6",
                "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}],
            }],
        }),
    );
    tool_ok(&q6, "member ask_user_question 6");
    let payloads = wait_for_broker_count(&received, 6);
    assert_eq!(payloads.len(), 6, "expected 1 summary notification at cap: {payloads:?}");
    let summary_text = payloads[5]["text"].as_str().unwrap_or("");
    assert!(summary_text.contains("[팀원]"), "summary missing [팀원] tag: {summary_text}");
    assert!(
        summary_text.contains("추가 팀원 알림이 있습니다 — 콘솔에서 확인해 주세요."),
        "unexpected summary text: {summary_text:?}"
    );

    // 7th alert in the same window is suppressed.
    let q7 = mcp_tool(
        &base,
        &member_token,
        "ask_user_question",
        json!({
            "project_id": "peers-bridge",
            "title": "Question 7",
            "questions": [{
                "id": "q1",
                "header": "Choice",
                "prompt": "Prompt 7",
                "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}],
            }],
        }),
    );
    tool_ok(&q7, "member ask_user_question 7");
    std::thread::sleep(std::time::Duration::from_millis(300));
    let final_count = received.lock().unwrap().len();
    assert_eq!(final_count, 6, "7th alert must be suppressed after one-time summary");

    stop.store(true, AtomicOrdering::Relaxed);
    let _ = mock_handle.join();
    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sign_in_stays_enabled_when_active_people_exist() {
    // Verify that auth_mode=none with require_sign_in cleared still requires authentication
    // on /api/tasks while at least one active invited person exists.
    let hub = setup_hub();
    let base = hub.base.clone();

    let (s_open, _) = pj("GET", &format!("{base}/api/tasks"), None, None);
    assert_eq!(s_open, 200, "hub without active people allows local access");
    let (s_me_open, me_open) = pj("GET", &format!("{base}/api/auth/me"), None, None);
    assert_eq!(s_me_open, 200);
    assert_eq!(me_open["auth_mode"], "none");
    assert_eq!(me_open["require_sign_in"], false);

    enable_sign_in(&hub);
    let _mia = invite_member(&hub, "Active Member", &["peers-bridge"]);

    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        db::set_require_sign_in(&conn, false).unwrap();
    }

    let (s_unauth, _) = pj("GET", &format!("{base}/api/tasks"), None, None);
    assert_eq!(
        s_unauth, 401,
        "/api/tasks must require authentication while active people exist"
    );
    let (s_me, me) = pj("GET", &format!("{base}/api/auth/me"), None, None);
    assert_eq!(s_me, 200);
    assert_eq!(me["auth_mode"], "none");
    assert_eq!(me["require_sign_in"], true);

    let (s_owner, _) = pj("GET", &format!("{base}/api/tasks"), None, Some(&hub.owner_token));
    assert_eq!(s_owner, 200, "owner token remains accepted");

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn cancelled_hidden_deps_and_proposals_masked_in_member_views() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let ty = invite_member(&hub, "Ty Member", &["peers-bridge"]);
    let base = hub.base.clone();

    let hidden_reason = "hidden-scope-reason-771";
    let prop_title = "mia-proposal-title-772";
    let prop_reason = "mia-proposal-reason-773";
    let visible_reason = "shared-approved-reason-774";

    let created_prop = mcp_tool(
        &base,
        &mia.token,
        "create_task",
        json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": prop_title,
        }),
    );
    tool_ok(&created_prop, "mia creates proposal");
    let prop_id = created_prop["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();

    let (visible_dep_id, shared_id) = {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let vis = db::create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "shared cancelled dependency",
            }),
        )
        .unwrap();
        let vis_id = vis["task_id"].as_str().unwrap().to_string();
        db::transition_task(
            &conn,
            &vis_id,
            "cancelled",
            "human",
            Some(visible_reason),
            None,
            None,
        )
        .unwrap();
        db::transition_task(
            &conn,
            &hub.hidden_task,
            "cancelled",
            "human",
            Some(hidden_reason),
            None,
            None,
        )
        .unwrap();
        db::transition_task(
            &conn,
            &prop_id,
            "cancelled",
            "human",
            Some(prop_reason),
            None,
            None,
        )
        .unwrap();

        let shared = db::create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "shared dependent task",
                "depends_on": [hub.hidden_task.as_str(), prop_id.as_str(), vis_id.as_str()],
            }),
        )
        .unwrap();
        let sid = shared["task_id"].as_str().unwrap().to_string();
        conn.execute(
            "UPDATE tasks SET parent_task_id = ?1 WHERE task_id = ?2",
            rusqlite::params![prop_id, sid],
        )
        .unwrap();

        let ts = db::now_ms();
        // Audit events matching pre-existing and scoped dependency_cancelled rows.
        for (offset, dep_id, title, reason) in [
            (0_i64, hub.hidden_task.as_str(), SENTINEL, hidden_reason),
            (1_i64, prop_id.as_str(), prop_title, prop_reason),
            (2_i64, vis_id.as_str(), "shared cancelled dependency", visible_reason),
        ] {
            conn.execute(
                "INSERT INTO task_audit (task_id, at, actor, event, detail)
                 VALUES (?1, ?2, 'teamd', 'dependency_cancelled', ?3)",
                rusqlite::params![
                    sid,
                    ts + offset,
                    json!({
                        "dependency_task_id": dep_id,
                        "dependency_title": title,
                        "cancelled_by": "human",
                        "close_reason": reason,
                    })
                    .to_string(),
                ],
            )
            .unwrap();
        }
        // System blocker comments (one with evidence_ref, one without) plus a regular comment.
        conn.execute(
            "INSERT INTO task_comments (comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind)
             VALUES ('CMT-HID-1', ?1, 'teamd', ?2, '[]', ?3, ?4, 'blocker')",
            rusqlite::params![
                sid,
                format!("선행 과제 {}가 취소되었습니다(사유: {hidden_reason}). 이 과제의 의존성(depends_on)을 조정하거나 함께 취소해 주세요.", hub.hidden_task),
                format!("task:{}", hub.hidden_task),
                ts,
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_comments (comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind)
             VALUES ('CMT-PROP-1', ?1, 'teamd', ?2, '[]', NULL, ?3, 'blocker')",
            rusqlite::params![
                sid,
                format!("선행 과제 {prop_id}가 취소되었습니다(사유: {prop_reason}). 이 과제의 의존성(depends_on)을 조정하거나 함께 취소해 주세요."),
                ts + 1,
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_comments (comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind)
             VALUES ('CMT-PROP-REF', ?1, 'human', ?2, '[]', ?3, ?4, 'comment')",
            rusqlite::params![
                sid,
                format!("note referencing {prop_title}"),
                format!("task:{prop_id}"),
                ts + 2,
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_comments (comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind)
             VALUES ('CMT-VIS-1', ?1, 'teamd', ?2, '[]', ?3, ?4, 'blocker')",
            rusqlite::params![
                sid,
                format!("선행 과제 {vis_id}가 취소되었습니다(사유: {visible_reason}). 이 과제의 의존성(depends_on)을 조정하거나 함께 취소해 주세요."),
                format!("task:{vis_id}"),
                ts + 3,
            ],
        )
        .unwrap();

        (vis_id, sid)
    };

    let hidden_for_ty = [
        hub.hidden_task.as_str(),
        SENTINEL,
        hidden_reason,
        prop_id.as_str(),
        prop_title,
        prop_reason,
    ];

    // list_tasks for another member masks non-shared project task and unapproved proposal.
    let ty_list = mcp_tool(&base, &ty.token, "list_tasks", json!({"project_id": "peers-bridge"}));
    tool_ok(&ty_list, "ty list_tasks");
    let ty_shared = ty_list["result"]["structuredContent"]["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task_id"] == json!(shared_id))
        .expect("shared task in ty list_tasks");
    assert_eq!(
        ty_shared["depends_on"],
        json!([MASKED_DEP, MASKED_DEP, visible_dep_id.as_str()])
    );
    assert_eq!(ty_shared["parent_task_id"], json!(MASKED_DEP));
    assert_no_leak("ty list_tasks", &ty_list, &hidden_for_ty);

    // next_task masks waiting_for entries for non-shared project and other member's proposal.
    let ty_next = mcp_tool(&base, &ty.token, "next_task", json!({"project_id": "peers-bridge"}));
    tool_ok(&ty_next, "ty next_task");
    let ty_waiting = ty_next["result"]["structuredContent"]["waiting_tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["task_id"] == json!(shared_id))
        .expect("shared task in ty waiting_tasks");
    assert_eq!(
        ty_waiting["waiting_for"],
        json!([MASKED_DEP, MASKED_DEP, format!("{visible_dep_id} (cancelled)")])
    );
    assert_no_leak("ty next_task", &ty_next, &hidden_for_ty);

    // get_task_timeline masks dependency fields, audit details, and comments for hidden deps.
    let ty_tl = mcp_tool(&base, &ty.token, "get_task_timeline", json!({"task_id": shared_id}));
    tool_ok(&ty_tl, "ty get_task_timeline");
    let ty_sc = &ty_tl["result"]["structuredContent"];
    assert_eq!(
        ty_sc["task"]["depends_on"],
        json!([MASKED_DEP, MASKED_DEP, visible_dep_id.as_str()])
    );
    assert_eq!(ty_sc["task"]["parent_task_id"], json!(MASKED_DEP));
    let ty_audits: Vec<&Value> = ty_sc["audit"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["event"] == "dependency_cancelled")
        .collect();
    assert_eq!(ty_audits.len(), 3);
    assert_eq!(ty_audits[0]["detail"], json!({ "hidden": true }));
    assert_eq!(ty_audits[1]["detail"], json!({ "hidden": true }));
    assert_eq!(ty_audits[2]["detail"]["dependency_task_id"], json!(visible_dep_id));
    let ty_comments = ty_sc["comments"].as_array().unwrap();
    let neutral_notice =
        "선행 과제 1건이 취소되었습니다. 이 과제의 의존성(depends_on)을 조정하거나 함께 취소해 주세요.";
    let cmt_hid = ty_comments
        .iter()
        .find(|c| c["comment_id"] == "CMT-HID-1")
        .expect("neutralized hidden dependency comment");
    assert_eq!(cmt_hid["body"], json!(neutral_notice));
    let cmt_prop = ty_comments
        .iter()
        .find(|c| c["comment_id"] == "CMT-PROP-1")
        .expect("neutralized proposal dependency comment");
    assert_eq!(cmt_prop["body"], json!(neutral_notice));
    assert!(
        !ty_comments.iter().any(|c| c["comment_id"] == "CMT-PROP-REF"),
        "non-blocker comment referencing hidden task should be omitted: {ty_comments:?}"
    );
    assert!(
        ty_comments.iter().any(|c| c["comment_id"] == "CMT-VIS-1"),
        "visible dependency comment should remain: {ty_comments:?}"
    );
    assert_no_leak("ty get_task_timeline", &ty_tl, &hidden_for_ty);

    // Proposer still sees her own unapproved proposal, while non-shared project task stays masked.
    let mia_tl = mcp_tool(&base, &mia.token, "get_task_timeline", json!({"task_id": shared_id}));
    tool_ok(&mia_tl, "mia get_task_timeline");
    let mia_sc = &mia_tl["result"]["structuredContent"];
    assert_eq!(
        mia_sc["task"]["depends_on"],
        json!([MASKED_DEP, prop_id.as_str(), visible_dep_id.as_str()])
    );
    assert_eq!(mia_sc["task"]["parent_task_id"], json!(prop_id.as_str()));
    assert_no_leak(
        "mia get_task_timeline",
        &mia_tl,
        &[hub.hidden_task.as_str(), SENTINEL, hidden_reason],
    );
    let mia_audits: Vec<&Value> = mia_sc["audit"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["event"] == "dependency_cancelled")
        .collect();
    assert_eq!(mia_audits[0]["detail"], json!({ "hidden": true }));
    assert_eq!(mia_audits[1]["detail"]["dependency_task_id"], json!(prop_id));

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn schedule_updated_audit_filters_non_visible_task_refs() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let ty = invite_member(&hub, "Ty Member", &["peers-bridge"]);
    let base = hub.base.clone();

    let t_visible = create_task_in(&hub, "peers-bridge", "api", "visible peer task");
    let t_shared = create_task_in(&hub, "peers-bridge", "api", "shared task");

    // Ty submits an unapproved proposal in the shared project.
    let prop_resp = mcp_tool(
        &base,
        &ty.token,
        "create_task",
        json!({"project_id": "peers-bridge", "area_id": "api", "title": "ty draft proposal"}),
    );
    tool_ok(&prop_resp, "ty proposal");
    let ty_proposal = prop_resp["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Update schedule fields so both `to` and `from` audit entries reference:
    // a visible task, another project's task, and another member's unapproved proposal.
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).expect("open hub db");
        db::update_task(
            &conn,
            &t_shared,
            &json!({
                "depends_on": [t_visible.as_str(), hub.hidden_task.as_str(), ty_proposal.as_str()],
                "parent_task_id": ty_proposal.as_str(),
                "sort_order": 42,
            }),
            "human",
        )
        .expect("first schedule update");
        db::update_task(
            &conn,
            &t_shared,
            &json!({
                "depends_on": [t_visible.as_str()],
                "parent_task_id": t_visible.as_str(),
            }),
            "human",
        )
        .expect("second schedule update");
    }

    // Mia sees the visible task ID and non-ID schedule field, but not non-visible task IDs.
    let mia_resp = mcp_tool(&base, &mia.token, "get_task_timeline", json!({"task_id": t_shared}));
    tool_ok(&mia_resp, "mia timeline");
    let mia_audit: Vec<Value> = mia_resp["result"]["structuredContent"]["audit"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event"] == "schedule_updated")
        .cloned()
        .collect();
    assert_eq!(mia_audit.len(), 2, "{mia_audit:?}");

    let first_changes = &mia_audit[0]["detail"]["changes"];
    assert_eq!(
        first_changes["depends_on"]["to"],
        json!([t_visible.as_str(), MASKED_DEP, MASKED_DEP]),
        "{first_changes:?}"
    );
    assert_eq!(first_changes["parent_task_id"]["from"], Value::Null, "{first_changes:?}");
    assert_eq!(first_changes["parent_task_id"]["to"], json!(MASKED_DEP), "{first_changes:?}");
    assert_eq!(first_changes["sort_order"]["to"], json!(42), "{first_changes:?}");

    let second_changes = &mia_audit[1]["detail"]["changes"];
    assert_eq!(
        second_changes["depends_on"]["from"],
        json!([t_visible.as_str(), MASKED_DEP, MASKED_DEP]),
        "{second_changes:?}"
    );
    assert_eq!(second_changes["depends_on"]["to"], json!([t_visible.as_str()]), "{second_changes:?}");
    assert_eq!(second_changes["parent_task_id"]["from"], json!(MASKED_DEP), "{second_changes:?}");
    assert_eq!(
        second_changes["parent_task_id"]["to"],
        json!(t_visible.as_str()),
        "{second_changes:?}"
    );

    let mia_audit_text = serde_json::to_string(&mia_audit).unwrap();
    assert!(!mia_audit_text.contains(&hub.hidden_task), "{mia_audit_text}");
    assert!(!mia_audit_text.contains(&ty_proposal), "{mia_audit_text}");
    assert!(!mia_audit_text.contains(SENTINEL), "{mia_audit_text}");

    // Ty still sees their own proposal ID, while the other project's task ID stays masked.
    let ty_resp = mcp_tool(&base, &ty.token, "get_task_timeline", json!({"task_id": t_shared}));
    tool_ok(&ty_resp, "ty timeline");
    let ty_audit: Vec<Value> = ty_resp["result"]["structuredContent"]["audit"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event"] == "schedule_updated")
        .cloned()
        .collect();
    assert_eq!(ty_audit.len(), 2, "{ty_audit:?}");
    assert_eq!(
        ty_audit[0]["detail"]["changes"]["depends_on"]["to"],
        json!([t_visible.as_str(), MASKED_DEP, ty_proposal.as_str()]),
        "{ty_audit:?}"
    );
    assert_eq!(
        ty_audit[0]["detail"]["changes"]["parent_task_id"]["to"],
        json!(ty_proposal.as_str()),
        "{ty_audit:?}"
    );

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn invite_url_uses_configured_public_url_over_loopback_host() {
    let (handle, dir) = spawn_hub_with_public_url(Some("https://hub.example/".to_string()));
    let base = format!("http://{}", handle.addr());
    let owner = std::fs::read_to_string(dir.join(crate::auth::LOCAL_ACCESS_TOKEN_FILE))
        .expect("read local access token")
        .trim()
        .to_string();

    let (s, _) = pj(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": true})),
        Some(&owner),
    );
    assert_eq!(s, 200);

    let (s, me) = pj("GET", &format!("{base}/api/auth/me"), None, None);
    assert_eq!(s, 200);
    assert_eq!(me["public_url_configured"], true, "{me:?}");

    let (s, people) = pj("GET", &format!("{base}/api/people"), None, Some(&owner));
    assert_eq!(s, 200);
    assert_eq!(people["public_url"], "https://hub.example", "{people:?}");
    assert_eq!(people["public_url_configured"], true, "{people:?}");
    assert_eq!(people["is_loopback_url"], false, "{people:?}");
    assert!(people["warning"].is_null(), "{people:?}");

    let (s, inv) = pj_headers(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({
            "display_name": "Remote Member",
            "project_ids": ["peers-bridge"],
            "public_url": "https://ignored.example"
        })),
        Some(&owner),
        &[("Host", "127.0.0.1:8787")],
    );
    assert_eq!(s, 201, "{inv:?}");
    let code = inv["code"].as_str().unwrap();
    assert_eq!(inv["join_url"], format!("https://hub.example/join#{code}"), "{inv:?}");
    assert_eq!(inv["public_url_configured"], true, "{inv:?}");
    assert_eq!(inv["is_loopback_url"], false, "{inv:?}");
    assert!(inv.get("warning").is_none(), "{inv:?}");

    let (s, joined) = pj(
        "POST",
        &format!("{base}/join/redeem"),
        Some(json!({"code": code, "computer_name": "remote-pc"})),
        None,
    );
    assert_eq!(s, 201, "{joined:?}");
    assert_eq!(joined["mcp_url"], "https://hub.example/mcp", "{joined:?}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn invite_url_rejects_loopback_without_public_url_and_allows_override_or_non_loopback() {
    let (handle, dir) = spawn_hub_with_public_url(None);
    let base = format!("http://{}", handle.addr());
    let owner = std::fs::read_to_string(dir.join(crate::auth::LOCAL_ACCESS_TOKEN_FILE))
        .expect("read local access token")
        .trim()
        .to_string();

    let (s, _) = pj(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": true})),
        Some(&owner),
    );
    assert_eq!(s, 200);

    let (s, me) = pj("GET", &format!("{base}/api/auth/me"), None, None);
    assert_eq!(s, 200);
    assert_eq!(me["public_url_configured"], false, "{me:?}");

    let (s, people) = pj("GET", &format!("{base}/api/people"), None, Some(&owner));
    assert_eq!(s, 200);
    assert!(people["public_url"].is_null(), "{people:?}");
    assert_eq!(people["public_url_configured"], false, "{people:?}");
    assert_eq!(people["is_loopback_url"], true, "{people:?}");
    assert!(
        people["warning"].as_str().unwrap_or("").contains("TEAMD_PUBLIC_URL"),
        "{people:?}"
    );

    // Loopback hosts are rejected before creating any person/invite row.
    for host in ["127.0.0.1:8787", "localhost:8787", "[::1]:8787", "[::ffff:127.0.0.1]:8787"] {
        let (s, err) = pj_headers(
            "POST",
            &format!("{base}/api/people/invite"),
            Some(json!({"display_name": "Blocked Member", "project_ids": ["peers-bridge"]})),
            Some(&owner),
            &[("Host", host)],
        );
        assert_eq!(s, 400, "host={host} got {s}: {err:?}");
        assert_eq!(err["code"], "public_url_not_configured", "host={host}: {err:?}");
        assert_eq!(err["public_url_configured"], false, "host={host}: {err:?}");
        assert_eq!(err["is_loopback_url"], true, "host={host}: {err:?}");
        assert!(
            err["error"].as_str().unwrap_or("").contains("TEAMD_PUBLIC_URL"),
            "host={host}: {err:?}"
        );
    }

    let (_, people_after) = pj("GET", &format!("{base}/api/people"), None, Some(&owner));
    assert_eq!(
        people_after["people"].as_array().map(Vec::len),
        Some(0),
        "rejected invite must not create a person row: {people_after:?}"
    );

    // Invalid per-request override is rejected cleanly.
    let (s, bad) = pj(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({
            "display_name": "Bad Override",
            "project_ids": ["peers-bridge"],
            "public_url": "ftp://hub.example"
        })),
        Some(&owner),
    );
    assert_eq!(s, 400, "{bad:?}");
    assert_eq!(bad["code"], "invalid_public_url", "{bad:?}");

    let (s, bad_type) = pj(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({
            "display_name": "Bad Type",
            "project_ids": ["peers-bridge"],
            "public_url": 123
        })),
        Some(&owner),
    );
    assert_eq!(s, 400, "{bad_type:?}");
    assert_eq!(bad_type["code"], "invalid_public_url", "{bad_type:?}");

    // Non-loopback Host works cleanly when public_url is unset.
    let (s, people_remote) = pj_headers(
        "GET",
        &format!("{base}/api/people"),
        None,
        Some(&owner),
        &[("Host", "team.example.com"), ("X-Forwarded-Proto", "https")],
    );
    assert_eq!(s, 200);
    assert_eq!(people_remote["public_url_configured"], false, "{people_remote:?}");
    assert_eq!(people_remote["is_loopback_url"], false, "{people_remote:?}");
    assert!(people_remote["warning"].is_null(), "{people_remote:?}");

    let (s, inv) = pj_headers(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({"display_name": "Via Proxy", "project_ids": ["peers-bridge"]})),
        Some(&owner),
        &[("Host", "team.example.com"), ("X-Forwarded-Proto", "https")],
    );
    assert_eq!(s, 201, "{inv:?}");
    let person_id = inv["person_id"].as_str().unwrap().to_string();
    let code = inv["code"].as_str().unwrap().to_string();
    assert_eq!(inv["join_url"], format!("https://team.example.com/join#{code}"), "{inv:?}");
    assert_eq!(inv["public_url_configured"], false, "{inv:?}");
    assert_eq!(inv["is_loopback_url"], false, "{inv:?}");
    assert!(inv.get("warning").is_none(), "{inv:?}");

    // Regenerating from loopback without public_url rejects BEFORE revoking the existing code.
    let (s, regen_err) = pj_headers(
        "POST",
        &format!("{base}/api/people/{person_id}/invite"),
        None,
        Some(&owner),
        &[("Host", "127.0.0.1:8787")],
    );
    assert_eq!(s, 400, "{regen_err:?}");
    assert_eq!(regen_err["code"], "public_url_not_configured", "{regen_err:?}");
    let (s, preview) = pj(
        "POST",
        &format!("{base}/join/preview"),
        Some(json!({"code": code})),
        None,
    );
    assert_eq!(s, 200, "existing pending invite must remain valid: {preview:?}");

    // Explicit per-request public_url override succeeds (and warns if loopback).
    let (s, regen_ok) = pj_headers(
        "POST",
        &format!("{base}/api/people/{person_id}/invite"),
        Some(json!({"public_url": "http://127.0.0.1:8787/"})),
        Some(&owner),
        &[("Host", "127.0.0.1:8787")],
    );
    assert_eq!(s, 201, "{regen_ok:?}");
    let code2 = regen_ok["code"].as_str().unwrap().to_string();
    assert_eq!(regen_ok["join_url"], format!("http://127.0.0.1:8787/join#{code2}"), "{regen_ok:?}");
    assert_eq!(regen_ok["public_url_configured"], false, "{regen_ok:?}");
    assert_eq!(regen_ok["is_loopback_url"], true, "{regen_ok:?}");
    assert!(regen_ok["warning"].as_str().is_some(), "{regen_ok:?}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn invite_url_reports_warning_when_configured_public_url_is_loopback() {
    let (handle, dir) = spawn_hub_with_public_url(Some("http://127.0.0.1:8787".to_string()));
    let base = format!("http://{}", handle.addr());
    let owner = std::fs::read_to_string(dir.join(crate::auth::LOCAL_ACCESS_TOKEN_FILE))
        .expect("read local access token")
        .trim()
        .to_string();

    let (s, _) = pj(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": true})),
        Some(&owner),
    );
    assert_eq!(s, 200);

    let (s, people) = pj("GET", &format!("{base}/api/people"), None, Some(&owner));
    assert_eq!(s, 200);
    assert_eq!(people["public_url"], "http://127.0.0.1:8787", "{people:?}");
    assert_eq!(people["public_url_configured"], true, "{people:?}");
    assert_eq!(people["is_loopback_url"], true, "{people:?}");
    assert!(people["warning"].as_str().is_some(), "{people:?}");

    let (s, inv) = pj(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({"display_name": "Local Only", "project_ids": ["peers-bridge"]})),
        Some(&owner),
    );
    assert_eq!(s, 201, "{inv:?}");
    assert_eq!(inv["public_url_configured"], true, "{inv:?}");
    assert_eq!(inv["is_loopback_url"], true, "{inv:?}");
    assert!(inv["warning"].as_str().is_some(), "{inv:?}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rework_reason_visible_in_timelines_and_member_next_task_and_owner_continue_unblocks() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();
    let owner_agent = hub.owner_agent_token.clone();
    let hidden_task = hub.hidden_task.clone();

    let task_id = {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let task = db::create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "rework flow task",
                "depends_on": [hidden_task.as_str()],
            }),
        )
        .unwrap();
        let id = task["task_id"].as_str().unwrap().to_string();
        db::transition_task(&conn, &id, "running", &mia.host, None, Some(&mia.host), None)
            .unwrap();
        db::transition_task(&conn, &id, "verifying", &mia.host, None, Some(&mia.host), None)
            .unwrap();
        id
    };

    let reason = "단위 테스트 2건 실패";
    let findings = json!(["case A", "case B"]);
    let ev_resp = mcp_tool(
        &base,
        &owner_agent,
        "submit_evidence",
        json!({
            "task_id": task_id,
            "fork_id": "fk-rework-flow",
            "target_head": "deadbeef1234",
            "decision": "fail",
            "producer_model": "openai/gpt-5",
            "coder_model": "anthropic/claude-sonnet-4",
            "reason": reason,
            "findings": findings,
            "checked_commands": ["cargo test"],
            "merge_danger": {"door": "two-way", "blast_radius": "isolated"},
            "idempotency_key": "ev-fail-flow-1",
        }),
    );
    tool_ok(&ev_resp, "owner fail evidence");
    let ev_sc = &ev_resp["result"]["structuredContent"];
    assert_eq!(ev_sc["task_status"], "blocked", "{ev_sc:?}");
    let evidence_id = ev_sc["evidence_id"].as_str().unwrap().to_string();
    let thread_id = ev_sc["auto_thread_id"].as_str().unwrap().to_string();

    // (1a) Owner MCP get_task_timeline surfaces reason and findings on evidence and audit entries.
    let owner_tl = mcp_tool(
        &base,
        &owner_agent,
        "get_task_timeline",
        json!({"task_id": task_id}),
    );
    tool_ok(&owner_tl, "owner get_task_timeline");
    let owner_entries = owner_tl["result"]["structuredContent"]["entries"]
        .as_array()
        .unwrap();
    let owner_ev = owner_entries
        .iter()
        .find(|e| e["type"] == "evidence" && e["evidence_id"] == evidence_id)
        .expect("owner evidence entry");
    assert_eq!(owner_ev["reason"], json!(reason));
    assert_eq!(owner_ev["findings"], findings);
    let owner_aud = owner_entries
        .iter()
        .find(|e| e["type"] == "audit" && e["event"] == "evidence_blocked")
        .expect("owner evidence_blocked audit");
    assert_eq!(owner_aud["detail"]["reason"], json!(reason));
    assert_eq!(owner_aud["detail"]["findings"], findings);

    // (1b) Owner HTTP GET /api/tasks/<id>/timeline also exposes reason and findings.
    let (http_s, http_tl) = pj(
        "GET",
        &format!("{base}/api/tasks/{task_id}/timeline"),
        None,
        Some(&owner),
    );
    assert_eq!(http_s, 200, "{http_tl:?}");
    let http_ev = http_tl["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "evidence" && e["evidence_id"] == evidence_id)
        .expect("http evidence entry");
    assert_eq!(http_ev["reason"], json!(reason));
    assert_eq!(http_ev["findings"], findings);

    // (1c) Member MCP get_task_timeline surfaces reason/findings without leaking sensitive fields or hidden tasks.
    let member_tl = mcp_tool(
        &base,
        &mia.token,
        "get_task_timeline",
        json!({"task_id": task_id}),
    );
    tool_ok(&member_tl, "member get_task_timeline");
    let m_sc = &member_tl["result"]["structuredContent"];
    let m_ev = m_sc["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["evidence_id"] == evidence_id)
        .expect("member evidence entry");
    assert_eq!(m_ev["reason"], json!(reason));
    assert_eq!(m_ev["findings"], findings);
    assert!(m_ev.get("payload_path").is_none(), "{m_ev:?}");
    assert!(m_ev.get("cost_usd").is_none(), "{m_ev:?}");
    let m_aud = m_sc["audit"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"] == "evidence_blocked")
        .expect("member evidence_blocked audit");
    assert_eq!(m_aud["detail"]["reason"], json!(reason));
    assert_eq!(m_aud["detail"]["findings"], findings);
    assert_eq!(m_sc["task"]["depends_on"], json!([MASKED_DEP]));
    assert_no_leak("member get_task_timeline", &member_tl, &[hidden_task.as_str(), SENTINEL]);

    // (2) Member next_task surfaces the blocked-after-fail task labeled for rework with reason/findings.
    let next_before = mcp_tool(
        &base,
        &mia.token,
        "next_task",
        json!({"project_id": "peers-bridge"}),
    );
    tool_ok(&next_before, "member next_task before continue");
    let actionable = next_before["result"]["structuredContent"]["actionable_tasks"]
        .as_array()
        .unwrap();
    let rework_item = actionable
        .iter()
        .find(|t| t["task_id"] == task_id)
        .expect("rework task missing from member next_task");
    assert_eq!(rework_item["action"], json!("rework"));
    assert_eq!(rework_item["action_label"], json!("고쳐서 다시 제출"));
    assert_eq!(rework_item["rework_decision"], json!("fail"));
    assert_eq!(rework_item["rework_evidence_id"], json!(evidence_id));
    assert_eq!(rework_item["rework_reason"], json!(reason));
    assert_eq!(rework_item["rework_findings"], findings);
    assert_eq!(rework_item["requires_owner_continue"], json!(true));
    assert_eq!(rework_item["depends_on"], json!([MASKED_DEP]));
    assert_no_leak("member next_task before continue", &next_before, &[hidden_task.as_str(), SENTINEL]);

    // (3a) Machine/member tokens cannot unblock via thread reply.
    let (m_status, _) = pj(
        "POST",
        &format!("{base}/api/threads/{thread_id}/comments"),
        Some(json!({"body": "계속", "author": "human"})),
        Some(&owner_agent),
    );
    assert_eq!(m_status, 401);
    let (mem_status, _) = pj(
        "POST",
        &format!("{base}/api/threads/{thread_id}/comments"),
        Some(json!({"body": "계속", "author": "human"})),
        Some(&mia.token),
    );
    assert_eq!(mem_status, 403);

    // (3b) Negated/ambiguous owner remark must NOT auto-unblock.
    let (neg_s, neg_body) = pj(
        "POST",
        &format!("{base}/api/threads/{thread_id}/comments"),
        Some(json!({"body": "계속 실패하면 보류해", "author": "human"})),
        Some(&owner),
    );
    assert_eq!(neg_s, 201, "{neg_body:?}");
    assert!(neg_body.get("unblocked_task_id").is_none(), "{neg_body:?}");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let st = db::get_task(&conn, &task_id).unwrap().unwrap();
        assert_eq!(st["status"], "blocked");
    }

    // (3c) Unambiguous owner "계속" unblocks the task to requeued and records an audit event.
    let (ok_s, ok_body) = pj(
        "POST",
        &format!("{base}/api/threads/{thread_id}/comments"),
        Some(json!({"body": "계속", "author": "human"})),
        Some(&owner),
    );
    assert_eq!(ok_s, 201, "{ok_body:?}");
    assert_eq!(ok_body["unblocked_task_id"], json!(task_id));
    assert_eq!(ok_body["unblocked_task_status"], json!("requeued"));
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let st = db::get_task(&conn, &task_id).unwrap().unwrap();
        assert_eq!(st["status"], "requeued");
        assert_eq!(st["assignee_id"], json!(mia.host));
        let audits = db::list_task_audit(&conn, &task_id).unwrap();
        let unblock_ev = audits
            .iter()
            .find(|a| a["event"] == "owner_thread_unblocked")
            .expect("owner_thread_unblocked audit missing");
        assert_eq!(unblock_ev["detail"]["from"], json!("blocked"));
        assert_eq!(unblock_ev["detail"]["to"], json!("requeued"));
        assert_eq!(unblock_ev["detail"]["thread_id"], json!(thread_id));
        assert_eq!(unblock_ev["detail"]["reply"], json!("계속"));
        assert_eq!(unblock_ev["detail"]["evidence_id"], json!(evidence_id));
    }

    // Second "계속" after unblocking is a no-op.
    let (dup_s, dup_body) = pj(
        "POST",
        &format!("{base}/api/threads/{thread_id}/comments"),
        Some(json!({"body": "계속", "author": "human"})),
        Some(&owner),
    );
    assert_eq!(dup_s, 201, "{dup_body:?}");
    assert!(dup_body.get("unblocked_task_id").is_none(), "{dup_body:?}");

    // Member next_task still labels the unblocked task as rework, now without requires_owner_continue.
    let next_after = mcp_tool(
        &base,
        &mia.token,
        "next_task",
        json!({"project_id": "peers-bridge"}),
    );
    tool_ok(&next_after, "member next_task after continue");
    let rework_after = next_after["result"]["structuredContent"]["actionable_tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task_id"] == task_id)
        .expect("rework task missing after continue");
    assert_eq!(rework_after["status"], json!("requeued"));
    assert_eq!(rework_after["action"], json!("rework"));
    assert_eq!(rework_after["action_label"], json!("고쳐서 다시 제출"));
    assert_eq!(rework_after["rework_reason"], json!(reason));
    assert!(rework_after.get("requires_owner_continue").is_none(), "{rework_after:?}");

    // Unfinished hidden dependency still blocks claiming without leaking its ID.
    let blocked_claim = mcp_tool(
        &base,
        &mia.token,
        "claim_task",
        json!({"task_id": task_id, "status": "running"}),
    );
    let blocked_claim_err = tool_err(&blocked_claim, "member claim with hidden dep");
    assert!(blocked_claim_err.contains(MASKED_DEP), "{blocked_claim_err}");
    assert!(!blocked_claim_err.contains(&hidden_task), "{blocked_claim_err}");

    // Once the dependency is done, the member can claim the unblocked rework task to running.
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        db::transition_task(&conn, &hidden_task, "running", "owner-host", None, None, None).unwrap();
        db::transition_task(&conn, &hidden_task, "done", "human", None, None, None).unwrap();
    }
    let claim_resp = mcp_tool(
        &base,
        &mia.token,
        "claim_task",
        json!({"task_id": task_id, "status": "running"}),
    );
    tool_ok(&claim_resp, "member claim after continue");
    assert_eq!(claim_resp["result"]["structuredContent"]["status"], json!("running"));

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn member_rework_evidence_before_cap_and_privacy_boundaries() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();
    let owner_agent = hub.owner_agent_token.clone();
    let hidden_task = hub.hidden_task.clone();

    // (1) Non-blocking rework (no auto-thread created) surfaces reason/findings from payload JSON.
    let t_rw = create_task_in(&hub, "peers-bridge", "api", "soft rework task");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        db::transition_task(&conn, &t_rw, "running", &mia.host, None, Some(&mia.host), None).unwrap();
        db::transition_task(&conn, &t_rw, "verifying", &mia.host, None, Some(&mia.host), None)
            .unwrap();
    }
    let rw_reason = "문서 오탈자 및 경계값 검증 보완 필요";
    let rw_findings = json!(["edge case empty input"]);
    let rw_ev = mcp_tool(
        &base,
        &owner_agent,
        "submit_evidence",
        json!({
            "task_id": t_rw,
            "fork_id": "fk-soft-rw",
            "target_head": "abc1234",
            "decision": "rework",
            "producer_model": "openai/gpt-5",
            "coder_model": "anthropic/claude-sonnet-4",
            "reason": rw_reason,
            "findings": rw_findings,
            "merge_danger": {"door": "two-way", "blast_radius": "low"},
            "idempotency_key": "ev-soft-rw-1",
        }),
    );
    tool_ok(&rw_ev, "soft rework evidence");
    assert_eq!(rw_ev["result"]["structuredContent"]["task_status"], "running");
    assert!(rw_ev["result"]["structuredContent"]["auto_thread_id"].is_null());

    let m_tl = mcp_tool(&base, &mia.token, "get_task_timeline", json!({"task_id": t_rw}));
    tool_ok(&m_tl, "member timeline soft rework");
    let m_ev = &m_tl["result"]["structuredContent"]["evidence"][0];
    assert_eq!(m_ev["reason"], json!(rw_reason));
    assert_eq!(m_ev["findings"], rw_findings);

    let m_next = mcp_tool(&base, &mia.token, "next_task", json!({"project_id": "peers-bridge"}));
    tool_ok(&m_next, "member next_task soft rework");
    let item = m_next["result"]["structuredContent"]["actionable_tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task_id"] == t_rw)
        .expect("soft rework task in next_task");
    assert_eq!(item["action"], json!("rework"));
    assert_eq!(item["action_label"], json!("고쳐서 다시 제출"));
    assert_eq!(item["rework_reason"], json!(rw_reason));
    assert_eq!(item["rework_findings"], rw_findings);
    assert!(item.get("requires_owner_continue").is_none());

    // (2) Private/unshared task rejected with fail and secret reason NEVER leaks to member.
    let secret_reason = "PRIVATE-REJECT-REASON-99182";
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        db::transition_task(&conn, &hidden_task, "running", "owner-host", None, None, None).unwrap();
        db::transition_task(&conn, &hidden_task, "verifying", "owner-host", None, None, None)
            .unwrap();
    }
    let priv_ev = mcp_tool(
        &base,
        &owner_agent,
        "submit_evidence",
        json!({
            "task_id": hidden_task,
            "fork_id": "fk-priv-fail",
            "target_head": "cafebabe",
            "decision": "fail",
            "producer_model": "openai/gpt-5",
            "coder_model": "anthropic/claude-sonnet-4",
            "reason": secret_reason,
            "merge_danger": {"door": "two-way", "blast_radius": "low"},
            "idempotency_key": "ev-priv-fail-1",
        }),
    );
    tool_ok(&priv_ev, "private fail evidence");
    let m_tl_priv = mcp_tool(
        &base,
        &mia.token,
        "get_task_timeline",
        json!({"task_id": hidden_task}),
    );
    assert!(tool_err(&m_tl_priv, "member private timeline").contains("Task not found"));
    let m_next_all = mcp_tool(&base, &mia.token, "next_task", json!({}));
    tool_ok(&m_next_all, "member next_task all");
    assert_no_leak(
        "member next_task private fail",
        &m_next_all,
        &[hidden_task.as_str(), secret_reason, SENTINEL],
    );

    // (3) Manual block and decision=human block are NOT surfaced as rework and NOT auto-unblocked.
    let t_human = create_task_in(&hub, "peers-bridge", "api", "human decision task");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        db::transition_task(&conn, &t_human, "running", &mia.host, None, Some(&mia.host), None)
            .unwrap();
        db::transition_task(&conn, &t_human, "verifying", &mia.host, None, Some(&mia.host), None)
            .unwrap();
    }
    let h_ev = mcp_tool(
        &base,
        &owner_agent,
        "submit_evidence",
        json!({
            "task_id": t_human,
            "fork_id": "fk-human-blk",
            "target_head": "12345678",
            "decision": "human",
            "producer_model": "openai/gpt-5",
            "coder_model": "anthropic/claude-sonnet-4",
            "reason": "사람 검토 필요",
            "merge_danger": {"door": "one-way", "blast_radius": "schema"},
            "idempotency_key": "ev-human-blk-1",
        }),
    );
    tool_ok(&h_ev, "human decision evidence");
    let h_tid = h_ev["result"]["structuredContent"]["auto_thread_id"]
        .as_str()
        .unwrap()
        .to_string();

    let m_next_h = mcp_tool(&base, &mia.token, "next_task", json!({"project_id": "peers-bridge"}));
    tool_ok(&m_next_h, "member next_task human block");
    assert!(
        !m_next_h["result"]["structuredContent"]["actionable_tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == t_human),
        "decision=human block must not be flagged as rework: {m_next_h:?}"
    );
    let (hs, h_body) = pj(
        "POST",
        &format!("{base}/api/threads/{h_tid}/comments"),
        Some(json!({"body": "계속", "author": "human"})),
        Some(&owner),
    );
    assert_eq!(hs, 201, "{h_body:?}");
    assert!(h_body.get("unblocked_task_id").is_none(), "{h_body:?}");

    let t_manual = create_task_in(&hub, "peers-bridge", "api", "manual block task");
    let manual_tid = {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let tr = db::transition_task(&conn, &t_manual, "blocked", "human", None, Some(&mia.host), None)
            .unwrap();
        tr["auto_thread_id"].as_str().map(String::from)
    };
    let m_next_m = mcp_tool(&base, &mia.token, "next_task", json!({"project_id": "peers-bridge"}));
    tool_ok(&m_next_m, "member next_task manual block");
    assert!(
        !m_next_m["result"]["structuredContent"]["actionable_tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == t_manual),
        "manual block must not be flagged as rework: {m_next_m:?}"
    );
    if let Some(mtid) = manual_tid {
        let (ms, m_body) = pj(
            "POST",
            &format!("{base}/api/threads/{mtid}/comments"),
            Some(json!({"body": "계속", "author": "human"})),
            Some(&owner),
        );
        assert_eq!(ms, 201, "{m_body:?}");
        assert!(m_body.get("unblocked_task_id").is_none(), "{m_body:?}");
    }

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn owner_bulk_reply_continue_unblocks_fail_blocked_task() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();
    let owner_agent = hub.owner_agent_token.clone();

    let task_id = create_task_in(&hub, "peers-bridge", "api", "bulk reply rework task");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        db::transition_task(&conn, &task_id, "running", &mia.host, None, Some(&mia.host), None)
            .unwrap();
        db::transition_task(&conn, &task_id, "verifying", &mia.host, None, Some(&mia.host), None)
            .unwrap();
    }
    let ev_resp = mcp_tool(
        &base,
        &owner_agent,
        "submit_evidence",
        json!({
            "task_id": task_id,
            "fork_id": "fk-bulk-fail",
            "target_head": "feedface",
            "decision": "fail",
            "producer_model": "openai/gpt-5",
            "coder_model": "anthropic/claude-sonnet-4",
            "reason": "재검토 필요",
            "merge_danger": {"door": "two-way", "blast_radius": "low"},
            "idempotency_key": "ev-bulk-fail-1",
        }),
    );
    tool_ok(&ev_resp, "bulk fail evidence");
    let thread_id = ev_resp["result"]["structuredContent"]["auto_thread_id"]
        .as_str()
        .unwrap()
        .to_string();

    let (s, body) = pj(
        "POST",
        &format!("{base}/api/threads/bulk-reply"),
        Some(json!({
            "thread_ids": [thread_id],
            "body": "진행",
            "author": "human",
            "notify_last_agent": false,
        })),
        Some(&owner),
    );
    assert_eq!(s, 200, "{body:?}");
    assert_eq!(body["delivered"][0]["unblocked_task_id"], json!(task_id));
    assert_eq!(body["delivered"][0]["unblocked_task_status"], json!("requeued"));

    let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
    let st = db::get_task(&conn, &task_id).unwrap().unwrap();
    assert_eq!(st["status"], "requeued");
    let audits = db::list_task_audit(&conn, &task_id).unwrap();
    assert!(audits.iter().any(|a| a["event"] == "owner_thread_unblocked"));

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn member_get_task_timeline_defaults_to_tail_chronologically() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = format!("http://{}", hub.handle.addr());
    let task_id = create_task_in(&hub, "peers-bridge", "api", "member tail pagination");
    let base_at: i64 = 1_900_000_000_000;
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        conn.execute("DELETE FROM task_audit WHERE task_id = ?1", [&task_id])
            .unwrap();
        for i in 0..70usize {
            conn.execute(
                "INSERT INTO task_comments (comment_id, task_id, author, body, mentions, created_at, entry_kind)
                 VALUES (?1, ?2, 'mia', ?3, '[]', ?4, 'comment')",
                rusqlite::params![
                    format!("MC-{i}"),
                    task_id,
                    format!("comment {i}"),
                    base_at + i as i64
                ],
            )
            .unwrap();
        }
        for i in 0..63usize {
            conn.execute(
                "INSERT INTO task_audit (task_id, at, actor, event, detail)
                 VALUES (?1, ?2, 'mia', 'updated', ?3)",
                rusqlite::params![task_id, base_at + i as i64, json!({ "idx": i }).to_string()],
            )
            .unwrap();
        }
    }

    let resp = mcp_tool(&base, &mia.token, "get_task_timeline", json!({ "task_id": task_id }));
    tool_ok(&resp, "member tail timeline");
    let sc = &resp["result"]["structuredContent"];
    assert_eq!(sc["total"], 133);
    assert_eq!(sc["limit"], 50);
    assert_eq!(sc["offset"], 20);
    assert_eq!(sc["has_more"], true);

    let comment_ats: Vec<i64> = sc["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["created_at"].as_i64().unwrap() - base_at)
        .collect();
    assert_eq!(comment_ats, (20..70i64).collect::<Vec<_>>());

    let audit_idxs: Vec<usize> = sc["audit"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["detail"]["idx"].as_u64().unwrap() as usize)
        .collect();
    assert_eq!(audit_idxs, (13..63).collect::<Vec<_>>());

    // Explicit offset=0 preserves ascending forward pagination.
    let fwd = mcp_tool(
        &base,
        &mia.token,
        "get_task_timeline",
        json!({ "task_id": task_id, "limit": 20, "offset": 0 }),
    );
    tool_ok(&fwd, "member forward timeline");
    let fwd_sc = &fwd["result"]["structuredContent"];
    assert_eq!(fwd_sc["offset"], 0);
    assert_eq!(fwd_sc["limit"], 20);
    assert_eq!(fwd_sc["has_more"], true);
    let fwd_comment_ats: Vec<i64> = fwd_sc["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["created_at"].as_i64().unwrap() - base_at)
        .collect();
    assert_eq!(fwd_comment_ats, (0..20i64).collect::<Vec<_>>());

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn member_depends_on_scoping_and_version_cas() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();

    let hidden_id = "T-HID-9Z7Q";
    let hidden_mid = "T-HID-MID5";
    let vis_id = "T-VIS-4K2M";
    let vis_cyc = "T-VIS-CYC8";
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).expect("open hub db");
        db::create_task(
            &conn,
            &json!({
                "task_id": hidden_id,
                "project_id": &hub.hidden_project,
                "area_id": &hub.hidden_area,
                "title": "hidden dep target",
            }),
        )
        .expect("create hidden_id");
        db::create_task(
            &conn,
            &json!({
                "task_id": vis_id,
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "visible dep target",
            }),
        )
        .expect("create vis_id");
    }

    // create_task returns identical error for hidden full ID and missing full ID.
    let err_hidden_full = tool_err(
        &mcp_tool(
            &base,
            &mia.token,
            "create_task",
            json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "probe hidden full",
                "depends_on": [hidden_id],
            }),
        ),
        "create with hidden full dep",
    );
    let err_missing_full = tool_err(
        &mcp_tool(
            &base,
            &mia.token,
            "create_task",
            json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "probe missing full",
                "depends_on": ["T-NOPE-0000"],
            }),
        ),
        "create with missing full dep",
    );
    assert_eq!(
        err_hidden_full.replace(hidden_id, "X"),
        err_missing_full.replace("T-NOPE-0000", "X"),
        "hidden and missing errors must match: {err_hidden_full} vs {err_missing_full}"
    );

    // create_task short ID matching only a hidden task fails identically to missing short ID.
    let err_hidden_short = tool_err(
        &mcp_tool(
            &base,
            &mia.token,
            "create_task",
            json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "probe hidden short",
                "depends_on": ["#9Z7Q"],
            }),
        ),
        "create with hidden short dep",
    );
    assert!(
        err_hidden_short.contains("Unknown depends_on task_id: #9Z7Q")
            && !err_hidden_short.contains(hidden_id),
        "hidden short ID leaked: {err_hidden_short}"
    );

    // create_task short ID matching a visible task resolves cleanly and returns version=1.
    let created = mcp_tool(
        &base,
        &mia.token,
        "create_task",
        json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "mia proposal",
            "depends_on": ["#4K2M"],
        }),
    );
    tool_ok(&created, "create with visible short dep");
    let proposal = &created["result"]["structuredContent"];
    let proposal_id = proposal["task_id"].as_str().unwrap().to_string();
    assert_eq!(proposal["depends_on"], json!([vis_id]), "{proposal:?}");
    let prop_v1 = proposal["version"].as_i64().expect("proposal must include version");
    assert_eq!(prop_v1, 1, "{proposal:?}");

    // Build a hidden-bridge cycle: vis_cyc -> hidden_mid -> proposal_id.
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).expect("open hub db");
        db::create_task(
            &conn,
            &json!({
                "task_id": hidden_mid,
                "project_id": &hub.hidden_project,
                "area_id": &hub.hidden_area,
                "title": "hidden bridge",
                "depends_on": [proposal_id.as_str()],
            }),
        )
        .expect("create hidden_mid");
        db::create_task(
            &conn,
            &json!({
                "task_id": vis_cyc,
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "visible cycle entry",
                "depends_on": [hidden_mid],
            }),
        )
        .expect("create vis_cyc");
    }

    // update_task on own proposal rejects hidden full ID, hidden short ID, and
    // cycles through hidden intermediates without leaking hidden task IDs.
    let upd_hidden = tool_err(
        &mcp_tool(
            &base,
            &mia.token,
            "update_task",
            json!({"task_id": proposal_id, "depends_on": [hidden_id]}),
        ),
        "update with hidden full dep",
    );
    assert!(
        upd_hidden.contains("Unknown depends_on task_id"),
        "unexpected error: {upd_hidden}"
    );
    let upd_short_hidden = tool_err(
        &mcp_tool(
            &base,
            &mia.token,
            "update_task",
            json!({"task_id": proposal_id, "depends_on": ["#9Z7Q"]}),
        ),
        "update with hidden short dep",
    );
    assert!(
        upd_short_hidden.contains("Unknown depends_on task_id: #9Z7Q")
            && !upd_short_hidden.contains(hidden_id),
        "hidden short ID leaked: {upd_short_hidden}"
    );
    let upd_cycle = tool_err(
        &mcp_tool(
            &base,
            &mia.token,
            "update_task",
            json!({"task_id": proposal_id, "depends_on": [vis_cyc]}),
        ),
        "update creating cycle through hidden task",
    );
    assert!(
        upd_cycle.contains("Cyclic depends_on detected")
            && !upd_cycle.contains(hidden_mid)
            && !upd_cycle.contains(hidden_id),
        "cycle error leaked hidden task ID: {upd_cycle}"
    );

    // update_task on own proposal forwards expected_version and returns bumped version.
    let upd_ok = mcp_tool(
        &base,
        &mia.token,
        "update_task",
        json!({
            "task_id": proposal_id,
            "title": "mia proposal v2",
            "expected_version": prop_v1,
        }),
    );
    tool_ok(&upd_ok, "update proposal with fresh version");
    let prop_v2 = upd_ok["result"]["structuredContent"]["version"].as_i64().unwrap();
    assert_eq!(prop_v2, prop_v1 + 1);

    let upd_stale = tool_err(
        &mcp_tool(
            &base,
            &mia.token,
            "update_task",
            json!({
                "task_id": proposal_id,
                "title": "mia stale overwrite",
                "expected_version": prop_v1,
            }),
        ),
        "update proposal with stale version",
    );
    assert!(
        upd_stale.contains("expected version") && upd_stale.contains("current"),
        "expected conflict error: {upd_stale}"
    );

    // Approved assigned task with a hidden dep: checklist update masks hidden dep,
    // enforces expected_version, and returns bumped version.
    let t_own = create_task_in(&hub, "peers-bridge", "api", "mia approved work");
    let claimed = mcp_tool(&base, &mia.token, "claim_task", json!({"task_id": t_own, "status": "running"}));
    tool_ok(&claimed, "claim approved work");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE tasks SET acceptance_criteria_json = ?1, depends_on = ?2 WHERE task_id = ?3",
            rusqlite::params![
                json!([{"text": "Check", "done": false}]).to_string(),
                json!([hidden_id]).to_string(),
                t_own
            ],
        )
        .unwrap();
    }
    let claimed_v = claimed["result"]["structuredContent"]["version"].as_i64().unwrap();
    let toggle = mcp_tool(
        &base,
        &mia.token,
        "update_task",
        json!({
            "task_id": t_own,
            "acceptance_criteria": [{"text": "Check", "done": true}],
            "expected_version": claimed_v,
        }),
    );
    tool_ok(&toggle, "toggle criteria with version");
    let toggle_sc = &toggle["result"]["structuredContent"];
    assert_eq!(toggle_sc["version"], claimed_v + 1, "{toggle_sc:?}");
    assert_eq!(toggle_sc["depends_on"], json!([MASKED_DEP]), "{toggle_sc:?}");
    assert!(!toggle.to_string().contains(hidden_id), "hidden dep leaked in update_task: {toggle}");

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn member_team_flow_is_scoped_to_allowed_projects() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();
    let owner_agent = hub.owner_agent_token.clone();
    let member = mia.token.clone();
    let hidden_project = hub.hidden_project.clone();

    // Anonymous and non-member device tokens stay unauthorized when sign-in is required.
    let (s, _) = pj("GET", &format!("{base}/api/team/flow"), None, None);
    assert_eq!(s, 401);
    let (s, _) = pj("GET", &format!("{base}/api/team/flow"), None, Some(&owner_agent));
    assert_eq!(s, 401);

    // Owner sees full flow including the hidden project.
    let (s, owner_all) = pj("GET", &format!("{base}/api/team/flow"), None, Some(&owner));
    assert_eq!(s, 200, "{owner_all:?}");
    let (s, owner_pb) = pj(
        "GET",
        &format!("{base}/api/team/flow?project_id=peers-bridge"),
        None,
        Some(&owner),
    );
    assert_eq!(s, 200, "{owner_pb:?}");
    let (s, owner_hidden) = pj(
        "GET",
        &format!("{base}/api/team/flow?project_id={hidden_project}"),
        None,
        Some(&owner),
    );
    assert_eq!(s, 200, "{owner_hidden:?}");

    let hidden_total = owner_hidden["days"].as_array().unwrap().last().unwrap()["total"]
        .as_i64()
        .unwrap();
    assert!(hidden_total >= 1, "hidden project should have >=1 task: {owner_hidden:?}");
    assert_eq!(
        owner_all["days"].as_array().unwrap().last().unwrap()["total"],
        owner_pb["days"].as_array().unwrap().last().unwrap()["total"].as_i64().unwrap()
            + hidden_total
    );

    // Member without project_id only sees allowed project(s) (`peers-bridge`).
    let (s, member_all) = pj("GET", &format!("{base}/api/team/flow"), None, Some(&member));
    assert_eq!(s, 200, "{member_all:?}");
    assert_eq!(member_all, owner_pb, "member flow must exclude hidden project");

    // Member explicitly requesting the hidden project gets an all-zero response.
    let (s, member_hidden) = pj(
        "GET",
        &format!("{base}/api/team/flow?project_id={hidden_project}&days=7"),
        None,
        Some(&member),
    );
    assert_eq!(s, 200, "{member_hidden:?}");
    let hidden_days = member_hidden["days"].as_array().unwrap();
    assert_eq!(hidden_days.len(), 7);
    assert!(
        hidden_days.iter().all(|d| d["total"] == 0 && d["done"] == 0),
        "hidden project flow leaked: {member_hidden:?}"
    );
    assert_eq!(member_hidden["last7"]["done"], 0);
    assert_eq!(member_hidden["last7"]["created"], 0);

    // Invalid query params still return 400 for members.
    let (s, _) = pj(
        "GET",
        &format!("{base}/api/team/flow?days=not-a-number"),
        None,
        Some(&member),
    );
    assert_eq!(s, 400);

    // Switching allowed projects from peers-bridge to hidden_project immediately updates scope.
    let (s, body) = pj(
        "PUT",
        &format!("{base}/api/people/{}/projects", mia.person_id),
        Some(json!({"project_ids": [hidden_project]})),
        Some(&owner),
    );
    assert_eq!(s, 200, "{body:?}");
    let (s, member_after_switch) =
        pj("GET", &format!("{base}/api/team/flow"), None, Some(&member));
    assert_eq!(s, 200, "{member_after_switch:?}");
    assert_eq!(
        member_after_switch, owner_hidden,
        "after resharing, member flow must match newly allowed project"
    );
    let (s, member_old_pb) = pj(
        "GET",
        &format!("{base}/api/team/flow?project_id=peers-bridge"),
        None,
        Some(&member),
    );
    assert_eq!(s, 200, "{member_old_pb:?}");
    assert!(
        member_old_pb["days"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["total"] == 0 && d["done"] == 0),
        "unshared project flow leaked: {member_old_pb:?}"
    );

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn member_human_assign_mine_query_and_agent_exclusion() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let base = hub.base.clone();
    let owner = hub.owner_token.clone();

    let t_mia = create_task_in(&hub, "peers-bridge", "api", "Mia human task");
    let t_owner = create_task_in(&hub, "peers-bridge", "api", "Owner human task");
    let t_free = create_task_in(&hub, "peers-bridge", "api", "Free agent task");

    // Owner assigns t_mia to Mia and t_owner to owner.
    let (s, assigned_mia) = pj(
        "POST",
        &format!("{base}/api/tasks/{t_mia}/assign"),
        Some(json!({
            "assignee_kind": "human",
            "assignee_person_id": mia.person_id,
        })),
        Some(&owner),
    );
    assert_eq!(s, 200, "{assigned_mia:?}");
    assert_eq!(assigned_mia["assignee_kind"], "human");
    assert_eq!(assigned_mia["assignee_person_id"], mia.person_id);

    let (s, assigned_owner) = pj(
        "POST",
        &format!("{base}/api/tasks/{t_owner}/assign"),
        Some(json!({
            "assignee_kind": "human",
            "assignee_person_id": "owner",
        })),
        Some(&owner),
    );
    assert_eq!(s, 200, "{assigned_owner:?}");
    assert_eq!(assigned_owner["assignee_person_id"], "owner");

    // Owner GET /api/tasks?mine=1 returns only owner's task.
    let (s, owner_mine) = pj(
        "GET",
        &format!("{base}/api/tasks?mine=1"),
        None,
        Some(&owner),
    );
    assert_eq!(s, 200, "{owner_mine:?}");
    let owner_mine_ids: Vec<&str> = owner_mine["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["task_id"].as_str())
        .collect();
    assert!(owner_mine_ids.contains(&t_owner.as_str()));
    assert!(!owner_mine_ids.contains(&t_mia.as_str()));

    // Owner can query Mia's tasks via assignee_person_id.
    let (s, mia_by_owner) = pj(
        "GET",
        &format!("{base}/api/tasks?assignee_person_id={}", mia.person_id),
        None,
        Some(&owner),
    );
    assert_eq!(s, 200, "{mia_by_owner:?}");
    let mia_by_owner_ids: Vec<&str> = mia_by_owner["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["task_id"].as_str())
        .collect();
    assert_eq!(mia_by_owner_ids, vec![t_mia.as_str()]);

    // Member REST /api/tasks?mine=1 stays forbidden (security boundary preserved).
    let (s_forb, forb_body) = pj(
        "GET",
        &format!("{base}/api/tasks?mine=1"),
        None,
        Some(&mia.token),
    );
    assert_eq!(s_forb, 403, "{forb_body:?}");
    assert_eq!(forb_body["code"], "member_route_forbidden");

    // Member MCP list_tasks(mine=true) returns Mia's "내 할일" only.
    let m_list = mcp_tool(
        &base,
        &mia.token,
        "list_tasks",
        json!({"project_id": "peers-bridge", "mine": true}),
    );
    tool_ok(&m_list, "member list_tasks mine");
    let m_mine_ids: Vec<&str> = m_list["result"]["structuredContent"]["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["task_id"].as_str())
        .collect();
    assert_eq!(m_mine_ids, vec![t_mia.as_str()]);

    // Member MCP next_task skips human-assigned tasks (both Mia's and owner's).
    let m_next = mcp_tool(
        &base,
        &mia.token,
        "next_task",
        json!({"project_id": "peers-bridge"}),
    );
    tool_ok(&m_next, "member next_task");
    let m_actionable: Vec<&str> = m_next["result"]["structuredContent"]["actionable_tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["task_id"].as_str())
        .collect();
    assert!(!m_actionable.contains(&t_mia.as_str()));
    assert!(!m_actionable.contains(&t_owner.as_str()));
    assert!(m_actionable.contains(&t_free.as_str()));

    // Member MCP claim_task rejects claiming human-assigned tasks.
    for tid in [&t_mia, &t_owner] {
        let claim = mcp_tool(
            &base,
            &mia.token,
            "claim_task",
            json!({"task_id": tid, "status": "running"}),
        );
        let err = tool_err(&claim, "member claim human task");
        assert!(
            err.contains("human") || err.contains("사람"),
            "expected human-assigned conflict error, got: {err}"
        );
    }

    // Member MCP create_task allows self-assigned human proposal, rejects assigning to owner.
    let prop_ok = mcp_tool(
        &base,
        &mia.token,
        "create_task",
        json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "내 제안 할일",
            "assignee_kind": "human",
            "assignee_person_id": mia.person_id,
        }),
    );
    tool_ok(&prop_ok, "member create self human proposal");
    let prop_id = prop_ok["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        prop_ok["result"]["structuredContent"]["assignee_person_id"],
        mia.person_id
    );

    let prop_other = mcp_tool(
        &base,
        &mia.token,
        "create_task",
        json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "남에게 맡기기 시도",
            "assignee_kind": "human",
            "assignee_person_id": "owner",
        }),
    );
    assert!(tool_err(&prop_other, "member assign proposal to owner").contains("themselves"));

    // Member MCP update_task on own proposal allows clearing/self-assign and blocks others.
    let upd_other = mcp_tool(
        &base,
        &mia.token,
        "update_task",
        json!({
            "task_id": prop_id,
            "assignee_person_id": "owner",
        }),
    );
    assert!(tool_err(&upd_other, "member update proposal to owner").contains("themselves"));

    let upd_clear = mcp_tool(
        &base,
        &mia.token,
        "update_task",
        json!({
            "task_id": prop_id,
            "assignee_person_id": Value::Null,
        }),
    );
    tool_ok(&upd_clear, "member clear proposal human assignee");
    assert!(upd_clear["result"]["structuredContent"]["assignee_person_id"].is_null());

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn member_overlaps_never_leak_unshared_project_or_other_unapproved_proposal() {
    let (hub, mia) = setup_member_hub(&["peers-bridge"]);
    let bob = invite_member(&hub, "Bob Member", &["peers-bridge"]);
    let base = hub.base.clone();

    let shared_mia_task = create_task_in(&hub, "peers-bridge", "api", "미아 공유 작업");
    let shared_bob_task = create_task_in(&hub, "peers-bridge", "api", "밥 공유 작업");
    let secret_same_area_task = create_task_in(
        &hub,
        &hub.hidden_project,
        &hub.hidden_area,
        &format!("{SENTINEL} 비밀 작업"),
    );
    let bob_unapproved_proposal = create_task_in(
        &hub,
        "peers-bridge",
        "api",
        &format!("{SENTINEL} 미승인 제안"),
    );

    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        // Force an unshared-project task to carry the exact same area_id string (`api`)
        // to prove member overlap filtering checks allowed_projects and never relies on FK uniqueness.
        conn.execute("PRAGMA foreign_keys = OFF", []).unwrap();
        conn.execute(
            "UPDATE tasks
             SET area_id = 'api', status = 'running', assignee_id = 'secret-agent', branch = 'secret/branch-94827'
             WHERE task_id = ?1",
            [&secret_same_area_task],
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks
             SET status = 'running', assignee_id = ?1, proposed_by_person_id = ?2, approved_at = NULL, branch = 'prop/bob'
             WHERE task_id = ?3",
            rusqlite::params![&bob.host, &bob.person_id, &bob_unapproved_proposal],
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET branch = 'feat/mia-api' WHERE task_id = ?1",
            [&shared_mia_task],
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET branch = 'feat/bob-api' WHERE task_id = ?1",
            [&shared_bob_task],
        )
        .unwrap();
        conn.execute("PRAGMA foreign_keys = ON", []).unwrap();
    }

    // Mia claims her shared task: neither the unshared project task nor Bob's unapproved proposal may leak.
    let claimed_mia_resp = mcp_tool(
        &base,
        &mia.token,
        "claim_task",
        json!({"task_id": shared_mia_task, "status": "running"}),
    );
    tool_ok(&claimed_mia_resp, "mia claim_task");
    let claimed_mia = &claimed_mia_resp["result"]["structuredContent"];
    assert_eq!(claimed_mia["overlaps"], json!([]));
    assert!(claimed_mia.get("overlap_notice").is_none());
    assert_no_leak(
        "member claim_task overlaps",
        claimed_mia,
        &[SENTINEL, "secret/branch-94827", &secret_same_area_task, &bob_unapproved_proposal],
    );

    // Bob claims his shared task -> non-blocking, sees Mia's shared task, still never sees secret task.
    let claimed_bob_resp = mcp_tool(
        &base,
        &bob.token,
        "claim_task",
        json!({"task_id": shared_bob_task, "status": "running"}),
    );
    tool_ok(&claimed_bob_resp, "bob claim_task");
    let claimed_bob = &claimed_bob_resp["result"]["structuredContent"];
    let bob_overlap_ids: Vec<&str> = claimed_bob["overlaps"]
        .as_array()
        .expect("bob overlaps array")
        .iter()
        .filter_map(|v| v["task_id"].as_str())
        .collect();
    assert!(bob_overlap_ids.contains(&shared_mia_task.as_str()));
    assert!(!bob_overlap_ids.contains(&secret_same_area_task.as_str()));
    assert_no_leak(
        "bob claim_task overlaps",
        claimed_bob,
        &[SENTINEL, "secret/branch-94827", &secret_same_area_task],
    );

    // Mia's heartbeat sees Bob's approved shared task, and still never sees the secret task or Bob's unapproved proposal.
    let hb_mia_resp = mcp_tool(
        &base,
        &mia.token,
        "heartbeat",
        json!({"task_id": shared_mia_task}),
    );
    tool_ok(&hb_mia_resp, "mia heartbeat");
    let hb_mia = &hb_mia_resp["result"]["structuredContent"];
    let mia_overlaps = hb_mia["overlaps"].as_array().expect("mia overlaps array");
    assert_eq!(mia_overlaps.len(), 1, "{mia_overlaps:?}");
    assert_eq!(mia_overlaps[0]["task_id"], json!(shared_bob_task));
    assert_eq!(mia_overlaps[0]["branch"], json!("feat/bob-api"));
    assert!(
        hb_mia["overlap_notice"]
            .as_str()
            .is_some_and(|s| s.contains("같은 영역에서 '밥 공유 작업'를 하고 있어요. 고칠 파일이 겹치지 않는지 먼저 확인하세요.")),
        "{hb_mia:?}"
    );
    assert_no_leak(
        "mia heartbeat overlaps",
        hb_mia,
        &[SENTINEL, "secret/branch-94827", &secret_same_area_task, &bob_unapproved_proposal],
    );

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

#[test]
fn me_session_login_strict_isolation_csrf_logout_and_removal() {
    let hub = setup_hub();
    let base = hub.base.clone();

    // Turn on sign-in so owner endpoints enforce auth.
    let (s, _) = pj(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": true})),
        Some(&hub.owner_token),
    );
    assert_eq!(s, 200);

    // Pair an owner browser session cookie (`teamd_session`).
    let (s, pair) = pj(
        "POST",
        &format!("{base}/api/access/pair"),
        Some(json!({"label": "owner-browser"})),
        Some(&hub.owner_token),
    );
    assert_eq!(s, 201);
    let pair_code = pair["code"].as_str().unwrap();
    let ex_resp = agent()
        .post(&format!("{base}/api/access/exchange"))
        .set("Accept", "application/json")
        .send_json(json!({"code": pair_code, "mode": "browser"}))
        .expect("owner exchange");
    let owner_set_cookie = ex_resp
        .header("set-cookie")
        .expect("owner Set-Cookie")
        .to_string();
    let owner_cookie_kv = owner_set_cookie
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string();
    assert!(owner_cookie_kv.starts_with("teamd_session="));

    // Invite a person with access to `peers-bridge` only (NOT hidden project).
    let (s, inv) = pj(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({"display_name": "Web Member", "project_ids": ["peers-bridge"]})),
        Some(&hub.owner_token),
    );
    assert_eq!(s, 201);
    let person_id = inv["person_id"].as_str().unwrap().to_string();
    let invite_code = inv["code"].as_str().unwrap().to_string();

    // 1. Redeem invite with mode: "web" over HTTPS header -> verify Set-Cookie attributes & DB hash-only.
    let redeem_resp = agent()
        .post(&format!("{base}/join/redeem"))
        .set("Accept", "application/json")
        .set("X-Forwarded-Proto", "https")
        .send_json(json!({"code": invite_code, "mode": "web"}))
        .expect("web redeem");
    assert_eq!(redeem_resp.status(), 200);
    let set_cookie = redeem_resp
        .header("set-cookie")
        .expect("teamd_me_session Set-Cookie")
        .to_string();
    assert!(set_cookie.starts_with("teamd_me_session=pts_"), "{set_cookie}");
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
    assert!(set_cookie.contains("SameSite=Lax"), "{set_cookie}");
    assert!(set_cookie.contains("Path=/api/me"), "{set_cookie}");
    assert!(set_cookie.contains("Max-Age=2592000"), "{set_cookie}");
    assert!(set_cookie.contains("Secure"), "{set_cookie}");
    let me_cookie_kv = set_cookie.split(';').next().unwrap().trim().to_string();
    let raw_me_token = me_cookie_kv
        .strip_prefix("teamd_me_session=")
        .unwrap()
        .to_string();
    let redeem_body: Value = redeem_resp.into_json().unwrap();
    assert_eq!(redeem_body["ok"], true);
    assert_eq!(redeem_body["redirect"], "/me");
    assert_eq!(redeem_body["person"]["person_id"], person_id);
    assert_eq!(redeem_body["person"]["display_name"], "Web Member");
    assert_eq!(
        redeem_body["person"]["allowed_projects"],
        json!(["peers-bridge"])
    );
    assert!(!redeem_body.to_string().contains(&raw_me_token));

    // Confirm plaintext token is NOT stored in DB, only SHA-256 hex hash.
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let stored_hash: String = conn
            .query_row(
                "SELECT token_hash FROM person_sessions WHERE person_id = ?1",
                [&person_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_ne!(stored_hash, raw_me_token);
        assert_eq!(stored_hash, db::hash_token(&raw_me_token));
        let plain_hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM person_sessions WHERE token_hash = ?1",
                [&raw_me_token],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(plain_hits, 0);
    }

    // 2. GET /api/me succeeds with teamd_me_session, returns 401 with owner cookie/token or agent token.
    let (s, me) = pj_headers(
        "GET",
        &format!("{base}/api/me"),
        None,
        None,
        &[("Cookie", &me_cookie_kv)],
    );
    assert_eq!(s, 200, "{me:?}");
    assert_eq!(me["person_id"], person_id);
    assert_eq!(me["display_name"], "Web Member");
    assert_eq!(me["allowed_projects"], json!(["peers-bridge"]));

    // Owner cookie on /api/me -> 401
    let (s, _) = pj_headers(
        "GET",
        &format!("{base}/api/me"),
        None,
        None,
        &[("Cookie", &owner_cookie_kv)],
    );
    assert_eq!(s, 401, "owner teamd_session must get 401 on /api/me");
    // Owner local token on /api/me -> 401
    let (s, _) = pj("GET", &format!("{base}/api/me"), None, Some(&hub.owner_token));
    assert_eq!(s, 401, "owner local token must get 401 on /api/me");
    // Agent bearer token on /api/me -> 401
    let (s, _) = pj(
        "GET",
        &format!("{base}/api/me"),
        None,
        Some(&hub.owner_agent_token),
    );
    assert_eq!(s, 401, "agent bearer token must get 401 on /api/me");

    // 3. teamd_me_session on ALL owner/team/mcp routes -> 401 (indistinguishable from unauthenticated).
    let (anon_status, anon_body) = pj("GET", &format!("{base}/api/tasks"), None, None);
    assert_eq!(anon_status, 401);
    for (method, path) in [
        ("GET", "/api/tasks"),
        ("GET", "/api/overview"),
        ("GET", "/api/projects"),
        ("GET", "/api/people"),
        ("GET", "/api/inbox"),
        ("GET", "/api/team/stream"),
        ("POST", "/mcp"),
    ] {
        let body = (path == "/mcp").then(|| json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
        let (st, resp_body) = pj_headers(
            method,
            &format!("{base}{path}"),
            body,
            None,
            &[("Cookie", &me_cookie_kv)],
        );
        assert_eq!(st, 401, "{method} {path} must reject teamd_me_session with 401: {resp_body:?}");
        assert_eq!(resp_body, anon_body, "{method} {path} 401 body must match unauthenticated");
    }

    // 4a. Cross-site Origin / Sec-Fetch-Site on POST /api/me/logout -> 403.
    let (s, _) = pj_headers(
        "POST",
        &format!("{base}/api/me/logout"),
        Some(json!({})),
        None,
        &[("Cookie", &me_cookie_kv), ("Origin", "https://evil.example")],
    );
    assert_eq!(s, 403, "cross-site Origin must return 403");
    let (s, _) = pj_headers(
        "POST",
        &format!("{base}/api/me/logout"),
        Some(json!({})),
        None,
        &[("Cookie", &me_cookie_kv), ("Sec-Fetch-Site", "cross-site")],
    );
    assert_eq!(s, 403, "cross-site Sec-Fetch-Site must return 403");

    // Origin matching TEAMD_PUBLIC_URL (https://hub.example) is allowed on POST /api/me/logout.
    let logout_resp = agent()
        .post(&format!("{base}/api/me/logout"))
        .set("Accept", "application/json")
        .set("Cookie", &me_cookie_kv)
        .set("Origin", "https://hub.example")
        .send_json(json!({}))
        .expect("logout with public_url origin");
    assert_eq!(logout_resp.status(), 200);
    let clear_cookie = logout_resp
        .header("set-cookie")
        .expect("clearing Set-Cookie")
        .to_string();
    assert!(clear_cookie.contains("teamd_me_session=;"), "{clear_cookie}");
    assert!(clear_cookie.contains("Max-Age=0"), "{clear_cookie}");
    assert!(clear_cookie.contains("Path=/api/me"), "{clear_cookie}");

    // 4b. Logged-out session immediately returns 401 on GET /api/me.
    let (s, _) = pj_headers(
        "GET",
        &format!("{base}/api/me"),
        None,
        None,
        &[("Cookie", &me_cookie_kv)],
    );
    assert_eq!(s, 401, "logged-out session must return 401");

    // 4c. Fresh web session revoked immediately when owner calls remove_person.
    let (s, regen) = pj(
        "POST",
        &format!("{base}/api/people/{person_id}/invite"),
        Some(json!({})),
        Some(&hub.owner_token),
    );
    assert_eq!(s, 201);
    let code2 = regen["code"].as_str().unwrap();
    let redeem2 = agent()
        .post(&format!("{base}/join/redeem"))
        .set("Accept", "application/json")
        .send_json(json!({"code": code2, "mode": "web"}))
        .expect("second web redeem");
    assert_eq!(redeem2.status(), 200);
    let me_cookie_2_full = redeem2.header("set-cookie").unwrap().to_string();
    assert!(!me_cookie_2_full.contains("Secure"), "plain HTTP should omit Secure: {me_cookie_2_full}");
    let me_cookie_2 = me_cookie_2_full.split(';').next().unwrap().trim().to_string();

    let (s, _) = pj_headers(
        "GET",
        &format!("{base}/api/me"),
        None,
        None,
        &[("Cookie", &me_cookie_2)],
    );
    assert_eq!(s, 200);

    let (s, _) = pj(
        "DELETE",
        &format!("{base}/api/people/{person_id}"),
        None,
        Some(&hub.owner_token),
    );
    assert_eq!(s, 200);

    let (s, _) = pj_headers(
        "GET",
        &format!("{base}/api/me"),
        None,
        None,
        &[("Cookie", &me_cookie_2)],
    );
    assert_eq!(s, 401, "removed person's session must immediately return 401");

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}

fn spawn_hub_with_web_dir(web_dir: PathBuf) -> Hub {
    let id = PEOPLE_TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!("teamd_p2_me_test_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let server = TeamServer::bind(ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir.join("teamd.db"),
        seed: true,
        evidence_dir: dir.join("evidence"),
        web_dir: Some(web_dir),
        public_url: Some("https://hub.example".to_string()),
        watchdog_sec: 0,
        github_sync_sec: 0,
        ..ServerConfig::default()
    })
    .expect("bind /me test server");
    let handle = server.serve_in_background();
    let base = format!("http://{}", handle.addr());
    let owner_token = std::fs::read_to_string(dir.join(crate::auth::LOCAL_ACCESS_TOKEN_FILE))
        .unwrap()
        .trim()
        .to_string();
    let owner_agent_token = {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        let raw = format!("pt_owner_{}", generate_random_hex(12));
        let h = db::hash_token(&raw);
        let now = db::now_ms();
        conn.execute(
            "INSERT INTO devices (host_id, display_name, tailscale_ip, token_hash, status, last_seen_at, created_at, person_id)
             VALUES ('owner-agent', 'Owner Agent', NULL, ?1, 'active', ?2, ?2, NULL)",
            rusqlite::params![h, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
             VALUES ('owner-agent', 'owner-agent', 'owner-agent', 'Owner Agent', 'coder', '[]', 1, 1, ?1)",
            [now],
        )
        .unwrap();
        raw
    };
    let hidden_project = "hidden-proj".to_string();
    let hidden_area = "hidden-area".to_string();
    let hidden_task = {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        let now = db::now_ms();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at) VALUES (?1, ?2, 'acme/hidden', ?3)",
            rusqlite::params![hidden_project, format!("Hidden {SENTINEL}"), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, approved_by, approved_at, created_at)
             VALUES (?1, ?2, 'secret', '[\"src/**\"]', 'area/secret', 'human', ?3, ?3)",
            rusqlite::params![hidden_area, hidden_project, now],
        )
        .unwrap();
        let t = db::create_task(
            &conn,
            &json!({
                "project_id": hidden_project,
                "area_id": hidden_area,
                "title": format!("Secret Task {SENTINEL}"),
            }),
        )
        .unwrap();
        t["task_id"].as_str().unwrap().to_string()
    };
    Hub {
        handle,
        base,
        dir,
        owner_token,
        owner_agent_token,
        hidden_project,
        hidden_area,
        hidden_task,
        hidden_thread: String::new(),
    }
}

fn invite_and_login_web(hub: &Hub, name: &str, projects: &[&str]) -> (String, String) {
    let (s, inv) = pj(
        "POST",
        &format!("{}/api/people/invite", hub.base),
        Some(json!({"display_name": name, "project_ids": projects})),
        Some(&hub.owner_token),
    );
    assert_eq!(s, 201, "{inv:?}");
    let person_id = inv["person_id"].as_str().unwrap().to_string();
    let code = inv["code"].as_str().unwrap();
    let redeem_resp = agent()
        .post(&format!("{}/join/redeem", hub.base))
        .set("Accept", "application/json")
        .send_json(json!({"code": code, "mode": "web"}))
        .expect("web redeem");
    assert_eq!(redeem_resp.status(), 200);
    let cookie = redeem_resp
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string();
    (person_id, cookie)
}

#[test]
fn me_api_e2e_flow_guards_devices_handoff_unshare_and_csp() {
    let temp_web_id = PEOPLE_TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let web_dir =
        std::env::temp_dir().join(format!("teamd_me_web_assets_{}_{}", std::process::id(), temp_web_id));
    let _ = std::fs::remove_dir_all(&web_dir);
    std::fs::create_dir_all(&web_dir).unwrap();
    std::fs::write(web_dir.join("me.html"), "<!doctype html><html><body>me</body></html>").unwrap();
    std::fs::write(web_dir.join("me.css"), "body{margin:0}").unwrap();
    std::fs::write(web_dir.join("me.js"), "console.log('me');").unwrap();

    let hub = spawn_hub_with_web_dir(web_dir.clone());
    let base = hub.base.clone();

    let (s, _) = pj(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": true})),
        Some(&hub.owner_token),
    );
    assert_eq!(s, 200);

    // 7. /me, /me.css, /me.js serve strict CSP with NO 'unsafe-inline', and /join has two buttons.
    for (path, expected_ct) in [
        ("/me", "text/html"),
        ("/me.css", "text/css"),
        ("/me.js", "application/javascript"),
    ] {
        let resp = agent().get(&format!("{base}{path}")).call().expect(path);
        assert_eq!(resp.status(), 200);
        let csp = resp
            .header("content-security-policy")
            .expect("CSP header on /me asset");
        assert!(
            !csp.contains("unsafe-inline"),
            "{path} CSP must NOT contain unsafe-inline: {csp}"
        );
        assert!(csp.contains("script-src 'self'"), "{csp}");
        assert!(csp.contains("style-src 'self'"), "{csp}");
        assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
        assert_eq!(resp.header("x-frame-options"), Some("DENY"));
        assert_eq!(resp.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(resp.header("referrer-policy"), Some("no-referrer"));
        assert_eq!(resp.header("cache-control"), Some("no-store"));
        assert!(
            resp.header("content-type")
                .unwrap_or("")
                .contains(expected_ct),
            "{path} unexpected content-type"
        );
    }
    let join_html = agent()
        .get(&format!("{base}/join"))
        .call()
        .expect("GET /join")
        .into_string()
        .unwrap();
    assert!(join_html.contains("웹에서 내 할일 보기"), "{join_html}");
    assert!(join_html.contains("내 에이전트 연결하기"), "{join_html}");
    assert!(join_html.contains("내 에이전트 연결"), "{join_html}");
    assert!(join_html.contains("href=\"/me\""), "{join_html}");
    assert!(join_html.contains("mode: 'web'"), "{join_html}");
    assert!(join_html.contains("/me"), "{join_html}");
    assert!(join_html.contains("#fbfcfe"), "{join_html}");
    assert!(join_html.contains("min-height:44px"), "{join_html}");

    // Invite Alice (shared: peers-bridge) and Bob (shared: peers-bridge, hidden-proj).
    let (alice_id, alice_cookie) = invite_and_login_web(&hub, "Alice", &["peers-bridge"]);
    let (bob_id, bob_cookie) =
        invite_and_login_web(&hub, "Bob", &["peers-bridge", &hub.hidden_project]);

    // Add an extra shared project to verify immediate unshare effect later.
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let now = db::now_ms();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at) VALUES ('temp-share', 'Temp Share', 'acme/temp', ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, approved_by, approved_at, created_at)
             VALUES ('temp-area', 'temp-share', 'temp', '[\"src/**\"]', 'area/temp', 'human', ?1, ?1)",
            [now],
        )
        .unwrap();
    }
    let (s, _) = pj(
        "PUT",
        &format!("{base}/api/people/{alice_id}/projects"),
        Some(json!({"project_ids": ["peers-bridge", "temp-share"]})),
        Some(&hub.owner_token),
    );
    assert_eq!(s, 200);

    // Create tasks: Alice's human task (with hidden dep!), Bob's human task, agent task, temp-share task, Bob's unapproved proposal.
    let alice_task = create_task_in(&hub, "peers-bridge", "api", "Alice web task");
    let bob_task = create_task_in(&hub, "peers-bridge", "api", "Bob web task");
    let agent_task = create_task_in(&hub, "peers-bridge", "api", "Agent task");
    let temp_task = create_task_in(&hub, "temp-share", "temp-area", "Temp unshare task");
    let bob_proposal_id = {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        // Attach hidden dependency to Alice's task so timeline masking is verified.
        conn.execute(
            "UPDATE tasks SET depends_on = ?1, due_at = 1900000000000 WHERE task_id = ?2",
            rusqlite::params![json!([hub.hidden_task]).to_string(), alice_task],
        )
        .unwrap();
        let prop = db::create_task(
            &conn,
            &json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": format!("Bob Secret Proposal {SENTINEL}"),
            }),
        )
        .unwrap();
        let pid = prop["task_id"].as_str().unwrap().to_string();
        conn.execute(
            "UPDATE tasks SET proposed_by_person_id = ?1, approved_at = NULL WHERE task_id = ?2",
            rusqlite::params![bob_id, pid],
        )
        .unwrap();
        pid
    };

    for (tid, pid) in [
        (&alice_task, alice_id.as_str()),
        (&bob_task, bob_id.as_str()),
        (&temp_task, alice_id.as_str()),
    ] {
        let (s, body) = pj(
            "POST",
            &format!("{base}/api/tasks/{tid}/assign"),
            Some(json!({"assignee_kind": "human", "assignee_person_id": pid})),
            Some(&hub.owner_token),
        );
        assert_eq!(s, 200, "{body:?}");
    }
    let (s, _) = pj(
        "POST",
        &format!("{base}/api/tasks/{agent_task}/assign"),
        Some(json!({"assignee_id": "owner-agent"})),
        Some(&hub.owner_token),
    );
    assert_eq!(s, 200);

    // 1. GET /api/me/tasks returns Alice's tasks + Cache-Control: no-store + masked deps + rich fields.
    let list_resp = agent()
        .get(&format!("{base}/api/me/tasks"))
        .set("Accept", "application/json")
        .set("Cookie", &alice_cookie)
        .call()
        .expect("GET /api/me/tasks");
    assert_eq!(list_resp.status(), 200);
    assert_eq!(list_resp.header("cache-control"), Some("no-store"));
    let list_body: Value = list_resp.into_json().unwrap();
    let list_str = list_body.to_string();
    assert!(!list_str.contains(SENTINEL), "sentinel leaked in task list: {list_str}");
    assert!(!list_str.contains(&hub.hidden_task), "hidden task id leaked in task list");
    let listed = list_body["tasks"].as_array().unwrap();
    let listed_ids: Vec<&str> = listed.iter().filter_map(|t| t["task_id"].as_str()).collect();
    assert!(listed_ids.contains(&alice_task.as_str()));
    assert!(listed_ids.contains(&temp_task.as_str()));
    assert!(!listed_ids.contains(&bob_task.as_str()));
    assert!(!listed_ids.contains(&agent_task.as_str()));
    let at = listed
        .iter()
        .find(|t| t["task_id"] == alice_task)
        .expect("alice_task in list");
    assert_eq!(at["assignee_kind"], "human");
    assert_eq!(at["assignee_person_id"], alice_id);
    assert_eq!(at["assignee_name"], "Alice");
    assert_eq!(at["project_id"], "peers-bridge");
    assert!(at["project_name"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(at["due_at"], 1900000000000i64);
    assert!(at.get("block_reason").is_some());
    assert!(at.get("acceptance_criteria").is_some());
    assert!(at.get("version").and_then(Value::as_i64).is_some());
    assert_eq!(at["depends_on"], json!([MASKED_DEP]));

    // 2. Hidden project task & other person's unapproved proposal -> identical 404 with zero leak.
    let (s_ghost, b_ghost) = pj_headers(
        "GET",
        &format!("{base}/api/me/tasks/{GHOST_TASK}"),
        None,
        None,
        &[("Cookie", &alice_cookie)],
    );
    let (s_hid, b_hid) = pj_headers(
        "GET",
        &format!("{base}/api/me/tasks/{}", hub.hidden_task),
        None,
        None,
        &[("Cookie", &alice_cookie)],
    );
    let (s_prop, b_prop) = pj_headers(
        "GET",
        &format!("{base}/api/me/tasks/{bob_proposal_id}"),
        None,
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s_ghost, 404);
    assert_eq!(s_hid, 404);
    assert_eq!(s_prop, 404);
    assert_eq!(b_hid, b_ghost);
    assert_eq!(b_prop, b_ghost);
    assert!(!b_hid.to_string().contains(SENTINEL));
    assert!(!b_prop.to_string().contains(SENTINEL));

    // 3. Status/ownership/reason guards.
    // Another person's task -> 403
    let (s, _) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{bob_task}/status"),
        Some(json!({"status": "running"})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 403, "changing another person's task must return 403");
    // Agent's task -> 403
    let (s, _) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{agent_task}/status"),
        Some(json!({"status": "running"})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 403, "changing agent's task must return 403");
    // Forbidden target statuses -> 403
    for bad_status in ["verified", "done", "cancelled", "human_closed"] {
        let (s, _) = pj_headers(
            "POST",
            &format!("{base}/api/me/tasks/{alice_task}/status"),
            Some(json!({"status": bad_status})),
            None,
            &[("Cookie", &alice_cookie)],
        );
        assert_eq!(s, 403, "setting {bad_status} must return 403");
    }
    // blocked without reason -> 400
    let (s, _) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{alice_task}/status"),
        Some(json!({"status": "blocked", "reason": "   "})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 400, "blocked without reason must return 400");
    // blocked with reason -> 200 and surfaces block_reason in both status response and GET /api/me/tasks
    let (s, blk) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{alice_task}/status"),
        Some(json!({"status": "blocked", "reason": "외부 승인 대기"})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 200, "{blk:?}");
    assert_eq!(blk["task"]["status"], "blocked");
    assert_eq!(blk["task"]["block_reason"], "외부 승인 대기");
    let (s_blk_list, blk_list) = pj_headers(
        "GET",
        &format!("{base}/api/me/tasks"),
        None,
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s_blk_list, 200);
    let blk_task = blk_list["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task_id"] == alice_task)
        .expect("blocked alice_task in list");
    assert_eq!(blk_task["block_reason"], "외부 승인 대기");
    // CAS expected_version mismatch -> 409
    let (s, _) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{alice_task}/status"),
        Some(json!({"status": "running", "expected_version": 1})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 409, "stale expected_version must return 409");

    // 1 (continued). E2E: running -> comments (with 413/400 checks) -> verifying -> owner closes done.
    let (s, run_res) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{alice_task}/status"),
        Some(json!({"status": "running"})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 200, "{run_res:?}");
    assert_eq!(run_res["task"]["status"], "running");

    // Comment length limit (16 KiB -> 413) & empty (400) & disallowed entry_kind (400).
    let (s, _) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{alice_task}/comments"),
        Some(json!({"body": "   "})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 400);
    let (s, _) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{alice_task}/comments"),
        Some(json!({"body": "a".repeat(MAX_COMMENT_BODY_BYTES + 1)})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 413);
    let (s, _) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{alice_task}/comments"),
        Some(json!({"body": "try spoof", "entry_kind": "decision"})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 400);
    let (s, c_res) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{alice_task}/comments"),
        Some(json!({"body": "초안 작성 완료했습니다.", "author": "owner"})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 201, "{c_res:?}");
    assert_eq!(c_res["comment"]["author"], alice_id, "author must be forced to person_id");
    assert_eq!(c_res["comment"]["entry_kind"], "comment");

    // Move to verifying -> stamps person_id + via=me_web.
    let (s, ver_res) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{alice_task}/status"),
        Some(json!({"status": "verifying"})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 200, "{ver_res:?}");
    assert_eq!(ver_res["task"]["status"], "verifying");

    // Detail timeline returns masked deps, Alice's comment, and resolved display names.
    let (s, detail) = pj_headers(
        "GET",
        &format!("{base}/api/me/tasks/{alice_task}"),
        None,
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 200, "{detail:?}");
    assert_eq!(detail["task"]["depends_on"], json!([MASKED_DEP]));
    assert_eq!(detail["task"]["assignee_name"], "Alice");
    assert!(!detail.to_string().contains(SENTINEL));
    let alice_comment = detail["comments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["body"] == "초안 작성 완료했습니다.")
        .expect("alice comment in detail");
    assert_eq!(alice_comment["author_name"], "Alice");
    let alice_audit = detail["audit"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["actor"] == alice_id)
        .expect("alice audit entry in detail");
    assert_eq!(alice_audit["actor_name"], "Alice");
    assert_eq!(detail["actor_names"][&alice_id], "Alice");
    assert_eq!(detail["actor_names"]["human"], "대표");
    assert_eq!(detail["actor_names"]["teamd"], "시스템");

    // 5a. hand-to-my-agent with NO connected device -> clear Korean 400 referencing '내 에이전트 연결' tab.
    let (s, no_dev) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{alice_task}/hand-to-my-agent"),
        Some(json!({})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s, 400, "{no_dev:?}");
    assert!(no_dev["error"].as_str().unwrap_or("").contains("내 에이전트 연결"));

    // 4. POST /api/me/devices allows 5 devices and rejects the 6th.
    let mut alice_devices = Vec::new();
    for i in 1..=5 {
        let (s, dev) = pj_headers(
            "POST",
            &format!("{base}/api/me/devices"),
            Some(json!({"computer_name": format!("Alice Mac {i}")})),
            None,
            &[("Cookie", &alice_cookie)],
        );
        assert_eq!(s, 201, "device #{i} failed: {dev:?}");
        assert!(dev["token"].as_str().unwrap().starts_with(db::MEMBER_TOKEN_PREFIX));
        assert!(dev["mcp_config"]["mcpServers"]["peers-team"].is_object());
        alice_devices.push((
            dev["host_id"].as_str().unwrap().to_string(),
            dev["token"].as_str().unwrap().to_string(),
        ));
    }
    let (s_6th, err_6th) = pj_headers(
        "POST",
        &format!("{base}/api/me/devices"),
        Some(json!({"computer_name": "Alice Mac 6"})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s_6th, 409, "6th device must be rejected: {err_6th:?}");
    assert!(err_6th["error"].as_str().unwrap_or("").contains("5"));

    let (s_devs, devs_body) = pj_headers(
        "GET",
        &format!("{base}/api/me/devices"),
        None,
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s_devs, 200);
    assert_eq!(devs_body["max_devices"], 5);
    assert_eq!(devs_body["devices"].as_array().unwrap().len(), 5);
    assert!(!devs_body.to_string().contains("token_hash"));

    // Create one device for Bob so Alice can be rejected when trying to hand off to Bob's device.
    let (s, bob_dev) = pj_headers(
        "POST",
        &format!("{base}/api/me/devices"),
        Some(json!({"computer_name": "Bob Mac"})),
        None,
        &[("Cookie", &bob_cookie)],
    );
    assert_eq!(s, 201);
    let bob_host = bob_dev["host_id"].as_str().unwrap().to_string();

    // 5b. Alice's OWN agent CANNOT self-approve work Alice marked verifying!
    let (alice_host, alice_agent_tok) = alice_devices[0].clone();
    let self_ev = json!({
        "schema_version": 2,
        "task_id": alice_task,
        "fork_id": "fk_alice_self",
        "idempotency_key": "alice-self-ev-1",
        "assignee_model": "openai/gpt-5",
        "verdict": {
            "fork_id": "fk_alice_self",
            "target_head": "a".repeat(40),
            "decision": "pass",
            "reason": "self approve attempt",
            "producer_model": "anthropic/claude-sonnet-4-5",
            "merge_danger": {"door": "two-way", "blast_radius": "low"},
            "checked_commands": [{"cmd": "cargo test", "exit_code": 0}],
            "artifacts": [{"path": "out.log", "sha256": "b".repeat(64)}]
        },
        "reporter": {"host_id": alice_host, "peer_id": alice_host}
    });
    let (s_self_ev, b_self_ev) = pj(
        "POST",
        &format!("{base}/evidence"),
        Some(self_ev.clone()),
        Some(&alice_agent_tok),
    );
    assert_eq!(s_self_ev, 403, "Alice's own agent must not self-approve unassigned task: {b_self_ev:?}");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let err = crate::mcp::claim::check_independent(&conn, &self_ev, Some(&alice_host), false)
            .expect_err("check_independent must reject device owned by person who marked verifying");
        assert!(matches!(err, DbError::Conflict(_)), "{err}");
    }

    // 5c. hand-to-my-agent rejects another person's device (403).
    let (s_other_dev, _) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{alice_task}/hand-to-my-agent"),
        Some(json!({"host_id": bob_host})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s_other_dev, 403, "hand-to-my-agent must reject other person's device");

    // 5d. hand-to-my-agent succeeds to Alice's own device, records audit, bumps version,
    // and Alice's agent STILL cannot self-approve after handoff.
    let ver_before = ver_res["task"]["version"].as_i64().unwrap();
    let (s_hand, hand_res) = pj_headers(
        "POST",
        &format!("{base}/api/me/tasks/{alice_task}/hand-to-my-agent"),
        Some(json!({"host_id": alice_host})),
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s_hand, 200, "{hand_res:?}");
    assert_eq!(hand_res["ok"], true);
    assert_eq!(hand_res["host_id"], alice_host);
    assert_eq!(hand_res["task"]["assignee_kind"], "agent");
    assert_eq!(hand_res["task"]["assignee_id"], alice_host);
    assert!(hand_res["task"]["version"].as_i64().unwrap() > ver_before);
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let hand_audit: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM task_audit WHERE task_id = ?1 AND event = 'handed_to_agent' AND actor = ?2",
                rusqlite::params![alice_task, alice_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hand_audit, 1);
    }
    // Alice's task (now on her device) still appears in GET /api/me/tasks!
    let (s_list2, list2) = pj_headers(
        "GET",
        &format!("{base}/api/me/tasks"),
        None,
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s_list2, 200);
    assert!(list2["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["task_id"] == alice_task));

    // Even after handoff, Alice's own agent still cannot self-approve (stays verifying + pending_owner_check).
    let (s_self_ev2, b_self_ev2) = pj(
        "POST",
        &format!("{base}/evidence"),
        Some(self_ev.clone()),
        Some(&alice_agent_tok),
    );
    assert_eq!(s_self_ev2, 422, "Alice's own agent must stay pending_owner_check: {b_self_ev2:?}");
    assert_eq!(b_self_ev2["valid"], false, "member evidence must never self-pass: {b_self_ev2:?}");
    assert_eq!(b_self_ev2["pending_owner_check"], true);
    assert_eq!(b_self_ev2["reject_reason"], "member_check_pending");
    assert_eq!(b_self_ev2["task_status"], "verifying");
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let err = crate::mcp::claim::check_independent(&conn, &self_ev, Some(&alice_host), false)
            .expect_err("check_independent must still reject Alice's device after handoff");
        assert!(matches!(err, DbError::Conflict(_)), "{err}");
    }

    // 1 (finish). Owner's independent agent verifies -> verified, then owner closes -> done!
    let owner_ev = json!({
        "schema_version": 2,
        "task_id": alice_task,
        "fork_id": "fk_owner_check",
        "idempotency_key": "owner-check-1",
        "assignee_model": "openai/gpt-5",
        "verdict": {
            "fork_id": "fk_owner_check",
            "target_head": "a".repeat(40),
            "decision": "pass",
            "reason": "independent owner verification passed",
            "producer_model": "anthropic/claude-sonnet-4-5",
            "merge_danger": {"door": "two-way", "blast_radius": "low"},
            "checked_commands": [{"cmd": "cargo test", "exit_code": 0}],
            "artifacts": [{"path": "out.log", "sha256": "c".repeat(64)}]
        },
        "reporter": {"host_id": "owner-agent", "peer_id": "owner-agent"}
    });
    let (s_ov, b_ov) = pj(
        "POST",
        &format!("{base}/evidence"),
        Some(owner_ev),
        Some(&hub.owner_agent_token),
    );
    assert_eq!(s_ov, 200, "owner independent agent should verify: {b_ov:?}");
    assert_eq!(b_ov["task_status"], "verified");

    // Owner closes verified task from the console browser session -> done!
    let (s_pair, pair) = pj(
        "POST",
        &format!("{base}/api/access/pair"),
        Some(json!({"label": "owner-console"})),
        Some(&hub.owner_token),
    );
    assert_eq!(s_pair, 201, "{pair:?}");
    let ex_resp = agent()
        .post(&format!("{base}/api/access/exchange"))
        .set("Accept", "application/json")
        .send_json(json!({"code": pair["code"].as_str().unwrap(), "mode": "browser"}))
        .expect("owner exchange");
    let owner_cookie = ex_resp
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string();
    let (s_done, b_done) = pj_headers(
        "POST",
        &format!("{base}/api/tasks/{alice_task}/transition"),
        Some(json!({"status": "done", "actor": "human"})),
        None,
        &[("Cookie", &owner_cookie), ("Sec-Fetch-Site", "same-origin")],
    );
    assert_eq!(s_done, 200, "{b_done:?}");
    assert_eq!(b_done["status"], "done");

    // 6. Unsharing temp-share immediately removes temp_task from GET /api/me/tasks and returns 404 on detail.
    let (s_unshare, _) = pj(
        "PUT",
        &format!("{base}/api/people/{alice_id}/projects"),
        Some(json!({"project_ids": ["peers-bridge"]})),
        Some(&hub.owner_token),
    );
    assert_eq!(s_unshare, 200);
    let (s_after_unshare, list_after_unshare) = pj_headers(
        "GET",
        &format!("{base}/api/me/tasks"),
        None,
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s_after_unshare, 200);
    assert!(!list_after_unshare["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["task_id"] == temp_task));
    let (s_temp_detail, _) = pj_headers(
        "GET",
        &format!("{base}/api/me/tasks/{temp_task}"),
        None,
        None,
        &[("Cookie", &alice_cookie)],
    );
    assert_eq!(s_temp_detail, 404);

    // Removing Alice immediately blocks the next /api/me/* request with 401.
    let (s_rm, _) = pj(
        "DELETE",
        &format!("{base}/api/people/{alice_id}"),
        None,
        Some(&hub.owner_token),
    );
    assert_eq!(s_rm, 200);
    for (method, path) in [
        ("GET", "/api/me"),
        ("GET", "/api/me/tasks"),
        ("GET", "/api/me/devices"),
    ] {
        let (s_rev, _) = pj_headers(
            method,
            &format!("{base}{path}"),
            None,
            None,
            &[("Cookie", &alice_cookie)],
        );
        assert_eq!(s_rev, 401, "removed person must get 401 on {method} {path}");
    }

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
    let _ = std::fs::remove_dir_all(&web_dir);
}

#[test]
fn me_assets_served_from_embedded_bytes_without_web_dir() {
    let (handle, dir) = spawn_hub();
    let base = format!("http://{}", handle.addr());

    for (path, expected_ct) in [
        ("/me", "text/html"),
        ("/me.css", "text/css"),
        ("/me.js", "application/javascript"),
    ] {
        let resp = agent().get(&format!("{base}{path}")).call().expect(path);
        assert_eq!(resp.status(), 200, "{path}");
        let csp = resp
            .header("content-security-policy")
            .expect("strict ME_CSP header");
        assert_eq!(csp, people::ME_CSP, "{path} CSP mismatch");
        assert!(!csp.contains("unsafe-inline"), "{path}: {csp}");
        assert_eq!(resp.header("cache-control"), Some("no-store"));
        assert_eq!(resp.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(resp.header("x-frame-options"), Some("DENY"));
        assert_eq!(resp.header("referrer-policy"), Some("no-referrer"));
        assert!(
            resp.header("content-type")
                .unwrap_or("")
                .contains(expected_ct),
            "{path} unexpected content-type"
        );
        let body = resp.into_string().unwrap();
        assert!(!body.trim().is_empty(), "{path} body must not be empty");
    }

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn device_mode_join_issues_web_session_cookie_while_keeping_agent_token_isolated() {
    let hub = setup_hub();
    enable_sign_in(&hub);
    let base = hub.base.clone();

    let (s, inv) = pj(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({"display_name": "지민", "project_ids": ["peers-bridge"]})),
        Some(&hub.owner_token),
    );
    assert_eq!(s, 201, "{inv:?}");
    let person_id = inv["person_id"].as_str().unwrap().to_string();
    let code = inv["code"].as_str().unwrap().to_string();

    let redeem_resp = agent()
        .post(&format!("{base}/join/redeem"))
        .set("Accept", "application/json")
        .send_json(json!({
            "code": code,
            "computer_name": "지민 노트북",
        }))
        .expect("device redeem");
    assert_eq!(redeem_resp.status(), 201);
    let set_cookie = redeem_resp
        .header("set-cookie")
        .expect("teamd_me_session cookie on device join")
        .to_string();
    assert!(set_cookie.starts_with("teamd_me_session=pts_"), "{set_cookie}");
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
    assert!(set_cookie.contains("SameSite=Lax"), "{set_cookie}");
    assert!(set_cookie.contains("Path=/api/me"), "{set_cookie}");
    let cookie_kv = set_cookie.split(';').next().unwrap().trim().to_string();

    let body: Value = redeem_resp.into_json().unwrap();
    let agent_token = body["token"].as_str().unwrap().to_string();
    let host_id = body["host_id"].as_str().unwrap().to_string();
    assert_eq!(body["redirect"], "/me");
    assert_eq!(body["web_session_created"], true);
    assert_eq!(body["person_id"], person_id);
    assert!(body["mcp_config"]["mcpServers"]["peers-team"].is_object());

    // Cookie opens GET /api/me (200), while agent bearer token is STILL rejected (401).
    let (s_cookie, me) = pj_headers(
        "GET",
        &format!("{base}/api/me"),
        None,
        None,
        &[("Cookie", &cookie_kv)],
    );
    assert_eq!(s_cookie, 200, "{me:?}");
    assert_eq!(me["person_id"], person_id);
    assert_eq!(me["display_name"], "지민");

    let (s_tok, _) = pj("GET", &format!("{base}/api/me"), None, Some(&agent_token));
    assert_eq!(s_tok, 401, "agent bearer token must remain 401 on GET /api/me");

    // Verify enriched names for human ("대표"), member ("지민"), and device ("지민 노트북").
    let task_id = create_task_in(&hub, "peers-bridge", "api", "Name enrichment test");
    let (s, _) = pj(
        "POST",
        &format!("{base}/api/tasks/{task_id}/assign"),
        Some(json!({"assignee_id": host_id})),
        Some(&hub.owner_token),
    );
    assert_eq!(s, 200);
    {
        let conn = db::connect(&hub.dir.join("teamd.db")).unwrap();
        let _ = db::add_task_comment(&conn, &task_id, "human", "대표 코멘트", None, None, None);
        let _ = db::add_task_comment(&conn, &task_id, &person_id, "지민 코멘트", None, None, None);
    }

    let (s_list, list) = pj_headers(
        "GET",
        &format!("{base}/api/me/tasks"),
        None,
        None,
        &[("Cookie", &cookie_kv)],
    );
    assert_eq!(s_list, 200);
    let t_list = list["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task_id"] == task_id)
        .expect("device task in /api/me/tasks");
    assert_eq!(t_list["assignee_name"], "지민 노트북");

    let (s_det, det) = pj_headers(
        "GET",
        &format!("{base}/api/me/tasks/{task_id}"),
        None,
        None,
        &[("Cookie", &cookie_kv)],
    );
    assert_eq!(s_det, 200, "{det:?}");
    assert_eq!(det["task"]["assignee_name"], "지민 노트북");
    assert_eq!(det["actor_names"][&host_id], "지민 노트북");
    assert_eq!(det["actor_names"][&person_id], "지민");
    assert_eq!(det["actor_names"]["human"], "대표");
    assert_eq!(det["actor_names"]["teamd"], "시스템");
    let c_human = det["comments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["author"] == "human")
        .expect("human comment");
    assert_eq!(c_human["author_name"], "대표");
    let c_jimin = det["comments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["author"] == person_id)
        .expect("jimin comment");
    assert_eq!(c_jimin["author_name"], "지민");

    hub.handle.shutdown();
    let _ = std::fs::remove_dir_all(&hub.dir);
}
