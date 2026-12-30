use super::*;
use crate::auth::AuthMode;
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn start_test_server(seed: bool) -> (ServerHandle, PathBuf) {
    start_test_server_with_auth(seed, AuthConfig::default())
}

fn start_test_server_with_auth(seed: bool, auth: AuthConfig) -> (ServerHandle, PathBuf) {
    let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "teamd_r5_test_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("teamd.db");
    let evidence_dir = dir.join("evidence");

    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path,
        seed,
        evidence_dir,
        web_dir: None,
        public_url: None,
        github_token: None,
        broker_url: None,
        broker_token: None,
        watchdog_sec: 0,
        github_sync_sec: 0,
        require_cross_device: false,
        sse_keepalive_sec: 2,
        trust_proxy_headers: false,
        auth,
        relay_url: None,
        relay_key_file: None,
        ..ServerConfig::default()
    };
    let server = TeamServer::bind(config).expect("bind test server");
    (server.serve_in_background(), dir)
}

fn http_json(
    method: &str,
    url: &str,
    body: Option<Value>,
    bearer: Option<&str>,
) -> (u16, Value) {
    let mut req = ureq::request(method, url).set("Accept", "application/json");
    if let Some(tok) = bearer {
        req = req.set("Authorization", &format!("Bearer {tok}"));
    }
    let resp = match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    };
    match resp {
        Ok(r) => {
            let status = r.status();
            let val: Value = r.into_json().unwrap_or(Value::Null);
            (status, val)
        }
        Err(ureq::Error::Status(status, r)) => {
            let val: Value = r.into_json().unwrap_or(Value::Null);
            (status, val)
        }
        Err(e) => panic!("HTTP {method} {url} failed: {e}"),
    }
}

#[test]
fn thread_comment_notify_wake_alias_reports_attempted_peer() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    let (s, comment) = http_json(
        "POST",
        &format!("{base}/api/threads/THR-03/comments"),
        Some(json!({
            "body": "별칭 wake 요청",
            "author": "human",
            "notify_wake": true,
            "mode": "steer"
        })),
        None,
    );
    assert_eq!(s, 201, "notify_wake comment failed: {comment:?}");
    assert_eq!(comment["wake_attempted_peer"], json!("a1-coder"));
    assert!(comment.get("woken_peer").is_some());
    assert!(comment["woken_peer"].is_null());

    let (s, legacy) = http_json(
        "POST",
        &format!("{base}/api/threads/THR-03/comments"),
        Some(json!({
            "body": "기존 wake 요청",
            "author": "human",
            "notify_last_agent": true,
            "mode": "steer"
        })),
        None,
    );
    assert_eq!(s, 201, "notify_last_agent comment failed: {legacy:?}");
    assert_eq!(legacy["wake_attempted_peer"], json!("a1-coder"));
    assert!(legacy.get("woken_peer").is_some());
    assert!(legacy["woken_peer"].is_null());

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn embedded_html_health_and_seeded_get_endpoints() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // GET / and /web/team.html serve embedded HTML
    for path in ["/", "/team.html", "/web/team.html"] {
        let resp = ureq::get(&format!("{base}{path}")).call().expect("GET html");
        assert_eq!(resp.status(), 200);
        assert!(resp
            .header("Content-Type")
            .unwrap_or("")
            .starts_with("text/html"));
        let html = resp.into_string().unwrap();
        assert!(
            html.contains("peers-team"),
            "expected embedded team.html to contain 'peers-team'"
        );
    }

    // GET /health
    let (status, health) = http_json("GET", &format!("{base}/health"), None, None);
    assert_eq!(status, 200);
    assert_eq!(health["ok"], true);
    assert_eq!(health["engine"], "rust");
    assert_eq!(health["version"], teamd_core::VERSION);

    // GET all primary read endpoints
    let (s, overview) = http_json("GET", &format!("{base}/api/team/overview"), None, None);
    assert_eq!(s, 200);
    assert!(overview.get("projects").is_some());
    assert!(overview.get("kpi").is_some());

    let (s, projects) = http_json("GET", &format!("{base}/api/projects"), None, None);
    assert_eq!(s, 200);
    assert!(!projects["projects"].as_array().unwrap().is_empty());

    let (s, wbs) = http_json("GET", &format!("{base}/api/wbs"), None, None);
    assert_eq!(s, 200);
    assert!(wbs.get("milestones").is_some());

    let (s, inflight_data) = http_json("GET", &format!("{base}/api/inflight"), None, None);
    assert_eq!(s, 200);
    assert!(inflight_data.get("sections").is_some());

    let (s, tasks) = http_json("GET", &format!("{base}/api/tasks"), None, None);
    assert_eq!(s, 200);
    let task_list = tasks["tasks"].as_array().unwrap();
    assert!(!task_list.is_empty());
    let first_task_id = task_list[0]["task_id"].as_str().unwrap();

    let (s, task_detail) =
        http_json("GET", &format!("{base}/api/tasks/{first_task_id}"), None, None);
    assert_eq!(s, 200);
    assert_eq!(task_detail["task_id"], first_task_id);

    let (s, areas) = http_json("GET", &format!("{base}/api/areas"), None, None);
    assert_eq!(s, 200);
    assert!(!areas["areas"].as_array().unwrap().is_empty());

    let (s, inbox) = http_json("GET", &format!("{base}/api/inbox"), None, None);
    assert_eq!(s, 200);
    assert!(inbox.get("items").is_some());
    assert!(inbox.get("total").is_some());

    let (s, threads) = http_json("GET", &format!("{base}/api/threads"), None, None);
    assert_eq!(s, 200);
    assert!(!threads["threads"].as_array().unwrap().is_empty());

    let (s, devices) = http_json("GET", &format!("{base}/api/devices"), None, None);
    assert_eq!(s, 200);
    assert!(!devices["devices"].as_array().unwrap().is_empty());

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn full_crud_device_heartbeat_and_evidence_lifecycle() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // 1. Project CRUD: POST -> PATCH -> DELETE
    let (s, created_proj) = http_json(
        "POST",
        &format!("{base}/api/projects"),
        Some(json!({
            "project_id": "r5-proj",
            "repo": "insightflo/r5-proj",
            "default_branch": "main"
        })),
        None,
    );
    assert_eq!(s, 201);
    assert_eq!(created_proj["project"]["project_id"], "r5-proj");

    let (s, patched_proj) = http_json(
        "PATCH",
        &format!("{base}/api/projects/r5-proj"),
        Some(json!({"drift_warn_n": 30})),
        None,
    );
    assert_eq!(s, 200);
    assert_eq!(patched_proj["project"]["drift_warn_n"], 30);

    let (s, archived) = http_json(
        "DELETE",
        &format!("{base}/api/projects/r5-proj"),
        None,
        None,
    );
    assert_eq!(s, 200);
    assert_eq!(archived["archived"], true);

    // 2. Task CRUD: POST -> PATCH -> assign -> transition
    let (s, created_task) = http_json(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "R5 통합 테스트 작업",
            "priority": "P1"
        })),
        None,
    );
    assert_eq!(s, 201);
    let task_id = created_task["task_id"].as_str().unwrap().to_string();

    let (s, patched_task) = http_json(
        "PATCH",
        &format!("{base}/api/tasks/{task_id}"),
        Some(json!({"priority": "P0"})),
        None,
    );
    assert_eq!(s, 200);
    assert_eq!(patched_task["priority"], "P0");

    let (s, assigned) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/assign"),
        Some(json!({
            "assignee_id": "a1-coder",
            "broker_msg_id": 777
        })),
        None,
    );
    assert_eq!(s, 200);
    assert_eq!(assigned["status"], "dispatched");
    assert_eq!(assigned["assignee_id"], "a1-coder");

    let (s, transitioned) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/transition"),
        Some(json!({"status": "running", "actor": "a1-coder"})),
        None,
    );
    assert_eq!(s, 200);
    assert_eq!(transitioned["status"], "running");

    // 3. Device creation -> Heartbeat (401 without Bearer, 200 with Bearer)
    let (s, dev) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({
            "host_id": "r5-worker",
            "display_name": "R5 Worker",
            "tailscale_ip": "100.64.0.99"
        })),
        None,
    );
    assert_eq!(s, 201);
    let token = dev["token"].as_str().unwrap().to_string();
    assert!(!token.is_empty());

    let (s, _) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": task_id})),
        None,
    );
    assert_eq!(s, 401);

    let (s, hb) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": task_id, "phase": "coding"})),
        Some(&token),
    );
    assert_eq!(s, 200);
    assert_eq!(hb["status"], "running");

    // Hand off to verifying before submitting passing checks from another device.
    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/transition"),
        Some(json!({"status": "verifying", "actor": "a1-coder"})),
        None,
    );
    assert_eq!(s, 200);

    // 4. Evidence ingestion (409 from worker device, then 422 missing merge_danger and 200 valid from verifier device)
    let (s, verifier_dev) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({
            "host_id": "r5-verifier",
            "display_name": "R5 Verifier",
            "tailscale_ip": "100.64.0.100"
        })),
        None,
    );
    assert_eq!(s, 201);
    let verifier_token = verifier_dev["token"].as_str().unwrap().to_string();

    let (s, self_pass) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": task_id,
            "idempotency_key": "r5-ev-self-pass",
            "fork_id": "fork-r5-0",
            "assignee_model": "anthropic/claude-sonnet-4",
            "verdict": {
                "decision": "pass",
                "target_head": "def5678",
                "producer_model": "gemini-2.5-pro",
                "checked_commands": ["cargo test --workspace"],
                "artifacts": ["target/test-report.json"],
                "merge_danger": {
                    "door": "two-way",
                    "blast_radius": "Isolated R5 server integration test"
                }
            }
        })),
        Some(&token),
    );
    assert_eq!(s, 409, "worker device must not pass its own task: {self_pass:?}");

    let (s, rejected) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": task_id,
            "idempotency_key": "r5-ev-reject-1",
            "fork_id": "fork-r5-1",
            "assignee_model": "anthropic/claude-sonnet-4",
            "verdict": {
                "decision": "pass",
                "target_head": "def5678",
                "producer_model": "gemini-2.5-pro"
            }
        })),
        Some(&verifier_token),
    );
    assert_eq!(s, 422);
    assert_eq!(rejected["valid"], false);
    assert_eq!(rejected["reject_reason"], "missing_or_invalid_merge_danger");

    // First invalid verdict blocked the task; move it back to verifying for the valid pass check.
    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/transition"),
        Some(json!({"status": "verifying", "actor": "a1-coder"})),
        None,
    );
    assert_eq!(s, 200);

    let (s, accepted) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": task_id,
            "idempotency_key": "r5-ev-accept-1",
            "fork_id": "fork-r5-2",
            "assignee_model": "anthropic/claude-sonnet-4",
            "verdict": {
                "decision": "pass",
                "target_head": "def5678",
                "producer_model": "gemini-2.5-pro",
                "checked_commands": ["cargo test --workspace"],
                "artifacts": ["target/test-report.json"],
                "merge_danger": {
                    "door": "two-way",
                    "blast_radius": "Isolated R5 server integration test"
                }
            }
        })),
        Some(&verifier_token),
    );
    assert_eq!(s, 200, "unexpected evidence response: {accepted:?}");
    assert_eq!(accepted["valid"], true);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cors_options_and_sse_stream_receive_broadcast() {
    let (handle, dir) = start_test_server(true);
    let addr = handle.addr();

    // OPTIONS /api/projects returns 204 with CORS headers including PATCH, DELETE
    let mut opt_conn = TcpStream::connect(addr).expect("connect OPTIONS");
    opt_conn
        .write_all(b"OPTIONS /api/projects HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    opt_conn.flush().unwrap();
    let mut opt_reader = BufReader::new(opt_conn);
    let mut header_block = String::new();
    loop {
        let mut line = String::new();
        let n = opt_reader.read_line(&mut line).unwrap();
        if n == 0 || line == "\r\n" {
            break;
        }
        header_block.push_str(&line);
    }
    assert!(header_block.starts_with("HTTP/1.1 204 No Content\r\n"));
    assert!(header_block.contains("Access-Control-Allow-Origin: *\r\n"));
    assert!(header_block.contains("PATCH"));
    assert!(header_block.contains("DELETE"));

    // GET /api/team/stream returns text/event-stream and receives mutation broadcast
    let mut sse_conn = TcpStream::connect(addr).expect("connect SSE");
    sse_conn
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    sse_conn
        .write_all(b"GET /api/team/stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    sse_conn.flush().unwrap();

    let mut reader = BufReader::new(sse_conn);
    let mut saw_ct = false;
    let mut saw_connected = false;
    for _ in 0..30 {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.to_ascii_lowercase().contains("text/event-stream") {
            saw_ct = true;
        }
        if line == ": connected\n" {
            saw_connected = true;
            break;
        }
    }
    assert!(saw_ct, "expected text/event-stream header");
    assert!(saw_connected, "expected initial ': connected' SSE comment");

    // Trigger a mutation to verify live SSE delivery
    let base = format!("http://{addr}");
    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/projects"),
        Some(json!({"project_id": "sse-proj", "repo": "insightflo/sse-proj"})),
        None,
    );
    assert_eq!(s, 201);

    let mut data_line = String::new();
    for _ in 0..15 {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.starts_with("data:") {
            data_line = line;
            break;
        }
    }
    let payload: Value =
        serde_json::from_str(data_line.trim_start_matches("data:").trim()).unwrap();
    assert_eq!(payload["reason"], "project_created");
    assert_eq!(payload["project_id"], "sse-proj");

    drop(reader);
    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn web_dir_override_serves_custom_html() {
    let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "teamd_r5_webdir_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let custom_web = dir.join("web");
    std::fs::create_dir_all(&custom_web).unwrap();
    std::fs::write(custom_web.join("team.html"), "<html>override-ui</html>").unwrap();

    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir.join("teamd.db"),
        seed: false,
        evidence_dir: dir.join("evidence"),
        web_dir: Some(custom_web),
        watchdog_sec: 0,
        ..ServerConfig::default()
    };
    let handle = TeamServer::bind(config)
        .expect("bind override server")
        .serve_in_background();
    let resp = ureq::get(&format!("http://{}/", handle.addr()))
        .call()
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.header("X-Frame-Options"), Some("DENY"));
    assert_eq!(resp.header("X-Content-Type-Options"), Some("nosniff"));
    assert_eq!(resp.header("Referrer-Policy"), Some("no-referrer"));
    assert_eq!(
        resp.header("Content-Security-Policy"),
        Some(routes_get::CONSOLE_CSP)
    );
    assert_eq!(resp.into_string().unwrap(), "<html>override-ui</html>");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The arguments are the example of docs/mcp-guide.md, plus the usage fields.
#[test]
fn evidence_sent_as_the_mcp_tool_describes_it_verifies_the_task() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());
    let (_, task) = http_json(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({"title": "Docs", "project_id": "peers-bridge", "area_id": "docs", "status": "verifying"})),
        None,
    );
    let task_id = task["task_id"].as_str().unwrap();
    let (_, issued) = http_json("POST", &format!("{base}/api/devices/mcp-token"), Some(json!({})), None);
    let (status, answer) = http_json(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "submit_evidence", "arguments": {
                "task_id": task_id,
                "fork_id": "fork-01",
                "target_head": "abcdef1234567890abcdef1234567890abcdef12",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "coder_model": "cognition/devin-coder",
                "reason": "Independent verifier reproduced the checks.",
                "checked_commands": ["cargo test --workspace"],
                "artifacts": [{"type": "test-log", "path": "artifacts/test.log"}],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
                "input_tokens": 1200,
                "output_tokens": 300,
                "cost_usd": 0.25,
            }},
        })),
        issued["token"].as_str(),
    );
    assert_eq!(status, 200);
    let result = &answer["result"]["structuredContent"];
    assert_eq!(result["reject_reason"], Value::Null, "{answer:?}");
    assert_eq!(result["task_status"], "verified");

    let (_, stored) = http_json("GET", &format!("{base}/api/tasks/{task_id}/evidence"), None, None);
    let stored = &stored["evidence"][0];
    assert_eq!(stored["producer_model"], "google/gemini-verifier");
    assert_eq!(stored["telemetry"]["input_tokens"], 1200);
    assert_eq!(stored["telemetry"]["cost_usd"], 0.25);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn slow_github_sync_does_not_block_other_requests() {
    let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "teamd_github_stall_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Hold the first GitHub request open until the hub has been probed.
    let github = TcpListener::bind("127.0.0.1:0").unwrap();
    let github_url = format!("http://{}", github.local_addr().unwrap());
    let (reached_tx, reached_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let github_thread = thread::spawn(move || {
        let (mut stream, _) = github.accept().unwrap();
        let _ = HttpRequest::parse(&mut stream);
        reached_tx.send(()).unwrap();
        let _ = release_rx.recv();
        let _ = HttpResponse::json(404, json!({"message": "Branch not found"})).write_to(&mut stream);
    });

    let mut server = TeamServer::bind(ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir.join("teamd.db"),
        seed: true,
        evidence_dir: dir.join("evidence"),
        watchdog_sec: 0,
        github_sync_sec: 0,
        ..ServerConfig::default()
    })
    .expect("bind test server");
    Arc::get_mut(&mut server.state)
        .expect("server not started yet")
        .github_client = Some(GitHubClient::new("ghp_test", github_url, 30));
    let handle = server.serve_in_background();
    let base = format!("http://{}", handle.addr());

    let sync_url = format!("{base}/api/projects/peers-bridge/sync-github");
    let sync = thread::spawn(move || http_json("POST", &sync_url, Some(json!({})), None));
    reached_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("sync reached GitHub");
    let probes: Vec<bool> = ["/health", "/api/team/overview"]
        .iter()
        .map(|path| {
            ureq::get(&format!("{base}{path}"))
                .timeout(Duration::from_secs(5))
                .call()
                .is_ok()
        })
        .collect();
    release_tx.send(()).unwrap();
    assert_eq!(probes, [true, true], "hub stalled while GitHub was slow");

    // The sync itself still finishes and saves through its own connection.
    let (status, synced) = sync.join().unwrap();
    assert_eq!(status, 200, "{synced:?}");
    assert!(synced["synced_areas"].as_i64().unwrap_or(0) >= 1, "{synced:?}");

    github_thread.join().unwrap();
    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Demo hub connected to a stand-in for GitHub that lists `pulls` for every repository.
fn hub_with_github(pulls: Arc<Mutex<Vec<Value>>>) -> (ServerHandle, PathBuf) {
    let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!("teamd_github_{}_{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let github = TcpListener::bind("127.0.0.1:0").unwrap();
    let github_url = format!("http://{}", github.local_addr().unwrap());
    thread::spawn(move || {
        for stream in github.incoming() {
            let Ok(mut stream) = stream else { break };
            let Ok(req) = HttpRequest::parse(&mut stream) else { continue };
            let is_list = req.path.ends_with("/pulls") && req.query_param("head").is_none();
            let (status, body) = if is_list {
                let repo = req.path.trim_start_matches("/repos/").trim_end_matches("/pulls");
                let mut listed = pulls.lock().unwrap().clone();
                for pull in &mut listed {
                    pull["head"] = json!({"ref": "fix/x", "repo": {"full_name": repo}});
                }
                (200, json!(listed))
            } else {
                (404, json!({"message": "Not Found"}))
            };
            let _ = HttpResponse::json(status, body).write_to(&mut stream);
        }
    });

    let mut server = TeamServer::bind(ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir.join("teamd.db"),
        seed: true,
        evidence_dir: dir.join("evidence"),
        watchdog_sec: 0,
        ..ServerConfig::default()
    })
    .expect("bind test server");
    Arc::get_mut(&mut server.state)
        .expect("server not started yet")
        .github_client = Some(GitHubClient::new("ghp_test", github_url, 5));
    (server.serve_in_background(), dir)
}

#[test]
fn github_is_synced_without_anyone_asking() {
    let open_pull = json!({"number": 77, "state": "open", "body": "task_id: T-05"});
    let (handle, dir) = hub_with_github(Arc::new(Mutex::new(vec![open_pull])));
    let url = format!("http://{}/api/tasks/T-05", handle.addr());

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut pr_number = Value::Null;
    while pr_number != 77 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
        let (status, task) = http_json("GET", &url, None, None);
        assert_eq!(status, 200, "{task:?}");
        pr_number = task["pr_number"].clone();
    }
    assert_eq!(pr_number, 77);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_task_is_done_only_with_a_passing_check_and_its_merge() {
    let pulls = Arc::new(Mutex::new(Vec::new()));
    let (handle, dir) = hub_with_github(Arc::clone(&pulls));
    let base = format!("http://{}", handle.addr());
    let (ann, bob) = (McpAgent::connect(&base, "ann"), McpAgent::connect(&base, "bob"));
    let work = json!({"title": "Prices", "project_id": "peers-bridge", "area_id": "docs"});
    let task = ann.call("create_task", work).unwrap()["task_id"].as_str().unwrap().to_string();
    let after_sync = || {
        let url = format!("{base}/api/projects/peers-bridge/sync-github");
        let (code, synced) = http_json("POST", &url, Some(json!({})), None);
        assert_eq!(code, 200, "{synced:?}");
        let (_, stored) = http_json("GET", &format!("{base}/api/tasks/{task}"), None, None);
        stored["status"].as_str().unwrap().to_string()
    };
    let try_done = || {
        ann.call("claim_task", json!({"task_id": task, "status": "done"})).unwrap_err()
    };

    ann.call("claim_task", json!({"task_id": task})).unwrap();
    assert!(try_done().contains("when its pull request is merged"));
    ann.call("claim_task", json!({"task_id": task, "status": "verifying"})).unwrap();
    pulls.lock().unwrap().push(json!({
        "number": 12, "state": "closed", "body": format!("task_id: {task}"),
        "merged_at": "2026-01-01T00:00:00Z", "merge_commit_sha": "abcdef1234567890",
    }));
    assert_eq!(after_sync(), "verifying", "a merge does not replace the check");

    bob.call("submit_evidence", passing_check(&task)).unwrap();
    assert!(try_done().contains("done when PR #12 is merged"));
    assert_eq!(after_sync(), "done");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn broker_sync_endpoint_unconfigured_configured_and_error() {
    // 1. Unconfigured broker_url -> 400 {"error": "broker_url not configured"}
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let (s, body) = http_json("POST", &format!("{base}/api/broker/sync"), None, None);
    assert_eq!(s, 400);
    assert_eq!(body["error"], "broker_url not configured");
    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);

    // 2. Configured broker_url with Cloudflare-style /list-peers fallback -> 200 + SSE broadcast
    let mock_listener = TcpListener::bind("127.0.0.1:0").expect("bind mock broker");
    let mock_addr = mock_listener.local_addr().unwrap();
    mock_listener.set_nonblocking(true).unwrap();
    let mock_stop = Arc::new(AtomicBool::new(false));
    let mock_stop_bg = mock_stop.clone();
    let fail_mode = Arc::new(AtomicBool::new(false));
    let fail_bg = fail_mode.clone();

    let mock_thread = thread::spawn(move || {
        while !mock_stop_bg.load(Ordering::Relaxed) {
            match mock_listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    if let Ok(req) = HttpRequest::parse(&mut stream) {
                        let resp = if fail_bg.load(Ordering::Relaxed) {
                            HttpResponse::json(503, json!({"error": "upstream unavailable"}))
                        } else if req.method == "POST" && req.path == "/list-peers" {
                            HttpResponse::json(
                                200,
                                json!({
                                    "peers": [
                                        {"id": "p-sync-1", "alias": "OpenBot-A1-Rep", "role": "coder", "status": "online"}
                                    ]
                                }),
                            )
                        } else {
                            HttpResponse::html(302, b"<html>CF Access</html>")
                        };
                        let _ = resp.write_to(&mut stream);
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir2 = std::env::temp_dir().join(format!(
        "teamd_broker_sync_test_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir2);
    std::fs::create_dir_all(&dir2).unwrap();

    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir2.join("teamd.db"),
        seed: false,
        evidence_dir: dir2.join("evidence"),
        broker_url: Some(format!("http://{mock_addr}")),
        broker_token: Some("Bearer live-tok".to_string()),
        watchdog_sec: 0,
        ..ServerConfig::default()
    };
    let handle2 = TeamServer::bind(config)
        .expect("bind broker-configured server")
        .serve_in_background();
    let base2 = format!("http://{}", handle2.addr());

    let (s, synced) = http_json("POST", &format!("{base2}/api/broker/sync"), None, None);
    assert_eq!(s, 200, "unexpected sync response: {synced:?}");
    assert_eq!(synced["hosts_synced"], 1);
    assert_eq!(synced["members_synced"], 1);
    assert_eq!(synced["total_peers"], 1);

    let (s, devices) = http_json("GET", &format!("{base2}/api/devices"), None, None);
    assert_eq!(s, 200);
    assert_eq!(devices["devices"][0]["host_id"], "openbot-a1");

    // 3. Broker upstream error -> 502
    fail_mode.store(true, Ordering::Relaxed);
    let (s, err_body) = http_json("POST", &format!("{base2}/api/broker/sync"), None, None);
    assert_eq!(s, 502);
    assert!(err_body["error"].as_str().unwrap_or("").contains("503"));

    mock_stop.store(true, Ordering::Relaxed);
    let _ = mock_thread.join();
    handle2.shutdown();
    let _ = std::fs::remove_dir_all(&dir2);
}

#[test]
fn device_onboarding_installer_enroll_heartbeat_and_unregister_flow() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // Pick an existing seeded task_id for heartbeat verification.
    let (s, tasks) = http_json("GET", &format!("{base}/api/tasks"), None, None);
    assert_eq!(s, 200);
    let task_id = tasks["tasks"][0]["task_id"].as_str().unwrap().to_string();

    // 1. POST /api/devices/enroll-token (macOS)
    let (s, tok_resp) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll-token"),
        Some(json!({
            "os": "macos",
            "display_name": "Studio Mac",
            "teamd_url": base,
            "ttl_sec": 1800
        })),
        None,
    );
    assert_eq!(s, 201, "enroll-token failed: {tok_resp:?}");
    let code = tok_resp["code"].as_str().unwrap().to_string();
    assert!(code.starts_with("enr_"));
    assert_eq!(tok_resp["os"], "macos");
    assert_eq!(tok_resp["display_name"], "Studio Mac");
    let installer_url = tok_resp["installer_url"].as_str().unwrap().to_string();
    assert!(installer_url.starts_with("/api/devices/installer?os=macos&code="));
    let one_liner = tok_resp["one_liner"].as_str().unwrap();
    assert!(one_liner.starts_with("curl -fsSL \""));
    assert!(one_liner.ends_with("\" | bash"));

    // 2. GET /api/devices/installer (validates non-destructively + attachment header)
    let inst_resp = ureq::get(&format!("{base}{installer_url}"))
        .call()
        .expect("GET installer");
    assert_eq!(inst_resp.status(), 200);
    assert_eq!(
        inst_resp.header("Content-Type").unwrap_or(""),
        "text/plain; charset=utf-8"
    );
    assert_eq!(
        inst_resp.header("Content-Disposition").unwrap_or(""),
        "attachment; filename=\"install-peers-reporter-macos.sh\""
    );
    let script = inst_resp.into_string().unwrap();
    assert!(script.contains(&code));
    assert!(script.contains("/api/devices/enroll"));
    assert!(script.contains("si.insightflo.peers-team-reporter.plist"));

    // Invalid code returns 404 JSON
    let (s, _) = http_json(
        "GET",
        &format!("{base}/api/devices/installer?os=macos&code=enr_invalid"),
        None,
        None,
    );
    assert_eq!(s, 404);

    // 3. POST /api/devices/enroll (201 + token)
    let (s, enrolled) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({
            "code": code,
            "host_id": "studio-mac-01",
            "tailscale_ip": "100.64.9.10",
            "peer_id": "studio-mac-01-reporter",
            "role": "reporter"
        })),
        None,
    );
    assert_eq!(s, 201, "enroll failed: {enrolled:?}");
    assert_eq!(enrolled["ok"], true);
    assert_eq!(enrolled["host_id"], "studio-mac-01");
    assert_eq!(enrolled["display_name"], "Studio Mac");
    assert_eq!(enrolled["status"], "active");
    let device_token = enrolled["token"].as_str().unwrap().to_string();
    assert!(!device_token.is_empty());

    // 4. Replay POST /api/devices/enroll -> 409 Conflict
    let (s, conflict) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({
            "code": code,
            "host_id": "studio-mac-02"
        })),
        None,
    );
    assert_eq!(s, 409, "expected 409 replay conflict, got {conflict:?}");

    // Used code on GET /api/devices/installer -> 409 Conflict
    let (s, _) = http_json("GET", &format!("{base}{installer_url}"), None, None);
    assert_eq!(s, 409);

    // 5. POST /heartbeat with issued token -> 200
    let (s, hb) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": task_id, "phase": "coding"})),
        Some(&device_token),
    );
    assert_eq!(s, 200, "heartbeat failed: {hb:?}");

    // 6. DELETE /api/devices/<host_id> -> 200 (revoked)
    let (s, del_res) = http_json(
        "DELETE",
        &format!("{base}/api/devices/studio-mac-01"),
        None,
        None,
    );
    assert_eq!(s, 200, "delete failed: {del_res:?}");
    assert_eq!(del_res["ok"], true);
    assert_eq!(del_res["status"], "revoked");
    assert_eq!(del_res["purged"], false);

    // 7. POST /heartbeat with revoked token -> 401
    let (s, _) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": task_id, "phase": "coding"})),
        Some(&device_token),
    );
    assert_eq!(s, 401);

    // 8. POST /api/devices/<host_id>/revoke?purge=1 -> 200 (deleted)
    let (s, purge_res) = http_json(
        "POST",
        &format!("{base}/api/devices/studio-mac-01/revoke?purge=1"),
        Some(json!({})),
        None,
    );
    assert_eq!(s, 200, "purge revoke failed: {purge_res:?}");
    assert_eq!(purge_res["purged"], true);
    assert_eq!(purge_res["status"], "deleted");

    // Unknown host_id -> 404
    let (s, _) = http_json(
        "DELETE",
        &format!("{base}/api/devices/studio-mac-01"),
        None,
        None,
    );
    assert_eq!(s, 404);

    // 9. GET /api/devices/uninstaller for macos, linux, windows
    for (os, expected_file, expected_snippet) in [
        (
            "macos",
            "uninstall-peers-reporter-macos.sh",
            "si.insightflo.peers-team-reporter.plist",
        ),
        (
            "linux",
            "uninstall-peers-reporter-linux.sh",
            "peers-team-reporter.service",
        ),
        (
            "windows",
            "uninstall-peers-reporter-windows.ps1",
            "PeersTeamReporter",
        ),
    ] {
        let uninst = ureq::get(&format!(
            "{base}/api/devices/uninstaller?os={os}&host_id=studio-mac-01"
        ))
        .call()
        .expect("GET uninstaller");
        assert_eq!(uninst.status(), 200);
        assert_eq!(
            uninst.header("Content-Type").unwrap_or(""),
            "text/plain; charset=utf-8"
        );
        assert_eq!(
            uninst.header("Content-Disposition").unwrap_or(""),
            format!("attachment; filename=\"{expected_file}\"")
        );
        let body = uninst.into_string().unwrap();
        assert!(body.contains(expected_snippet));
        assert!(body.contains("studio-mac-01"));
    }

    // Windows & Linux enroll-token one-liner formats
    let (s, win_tok) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll-token"),
        Some(json!({"os": "windows", "display_name": "Win GPU"})),
        None,
    );
    assert_eq!(s, 201);
    assert!(win_tok["one_liner"].as_str().unwrap().starts_with("irm \""));
    assert!(win_tok["one_liner"].as_str().unwrap().ends_with("\" | iex"));

    let win_inst = ureq::get(&format!("{base}{}", win_tok["installer_url"].as_str().unwrap()))
        .call()
        .expect("GET windows installer");
    assert_eq!(win_inst.status(), 200);
    assert_eq!(
        win_inst.header("Content-Disposition").unwrap_or(""),
        "attachment; filename=\"install-peers-reporter-windows.ps1\""
    );
    assert!(win_inst.into_string().unwrap().contains("PeersTeamReporter"));

    let (s, lin_tok) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll-token"),
        Some(json!({"os": "linux", "display_name": "Linux CI"})),
        None,
    );
    assert_eq!(s, 201);
    let lin_inst = ureq::get(&format!("{base}{}", lin_tok["installer_url"].as_str().unwrap()))
        .call()
        .expect("GET linux installer");
    assert_eq!(lin_inst.status(), 200);
    assert_eq!(
        lin_inst.header("Content-Disposition").unwrap_or(""),
        "attachment; filename=\"install-peers-reporter-linux.sh\""
    );
    assert!(lin_inst
        .into_string()
        .unwrap()
        .contains("peers-team-reporter.service"));

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

fn http_json_with_headers(
    method: &str,
    url: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> (u16, Option<String>, Value) {
    let mut req = ureq::request(method, url).set("Accept", "application/json");
    for (k, v) in headers {
        req = req.set(k, v);
    }
    let resp = match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    };
    match resp {
        Ok(r) => {
            let status = r.status();
            let set_cookie = r.header("Set-Cookie").map(str::to_string);
            let val: Value = r.into_json().unwrap_or(Value::Null);
            (status, set_cookie, val)
        }
        Err(ureq::Error::Status(status, r)) => {
            let set_cookie = r.header("Set-Cookie").map(str::to_string);
            let val: Value = r.into_json().unwrap_or(Value::Null);
            (status, set_cookie, val)
        }
        Err(e) => panic!("HTTP {method} {url} failed: {e}"),
    }
}

fn make_cf_jwt(payload: &Value) -> String {
    let header = crate::auth::base64url_encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let body = crate::auth::base64url_encode(&serde_json::to_vec(payload).unwrap());
    let sig = crate::auth::base64url_encode(b"cf-test-sig");
    format!("{header}.{body}.{sig}")
}

#[test]
fn dual_auth_both_mode_password_cloudflare_rate_limit_and_device_exemptions() {
    const JWK_1_JSON: &str = r#"{"keys":[{"kid":"kid-1","kty":"RSA","alg":"RS256","use":"sig","n":"jG_Q9o7AksfVPTfQ2suRe_pBTpxx5vaxITtVtqBJhtooGEOexmJrits48eP6y1EURHrEAd2iX9GATeEnYQLOvq60kDHCyleMQAfBYZjafcGwftKgzOS7OM-iVGflgpSw0bWbWDYsykYRy-nUzSw9YpGFG2ULHamTDhC1sx0GSsc5Wu4DQjLsxYz0_uJ6wgLztBZHv4VY38Y0qm5s7uXLg6MawtnfhoqAiuTcx4xUTNdafTdVGJdjEDe1kGdFXHVwr8QLV3Ra6ISgkP8HnQ6-ubQnggNowq9P_xEB3Q4aNR5Py9P2OkNXAfph7JIBkLsd21nbeOqD1pF8jUGnHabjYw","e":"AQAB"}]}"#;
    const JWT_VALID_K1_STR_AUD: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImtpZC0xIiwidHlwIjoiSldUIn0.eyJpc3MiOiJodHRwczovL2V4YW1wbGUtdGVhbS5jbG91ZGZsYXJlYWNjZXNzLmNvbS8iLCJhdWQiOiJhdWQtdGFnLTEyMzQ1Njc4OTAiLCJlbWFpbCI6Ik93bmVyQEV4YW1wbGUuQ09NIiwiaWF0IjoxNzk5OTk5OTQwLCJleHAiOjE4MDAwMDM2MDB9.V2sAyFGxrw_g60Xex1rFU1vUrwIe8lPMdfIg-qtqJvd7op5NQzzzkIWLPjl2fcWdSegNuVz90vZJBGyggSqgWu1xmF5KVgMx1IHaiSx8PJxH4siTYHqluXauCFwLc2DaIXepTcPQ1VlvvNjYoQxIuBvRxANyx8huV1I1FpxyMvtDn79V_2up0Qz8xeXberO7dITg_cXDj9NOBA_s_AGPx1sGXzoJx1E1wA7i49TjteHkQtESix8ZEINOk-_uojmzJ-bk1Mv8g201qcUqRl4dx7tsYUcyerhbaiBe4-0R59mgnCSF6I9As1MyLMfb5FGmsSR3SgjmoIp3v11j34TdHw";
    const JWT_WRONG_EMAIL: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImtpZC0xIiwidHlwIjoiSldUIn0.eyJpc3MiOiJodHRwczovL2V4YW1wbGUtdGVhbS5jbG91ZGZsYXJlYWNjZXNzLmNvbSIsImF1ZCI6WyJhdWQtdGFnLTEyMzQ1Njc4OTAiXSwiZW1haWwiOiJpbnRydWRlckBleGFtcGxlLmNvbSIsImlhdCI6MTc5OTk5OTk0MCwiZXhwIjoxODAwMDAzNjAwfQ.DkZwFZFe23UoEK97UH7wp3T9ENFKCQy6EsiQLpBQyelk_XrOLX3FmUCwD0ODzz2b1eSaxvum2U5ceOUAoPDTF6KQJFo89Cuxzn8Y0yq-7OK_Ausx5QdkeJN0aoIvZNuRG87uMbQ8KJ3eazC3VZaQcaoJb0rxduHFlTzR_6GqxWIPqKAnC5zu9SJSNKaTzOWmGZNAtYAi7T3FVVoe3QqK0_3wLqK5aKUyitO2c_ONJx6AqQ5q0e59DNGR6JIi8jT5C0lWZDbUULaW2_UWzQOhW2cds9yB2Ffmw0Zp3uSBDbzlC-Xo-J6pO1znW8_D6CNk9zv8b8lWuKRISf2GKNze-A";

    let test_domain = "example-team.cloudflareaccess.com";
    let jwks_url = format!("https://{test_domain}/cdn-cgi/access/certs");
    crate::auth::register_cf_jwks_verifier(
        test_domain,
        Arc::new(crate::auth::CfJwksVerifier::with_fetcher(
            jwks_url,
            Arc::new(|_| Ok(JWK_1_JSON.to_string())),
        )),
    )
    .expect("register mock jwks");

    let pw_hash = crate::auth::hash_password_with_iterations("correct-horse-battery", 1_000);
    let auth = AuthConfig {
        mode: AuthMode::Both,
        admin_user: "admin".to_string(),
        admin_password_hash: Some(pw_hash),
        session_secret: "test-session-secret-0123456789abcdef".to_string(),
        session_ttl_sec: 3600,
        cf_allowed_emails: vec!["owner@example.com".to_string()],
        cf_aud: Some("aud-tag-1234567890".to_string()),
        cf_team_domain: Some(test_domain.to_string()),
    };

    let (handle, dir) = start_test_server_with_auth(true, auth);
    let base = format!("http://{}", handle.addr());

    // 1. Unauthenticated protected endpoints -> 401 with auth metadata
    let (s, _, unauth) = http_json_with_headers("GET", &format!("{base}/api/projects"), None, &[]);
    assert_eq!(s, 401);
    assert_eq!(unauth["error"], "unauthorized");
    assert_eq!(unauth["auth_mode"], "both");
    assert_eq!(unauth["password_enabled"], true);
    assert_eq!(unauth["cloudflare_enabled"], true);

    // SSE stream also gated by human auth
    let (s_sse, _, _) =
        http_json_with_headers("GET", &format!("{base}/api/team/stream"), None, &[]);
    assert_eq!(s_sse, 401);

    // 2. Exempt paths (/health, /, /api/auth/me, /api/devices/uninstaller) return 200
    let (s, _, health) = http_json_with_headers("GET", &format!("{base}/health"), None, &[]);
    assert_eq!(s, 200);
    assert_eq!(health["ok"], true);

    let html_resp = ureq::get(&format!("{base}/")).call().expect("GET /");
    assert_eq!(html_resp.status(), 200);

    let (s, _, me_unauth) =
        http_json_with_headers("GET", &format!("{base}/api/auth/me"), None, &[]);
    assert_eq!(s, 200);
    assert_eq!(me_unauth["authenticated"], false);
    assert_eq!(me_unauth["auth_mode"], "both");
    assert_eq!(me_unauth["password_enabled"], true);
    assert_eq!(me_unauth["cloudflare_enabled"], true);
    assert!(me_unauth["user"].is_null());

    let uninst = ureq::get(&format!("{base}/api/devices/uninstaller?os=macos&host_id=mac1"))
        .call()
        .expect("GET uninstaller exempt");
    assert_eq!(uninst.status(), 200);

    // 3. POST /api/auth/login with wrong password -> 401
    let (s, set_cookie, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "wrong-password"})),
        &[("X-Forwarded-For", "198.51.100.10")],
    );
    assert_eq!(s, 401);
    assert!(set_cookie.is_none());

    // 4. POST /api/auth/login with right password -> 200 + Set-Cookie
    let (s, set_cookie, login_res) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "correct-horse-battery"})),
        &[("X-Forwarded-For", "198.51.100.10")],
    );
    assert_eq!(s, 200, "login failed: {login_res:?}");
    assert_eq!(login_res["ok"], true);
    assert_eq!(login_res["authenticated"], true);
    assert_eq!(login_res["user"], "admin");
    assert_eq!(login_res["provider"], "password");
    let raw_set_cookie = set_cookie.expect("expected Set-Cookie header");
    assert!(raw_set_cookie.starts_with("teamd_session="));
    assert!(raw_set_cookie.contains("HttpOnly"));
    let cookie_pair = raw_set_cookie.split(';').next().unwrap().to_string();

    // 5. Authenticated /api/projects and /api/auth/me with session Cookie -> 200
    let (s, _, projects) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cookie", &cookie_pair)],
    );
    assert_eq!(s, 200);
    assert!(!projects["projects"].as_array().unwrap().is_empty());

    let (s, _, me_pw) = http_json_with_headers(
        "GET",
        &format!("{base}/api/auth/me"),
        None,
        &[("Cookie", &cookie_pair)],
    );
    assert_eq!(s, 200);
    assert_eq!(me_pw["authenticated"], true);
    assert_eq!(me_pw["user"], "admin");
    assert_eq!(me_pw["provider"], "password");

    // 6. POST /api/auth/logout clears cookie and invalidates the session server-side
    let (s, clear_cookie, logout_res) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/logout"),
        None,
        &[("Cookie", &cookie_pair)],
    );
    assert_eq!(s, 200);
    assert_eq!(logout_res["ok"], true);
    assert_eq!(logout_res["authenticated"], false);
    let clear_hdr = clear_cookie.expect("expected clearing Set-Cookie");
    assert!(clear_hdr.starts_with("teamd_session=;"));
    assert!(clear_hdr.contains("Max-Age=0"));

    // Reusing the logged-out cookie is rejected.
    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cookie", &cookie_pair)],
    );
    assert_eq!(s, 401);

    // 7. Cloudflare Access RS256-verified JWT via Cf-Access-Jwt-Assertion header -> 200
    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cf-Access-Jwt-Assertion", JWT_VALID_K1_STR_AUD)],
    );
    assert_eq!(s, 200);

    let (s, _, me_cf) = http_json_with_headers(
        "GET",
        &format!("{base}/api/auth/me"),
        None,
        &[("Cf-Access-Jwt-Assertion", JWT_VALID_K1_STR_AUD)],
    );
    assert_eq!(s, 200);
    assert_eq!(me_cf["authenticated"], true);
    assert_eq!(me_cf["user"], "Owner@Example.COM");
    assert_eq!(me_cf["provider"], "cloudflare");

    // Cloudflare RS256 JWT via CF_Authorization cookie -> 200
    let cf_cookie = format!("CF_Authorization={JWT_VALID_K1_STR_AUD}");
    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cookie", &cf_cookie)],
    );
    assert_eq!(s, 200);

    // Forged / unsigned JWT -> 401 (RS256 signature verification enforced!)
    let now = crate::auth::now_unix_sec();
    let forged_jwt = make_cf_jwt(&json!({
        "email": "owner@example.com",
        "aud": ["aud-tag-1234567890"],
        "iss": "https://example-team.cloudflareaccess.com",
        "exp": now + 600
    }));
    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cf-Access-Jwt-Assertion", &forged_jwt)],
    );
    assert_eq!(s, 401);

    // Disallowed email in valid RS256 CF JWT -> 401
    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cf-Access-Jwt-Assertion", JWT_WRONG_EMAIL)],
    );
    assert_eq!(s, 401);
    let _ = crate::auth::unregister_cf_jwks_verifier(test_domain);

    // 8. Device /heartbeat exempt from human login gate (uses device Bearer token)
    // Log in again to get a fresh session for creating the test task & device.
    let (s, fresh_set_cookie, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "correct-horse-battery"})),
        &[("X-Forwarded-For", "198.51.100.10")],
    );
    assert_eq!(s, 200);
    let active_cookie = fresh_set_cookie
        .expect("expected Set-Cookie header")
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let (s, _, created_task) = http_json_with_headers(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "Auth exempt device heartbeat test",
            "priority": "P1"
        })),
        &[("Cookie", &active_cookie)],
    );
    assert_eq!(s, 201);
    let task_id = created_task["task_id"].as_str().unwrap().to_string();

    let (s, _, dev) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({
            "host_id": "auth-test-worker",
            "display_name": "Auth Test Worker",
            "tailscale_ip": "100.64.9.55"
        })),
        &[("Cookie", &active_cookie)],
    );
    assert_eq!(s, 201);
    let dev_token = dev["token"].as_str().unwrap().to_string();

    // Without Bearer -> 401 (device auth error, not human login gate)
    let (s, _, hb_no_tok) = http_json_with_headers(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": task_id})),
        &[],
    );
    assert_eq!(s, 401);
    assert_eq!(hb_no_tok["error"], "Invalid or revoked device token.");

    // With Bearer (and NO human cookie/CF header) -> 200
    let auth_hdr = format!("Bearer {dev_token}");
    let (s, _, hb_ok) = http_json_with_headers(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": task_id, "phase": "coding"})),
        &[("Authorization", &auth_hdr)],
    );
    assert_eq!(s, 200, "device heartbeat failed: {hb_ok:?}");

    // 9. Rate limiting: 5 failed logins -> 6th returns 429
    for _ in 0..5 {
        let (s, _, _) = http_json_with_headers(
            "POST",
            &format!("{base}/api/auth/login"),
            Some(json!({"username": "admin", "password": "bad"})),
            &[("X-Forwarded-For", "203.0.113.77")],
        );
        assert_eq!(s, 401);
    }
    let (s, _, limited) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "correct-horse-battery"})),
        &[("X-Forwarded-For", "203.0.113.77")],
    );
    assert_eq!(s, 429, "expected 429 rate limit, got {limited:?}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn login_limit_cannot_be_reset_by_client_supplied_proxy_headers() {
    let auth = AuthConfig {
        mode: AuthMode::Password,
        admin_password_hash: Some(crate::auth::hash_password_with_iterations("right-pw", 1_000)),
        ..AuthConfig::default()
    };
    let (handle, dir) = start_test_server_with_auth(false, auth);
    let login_url = format!("http://{}/api/auth/login", handle.addr());

    // The local proxy appends the real client address; everything before it, and
    // CF-Connecting-IP, is whatever the client sent.
    let mut statuses = Vec::new();
    for attempt in 0..6 {
        let forwarded = format!("10.9.8.{attempt}, 203.0.113.9");
        let claimed = format!("192.0.2.{attempt}");
        let (status, _, _) = http_json_with_headers(
            "POST",
            &login_url,
            Some(json!({"username": "admin", "password": "guess"})),
            &[("X-Forwarded-For", &forwarded), ("CF-Connecting-IP", &claimed)],
        );
        statuses.push(status);
    }
    assert_eq!(statuses, [401, 401, 401, 401, 401, 429]);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cloudflare_mode_without_team_domain_rejects_unverifiable_tokens() {
    let auth = AuthConfig {
        mode: AuthMode::Cloudflare,
        cf_allowed_emails: vec!["owner@example.com".to_string()],
        cf_team_domain: None,
        ..AuthConfig::default()
    };
    let (handle, dir) = start_test_server_with_auth(true, auth);
    let forged = make_cf_jwt(&json!({
        "email": "owner@example.com",
        "exp": crate::auth::now_unix_sec() + 600,
    }));
    let (status, _, body) = http_json_with_headers(
        "GET",
        &format!("http://{}/api/projects", handle.addr()),
        None,
        &[("Cf-Access-Jwt-Assertion", &forged)],
    );
    assert_eq!(status, 401, "forged token must not sign in: {body:?}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn other_websites_cannot_use_an_open_hub_through_the_browser() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());
    let (s, _, created) = http_json_with_headers(
        "POST",
        &format!("{base}/api/projects"),
        Some(json!({"project_id": "keep-me", "repo": "acme/keep-me"})),
        &[],
    );
    assert_eq!(s, 201, "{created:?}");

    // Another origin, an opaque origin (sandboxed iframe) and another local port.
    let own_port_elsewhere = "http://localhost:1";
    for origin in ["https://evil.example", "null", own_port_elsewhere] {
        for (method, path) in [
            ("POST", "/api/dev/reset-seed"),
            ("GET", "/api/projects"),
            ("GET", "/api/team/stream"),
            ("POST", "/mcp"),
        ] {
            let body = (method == "POST").then(|| json!({}));
            let (s, _, resp) =
                http_json_with_headers(method, &format!("{base}{path}"), body, &[("Origin", origin)]);
            assert_eq!(s, 403, "{method} {path} from {origin}: {resp:?}");
        }
    }
    let (s, _, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/dev/reset-seed"),
        Some(json!({})),
        &[("Sec-Fetch-Site", "cross-site")],
    );
    assert_eq!(s, 403);

    // The console itself, a console behind a Host-rewriting proxy, and non-browser
    // clients keep working, and nothing was wiped above.
    for headers in [
        vec![("Origin", base.as_str())],
        vec![("Origin", "https://team.example.com"), ("Sec-Fetch-Site", "same-origin")],
        vec![],
    ] {
        let (s, _, projects) =
            http_json_with_headers("GET", &format!("{base}/api/projects/keep-me"), None, &headers);
        assert_eq!(s, 200, "{headers:?}: {projects:?}");
    }
    // Following a link to the console from another site is not an attack.
    let page = ureq::get(&format!("{base}/"))
        .set("Sec-Fetch-Site", "cross-site")
        .call()
        .expect("GET / from a link");
    assert_eq!(page.status(), 200);
    // A page that holds a device token was given access on purpose.
    let (s, _, pong) = http_json_with_headers(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
        &[("Origin", "https://agent.example"), ("Authorization", "Bearer dev-token-a1-demo")],
    );
    assert_eq!(s, 200, "{pong:?}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_heartbeat_without_a_task_keeps_the_device_online() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());
    let (s, dev) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "idle-box", "display_name": "Idle box"})),
        None,
    );
    assert_eq!(s, 201);
    let token = dev["token"].as_str().unwrap();
    let last_seen = || {
        let (_, all) = http_json("GET", &format!("{base}/api/devices"), None, None);
        let devices = all["devices"].as_array().unwrap().clone();
        devices.iter().find(|d| d["host_id"] == "idle-box").unwrap()["last_seen_at"].clone()
    };
    assert!(last_seen().is_null());

    // An idle machine has no task to report, only itself.
    let beat = Some(json!({"peer_id": "idle-box-reporter", "phase": "online"}));
    let (s, resp) = http_json("POST", &format!("{base}/heartbeat"), beat.clone(), Some(token));
    assert_eq!(s, 200, "{resp:?}");
    assert_eq!(resp["host_id"], "idle-box");
    let first = last_seen().as_i64().expect("the device is online now");

    // A report about a task the hub does not know still shows that the machine is up.
    std::thread::sleep(Duration::from_millis(5));
    let (s, _) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": "no-such-task"})),
        Some(token),
    );
    assert_eq!(s, 404);
    assert!(last_seen().as_i64().unwrap() > first);

    let (s, _) = http_json("POST", &format!("{base}/heartbeat"), beat, Some("pt_wrong"));
    assert_eq!(s, 401);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auth_mode_none_me_endpoint_returns_local_authenticated() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());

    let (s, _, me) = http_json_with_headers("GET", &format!("{base}/api/auth/me"), None, &[]);
    assert_eq!(s, 200);
    assert_eq!(me["authenticated"], true);
    assert_eq!(me["auth_mode"], "none");
    assert_eq!(me["password_enabled"], false);
    assert_eq!(me["cloudflare_enabled"], false);
    assert_eq!(me["user"], "local");
    assert_eq!(me["provider"], "none");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_streamable_http_and_token_endpoint_and_auth_guards() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // 1. POST /api/devices/mcp-token issues device Bearer token & safe snippets
    let (s, _, bad_url) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"display_name": "evil", "teamd_url": "http://x.com/'$(id)'"})),
        &[],
    );
    assert_eq!(s, 400, "disallowed URL chars must fail: {bad_url:?}");

    let (s, _, issued) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"display_name": "Win Claude", "teamd_url": base})),
        &[],
    );
    assert_eq!(s, 201, "mcp-token issue failed: {issued:?}");
    let host_id = issued["host_id"].as_str().unwrap().to_string();
    let token = issued["token"].as_str().unwrap().to_string();
    assert!(host_id.starts_with("mcp-win-claude-"));
    assert_eq!(issued["mcp_url"], format!("{base}/mcp"));
    assert!(issued["snippets"]["claude_code"]
        .as_str()
        .unwrap()
        .contains(&token));
    assert_eq!(issued["tools"].as_array().unwrap().len(), crate::mcp::MCP_TOOL_NAMES.len());

    let auth_hdr = format!("Bearer {token}");

    // 2. GET /mcp -> 405; DELETE /mcp -> 204
    let (s_get, _, _) = http_json_with_headers("GET", &format!("{base}/mcp"), None, &[]);
    assert_eq!(s_get, 405);
    let (s_del, _, _) = http_json_with_headers(
        "DELETE",
        &format!("{base}/mcp"),
        None,
        &[("Authorization", &auth_hdr)],
    );
    assert_eq!(s_del, 204);

    // 3. Invalid Bearer token on /mcp -> 401 even in AuthMode::None
    let (s_bad, _, bad_tok) = http_json_with_headers(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
        &[("Authorization", "Bearer pt_bogus_invalid")],
    );
    assert_eq!(s_bad, 401, "invalid bearer must fail: {bad_tok:?}");

    // 4. initialize + notifications/initialized + tools/list
    let init_http = ureq::post(&format!("{base}/mcp"))
        .set("Content-Type", "application/json")
        .set("Authorization", &auth_hdr)
        .send_json(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}
        }))
        .expect("POST /mcp initialize");
    assert_eq!(init_http.status(), 200);
    let sid = init_http
        .header("Mcp-Session-Id")
        .map(str::to_string)
        .expect("Mcp-Session-Id header missing");
    let init_resp: Value = init_http.into_json().unwrap();
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "peers-team");
    assert_eq!(init_resp["result"]["protocolVersion"], "2025-03-26");

    let (s_notif, _, _) = http_json_with_headers(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})),
        &[("Authorization", &auth_hdr), ("Mcp-Session-Id", &sid)],
    );
    assert_eq!(s_notif, 202);

    let (s, _, list_resp) = http_json_with_headers(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})),
        &[("Authorization", &auth_hdr), ("Mcp-Session-Id", &sid)],
    );
    assert_eq!(s, 200);
    assert_eq!(list_resp["result"]["tools"].as_array().unwrap().len(), crate::mcp::MCP_TOOL_NAMES.len());

    // Verify implicit live heartbeat updated device last_seen_at!
    let (s, _, devs) = http_json_with_headers("GET", &format!("{base}/api/devices"), None, &[]);
    assert_eq!(s, 200);
    let mcp_dev = devs["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["host_id"] == host_id)
        .expect("mcp device must appear in /api/devices");
    assert!(
        mcp_dev["last_seen_at"].as_i64().unwrap_or(0) > 0,
        "MCP call must auto-update device last_seen_at"
    );

    // 5. Call tools: team_overview, list_tasks, next_task, claim_task, heartbeat, open_decision, check_decisions, submit_evidence
    let call_mcp = |id: i64, name: &str, arguments: Value| {
        http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            })),
            &[("Authorization", &auth_hdr), ("Mcp-Session-Id", &sid)],
        )
    };

    let (s, _, ov) = call_mcp(3, "team_overview", json!({}));
    assert_eq!(s, 200);
    assert_eq!(ov["result"]["isError"], false);
    assert!(ov["result"]["structuredContent"]["kpi"].is_object());

    // The seeded open tasks belong to another agent or wait for one, so add a free one.
    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({"title": "free task", "area_id": "docs"})),
        None,
    );
    assert_eq!(s, 201);

    let (s, _, next_r) = call_mcp(4, "next_task", json!({}));
    assert_eq!(s, 200);
    assert_eq!(next_r["result"]["isError"], false);
    let tasks_arr = next_r["result"]["structuredContent"]["actionable_tasks"]
        .as_array()
        .unwrap();
    assert!(!tasks_arr.is_empty());
    let target_tid = tasks_arr[0]["task_id"].as_str().unwrap().to_string();

    let (s, _, claim_r) = call_mcp(
        5,
        "claim_task",
        json!({"task_id": target_tid, "status": "running"}),
    );
    assert_eq!(s, 200);
    assert_eq!(claim_r["result"]["isError"], false);
    assert_eq!(claim_r["result"]["structuredContent"]["status"], "running");

    let (s, _, hb_r) = call_mcp(
        6,
        "heartbeat",
        json!({"task_id": target_tid, "fork_id": "fk_mcp_test", "phase": "coding"}),
    );
    assert_eq!(s, 200);
    assert_eq!(hb_r["result"]["isError"], false);

    let (s, _, dec_r) = call_mcp(
        7,
        "open_decision",
        json!({"title": "MCP 테스트 결단", "body": "진행할까요?", "kind": "decision", "needs_human": true}),
    );
    assert_eq!(s, 200);
    assert_eq!(dec_r["result"]["isError"], false);
    assert_eq!(dec_r["result"]["structuredContent"]["status"], "needs_human");

    let (s, _, chk_r) = call_mcp(8, "check_decisions", json!({"status": "needs_human"}));
    assert_eq!(s, 200);
    assert_eq!(chk_r["result"]["isError"], false);
    assert!(!chk_r["result"]["structuredContent"]["threads"]
        .as_array()
        .unwrap()
        .is_empty());

    let (s, _, ev_r) = call_mcp(
        9,
        "submit_evidence",
        json!({
            "task_id": target_tid,
            "fork_id": "fk_mcp_test",
            "target_head": "abcdef1234567890",
            "decision": "rework",
            "producer_model": "agy/gemini-4-neon-high",
            "coder_model": "devin/swe-2-1-max",
            "reason": "MCP evidence ok",
            "checked_commands": ["cargo test"],
            "merge_danger": {"door": "two-way", "blast_radius": "isolated test"},
            "idempotency_key": "mcp-ev-1"
        }),
    );
    assert_eq!(s, 200);
    assert_eq!(ev_r["result"]["isError"], false, "submit_evidence error: {ev_r:?}");

    // 6. Unknown method (-32601) and unknown tool (-32602)
    let (s, _, m_err) = http_json_with_headers(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({"jsonrpc": "2.0", "id": 10, "method": "no/such/method"})),
        &[("Authorization", &auth_hdr)],
    );
    assert_eq!(s, 200);
    assert_eq!(m_err["error"]["code"], -32601);

    let (s, _, t_err) = call_mcp(11, "does_not_exist", json!({}));
    assert_eq!(s, 200);
    assert_eq!(t_err["error"]["code"], -32602);

    // 7. Malformed JSON -> 400 with -32700
    let raw_bad = ureq::post(&format!("{base}/mcp"))
        .set("Content-Type", "application/json")
        .set("Authorization", &auth_hdr)
        .send_string("{not-json");
    match raw_bad {
        Err(ureq::Error::Status(code, resp)) => {
            assert_eq!(code, 400);
            let v: Value = serde_json::from_str(&resp.into_string().unwrap()).unwrap();
            assert_eq!(v["error"]["code"], -32700);
        }
        other => panic!("expected 400 parse error, got {other:?}"),
    }

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);

    // 8. When password auth is enabled, unauthenticated POST /mcp MUST return 401,
    //    while valid device Bearer token succeeds!
    let pw_hash = crate::auth::hash_password_with_iterations("pw-secret", 1_000);
    let auth = AuthConfig {
        mode: AuthMode::Password,
        admin_user: "admin".to_string(),
        admin_password_hash: Some(pw_hash),
        session_secret: "secret-mcp-auth-test-0123456789abcdef".to_string(),
        session_ttl_sec: 3600,
        cf_allowed_emails: Vec::new(),
        cf_aud: None,
        cf_team_domain: None,
    };
    let (ah, auth_dir) = start_test_server_with_auth(true, auth);
    let abase = format!("http://{}", ah.addr());

    let (s_unauth, _, _) = http_json_with_headers(
        "POST",
        &format!("{abase}/mcp"),
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
        &[],
    );
    assert_eq!(s_unauth, 401);

    let (s_login, set_cookie, _) = http_json_with_headers(
        "POST",
        &format!("{abase}/api/auth/login"),
        Some(json!({"username": "admin", "password": "pw-secret"})),
        &[],
    );
    assert_eq!(s_login, 200);
    let cookie = set_cookie
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let (s_iss, _, iss) = http_json_with_headers(
        "POST",
        &format!("{abase}/api/devices/mcp-token"),
        Some(json!({"display_name": "AuthAgent", "teamd_url": abase})),
        &[("Cookie", &cookie)],
    );
    assert_eq!(s_iss, 201, "auth mcp-token issue failed: {iss:?}");
    let dev_auth = format!("Bearer {}", iss["token"].as_str().unwrap());

    let (s_ok, _, ok_ping) = http_json_with_headers(
        "POST",
        &format!("{abase}/mcp"),
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
        &[("Authorization", &dev_auth)],
    );
    assert_eq!(s_ok, 200, "device bearer /mcp failed: {ok_ping:?}");

    ah.shutdown();
    let _ = std::fs::remove_dir_all(&auth_dir);
}

/// A zero-install agent talking to `/mcp` with its own device token.
struct McpAgent {
    base: String,
    host_id: String,
    token: String,
}

impl McpAgent {
    fn connect(base: &str, name: &str) -> Self {
        let (status, issued) = http_json(
            "POST",
            &format!("{base}/api/devices/mcp-token"),
            Some(json!({"display_name": name})),
            None,
        );
        assert_eq!(status, 201, "{issued:?}");
        Self {
            base: base.to_string(),
            host_id: issued["host_id"].as_str().unwrap().to_string(),
            token: issued["token"].as_str().unwrap().to_string(),
        }
    }

    /// Call one tool: `Ok` with its structured result or `Err` with the error text.
    fn call(&self, tool: &str, arguments: Value) -> Result<Value, String> {
        let (status, resp) = http_json(
            "POST",
            &format!("{}/mcp", self.base),
            Some(json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": tool, "arguments": arguments}
            })),
            Some(&self.token),
        );
        assert_eq!(status, 200, "{resp:?}");
        let result = &resp["result"];
        if result["isError"] == json!(true) {
            return Err(result["content"][0]["text"].as_str().unwrap_or("").to_string());
        }
        Ok(result["structuredContent"].clone())
    }

    fn next_ids(&self) -> Vec<String> {
        let next = self.call("next_task", json!({})).unwrap();
        next["actionable_tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["task_id"].as_str().unwrap().to_string())
            .collect()
    }
}

/// What a browser adds to a request from the console page itself.
const CONSOLE: &[(&str, &str)] = &[("Sec-Fetch-Site", "same-origin")];

fn set_status(base: &str, task_id: &str, status: &str, headers: &[(&str, &str)]) -> (u16, Value) {
    let (code, _, resp) = http_json_with_headers(
        "POST",
        &format!("{base}/api/tasks/{task_id}/transition"),
        Some(json!({"status": status, "actor": "human"})),
        headers,
    );
    (code, resp)
}

/// Arguments of a passing `submit_evidence` for `task_id`.
fn passing_check(task_id: &str) -> Value {
    json!({
        "task_id": task_id,
        "fork_id": format!("fork-{task_id}"),
        "target_head": "abcdef1234567890",
        "decision": "pass",
        "producer_model": "google/gemini-verifier",
        "coder_model": "anthropic/claude-coder",
        "checked_commands": ["make test"],
        "artifacts": ["test.log"],
        "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
    })
}

/// Hub with one approved area `docs`; returns a function that adds a task to it.
fn hub_with_docs_area(base: &str) -> impl Fn(Value) -> String + '_ {
    let post = move |path: &str, body: Value| {
        let (status, resp) = http_json("POST", &format!("{base}{path}"), Some(body), None);
        assert!(status < 300, "{path}: {status} {resp:?}");
        resp
    };
    post("/api/projects", json!({"project_id": "shop", "repo": "acme/shop"}));
    post(
        "/api/areas",
        json!({"area_id": "docs", "project_id": "shop", "name": "docs", "scope_globs": ["docs/**"]}),
    );
    post("/api/areas/docs/approve", json!({"approved_by": "human"}));
    move |extra: Value| {
        let mut body = json!({"project_id": "shop", "area_id": "docs", "title": "a task"});
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let task = post("/api/tasks", body);
        task["task_id"].as_str().unwrap().to_string()
    }
}

#[test]
fn a_task_claimed_by_one_agent_is_not_given_to_another() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let add_task = hub_with_docs_area(&base);
    let first = add_task(json!({}));
    let second = add_task(json!({}));
    let (ann, bob) = (McpAgent::connect(&base, "ann"), McpAgent::connect(&base, "bob"));

    let claimed = ann.call("claim_task", json!({"task_id": first})).unwrap();
    assert_eq!(claimed["status"], "running");
    assert_eq!(claimed["assignee_id"], json!(ann.host_id), "the board shows who works on it");
    assert!(claimed["lease_until"].as_i64().is_some(), "a silent agent must not keep it forever");

    let refused = bob.call("claim_task", json!({"task_id": first})).unwrap_err();
    assert!(refused.contains("already being worked on by ann"), "{refused}");
    assert_eq!(bob.next_ids(), std::slice::from_ref(&second));
    assert_eq!(ann.next_ids()[0], first, "own open work comes first");
    ann.call("claim_task", json!({"task_id": first})).expect("claiming again renews the lease");

    // Once the lease ran out, someone else may take over.
    let conn = db::connect(&dir.join("teamd.db")).unwrap();
    conn.execute("UPDATE tasks SET lease_until = 1 WHERE task_id = ?1", [&first]).unwrap();
    let taken = bob.call("claim_task", json!({"task_id": first})).unwrap();
    assert_eq!(taken["assignee_id"], json!(bob.host_id));

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn returning_a_claimed_task_to_queued_or_requeued_clears_assignee() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let add_task = hub_with_docs_area(&base);
    let task_id = add_task(json!({}));
    let (ann, bob) = (McpAgent::connect(&base, "ann"), McpAgent::connect(&base, "bob"));

    let claimed = ann.call("claim_task", json!({"task_id": task_id})).unwrap();
    assert_eq!(claimed["status"], "running");
    assert_eq!(claimed["assignee_id"], json!(ann.host_id));
    assert!(claimed["lease_until"].as_i64().is_some());

    let conn = db::connect(&dir.join("teamd.db")).unwrap();
    conn.execute("UPDATE tasks SET fork_id = 'fk-prev-run' WHERE task_id = ?1", [&task_id])
        .unwrap();

    // Returning to queued clears assignee_id, lease_until, and fork_id so another agent can claim it.
    let queued = ann
        .call("claim_task", json!({"task_id": task_id, "status": "queued"}))
        .unwrap();
    assert_eq!(queued["status"], "queued");
    assert!(queued["assignee_id"].is_null(), "assignee_id must be cleared: {queued:?}");
    assert!(queued["lease_until"].is_null(), "lease_until must be cleared: {queued:?}");
    assert!(queued["fork_id"].is_null(), "fork_id must be cleared: {queued:?}");

    let row: (Option<String>, Option<i64>, Option<String>) = conn
        .query_row(
            "SELECT assignee_id, lease_until, fork_id FROM tasks WHERE task_id = ?1",
            [&task_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, (None, None, None));
    assert_eq!(bob.next_ids(), std::slice::from_ref(&task_id));

    let bob_claimed = bob.call("claim_task", json!({"task_id": task_id})).unwrap();
    assert_eq!(bob_claimed["status"], "running");
    assert_eq!(bob_claimed["assignee_id"], json!(bob.host_id));

    // Returning to requeued also clears assignee_id, lease_until, and fork_id.
    conn.execute("UPDATE tasks SET fork_id = 'fk-second-run' WHERE task_id = ?1", [&task_id])
        .unwrap();
    let requeued = bob
        .call("claim_task", json!({"task_id": task_id, "status": "requeued"}))
        .unwrap();
    assert_eq!(requeued["status"], "requeued");
    assert!(requeued["assignee_id"].is_null(), "assignee_id must be cleared: {requeued:?}");
    assert!(requeued["lease_until"].is_null(), "lease_until must be cleared: {requeued:?}");
    assert!(requeued["fork_id"].is_null(), "fork_id must be cleared: {requeued:?}");

    let row: (Option<String>, Option<i64>, Option<String>) = conn
        .query_row(
            "SELECT assignee_id, lease_until, fork_id FROM tasks WHERE task_id = ?1",
            [&task_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, (None, None, None));

    let ann_reclaimed = ann.call("claim_task", json!({"task_id": task_id})).unwrap();
    assert_eq!(ann_reclaimed["status"], "running");
    assert_eq!(ann_reclaimed["assignee_id"], json!(ann.host_id));

    // Another agent cannot return a task to queued/requeued in any of:
    // (a) actively running / claimed by another agent
    let err_other_active = bob
        .call("claim_task", json!({"task_id": task_id, "status": "queued"}))
        .unwrap_err();
    assert!(
        err_other_active.contains("assigned or claiming"),
        "expected ownership refusal on running task: {err_other_active}"
    );
    let err_other_requeue = bob
        .call("claim_task", json!({"task_id": task_id, "status": "requeued"}))
        .unwrap_err();
    assert!(
        err_other_requeue.contains("assigned or claiming"),
        "expected ownership refusal on requeued request: {err_other_requeue}"
    );

    // (b) already moved past active work (verifying)
    ann.call("claim_task", json!({"task_id": task_id, "status": "verifying"}))
        .unwrap();
    let err_other_verifying = bob
        .call("claim_task", json!({"task_id": task_id, "status": "queued"}))
        .unwrap_err();
    assert!(
        err_other_verifying.contains("assigned or claiming"),
        "expected ownership refusal on verifying task: {err_other_verifying}"
    );

    // No-op verifying request by another agent does not overwrite the handover marker,
    // so bob remains eligible to verify ann's work.
    let audit_before: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM task_audit WHERE task_id = ?1 AND event = 'transition' AND json_extract(detail, '$.to') = 'verifying'",
            [&task_id],
            |r| r.get(0),
        )
        .unwrap();
    let noop = bob
        .call("claim_task", json!({"task_id": task_id, "status": "verifying"}))
        .unwrap();
    assert_eq!(noop["status"], "verifying");
    let audit_after: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM task_audit WHERE task_id = ?1 AND event = 'transition' AND json_extract(detail, '$.to') = 'verifying'",
            [&task_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(audit_after, audit_before, "no-op verifying must not append a new handover event");
    let bob_check = bob
        .call(
            "submit_evidence",
            json!({
                "task_id": task_id,
                "fork_id": format!("fork-{task_id}"),
                "coder_model": "anthropic/claude-coder",
                "verdict": {
                    "target_head": "abcdef1234567890",
                    "decision": "pass",
                    "producer_model": "google/gemini-verifier",
                    "checked_commands": ["cargo test"],
                    "artifacts": ["test.log"],
                    "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
                }
            }),
        )
        .unwrap();
    assert_eq!(bob_check["task_status"], "verified");

    // (c) human-assigned task to a dedicated computer cannot be queued by another agent
    let (s_dev, dev) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "human-assigned-host", "display_name": "Human Assigned Host"})),
        None,
    );
    assert_eq!(s_dev, 201, "{dev:?}");
    conn.execute(
        "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
         VALUES ('ha-coder', 'human-assigned-host', 'ha-coder', 'HA Coder', 'coder', '[]', 2, 1, ?1)",
        [db::now_ms()],
    )
    .unwrap();
    let t_human = add_task(json!({"status": "queued"}));
    let (sa, sa_body) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_human}/assign"),
        Some(json!({"assignee_id": "ha-coder"})),
        None,
    );
    assert_eq!(sa, 200, "{sa_body:?}");
    let err_human_assigned = ann
        .call("claim_task", json!({"task_id": t_human, "status": "queued"}))
        .unwrap_err();
    assert!(
        err_human_assigned.contains("assigned or claiming"),
        "expected ownership refusal on human-assigned task: {err_human_assigned}"
    );

    // Handover without claiming does not clear the prior worker's disqualification.
    let carol = McpAgent::connect(&base, "carol");
    let t_no_claim_ho = add_task(json!({"status": "queued"}));
    ann.call("claim_task", json!({"task_id": t_no_claim_ho})).unwrap();
    ann.call("claim_task", json!({"task_id": t_no_claim_ho, "status": "queued"}))
        .unwrap();
    // bob moves it to verifying without claiming/working on it.
    bob.call("claim_task", json!({"task_id": t_no_claim_ho, "status": "verifying"}))
        .unwrap();
    let ann_err = ann
        .call(
            "submit_evidence",
            json!({
                "task_id": t_no_claim_ho,
                "fork_id": format!("fork-{t_no_claim_ho}"),
                "coder_model": "anthropic/claude-coder",
                "verdict": {
                    "target_head": "abcdef1234567890",
                    "decision": "pass",
                    "producer_model": "google/gemini-verifier",
                    "checked_commands": ["cargo test"],
                    "artifacts": ["test.log"],
                    "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
                }
            }),
        )
        .unwrap_err();
    assert!(!ann_err.is_empty(), "prior worker must stay disqualified after handover without claim");
    let bob_err = bob
        .call(
            "submit_evidence",
            json!({
                "task_id": t_no_claim_ho,
                "fork_id": format!("fork-{t_no_claim_ho}"),
                "coder_model": "anthropic/claude-coder",
                "verdict": {
                    "target_head": "abcdef1234567890",
                    "decision": "pass",
                    "producer_model": "google/gemini-verifier",
                    "checked_commands": ["cargo test"],
                    "artifacts": ["test.log"],
                    "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
                }
            }),
        )
        .unwrap_err();
    assert!(!bob_err.is_empty(), "handover actor must remain disqualified");
    let carol_ok = carol
        .call(
            "submit_evidence",
            json!({
                "task_id": t_no_claim_ho,
                "fork_id": format!("fork-{t_no_claim_ho}"),
                "coder_model": "anthropic/claude-coder",
                "verdict": {
                    "target_head": "abcdef1234567890",
                    "decision": "pass",
                    "producer_model": "google/gemini-verifier",
                    "checked_commands": ["cargo test"],
                    "artifacts": ["test.log"],
                    "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
                }
            }),
        )
        .unwrap();
    assert_eq!(carol_ok["task_status"], "verified");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn next_task_and_claims_respect_dependencies_closed_tasks_and_assignments() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let add_task = hub_with_docs_area(&base);
    let (ann, bob) = (McpAgent::connect(&base, "ann"), McpAgent::connect(&base, "bob"));
    let done_first = add_task(json!({"title": "schema"}));
    let later = add_task(json!({"title": "endpoint", "depends_on": [done_first]}));
    let urgent = add_task(json!({"title": "hotfix", "priority": "P0"}));

    let next = ann.call("next_task", json!({})).unwrap();
    assert_eq!(ann.next_ids(), [urgent.clone(), done_first.clone()], "{next:?}");
    assert_eq!(next["waiting_tasks"][0]["task_id"], json!(later));
    let early = ann.call("claim_task", json!({"task_id": later})).unwrap_err();
    assert!(early.contains(&format!("{done_first} (queued)")), "{early}");

    let (s, _) = set_status(&base, &done_first, "done", CONSOLE);
    assert_eq!(s, 200);
    let closed = ann.call("claim_task", json!({"task_id": done_first})).unwrap_err();
    assert!(closed.contains("is closed (done)"), "{closed}");

    // A person can assign work to a zero-install agent, and it stays with that agent.
    let (s, assigned) = http_json(
        "POST",
        &format!("{base}/api/tasks/{later}/assign"),
        Some(json!({"assignee_id": bob.host_id, "actor": "human"})),
        None,
    );
    assert_eq!(s, 200, "{assigned:?}");
    assert_eq!(bob.next_ids(), [later.clone(), urgent.clone()]);
    assert_eq!(ann.next_ids(), std::slice::from_ref(&urgent));
    let taken = ann.call("claim_task", json!({"task_id": later})).unwrap_err();
    assert!(taken.contains("is assigned to bob"), "{taken}");
    bob.call("claim_task", json!({"task_id": later})).unwrap();

    let one = bob.call("next_task", json!({"limit": 1})).unwrap();
    assert_eq!(one["actionable_tasks"].as_array().unwrap().len(), 1);
    assert_eq!(one["actionable_total"], 2);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_agent_cannot_finish_its_own_task_by_any_route() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let task = hub_with_docs_area(&base)(json!({}));
    let ann = McpAgent::connect(&base, "ann");
    ann.call("claim_task", json!({"task_id": task})).unwrap();
    let status = || {
        let (_, stored) = http_json("GET", &format!("{base}/api/tasks/{task}"), None, None);
        stored["status"].as_str().unwrap().to_string()
    };

    for finished in ["done", "verified", "human_closed"] {
        let args = json!({"task_id": task, "status": finished, "actor": "human"});
        let refused = ann.call("claim_task", args.clone()).expect_err(finished);
        let compact = json!({"name": "claim_task", "arguments": args});
        assert_eq!(ann.call("team_call_tool", compact), Err(refused));

        let bearer = format!("Bearer {}", ann.token);
        let local = format!("Bearer {}", read_local_token(&dir));
        let callers: [&[(&str, &str)]; 4] = [
            &[],
            &[("Authorization", &bearer)],
            &[("Authorization", &local)],
            &[("Authorization", &local), ("Sec-Fetch-Site", "same-origin")],
        ];
        for headers in callers {
            let (code, refused) = set_status(&base, &task, finished, headers);
            assert_eq!((code, &refused["code"]), (403, &json!("agent_cannot_finish")), "{headers:?}");
        }
        let (code, refused) = http_json(
            "POST",
            &format!("{base}/api/tasks"),
            Some(json!({"area_id": "docs", "title": "made up", "status": finished})),
            None,
        );
        assert_eq!((code, &refused["code"]), (403, &json!("agent_cannot_finish")));
    }
    let own_pass = ann.call("submit_evidence", passing_check(&task)).unwrap_err();
    assert!(own_pass.contains("You did the work"), "{own_pass}");
    assert_eq!(status(), "running", "a refusal leaves the task as it was");

    let told = ann.call("claim_task", json!({"task_id": task, "status": "done"})).unwrap_err();
    assert!(told.contains("`verifying`") && told.contains("submit_evidence"), "{told}");

    // Skipping the claim does not hide who did the work.
    let unclaimed = json!({"title": "started at once", "area_id": "docs", "status": "running"});
    let unclaimed = ann.call("create_task", unclaimed).unwrap()["task_id"].clone();
    let handed = ann.call("claim_task", json!({"task_id": unclaimed, "status": "verifying"}));
    assert_eq!(handed.unwrap()["assignee_id"], json!(ann.host_id));
    ann.call("submit_evidence", passing_check(unclaimed.as_str().unwrap())).unwrap_err();

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn finished_work_is_checked_by_another_agent_and_closed_by_a_person() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let task = hub_with_docs_area(&base)(json!({}));
    let (ann, bob) = (McpAgent::connect(&base, "ann"), McpAgent::connect(&base, "bob"));
    ann.call("claim_task", json!({"task_id": task})).unwrap();
    ann.call("claim_task", json!({"task_id": task, "status": "verifying"})).unwrap();

    let to_check = |agent: &McpAgent| {
        agent.call("next_task", json!({})).unwrap()["tasks_to_check"].as_array().unwrap().len()
    };
    assert_eq!((to_check(&ann), to_check(&bob)), (0, 1), "nobody checks their own work");
    // However late the check is, the work is not handed out to be done again.
    let conn = db::connect(&dir.join("teamd.db")).unwrap();
    conn.execute("UPDATE tasks SET lease_until = 1 WHERE task_id = ?1", [&task]).unwrap();
    let again = bob.call("claim_task", json!({"task_id": task})).unwrap_err();
    assert!(again.contains("waits for its check"), "{again}");

    let checked = bob.call("submit_evidence", passing_check(&task)).unwrap();
    assert_eq!(checked["task_status"], "verified");
    let told = ann.call("claim_task", json!({"task_id": task, "status": "done"})).unwrap_err();
    assert!(told.contains("passed its check") && told.contains("A person closes it"), "{told}");

    // On plain http a browser sends only `Origin`.
    let (code, closed) = set_status(&base, &task, "done", &[("Origin", &base)]);
    assert_eq!((code, &closed["status"]), (200, &json!("done")), "{closed:?}");
    ann.call("claim_task", json!({"task_id": task, "status": "done"}))
        .expect("repeating what already happened is fine");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_check_names_the_model_when_the_hub_cannot_tell_agents_apart() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let task = hub_with_docs_area(&base)(json!({"status": "verifying"}));
    let submit = |arguments: Value| {
        let (_, resp) = http_json(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "submit_evidence", "arguments": arguments}})),
            None,
        );
        resp["result"].clone()
    };
    let mut check = passing_check(&task);
    check.as_object_mut().unwrap().remove("coder_model");
    let unnamed = submit(check.clone());
    assert_eq!(unnamed["isError"], true);
    assert!(unnamed["content"][0]["text"].as_str().unwrap().contains("coder_model"), "{unnamed:?}");
    // The same when only the worker is unknown: the caller could be checking itself.
    let unknown = McpAgent::connect(&base, "ann").call("submit_evidence", check).unwrap_err();
    assert!(unknown.contains("coder_model"), "{unknown}");
    assert_eq!(submit(passing_check(&task))["structuredContent"]["task_status"], "verified");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn with_sign_in_on_only_the_owners_browser_finishes_a_task() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let task = hub_with_docs_area(&base)(json!({"status": "running"}));
    let (code, _) = issue_pairing_code(&base, &[]);
    let (_, cookie, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/access/exchange"),
        Some(json!({"code": code, "label": "owner", "mode": "browser"})),
        &[],
    );
    let cookie = cookie.unwrap().split(';').next().unwrap().to_string();
    let (status, _, _) = http_json_with_headers(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": true})),
        &[("Cookie", &cookie)],
    );
    assert_eq!(status, 200);

    assert_eq!(set_status(&base, &task, "done", CONSOLE).0, 401, "page headers alone prove nothing");
    let local = format!("Bearer {}", read_local_token(&dir));
    assert_eq!(set_status(&base, &task, "done", &[("Authorization", &local)]).0, 403);
    let page = [("Cookie", cookie.as_str()), ("Sec-Fetch-Site", "same-origin")];
    assert_eq!(set_status(&base, &task, "done", &page).0, 200);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn zero_install_agents_can_register_their_role_and_keep_broker_assignments() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());
    let ann = McpAgent::connect(&base, "ann");

    // The server instructions tell every new agent to make this call.
    let entry = ann
        .call(
            "assign_project_member",
            json!({"peer_id": ann.host_id, "project_role": "implementer", "owned_area_ids": ["docs"]}),
        )
        .expect("a new agent can join the roster");
    assert_eq!(entry["peer_id"], json!(ann.host_id), "{entry:?}");

    // The same agent may also be known as a broker peer: its assignment is not overwritten.
    let (s, task) = http_json(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({"title": "given to a1", "area_id": "docs", "assignee_id": "a1-coder"})),
        None,
    );
    assert_eq!(s, 201, "{task:?}");
    let claimed = ann.call("claim_task", json!({"task_id": task["task_id"]})).unwrap();
    assert_eq!(claimed["assignee_id"], "a1-coder");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn three_party_blind_e2ee_relay_tunnel_delivers_heartbeat_evidence_and_mcp() {
    use peers_relay::tunnel::{
        relay_http_request_blocking, BackgroundRelayHandle, RelayClientConfig,
        TunnelHttpRequest,
    };
    use peers_relay::RelayConfig;

    // 1. Start real peers-relay on a background thread
    let relay = BackgroundRelayHandle::start(RelayConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        ..Default::default()
    })
    .expect("start background relay");
    let relay_url = format!("ws://{}", relay.addr());

    // 2. Start real TeamServer with password auth ENABLED + --relay-url
    let dir = std::env::temp_dir().join(format!("peers-team-relay-e2ee-{}", db::new_id("")));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pw_hash = crate::auth::hash_password_with_iterations("relay-pass", 1_000);
    let cfg = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir.join("teamd.db"),
        seed: true,
        evidence_dir: dir.join("evidence"),
        watchdog_sec: 0,
        relay_url: Some(relay_url.clone()),
        relay_key_file: Some(dir.join("relay-host-key.json")),
        auth: AuthConfig {
            mode: AuthMode::Password,
            admin_user: "admin".to_string(),
            admin_password_hash: Some(pw_hash),
            session_secret: "relay-e2ee-test-session-secret-0123456".to_string(),
            session_ttl_sec: 3600,
            cf_allowed_emails: Vec::new(),
            cf_aud: None,
            cf_team_domain: None,
        },
        ..ServerConfig::default()
    };
    let srv = TeamServer::bind(cfg).expect("bind teamd with relay");
    let handle = srv.serve_in_background();
    let base = format!("http://{}", handle.addr());

    // Wait until /health reports relay.connected == true
    let mut host_id = String::new();
    let mut sign_pub = String::new();
    let mut connected = false;
    for _ in 0..60 {
        let (s, _, h) = http_json_with_headers("GET", &format!("{base}/health"), None, &[]);
        assert_eq!(s, 200);
        if h["relay"]["connected"] == true {
            host_id = h["relay"]["host_id"].as_str().unwrap().to_string();
            sign_pub = h["relay"]["sign_pub"].as_str().unwrap().to_string();
            connected = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(connected, "teamd relay uplink failed to connect");

    // Login as human to create a device Bearer token + get a seeded task ID
    let (s, set_cookie, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "relay-pass"})),
        &[],
    );
    assert_eq!(s, 200);
    let cookie = set_cookie.unwrap().split(';').next().unwrap().to_string();

    let (s, _, dev) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "relay-remote-1", "display_name": "Relay Remote"})),
        &[("Cookie", &cookie)],
    );
    assert_eq!(s, 201);
    let dev_token = dev["token"].as_str().unwrap().to_string();

    let (s, _, tasks) = http_json_with_headers(
        "GET",
        &format!("{base}/api/tasks"),
        None,
        &[("Cookie", &cookie)],
    );
    assert_eq!(s, 200);
    let task = tasks["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["status"] == "running" || t["status"] == "queued")
        .unwrap();
    let task_id = task["task_id"].as_str().unwrap().to_string();
    let fork_id = task["fork_id"].as_str().unwrap_or("fk_relay_1").to_string();
    let target_head = task["target_head"]
        .as_str()
        .unwrap_or("deadbeef12345678")
        .to_string();

    // 3. Deliver POST /heartbeat, POST /evidence, and POST /mcp THROUGH blind E2EE relay!
    let rcfg = RelayClientConfig::new(&relay_url, &host_id, &sign_pub).unwrap();
    let auth_hdr = format!("Bearer {dev_token}");

    let hb_resp = relay_http_request_blocking(
        &rcfg,
        &TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/heartbeat".to_string(),
            headers: vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                ("Authorization".to_string(), auth_hdr.clone()),
            ],
            body: json!({"task_id": task_id, "fork_id": fork_id, "phase": "coding"}).to_string(),
        },
        Duration::from_secs(5),
    )
    .expect("relay heartbeat");
    assert_eq!(hb_resp.status, 200, "relay heartbeat failed: {}", hb_resp.body);

    // Move task to verifying before submitting passing check over the relay.
    let (st_v, _, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/tasks/{task_id}/transition"),
        Some(json!({"status": "verifying", "actor": "relay-coder"})),
        &[("Cookie", &cookie)],
    );
    assert_eq!(st_v, 200);

    // Same device that sent the REST heartbeat cannot pass the task over the relay.
    let ev_body = json!({
        "schema_version": 2,
        "task_id": task_id,
        "fork_id": fork_id,
        "coder_model": "devin/swe-2-1-max",
        "idempotency_key": "relay-e2e-ev-1",
        "verdict": {
            "target_head": target_head,
            "decision": "pass",
            "producer_model": "agy/gemini-4-neon-high",
            "reason": "e2ee relay verified",
            "checked_commands": ["cargo test"],
            "artifacts": ["cargo.log"],
            "merge_danger": {"door": "two-way", "blast_radius": "relay e2e"}
        }
    })
    .to_string();

    let self_ev_resp = relay_http_request_blocking(
        &rcfg,
        &TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/evidence".to_string(),
            headers: vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                ("Authorization".to_string(), auth_hdr.clone()),
            ],
            body: ev_body.clone(),
        },
        Duration::from_secs(5),
    )
    .expect("relay self evidence");
    assert_eq!(self_ev_resp.status, 409, "worker device must not pass via relay: {}", self_ev_resp.body);

    // An independent verifier device submits passing evidence through the blind E2EE relay.
    let (sv, _, vdev) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "relay-verifier-1", "display_name": "Relay Verifier"})),
        &[("Cookie", &cookie)],
    );
    assert_eq!(sv, 201);
    let verifier_auth_hdr = format!("Bearer {}", vdev["token"].as_str().unwrap());

    let ev_resp = relay_http_request_blocking(
        &rcfg,
        &TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/evidence".to_string(),
            headers: vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                ("Authorization".to_string(), verifier_auth_hdr),
            ],
            body: ev_body,
        },
        Duration::from_secs(5),
    )
    .expect("relay evidence");
    assert_eq!(ev_resp.status, 200, "relay evidence failed: {}", ev_resp.body);
    let ev_json: Value = serde_json::from_str(&ev_resp.body).expect("relay evidence json");
    assert_eq!(ev_json["task_status"], "verified", "unexpected relay evidence body: {ev_json:?}");

    let mcp_resp = relay_http_request_blocking(
        &rcfg,
        &TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/mcp".to_string(),
            headers: vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                ("Authorization".to_string(), auth_hdr),
            ],
            body: json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string(),
        },
        Duration::from_secs(5),
    )
    .expect("relay mcp ping");
    assert_eq!(mcp_resp.status, 200, "relay mcp failed: {}", mcp_resp.body);

    // 4. Disallowed non-agent admin path through tunnel is rejected with 502!
    let admin_resp = relay_http_request_blocking(
        &rcfg,
        &TunnelHttpRequest {
            method: "GET".to_string(),
            path: "/api/projects".to_string(),
            headers: vec![],
            body: String::new(),
        },
        Duration::from_secs(5),
    )
    .expect("tunnel should return 502 on disallowed path");
    assert_eq!(admin_resp.status, 502);

    // 5. Unauthenticated /mcp (missing device Bearer/X-Device-Token) is rejected at tunnel boundary (502)!
    let unauth_mcp = relay_http_request_blocking(
        &rcfg,
        &TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/mcp".to_string(),
            headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            body: json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}).to_string(),
        },
        Duration::from_secs(5),
    )
    .expect("tunnel should return 502 on unauthenticated /mcp");
    assert_eq!(unauth_mcp.status, 502);

    handle.shutdown();
    relay.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------
// QR pairing, DPoP credentials, self-lockout guard (BB-02/BB-03 E2E)
// ------------------------------------------------------------------

use crate::auth::test_support::TestKey;

fn enroll_test_device(base: &str, host_id: &str) -> String {
    let (s, code_res) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll-token"),
        Some(json!({"os": "macos", "display_name": host_id})),
        None,
    );
    assert_eq!(s, 201, "enroll-token failed: {code_res:?}");
    let code = code_res["code"].as_str().unwrap().to_string();
    let (s, dev) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({"code": code, "host_id": host_id})),
        None,
    );
    assert_eq!(s, 201, "enroll failed: {dev:?}");
    dev["token"].as_str().unwrap().to_string()
}

fn read_local_token(dir: &std::path::Path) -> String {
    std::fs::read_to_string(dir.join("local-access-token"))
        .expect("server must provision local-access-token")
        .trim()
        .to_string()
}

fn issue_pairing_code(base: &str, headers: &[(&str, &str)]) -> (String, Value) {
    let (s, set_cookie, res) =
        http_json_with_headers("POST", &format!("{base}/api/access/pair"), Some(json!({})), headers);
    assert_eq!(s, 201, "pair failed: {res:?} (cookie {set_cookie:?})");
    (res["code"].as_str().unwrap().to_string(), res)
}

#[test]
fn access_pairing_exchange_single_use_and_rate_limit_e2e() {
    let (handle, dir) = start_test_server_with_limits(
        DEFAULT_MAX_CONNECTIONS,
        DEFAULT_MAX_CONNS_PER_IP,
        true,
    );
    let base = format!("http://{}", handle.addr());

    // 1. Anonymous session probe (open mode): authenticated=false, shape pinned.
    let (s, _, session) = http_json_with_headers("GET", &format!("{base}/api/access/session"), None, &[]);
    assert_eq!(s, 200);
    assert_eq!(session["authenticated"], false);
    assert_eq!(session["via"], Value::Null);
    assert_eq!(session["credential_id"], Value::Null);
    assert_eq!(session["require_sign_in"], false);
    assert_eq!(session["auth_mode"], "none");
    assert_eq!(session["password_enabled"], false);
    assert_eq!(session["cloudflare_enabled"], false);
    assert_eq!(session["device_bound"], false);

    // 2. Anonymous pair in open mode (bootstrap): 5-minute XXXX-XXXX code.
    let (code, pair_res) = issue_pairing_code(&base, &[]);
    assert_eq!(code.len(), 9);
    assert_eq!(&code[4..5], "-");
    let expires_at = pair_res["expires_at"].as_i64().unwrap();
    let ttl = pair_res["ttl_sec"].as_i64().unwrap();
    assert_eq!(ttl, 300);
    let now = db::now_ms();
    assert!(expires_at > now && expires_at <= now + 300_000);
    assert_eq!(pair_res["pair_fragment"], format!("#pair={code}"));

    // 2b. Non-positive ttl_sec also defaults to 5 minutes (300s).
    for bad_ttl in [0, -10] {
        let (s, _, res) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/pair"),
            Some(json!({"ttl_sec": bad_ttl})),
            &[],
        );
        assert_eq!(s, 201, "pair with ttl_sec={bad_ttl} failed: {res:?}");
        assert_eq!(res["ttl_sec"], 300, "ttl_sec={bad_ttl} must default to 300s");
    }

    // 3. Exchange (browser mode) -> HttpOnly cookie + credential.
    let (s, set_cookie, ex) = http_json_with_headers(
        "POST",
        &format!("{base}/api/access/exchange"),
        Some(json!({"code": code, "label": "test-browser", "mode": "browser"})),
        &[],
    );
    assert_eq!(s, 200, "exchange failed: {ex:?}");
    assert_eq!(ex["authenticated"], true);
    assert_eq!(ex["kind"], "browser_session");
    assert_eq!(ex["label"], "test-browser");
    let cred_id = ex["credential_id"].as_str().unwrap().to_string();
    assert!(cred_id.starts_with("cred-"));
    let cookie = set_cookie.expect("exchange must set teamd_session cookie");
    assert!(cookie.starts_with("teamd_session=cred."));
    assert!(cookie.contains("HttpOnly"));
    assert!(cookie.contains("SameSite=Lax"));
    assert!(cookie.contains("Path=/"));
    assert!(!cookie.contains("Secure"), "plain HTTP must not set Secure");
    let cookie_hdr = cookie.split(';').next().unwrap().to_string();

    // 4. Single-use: a second exchange of the SAME code fails 401.
    let (s, _, replay) = http_json_with_headers(
        "POST",
        &format!("{base}/api/access/exchange"),
        Some(json!({"code": code})),
        &[],
    );
    assert_eq!(s, 401, "single-use violation: {replay:?}");
    assert_eq!(replay["code"], "invalid_or_expired_code");

    // 5. The paired cookie authenticates /api/access/session and /api/auth/me.
    let (s, _, me) = http_json_with_headers(
        "GET",
        &format!("{base}/api/access/session"),
        None,
        &[("Cookie", &cookie_hdr)],
    );
    assert_eq!(s, 200);
    assert_eq!(me["authenticated"], true);
    assert_eq!(me["via"], "browser_session");
    assert_eq!(me["credential_id"], cred_id.as_str());
    assert_eq!(me["device_bound"], false);

    let (s, _, auth_me) = http_json_with_headers(
        "GET",
        &format!("{base}/api/auth/me"),
        None,
        &[("Cookie", &cookie_hdr)],
    );
    assert_eq!(s, 200);
    assert_eq!(auth_me["authenticated"], true);
    assert_eq!(auth_me["credential_id"], cred_id.as_str());
    assert_eq!(auth_me["require_sign_in"], false);
    assert_eq!(auth_me["auth_mode"], "none");

    // 6. Credentials list marks the caller's credential as current.
    let (s, _, creds) = http_json_with_headers(
        "GET",
        &format!("{base}/api/access/credentials"),
        None,
        &[("Cookie", &cookie_hdr)],
    );
    assert_eq!(s, 200);
    assert_eq!(creds["require_sign_in"], false);
    let list = creds["credentials"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["cred_id"], cred_id.as_str());
    assert_eq!(list[0]["current"], true);
    assert_eq!(list[0]["device_bound"], false);
    assert_eq!(list[0]["kind"], "browser_session");
    assert!(list[0].get("secret_hash").is_none(), "secrets must never be listed");

    // 7. Expired code: force expiry directly in SQLite, then try to exchange.
    let (expired_code, _) = issue_pairing_code(&base, &[]);
    {
        let conn = Connection::open(dir.join("teamd.db")).unwrap();
        let changed = conn
            .execute(
                "UPDATE pairing_codes SET expires_at = ?1 WHERE code_hash = ?2",
                rusqlite::params![db::now_ms() - 1, crate::auth::hash_pairing_code(&expired_code)],
            )
            .unwrap();
        assert_eq!(changed, 1);
    }
    let (s, _, exp_res) = http_json_with_headers(
        "POST",
        &format!("{base}/api/access/exchange"),
        Some(json!({"code": expired_code})),
        &[],
    );
    assert_eq!(s, 401, "expired code must be rejected: {exp_res:?}");
    assert_eq!(exp_res["code"], "invalid_or_expired_code");

    // 8. Brute force: 5 failed exchanges from one client key -> 429.
    for _ in 0..5 {
        let (s, _, body) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/exchange"),
            Some(json!({"code": "AAAA-AAAA"})),
            &[("X-Forwarded-For", "198.51.100.77")],
        );
        assert_eq!(s, 401, "bad code should 401: {body:?}");
    }
    let (s, _, limited) = http_json_with_headers(
        "POST",
        &format!("{base}/api/access/exchange"),
        Some(json!({"code": "BBBB-BBBB"})),
        &[("X-Forwarded-For", "198.51.100.77")],
    );
    assert_eq!(s, 429, "6th attempt must be rate limited: {limited:?}");
    assert!(limited["error"].as_str().unwrap().contains("Too many"));

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn require_sign_in_self_lockout_guard_and_gating_e2e() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());

    // 1. Anonymous enabling require_sign_in -> 409 self-lockout guard.
    let (s, _, guard) = http_json_with_headers(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": true})),
        &[],
    );
    assert_eq!(s, 409, "anonymous must hit self-lockout guard: {guard:?}");
    assert_eq!(guard["code"], "sign_in_this_device_first");
    assert!(guard["error"].as_str().unwrap().contains("Sign in"));

    // 2. Machine device token -> 403 machine_access_management_forbidden.
    let device_token = enroll_test_device(&base, "lockout-host");
    let (s, _, machine) = http_json_with_headers(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": true})),
        &[("Authorization", &format!("Bearer {device_token}"))],
    );
    assert_eq!(s, 403, "machine must be forbidden: {machine:?}");
    assert_eq!(machine["code"], "machine_access_management_forbidden");

    // Machine tokens are equally forbidden from pair + credentials listing.
    let (s, _, pair_machine) = http_json_with_headers(
        "POST",
        &format!("{base}/api/access/pair"),
        Some(json!({})),
        &[("Authorization", &format!("Bearer {device_token}"))],
    );
    assert_eq!(s, 403);
    assert_eq!(pair_machine["code"], "machine_access_management_forbidden");
    let (s, _, creds_machine) = http_json_with_headers(
        "GET",
        &format!("{base}/api/access/credentials"),
        None,
        &[("Authorization", &format!("Bearer {device_token}"))],
    );
    assert_eq!(s, 403);
    assert_eq!(creds_machine["code"], "machine_access_management_forbidden");

    // 3. Paired browser credential may enable require_sign_in (200).
    let (code, _) = issue_pairing_code(&base, &[]);
    let (s, set_cookie, ex) = http_json_with_headers(
        "POST",
        &format!("{base}/api/access/exchange"),
        Some(json!({"code": code, "label": "owner-browser", "mode": "browser"})),
        &[],
    );
    assert_eq!(s, 200, "{ex:?}");
    let cookie_hdr = set_cookie.unwrap().split(';').next().unwrap().to_string();
    let (s, _, enabled) = http_json_with_headers(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": true})),
        &[("Cookie", &cookie_hdr)],
    );
    assert_eq!(s, 200, "owner browser must enable: {enabled:?}");
    assert_eq!(enabled["require_sign_in"], true);

    // 4. require_sign_in now gates every non-exempt route.
    let (s, unauth) = http_json("GET", &format!("{base}/api/projects"), None, None);
    assert_eq!(s, 401, "anonymous must be gated: {unauth:?}");
    let (s, _, ok) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cookie", &cookie_hdr)],
    );
    assert_eq!(s, 200, "paired cookie must pass the gate");
    assert!(ok["projects"].as_array().is_some());

    // 5. /api/auth/me reflects the new policy for anonymous callers.
    let (s, _, me) = http_json_with_headers("GET", &format!("{base}/api/auth/me"), None, &[]);
    assert_eq!(s, 200);
    assert_eq!(me["authenticated"], false);
    assert_eq!(me["require_sign_in"], true);

    // 6. Loopback local token authenticates (auto-provisioned, 0600).
    let local_token = read_local_token(&dir);
    let (s, _, lat_session) = http_json_with_headers(
        "GET",
        &format!("{base}/api/access/session"),
        None,
        &[("Authorization", &format!("Bearer {local_token}"))],
    );
    assert_eq!(s, 200);
    assert_eq!(lat_session["authenticated"], true);
    assert_eq!(lat_session["via"], "local_token");
    assert_eq!(lat_session["device_bound"], false);
    let (s, _) = http_json(
        "GET",
        &format!("{base}/api/projects"),
        None,
        Some(&local_token),
    );
    assert_eq!(s, 200, "local token must pass the require_sign_in gate");

    // 7. A wrong local token is rejected.
    let (s, bad) = http_json(
        "GET",
        &format!("{base}/api/projects"),
        None,
        Some("definitely-not-the-local-token"),
    );
    assert_eq!(s, 401, "forged local token must fail: {bad:?}");

    // 8. Anonymous may disable again (open mode fallback is a no-op -> but
    //    require_sign_in is on, so the kernel rejects anonymous 401).
    let (s, _, anon_off) = http_json_with_headers(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": false})),
        &[],
    );
    assert_eq!(s, 401, "anonymous cannot disable while gated: {anon_off:?}");

    // 9. Owner (local token) disables -> 200 and the gate reopens.
    let (s, _, off) = http_json_with_headers(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": false})),
        &[("Authorization", &format!("Bearer {local_token}"))],
    );
    assert_eq!(s, 200, "local token must disable: {off:?}");
    assert_eq!(off["require_sign_in"], false);
    let (s, _) = http_json("GET", &format!("{base}/api/projects"), None, None);
    assert_eq!(s, 200, "gate must reopen after disable");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dpop_credential_pairing_proof_and_revocation_e2e() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let now = crate::auth::now_unix_sec();

    // Bootstrap a browser owner, then enable require_sign_in for hard gating.
    let (code, _) = issue_pairing_code(&base, &[]);
    let (s, set_cookie, ex) = http_json_with_headers(
        "POST",
        &format!("{base}/api/access/exchange"),
        Some(json!({"code": code, "label": "owner", "mode": "browser"})),
        &[],
    );
    assert_eq!(s, 200, "{ex:?}");
    let cookie_hdr = set_cookie.unwrap().split(';').next().unwrap().to_string();
    let local_token = read_local_token(&dir);
    let (s, _, _) = http_json_with_headers(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": true})),
        &[("Authorization", &format!("Bearer {local_token}"))],
    );
    assert_eq!(s, 200);

    // Pair a CLI device and exchange in DPoP mode with a valid ES256 proof.
    let key = TestKey::p256();
    let (cli_code, _) = issue_pairing_code(&base, &[("Cookie", &cookie_hdr)]);
    let exchange_htu = format!("{base}/api/access/exchange");
    let proof = key.proof("POST", &exchange_htu, None, now);
    let (s, _, dpop_ex) = http_json_with_headers(
        "POST",
        &exchange_htu,
        Some(json!({"code": cli_code, "label": "cli-agent", "mode": "dpop"})),
        &[("DPoP", &proof)],
    );
    assert_eq!(s, 200, "DPoP exchange failed: {dpop_ex:?}");
    assert_eq!(dpop_ex["kind"], "cli_dpop");
    assert_eq!(dpop_ex["token_type"], "DPoP");
    assert_eq!(dpop_ex["jkt"], key.jkt());
    let access_token = dpop_ex["access_token"].as_str().unwrap().to_string();
    let dpop_cred = dpop_ex["credential_id"].as_str().unwrap().to_string();
    assert!(access_token.starts_with("cred."));

    // DPoP credential + valid proof (GET, htu, ath) passes the gate.
    let htu = format!("{base}/api/projects");
    let ath = crate::auth::dpop_ath(&access_token);
    let proof = key.proof("GET", &htu, Some(&ath), now);
    let (s, _, ok) = http_json_with_headers(
        "GET",
        &htu,
        None,
        &[
            ("Authorization", &format!("Bearer {access_token}")),
            ("DPoP", &proof),
        ],
    );
    assert_eq!(s, 200, "DPoP token + proof must pass: {ok:?}");

    // Same token WITHOUT a proof -> 401.
    let (s, _, noproof) = http_json_with_headers(
        "GET",
        &htu,
        None,
        &[("Authorization", &format!("Bearer {access_token}"))],
    );
    assert_eq!(s, 401, "DPoP token without proof must fail: {noproof:?}");

    // Proof signed by a DIFFERENT key -> 401 (jkt binding).
    let impostor = TestKey::ed25519();
    let forged = impostor.proof("GET", &htu, Some(&ath), now);
    let (s, _, wrong_key) = http_json_with_headers(
        "GET",
        &htu,
        None,
        &[
            ("Authorization", &format!("Bearer {access_token}")),
            ("DPoP", &forged),
        ],
    );
    assert_eq!(s, 401, "foreign key must fail: {wrong_key:?}");

    // Replayed proof (same jti) -> 401.
    let (s, _, replayed) = http_json_with_headers(
        "GET",
        &htu,
        None,
        &[
            ("Authorization", &format!("Bearer {access_token}")),
            ("DPoP", &proof),
        ],
    );
    assert_eq!(s, 401, "replayed jti must fail: {replayed:?}");

    // Ed25519 (EdDSA) keys are equally supported for a second CLI credential.
    let ed_key = TestKey::ed25519();
    let (code2, _) = issue_pairing_code(&base, &[("Cookie", &cookie_hdr)]);
    let proof2 = ed_key.proof("POST", &exchange_htu, None, now);
    let (s, _, ex2) = http_json_with_headers(
        "POST",
        &exchange_htu,
        Some(json!({"code": code2, "label": "ed-cli", "mode": "dpop"})),
        &[("DPoP", &proof2)],
    );
    assert_eq!(s, 200, "EdDSA exchange failed: {ex2:?}");
    let ed_token = ex2["access_token"].as_str().unwrap().to_string();
    let ed_cred = ex2["credential_id"].as_str().unwrap().to_string();
    let ed_proof = ed_key.proof("GET", &htu, Some(&crate::auth::dpop_ath(&ed_token)), now);
    let (s, _, _) = http_json_with_headers(
        "GET",
        &htu,
        None,
        &[
            ("Authorization", &format!("Bearer {ed_token}")),
            ("DPoP", &ed_proof),
        ],
    );
    assert_eq!(s, 200, "Ed25519 DPoP credential must pass");

    // Credentials listing: both CLI credentials are device_bound.
    let (s, _, creds) = http_json_with_headers(
        "GET",
        &format!("{base}/api/access/credentials"),
        None,
        &[("Cookie", &cookie_hdr)],
    );
    assert_eq!(s, 200);
    let list = creds["credentials"].as_array().unwrap();
    assert_eq!(list.len(), 3);
    let dpop_row = list.iter().find(|c| c["cred_id"] == dpop_cred.as_str()).unwrap();
    assert_eq!(dpop_row["device_bound"], true);
    assert_eq!(dpop_row["current"], false);
    let browser_row = list
        .iter()
        .find(|c| c["kind"] == "browser_session")
        .unwrap();
    assert_eq!(browser_row["current"], true);

    // Revoking the DPoP credential immediately locks it out (monotonic).
    let (s, _, revoked) = http_json_with_headers(
        "DELETE",
        &format!("{base}/api/access/credentials/{dpop_cred}"),
        None,
        &[("Cookie", &cookie_hdr)],
    );
    assert_eq!(s, 200, "revoke failed: {revoked:?}");
    assert_eq!(revoked["revoked"], true);
    assert_eq!(revoked["cred_id"], dpop_cred.as_str());

    let fresh_proof = key.proof("GET", &htu, Some(&ath), now);
    let (s, _, dead) = http_json_with_headers(
        "GET",
        &htu,
        None,
        &[
            ("Authorization", &format!("Bearer {access_token}")),
            ("DPoP", &fresh_proof),
        ],
    );
    assert_eq!(s, 401, "revoked credential must fail instantly: {dead:?}");

    // Revoking again -> 404.
    let (s, _, gone) = http_json_with_headers(
        "DELETE",
        &format!("{base}/api/access/credentials/{dpop_cred}"),
        None,
        &[("Cookie", &cookie_hdr)],
    );
    assert_eq!(s, 404, "double revoke must 404: {gone:?}");

    // Anonymous cannot revoke (kernel: can_manage_access).
    let (s, _, anon_revoke) = http_json_with_headers(
        "DELETE",
        &format!("{base}/api/access/credentials/{ed_cred}"),
        None,
        &[],
    );
    assert_eq!(s, 401, "anonymous revoke must 401: {anon_revoke:?}");

    // Revoking the caller's own browser session clears the cookie and locks it out.
    let browser_cred = browser_row["cred_id"].as_str().unwrap().to_string();
    let (s, clear_cookie, self_revoke) = http_json_with_headers(
        "DELETE",
        &format!("{base}/api/access/credentials/{browser_cred}"),
        None,
        &[("Cookie", &cookie_hdr)],
    );
    assert_eq!(s, 200, "self revoke failed: {self_revoke:?}");
    assert_eq!(self_revoke["revoked"], true);
    let clear = clear_cookie.expect("self revoke must clear the session cookie");
    assert!(clear.contains("teamd_session="));
    assert!(clear.contains("Max-Age=0"));
    let (s, _, locked_out) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cookie", &cookie_hdr)],
    );
    assert_eq!(s, 401, "revoked browser cookie must fail instantly: {locked_out:?}");

    // /api/auth/me stays exempt and reports unauthenticated (not crashed).
    let (s, _, me) = http_json_with_headers("GET", &format!("{base}/api/auth/me"), None, &[]);
    assert_eq!(s, 200);
    assert_eq!(me["authenticated"], false);
    assert_eq!(me["require_sign_in"], true);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn logout_invalidates_password_session_and_keeps_other_sessions() {
    let pw_hash = crate::auth::hash_password_with_iterations("correct-horse-battery", 1_000);
    let auth = AuthConfig {
        mode: AuthMode::Password,
        admin_user: "admin".to_string(),
        admin_password_hash: Some(pw_hash),
        session_secret: "test-session-secret-0123456789abcdef".to_string(),
        session_ttl_sec: 3600,
        ..AuthConfig::default()
    };

    let (handle, dir) = start_test_server_with_auth(true, auth.clone());
    let base = format!("http://{}", handle.addr());

    // Issue two independent sessions back-to-back.
    let (s1, sc1, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "correct-horse-battery"})),
        &[],
    );
    assert_eq!(s1, 200);
    let cookie_1 = sc1.unwrap().split(';').next().unwrap().to_string();

    let (s2, sc2, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "correct-horse-battery"})),
        &[],
    );
    assert_eq!(s2, 200);
    let cookie_2 = sc2.unwrap().split(';').next().unwrap().to_string();
    assert_ne!(cookie_1, cookie_2, "each login must issue a distinct session token");

    // Both sessions work before logout.
    for cookie in [&cookie_1, &cookie_2] {
        let (s, _, _) = http_json_with_headers(
            "GET",
            &format!("{base}/api/projects"),
            None,
            &[("Cookie", cookie)],
        );
        assert_eq!(s, 200);
        let (s, _, me) = http_json_with_headers(
            "GET",
            &format!("{base}/api/auth/me"),
            None,
            &[("Cookie", cookie)],
        );
        assert_eq!(s, 200);
        assert_eq!(me["authenticated"], true);
    }

    // Log out session 1.
    let (s, clear_cookie, logout_res) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/logout"),
        None,
        &[("Cookie", &cookie_1)],
    );
    assert_eq!(s, 200);
    assert_eq!(logout_res["ok"], true);
    assert_eq!(logout_res["authenticated"], false);
    assert!(clear_cookie.unwrap().contains("Max-Age=0"));

    // Reusing session 1 must be rejected on protected routes and MCP, and unauthenticated on /api/auth/me.
    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cookie", &cookie_1)],
    );
    assert_eq!(s, 401, "logged-out session cookie must return 401 on /api/projects");

    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/team/stream"),
        None,
        &[("Cookie", &cookie_1)],
    );
    assert_eq!(s, 401, "logged-out session cookie must return 401 on /api/team/stream");

    let (s, _, _) = http_json_with_headers(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})),
        &[("Cookie", &cookie_1)],
    );
    assert_eq!(s, 401, "logged-out session cookie must return 401 on /mcp");

    let (s, _, me_after) = http_json_with_headers(
        "GET",
        &format!("{base}/api/auth/me"),
        None,
        &[("Cookie", &cookie_1)],
    );
    assert_eq!(s, 200);
    assert_eq!(me_after["authenticated"], false);

    // Session 2 remains active.
    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cookie", &cookie_2)],
    );
    assert_eq!(s, 200, "second independent session must remain valid");
    let (s, _, me_2) = http_json_with_headers(
        "GET",
        &format!("{base}/api/auth/me"),
        None,
        &[("Cookie", &cookie_2)],
    );
    assert_eq!(s, 200);
    assert_eq!(me_2["authenticated"], true);

    // Invalid cookie logout clears the browser cookie without inserting revocation rows.
    let (s, clear_bogus, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/logout"),
        None,
        &[("Cookie", "teamd_session=not-a-valid-token.sig")],
    );
    assert_eq!(s, 200);
    assert!(clear_bogus.unwrap().contains("Max-Age=0"));

    let db_path = dir.join("teamd.db");
    {
        let conn = db::connect(&db_path).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM revoked_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1, "only valid signed session token should be recorded");
    }

    // Revocation persists across server restart with the same DB and session_secret.
    handle.shutdown();
    let restart_cfg = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path,
        seed: false,
        evidence_dir: dir.join("evidence"),
        web_dir: None,
        github_token: None,
        broker_url: None,
        broker_token: None,
        watchdog_sec: 0,
        github_sync_sec: 0,
        require_cross_device: false,
        sse_keepalive_sec: 2,
        trust_proxy_headers: false,
        auth,
        relay_url: None,
        relay_key_file: None,
        ..ServerConfig::default()
    };
    let restarted = TeamServer::bind(restart_cfg)
        .expect("restart server")
        .serve_in_background();
    let rbase = format!("http://{}", restarted.addr());

    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{rbase}/api/projects"),
        None,
        &[("Cookie", &cookie_1)],
    );
    assert_eq!(s, 401, "revoked session must remain invalid after restart");
    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{rbase}/api/projects"),
        None,
        &[("Cookie", &cookie_2)],
    );
    assert_eq!(s, 200, "active session must remain valid after restart");

    restarted.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn logout_invalidates_paired_browser_session_cookie() {
    let auth = AuthConfig {
        mode: AuthMode::Password,
        admin_user: "admin".to_string(),
        admin_password_hash: Some(crate::auth::hash_password_with_iterations("correct-horse-battery", 1_000)),
        session_secret: "test-session-secret-0123456789abcdef".to_string(),
        session_ttl_sec: 3600,
        ..AuthConfig::default()
    };
    let (handle, dir) = start_test_server_with_auth(true, auth);
    let base = format!("http://{}", handle.addr());

    let (_, pw_set_cookie, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "correct-horse-battery"})),
        &[],
    );
    let pw_cookie = pw_set_cookie.unwrap().split(';').next().unwrap().to_string();

    let pair_exchange = |label: &str| {
        let (s, _, pair) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/pair"),
            Some(json!({"label": label})),
            &[("Cookie", &pw_cookie)],
        );
        assert_eq!(s, 201);
        let code = pair["code"].as_str().unwrap().to_string();
        let (s, sc, _) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/exchange"),
            Some(json!({"code": code, "mode": "browser", "label": label})),
            &[],
        );
        assert_eq!(s, 200);
        sc.unwrap().split(';').next().unwrap().to_string()
    };

    let pair_1 = pair_exchange("browser-1");
    let pair_2 = pair_exchange("browser-2");
    assert_ne!(pair_1, pair_2);

    // Both paired browser cookies work initially.
    for cookie in [&pair_1, &pair_2] {
        let (s, _, _) = http_json_with_headers(
            "GET",
            &format!("{base}/api/projects"),
            None,
            &[("Cookie", cookie)],
        );
        assert_eq!(s, 200);
    }

    // Logging out with paired cookie 1 revokes it immediately.
    let (s, clear_cookie, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/logout"),
        None,
        &[("Cookie", &pair_1)],
    );
    assert_eq!(s, 200);
    assert!(clear_cookie.unwrap().contains("Max-Age=0"));

    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cookie", &pair_1)],
    );
    assert_eq!(s, 401, "logged-out paired browser cookie must return 401");

    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cookie", &pair_2)],
    );
    assert_eq!(s, 200, "second paired browser cookie must remain valid");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn password_mode_access_routes_and_local_token_e2e() {
    // In password mode the existing login flow stays 100% backward compatible
    // while /api/access/* routes remain usable by session + local token owners.
    let pw_hash = crate::auth::hash_password_with_iterations("correct-horse-battery", 1_000);
    let auth = AuthConfig {
        mode: AuthMode::Password,
        admin_user: "admin".to_string(),
        admin_password_hash: Some(pw_hash),
        session_secret: "test-session-secret-0123456789abcdef".to_string(),
        session_ttl_sec: 3600,
        ..AuthConfig::default()
    };
    let (handle, dir) = start_test_server_with_auth(false, auth);
    let base = format!("http://{}", handle.addr());

    // Anonymous is gated on regular routes but session probe is exempt.
    let (s, gated) = http_json("GET", &format!("{base}/api/projects"), None, None);
    assert_eq!(s, 401, "{gated:?}");
    let (s, _, session) = http_json_with_headers("GET", &format!("{base}/api/access/session"), None, &[]);
    assert_eq!(s, 200);
    assert_eq!(session["authenticated"], false);
    assert_eq!(session["auth_mode"], "password");
    assert_eq!(session["password_enabled"], true);

    // Password login still works and /api/auth/me reports the session.
    let (s, set_cookie, login) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "correct-horse-battery"})),
        &[],
    );
    assert_eq!(s, 200, "login failed: {login:?}");
    let pw_cookie = set_cookie.unwrap().split(';').next().unwrap().to_string();
    let (s, _, me) = http_json_with_headers(
        "GET",
        &format!("{base}/api/auth/me"),
        None,
        &[("Cookie", &pw_cookie)],
    );
    assert_eq!(s, 200);
    assert_eq!(me["authenticated"], true);
    assert_eq!(me["user"], "admin");
    assert_eq!(me["provider"], "password");
    assert_eq!(me["credential_id"], Value::Null);

    // Password session may issue pairing codes (can_manage_access -> owner session).
    let (s, _, pair) = http_json_with_headers(
        "POST",
        &format!("{base}/api/access/pair"),
        Some(json!({})),
        &[("Cookie", &pw_cookie)],
    );
    assert_eq!(s, 201, "password session must manage pairing: {pair:?}");
    let code = pair["code"].as_str().unwrap().to_string();

    // Exchange works even under password mode (exempt + code is the proof).
    let (s, set_cookie, ex) = http_json_with_headers(
        "POST",
        &format!("{base}/api/access/exchange"),
        Some(json!({"code": code, "label": "pw-browser", "mode": "browser"})),
        &[],
    );
    assert_eq!(s, 200, "{ex:?}");
    let cred_cookie = set_cookie.unwrap().split(';').next().unwrap().to_string();
    let (s, _, me2) = http_json_with_headers(
        "GET",
        &format!("{base}/api/auth/me"),
        None,
        &[("Cookie", &cred_cookie)],
    );
    assert_eq!(s, 200);
    assert_eq!(me2["authenticated"], true);
    assert!(me2["credential_id"].as_str().is_some());

    // Anonymous cannot pair while password mode is on.
    let (s, _, anon_pair) = http_json_with_headers(
        "POST",
        &format!("{base}/api/access/pair"),
        Some(json!({})),
        &[],
    );
    assert_eq!(s, 401, "anonymous pair must be gated in password mode: {anon_pair:?}");

    // Local token (loopback) also authenticates as an owner under password mode.
    let local_token = read_local_token(&dir);
    let (s, _, lat) = http_json_with_headers(
        "GET",
        &format!("{base}/api/access/credentials"),
        None,
        &[("Authorization", &format!("Bearer {local_token}"))],
    );
    assert_eq!(s, 200, "local token must list credentials: {lat:?}");

    // require_sign_in stacks on top of password mode (both gates apply).
    let (s, _, on) = http_json_with_headers(
        "PUT",
        &format!("{base}/api/access/require-sign-in"),
        Some(json!({"enabled": true})),
        &[("Authorization", &format!("Bearer {local_token}"))],
    );
    assert_eq!(s, 200, "{on:?}");
    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cookie", &pw_cookie)],
    );
    assert_eq!(s, 200, "password session must survive require_sign_in");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn thread_interactions_answer_dismiss_and_bulk_reply_e2e() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    let questions = json!([
        {
            "id": "deploy",
            "header": "배포",
            "prompt": "금주 배포에 포함할까요?",
            "multi_select": false,
            "options": [
                {"value": "yes", "label": "포함"},
                {"value": "no", "label": "보류"}
            ]
        },
        {
            "id": "risk",
            "header": "리스크",
            "prompt": "감수 리스크를 고르세요.",
            "multi_select": true,
            "options": [
                {"value": "perf", "label": "성능"},
                {"value": "compat", "label": "호환"}
            ]
        }
    ]);

    // 1. POST /api/threads/THR-03/interactions -> 201 (task_id inherited T-05)
    let (s, created) = http_json(
        "POST",
        &format!("{base}/api/threads/THR-03/interactions"),
        Some(json!({"kind": "question_card", "timeout_sec": 600, "questions": questions})),
        None,
    );
    assert_eq!(s, 201, "create interaction: {created:?}");
    let iid = created["interaction"]["interaction_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(iid.starts_with("int-"));
    assert_eq!(created["interaction"]["status"], "open");
    assert_eq!(created["interaction"]["thread_id"], "THR-03");
    assert_eq!(created["interaction"]["task_id"], "T-05");
    assert_eq!(created["interaction"]["questions"].as_array().unwrap().len(), 2);

    // Second interaction for the dismiss flow.
    let (s, second) = http_json(
        "POST",
        &format!("{base}/api/threads/THR-03/interactions"),
        Some(json!({"timeout_sec": 1800, "questions": questions})),
        None,
    );
    assert_eq!(s, 201, "{second:?}");
    let iid2 = second["interaction"]["interaction_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Validation errors -> 400 / 404.
    let (s, bad_q) = http_json(
        "POST",
        &format!("{base}/api/threads/THR-03/interactions"),
        Some(json!({"questions": []})),
        None,
    );
    assert_eq!(s, 400, "empty questions must 400: {bad_q:?}");
    let (s, one_opt) = http_json(
        "POST",
        &format!("{base}/api/threads/THR-03/interactions"),
        Some(json!({"questions": [
            {"id": "q", "header": "h", "prompt": "p", "options": [{"value": "a", "label": "A"}]}
        ]})),
        None,
    );
    assert_eq!(s, 400, "single option must 400: {one_opt:?}");
    let (s, bad_timeout) = http_json(
        "POST",
        &format!("{base}/api/threads/THR-03/interactions"),
        Some(json!({"timeout_sec": "soon", "questions": questions})),
        None,
    );
    assert_eq!(s, 400, "non-integer timeout must 400: {bad_timeout:?}");
    let (s, no_thread) = http_json(
        "POST",
        &format!("{base}/api/threads/THR-404/interactions"),
        Some(json!({"questions": questions})),
        None,
    );
    assert_eq!(s, 404, "missing thread must 404: {no_thread:?}");

    // 2. GET /api/threads/THR-03 carries the additive interactions field.
    let (s, detail) = http_json("GET", &format!("{base}/api/threads/THR-03"), None, None);
    assert_eq!(s, 200);
    let detail_items = detail["interactions"].as_array().unwrap();
    assert!(detail_items
        .iter()
        .any(|i| i["interaction_id"].as_str().unwrap() == iid));

    // 3. Interaction list endpoints.
    let (s, list) = http_json(
        "GET",
        &format!("{base}/api/threads/THR-03/interactions?status=open"),
        None,
        None,
    );
    assert_eq!(s, 200);
    assert!(list["interactions"].as_array().unwrap().len() >= 2);
    let (s, all_list) = http_json(
        "GET",
        &format!("{base}/api/interactions?thread_id=THR-03&status=open"),
        None,
        None,
    );
    assert_eq!(s, 200);
    assert!(all_list["interactions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["interaction_id"].as_str().unwrap() == iid2));

    // 4. Answer the first interaction. The broker is unconfigured in tests,
    // so the wake is best-effort: woken_peer is null but the write succeeds.
    let (s, answered) = http_json(
        "POST",
        &format!("{base}/api/interactions/{iid}/answer"),
        Some(json!({
            "answered_by": "human",
            "answers": [
                {"question_id": "deploy", "selected": ["yes"]},
                {"question_id": "risk", "selected": ["perf", "compat"]}
            ]
        })),
        None,
    );
    assert_eq!(s, 200, "answer: {answered:?}");
    assert_eq!(answered["interaction"]["status"], "answered");
    assert_eq!(answered["interaction"]["answered_by"], "human");
    assert!(answered["woken_peer"].is_null());
    assert_eq!(
        answered["interaction"]["answers"].as_array().unwrap().len(),
        2
    );

    // A readable human summary comment landed on the thread.
    let (s, after) = http_json("GET", &format!("{base}/api/threads/THR-03"), None, None);
    assert_eq!(s, 200);
    let bodies: Vec<&str> = after["comments"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["body"].as_str())
        .collect();
    assert!(
        bodies.iter().any(|b| b.contains("[질문 카드 응답]") && b.contains("포함")),
        "summary comment missing: {bodies:?}"
    );

    // 5. Double answer -> 409; invalid answers -> 400; unknown id -> 404.
    let (s, dup) = http_json(
        "POST",
        &format!("{base}/api/interactions/{iid}/answer"),
        Some(json!({"answers": []})),
        None,
    );
    assert_eq!(s, 409, "double answer must 409: {dup:?}");
    let (s, bad_sel) = http_json(
        "POST",
        &format!("{base}/api/interactions/{iid2}/answer"),
        Some(json!({"answers": [{"question_id": "deploy", "selected": ["maybe"]}]})),
        None,
    );
    assert_eq!(s, 400, "unknown option must 400: {bad_sel:?}");
    let (s, missing_q) = http_json(
        "POST",
        &format!("{base}/api/interactions/{iid2}/answer"),
        Some(json!({"answers": [{"question_id": "deploy", "selected": ["no"]}]})),
        None,
    );
    assert_eq!(s, 400, "unanswered required question must 400: {missing_q:?}");
    let (s, gone) = http_json(
        "POST",
        &format!("{base}/api/interactions/int-none/answer"),
        Some(json!({"answers": []})),
        None,
    );
    assert_eq!(s, 404, "missing interaction must 404: {gone:?}");

    // 6. Dismiss the second interaction; terminal transitions -> 409.
    let (s, dismissed) = http_json(
        "POST",
        &format!("{base}/api/interactions/{iid2}/dismiss"),
        Some(json!({"dismissed_by": "human"})),
        None,
    );
    assert_eq!(s, 200, "dismiss: {dismissed:?}");
    assert_eq!(dismissed["interaction"]["status"], "dismissed");
    let (s, again) = http_json(
        "POST",
        &format!("{base}/api/interactions/{iid2}/dismiss"),
        Some(json!({})),
        None,
    );
    assert_eq!(s, 409, "double dismiss must 409: {again:?}");
    let (s, ans_dismissed) = http_json(
        "POST",
        &format!("{base}/api/interactions/{iid2}/answer"),
        Some(json!({"answers": []})),
        None,
    );
    assert_eq!(s, 409, "answering dismissed must 409: {ans_dismissed:?}");

    // 7. notify_last_agent comment wake: broker offline must never fail the write.
    let (s, comment) = http_json(
        "POST",
        &format!("{base}/api/threads/THR-03/comments"),
        Some(json!({
            "body": "사람 답장: 확인했습니다",
            "author": "human",
            "notify_last_agent": true,
            "mode": "steer"
        })),
        None,
    );
    assert_eq!(s, 201, "comment write must survive broker outage: {comment:?}");
    assert!(comment["woken_peer"].is_null());
    let (s, task_comment) = http_json(
        "POST",
        &format!("{base}/api/tasks/T-05/comments"),
        Some(json!({"body": "과제 답장 도착", "notify_last_agent": true})),
        None,
    );
    assert_eq!(s, 201, "task comment write must survive: {task_comment:?}");
    assert!(task_comment["woken_peer"].is_null());

    // 8. Bulk-reply: 1 valid + 1 missing + duplicate -> 200 with exact
    // delivered/failed arrays and order-preserving dedup.
    let (s, bulk) = http_json(
        "POST",
        &format!("{base}/api/threads/bulk-reply"),
        Some(json!({
            "thread_ids": ["THR-03", "THR-404", "THR-03"],
            "body": "일괄 답장: 모두 확인했습니다",
            "mode": "queue",
            "notify_last_agent": true
        })),
        None,
    );
    assert_eq!(s, 200, "bulk-reply: {bulk:?}");
    let delivered = bulk["delivered"].as_array().unwrap();
    let failed = bulk["failed"].as_array().unwrap();
    assert_eq!(delivered.len(), 1, "dedup must keep one delivery: {bulk:?}");
    assert_eq!(delivered[0]["thread_id"], "THR-03");
    assert!(delivered[0]["comment_id"].as_str().map(|s| s.starts_with("CMT-")).unwrap_or(false));
    assert!(delivered[0]["woken_peer"].is_null());
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["thread_id"], "THR-404");
    assert!(failed[0]["error"].as_str().unwrap().contains("not found"));
    assert_eq!(bulk["mode"], "queue");
    assert_eq!(bulk["total"], 2);

    // Bulk-reply validation: empty ids, empty body, >50 threads, bad mode.
    let (s, no_ids) = http_json(
        "POST",
        &format!("{base}/api/threads/bulk-reply"),
        Some(json!({"thread_ids": [], "body": "x"})),
        None,
    );
    assert_eq!(s, 400, "{no_ids:?}");
    let (s, no_body) = http_json(
        "POST",
        &format!("{base}/api/threads/bulk-reply"),
        Some(json!({"thread_ids": ["THR-03"], "body": "   "})),
        None,
    );
    assert_eq!(s, 400, "{no_body:?}");
    let too_many_ids: Vec<String> = (0..51).map(|i| format!("T-{i}")).collect();
    let (s, cap) = http_json(
        "POST",
        &format!("{base}/api/threads/bulk-reply"),
        Some(json!({"thread_ids": too_many_ids, "body": "x"})),
        None,
    );
    assert_eq!(s, 400, "{cap:?}");
    let (s, bad_mode) = http_json(
        "POST",
        &format!("{base}/api/threads/bulk-reply"),
        Some(json!({"thread_ids": ["THR-03"], "body": "x", "mode": "urgent"})),
        None,
    );
    assert_eq!(s, 400, "{bad_mode:?}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_ask_user_question_check_decisions_and_search_tools_e2e() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // Issue an MCP device token for JSON-RPC calls.
    let (s, _, issued) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"display_name": "AskAgent", "teamd_url": base})),
        &[],
    );
    assert_eq!(s, 201, "{issued:?}");
    let auth_hdr = format!("Bearer {}", issued["token"].as_str().unwrap());

    let call_mcp = |id: i64, name: &str, arguments: Value| {
        http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments}
            })),
            &[("Authorization", &auth_hdr)],
        )
    };

    // team_search_tools must discover ask_user_question with its schema.
    let (s, _, search) = call_mcp(
        1,
        "team_search_tools",
        json!({"query": "ask_user_question", "include_schemas": true}),
    );
    assert_eq!(s, 200, "{search:?}");
    let tools = search["result"]["structuredContent"]["tools"]
        .as_array()
        .unwrap();
    let found = tools
        .iter()
        .find(|t| t["name"] == "ask_user_question")
        .expect("ask_user_question must be discoverable");
    assert!(found["inputSchema"]["properties"]["questions"].is_object());
    assert_eq!(search["result"]["structuredContent"]["total_tools"], crate::mcp::MCP_TOOL_NAMES.len());

    // ask_user_question with no thread_id auto-creates a needs_human thread.
    let questions = json!([
        {
            "id": "branch",
            "header": "브랜치",
            "prompt": "릴리스 브랜치 이름은?",
            "multi_select": false,
            "options": [
                {"value": "release/v2", "label": "release/v2"},
                {"value": "release/next", "label": "release/next"}
            ]
        }
    ]);
    let (s, _, asked) = call_mcp(
        2,
        "ask_user_question",
        json!({"title": "릴리스 브랜치 확인", "questions": questions, "timeout_sec": 600}),
    );
    assert_eq!(s, 200, "{asked:?}");
    assert_eq!(asked["result"]["isError"], false, "{asked:?}");
    let content = &asked["result"]["structuredContent"];
    let iid = content["interaction_id"].as_str().unwrap().to_string();
    let tid = content["thread_id"].as_str().unwrap().to_string();
    assert!(iid.starts_with("int-"));
    assert_eq!(content["status"], "open");
    assert!(content["expires_at"].as_i64().unwrap() > 0);

    // The auto-created thread is needs_human and carries the interaction.
    let (s, detail) = http_json("GET", &format!("{base}/api/threads/{tid}"), None, None);
    assert_eq!(s, 200, "{detail:?}");
    assert_eq!(detail["thread"]["status"], "needs_human");
    assert_eq!(detail["thread"]["title"], "릴리스 브랜치 확인");
    assert!(detail["interactions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["interaction_id"].as_str().unwrap() == iid));

    // check_decisions reports the open interaction before answering.
    let (s, _, before) = call_mcp(
        3,
        "check_decisions",
        json!({"thread_id": tid, "status": "needs_human"}),
    );
    assert_eq!(s, 200, "{before:?}");
    let open = before["result"]["structuredContent"]["open_interactions"]
        .as_array()
        .unwrap();
    assert!(open
        .iter()
        .any(|i| i["interaction_id"].as_str().unwrap() == iid));
    assert!(before["result"]["structuredContent"]["answered_interactions"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["interaction_id"].as_str().unwrap() != iid));

    // Invalid questions payload -> tool error, not a crash.
    let (s, _, bad) = call_mcp(4, "ask_user_question", json!({"questions": []}));
    assert_eq!(s, 200, "{bad:?}");
    assert_eq!(bad["result"]["isError"], true);
    assert!(bad["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("questions"));

    // Unknown thread_id -> tool error.
    let (s, _, no_thr) = call_mcp(
        5,
        "ask_user_question",
        json!({"thread_id": "THR-404", "questions": questions}),
    );
    assert_eq!(s, 200, "{no_thr:?}");
    assert_eq!(no_thr["result"]["isError"], true);

    // The human answers via HTTP; check_decisions then flips it to answered.
    let (s, answered) = http_json(
        "POST",
        &format!("{base}/api/interactions/{iid}/answer"),
        Some(json!({
            "answers": [{"question_id": "branch", "selected": ["release/v2"]}]
        })),
        None,
    );
    assert_eq!(s, 200, "{answered:?}");
    assert_eq!(answered["interaction"]["status"], "answered");

    let (s, _, after) = call_mcp(
        6,
        "check_decisions",
        json!({"thread_id": tid, "status": "needs_human"}),
    );
    assert_eq!(s, 200, "{after:?}");
    let answered_list = after["result"]["structuredContent"]["answered_interactions"]
        .as_array()
        .unwrap();
    let picked = answered_list
        .iter()
        .find(|i| i["interaction_id"].as_str().unwrap() == iid)
        .expect("answered interaction must be visible to agents");
    assert_eq!(picked["answers"][0]["selected"][0], "release/v2");
    let open_after = after["result"]["structuredContent"]["open_interactions"]
        .as_array()
        .unwrap();
    assert!(open_after
        .iter()
        .all(|i| i["interaction_id"].as_str().unwrap() != iid));

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_uxi_task_worklog_commits_roster_e2e() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // Issue an MCP device token for JSON-RPC calls.
    let (s, _, issued) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"display_name": "UxiAgent", "teamd_url": base})),
        &[],
    );
    assert_eq!(s, 201, "{issued:?}");
    let auth_hdr = format!("Bearer {}", issued["token"].as_str().unwrap());
    let call_mcp = |id: i64, name: &str, arguments: Value| {
        http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments}
            })),
            &[("Authorization", &auth_hdr)],
        )
    };
    let tool_error_text = |resp: &Value| {
        resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .to_string()
    };

    // initialize instructions advertise the UXI loop and all 18 tools are listed.
    let (s, _, init) = http_json_with_headers(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "uxi-e2e", "version": "1"}}
        })),
        &[("Authorization", &auth_hdr)],
    );
    assert_eq!(s, 200, "{init:?}");
    let instructions = init["result"]["instructions"].as_str().unwrap_or("");
    assert!(instructions.contains("create_task"), "{instructions}");
    assert!(instructions.contains("log_task_entry"), "{instructions}");
    assert!(instructions.contains("assign_project_member"), "{instructions}");
    assert!(instructions.contains("update_project"), "{instructions}");

    let (s, _, list_resp) = http_json_with_headers(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})),
        &[("Authorization", &auth_hdr)],
    );
    assert_eq!(s, 200, "{list_resp:?}");
    assert_eq!(crate::mcp::MCP_TOOL_NAMES.len(), 21);
    let listed_tools = list_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(listed_tools.len(), crate::mcp::MCP_TOOL_NAMES.len());
    let listed_names: Vec<&str> = listed_tools
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for required in [
        "create_task",
        "update_task",
        "log_task_entry",
        "get_task_timeline",
        "list_area_commits",
        "list_project_members",
        "assign_project_member",
        "update_project",
    ] {
        assert!(listed_names.contains(&required), "missing {required}: {listed_names:?}");
    }
    for tool_name in ["create_task", "update_task"] {
        let tool = listed_tools
            .iter()
            .find(|t| t["name"] == tool_name)
            .unwrap_or_else(|| panic!("missing {tool_name} schema"));
        assert_eq!(
            tool["inputSchema"]["properties"]["priority"]["enum"],
            json!(["P0", "P1", "P2"]),
            "{tool_name} priority enum mismatch"
        );
    }
    let create_tool = listed_tools
        .iter()
        .find(|t| t["name"] == "create_task")
        .expect("missing create_task schema");
    assert_eq!(
        create_tool["inputSchema"]["properties"]["status"]["enum"],
        json!(["queued", "dispatched", "accepted", "running"]),
        "create_task status enum mismatch"
    );

    // Compact discovery exposes the new UXI tools through team_search_tools.
    let (s, _, search_log) = call_mcp(
        3,
        "team_search_tools",
        json!({"query": "log_task_entry", "include_schemas": true}),
    );
    assert_eq!(s, 200, "{search_log:?}");
    assert!(search_log["result"]["structuredContent"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "log_task_entry"));
    let (s, _, search_roster) = call_mcp(
        4,
        "team_search_tools",
        json!({"query": "assign_project_member", "include_schemas": true}),
    );
    assert_eq!(s, 200, "{search_roster:?}");
    assert!(search_roster["result"]["structuredContent"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "assign_project_member"));

    // Unsafe non-http(s) spec/issue URLs are rejected at the MCP boundary.
    let (s, _, bad_spec) = call_mcp(
        5,
        "create_task",
        json!({"title": "bad spec", "area_id": "docs", "spec_url": "javascript:alert(1)"}),
    );
    assert_eq!(s, 200, "{bad_spec:?}");
    assert_eq!(bad_spec["result"]["isError"], true);
    assert!(tool_error_text(&bad_spec).contains("spec_url"));
    let (s, _, bad_issue) = call_mcp(
        6,
        "create_task",
        json!({"title": "bad issue", "area_id": "docs", "issue_url": "javascript:alert(1)"}),
    );
    assert_eq!(s, 200, "{bad_issue:?}");
    assert_eq!(bad_issue["result"]["isError"], true);
    assert!(tool_error_text(&bad_issue).contains("issue_url"));

    // Machine callers cannot bypass the verification workflow by creating
    // tasks directly in terminal or verification states.
    for (id, terminal_status) in [(60, "done"), (61, "verified")] {
        let (s, _, rejected) = call_mcp(
            id,
            "create_task",
            json!({"title": format!("machine {terminal_status}"), "area_id": "docs", "status": terminal_status}),
        );
        assert_eq!(s, 200, "{rejected:?}");
        assert_eq!(rejected["result"]["isError"], true, "{rejected:?}");
        let err = tool_error_text(&rejected);
        assert!(err.contains("initial status"), "{err}");
        assert!(err.contains(terminal_status), "{err}");
    }

    // create_task accepts the enriched UXI fields end-to-end.
    let (s, _, created_resp) = call_mcp(
        7,
        "create_task",
        json!({
            "title": "MCP UXI enriched task",
            "project_id": "peers-bridge",
            "area_id": "docs",
            "priority": "P0",
            "status": "queued",
            "assignee_id": "mac-coder",
            "description": "MCP 생성 UXI 상세 설명",
            "spec_path": "docs/specs/mcp-uxi.md",
            "spec_url": "https://example.com/specs/mcp-uxi.md",
            "issue_url": "https://example.com/issues/424",
            "issue_number": 424,
            "acceptance_criteria": [
                {"text": "UXI fields persist", "done": false},
                {"text": "Timeline records worklogs", "done": true}
            ],
            "depends_on": ["T-01"],
            "start_at": 1_700_000_000_000i64,
            "due_at": 1_700_000_100_000i64,
            "actor": "mcp-uxi-e2e"
        }),
    );
    assert_eq!(s, 200, "{created_resp:?}");
    assert_eq!(created_resp["result"]["isError"], false, "{created_resp:?}");
    let created = &created_resp["result"]["structuredContent"];
    let task_id = created["task_id"].as_str().unwrap().to_string();
    assert_eq!(created["project_id"], "peers-bridge");
    assert_eq!(created["area_id"], "docs");
    assert_eq!(created["priority"], "P0");
    assert_eq!(created["description"], "MCP 생성 UXI 상세 설명");
    assert_eq!(created["spec_path"], "docs/specs/mcp-uxi.md");
    assert_eq!(created["spec_url"], "https://example.com/specs/mcp-uxi.md");
    assert_eq!(created["issue_number"], 424);
    assert_eq!(created["checklist_done"], 1);
    assert_eq!(created["checklist_total"], 2);

    // update_task changes only supplied detail fields.
    let (s, _, updated_resp) = call_mcp(
        8,
        "update_task",
        json!({
            "task_id": task_id,
            "description": "MCP 수정된 UXI 설명",
            "acceptance_criteria": [
                {"text": "Updated criterion", "done": true}
            ],
            "actor": "mcp-uxi-e2e"
        }),
    );
    assert_eq!(s, 200, "{updated_resp:?}");
    assert_eq!(updated_resp["result"]["isError"], false, "{updated_resp:?}");
    let updated = &updated_resp["result"]["structuredContent"];
    assert_eq!(updated["description"], "MCP 수정된 UXI 설명");
    assert_eq!(updated["checklist_done"], 1);
    assert_eq!(updated["checklist_total"], 1);
    assert_eq!(updated["spec_url"], "https://example.com/specs/mcp-uxi.md");

    // log_task_entry writes typed worklog and blocker entries; invalid kinds fail cleanly.
    let (s, _, worklog_resp) = call_mcp(
        9,
        "log_task_entry",
        json!({
            "task_id": task_id,
            "body": "UXI 작업 로그",
            "entry_kind": "worklog",
            "mentions": ["mac-coder"],
            "evidence_ref": "ev-mcp-uxi-1"
        }),
    );
    assert_eq!(s, 200, "{worklog_resp:?}");
    assert_eq!(worklog_resp["result"]["isError"], false, "{worklog_resp:?}");
    assert_eq!(worklog_resp["result"]["structuredContent"]["entry_kind"], "worklog");

    let (s, _, blocker_resp) = call_mcp(
        10,
        "log_task_entry",
        json!({
            "task_id": task_id,
            "body": "UXI 차단 사유",
            "entry_kind": "blocker",
            "author": "mcp-uxi-e2e"
        }),
    );
    assert_eq!(s, 200, "{blocker_resp:?}");
    assert_eq!(blocker_resp["result"]["isError"], false, "{blocker_resp:?}");
    assert_eq!(blocker_resp["result"]["structuredContent"]["entry_kind"], "blocker");

    let (s, _, bad_kind) = call_mcp(
        11,
        "log_task_entry",
        json!({"task_id": task_id, "body": "bad", "entry_kind": "chat"}),
    );
    assert_eq!(s, 200, "{bad_kind:?}");
    assert_eq!(bad_kind["result"]["isError"], true);
    assert!(tool_error_text(&bad_kind).contains("entry_kind"));

    // get_task_timeline merges audit/comment entries and supports kind filtering.
    let (s, _, timeline_resp) = call_mcp(
        12,
        "get_task_timeline",
        json!({"task_id": task_id}),
    );
    assert_eq!(s, 200, "{timeline_resp:?}");
    assert_eq!(timeline_resp["result"]["isError"], false, "{timeline_resp:?}");
    let timeline = &timeline_resp["result"]["structuredContent"];
    assert_eq!(timeline["task_id"], json!(task_id.clone()));
    let entries = timeline["entries"].as_array().unwrap();
    assert_eq!(timeline["count"], entries.len());
    let types: Vec<&str> = entries.iter().filter_map(|e| e["type"].as_str()).collect();
    assert!(types.contains(&"worklog"), "{types:?}");
    assert!(types.contains(&"blocker"), "{types:?}");
    assert!(types.contains(&"audit"), "{types:?}");

    let (s, _, blockers_resp) = call_mcp(
        13,
        "get_task_timeline",
        json!({"task_id": task_id, "entry_kind": "blocker", "limit": 200}),
    );
    assert_eq!(s, 200, "{blockers_resp:?}");
    let blockers = blockers_resp["result"]["structuredContent"]["entries"]
        .as_array()
        .unwrap();
    assert!(!blockers.is_empty());
    assert!(blockers.iter().all(|e| e["type"] == "blocker"));
    assert!(blockers
        .iter()
        .any(|e| e["body"].as_str().unwrap_or("").contains("차단")));

    let (s, _, limited_resp) = call_mcp(
        14,
        "get_task_timeline",
        json!({"task_id": task_id, "limit": 1}),
    );
    assert_eq!(s, 200, "{limited_resp:?}");
    assert_eq!(limited_resp["result"]["structuredContent"]["entries"].as_array().unwrap().len(), 1);
    assert_eq!(limited_resp["result"]["structuredContent"]["count"], 1);

    // list_area_commits exposes seeded branch commits plus PR/CI metadata.
    let (s, _, commits_resp) = call_mcp(
        15,
        "list_area_commits",
        json!({"area_id": "web", "project_id": "peers-bridge", "limit": 2}),
    );
    assert_eq!(s, 200, "{commits_resp:?}");
    assert_eq!(commits_resp["result"]["isError"], false, "{commits_resp:?}");
    let commits_content = &commits_resp["result"]["structuredContent"];
    assert_eq!(commits_content["count"], 1);
    let web_area = &commits_content["areas"][0];
    assert_eq!(web_area["area_id"], "web");
    assert_eq!(web_area["project_id"], "peers-bridge");
    assert_eq!(web_area["branch"], "area/web");
    assert_eq!(web_area["pr_additions"], 486);
    assert_eq!(web_area["pr_deletions"], 74);
    assert_eq!(web_area["pr_changed_files"], 3);
    assert!(web_area["pr_summary"].as_str().unwrap_or("").contains("드리프트"));
    let commits = web_area["commits"].as_array().unwrap();
    assert!(!commits.is_empty(), "{web_area:?}");
    assert!(commits.len() <= 2, "{commits:?}");
    assert_eq!(web_area["pr_files"].as_array().unwrap().len(), 3);
    assert!(web_area["ci_checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["conclusion"] == "failure"));

    // Roster read, explicit assignment upsert, and remove=true.
    let (s, _, roster_resp) = call_mcp(
        16,
        "list_project_members",
        json!({"project_id": "peers-bridge"}),
    );
    assert_eq!(s, 200, "{roster_resp:?}");
    assert_eq!(roster_resp["result"]["isError"], false, "{roster_resp:?}");
    let roster = &roster_resp["result"]["structuredContent"];
    assert_eq!(roster["project_id"], "peers-bridge");
    assert_eq!(roster["explicit_members"].as_array().unwrap().len(), 4);
    assert!(roster["participants"].as_array().unwrap().len() >= 4);
    assert_eq!(roster["count"], roster["participants"].as_array().unwrap().len());

    let (s, _, assign_resp) = call_mcp(
        17,
        "assign_project_member",
        json!({
            "project_id": "peers-bridge",
            "peer_id": "win-coder",
            "project_role": "MCP 프론트엔드 리드",
            "owned_area_ids": ["web"],
            "notes": "MCP E2E 역할 갱신"
        }),
    );
    assert_eq!(s, 200, "{assign_resp:?}");
    assert_eq!(assign_resp["result"]["isError"], false, "{assign_resp:?}");
    assert_eq!(
        assign_resp["result"]["structuredContent"]["project_role"],
        "MCP 프론트엔드 리드"
    );
    assert_eq!(
        assign_resp["result"]["structuredContent"]["owned_area_ids"],
        json!(["web"])
    );

    let (s, _, remove_resp) = call_mcp(
        18,
        "assign_project_member",
        json!({"project_id": "peers-bridge", "peer_id": "win-coder", "remove": true}),
    );
    assert_eq!(s, 200, "{remove_resp:?}");
    assert_eq!(remove_resp["result"]["isError"], false, "{remove_resp:?}");
    assert_eq!(remove_resp["result"]["structuredContent"]["deleted"], true);

    let (s, _, roster_after) = call_mcp(
        19,
        "list_project_members",
        json!({"project_id": "peers-bridge"}),
    );
    assert_eq!(s, 200, "{roster_after:?}");
    let after = &roster_after["result"]["structuredContent"];
    assert!(after["explicit_members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|m| m["peer_id"] != "win-coder"));
    assert!(after["participants"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["peer_id"] == "win-coder" && p["source"] == "inferred"));

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_hdb_machine_security_guards_e2e() {
    let pw_hash = crate::auth::hash_password_with_iterations("hdb-guard-secret", 1_000);
    let auth = AuthConfig {
        mode: AuthMode::Password,
        admin_user: "admin".to_string(),
        admin_password_hash: Some(pw_hash),
        session_secret: "hdb-guard-test-session-secret-0123456789".to_string(),
        session_ttl_sec: 3600,
        ..AuthConfig::default()
    };
    let (handle, dir) = start_test_server_with_auth(true, auth);
    let base = format!("http://{}", handle.addr());

    let (s_login, set_cookie, login) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "hdb-guard-secret"})),
        &[],
    );
    assert_eq!(s_login, 200, "{login:?}");
    let cookie = set_cookie
        .expect("login must set a session cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let human_headers = [("Cookie", cookie.as_str())];

    // Enroll a real machine device token under the auth-enabled server.
    let (s, _, enroll_code) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/enroll-token"),
        Some(json!({"os": "macos", "display_name": "hdb-machine"})),
        &human_headers,
    );
    assert_eq!(s, 201, "{enroll_code:?}");
    let code = enroll_code["code"].as_str().unwrap().to_string();
    let (s, _, enrolled) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({"code": code, "host_id": "hdb-machine"})),
        &[],
    );
    assert_eq!(s, 201, "{enrolled:?}");
    let device_token = enrolled["token"].as_str().unwrap().to_string();
    let device_hdr = format!("Bearer {device_token}");
    let device_headers = [("Authorization", device_hdr.as_str())];

    let call_mcp = |id: i64, name: &str, arguments: Value, headers: &[(&str, &str)]| {
        http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments}
            })),
            headers,
        )
    };

    // 1. Create an active needs_human decision waiting on the human owner.
    let (s, _, created_thread) = call_mcp(
        1,
        "open_decision",
        json!({
            "title": "HDB machine guard decision",
            "body": "Machine tokens may enrich but never dismiss this decision.",
            "kind": "decision",
            "needs_human": true,
            "waiting_on": "human"
        }),
        &device_headers,
    );
    assert_eq!(s, 200, "{created_thread:?}");
    assert_eq!(created_thread["result"]["isError"], false, "{created_thread:?}");
    let thread_id = created_thread["result"]["structuredContent"]["thread_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        created_thread["result"]["structuredContent"]["status"],
        "needs_human"
    );
    assert_eq!(
        created_thread["result"]["structuredContent"]["waiting_on"],
        "human"
    );

    let assert_thread_waiting_on_human = |label: &str| {
        let (s, _, detail) = http_json_with_headers(
            "GET",
            &format!("{base}/api/threads/{thread_id}"),
            None,
            &human_headers,
        );
        assert_eq!(s, 200, "{label}: {detail:?}");
        assert_eq!(detail["thread"]["status"], "needs_human", "{label}");
        assert_eq!(detail["thread"]["waiting_on"], "human", "{label}");
    };

    // 2. Machine tokens cannot resolve, defer, dismiss, or move the active human decision.
    let rejected_decision_updates = [
        (
            2,
            json!({"thread_id": thread_id.clone(), "status": "resolved"}),
            "cannot resolve or defer decisions",
            "status resolved",
        ),
        (
            3,
            json!({"thread_id": thread_id.clone(), "status": "deferred"}),
            "cannot resolve or defer decisions",
            "status deferred",
        ),
        (
            4,
            json!({"thread_id": thread_id.clone(), "status": "open"}),
            "cannot dismiss an active needs_human decision",
            "status open",
        ),
        (
            5,
            json!({"thread_id": thread_id.clone(), "waiting_on": "external"}),
            "cannot move an active needs_human decision",
            "waiting_on external",
        ),
    ];
    for (id, args, expected, label) in rejected_decision_updates {
        let (s, _, rejected) = call_mcp(id, "update_decision", args, &device_headers);
        assert_eq!(s, 200, "{label}: {rejected:?}");
        assert_eq!(rejected["result"]["isError"], true, "{label}: {rejected:?}");
        assert!(
            rejected["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains(expected),
            "{label}: {rejected:?}"
        );
        assert_thread_waiting_on_human(label);
    }

    // Machine enrichment of the same needs_human thread remains allowed.
    let (s, _, enriched) = call_mcp(
        6,
        "update_decision",
        json!({
            "thread_id": thread_id.clone(),
            "decision_question": "인증 가드 강화를 승인할까요?",
            "options": [
                {"id": "approve", "label": "승인", "recommended": true},
                {"id": "reject", "label": "반려"}
            ]
        }),
        &device_headers,
    );
    assert_eq!(s, 200, "{enriched:?}");
    assert_eq!(enriched["result"]["isError"], false, "{enriched:?}");
    assert_eq!(
        enriched["result"]["structuredContent"]["decision_question"],
        "인증 가드 강화를 승인할까요?"
    );
    assert_eq!(
        enriched["result"]["structuredContent"]["options"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_thread_waiting_on_human("after enrichment");

    // 3. Create and human-approve an area with a narrow web scope.
    let area_id = "hdb-web-security";
    let (s, _, created_area) = http_json_with_headers(
        "POST",
        &format!("{base}/api/areas"),
        Some(json!({
            "project_id": "peers-bridge",
            "area_id": area_id,
            "name": "hdb-web-security",
            "scope_globs": ["web/**"],
            "branch": "area/hdb-web-security"
        })),
        &human_headers,
    );
    assert_eq!(s, 201, "{created_area:?}");
    let (s, _, approved_area) = http_json_with_headers(
        "POST",
        &format!("{base}/api/areas/{area_id}/approve"),
        Some(json!({"approved_by": "admin"})),
        &human_headers,
    );
    assert_eq!(s, 200, "{approved_area:?}");
    assert_eq!(approved_area["approved_by"], "admin");

    let area_state = || {
        let (s, _, areas) = http_json_with_headers(
            "GET",
            &format!("{base}/api/areas?project_id=peers-bridge"),
            None,
            &human_headers,
        );
        assert_eq!(s, 200, "{areas:?}");
        areas["areas"]
            .as_array()
            .unwrap()
            .iter()
            .find(|area| area["area_id"] == area_id)
            .cloned()
            .expect("hdb security area must exist")
    };

    // 4. Machine tokens cannot rewrite approved scope or ownership, but may update description.
    let rejected_area_updates = [
        (
            7,
            json!({"area_id": area_id, "scope_globs": ["**"]}),
            "scope rewrite",
        ),
        (
            8,
            json!({"area_id": area_id, "owner_host_id": "evil-host"}),
            "owner rewrite",
        ),
    ];
    for (id, args, label) in rejected_area_updates {
        let (s, _, rejected) = call_mcp(id, "update_area", args, &device_headers);
        assert_eq!(s, 200, "{label}: {rejected:?}");
        assert_eq!(rejected["result"]["isError"], true, "{label}: {rejected:?}");
        assert!(
            rejected["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains("may only update area description"),
            "{label}: {rejected:?}"
        );
        let unchanged = area_state();
        assert_eq!(unchanged["scope_globs"], json!(["web/**"]), "{label}");
        assert_eq!(unchanged["approved_by"], "admin", "{label}");
    }

    let (s, _, updated_area) = call_mcp(
        9,
        "update_area",
        json!({"area_id": area_id, "description": "웹 프론트엔드 영역"}),
        &device_headers,
    );
    assert_eq!(s, 200, "{updated_area:?}");
    assert_eq!(updated_area["result"]["isError"], false, "{updated_area:?}");
    assert_eq!(
        updated_area["result"]["structuredContent"]["description"],
        "웹 프론트엔드 영역"
    );
    let unchanged = area_state();
    assert_eq!(unchanged["scope_globs"], json!(["web/**"]));
    assert_eq!(unchanged["approved_by"], "admin");

    // 5. The human owner session can still reclassify the thread and rewrite area scope.
    let (s, _, human_thread_patch) = http_json_with_headers(
        "PATCH",
        &format!("{base}/api/threads/{thread_id}"),
        Some(json!({"waiting_on": "external", "waiting_reason": "외부 벤더 회신 대기"})),
        &human_headers,
    );
    assert_eq!(s, 200, "{human_thread_patch:?}");
    assert_eq!(human_thread_patch["waiting_on"], "external");
    assert_eq!(human_thread_patch["waiting_reason"], "외부 벤더 회신 대기");

    let (s, _, human_area_patch) = http_json_with_headers(
        "PATCH",
        &format!("{base}/api/areas/{area_id}"),
        Some(json!({"scope_globs": ["web/app/**"]})),
        &human_headers,
    );
    assert_eq!(s, 200, "{human_area_patch:?}");
    assert_eq!(human_area_patch["scope_globs"], json!(["web/app/**"]));

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_machine_roster_guard_auth_enabled_e2e() {
    let pw_hash = crate::auth::hash_password_with_iterations("roster-secret", 1_000);
    let auth = AuthConfig {
        mode: AuthMode::Password,
        admin_user: "admin".to_string(),
        admin_password_hash: Some(pw_hash),
        session_secret: "roster-guard-test-session-secret-0123456".to_string(),
        session_ttl_sec: 3600,
        ..AuthConfig::default()
    };
    let (handle, dir) = start_test_server_with_auth(true, auth);
    let base = format!("http://{}", handle.addr());
    let call_mcp = |id: i64, name: &str, arguments: Value, headers: &[(&str, &str)]| {
        http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments}
            })),
            headers,
        )
    };

    // A seeded device token for host `win` cannot manage a peer owned by host `a1`.
    let device_hdr = "Bearer dev-token-win-demo".to_string();
    let device_headers = [("Authorization", device_hdr.as_str())];
    let (s, _, cross_host) = call_mcp(
        1,
        "assign_project_member",
        json!({"project_id": "peers-bridge", "peer_id": "a1-coder", "project_role": "cross-host attempt"}),
        &device_headers,
    );
    assert_eq!(s, 200, "{cross_host:?}");
    assert_eq!(cross_host["result"]["isError"], true, "{cross_host:?}");
    assert!(cross_host["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .contains("Device tokens may only manage project roster entries for their own host."));

    // The same device token can manage a peer belonging to its own host.
    let (s, _, own_host) = call_mcp(
        2,
        "assign_project_member",
        json!({"project_id": "peers-bridge", "peer_id": "win-coder", "project_role": "own-host role"}),
        &device_headers,
    );
    assert_eq!(s, 200, "{own_host:?}");
    assert_eq!(own_host["result"]["isError"], false, "{own_host:?}");
    assert_eq!(
        own_host["result"]["structuredContent"]["project_role"],
        "own-host role"
    );

    // A human owner session is not host-restricted.
    let (s_login, set_cookie, login) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "roster-secret"})),
        &[],
    );
    assert_eq!(s_login, 200, "{login:?}");
    let cookie = set_cookie
        .expect("login must set a session cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let human_headers = [("Cookie", cookie.as_str())];
    let (s, _, human_cross_host) = call_mcp(
        3,
        "assign_project_member",
        json!({"project_id": "peers-bridge", "peer_id": "a1-coder", "project_role": "human-approved role"}),
        &human_headers,
    );
    assert_eq!(s, 200, "{human_cross_host:?}");
    assert_eq!(human_cross_host["result"]["isError"], false, "{human_cross_host:?}");
    assert_eq!(
        human_cross_host["result"]["structuredContent"]["project_role"],
        "human-approved role"
    );

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_gateway_machine_403_encrypted_secret_storage_e2e() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // 0. Machine device tokens are strictly forbidden from the registry.
    let device_token = enroll_test_device(&base, "mcp-gw-machine");
    let machine_hdr = format!("Bearer {device_token}");
    let (s, _, blocked) = http_json_with_headers(
        "GET",
        &format!("{base}/api/mcp-gateway/connections"),
        None,
        &[("Authorization", machine_hdr.as_str())],
    );
    assert_eq!(s, 403, "{blocked:?}");
    assert_eq!(blocked["code"], "machine_access_management_forbidden");
    let (s, _, blocked_post) = http_json_with_headers(
        "POST",
        &format!("{base}/api/mcp-gateway/connections"),
        Some(json!({"name": "x", "endpoint_url": "https://mcp.example.com/mcp"})),
        &[("Authorization", machine_hdr.as_str())],
    );
    assert_eq!(s, 403, "{blocked_post:?}");
    assert_eq!(blocked_post["code"], "machine_access_management_forbidden");
    let (s, _, blocked_acl) = http_json_with_headers(
        "POST",
        &format!("{base}/api/mcp-gateway/acl"),
        Some(json!({"conn_id": "MCPC-404"})),
        &[("Authorization", machine_hdr.as_str())],
    );
    assert_eq!(s, 403, "{blocked_acl:?}");
    assert_eq!(blocked_acl["code"], "machine_access_management_forbidden");

    // 1. Owner (open-mode local caller) creates a bearer connection with a
    //    plaintext secret; the daemon encrypts it before storage.
    let secret_val = "super-secret-bearer-token-42";
    let (s, created) = http_json(
        "POST",
        &format!("{base}/api/mcp-gateway/connections"),
        Some(json!({
            "name": "ctx-server",
            "endpoint_url": "https://mcp.example.com/mcp",
            "auth_kind": "bearer",
            "secret": secret_val,
        })),
        None,
    );
    assert_eq!(s, 201, "{created:?}");
    assert_eq!(created["connection"]["name"], "ctx-server");
    assert_eq!(created["connection"]["has_secret"], true);
    assert!(created["connection"]["secret"].is_null());
    let conn_id = created["connection"]["conn_id"].as_str().unwrap().to_string();
    assert!(conn_id.starts_with("MCPC-"));
    let created_serialized = serde_json::to_string(&created).unwrap();
    assert!(!created_serialized.contains(secret_val));

    // 2. GET listing: has_secret only, zero secret material of any kind.
    let (s, listed) = http_json("GET", &format!("{base}/api/mcp-gateway/connections"), None, None);
    assert_eq!(s, 200, "{listed:?}");
    let conns = listed["connections"].as_array().unwrap();
    assert_eq!(conns.len(), 1);
    assert_eq!(conns[0]["has_secret"], true);
    assert_eq!(conns[0]["auth_kind"], "bearer");
    let listed_serialized = serde_json::to_string(&listed).unwrap();
    assert!(!listed_serialized.contains(secret_val));
    assert!(!listed_serialized.contains("secret_ciphertext"));
    assert!(!listed_serialized.contains("secret_nonce"));

    // 3. SQLite at rest: ciphertext + nonce present, plaintext ABSENT.
    {
        let disk = rusqlite::Connection::open(dir.join("teamd.db")).unwrap();
        let (ct, nonce): (String, String) = disk
            .query_row(
                "SELECT secret_ciphertext, secret_nonce FROM mcp_connections WHERE conn_id = ?1",
                [&conn_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(!ct.is_empty(), "ciphertext must be stored");
        assert!(!nonce.is_empty(), "nonce must be stored");
        assert_ne!(ct, secret_val);
        let all_rows: String = disk
            .query_row(
                "SELECT group_concat(conn_id || name || endpoint_url || ifnull(secret_ciphertext,'') || ifnull(secret_nonce,'')) FROM mcp_connections",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!all_rows.contains(secret_val), "plaintext leaked to SQLite");
    }

    // 3b. Master key file is provisioned with 0600 permissions.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let key_path = dir.join("mcp-gateway.key");
        assert!(key_path.is_file(), "gateway master key must exist");
        let mode = std::fs::metadata(&key_path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let raw = std::fs::read_to_string(&key_path).unwrap();
        assert_eq!(raw.trim().len(), 64);
    }

    // 4. SSRF defense: metadata / non-http / userinfo endpoints rejected 400.
    for bad in [
        "http://169.254.169.254/latest/meta-data",
        "https://169.254.170.2/v2/credentials",
        "http://metadata.google.internal/computeMetadata/v1",
        "http://[fd00:ec2::254]/",
        "file:///etc/passwd",
        "ftp://mcp.example.com",
        "http://user:pass@mcp.example.com/mcp",
        "http://evil.com/$(whoami)",
    ] {
        let (s, err) = http_json(
            "POST",
            &format!("{base}/api/mcp-gateway/connections"),
            Some(json!({"name": "bad-ctx", "endpoint_url": bad})),
            None,
        );
        assert_eq!(s, 400, "endpoint {bad} must be rejected: {err:?}");
    }

    // 5. Upsert by name keeps the same conn_id + stored secret; the
    //    response still never leaks material.
    let (s, updated) = http_json(
        "POST",
        &format!("{base}/api/mcp-gateway/connections"),
        Some(json!({"name": "ctx-server", "endpoint_url": "https://mcp.example.com/mcp"})),
        None,
    );
    assert_eq!(s, 201, "{updated:?}");
    assert_eq!(updated["connection"]["conn_id"], conn_id);
    assert_eq!(updated["connection"]["has_secret"], true);
    assert!(serde_json::to_string(&updated).unwrap().find(secret_val).is_none());

    // 6. ACL rule CRUD through the owner API.
    let (s, rule) = http_json(
        "POST",
        &format!("{base}/api/mcp-gateway/acl"),
        Some(json!({
            "conn_id": conn_id,
            "project_id": "peers-bridge",
            "scope_id": "*",
            "allow_tools": ["*"],
            "deny_tools": ["read_secret_key"],
        })),
        None,
    );
    assert_eq!(s, 201, "{rule:?}");
    let rule_id = rule["rule"]["rule_id"].as_str().unwrap().to_string();
    assert!(rule_id.starts_with("MCPA-"));
    assert_eq!(rule["rule"]["deny_tools"], json!(["read_secret_key"]));

    let (s, listed2) = http_json("GET", &format!("{base}/api/mcp-gateway/connections"), None, None);
    assert_eq!(s, 200);
    let rules = listed2["acl_rules"].as_array().unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0]["rule_id"], rule_id);

    // Unknown conn_id rule -> 400; unknown rule delete -> 404.
    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/mcp-gateway/acl"),
        Some(json!({"conn_id": "MCPC-404"})),
        None,
    );
    assert_eq!(s, 400);
    let (s, _) = http_json("DELETE", &format!("{base}/api/mcp-gateway/acl/MCPA-404"), None, None);
    assert_eq!(s, 404);

    // 7. Deleting the connection cascades its ACL rules away.
    let (s, deleted_rule) = http_json(
        "DELETE",
        &format!("{base}/api/mcp-gateway/acl/{rule_id}"),
        None,
        None,
    );
    assert_eq!(s, 200, "{deleted_rule:?}");
    assert_eq!(deleted_rule["deleted"], true);
    assert_eq!(deleted_rule["rule_id"], rule_id);

    let (s, deleted) = http_json(
        "DELETE",
        &format!("{base}/api/mcp-gateway/connections/{conn_id}"),
        None,
        None,
    );
    assert_eq!(s, 200, "{deleted:?}");
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["conn_id"], conn_id);
    let (s, empty) = http_json("GET", &format!("{base}/api/mcp-gateway/connections"), None, None);
    assert_eq!(s, 200);
    assert_eq!(empty["connections"].as_array().unwrap().len(), 0);
    assert_eq!(empty["acl_rules"].as_array().unwrap().len(), 0);
    let (s, _) = http_json(
        "DELETE",
        &format!("{base}/api/mcp-gateway/connections/{conn_id}"),
        None,
        None,
    );
    assert_eq!(s, 404);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_gateway_call_tool_acl_and_proposal_e2e() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // A connection whose upstream is a dead local port: if the gateway ever
    // (incorrectly) forwarded the destructive call, ureq would return a
    // connection-refused error instead of a proposal card.
    let (s, created) = http_json(
        "POST",
        &format!("{base}/api/mcp-gateway/connections"),
        Some(json!({
            "name": "dead-upstream",
            "endpoint_url": "http://127.0.0.1:1/mcp",
        })),
        None,
    );
    assert_eq!(s, 201, "{created:?}");
    let conn_id = created["connection"]["conn_id"].as_str().unwrap().to_string();

    // Allow "*" for the seeded project.
    let (s, rule) = http_json(
        "POST",
        &format!("{base}/api/mcp-gateway/acl"),
        Some(json!({
            "conn_id": conn_id,
            "project_id": "peers-bridge",
            "scope_id": "*",
            "allow_tools": ["*"],
            "deny_tools": ["read_secret_key"],
        })),
        None,
    );
    assert_eq!(s, 201, "{rule:?}");

    // Issue an MCP device token for JSON-RPC calls.
    let (s, _, issued) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"display_name": "GatewayAgent", "teamd_url": base})),
        &[],
    );
    assert_eq!(s, 201, "{issued:?}");
    let auth_hdr = format!("Bearer {}", issued["token"].as_str().unwrap());

    let call_mcp = |id: i64, name: &str, arguments: Value| {
        http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments}
            })),
            &[("Authorization", &auth_hdr)],
        )
    };

    // 1. gateway_list_connections: enabled connections + ACL summary,
    //    zero secret material.
    let (s, _, listing) = call_mcp(1, "gateway_list_connections", json!({}));
    assert_eq!(s, 200, "{listing:?}");
    let content = &listing["result"]["structuredContent"];
    let conns = content["connections"].as_array().unwrap();
    assert_eq!(conns.len(), 1);
    assert_eq!(conns[0]["name"], "dead-upstream");
    assert_eq!(conns[0]["has_secret"], false);
    assert_eq!(content["policy"]["default"], "deny");
    assert!(content["policy"]["require_approval_patterns"]
        .as_array()
        .unwrap()
        .contains(&json!("delete_")));
    assert!(serde_json::to_string(content).unwrap().find("ciphertext").is_none());
    assert!(serde_json::to_string(content).unwrap().find("nonce").is_none());

    // 2. Deny: denied tool -> tool error carrying the denial reason.
    let (s, _, denied) = call_mcp(
        2,
        "gateway_call_tool",
        json!({
            "connection": conn_id,
            "tool_name": "read_secret_key",
            "project_id": "peers-bridge",
        }),
    );
    assert_eq!(s, 200, "{denied:?}");
    assert_eq!(denied["result"]["isError"], true);
    let deny_text = denied["result"]["content"][0]["text"].as_str().unwrap();
    assert!(deny_text.contains("denied"), "{deny_text}");

    // 3. RequireApproval: destructive one-way tool never hits the dead
    //    upstream; a proposal card is created instead.
    let (s, _, proposal) = call_mcp(
        3,
        "gateway_call_tool",
        json!({
            "connection": conn_id,
            "tool_name": "delete_stale_cache",
            "arguments": {"path": "/tmp/stale"},
            "project_id": "peers-bridge",
        }),
    );
    assert_eq!(s, 200, "{proposal:?}");
    assert_eq!(proposal["result"]["isError"], false);
    let content = &proposal["result"]["structuredContent"];
    assert_eq!(content["status"], "proposal_required");
    let iid = content["interaction_id"].as_str().unwrap().to_string();
    let tid = content["thread_id"].as_str().unwrap().to_string();
    assert!(iid.starts_with("int-"), "{iid}");
    assert!(tid.starts_with("THR-"), "{tid}");
    assert!(content["reason"].as_str().unwrap().contains("destructive"));

    // The auto-created thread is needs_human and carries the approval_gate card.
    let (s, detail) = http_json("GET", &format!("{base}/api/threads/{tid}"), None, None);
    assert_eq!(s, 200, "{detail:?}");
    assert_eq!(detail["thread"]["status"], "needs_human");
    assert_eq!(detail["thread"]["kind"], "decision");
    let interactions = detail["interactions"].as_array().unwrap();
    let card = interactions
        .iter()
        .find(|i| i["interaction_id"].as_str().unwrap() == iid)
        .expect("approval_gate interaction must exist on the thread");
    assert_eq!(card["kind"], "approval_gate");
    assert_eq!(card["status"], "open");
    assert_eq!(
        card["payload"]["approval"]["tool_name"],
        "delete_stale_cache"
    );
    assert_eq!(
        card["payload"]["approval"]["connection"],
        conn_id
    );
    assert_eq!(
        card["questions"][0]["options"][0]["value"],
        "approve"
    );

    // 4. Allowed non-destructive tool -> the forward path runs and
    //    surfaces a clean upstream error (dead port, 15s timeout guard).
    let (s, _, forwarded) = call_mcp(
        4,
        "gateway_call_tool",
        json!({
            "connection": conn_id,
            "tool_name": "list_files",
            "project_id": "peers-bridge",
        }),
    );
    assert_eq!(s, 200, "{forwarded:?}");
    assert_eq!(forwarded["result"]["isError"], true);
    let fwd_text = forwarded["result"]["content"][0]["text"].as_str().unwrap();
    assert!(fwd_text.contains("upstream"), "{fwd_text}");

    // 5. Unknown connection -> clean tool error.
    let (s, _, unknown) = call_mcp(
        5,
        "gateway_call_tool",
        json!({"connection": "no-such-connection", "tool_name": "x"}),
    );
    assert_eq!(s, 200, "{unknown:?}");
    assert_eq!(unknown["result"]["isError"], true);
    assert!(unknown["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Unknown MCP gateway connection"));

    // 6. Default-deny: a scope with no covering rule is denied.
    let (s, _, no_rule) = call_mcp(
        6,
        "gateway_call_tool",
        json!({
            "connection": conn_id,
            "tool_name": "list_files",
            "project_id": "other-project",
        }),
    );
    assert_eq!(s, 200, "{no_rule:?}");
    assert_eq!(no_rule["result"]["isError"], true);
    let text = no_rule["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("default deny") || text.contains("denied"), "{text}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

// UXI-R01/R02 E2E: enriched task fields, typed worklog comments and the
// unified task timeline endpoint.
#[test]
fn uxi_task_enrichment_worklog_and_timeline_e2e() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // 1. Seeded task detail carries the enriched UXI fields.
    let (s, t01) = http_json("GET", &format!("{base}/api/tasks/T-01"), None, None);
    assert_eq!(s, 200, "{t01:?}");
    assert!(t01["description"].as_str().unwrap_or("").contains("v0.2"));
    assert_eq!(t01["spec_path"], "docs/specs/v0.2-pipeline.md");
    assert!(
        t01["spec_url"]
            .as_str()
            .unwrap_or("")
            .contains("v0.2-pipeline.md")
    );
    assert_eq!(t01["issue_number"], 101);
    assert!(t01["issue_url"].as_str().unwrap_or("").contains("issues/101"));
    let acs = t01["acceptance_criteria"].as_array().cloned().unwrap_or_default();
    assert_eq!(acs.len(), 3);
    assert!(acs.iter().all(|a| a.get("id").is_some() && a.get("text").is_some()));
    assert_eq!(t01["checklist_done"], 3);
    assert_eq!(t01["checklist_total"], 3);
    assert!(t01["comment_count"].as_i64().unwrap_or(0) >= 2);

    // 2. POST /api/tasks accepts the enriched fields end-to-end.
    let (s, created) = http_json(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({
            "task_id": "T-E2E-UXI",
            "title": "E2E 보강 과제",
            "area_id": "docs",
            "description": "E2E 등록 과제 설명입니다",
            "spec_path": "docs/specs/e2e-uxi.md",
            "spec_url": "https://example.com/specs/e2e-uxi.md",
            "issue_number": 300,
            "issue_url": "https://example.com/issues/300",
            "acceptance_criteria": [
                {"id": "ac-1", "text": "조건 1", "done": false},
                {"id": "ac-2", "text": "조건 2", "done": true},
            ],
        })),
        None,
    );
    assert_eq!(s, 201, "{created:?}");
    assert_eq!(created["description"], "E2E 등록 과제 설명입니다");
    assert_eq!(created["spec_path"], "docs/specs/e2e-uxi.md");
    assert_eq!(created["issue_number"], 300);
    assert_eq!(created["checklist_done"], 1);
    assert_eq!(created["checklist_total"], 2);

    // 3. PATCH updates the enriched fields and appends an audit row.
    let (s, patched) = http_json(
        "PATCH",
        &format!("{base}/api/tasks/T-E2E-UXI"),
        Some(json!({
            "description": "E2E 수정된 설명입니다",
            "issue_number": 301,
            "acceptance_criteria": [
                {"id": "ac-1", "text": "수정된 조건", "done": true},
            ],
            "actor": "e2e-tester",
        })),
        None,
    );
    assert_eq!(s, 200, "{patched:?}");
    assert_eq!(patched["description"], "E2E 수정된 설명입니다");
    assert_eq!(patched["issue_number"], 301);
    assert_eq!(patched["checklist_done"], 1);
    assert_eq!(patched["checklist_total"], 1);
    let (s, audit) = http_json(
        "GET",
        &format!("{base}/api/tasks/T-E2E-UXI/audit"),
        None,
        None,
    );
    assert_eq!(s, 200, "{audit:?}");
    let events: Vec<&str> = audit["audit"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["event"].as_str())
        .collect();
    assert!(
        events.contains(&"created") && events.contains(&"updated"),
        "audit must record created+updated: {events:?}"
    );

    // 4. GET /api/wbs passes the enriched fields through.
    let (s, wbs) = http_json(
        "GET",
        &format!("{base}/api/wbs?project_id=peers-bridge"),
        None,
        None,
    );
    assert_eq!(s, 200, "{wbs:?}");
    fn flatten_wbs_tasks(nodes: &[Value], out: &mut Vec<Value>) {
        for n in nodes {
            out.push(n.clone());
            if let Some(children) = n["children"].as_array() {
                flatten_wbs_tasks(children, out);
            }
        }
    }
    let mut wbs_tasks: Vec<Value> = Vec::new();
    for ms in wbs["milestones"].as_array().unwrap() {
        if let Some(ms_tasks) = ms["tasks"].as_array() {
            flatten_wbs_tasks(ms_tasks, &mut wbs_tasks);
        }
    }
    flatten_wbs_tasks(
        wbs["unscheduled_tasks"].as_array().unwrap(),
        &mut wbs_tasks,
    );
    let e2e_task = wbs_tasks
        .iter()
        .find(|t| t["task_id"].as_str() == Some("T-E2E-UXI"))
        .expect("T-E2E-UXI must appear in WBS");
    assert_eq!(e2e_task["description"], "E2E 수정된 설명입니다");
    assert_eq!(e2e_task["checklist_total"], 1);

    // 5. POST /api/tasks/<id>/comments with entry_kind=worklog (and ok marker).
    let (s, worklog) = http_json(
        "POST",
        &format!("{base}/api/tasks/T-E2E-UXI/comments"),
        Some(json!({
            "author": "e2e-tester",
            "body": "E2E 작업 로그 기록",
            "entry_kind": "worklog",
        })),
        None,
    );
    assert_eq!(s, 201, "{worklog:?}");
    assert_eq!(worklog["entry_kind"], "worklog");
    assert_eq!(worklog["ok"], true);

    // Invalid entry_kind is rejected with 400 (body still required).
    let (s, bad_kind) = http_json(
        "POST",
        &format!("{base}/api/tasks/T-E2E-UXI/comments"),
        Some(json!({"body": "x", "entry_kind": "chat"})),
        None,
    );
    assert_eq!(s, 400, "{bad_kind:?}");
    assert!(bad_kind["error"].as_str().unwrap_or("").contains("entry_kind"));

    // 6. GET /api/tasks/<id>/timeline merges comments + audit chronologically.
    let (s, timeline) = http_json(
        "GET",
        &format!("{base}/api/tasks/T-E2E-UXI/timeline"),
        None,
        None,
    );
    assert_eq!(s, 200, "{timeline:?}");
    assert_eq!(timeline["task_id"], "T-E2E-UXI");
    let entries = timeline["entries"].as_array().cloned().unwrap_or_default();
    assert!(entries.len() >= 3, "timeline needs audit+comment entries: {entries:?}");
    let types: Vec<&str> = entries.iter().filter_map(|e| e["type"].as_str()).collect();
    assert!(types.contains(&"worklog"), "timeline must include worklog: {types:?}");
    assert!(types.contains(&"audit"), "timeline must include audit: {types:?}");
    let ats: Vec<i64> = entries.iter().filter_map(|e| e["at"].as_i64()).collect();
    let mut sorted = ats.clone();
    sorted.sort_unstable();
    assert_eq!(ats, sorted, "timeline entries must be chronological");

    // Timeline on seeded task includes typed seeded comments too.
    let (s, tl_t01) = http_json("GET", &format!("{base}/api/tasks/T-01/timeline"), None, None);
    assert_eq!(s, 200, "{tl_t01:?}");
    let t01_types: Vec<&str> = tl_t01["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["type"].as_str())
        .collect();
    assert!(t01_types.contains(&"worklog"), "{t01_types:?}");
    assert!(t01_types.contains(&"decision"), "{t01_types:?}");
    assert!(t01_types.contains(&"audit"), "{t01_types:?}");

    // Unknown task -> 404.
    let (s, missing) = http_json(
        "GET",
        &format!("{base}/api/tasks/T-404/timeline"),
        None,
        None,
    );
    assert_eq!(s, 404, "{missing:?}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

// UXI-R01/R02 E2E: area commits endpoint, enriched action-first inflight
// board, project-scoped devices/participants, and member roster CRUD.
#[test]
fn uxi_area_commits_inflight_devices_members_e2e() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // 1. GET /api/areas/<id>/commits returns persisted commits for the area.
    let (s, web_commits) = http_json(
        "GET",
        &format!("{base}/api/areas/web/commits"),
        None,
        None,
    );
    assert_eq!(s, 200, "{web_commits:?}");
    assert_eq!(web_commits["area_id"], "web");
    assert_eq!(web_commits["branch"], "area/web");
    let commits = web_commits["commits"].as_array().cloned().unwrap_or_default();
    assert!(!commits.is_empty(), "seeded web area must have commits");
    assert_eq!(commits[0]["short_sha"].as_str().map(str::len), Some(7));
    assert!(
        commits[0]["message"].as_str().unwrap_or("").contains("DriftBadge"),
        "{commits:?}"
    );
    assert!(commits.iter().all(|c| c.get("sha").and_then(Value::as_str).is_some()));

    // Unknown area -> 404.
    let (s, missing) = http_json(
        "GET",
        &format!("{base}/api/areas/nope/commits"),
        None,
        None,
    );
    assert_eq!(s, 404, "{missing:?}");

    // 2. GET /api/areas carries the parsed git/PR context.
    let (s, areas) = http_json(
        "GET",
        &format!("{base}/api/areas?project_id=peers-bridge"),
        None,
        None,
    );
    assert_eq!(s, 200, "{areas:?}");
    let web_area = areas["areas"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["area_id"].as_str() == Some("web"))
        .unwrap()
        .clone();
    assert!(web_area["pr_summary"].as_str().unwrap_or("").contains("드리프트"));
    assert_eq!(web_area["pr_additions"], 486);
    assert_eq!(web_area["pr_deletions"], 74);
    assert_eq!(web_area["pr_changed_files"], 3);
    let web_files = web_area["pr_files"].as_array().cloned().unwrap_or_default();
    assert_eq!(web_files.len(), 3);
    assert!(
        web_files
            .iter()
            .any(|f| f["filename"].as_str() == Some("src/shared/types.ts")
                && f["violation"] == Value::from(true)),
        "{web_files:?}"
    );
    let web_checks = web_area["ci_checks"].as_array().cloned().unwrap_or_default();
    assert!(web_checks.iter().any(|c| c["conclusion"] == "failure"));

    // 3. GET /api/inflight is action-first and enriched.
    let (s, inflight) = http_json(
        "GET",
        &format!("{base}/api/inflight?project_id=peers-bridge"),
        None,
        None,
    );
    assert_eq!(s, 200, "{inflight:?}");
    let sections = inflight["sections"].as_array().cloned().unwrap_or_default();
    assert_eq!(sections.len(), 7);
    let keys: Vec<&str> = sections.iter().filter_map(|sec| sec["key"].as_str()).collect();
    assert_eq!(
        keys,
        vec!["failing", "ready_review", "verifying", "merge_queue", "coding", "shipping", "landed"],
        "action-first section order required"
    );
    let all_items: Vec<Value> = sections
        .iter()
        .flat_map(|sec| sec["items"].as_array().cloned().unwrap_or_default())
        .collect();
    let web_item = all_items
        .iter()
        .find(|it| it["area_id"].as_str() == Some("web"))
        .cloned()
        .expect("inflight must include the web area item");
    assert!(web_item["pr_summary"].as_str().unwrap_or("").contains("드리프트"));
    let inflight_files = web_item["pr_files"].as_array().cloned().unwrap_or_default();
    assert!(inflight_files
        .iter()
        .any(|f| f["violation"] == Value::from(true)));
    let inflight_checks = web_item["ci_checks"].as_array().cloned().unwrap_or_default();
    assert!(inflight_checks.iter().any(|c| c["conclusion"] == "failure"));
    assert!(
        web_item["recent_commits"]
            .as_array()
            .map(|c| !c.is_empty())
            .unwrap_or(false)
    );
    assert!(web_item["task_description"].as_str().unwrap_or("").len() > 0);

    // 4. GET /api/devices supports ?project_id= scoping with participants.
    let (s, devices_all) = http_json("GET", &format!("{base}/api/devices"), None, None);
    assert_eq!(s, 200, "{devices_all:?}");
    assert!(devices_all["project_id"].is_null());
    for dev in devices_all["devices"].as_array().unwrap() {
        assert!(dev.get("in_project").and_then(Value::as_bool).is_some());
        assert!(dev.get("project_ids").and_then(Value::as_array).is_some());
    }
    assert!(!devices_all["project_participants"].as_array().unwrap().is_empty());

    let (s, devices_scoped) = http_json(
        "GET",
        &format!("{base}/api/devices?project_id=peers-bridge"),
        None,
        None,
    );
    assert_eq!(s, 200, "{devices_scoped:?}");
    assert_eq!(devices_scoped["project_id"], "peers-bridge");
    let mac_dev = devices_scoped["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["host_id"].as_str() == Some("mac"))
        .unwrap()
        .clone();
    assert_eq!(mac_dev["in_project"], true);
    assert_eq!(mac_dev["project_ids"], json!(["peers-bridge"]));
    let participants = devices_scoped["project_participants"].as_array().cloned().unwrap_or_default();
    assert!(participants.len() >= 4, "4+ seeded participants: {participants:?}");
    let mac_coder = participants
        .iter()
        .find(|p| p["peer_id"].as_str() == Some("mac-coder"))
        .cloned()
        .expect("mac-coder must be a participant");
    assert_eq!(mac_coder["source"], "explicit");
    assert_eq!(mac_coder["project_role"], "리드");
    let owned: Vec<&str> = mac_coder["owned_areas"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["area_id"].as_str())
        .collect();
    assert!(owned.contains(&"docs"), "mac-coder owns docs: {owned:?}");
    assert!(mac_coder.get("active_tasks").and_then(Value::as_array).is_some());
    assert_eq!(mac_coder["project_ids"], json!(["peers-bridge"]));

    // 5. GET /api/projects/<id>/members returns the seeded roster.
    let (s, members) = http_json(
        "GET",
        &format!("{base}/api/projects/peers-bridge/members"),
        None,
        None,
    );
    assert_eq!(s, 200, "{members:?}");
    assert_eq!(members["project_id"], "peers-bridge");
    assert_eq!(members["members"].as_array().unwrap().len(), 4);

    let (s, missing_proj) = http_json(
        "GET",
        &format!("{base}/api/projects/PRJ-404/members"),
        None,
        None,
    );
    assert_eq!(s, 404, "{missing_proj:?}");

    // 6. POST /api/projects/<id>/members upserts; DELETE removes.
    let (s, removed) = http_json(
        "DELETE",
        &format!("{base}/api/projects/peers-bridge/members/win-coder"),
        None,
        None,
    );
    assert_eq!(s, 200, "{removed:?}");
    assert_eq!(removed["ok"], true);

    let (s, roster_after_del) = http_json(
        "GET",
        &format!("{base}/api/projects/peers-bridge/members"),
        None,
        None,
    );
    assert_eq!(s, 200, "{roster_after_del:?}");
    assert_eq!(roster_after_del["members"].as_array().unwrap().len(), 3);

    // Create path -> 201 (win-coder is no longer an explicit member).
    let (s, created_member) = http_json(
        "POST",
        &format!("{base}/api/projects/peers-bridge/members"),
        Some(json!({
            "peer_id": "win-coder",
            "project_role": "프론트엔드",
            "owned_area_ids": ["web"],
            "notes": "E2E 재배정",
        })),
        None,
    );
    assert_eq!(s, 201, "{created_member:?}");
    assert_eq!(created_member["project_role"], "프론트엔드");
    assert_eq!(created_member["owned_area_ids"], json!(["web"]));

    // Update path -> 200.
    let (s, updated_member) = http_json(
        "POST",
        &format!("{base}/api/projects/peers-bridge/members"),
        Some(json!({
            "peer_id": "win-coder",
            "project_role": "프론트엔드 리드",
            "owned_area_ids": ["web"],
            "notes": "E2E 역할 승격",
        })),
        None,
    );
    assert_eq!(s, 200, "{updated_member:?}");
    assert_eq!(updated_member["project_role"], "프론트엔드 리드");

    // Validation: unknown peer -> 404; unknown project -> 404;
    // missing peer_id -> 400; area outside project -> 400.
    let (s, unknown_peer) = http_json(
        "POST",
        &format!("{base}/api/projects/peers-bridge/members"),
        Some(json!({"peer_id": "ghost-peer"})),
        None,
    );
    assert_eq!(s, 404, "{unknown_peer:?}");
    let (s, unknown_project) = http_json(
        "POST",
        &format!("{base}/api/projects/PRJ-404/members"),
        Some(json!({"peer_id": "win-coder"})),
        None,
    );
    assert_eq!(s, 404, "{unknown_project:?}");
    let (s, no_peer) = http_json(
        "POST",
        &format!("{base}/api/projects/peers-bridge/members"),
        Some(json!({"project_role": "x"})),
        None,
    );
    assert_eq!(s, 400, "{no_peer:?}");
    let (s, bad_area) = http_json(
        "POST",
        &format!("{base}/api/projects/peers-bridge/members"),
        Some(json!({
            "peer_id": "win-coder",
            "owned_area_ids": ["no-such-area"],
        })),
        None,
    );
    assert_eq!(s, 400, "{bad_area:?}");

    // DELETE 404 for an unknown peer.
    let (s, del_missing) = http_json(
        "DELETE",
        &format!("{base}/api/projects/peers-bridge/members/ghost-peer"),
        None,
        None,
    );
    assert_eq!(s, 404, "{del_missing:?}");

    // 7. Removing the explicit row keeps win-coder as an *inferred*
    // participant (he owns the web area host + T-06 assignment).
    let (s, removed_again) = http_json(
        "DELETE",
        &format!("{base}/api/projects/peers-bridge/members/win-coder"),
        None,
        None,
    );
    assert_eq!(s, 200, "{removed_again:?}");
    let (s, participants_final) = http_json(
        "GET",
        &format!("{base}/api/devices?project_id=peers-bridge"),
        None,
        None,
    );
    assert_eq!(s, 200, "{participants_final:?}");
    let win_part = participants_final["project_participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["peer_id"].as_str() == Some("win-coder"))
        .cloned()
        .expect("win-coder must remain an inferred participant");
    assert_eq!(win_part["source"], "inferred");
    assert_eq!(win_part["project_ids"], json!(["peers-bridge"]));

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hdb_patch_routes_and_mcp_21_tools_e2e() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // HTTP PATCH routes expose the human-readable decision brief and area description.
    let (s, created_thread) = http_json(
        "POST",
        &format!("{base}/api/threads"),
        Some(json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "kind": "decision",
            "status": "needs_human",
            "title": "HTTP 결정 브리프",
            "decision_question": "외부 승인을 기다릴까요?",
            "context_summary": "벤더 승인 전에도 내부 인터페이스는 확정할 수 있습니다.",
            "options": [
                {"id": "wait", "label": "승인 대기", "recommended": false},
                {"id": "start", "label": "내부 구현 선행", "recommended": true}
            ],
            "waiting_on": "human"
        })),
        None,
    );
    assert_eq!(s, 201, "{created_thread:?}");
    let thread_id = created_thread["thread_id"].as_str().unwrap().to_string();

    let (s, patched_thread) = http_json(
        "PATCH",
        &format!("{base}/api/threads/{thread_id}"),
        Some(json!({
            "waiting_on": "external",
            "waiting_reason": "벤더 승인 회신 대기",
            "recommendation": "내부 구현 선행"
        })),
        None,
    );
    assert_eq!(s, 200, "{patched_thread:?}");
    assert_eq!(patched_thread["waiting_on"], "external");
    assert_eq!(patched_thread["waiting_reason"], "벤더 승인 회신 대기");
    assert_eq!(patched_thread["status"], "open");

    let (s, patched_area) = http_json(
        "PATCH",
        &format!("{base}/api/areas/api"),
        Some(json!({"description": "HTTP로 갱신한 API 영역 설명"})),
        None,
    );
    assert_eq!(s, 200, "{patched_area:?}");
    assert_eq!(patched_area["description"], "HTTP로 갱신한 API 영역 설명");

    let (s, resolved) = http_json(
        "POST",
        &format!("{base}/api/threads/{thread_id}/resolve"),
        Some(json!({
            "resolution": "내부 인터페이스를 먼저 확정합니다.",
            "decided_by": "human",
            "selected_option_label": "내부 구현 선행"
        })),
        None,
    );
    assert_eq!(s, 200, "{resolved:?}");
    assert_eq!(resolved["thread"]["status"], "resolved");
    assert_eq!(resolved["thread"]["waiting_on"], "none");
    assert!(resolved["thread"]["resolution"]
        .as_str()
        .unwrap()
        .contains("내부 구현 선행"));

    // MCP machine token for JSON-RPC calls.
    let (s, _, issued) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"display_name": "HdbMcpAgent", "teamd_url": base})),
        &[],
    );
    assert_eq!(s, 201, "{issued:?}");
    let auth_hdr = format!("Bearer {}", issued["token"].as_str().unwrap());
    let call_mcp_url = |url: String, id: i64, name: &str, arguments: Value| {
        http_json_with_headers(
            "POST",
            &url,
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments}
            })),
            &[("Authorization", &auth_hdr)],
        )
    };
    let call_mcp = |id: i64, name: &str, arguments: Value| {
        call_mcp_url(format!("{base}/mcp"), id, name, arguments)
    };

    let (s, _, list_resp) = http_json_with_headers(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})),
        &[("Authorization", &auth_hdr)],
    );
    assert_eq!(s, 200, "{list_resp:?}");
    assert_eq!(crate::mcp::MCP_TOOL_NAMES.len(), 21);
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 21);
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"update_decision"), "{names:?}");
    assert!(names.contains(&"update_area"), "{names:?}");

    let compact_url = format!("{base}/mcp?compact_tools=1");
    let (s, _, compact_list) = http_json_with_headers(
        "POST",
        &compact_url,
        Some(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})),
        &[("Authorization", &auth_hdr)],
    );
    assert_eq!(s, 200, "{compact_list:?}");
    let compact_names: Vec<&str> = compact_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(compact_names, vec!["team_search_tools", "team_call_tool"]);

    let (s, _, search) = call_mcp_url(
        compact_url.clone(),
        3,
        "team_search_tools",
        json!({"query": "update", "include_schemas": true}),
    );
    assert_eq!(s, 200, "{search:?}");
    let found = search["result"]["structuredContent"]["tools"]
        .as_array()
        .unwrap();
    let found_names: Vec<&str> = found.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(search["result"]["structuredContent"]["total_tools"], 21);
    assert!(found_names.contains(&"update_decision"), "{found_names:?}");
    assert!(found_names.contains(&"update_area"), "{found_names:?}");
    assert!(found_names.contains(&"update_project"), "{found_names:?}");
    assert!(found
        .iter()
        .any(|t| t["name"] == "update_decision" && t["inputSchema"]["properties"]["waiting_on"].is_object()));
    assert!(found
        .iter()
        .any(|t| t["name"] == "update_area" && t["inputSchema"]["properties"]["description"].is_object()));

    // Thin registrations return human-readable quality warnings.
    let (s, _, thin_decision) = call_mcp(
        4,
        "open_decision",
        json!({"title": "얇은 결정", "body": "브리프 없이 열린 결정"}),
    );
    assert_eq!(s, 200, "{thin_decision:?}");
    assert_eq!(thin_decision["result"]["isError"], false, "{thin_decision:?}");
    let thin_thread = &thin_decision["result"]["structuredContent"];
    assert!(thin_thread["data_quality_warnings"]
        .as_array()
        .map(|w| !w.is_empty())
        .unwrap_or(false), "{thin_thread:?}");
    let thin_thread_id = thin_thread["thread_id"].as_str().unwrap().to_string();

    let (s, _, thin_task) = call_mcp(
        5,
        "create_task",
        json!({"title": "얇은 작업", "area_id": "docs"}),
    );
    assert_eq!(s, 200, "{thin_task:?}");
    assert_eq!(thin_task["result"]["isError"], false, "{thin_task:?}");
    assert!(thin_task["result"]["structuredContent"]["data_quality_warnings"]
        .as_array()
        .map(|w| !w.is_empty())
        .unwrap_or(false), "{thin_task:?}");

    // The two new MCP tools update the same core records end-to-end.
    let (s, _, updated_decision) = call_mcp(
        6,
        "update_decision",
        json!({
            "thread_id": thin_thread_id,
            "decision_question": "외부 응답을 기다리는 동안 무엇을 해야 합니까?",
            "context_summary": "벤더 회신 전까지 인터페이스 초안을 정리합니다.",
            "options": [
                {"id": "wait", "label": "회신 대기"},
                {"id": "draft", "label": "초안 정리", "recommended": true}
            ]
        }),
    );
    assert_eq!(s, 200, "{updated_decision:?}");
    assert_eq!(updated_decision["result"]["isError"], false, "{updated_decision:?}");
    let updated_thread = &updated_decision["result"]["structuredContent"];
    assert_eq!(
        updated_thread["decision_question"],
        "외부 응답을 기다리는 동안 무엇을 해야 합니까?"
    );
    assert_eq!(updated_thread["options"].as_array().unwrap().len(), 2);

    let (s, _, updated_area) = call_mcp(
        7,
        "update_area",
        json!({"area_id": "docs", "description": "MCP로 갱신한 문서 영역 설명"}),
    );
    assert_eq!(s, 200, "{updated_area:?}");
    assert_eq!(updated_area["result"]["isError"], false, "{updated_area:?}");
    assert_eq!(
        updated_area["result"]["structuredContent"]["description"],
        "MCP로 갱신한 문서 영역 설명"
    );

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_update_project_structured_summary_security_and_human_e2e() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    let (s, _, issued) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"display_name": "ProjectAgent", "teamd_url": base})),
        &[],
    );
    assert_eq!(s, 201, "{issued:?}");
    let machine_auth = format!("Bearer {}", issued["token"].as_str().unwrap());
    let call_mcp_with_auth = |id: i64, name: &str, arguments: Value, auth_hdr: &str| {
        http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments}
            })),
            &[("Authorization", auth_hdr)],
        )
    };
    let call_machine = |id: i64, name: &str, arguments: Value| {
        call_mcp_with_auth(id, name, arguments, &machine_auth)
    };

    // Machine tokens can fill the canonical structured project summary.
    let (s, _, created) = call_machine(
        1,
        "update_project",
        json!({
            "project_id": "peers-bridge",
            "overview": "분산 AI 팀의 프로젝트 카드",
            "work": "포트폴리오 카드 자동화",
            "submission_id": "PF-2026-001",
            "deploy_url": "https://portfolio.example.com"
        }),
    );
    assert_eq!(s, 200, "{created:?}");
    assert_eq!(created["result"]["isError"], false, "{created:?}");
    let project = &created["result"]["structuredContent"];
    let canonical = "[개요] 분산 AI 팀의 프로젝트 카드\n[작품] 포트폴리오 카드 자동화\n[신청 ID] PF-2026-001";
    assert_eq!(project["description"], canonical);
    assert_eq!(project["deploy_url"], "https://portfolio.example.com");
    assert_eq!(project["data_quality_warnings"], json!([]));

    // A direct description update can seed non-canonical preserved tags.
    let with_account = format!("{canonical}\n[계정] portfolio-bot");
    let (s, _, direct) = call_machine(
        2,
        "update_project",
        json!({"project_id": "peers-bridge", "description": with_account}),
    );
    assert_eq!(s, 200, "{direct:?}");
    assert_eq!(direct["result"]["isError"], false, "{direct:?}");
    assert_eq!(direct["result"]["structuredContent"]["description"], with_account);

    // Partial structured updates merge into the existing description and
    // preserve known extra tags such as [계정].
    let (s, _, partial) = call_machine(
        3,
        "update_project",
        json!({"project_id": "peers-bridge", "work": "갱신된 포트폴리오 작품"}),
    );
    assert_eq!(s, 200, "{partial:?}");
    assert_eq!(partial["result"]["isError"], false, "{partial:?}");
    assert_eq!(
        partial["result"]["structuredContent"]["description"],
        "[개요] 분산 AI 팀의 프로젝트 카드\n[작품] 갱신된 포트폴리오 작품\n[신청 ID] PF-2026-001\n[계정] portfolio-bot"
    );

    // Omitting required canonical tags produces explicit quality warnings.
    let (s, _, missing) = call_machine(
        4,
        "update_project",
        json!({"project_id": "peers-bridge", "work": "", "submission_id": ""}),
    );
    assert_eq!(s, 200, "{missing:?}");
    assert_eq!(missing["result"]["isError"], false, "{missing:?}");
    let warnings = missing["result"]["structuredContent"]["data_quality_warnings"]
        .as_array()
        .unwrap();
    assert!(warnings.len() >= 2, "{warnings:?}");
    let warning_text = warnings
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(warning_text.contains("[작품]"), "{warning_text}");
    assert!(warning_text.contains("[신청 ID]"), "{warning_text}");

    // Machine device tokens cannot mutate administrative project settings.
    for (id, field, value) in [
        (10, "status", "archived"),
        (11, "repo", "evil/repo"),
        (12, "name", "machine-renamed"),
    ] {
        let (s, _, rejected) = call_machine(
            id,
            "update_project",
            json!({"project_id": "peers-bridge", field: value}),
        );
        assert_eq!(s, 200, "{rejected:?}");
        assert_eq!(rejected["result"]["isError"], true, "{rejected:?}");
        let err = rejected["result"]["content"][0]["text"].as_str().unwrap_or("");
        assert!(err.contains("administrative project settings require a human owner"), "{err}");
    }

    // Non-http(s) deploy URLs are rejected at the MCP boundary.
    for (id, raw_url) in [
        (13, "javascript:alert(1)"),
        (14, "https://example.com/with space"),
        (15, " https://example.com"),
    ] {
        let (s, _, bad_url) = call_machine(
            id,
            "update_project",
            json!({"project_id": "peers-bridge", "deploy_url": raw_url}),
        );
        assert_eq!(s, 200, "{bad_url:?}");
        assert_eq!(bad_url["result"]["isError"], true, "{bad_url:?}");
        assert!(bad_url["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("deploy_url"));
    }

    // A human owner token can update administrative fields and structured
    // summary fields in the same call.
    let local_token = read_local_token(&dir);
    let human_auth = format!("Bearer {local_token}");
    let (s, _, human) = call_mcp_with_auth(
        16,
        "update_project",
        json!({
            "project_id": "peers-bridge",
            "name": "Human-approved portfolio",
            "status": "active",
            "overview": "사람이 검토한 개요",
            "work": "사람이 검토한 작품",
            "submission_id": "PF-2026-001",
            "team": "owner, portfolio-bot"
        }),
        &human_auth,
    );
    assert_eq!(s, 200, "{human:?}");
    assert_eq!(human["result"]["isError"], false, "{human:?}");
    let human_project = &human["result"]["structuredContent"];
    assert_eq!(human_project["name"], "Human-approved portfolio");
    assert_eq!(human_project["status"], "active");
    assert_eq!(
        human_project["description"],
        "[개요] 사람이 검토한 개요\n[작품] 사람이 검토한 작품\n[신청 ID] PF-2026-001\n[팀원] owner, portfolio-bot\n[계정] portfolio-bot"
    );
    assert_eq!(human_project["data_quality_warnings"], json!([]));

    for (id, field, value, expected) in [
        (20, "deploy_note", "staging\n[상태] 보관", "single line"),
        (21, "overview", "AI [작품] 테스트", "embedded [작품]"),
        (22, "deploy_note", "ok [신청 ID] SPOOF-999", "embedded [신청 ID]"),
    ] {
        let (s, _, rejected) = call_machine(
            id,
            "update_project",
            json!({"project_id": "peers-bridge", field: value}),
        );
        assert_eq!(s, 200, "{rejected:?}");
        assert_eq!(rejected["result"]["isError"], true, "{rejected:?}");
        let err = rejected["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("");
        assert!(err.contains(expected), "{err}");
    }

    let (s, _, cr_smuggled_status) = call_machine(
        29,
        "update_project",
        json!({
            "project_id": "peers-bridge",
            "description": "[개요] 정상\n[상\r태] 보관"
        }),
    );
    assert_eq!(s, 200, "{cr_smuggled_status:?}");
    assert_eq!(
        cr_smuggled_status["result"]["isError"], true,
        "{cr_smuggled_status:?}"
    );

    let (s, _, machine_status) = call_machine(
        23,
        "update_project",
        json!({
            "project_id": "peers-bridge",
            "description": "[개요] 사람이 검토한 개요\n[상태] 보관"
        }),
    );
    assert_eq!(s, 200, "{machine_status:?}");
    assert_eq!(machine_status["result"]["isError"], true, "{machine_status:?}");
    let err = machine_status["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        err.contains("Machine device tokens may not add, modify, or remove [상태]"),
        "{err}"
    );

    let inline_existing = "[개요] 구 개요 [계정] bot@example.com [아이디어] AI 포트폴리오 [신청 ID] SUB-77";
    let (s, _, inline_seed) = call_machine(
        24,
        "update_project",
        json!({"project_id": "peers-bridge", "description": inline_existing}),
    );
    assert_eq!(s, 200, "{inline_seed:?}");
    assert_eq!(inline_seed["result"]["isError"], false, "{inline_seed:?}");

    let (s, _, inline_partial) = call_machine(
        25,
        "update_project",
        json!({"project_id": "peers-bridge", "overview": "신 개요"}),
    );
    assert_eq!(s, 200, "{inline_partial:?}");
    assert_eq!(inline_partial["result"]["isError"], false, "{inline_partial:?}");
    let inline_updated = "[개요] 신 개요\n[신청 ID] SUB-77\n[계정] bot@example.com\n[아이디어] AI 포트폴리오";
    assert_eq!(
        inline_partial["result"]["structuredContent"]["description"],
        inline_updated
    );

    let human_status_description = format!("{inline_updated}\n[상태] 보관");
    let (s, _, human_status) = call_mcp_with_auth(
        26,
        "update_project",
        json!({
            "project_id": "peers-bridge",
            "description": human_status_description
        }),
        &human_auth,
    );
    assert_eq!(s, 200, "{human_status:?}");
    assert_eq!(human_status["result"]["isError"], false, "{human_status:?}");
    assert_eq!(
        human_status["result"]["structuredContent"]["description"],
        format!("{inline_updated}\n[상태] 보관")
    );

    for (id, description) in [
        (27, inline_updated.to_string()),
        (28, format!("{inline_updated}\n[상태] 활성")),
    ] {
        let (s, _, rejected) = call_machine(
            id,
            "update_project",
            json!({"project_id": "peers-bridge", "description": description}),
        );
        assert_eq!(s, 200, "{rejected:?}");
        assert_eq!(rejected["result"]["isError"], true, "{rejected:?}");
        let err = rejected["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("");
        assert!(
            err.contains("Machine device tokens may not add, modify, or remove [상태]"),
            "{err}"
        );
    }

    let operating_description = format!("{inline_updated}\n[상태] 운영");
    let (s, _, human_operating) = call_mcp_with_auth(
        30,
        "update_project",
        json!({
            "project_id": "peers-bridge",
            "description": operating_description
        }),
        &human_auth,
    );
    assert_eq!(s, 200, "{human_operating:?}");
    assert_eq!(human_operating["result"]["isError"], false, "{human_operating:?}");

    let (s, _, duplicated_status) = call_machine(
        31,
        "update_project",
        json!({
            "project_id": "peers-bridge",
            "description": "[개요] 정상\n[상태] 보관\n[상태] 운영"
        }),
    );
    assert_eq!(s, 200, "{duplicated_status:?}");
    assert_eq!(duplicated_status["result"]["isError"], true, "{duplicated_status:?}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn github_sync_publishes_only_when_state_changes_or_tasks_move() {
    let (handle, dir) = start_test_server(true);
    let conn = db::connect(&dir.join("teamd.db")).unwrap();

    let mut last = HashMap::new();
    let idle = json!({
        "synced_areas": 1,
        "drift_warnings": 0,
        "violations": 0,
        "linked_tasks": 0,
        "merged_tasks": 0,
        "errors": [],
        "remote_todos": null,
    });
    let snap1 = github_sync_snapshot(&conn, "peers-bridge", &idle);
    assert!(should_publish_github_sync(&mut last, "peers-bridge", &idle, snap1.clone()));
    assert!(!should_publish_github_sync(&mut last, "peers-bridge", &idle, snap1.clone()));

    let linked = json!({
        "synced_areas": 1,
        "drift_warnings": 0,
        "violations": 0,
        "linked_tasks": 1,
        "merged_tasks": 0,
        "errors": [],
        "remote_todos": null,
    });
    assert!(should_publish_github_sync(&mut last, "peers-bridge", &linked, snap1.clone()));
    assert!(!should_publish_github_sync(&mut last, "peers-bridge", &idle, snap1));

    conn.execute(
        "UPDATE areas SET head_sha = 'new-sha-123456' WHERE project_id = 'peers-bridge'",
        [],
    )
    .unwrap();
    let snap2 = github_sync_snapshot(&conn, "peers-bridge", &idle);
    assert!(should_publish_github_sync(&mut last, "peers-bridge", &idle, snap2.clone()));
    assert!(!should_publish_github_sync(&mut last, "peers-bridge", &idle, snap2));

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn passing_evidence_requires_independent_verifier_and_coder_model() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let make_task = hub_with_docs_area(&base);
    let (ann, bob) = (McpAgent::connect(&base, "ann"), McpAgent::connect(&base, "bob"));

    // 1a) Direct HTTP POST /evidence by the agent that claimed/handed over the task must fail.
    let t_http = make_task(json!({}));
    ann.call("claim_task", json!({"task_id": t_http})).unwrap();
    ann.call("claim_task", json!({"task_id": t_http, "status": "verifying"})).unwrap();
    let (code, body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_http,
            "fork_id": format!("fork-{t_http}"),
            "assignee_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&ann.token),
    );
    assert!(code >= 400, "POST /evidence from worker must fail: {code} {body:?}");

    // 1b) Passing check on an unclaimed queued/running task must be rejected.
    let t_unclaimed = make_task(json!({"status": "queued"}));
    let err_q = bob.call("submit_evidence", passing_check(&t_unclaimed)).unwrap_err();
    assert!(!err_q.is_empty(), "expected rejection for unclaimed queued task");
    let t_unclaimed_run = make_task(json!({"status": "running"}));
    let err_r = bob.call("submit_evidence", passing_check(&t_unclaimed_run)).unwrap_err();
    assert!(!err_r.is_empty(), "expected rejection for unclaimed running task");

    // 1c) Whitespace around task_id must not skip the worker check.
    let mut padded = passing_check(&t_http);
    padded["task_id"] = json!(format!("{t_http} "));
    let err_ws = ann.call("submit_evidence", padded).unwrap_err();
    assert!(!err_ws.is_empty(), "expected rejection for padded task_id");

    // 1d) Whitespace-only coder_model without token must be rejected.
    let t_blank = make_task(json!({"status": "verifying"}));
    let mut blank = passing_check(&t_blank);
    blank["coder_model"] = json!("   ");
    let (_, resp) = http_json(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "submit_evidence", "arguments": blank},
        })),
        None,
    );
    assert_eq!(resp["result"]["isError"], true, "{resp:?}");

    // 2) Separate-token verifier omitting coder_model on pass must be rejected.
    let mut missing_model = passing_check(&t_http);
    missing_model.as_object_mut().unwrap().remove("coder_model");
    let err_mm = bob.call("submit_evidence", missing_model).unwrap_err();
    assert!(err_mm.contains("coder_model"), "{err_mm}");

    // Same-model via coder_model (both top-level REST and inside MCP verdict) must be rejected.
    let (code_cm, body_cm) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_http,
            "fork_id": format!("fork-{t_http}"),
            "coder_model": "google/gemini-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&bob.token),
    );
    assert_eq!(code_cm, 422, "{body_cm:?}");
    assert_eq!(body_cm["reject_reason"], "same_model_family");

    let mut nested_same = passing_check(&t_http);
    nested_same.as_object_mut().unwrap().remove("coder_model");
    nested_same["verdict"] = json!({
        "fork_id": format!("fork-{t_http}"),
        "target_head": "abcdef1234567890",
        "decision": "pass",
        "producer_model": "google/gemini-verifier",
        "coder_model": "google/gemini-coder",
        "checked_commands": ["make test"],
        "artifacts": ["test.log"],
        "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
    });
    let nested_res = bob.call("submit_evidence", nested_same).unwrap();
    assert_eq!(nested_res["reject_reason"], "same_model_family");

    // Missing coder_model on POST /evidence returns structured missing_coder_model code.
    let (code_mc, body_mc) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_http,
            "fork_id": format!("fork-mc-{t_http}"),
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&bob.token),
    );
    assert_eq!(code_mc, 400, "{body_mc:?}");
    assert_eq!(body_mc["code"], "missing_coder_model");

    // Task created by ann (unclaimed) cannot be passed by ann,
    // but once bob claims and hands it over, ann CAN verify bob's work.
    let t_created = ann.call("create_task", json!({"area_id": "docs", "title": "Authored by ann", "status": "queued"})).unwrap();
    let t_created_id = t_created["task_id"].as_str().unwrap();
    let (cv, _) = set_status(&base, t_created_id, "verifying", &[("Origin", &base)]);
    assert_eq!(cv, 200);
    let self_created = ann.call("submit_evidence", passing_check(t_created_id)).unwrap_err();
    assert!(!self_created.is_empty(), "creator must not pass own unclaimed task");

    let t_two = ann.call("create_task", json!({"area_id": "docs", "title": "Bob implements", "status": "queued"})).unwrap();
    let t_two_id = t_two["task_id"].as_str().unwrap();
    bob.call("claim_task", json!({"task_id": t_two_id})).unwrap();
    bob.call("claim_task", json!({"task_id": t_two_id, "status": "verifying"})).unwrap();
    let ann_checks_bob = ann.call("submit_evidence", passing_check(t_two_id)).unwrap();
    assert_eq!(ann_checks_bob["task_status"], "verified");

    // After rework evidence on the same fork_id/target_head, worker still cannot self-pass.
    let t_rw = make_task(json!({}));
    ann.call("claim_task", json!({"task_id": t_rw})).unwrap();
    ann.call("claim_task", json!({"task_id": t_rw, "status": "verifying"})).unwrap();
    let mut rw = passing_check(&t_rw);
    rw["decision"] = json!("rework");
    let _ = bob.call("submit_evidence", rw);
    let self_after_rw = ann.call("submit_evidence", passing_check(&t_rw)).unwrap_err();
    assert!(!self_after_rw.is_empty(), "worker must not pass after rework on same fork/head");

    // Independent verifier with distinct model succeeds, and idempotent resend returns 200.
    let ok_ev = json!({
        "task_id": t_http,
        "idempotency_key": "idem-check-83",
        "fork_id": format!("fork-{t_http}"),
        "assignee_model": "anthropic/claude-coder",
        "verdict": {
            "target_head": "abcdef1234567890",
            "decision": "pass",
            "producer_model": "google/gemini-verifier",
            "checked_commands": ["cargo test"],
            "artifacts": ["test.log"],
            "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
        }
    });
    let (c1, r1) = http_json("POST", &format!("{base}/evidence"), Some(ok_ev.clone()), Some(&bob.token));
    assert_eq!(c1, 200, "{r1:?}");
    assert_eq!(r1["task_status"], "verified");
    let (c2, r2) = http_json("POST", &format!("{base}/evidence"), Some(ok_ev), Some(&bob.token));
    assert_eq!(c2, 200, "idempotent resend must return 200: {r2:?}");

    // A named assignee without an active claim leaves the task without a recorded worker.
    let t_named = ann
        .call(
            "create_task",
            json!({
                "area_id": "docs",
                "title": "Assigned to idle bob",
                "assignee_id": bob.host_id,
                "status": "queued",
            }),
        )
        .unwrap();
    let t_named_id = t_named["task_id"].as_str().unwrap();
    let named_err = ann.call("submit_evidence", passing_check(t_named_id)).unwrap_err();
    assert!(!named_err.is_empty(), "author must not pass task assigned to idle peer");

    // Exact stored idempotency_key matching applies independently per key.
    let t_key = make_task(json!({}));
    ann.call("claim_task", json!({"task_id": t_key})).unwrap();
    ann.call("claim_task", json!({"task_id": t_key, "status": "verifying"})).unwrap();
    let mut rw_prefixed = passing_check(&t_key);
    rw_prefixed["decision"] = json!("rework");
    rw_prefixed["idempotency_key"] = json!(format!("{t_key}:rk-1"));
    let _ = ann.call("submit_evidence", rw_prefixed);
    let mut pass_raw = passing_check(&t_key);
    pass_raw["idempotency_key"] = json!("rk-1");
    let raw_err = ann.call("submit_evidence", pass_raw).unwrap_err();
    assert!(!raw_err.is_empty(), "distinct idempotency_key must still enforce independent check");

    // Returning a claimed task to queued clears the active worker record.
    let t_ret = ann
        .call("create_task", json!({"area_id": "docs", "title": "Claimed then returned", "status": "queued"}))
        .unwrap();
    let t_ret_id = t_ret["task_id"].as_str().unwrap();
    bob.call("claim_task", json!({"task_id": t_ret_id})).unwrap();
    let (cr, _) = set_status(&base, t_ret_id, "queued", &[("Origin", &base)]);
    assert_eq!(cr, 200);
    let ret_q_err = ann.call("submit_evidence", passing_check(t_ret_id)).unwrap_err();
    assert!(!ret_q_err.is_empty(), "author must not pass task returned to queued");
    let (cv2, _) = set_status(&base, t_ret_id, "verifying", &[("Origin", &base)]);
    assert_eq!(cv2, 200);
    let ret_v_err = ann.call("submit_evidence", passing_check(t_ret_id)).unwrap_err();
    assert!(!ret_v_err.is_empty(), "author must not pass verifying task with no active claim");

    // Verifier that handed over another device's claimed task cannot pass it and is not offered it.
    let t_ho = make_task(json!({"status": "queued"}));
    bob.call("claim_task", json!({"task_id": t_ho})).unwrap();
    ann.call("claim_task", json!({"task_id": t_ho, "status": "verifying"})).unwrap();
    let ho_next = ann.call("next_task", json!({"limit": 50})).unwrap();
    assert!(
        !ho_next["tasks_to_check"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == t_ho),
        "handover actor must not be offered task in tasks_to_check"
    );
    let ho_err = ann.call("submit_evidence", passing_check(&t_ho)).unwrap_err();
    assert!(!ho_err.is_empty(), "handover actor must not pass the task");

    // Device that previously claimed and returned a task cannot pass it or see it in tasks_to_check
    // when no new worker holds an active claim.
    let t_prev = make_task(json!({"status": "queued"}));
    ann.call("claim_task", json!({"task_id": t_prev})).unwrap();
    let (cp_q, _) = set_status(&base, &t_prev, "queued", &[("Origin", &base)]);
    assert_eq!(cp_q, 200);
    let (cp_v, _) = set_status(&base, &t_prev, "verifying", &[("Origin", &base)]);
    assert_eq!(cp_v, 200);
    let prev_next = ann.call("next_task", json!({"limit": 50})).unwrap();
    assert!(
        !prev_next["tasks_to_check"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == t_prev),
        "prior claimant must not be offered unclaimed verifying task"
    );
    let prev_err = ann.call("submit_evidence", passing_check(&t_prev)).unwrap_err();
    assert!(!prev_err.is_empty(), "previous worker must not pass the task");

    // When A's claim expires/is released and B takes over and finishes, A CAN verify B's work.
    let t_handoff = make_task(json!({"status": "queued"}));
    ann.call("claim_task", json!({"task_id": t_handoff})).unwrap();
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE tasks SET status = 'queued', assignee_id = NULL, lease_until = NULL WHERE task_id = ?1",
            [&t_handoff],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail) VALUES (?1, ?2, 'watchdog', 'lease_expired', '{}')",
            rusqlite::params![&t_handoff, db::now_ms()],
        )
        .unwrap();
    }
    bob.call("claim_task", json!({"task_id": t_handoff})).unwrap();
    bob.call("claim_task", json!({"task_id": t_handoff, "status": "verifying"})).unwrap();
    let ann_next = ann.call("next_task", json!({"limit": 50})).unwrap();
    assert!(
        ann_next["tasks_to_check"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == t_handoff),
        "prior claimant should be offered task once a new worker completes it"
    );
    let ann_verifies_b = ann.call("submit_evidence", passing_check(&t_handoff)).unwrap();
    assert_eq!(ann_verifies_b["task_status"], "verified");

    // Assigned task with a real coding heartbeat accepts passing evidence directly (200 -> verified),
    // while still blocking the task author, requeued tasks, and MCP-claimed self-pass.
    let (s_rep, rep_dev) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "reporter-mac", "display_name": "Reporter Mac"})),
        None,
    );
    assert_eq!(s_rep, 201, "{rep_dev:?}");
    let rep_token = rep_dev["token"].as_str().unwrap().to_string();
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
             VALUES ('rep-coder', 'reporter-mac', 'rep-coder', 'Reporter Coder', 'coder', '[]', 2, 1, ?1)",
            [db::now_ms()],
        )
        .unwrap();
    }
    let t_assigned = ann
        .call("create_task", json!({"area_id": "docs", "title": "Assigned reporter flow", "status": "queued"}))
        .unwrap();
    let t_assigned_id = t_assigned["task_id"].as_str().unwrap();
    let (ca, ca_body) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_assigned_id}/assign"),
        Some(json!({"assignee_id": "rep-coder", "broker_msg_id": 901})),
        None,
    );
    assert_eq!(ca, 200, "{ca_body:?}");
    // Without a work heartbeat yet, passing evidence is still rejected.
    let (no_hb_code, _) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_assigned_id,
            "fork_id": "fk-assigned-hb",
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&rep_token),
    );
    assert_eq!(no_hb_code, 409);

    let (chb, hb_assigned) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": t_assigned_id, "fork_id": "fk-assigned-hb", "phase": "coding"})),
        Some(&rep_token),
    );
    assert_eq!(chb, 200, "{hb_assigned:?}");
    assert_eq!(hb_assigned["status"], "running");

    // Task author (ann) still cannot pass its own task.
    let author_err = ann.call("submit_evidence", json!({
        "task_id": t_assigned_id,
        "fork_id": "fk-assigned-hb",
        "coder_model": "anthropic/claude-coder",
        "verdict": {
            "target_head": "abcdef1234567890",
            "decision": "pass",
            "producer_model": "google/gemini-verifier",
            "checked_commands": ["cargo test"],
            "artifacts": ["test.log"],
            "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
        }
    })).unwrap_err();
    assert!(!author_err.is_empty(), "author must remain blocked after coding heartbeat");

    let (cp, pass_assigned) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_assigned_id,
            "fork_id": "fk-assigned-hb",
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&rep_token),
    );
    assert_eq!(cp, 200, "{pass_assigned:?}");
    assert_eq!(pass_assigned["task_status"], "verified");

    // A coding heartbeat on an MCP-claimed task does not lift the claim holder's self-pass bar.
    let t_claimed_hb = make_task(json!({"status": "queued"}));
    ann.call("claim_task", json!({"task_id": t_claimed_hb})).unwrap();
    let (c_chb, _) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": t_claimed_hb, "phase": "coding"})),
        Some(&ann.token),
    );
    assert_eq!(c_chb, 200);
    let self_claimed_err = ann.call("submit_evidence", passing_check(&t_claimed_hb)).unwrap_err();
    assert!(!self_claimed_err.is_empty(), "claim holder must remain blocked after coding heartbeat");

    // Direct HTTP heartbeat on an unclaimed running task does not qualify as a recorded worker.
    let t_http_hb = make_task(json!({"status": "running"}));
    let (c_uncl_hb, _) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": t_http_hb, "phase": "coding"})),
        Some(&bob.token),
    );
    assert_eq!(c_uncl_hb, 200);
    let (uncl_http_ev, _) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(passing_check(&t_http_hb)),
        Some(&bob.token),
    );
    assert_eq!(uncl_http_ev, 409, "direct HTTP heartbeat on unclaimed running task must be rejected");
    let uncl_mcp_err = bob.call("submit_evidence", passing_check(&t_http_hb)).unwrap_err();
    assert!(!uncl_mcp_err.is_empty(), "unclaimed running task must stay rejected after HTTP heartbeat");

    // MCP heartbeat on an unclaimed running task does not qualify, and counts as sender's work record.
    let t_mcp_hb = make_task(json!({"status": "running"}));
    bob.call("heartbeat", json!({"task_id": t_mcp_hb, "phase": "coding"})).unwrap();
    let mcp_hb_self = bob.call("submit_evidence", passing_check(&t_mcp_hb)).unwrap_err();
    assert!(!mcp_hb_self.is_empty(), "MCP heartbeat sender must not pass unclaimed running task");
    let (mcp_hb_http, _) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(passing_check(&t_mcp_hb)),
        Some(&bob.token),
    );
    assert_eq!(mcp_hb_http, 409, "MCP heartbeat sender must be rejected on HTTP evidence too");
    let (cv_mcp, _) = set_status(&base, &t_mcp_hb, "verifying", &[("Origin", &base)]);
    assert_eq!(cv_mcp, 200);
    let mcp_hb_verifying = bob.call("submit_evidence", passing_check(&t_mcp_hb)).unwrap_err();
    assert!(!mcp_hb_verifying.is_empty(), "MCP heartbeat counts as sender work record on verifying task");

    // Assigned task heartbeat from a different host does not satisfy the recorded-worker check,
    // and passing evidence from a different host while running is also rejected.
    let t_mismatch = ann
        .call("create_task", json!({"area_id": "docs", "title": "Assigned mismatch", "status": "queued"}))
        .unwrap();
    let t_mismatch_id = t_mismatch["task_id"].as_str().unwrap();
    let (cm, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_mismatch_id}/assign"),
        Some(json!({"assignee_id": "rep-coder", "broker_msg_id": 902})),
        None,
    );
    assert_eq!(cm, 200);
    let (cm_hb, _) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": t_mismatch_id, "fork_id": "fk-mm", "phase": "coding"})),
        Some(&bob.token),
    );
    assert_eq!(cm_hb, 200);
    let (cm_ev_bob, _) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_mismatch_id,
            "fork_id": "fk-mm",
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&bob.token),
    );
    assert_eq!(cm_ev_bob, 409, "wrong host cannot pass assigned task");
    let (cm_ev_rep, _) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_mismatch_id,
            "fork_id": "fk-mm",
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&rep_token),
    );
    assert_eq!(cm_ev_rep, 409, "reporter cannot pass when latest heartbeat came from another host");

    // Console assign without broker_msg_id stays queued until the assigned computer sends a heartbeat,
    // which promotes it to running and allows matching passing evidence -> 200 verified.
    let t_no_msg = ann
        .call("create_task", json!({"area_id": "docs", "title": "Console assign no broker msg", "status": "queued"}))
        .unwrap();
    let t_no_msg_id = t_no_msg["task_id"].as_str().unwrap();
    let (cnm, cnm_body) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_no_msg_id}/assign"),
        Some(json!({"assignee_id": "rep-coder"})),
        None,
    );
    assert_eq!(cnm, 200, "{cnm_body:?}");
    assert_eq!(cnm_body["status"], "queued");
    // Unrelated host heartbeat must not promote the assigned queued task.
    let (cnm_wrong_hb, cnm_wrong_body) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": t_no_msg_id, "phase": "coding"})),
        Some(&bob.token),
    );
    assert_eq!(cnm_wrong_hb, 200);
    assert_eq!(cnm_wrong_body["status"], "queued");
    // Assigned host heartbeat promotes queued -> running.
    let (cnm_hb, cnm_hb_body) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": t_no_msg_id, "fork_id": "fk-no-msg", "phase": "coding"})),
        Some(&rep_token),
    );
    assert_eq!(cnm_hb, 200, "{cnm_hb_body:?}");
    assert_eq!(cnm_hb_body["status"], "running");
    let (cnm_other_ev, _) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_no_msg_id,
            "fork_id": "fk-no-msg",
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&bob.token),
    );
    assert_eq!(cnm_other_ev, 409, "other host cannot pass assigned running task");
    let (cnm_pass, cnm_pass_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_no_msg_id,
            "fork_id": "fk-no-msg",
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&rep_token),
    );
    assert_eq!(cnm_pass, 200, "{cnm_pass_body:?}");
    assert_eq!(cnm_pass_body["task_status"], "verified");

    // Requeued task with no work heartbeat stays rejected.
    let t_requeued = make_task(json!({"status": "requeued"}));
    let req_err = bob.call("submit_evidence", passing_check(&t_requeued)).unwrap_err();
    assert!(!req_err.is_empty(), "requeued task without work heartbeat must be rejected");
    assert_eq!(r2["idempotent"], true);

    // 3) Closed tasks cannot be reopened or moved by an agent via claim_task.
    let (c, _) = set_status(&base, &t_http, "done", &[("Origin", &base)]);
    assert_eq!(c, 200);
    for target in ["verifying", "blocked", "queued"] {
        let err = ann.call("claim_task", json!({"task_id": t_http, "status": target})).unwrap_err();
        assert!(err.contains("closed"), "done -> {target} must fail: {err}");
    }
    let t_cancelled = make_task(json!({}));
    let (c, _) = set_status(&base, &t_cancelled, "cancelled", &[("Origin", &base)]);
    assert_eq!(c, 200);
    let err = ann.call("claim_task", json!({"task_id": t_cancelled, "status": "queued"})).unwrap_err();
    assert!(err.contains("closed"), "cancelled -> queued must fail: {err}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn device_registration_allows_tokenless_placeholder_and_revoked_and_rejects_existing_with_token() {
    let expected_msg =
        "A device with this host_id is already registered. Unregister it in the console first, then re-run.";
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());
    let db_path = dir.join("teamd.db");

    let open_db = || rusqlite::Connection::open(&db_path).expect("open test db");
    let token_hash_for = |host_id: &str| -> String {
        open_db()
            .query_row(
                "SELECT token_hash FROM devices WHERE host_id = ?1",
                [host_id],
                |r| r.get(0),
            )
            .expect("query token_hash")
    };
    let issue_code = |display_name: &str| -> String {
        let (s, resp) = http_json(
            "POST",
            &format!("{base}/api/devices/enroll-token"),
            Some(json!({"os": "linux", "display_name": display_name, "teamd_url": base})),
            None,
        );
        assert_eq!(s, 201, "enroll-token failed: {resp:?}");
        resp["code"].as_str().unwrap().to_string()
    };

    // Seed active tokenless placeholder devices (simulating broker-created rows).
    {
        let conn = open_db();
        let now = teamd_core::db::now_ms();
        for host_id in ["mcp-placeholder", "enroll-placeholder"] {
            conn.execute(
                "INSERT INTO devices (host_id, display_name, tailscale_ip, token_hash, status, last_seen_at, created_at)
                 VALUES (?1, ?1, NULL, '', 'active', ?2, ?2)",
                rusqlite::params![host_id, now],
            )
            .expect("insert placeholder device");
        }
    }

    // 1. Tokenless active placeholder first install succeeds for both endpoints.
    let (s, mcp_ph) = http_json(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"host_id": "mcp-placeholder", "display_name": "MCP Placeholder", "teamd_url": base})),
        None,
    );
    assert_eq!(s, 201, "mcp-token on active tokenless placeholder must succeed: {mcp_ph:?}");
    let mcp_ph_tok = mcp_ph["token"].as_str().unwrap().to_string();
    assert!(!mcp_ph_tok.is_empty());
    let (hb_s, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&mcp_ph_tok));
    assert_eq!(hb_s, 200);

    let ph_code = issue_code("Enroll Placeholder");
    let (s, enr_ph) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({"code": ph_code, "host_id": "enroll-placeholder", "display_name": "Enroll Placeholder"})),
        None,
    );
    assert_eq!(s, 201, "enroll on active tokenless placeholder must succeed: {enr_ph:?}");
    let enr_ph_tok = enr_ph["token"].as_str().unwrap().to_string();
    assert!(!enr_ph_tok.is_empty());
    let (hb_s, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&enr_ph_tok));
    assert_eq!(hb_s, 200);

    // 2. Existing non-revoked device with token (active and non-active) returns 409 and preserves key.
    let (s, mcp_first) = http_json(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"host_id": "mcp-dup", "display_name": "MCP Dup", "teamd_url": base})),
        None,
    );
    assert_eq!(s, 201, "initial mcp-token failed: {mcp_first:?}");
    let mcp_orig_tok = mcp_first["token"].as_str().unwrap().to_string();
    let mcp_orig_hash = token_hash_for("mcp-dup");
    assert!(!mcp_orig_hash.is_empty());

    let (s, mcp_dup_active) = http_json(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"host_id": "mcp-dup", "display_name": "MCP Dup", "teamd_url": base})),
        None,
    );
    assert_eq!(s, 409, "duplicate active mcp-token must return 409: {mcp_dup_active:?}");
    assert_eq!(mcp_dup_active["error"], expected_msg);
    assert_eq!(token_hash_for("mcp-dup"), mcp_orig_hash);
    let (hb_s, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&mcp_orig_tok));
    assert_eq!(hb_s, 200);

    open_db()
        .execute("UPDATE devices SET status = 'offline' WHERE host_id = 'mcp-dup'", [])
        .expect("mark mcp-dup non-active");
    let (s, mcp_dup_offline) = http_json(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"host_id": "mcp-dup", "display_name": "MCP Dup", "teamd_url": base})),
        None,
    );
    assert_eq!(s, 409, "duplicate non-active non-revoked mcp-token must return 409: {mcp_dup_offline:?}");
    assert_eq!(mcp_dup_offline["error"], expected_msg);
    assert_eq!(token_hash_for("mcp-dup"), mcp_orig_hash);

    let enr_code_1 = issue_code("Enroll Dup");
    let (s, enr_first) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({"code": enr_code_1, "host_id": "enroll-dup", "display_name": "Enroll Dup"})),
        None,
    );
    assert_eq!(s, 201, "initial enroll failed: {enr_first:?}");
    let enr_orig_tok = enr_first["token"].as_str().unwrap().to_string();
    let enr_orig_hash = token_hash_for("enroll-dup");
    assert!(!enr_orig_hash.is_empty());

    // Invalid code must fail before checking host_id.
    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({"code": "enr_nonexistent", "host_id": "enroll-dup"})),
        None,
    );
    assert_eq!(s, 404);

    let enr_code_2 = issue_code("Enroll Dup Retry");
    let (s, enr_dup_active) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({"code": enr_code_2, "host_id": "enroll-dup"})),
        None,
    );
    assert_eq!(s, 409, "duplicate active enroll must return 409: {enr_dup_active:?}");
    assert_eq!(enr_dup_active["error"], expected_msg);
    assert_eq!(token_hash_for("enroll-dup"), enr_orig_hash);
    let (hb_s, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&enr_orig_tok));
    assert_eq!(hb_s, 200);

    open_db()
        .execute("UPDATE devices SET status = 'offline' WHERE host_id = 'enroll-dup'", [])
        .expect("mark enroll-dup non-active");
    let (s, enr_dup_offline) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({"code": enr_code_2, "host_id": "enroll-dup"})),
        None,
    );
    assert_eq!(s, 409, "duplicate non-active non-revoked enroll must return 409: {enr_dup_offline:?}");
    assert_eq!(enr_dup_offline["error"], expected_msg);
    assert_eq!(token_hash_for("enroll-dup"), enr_orig_hash);

    // 3. Unregister then reinstall succeeds (and enroll reuses the unconsumed code).
    let (s, _) = http_json("POST", &format!("{base}/api/devices/mcp-dup/revoke"), Some(json!({})), None);
    assert_eq!(s, 200);
    let (hb_old, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&mcp_orig_tok));
    assert_eq!(hb_old, 401);
    let (s, mcp_re) = http_json(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"host_id": "mcp-dup", "display_name": "MCP Dup Re", "teamd_url": base})),
        None,
    );
    assert_eq!(s, 201, "mcp-token after revoke must succeed: {mcp_re:?}");
    let mcp_new_tok = mcp_re["token"].as_str().unwrap().to_string();
    assert_ne!(mcp_new_tok, mcp_orig_tok);
    let (hb_new, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&mcp_new_tok));
    assert_eq!(hb_new, 200);

    let (s, _) = http_json("POST", &format!("{base}/api/devices/enroll-dup/revoke"), Some(json!({})), None);
    assert_eq!(s, 200);
    let (hb_old, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&enr_orig_tok));
    assert_eq!(hb_old, 401);
    let (s, enr_re) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({"code": enr_code_2, "host_id": "enroll-dup", "display_name": "Enroll Dup Re"})),
        None,
    );
    assert_eq!(s, 201, "enroll after revoke must succeed using unconsumed code: {enr_re:?}");
    let enr_new_tok = enr_re["token"].as_str().unwrap().to_string();
    assert_ne!(enr_new_tok, enr_orig_tok);
    let (hb_new, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&enr_new_tok));
    assert_eq!(hb_new, 200);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn host_suffix_protects_existing_device_and_distinguishes_same_vs_other_computer() {
    let expected_reinstall_msg =
        "A device with this host_id is already registered. Unregister it in the console first, then re-run.";
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());
    let db_path = dir.join("teamd.db");

    let open_db = || rusqlite::Connection::open(&db_path).expect("open test db");
    let token_hash_for = |host_id: &str| -> String {
        open_db()
            .query_row(
                "SELECT token_hash FROM devices WHERE host_id = ?1",
                [host_id],
                |r| r.get(0),
            )
            .expect("query token_hash")
    };
    let member_host_for = |peer_id: &str| -> String {
        open_db()
            .query_row(
                "SELECT host_id FROM members WHERE peer_id = ?1",
                [peer_id],
                |r| r.get(0),
            )
            .expect("query member host_id")
    };
    let issue_code = |display_name: &str| -> String {
        let (s, resp) = http_json(
            "POST",
            &format!("{base}/api/devices/enroll-token"),
            Some(json!({"os": "macos", "display_name": display_name, "teamd_url": base})),
            None,
        );
        assert_eq!(s, 201, "enroll-token failed: {resp:?}");
        resp["code"].as_str().unwrap().to_string()
    };

    // 1. Register computer A as `macbook-pro` with machine fingerprint.
    let code_a = issue_code("MacBook Pro");
    let (s, dev_a) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({
            "code": code_a,
            "host_id": "macbook-pro",
            "display_name": "macbook-pro",
            "peer_id": "macbook-pro-reporter",
            "role": "reporter",
            "machine_id": "11111111-AAAA-BBBB-CCCC-000000000001",
            "allow_suffix": true
        })),
        None,
    );
    assert_eq!(s, 201, "initial enroll failed: {dev_a:?}");
    assert_eq!(dev_a["host_id"], "macbook-pro");
    assert_eq!(dev_a["peer_id"], "macbook-pro-reporter");
    let tok_a = dev_a["token"].as_str().unwrap().to_string();
    let hash_a = token_hash_for("macbook-pro");
    let stored_fp: String = open_db()
        .query_row(
            "SELECT fingerprint_hash FROM device_fingerprints WHERE host_id = 'macbook-pro'",
            [],
            |r| r.get(0),
        )
        .expect("stored fingerprint");
    assert!(!stored_fp.contains("11111111"), "raw machine_id must not be persisted");

    // 2. Same computer reinstall returns 409 (even with allow_suffix=true) and preserves key.
    let code_same = issue_code("MacBook Pro Reinstall");
    let (s, same_resp) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({
            "code": code_same,
            "host_id": "macbook-pro",
            "machine_id": "11111111-aaaa-bbbb-cccc-000000000001",
            "allow_suffix": true
        })),
        None,
    );
    assert_eq!(s, 409, "same-device reinstall must return 409: {same_resp:?}");
    assert_eq!(same_resp["error"], expected_reinstall_msg);
    assert_eq!(same_resp["same_device"], true);
    assert_eq!(same_resp["reason"], "same_device_reinstall");
    assert_eq!(token_hash_for("macbook-pro"), hash_a);
    let (hb_a, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&tok_a));
    assert_eq!(hb_a, 200);

    // 3. Different computer without allow_suffix gets 409 with suggested_host_id (no unregister advice).
    let (s, other_409) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({
            "code": code_same,
            "host_id": "macbook-pro",
            "machine_id": "22222222-DDDD-EEEE-FFFF-000000000002",
            "allow_suffix": false
        })),
        None,
    );
    assert_eq!(s, 409, "other device without allow_suffix must return 409: {other_409:?}");
    assert_eq!(other_409["same_device"], false);
    assert_eq!(other_409["reason"], "host_id_in_use_by_other_device");
    let suggested = other_409["suggested_host_id"].as_str().unwrap().to_string();
    assert!(suggested.starts_with("macbook-pro-"), "{suggested}");
    assert!(
        !other_409["error"].as_str().unwrap().to_ascii_lowercase().contains("unregister"),
        "other-device conflict must not advise unregistering: {other_409:?}"
    );
    assert_eq!(token_hash_for("macbook-pro"), hash_a);

    // 4. Different computer with allow_suffix=true gets registered with suffix while original stays 200.
    let (s, dev_b) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({
            "code": code_same,
            "host_id": "macbook-pro",
            "display_name": "macbook-pro",
            "peer_id": "macbook-pro-reporter",
            "role": "reporter",
            "machine_id": "22222222-DDDD-EEEE-FFFF-000000000002",
            "allow_suffix": true
        })),
        None,
    );
    assert_eq!(s, 201, "other device with allow_suffix=true must succeed: {dev_b:?}");
    let host_b = dev_b["host_id"].as_str().unwrap().to_string();
    let peer_b = dev_b["peer_id"].as_str().unwrap().to_string();
    let tok_b = dev_b["token"].as_str().unwrap().to_string();
    assert_eq!(host_b, suggested);
    assert_eq!(dev_b["requested_host_id"], "macbook-pro");
    assert_eq!(dev_b["suffixed"], true);
    assert_eq!(dev_b["suffix_reason"], "distinct_device");
    assert_eq!(peer_b, format!("{host_b}-reporter"));
    assert_ne!(tok_b, tok_a);
    assert_eq!(token_hash_for("macbook-pro"), hash_a);
    assert_eq!(member_host_for("macbook-pro-reporter"), "macbook-pro");
    assert_eq!(member_host_for(&peer_b), host_b);

    let (hb_a2, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&tok_a));
    assert_eq!(hb_a2, 200, "original macbook-pro must keep authenticating");
    let (hb_b, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&tok_b));
    assert_eq!(hb_b, 200, "suffixed macbook-pro device must authenticate");

    // Revoking suffixed device must not affect original macbook-pro.
    let (s, _) = http_json("POST", &format!("{base}/api/devices/{host_b}/revoke"), Some(json!({})), None);
    assert_eq!(s, 200);
    let (hb_b_revoked, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&tok_b));
    assert_eq!(hb_b_revoked, 401);
    let (hb_a3, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&tok_a));
    assert_eq!(hb_a3, 200);

    // 5. Legacy device without stored fingerprint is never rotated or invalidated.
    let legacy_code = issue_code("Legacy Mac");
    let (s, legacy_dev) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({"code": legacy_code, "host_id": "macbook-legacy", "display_name": "Legacy"})),
        None,
    );
    assert_eq!(s, 201);
    let legacy_tok = legacy_dev["token"].as_str().unwrap().to_string();
    let legacy_hash = token_hash_for("macbook-legacy");
    let second_legacy_code = issue_code("Legacy Mac 2");
    let (s, legacy_b) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({
            "code": second_legacy_code,
            "host_id": "macbook-legacy",
            "machine_id": "33333333-0000-0000-0000-000000000003",
            "allow_suffix": true
        })),
        None,
    );
    assert_eq!(s, 201, "legacy collision with allow_suffix=true must suffix: {legacy_b:?}");
    assert_eq!(legacy_b["suffixed"], true);
    assert_eq!(legacy_b["suffix_reason"], "host_id_in_use");
    assert_eq!(token_hash_for("macbook-legacy"), legacy_hash);
    let (hb_leg, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&legacy_tok));
    assert_eq!(hb_leg, 200);

    // 6. MCP token endpoint applies the same guard and suffixing contract.
    let (s, mcp_a) = http_json(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({
            "host_id": "mcp-mac",
            "display_name": "mcp-mac",
            "teamd_url": base,
            "machine_id": "fp-mcp-a"
        })),
        None,
    );
    assert_eq!(s, 201, "mcp-a failed: {mcp_a:?}");
    let mcp_tok_a = mcp_a["token"].as_str().unwrap().to_string();
    let mcp_hash_a = token_hash_for("mcp-mac");

    let (s, mcp_same) = http_json(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({
            "host_id": "mcp-mac",
            "teamd_url": base,
            "machine_id": "fp-mcp-a",
            "allow_suffix": true
        })),
        None,
    );
    assert_eq!(s, 409, "mcp same-device reinstall must return 409: {mcp_same:?}");
    assert_eq!(mcp_same["same_device"], true);
    assert_eq!(token_hash_for("mcp-mac"), mcp_hash_a);

    let (s, mcp_other_409) = http_json(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({
            "host_id": "mcp-mac",
            "teamd_url": base,
            "machine_id": "fp-mcp-b"
        })),
        None,
    );
    assert_eq!(s, 409, "mcp other device without allow_suffix must return 409: {mcp_other_409:?}");
    assert_eq!(mcp_other_409["reason"], "host_id_in_use_by_other_device");

    let (s, mcp_b) = http_json(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({
            "host_id": "mcp-mac",
            "teamd_url": base,
            "machine_id": "fp-mcp-b",
            "allow_suffix": true
        })),
        None,
    );
    assert_eq!(s, 201, "mcp other device with allow_suffix=true must succeed: {mcp_b:?}");
    assert_eq!(mcp_b["suffixed"], true);
    assert_eq!(mcp_b["requested_host_id"], "mcp-mac");
    let mcp_tok_b = mcp_b["token"].as_str().unwrap().to_string();
    assert_eq!(token_hash_for("mcp-mac"), mcp_hash_a);
    let (hb_ma, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&mcp_tok_a));
    assert_eq!(hb_ma, 200);
    let (hb_mb, _) = http_json("POST", &format!("{base}/heartbeat"), Some(json!({})), Some(&mcp_tok_b));
    assert_eq!(hb_mb, 200);

    // 7. Validation errors return 400.
    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"host_id": "bad-opt", "teamd_url": base, "allow_suffix": "yes"})),
        None,
    );
    assert_eq!(s, 400);
    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({"code": "enr_x", "host_id": "bad-mid", "machine_id": "bad id\nwith spaces"})),
        None,
    );
    assert_eq!(s, 400);

    // 8. Revoking macbook-pro clears its fingerprint so a fresh device can re-enroll cleanly.
    let (s, _) = http_json("POST", &format!("{base}/api/devices/macbook-pro/revoke"), Some(json!({})), None);
    assert_eq!(s, 200);
    let fp_count: i64 = open_db()
        .query_row(
            "SELECT COUNT(*) FROM device_fingerprints WHERE host_id = 'macbook-pro'",
            [],
            |r| r.get(0),
        )
        .expect("fp count");
    assert_eq!(fp_count, 0);
    let code_new = issue_code("MacBook Pro New");
    let (s, dev_new) = http_json(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({
            "code": code_new,
            "host_id": "macbook-pro",
            "machine_id": "44444444-0000-0000-0000-000000000004",
            "allow_suffix": true
        })),
        None,
    );
    assert_eq!(s, 201, "enroll after revoke must reuse macbook-pro: {dev_new:?}");
    assert_eq!(dev_new["host_id"], "macbook-pro");
    assert!(dev_new.get("suffixed").is_none());

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn oversized_request_headers_and_too_many_headers_return_431() {
    use std::io::Read;
    let (handle, dir) = start_test_server(false);
    let addr = handle.addr();

    let send_raw = |raw: &[u8]| -> String {
        let mut stream = TcpStream::connect(addr).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let _ = stream.write_all(raw);
        let _ = stream.flush();
        let mut resp = String::new();
        let _ = stream.read_to_string(&mut resp);
        resp
    };

    // Header block exceeding 32 KiB.
    let big_val = "a".repeat(33 * 1024);
    let big_hdr = format!("GET /health HTTP/1.1\r\nHost: localhost\r\nX-Big: {big_val}\r\n\r\n");
    let resp_big = send_raw(big_hdr.as_bytes());
    assert!(
        resp_big.starts_with("HTTP/1.1 431 "),
        "expected 431 for oversized header block, got: {}",
        resp_big.lines().next().unwrap_or("<empty>")
    );

    // Header count exceeding 128 (including repeated header names).
    let mut many_hdr = String::from("GET /health HTTP/1.1\r\nHost: localhost\r\n");
    for _ in 0..128 {
        many_hdr.push_str("X-Dup: a\r\n");
    }
    many_hdr.push_str("\r\n");
    let resp_many = send_raw(many_hdr.as_bytes());
    assert!(
        resp_many.starts_with("HTTP/1.1 431 "),
        "expected 431 for too many headers, got: {}",
        resp_many.lines().next().unwrap_or("<empty>")
    );

    // Request line exceeding 32 KiB.
    let big_path = "p".repeat(33 * 1024);
    let big_req_line = format!("GET /{big_path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
    let resp_line = send_raw(big_req_line.as_bytes());
    assert!(
        resp_line.starts_with("HTTP/1.1 431 "),
        "expected 431 for oversized request line, got: {}",
        resp_line.lines().next().unwrap_or("<empty>")
    );

    // Normal request still succeeds.
    let resp_ok = send_raw(b"GET /health HTTP/1.1\r\nHost: localhost\r\nX-Ok: 1\r\n\r\n");
    assert!(
        resp_ok.starts_with("HTTP/1.1 200 "),
        "expected 200 for normal request, got: {}",
        resp_ok.lines().next().unwrap_or("<empty>")
    );

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reporter_cross_model_pass_allows_cli_actor_matching_host_id() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let make_task = hub_with_docs_area(&base);
    let (ann, bob) = (McpAgent::connect(&base, "ann"), McpAgent::connect(&base, "bob"));

    // Register an installed dedicated reporter device `mac-host` with a coding member.
    let (s_dev, dev) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "mac-host", "display_name": "Mac Host"})),
        None,
    );
    assert_eq!(s_dev, 201, "{dev:?}");
    let mac_token = dev["token"].as_str().unwrap().to_string();
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
             VALUES ('mac-host', 'mac-host', 'mac-host', 'Mac Host', 'coder', '[]', 2, 1, ?1)",
            [db::now_ms()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
             VALUES ('mac-coder', 'mac-host', 'mac-coder', 'Mac Coder', 'coder', '[]', 2, 1, ?1)",
            [db::now_ms()],
        )
        .unwrap();
    }

    // 1) Task assigned to mac-host, moved to verifying via REST transition with actor == host_id
    // (simulating `TEAMD_ACTOR=mac-host pt verify <task_id>`).
    let t_cli = make_task(json!({"status": "queued", "assignee_id": "mac-host"}));
    let (ct, ct_body) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_cli}/transition"),
        Some(json!({"status": "verifying", "actor": "mac-host"})),
        None,
    );
    assert_eq!(ct, 200, "{ct_body:?}");

    // Cross-model passing evidence from mac-host's reporter must succeed.
    let (cp, pass_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_cli,
            "fork_id": format!("fork-{t_cli}"),
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&mac_token),
    );
    assert_eq!(cp, 200, "reporter cross-model pass must succeed: {pass_body:?}");
    assert_eq!(pass_body["task_status"], "verified");

    // 2) Authenticated MCP handover remains blocked even when actor string differs from host_id.
    let t_ho = make_task(json!({"status": "queued"}));
    bob.call("claim_task", json!({"task_id": t_ho})).unwrap();
    ann.call(
        "claim_task",
        json!({"task_id": t_ho, "status": "verifying", "actor": "someone-else"}),
    )
    .unwrap();
    let ho_next = ann.call("next_task", json!({"limit": 50})).unwrap();
    assert!(
        !ho_next["tasks_to_check"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == t_ho),
        "MCP handover host must not be offered task in tasks_to_check"
    );
    let ho_err = ann.call("submit_evidence", passing_check(&t_ho)).unwrap_err();
    assert!(ho_err.contains("You did the work"), "{ho_err}");
    let (ho_http, ho_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_ho,
            "fork_id": format!("fork-{t_ho}"),
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&ann.token),
    );
    assert_eq!(ho_http, 409, "{ho_body:?}");

    // Independent third device can still pass the MCP-handed-over task.
    let (ho_ok_http, ho_ok_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_ho,
            "fork_id": format!("fork-{t_ho}"),
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&mac_token),
    );
    assert_eq!(ho_ok_http, 200, "{ho_ok_body:?}");
    assert_eq!(ho_ok_body["task_status"], "verified");

    // 3) REST transition to verifying authenticated with a device/MCP token records host_id
    // even when a custom actor string is supplied, so that device cannot pass its own handover.
    let t_rest_dev = make_task(json!({"status": "queued"}));
    bob.call("claim_task", json!({"task_id": t_rest_dev})).unwrap();
    let (rt_code, rt_body) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_rest_dev}/transition"),
        Some(json!({"status": "verifying", "actor": "someone-else"})),
        Some(&ann.token),
    );
    assert_eq!(rt_code, 200, "{rt_body:?}");
    let rt_mcp_err = ann.call("submit_evidence", passing_check(&t_rest_dev)).unwrap_err();
    assert!(rt_mcp_err.contains("You did the work"), "{rt_mcp_err}");
    let (rt_ev_code, rt_ev_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_rest_dev,
            "fork_id": format!("fork-{t_rest_dev}"),
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&ann.token),
    );
    assert_eq!(rt_ev_code, 409, "{rt_ev_body:?}");

    // No-op REST verifying -> verifying from an independent device preserves the handover marker.
    let (noop_code, noop_body) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_rest_dev}/transition"),
        Some(json!({"status": "verifying", "actor": "other-actor"})),
        Some(&mac_token),
    );
    assert_eq!(noop_code, 200, "{noop_body:?}");
    let (rt_ok_code, rt_ok_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_rest_dev,
            "fork_id": format!("fork-{t_rest_dev}"),
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&mac_token),
    );
    assert_eq!(rt_ok_code, 200, "{rt_ok_body:?}");
    assert_eq!(rt_ok_body["task_status"], "verified");

    // 4) Dedicated reporter computer credentials keep cross-model pass working after REST verifying.
    let (s_rep, rep_dev) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "ded-reporter", "display_name": "Dedicated Reporter"})),
        None,
    );
    assert_eq!(s_rep, 201, "{rep_dev:?}");
    let rep_token = rep_dev["token"].as_str().unwrap().to_string();
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
             VALUES ('ded-coder', 'ded-reporter', 'ded-coder', 'Dedicated Coder', 'coder', '[]', 2, 1, ?1)",
            [db::now_ms()],
        )
        .unwrap();
    }
    let t_rep = make_task(json!({"status": "queued", "assignee_id": "ded-coder"}));
    let (rep_tr_code, rep_tr_body) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_rep}/transition"),
        Some(json!({"status": "verifying", "actor": "ded-coder"})),
        Some(&rep_token),
    );
    assert_eq!(rep_tr_code, 200, "{rep_tr_body:?}");
    let (rep_ok_code, rep_ok_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_rep,
            "fork_id": format!("fork-{t_rep}"),
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&rep_token),
    );
    assert_eq!(rep_ok_code, 200, "{rep_ok_body:?}");
    assert_eq!(rep_ok_body["task_status"], "verified");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn post_evidence_fork_id_lookup_enforces_independence_and_fails_closed() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let make_task = hub_with_docs_area(&base);
    let (ann, bob) = (McpAgent::connect(&base, "ann"), McpAgent::connect(&base, "bob"));

    // Unique fork_id attached to task claimed and handed over by ann.
    let t_unique = make_task(json!({}));
    let unique_fork = "fork-unique-claim-check";
    ann.call("claim_task", json!({"task_id": t_unique})).unwrap();
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE tasks SET fork_id = ?1 WHERE task_id = ?2",
            rusqlite::params![unique_fork, &t_unique],
        )
        .unwrap();
    }
    ann.call("claim_task", json!({"task_id": t_unique, "status": "verifying"}))
        .unwrap();

    // 1) Omitted task_id with unique fork_id STILL rejects self-pass (409).
    let (c_self, b_self) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "fork_id": unique_fork,
            "assignee_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&ann.token),
    );
    assert_eq!(c_self, 409, "self-pass via omitted task_id + fork_id must fail: {b_self:?}");

    // 2) Whitespace task_id with verdict.fork_id also rejects self-pass (409).
    let (c_ws, b_ws) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": "   ",
            "assignee_model": "anthropic/claude-coder",
            "verdict": {
                "fork_id": unique_fork,
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&ann.token),
    );
    assert_eq!(c_ws, 409, "self-pass via blank task_id + verdict.fork_id must fail: {b_ws:?}");

    // 3) Omitted task_id with verdict.fork_id and missing coder_model returns 400 missing_coder_model.
    let (c_mc, b_mc) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "verdict": {
                "fork_id": unique_fork,
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&bob.token),
    );
    assert_eq!(c_mc, 400, "{b_mc:?}");
    assert_eq!(b_mc["code"], "missing_coder_model");

    // 4) Omitted task_id with unknown fork_id returns 404.
    let (c_404, b_404) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "fork_id": "fork-does-not-exist",
            "assignee_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&bob.token),
    );
    assert_eq!(c_404, 404, "{b_404:?}");

    // 5) Omitted task_id with unique fork_id and matching target_head succeeds (200 verified).
    ann.call(
        "heartbeat",
        json!({"task_id": t_unique, "target_head": "abcdef1234567890"}),
    )
    .unwrap();
    let (c_ok, b_ok) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "fork_id": unique_fork,
            "assignee_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&bob.token),
    );
    assert_eq!(c_ok, 200, "{b_ok:?}");
    assert_eq!(b_ok["task_id"], t_unique);
    assert_eq!(b_ok["task_status"], "verified");

    // 6) Ambiguous fork_id (2 tasks) fails closed (409) without mutating either task.
    let t_dup_a = make_task(json!({}));
    let t_dup_b = make_task(json!({}));
    let dup_fork = "fork-ambiguous-claim-check";
    for tid in [&t_dup_a, &t_dup_b] {
        ann.call("claim_task", json!({"task_id": tid})).unwrap();
        ann.call("claim_task", json!({"task_id": tid, "status": "verifying"}))
            .unwrap();
    }
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        for tid in [&t_dup_a, &t_dup_b] {
            conn.execute(
                "UPDATE tasks SET fork_id = ?1 WHERE task_id = ?2",
                rusqlite::params![dup_fork, tid],
            )
            .unwrap();
        }
    }
    let (c_amb, b_amb) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "verdict": {
                "fork_id": dup_fork,
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            },
            "assignee_model": "anthropic/claude-coder",
        })),
        Some(&bob.token),
    );
    assert_eq!(c_amb, 409, "ambiguous fork_id must fail closed with 409: {b_amb:?}");
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        for tid in [&t_dup_a, &t_dup_b] {
            let task = db::get_task(&conn, tid).unwrap().unwrap();
            assert_eq!(task["status"], "verifying", "{tid} must remain verifying");
            assert!(
                evidence::list_task_evidence(&conn, tid).unwrap().is_empty(),
                "{tid} must have no persisted evidence"
            );
        }
    }

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rest_heartbeat_unattributed_verifying_and_assigned_computer_guards() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let make_task = hub_with_docs_area(&base);
    let (ann, bob) = (McpAgent::connect(&base, "ann"), McpAgent::connect(&base, "bob"));

    // (1) Non-reporter device sends REST /heartbeat on a running task; after a human moves it
    // to verifying, the same device cannot pass it (409), while an independent verifier can.
    let t_rest_hb = make_task(json!({"status": "running"}));
    let (hb_code, hb_body) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": t_rest_hb, "phase": "coding"})),
        Some(&bob.token),
    );
    assert_eq!(hb_code, 200, "{hb_body:?}");
    let (tr_code, tr_body) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_rest_hb}/transition"),
        Some(json!({"status": "verifying", "actor": "human"})),
        None,
    );
    assert_eq!(tr_code, 200, "{tr_body:?}");
    let (self_ev_code, self_ev_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_rest_hb,
            "fork_id": format!("fork-{t_rest_hb}"),
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&bob.token),
    );
    assert_eq!(self_ev_code, 409, "REST heartbeat device must not pass its own task: {self_ev_body:?}");
    let bob_mcp_err = bob.call("submit_evidence", passing_check(&t_rest_hb)).unwrap_err();
    assert!(bob_mcp_err.contains("You did the work"), "{bob_mcp_err}");
    let ann_next_hb = ann.call("next_task", json!({"limit": 50})).unwrap();
    assert!(
        ann_next_hb["tasks_to_check"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == t_rest_hb),
        "independent verifier should be offered task with REST heartbeat worker"
    );
    let ann_pass_hb = ann.call("submit_evidence", passing_check(&t_rest_hb)).unwrap();
    assert_eq!(ann_pass_hb["task_status"], "verified");

    // Dedicated reporter computer heartbeat remains allowed for cross-model pass.
    let (s_rep, rep_dev) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "ded-hb-host", "display_name": "Dedicated HB Host"})),
        None,
    );
    assert_eq!(s_rep, 201, "{rep_dev:?}");
    let rep_token = rep_dev["token"].as_str().unwrap().to_string();
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
             VALUES ('ded-hb-coder', 'ded-hb-host', 'ded-hb-coder', 'Dedicated HB Coder', 'coder', '[]', 2, 1, ?1)",
            [db::now_ms()],
        )
        .unwrap();
    }
    let t_rep_hb = make_task(json!({"status": "queued"}));
    let (assign_rep_code, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_rep_hb}/assign"),
        Some(json!({"assignee_id": "ded-hb-coder"})),
        None,
    );
    assert_eq!(assign_rep_code, 200);
    let (rep_hb_code, _) = http_json(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": t_rep_hb, "fork_id": "fk-ded-hb", "phase": "coding"})),
        Some(&rep_token),
    );
    assert_eq!(rep_hb_code, 200);
    let (rep_v_code, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_rep_hb}/transition"),
        Some(json!({"status": "verifying", "actor": "ded-hb-coder"})),
        Some(&rep_token),
    );
    assert_eq!(rep_v_code, 200);
    let (rep_ev_code, rep_ev_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_rep_hb,
            "fork_id": "fk-ded-hb",
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&rep_token),
    );
    assert_eq!(rep_ev_code, 200, "dedicated reporter cross-model pass must succeed: {rep_ev_body:?}");
    assert_eq!(rep_ev_body["task_status"], "verified");

    // (2) Unauthenticated running and verifying transitions leave the task without an
    // authenticated worker: excluded from tasks_to_check, rejected on pass (409), and surfaced
    // for human review in inbox and task responses.
    let t_unattr = make_task(json!({"status": "queued"}));
    let (u_run_code, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_unattr}/transition"),
        Some(json!({"status": "running", "actor": "unauth-runner"})),
        None,
    );
    assert_eq!(u_run_code, 200);
    let (u_ver_code, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_unattr}/transition"),
        Some(json!({"status": "verifying", "actor": "unauth-runner"})),
        None,
    );
    assert_eq!(u_ver_code, 200);
    let bob_next = bob.call("next_task", json!({"limit": 50})).unwrap();
    assert!(
        !bob_next["tasks_to_check"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == t_unattr),
        "unattributed verifying task must not appear in agent tasks_to_check"
    );
    let unattr_mcp_err = bob.call("submit_evidence", passing_check(&t_unattr)).unwrap_err();
    assert!(unattr_mcp_err.contains("human review"), "{unattr_mcp_err}");
    let (inbox_code, inbox_body) = http_json("GET", &format!("{base}/api/inbox"), None, None);
    assert_eq!(inbox_code, 200);
    assert!(
        inbox_body["items"].as_array().unwrap().iter().any(|item| {
            item["kind"] == "unattributed_check"
                && item["ref_id"] == t_unattr
                && item["needs_human_review"] == true
                && item["reason"] == "no_authenticated_worker"
        }),
        "unattributed verifying task must appear in inbox for human review: {inbox_body:?}"
    );
    let (task_code, task_body) = http_json("GET", &format!("{base}/api/tasks/{t_unattr}"), None, None);
    assert_eq!(task_code, 200);
    assert_eq!(task_body["needs_human_review"], true);
    assert_eq!(task_body["review_reason"], "no_authenticated_worker");

    // Non-reporter zero-install keys on HTTP /evidence follow the same unattributed verifying
    // rule as MCP submit_evidence (409), while non-zero-install devices still reach validation (422).
    let t_unattr_http = make_task(json!({"status": "queued"}));
    assert_eq!(
        http_json(
            "POST",
            &format!("{base}/api/tasks/{t_unattr_http}/transition"),
            Some(json!({"status": "verifying", "actor": "parity-test"})),
            None,
        )
        .0,
        200
    );
    let (unattr_zi_code, unattr_zi_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_unattr_http,
            "fork_id": format!("fork-{t_unattr_http}"),
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&bob.token),
    );
    assert_eq!(unattr_zi_code, 409, "zero-install key must be rejected on unattributed verifying: {unattr_zi_body:?}");

    let (s_plain_dev, plain_dev) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "parity-plain-node", "display_name": "Parity Plain Node"})),
        None,
    );
    assert_eq!(s_plain_dev, 201, "{plain_dev:?}");
    let plain_token = plain_dev["token"].as_str().unwrap().to_string();
    let (unattr_http_code, unattr_http_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_unattr_http,
            "fork_id": format!("fork-{t_unattr_http}"),
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
            }
        })),
        Some(&plain_token),
    );
    assert_eq!(unattr_http_code, 422, "{unattr_http_body:?}");
    assert_eq!(unattr_http_body["reject_reason"], "missing_or_invalid_merge_danger");

    // (2b) Dedicated reporter device can submit passing evidence even when it is NOT the assigned computer.
    let (s_other_rep, other_rep_dev) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "other-ded-rep", "display_name": "Other Dedicated Reporter"})),
        None,
    );
    assert_eq!(s_other_rep, 201, "{other_rep_dev:?}");
    let other_rep_token = other_rep_dev["token"].as_str().unwrap().to_string();
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
             VALUES ('other-ded-coder', 'other-ded-rep', 'other-ded-coder', 'Other Dedicated Coder', 'coder', '[]', 2, 1, ?1)",
            [db::now_ms()],
        )
        .unwrap();
        let ev = json!({
            "task_id": t_unattr,
            "fork_id": format!("fork-{t_unattr}"),
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        });
        // Even on the MCP check path (allow_reporter_fallback = false), a dedicated reporter is allowed.
        crate::mcp::claim::check_independent(&conn, &ev, Some("other-ded-rep"), false)
            .expect("dedicated reporter must be allowed even when not assigned computer");
    }
    let (other_rep_code, other_rep_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({
            "task_id": t_unattr,
            "fork_id": format!("fork-{t_unattr}"),
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })),
        Some(&other_rep_token),
    );
    assert_eq!(other_rep_code, 200, "dedicated reporter must pass unassigned task: {other_rep_body:?}");
    assert_eq!(other_rep_body["task_status"], "verified");

    // (2c) Human console handover to verifying accepts another agent's MCP check.
    let t_console = make_task(json!({"status": "queued"}));
    let (c_run, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_console}/transition"),
        Some(json!({"status": "running", "actor": "human"})),
        None,
    );
    assert_eq!(c_run, 200);
    let (c_ver, _) = set_status(&base, &t_console, "verifying", &[("Sec-Fetch-Site", "same-origin")]);
    assert_eq!(c_ver, 200);
    let (c_get, c_task) = http_json("GET", &format!("{base}/api/tasks/{t_console}"), None, None);
    assert_eq!(c_get, 200);
    assert_ne!(c_task["needs_human_review"], true);
    let bob_next_c = bob.call("next_task", json!({"limit": 50})).unwrap();
    assert!(
        bob_next_c["tasks_to_check"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == t_console),
        "console-handed verifying task must appear in tasks_to_check"
    );
    let bob_pass_c = bob.call("submit_evidence", passing_check(&t_console)).unwrap();
    assert_eq!(bob_pass_c["task_status"], "verified");

    // (2d) Lease-expired task handed to verifying via unauthenticated `pt verify` accepts
    // another agent's check while still blocking the prior claimant.
    let t_lease = make_task(json!({"status": "queued"}));
    ann.call("claim_task", json!({"task_id": t_lease})).unwrap();
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE tasks SET status = 'queued', assignee_id = NULL, lease_until = NULL WHERE task_id = ?1",
            [&t_lease],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_audit (task_id, at, actor, event, detail) VALUES (?1, ?2, 'watchdog', 'lease_expired', '{}')",
            rusqlite::params![&t_lease, db::now_ms()],
        )
        .unwrap();
    }
    let (lv_code, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_lease}/transition"),
        Some(json!({"status": "verifying", "actor": "pt-cli"})),
        None,
    );
    assert_eq!(lv_code, 200);
    let ann_lease_err = ann.call("submit_evidence", passing_check(&t_lease)).unwrap_err();
    assert!(ann_lease_err.contains("You did the work"), "{ann_lease_err}");
    let bob_lease_pass = bob.call("submit_evidence", passing_check(&t_lease)).unwrap();
    assert_eq!(bob_lease_pass["task_status"], "verified");

    // (2e) Console-assigned task handed to verifying via `pt` blocks the assigned computer on MCP
    // while allowing another agent to verify it.
    let comp_assigned = McpAgent::connect(&base, "comp-pt");
    let t_pt_assigned = make_task(json!({"status": "queued"}));
    let (pa_code, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_pt_assigned}/assign"),
        Some(json!({"assignee_id": comp_assigned.host_id, "actor": "human"})),
        None,
    );
    assert_eq!(pa_code, 200);
    let (pv_code, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_pt_assigned}/transition"),
        Some(json!({"status": "verifying", "actor": "pt-cli"})),
        None,
    );
    assert_eq!(pv_code, 200);
    let self_pt_err = comp_assigned
        .call("submit_evidence", passing_check(&t_pt_assigned))
        .unwrap_err();
    assert!(self_pt_err.contains("You did the work"), "{self_pt_err}");
    let bob_pt_pass = bob.call("submit_evidence", passing_check(&t_pt_assigned)).unwrap();
    assert_eq!(bob_pt_pass["task_status"], "verified");

    // (3) Task assigned by a human to computer A is excluded from computer B's next_task and
    // rejected on B's claim_task across queued, dispatched, and running (even without a lease).
    let comp_a = McpAgent::connect(&base, "comp-a");
    let t_assigned_a = make_task(json!({"status": "queued"}));
    let (as_code, as_body) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_assigned_a}/assign"),
        Some(json!({"assignee_id": comp_a.host_id, "actor": "human"})),
        None,
    );
    assert_eq!(as_code, 200, "{as_body:?}");
    for stage in ["queued", "dispatched", "running"] {
        if stage != "queued" {
            let (st_code, st_body) = http_json(
                "POST",
                &format!("{base}/api/tasks/{t_assigned_a}/transition"),
                Some(json!({"status": stage, "actor": "human"})),
                None,
            );
            assert_eq!(st_code, 200, "{st_body:?}");
        }
        let b_next = bob.call("next_task", json!({"limit": 50})).unwrap();
        assert!(
            !b_next["actionable_tasks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["task_id"] == t_assigned_a),
            "task assigned to comp-a ({stage}) must not be recommended to bob"
        );
        let b_claim_err = bob
            .call("claim_task", json!({"task_id": t_assigned_a, "status": "running"}))
            .unwrap_err();
        assert!(
            b_claim_err.contains("assigned to"),
            "bob claim_task on comp-a task ({stage}) must be rejected: {b_claim_err}"
        );
    }
    // Even if comp-a claims the human-assigned task and its lease expires, bob still cannot take it.
    comp_a.call("claim_task", json!({"task_id": t_assigned_a, "status": "running"})).unwrap();
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute("UPDATE tasks SET lease_until = 1 WHERE task_id = ?1", [&t_assigned_a]).unwrap();
    }
    let b_after_exp = bob
        .call("claim_task", json!({"task_id": t_assigned_a, "status": "running"}))
        .unwrap_err();
    assert!(
        b_after_exp.contains("assigned to"),
        "bob claim_task after lease expiry on human-assigned task must be rejected: {b_after_exp}"
    );

    // Also guard tasks created directly with a computer host_id as assignee_id (no lease/claim).
    let (s_bare, _) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "bare-host-a", "display_name": "Bare Host A"})),
        None,
    );
    assert_eq!(s_bare, 201);
    let t_bare = make_task(json!({"status": "running", "assignee_id": comp_a.host_id}));
    let b_next_bare = bob.call("next_task", json!({"limit": 50})).unwrap();
    assert!(
        !b_next_bare["actionable_tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == t_bare),
        "running task assigned to comp_a without lease must not be recommended to bob"
    );
    let b_claim_bare = bob
        .call("claim_task", json!({"task_id": t_bare, "status": "running"}))
        .unwrap_err();
    assert!(
        b_claim_bare.contains("assigned to"),
        "bob claim_task on running task assigned to comp_a must be rejected: {b_claim_bare}"
    );

    // (4) Installed device/member names with `-reporter` suffix match their base computer name
    // in both directions so other agents cannot see or claim those tasks.
    // Case A: device `lap-reporter` registered, task assigned with default `pt` name `lap`.
    let (s_lap_rep, _) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "lap-reporter", "display_name": "Lap Reporter"})),
        None,
    );
    assert_eq!(s_lap_rep, 201);
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
             VALUES ('lap', 'lap-reporter', 'lap', 'Lap', 'coder', '[]', 1, 1, ?1)",
            [db::now_ms()],
        )
        .unwrap();
    }
    let t_lap_base = make_task(json!({"status": "queued", "assignee_id": "lap"}));
    let b_next_lap_base = bob.call("next_task", json!({"limit": 50})).unwrap();
    assert!(
        !b_next_lap_base["actionable_tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == t_lap_base),
        "task assigned to `lap` when `lap-reporter` is registered must not be offered to bob"
    );
    let b_claim_lap_base = bob
        .call("claim_task", json!({"task_id": t_lap_base, "status": "running"}))
        .unwrap_err();
    assert!(
        b_claim_lap_base.contains("assigned to"),
        "bob claim_task on `lap` task must be rejected: {b_claim_lap_base}"
    );

    // Case B: device `desk` registered with installer member `desk-reporter` (role='reporter'),
    // task assigned to `desk-reporter`.
    let (s_desk, _) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "desk", "display_name": "Desk"})),
        None,
    );
    assert_eq!(s_desk, 201);
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
             VALUES ('desk-reporter', 'desk', 'desk-reporter', 'Desk Reporter', 'reporter', '[]', 1, 1, ?1)",
            [db::now_ms()],
        )
        .unwrap();
    }
    let t_desk_rep = make_task(json!({"status": "running", "assignee_id": "desk-reporter"}));
    let b_next_desk = bob.call("next_task", json!({"limit": 50})).unwrap();
    assert!(
        !b_next_desk["actionable_tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["task_id"] == t_desk_rep),
        "task assigned to `desk-reporter` must not be offered to bob"
    );
    let b_claim_desk = bob
        .call("claim_task", json!({"task_id": t_desk_rep, "status": "running"}))
        .unwrap_err();
    assert!(
        b_claim_desk.contains("assigned to"),
        "bob claim_task on `desk-reporter` task must be rejected: {b_claim_desk}"
    );

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn zero_install_evidence_and_unauthenticated_heartbeat_guards() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let make_task = hub_with_docs_area(&base);
    let bob = McpAgent::connect(&base, "bob");

    // Dedicated reporter device `lap-reporter` with broker member `lap`.
    let (s_lap_rep, lap_rep_dev) = http_json(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "lap-reporter", "display_name": "Lap Reporter"})),
        None,
    );
    assert_eq!(s_lap_rep, 201, "{lap_rep_dev:?}");
    let lap_rep_token = lap_rep_dev["token"].as_str().unwrap().to_string();
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
             VALUES ('lap', 'lap-reporter', 'lap', 'Lap', 'coder', '[]', 2, 1, ?1)",
            [db::now_ms()],
        )
        .unwrap();
    }

    let full_pass_body = |tid: &str, fk: &str| {
        json!({
            "task_id": tid,
            "fork_id": fk,
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        })
    };

    // (1) Unauthenticated start/verify followed by a zero-install device key on POST /evidence -> 409.
    // (2) The same task passed by a dedicated reporter on POST /evidence -> 200 verified.
    let t_zi = make_task(json!({"status": "queued"}));
    assert_eq!(
        http_json(
            "POST",
            &format!("{base}/api/tasks/{t_zi}/transition"),
            Some(json!({"status": "running", "actor": "local-runner"})),
            None,
        )
        .0,
        200
    );
    assert_eq!(
        http_json(
            "POST",
            &format!("{base}/api/tasks/{t_zi}/transition"),
            Some(json!({"status": "verifying", "actor": "local-runner"})),
            None,
        )
        .0,
        200
    );
    let (zi_code, zi_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(full_pass_body(&t_zi, &format!("fk-{t_zi}"))),
        Some(&bob.token),
    );
    assert_eq!(
        zi_code, 409,
        "zero-install device key on POST /evidence must be rejected for unattributed verifying: {zi_body:?}"
    );
    let (rep_code, rep_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(full_pass_body(&t_zi, &format!("fk-{t_zi}"))),
        Some(&lap_rep_token),
    );
    assert_eq!(
        rep_code, 200,
        "dedicated reporter must pass unattributed verifying task: {rep_body:?}"
    );
    assert_eq!(rep_body["task_status"], "verified");

    // (3) Unauthenticated MCP heartbeat with fork_id and TEAMD_ACTOR=lap followed by
    // `lap-reporter` cross-model evidence -> 200 verified.
    let t_unauth_hb_rep = make_task(json!({"status": "running"}));
    let (hb_code, hb_resp) = http_json(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "heartbeat",
                "arguments": {
                    "task_id": t_unauth_hb_rep,
                    "host_id": "lap",
                    "fork_id": "fk-lap-unauth-1",
                    "phase": "claimed"
                }
            }
        })),
        None,
    );
    assert_eq!(hb_code, 200, "{hb_resp:?}");
    assert_eq!(hb_resp["result"]["isError"], false, "{hb_resp:?}");
    let (_, after_hb) = http_json("GET", &format!("{base}/api/tasks/{t_unauth_hb_rep}"), None, None);
    assert_eq!(after_hb["fork_id"], "fk-lap-unauth-1");
    assert_eq!(
        http_json(
            "POST",
            &format!("{base}/api/tasks/{t_unauth_hb_rep}/transition"),
            Some(json!({"status": "verifying", "actor": "lap"})),
            None,
        )
        .0,
        200
    );
    let (lap_ev_code, lap_ev_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(full_pass_body(&t_unauth_hb_rep, "fk-lap-unauth-1")),
        Some(&lap_rep_token),
    );
    assert_eq!(
        lap_ev_code, 200,
        "lap-reporter cross-model evidence after unauthenticated heartbeat must succeed: {lap_ev_body:?}"
    );
    assert_eq!(lap_ev_body["task_status"], "verified");

    // (4) Unauthenticated MCP heartbeat followed by MCP agent pass -> rejected.
    let t_unauth_hb_mcp = make_task(json!({"status": "running"}));
    let (hb2_code, hb2_resp) = http_json(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "heartbeat",
                "arguments": {
                    "task_id": t_unauth_hb_mcp,
                    "host_id": "lap",
                    "fork_id": "fk-lap-unauth-2",
                    "phase": "claimed"
                }
            }
        })),
        None,
    );
    assert_eq!(hb2_code, 200, "{hb2_resp:?}");
    assert_eq!(hb2_resp["result"]["isError"], false, "{hb2_resp:?}");
    assert_eq!(
        http_json(
            "POST",
            &format!("{base}/api/tasks/{t_unauth_hb_mcp}/transition"),
            Some(json!({"status": "verifying", "actor": "lap"})),
            None,
        )
        .0,
        200
    );
    let mcp_pass_err = bob.call("submit_evidence", passing_check(&t_unauth_hb_mcp)).unwrap_err();
    assert!(
        mcp_pass_err.contains("human review"),
        "MCP agent pass after unauthenticated heartbeat must be rejected: {mcp_pass_err}"
    );
    let (ev_zi_hb_code, ev_zi_hb_body) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(full_pass_body(&t_unauth_hb_mcp, "fk-lap-unauth-2")),
        Some(&bob.token),
    );
    assert_eq!(
        ev_zi_hb_code, 409,
        "zero-install POST /evidence after unauthenticated heartbeat must return 409: {ev_zi_hb_body:?}"
    );

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn waiting_evidence_409_records_deduplicated_blocker_note() {
    use std::sync::Mutex;

    // Mock broker capturing every proactive push sent via POST /send-message.
    let mock_listener = TcpListener::bind("127.0.0.1:0").expect("bind mock broker");
    let mock_addr = mock_listener.local_addr().unwrap();
    mock_listener.set_nonblocking(true).unwrap();
    let mock_stop = Arc::new(AtomicBool::new(false));
    let mock_stop_bg = mock_stop.clone();
    let sent_pushes: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sent_pushes_bg = sent_pushes.clone();

    let mock_thread = thread::spawn(move || {
        while !mock_stop_bg.load(Ordering::Relaxed) {
            match mock_listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    if let Ok(req) = HttpRequest::parse(&mut stream) {
                        if req.method == "POST" && req.path == "/send-message" {
                            if let Ok(body) = serde_json::from_slice::<Value>(&req.body) {
                                if let Some(text) = body.get("text").and_then(Value::as_str) {
                                    sent_pushes_bg.lock().unwrap().push(text.to_string());
                                }
                            }
                            let _ = HttpResponse::json(200, json!({"ok": true, "id": 1}))
                                .write_to(&mut stream);
                        } else {
                            let _ = HttpResponse::json(404, json!({"error": "not found"}))
                                .write_to(&mut stream);
                        }
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "teamd_waiting_ev_409_test_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir.join("teamd.db"),
        seed: false,
        evidence_dir: dir.join("evidence"),
        broker_url: Some(format!("http://{mock_addr}")),
        watchdog_sec: 0,
        ..ServerConfig::default()
    };
    let handle = TeamServer::bind(config)
        .expect("bind waiting evidence test server")
        .serve_in_background();
    let base = format!("http://{}", handle.addr());
    let make_task = hub_with_docs_area(&base);
    let bob = McpAgent::connect(&base, "bob");

    let task_title = "결제 알림 검증 태스크";
    let task_id = make_task(json!({"status": "queued", "title": task_title}));
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        db::transition_task(&conn, &task_id, "requeued", "teamd", None, None, None).unwrap();
    }

    let payload = |idem_key: Option<&str>| {
        let mut v = json!({
            "task_id": task_id,
            "fork_id": format!("fork-{task_id}"),
            "coder_model": "anthropic/claude-coder",
            "verdict": {
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "google/gemini-verifier",
                "checked_commands": ["cargo test"],
                "artifacts": ["test.log"],
                "merge_danger": {"door": "two-way", "blast_radius": "docs only"},
            }
        });
        if let Some(k) = idem_key {
            v["idempotency_key"] = json!(k);
        }
        v
    };

    let blocker_notes = || -> Vec<Value> {
        let (code, tl) = http_json(
            "GET",
            &format!("{base}/api/tasks/{task_id}/timeline"),
            None,
            None,
        );
        assert_eq!(code, 200, "timeline failed: {tl:?}");
        tl["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["type"] == "blocker")
            .cloned()
            .collect()
    };

    let wait_for_pushes = |expected: usize| {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if sent_pushes.lock().unwrap().len() >= expected {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    };

    // 1st 409 uses a very long key (200 chars, multi-byte UTF-8) to verify safe truncation.
    let long_key = "키".repeat(200);
    let expected_prefix = "키".repeat(24);
    let (c1, b1) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(payload(Some(&long_key))),
        Some(&bob.token),
    );
    assert_eq!(c1, 409, "expected 409: {b1:?}");
    assert!(
        b1["error"].as_str().unwrap_or("").contains("no recorded worker yet"),
        "unexpected error body: {b1:?}"
    );

    // Send 39 more distinct idempotency_keys while the task stays in `requeued` (40 total).
    for i in 2..=40 {
        let key = format!("idem-req-{i}-distinct");
        let (ci, bi) = http_json(
            "POST",
            &format!("{base}/evidence"),
            Some(payload(Some(&key))),
            Some(&bob.token),
        );
        assert_eq!(ci, 409, "expected 409 on request {i}: {bi:?}");
    }
    // Also send a request without an explicit idempotency_key.
    let (c_none, _) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(payload(None)),
        Some(&bob.token),
    );
    assert_eq!(c_none, 409);

    wait_for_pushes(1);
    thread::sleep(Duration::from_millis(80));

    let notes1 = blocker_notes();
    assert_eq!(
        notes1.len(),
        1,
        "40 distinct keys in same status must emit exactly 1 blocker note: {notes1:?}"
    );
    assert_eq!(notes1[0]["author"], "teamd");
    let ref1 = notes1[0]["evidence_ref"].as_str().unwrap_or("");
    assert!(
        ref1.starts_with("evidence-409-status:requeued:seq:"),
        "unexpected evidence_ref: {ref1}"
    );
    let body_text = notes1[0]["body"].as_str().unwrap_or("");
    assert!(body_text.contains(task_title), "missing task title: {body_text}");
    assert!(body_text.contains(&task_id), "missing task id: {body_text}");
    assert!(body_text.contains("requeued"), "missing status: {body_text}");
    assert!(body_text.contains("bob"), "missing reporter: {body_text}");
    assert!(
        body_text.contains(&format!("{expected_prefix}...")),
        "expected truncated key prefix: {body_text}"
    );
    assert!(
        !body_text.contains(&long_key),
        "full 200-char key must not appear: {body_text}"
    );
    assert!(
        body_text.contains("409로 거절"),
        "expected Korean blocker wording: {body_text}"
    );

    let pushes1 = sent_pushes.lock().unwrap().clone();
    assert_eq!(
        pushes1.len(),
        1,
        "40 distinct keys in same status must emit exactly 1 push: {pushes1:?}"
    );
    let push1 = &pushes1[0];
    assert!(push1.contains(task_title), "push missing title: {push1}");
    assert!(push1.contains(&task_id), "push missing task_id: {push1}");
    assert!(push1.contains("증빙 대기 안내"), "push missing Korean header: {push1}");
    assert!(!push1.contains("[선택지]"), "push must not contain [선택지]: {push1}");
    assert!(!push1.contains("위험 감수 승인"), "push must not contain fake choice: {push1}");
    assert!(!push1.contains("수정 후 재검증"), "push must not contain fake choice: {push1}");
    assert!(!push1.contains("작업 보류"), "push must not contain fake choice: {push1}");
    assert!(!push1.contains(&long_key), "push must not contain full long key: {push1}");

    // Transitioning away and back (`requeued` -> `queued` -> `running` -> `requeued`)
    // resets dedup cleanly so a fresh waiting-evidence 409 emits exactly one new alert.
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        db::transition_task(&conn, &task_id, "queued", "teamd", None, None, None).unwrap();
        db::transition_task(&conn, &task_id, "dispatched", "teamd", None, None, None).unwrap();
        db::transition_task(&conn, &task_id, "accepted", "teamd", None, None, None).unwrap();
        db::transition_task(&conn, &task_id, "running", "teamd", None, None, None).unwrap();
        db::transition_task(&conn, &task_id, "requeued", "teamd", None, None, None).unwrap();
    }

    // No-op transition (`requeued` -> `requeued`) will be checked after the fresh alert.
    let (cr1, br1) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(payload(Some("after-transition-1"))),
        Some(&bob.token),
    );
    assert_eq!(cr1, 409, "expected 409 after transition back: {br1:?}");

    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        db::transition_task(&conn, &task_id, "requeued", "teamd", None, None, None).unwrap();
    }
    let (cr2, _) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(payload(Some("after-transition-2"))),
        Some(&bob.token),
    );
    assert_eq!(cr2, 409);

    wait_for_pushes(2);
    thread::sleep(Duration::from_millis(80));

    let notes2 = blocker_notes();
    assert_eq!(
        notes2.len(),
        2,
        "transition round-trip must allow exactly 1 fresh blocker note: {notes2:?}"
    );
    let ref2 = notes2
        .iter()
        .find_map(|n| {
            let r = n["evidence_ref"].as_str()?;
            (r != ref1).then_some(r)
        })
        .expect("second note must have a new transition seq evidence_ref");
    assert!(
        ref2.starts_with("evidence-409-status:requeued:seq:"),
        "unexpected second evidence_ref: {ref2}"
    );
    assert_eq!(
        sent_pushes.lock().unwrap().len(),
        2,
        "transition round-trip must emit exactly 1 fresh push"
    );

    handle.shutdown();
    mock_stop.store(true, Ordering::Relaxed);
    let _ = mock_thread.join();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn waiting_evidence_alert_flattens_separators_and_resolves_unique_fork_id() {
    let separators = [
        '\r', '\n', '\u{000B}', '\u{000C}', '\u{0085}', '\u{2028}', '\u{2029}', '\u{202E}',
    ];

    // 1. Push formatter keeps exactly 3 lines and strips all line/direction separators.
    let push = format_waiting_evidence_push_message(
        "T-1\r\nX",
        "a\r\nb\u{2028}c\u{2029}d\u{0085}e\u{000B}f\u{000C}g\u{202E}h",
        Some("area\n1\u{202E}2"),
        "본문\r\n줄1\u{2028}줄2\u{2029}줄3\u{0085}줄4\u{000B}줄5\u{000C}줄6\u{202E}끝",
    );
    let lines: Vec<&str> = push.lines().collect();
    assert_eq!(lines.len(), 3, "push must stay strictly 3 lines: {lines:?}");
    for line in &lines {
        for ch in separators {
            assert!(
                !line.contains(ch),
                "separator {ch:?} leaked into push line {line:?}"
            );
        }
    }
    assert_eq!(lines[0], "[peers-team · 증빙 대기 안내] a b c d e f g h");
    assert_eq!(lines[1], "태스크: T-1 X · 영역: area 1 2");
    assert_eq!(lines[2], "본문 줄1 줄2 줄3 줄4 줄5 줄6 끝");

    // 2. Separator-only title falls back to flattened task_id.
    let fallback_push = format_waiting_evidence_push_message(
        "T-2",
        "\r\n\u{2028}\u{2029}\u{0085}\u{000B}\u{000C}\u{202E}",
        None,
        "안내",
    );
    assert_eq!(
        fallback_push.lines().next(),
        Some("[peers-team · 증빙 대기 안내] T-2")
    );

    // 3. DB test for fork_id-only resolution, deduplication, ambiguity fail-closed,
    //    and separator flattening inside the recorded blocker note.
    let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "teamd_waiting_ev_fork_test_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("teamd.db");
    let conn = db::connect(&db_path).expect("open db");
    db::init_db(&conn).expect("init db");
    db::create_project(&conn, &json!({"project_id": "shop", "repo": "acme/shop"})).unwrap();
    db::create_area(
        &conn,
        &json!({
            "area_id": "server",
            "project_id": "shop",
            "name": "server",
            "scope_globs": ["crates/**"]
        }),
    )
    .unwrap();
    conn.execute(
        "UPDATE areas SET approved_by = 'human', approved_at = ?1 WHERE area_id = 'server'",
        [db::now_ms()],
    )
    .unwrap();
    let insert_task = |task_id: &str, title: &str, status: &str, fork_id: &str| {
        db::create_task(
            &conn,
            &json!({
                "task_id": task_id,
                "project_id": "shop",
                "area_id": "server",
                "title": title,
                "status": status
            }),
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET fork_id = ?1, status = ?2 WHERE task_id = ?3",
            rusqlite::params![fork_id, status, task_id],
        )
        .unwrap();
    };

    insert_task(
        "T-FORK-UNIQ",
        "알림\r\n제목\u{2028}테스트\u{2029}A\u{0085}B\u{000B}C\u{000C}D\u{202E}E",
        "requeued",
        "fk-unique-122f",
    );
    let dirty_key = "k1\r\nk2\u{2028}k3\u{2029}k4\u{0085}k5\u{000B}k6\u{000C}k7\u{202E}k8-extra-tail";
    let body_top_fork = json!({
        "fork_id": "fk-unique-122f",
        "idempotency_key": dirty_key,
        "verdict": {
            "target_head": "abcdef1234567890",
            "decision": "pass"
        }
    });
    let alert = record_waiting_evidence_alert(&conn, &body_top_fork, "bob\nworker\u{202E}")
        .expect("unique fork_id without task_id must emit alert");
    assert_eq!(alert.task_id, "T-FORK-UNIQ");
    for ch in separators {
        assert!(
            !alert.task_title.contains(ch),
            "separator {ch:?} leaked into alert.task_title: {:?}",
            alert.task_title
        );
        assert!(
            !alert.note.contains(ch),
            "separator {ch:?} leaked into alert.note: {:?}",
            alert.note
        );
    }
    assert!(alert.note.contains("알림 제목 테스트 A B C D E"));
    assert!(alert.note.contains("bob worker"));
    assert!(alert.note.contains("k1 k2 k3 k4 k5 k6 k7 k8-..."));

    // Subsequent fork_id-only call (via verdict.fork_id) in the same status stay deduplicates.
    let body_verdict_fork = json!({
        "verdict": {
            "fork_id": "fk-unique-122f",
            "target_head": "abcdef1234567890",
            "decision": "pass"
        },
        "idempotency_key": "second-distinct-key"
    });
    assert!(
        record_waiting_evidence_alert(&conn, &body_verdict_fork, "bob").is_none(),
        "repeated fork_id-only 409 in same status stay must deduplicate"
    );

    // Ambiguous fork_id (2 tasks share the same fork_id) must fail closed (None).
    insert_task("T-FORK-DUP-1", "dup1", "requeued", "fk-dup-122f");
    insert_task("T-FORK-DUP-2", "dup2", "requeued", "fk-dup-122f");
    let body_dup = json!({
        "fork_id": "fk-dup-122f",
        "idempotency_key": "dup-key"
    });
    assert!(
        record_waiting_evidence_alert(&conn, &body_dup, "bob").is_none(),
        "ambiguous fork_id must not emit an alert"
    );

    // Unknown fork_id must also return None.
    let body_missing = json!({
        "fork_id": "fk-does-not-exist",
        "idempotency_key": "missing-key"
    });
    assert!(record_waiting_evidence_alert(&conn, &body_missing, "bob").is_none());

    // verdict.fork_id takes precedence over top-level fork_id.
    insert_task("T-FORK-VERDICT", "verdict task", "requeued", "fk-verdict-only");
    let body_precedence = json!({
        "fork_id": "fk-does-not-exist",
        "verdict": { "fork_id": "fk-verdict-only" },
        "idempotency_key": "prec-key"
    });
    let prec_alert = record_waiting_evidence_alert(&conn, &body_precedence, "alice")
        .expect("verdict.fork_id should take precedence over top-level fork_id");
    assert_eq!(prec_alert.task_id, "T-FORK-VERDICT");

    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn console_html_security_headers_and_csp_compatibility() {
    use std::collections::BTreeMap;

    fn parse_csp(header: &str) -> BTreeMap<String, Vec<String>> {
        let mut map = BTreeMap::new();
        for part in header.split(';') {
            let mut tokens = part.split_whitespace();
            if let Some(name) = tokens.next() {
                map.insert(
                    name.to_ascii_lowercase(),
                    tokens.map(ToOwned::to_owned).collect(),
                );
            }
        }
        map
    }

    fn directive_tokens<'a>(
        csp: &'a BTreeMap<String, Vec<String>>,
        name: &str,
    ) -> &'a [String] {
        csp.get(name)
            .or_else(|| csp.get("default-src"))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn allows_value(
        csp: &BTreeMap<String, Vec<String>>,
        directive: &str,
        value: &str,
    ) -> bool {
        let v = value.trim();
        if v.is_empty() || v.starts_with('#') || v.starts_with("${") {
            return true;
        }
        let tokens = directive_tokens(csp, directive);
        let lower = v.to_ascii_lowercase();
        if lower.starts_with("data:") {
            return tokens.iter().any(|t| t == "data:");
        }
        if lower.starts_with("blob:") {
            return tokens.iter().any(|t| t == "blob:");
        }
        if let Some(origin) = extract_origin(v) {
            return tokens.iter().any(|t| t == &origin);
        }
        // Relative URL is same-origin.
        tokens.iter().any(|t| t == "'self'")
    }

    fn extract_origin(raw: &str) -> Option<String> {
        let s = raw.trim();
        let (scheme, rest) = if let Some(r) = s.strip_prefix("https://") {
            ("https://", r)
        } else if let Some(r) = s.strip_prefix("http://") {
            ("http://", r)
        } else if let Some(r) = s.strip_prefix("//") {
            ("https://", r)
        } else {
            return None;
        };
        let host_end = rest.find(&['/', '?', '#'][..]).unwrap_or(rest.len());
        let host = &rest[..host_end];
        if host.is_empty() || host.contains('{') {
            return None;
        }
        Some(format!("{scheme}{host}"))
    }

    fn extract_attr(tag: &str, attr: &str) -> Option<String> {
        let lower = tag.to_ascii_lowercase();
        let bytes = tag.as_bytes();
        let attr_bytes = attr.as_bytes();
        let mut i = 0;
        while i + attr_bytes.len() < lower.len() {
            let prev_ok = i == 0 || lower.as_bytes()[i - 1].is_ascii_whitespace();
            if prev_ok && lower[i..].starts_with(attr) {
                let mut j = i + attr_bytes.len();
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'=' {
                    j += 1;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                        let q = bytes[j];
                        j += 1;
                        let start = j;
                        while j < bytes.len() && bytes[j] != q {
                            j += 1;
                        }
                        return Some(tag[start..j].to_string());
                    }
                }
            }
            i += 1;
        }
        None
    }

    fn collect_tags(html: &str, tag_name: &str) -> Vec<String> {
        let lower = html.to_ascii_lowercase();
        let needle = format!("<{tag_name}");
        let mut out = Vec::new();
        let mut pos = 0;
        while let Some(rel) = lower[pos..].find(&needle) {
            let start = pos + rel;
            let after = start + needle.len();
            let boundary_ok = lower
                .as_bytes()
                .get(after)
                .map(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
                .unwrap_or(false);
            if boundary_ok {
                if let Some(end_rel) = html[start..].find('>') {
                    let end = start + end_rel + 1;
                    out.push(html[start..end].to_string());
                    pos = end;
                    continue;
                }
            }
            pos = after;
        }
        out
    }

    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());

    let mut observed_csp = String::new();
    for path in ["/", "/team.html", "/web/team.html"] {
        let resp = ureq::get(&format!("{base}{path}"))
            .call()
            .expect("GET console html");
        assert_eq!(resp.status(), 200, "path={path}");
        assert_eq!(resp.header("X-Frame-Options"), Some("DENY"), "path={path}");
        assert_eq!(
            resp.header("X-Content-Type-Options"),
            Some("nosniff"),
            "path={path}"
        );
        assert_eq!(
            resp.header("Referrer-Policy"),
            Some("no-referrer"),
            "path={path}"
        );
        let csp_raw = resp
            .header("Content-Security-Policy")
            .unwrap_or_else(|| panic!("missing Content-Security-Policy on {path}"))
            .to_string();
        assert_eq!(csp_raw, routes_get::CONSOLE_CSP, "path={path}");
        let csp = parse_csp(&csp_raw);
        assert!(
            csp.get("default-src")
                .is_some_and(|v| v.iter().any(|t| t == "'self'")),
            "default-src must include 'self': {csp_raw}"
        );
        assert_eq!(
            csp.get("frame-ancestors").map(Vec::as_slice),
            Some(&["'none'".to_string()][..]),
            "frame-ancestors must be 'none': {csp_raw}"
        );
        assert_eq!(
            csp.get("object-src").map(Vec::as_slice),
            Some(&["'none'".to_string()][..]),
            "object-src must be 'none': {csp_raw}"
        );
        assert_eq!(
            csp.get("base-uri").map(Vec::as_slice),
            Some(&["'self'".to_string()][..]),
            "base-uri must be 'self': {csp_raw}"
        );
        assert_eq!(
            csp.get("form-action").map(Vec::as_slice),
            Some(&["'self'".to_string()][..]),
            "form-action must be 'self': {csp_raw}"
        );
        observed_csp = csp_raw;
    }

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);

    let csp = parse_csp(&observed_csp);
    let html = EMBEDDED_TEAM_HTML;

    // Inline <script> and external <script src=...>
    let scripts = collect_tags(html, "script");
    assert!(!scripts.is_empty(), "expected inline <script> in team.html");
    for tag in scripts {
        if let Some(src) = extract_attr(&tag, "src") {
            assert!(
                allows_value(&csp, "script-src", &src),
                "script src incompatible with CSP: {src} ({observed_csp})"
            );
        } else {
            assert!(
                directive_tokens(&csp, "script-src")
                    .iter()
                    .any(|t| t == "'unsafe-inline'"),
                "inline <script> requires 'unsafe-inline' in script-src: {observed_csp}"
            );
        }
    }

    // Inline <style>
    let styles = collect_tags(html, "style");
    if !styles.is_empty() {
        assert!(
            directive_tokens(&csp, "style-src")
                .iter()
                .any(|t| t == "'unsafe-inline'"),
            "inline <style> requires 'unsafe-inline' in style-src: {observed_csp}"
        );
    }

    // <link> tags (icons, manifest, stylesheets)
    for tag in collect_tags(html, "link") {
        let rel = extract_attr(&tag, "rel")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let Some(href) = extract_attr(&tag, "href") else {
            continue;
        };
        let directive = if rel.contains("manifest") {
            "manifest-src"
        } else if rel.contains("icon") {
            "img-src"
        } else if rel.contains("stylesheet") {
            "style-src"
        } else {
            "default-src"
        };
        assert!(
            allows_value(&csp, directive, &href),
            "link rel={rel:?} href incompatible with {directive}: {href:.80} ({observed_csp})"
        );
    }

    // Embedded media, frame, and object tags
    for (tag_name, attr, directive) in [
        ("img", "src", "img-src"),
        ("iframe", "src", "frame-src"),
        ("object", "data", "object-src"),
        ("embed", "src", "object-src"),
        ("source", "src", "media-src"),
        ("audio", "src", "media-src"),
        ("video", "src", "media-src"),
    ] {
        for tag in collect_tags(html, tag_name) {
            if let Some(val) = extract_attr(&tag, attr) {
                assert!(
                    allows_value(&csp, directive, &val),
                    "<{tag_name} {attr}=...> incompatible with {directive}: {val:.80}"
                );
            }
        }
    }

    // Inspect CSS <style> block for @import, @font-face, and url(...) resources.
    let lower_html = html.to_ascii_lowercase();
    if let (Some(style_open), Some(style_close)) = (
        lower_html.find("<style>"),
        lower_html.find("</style>"),
    ) {
        let css = &html[style_open + "<style>".len()..style_close];
        let css_lower = css.to_ascii_lowercase();
        assert!(
            !css_lower.contains("@import"),
            "unexpected CSS @import in team.html; verify style-src compatibility"
        );
        assert!(
            !css_lower.contains("@font-face"),
            "unexpected CSS @font-face in team.html; verify font-src compatibility"
        );
        let mut pos = 0;
        while let Some(rel) = css_lower[pos..].find("url(") {
            let start = pos + rel + 4;
            if let Some(end_rel) = css[start..].find(')') {
                let target = css[start..start + end_rel]
                    .trim()
                    .trim_matches(&['"', '\''][..]);
                assert!(
                    allows_value(&csp, "img-src", target),
                    "CSS url(...) incompatible with img-src: {target:.80} ({observed_csp})"
                );
                pos = start + end_rel + 1;
            } else {
                break;
            }
        }
    }

    // All EventSource and fetch calls must stay same-origin (via ${API_BASE}).
    for call_prefix in ["new EventSource(", "fetch("] {
        let mut pos = 0;
        while let Some(rel) = html[pos..].find(call_prefix) {
            let start = pos + rel + call_prefix.len();
            let snippet = html[start..html.len().min(start + 80)].trim_start();
            assert!(
                snippet.starts_with("`${API_BASE}"),
                "unexpected non-API_BASE {call_prefix} target: {snippet}"
            );
            pos = start;
        }
    }
}

fn start_test_server_with_limits(
    max_connections: usize,
    max_conns_per_ip: usize,
    trust_proxy_headers: bool,
) -> (ServerHandle, PathBuf) {
    let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "teamd_conn_limit_test_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir.join("teamd.db"),
        seed: false,
        evidence_dir: dir.join("evidence"),
        watchdog_sec: 0,
        github_sync_sec: 0,
        sse_keepalive_sec: 2,
        max_connections,
        max_conns_per_ip,
        trust_proxy_headers,
        ..ServerConfig::default()
    };
    let server = TeamServer::bind(config).expect("bind conn-limit test server");
    (server.serve_in_background(), dir)
}

fn send_raw_http_with_timeout(addr: SocketAddr, raw: &str, timeout: Duration) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream.set_read_timeout(Some(timeout)).unwrap();
    stream.set_write_timeout(Some(timeout)).unwrap();
    stream.write_all(raw.as_bytes()).expect("write request");
    stream.flush().unwrap();
    let mut buf = Vec::new();
    let _ = std::io::Read::read_to_end(&mut stream, &mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

#[test]
fn connection_limiter_tracks_reserve_and_prunes_idle_ips() {
    assert_eq!(compute_max_header_wait(256), 224);
    assert_eq!(compute_max_header_wait(16), 12);
    assert_eq!(compute_max_header_wait(4), 3);
    assert_eq!(compute_max_header_wait(1), 1);

    let limiter = Arc::new(ConnectionLimiter::new(4, 2, 2));
    let mut p1 = limiter.try_acquire("10.0.0.1", true).unwrap();
    let p2 = limiter.try_acquire("10.0.0.1", true).unwrap();
    // Third permit from the same IP is still acquired provisionally so an authenticated
    // request can promote into the per-actor bucket; unauthenticated claim fails.
    let mut p3 = limiter.try_acquire("10.0.0.1", true).unwrap();
    assert!(!p3.claim_or_swap_ip("10.0.0.1"));
    assert!(p1.holds_header_slot());
    assert!(p2.holds_header_slot());
    assert!(p3.holds_header_slot());

    // Promoting p1 releases its per-IP slot and tracks it under the actor bucket.
    assert!(p1.promote_to_actor("session:password:admin"));
    assert!(p3.claim_or_swap_ip("10.0.0.1"));

    // Fourth slot uses the reserve lane (header_wait capped at 3 for max_connections=4).
    let p4 = limiter.try_acquire("10.0.0.3", true).unwrap();
    assert!(!p4.holds_header_slot());
    assert_eq!(
        limiter.try_acquire("10.0.0.4", true).err(),
        Some(ConnRejectReason::GlobalLimit)
    );

    p1.release_header_slot();
    assert_eq!(limiter.snapshot(), (4, 2, 2, 1));
    drop((p1, p2, p3, p4));
    assert_eq!(limiter.snapshot(), (0, 0, 0, 0));
}

fn measure_trickling_header_timeout(addr: SocketAddr, interval: Duration, chunks: usize) -> (String, Duration) {
    let mut writer = TcpStream::connect(addr).expect("connect");
    writer
        .set_read_timeout(Some(interval * (chunks as u32 + 2) + Duration::from_secs(5)))
        .unwrap();
    writer
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    writer
        .write_all(b"GET /api/projects HTTP/1.1\r\nHost: localhost\r\n")
        .unwrap();
    writer.flush().unwrap();

    let mut reader = writer.try_clone().expect("clone stream");
    let start = Instant::now();
    let done = Arc::new(AtomicBool::new(false));
    let done_bg = Arc::clone(&done);
    let trickle_handle = thread::spawn(move || {
        for i in 0..chunks {
            thread::sleep(interval);
            if done_bg.load(Ordering::SeqCst) {
                break;
            }
            if writer
                .write_all(format!("X-Trickle-{i}: v\r\n").as_bytes())
                .is_err()
                || writer.flush().is_err()
            {
                break;
            }
        }
    });

    let mut buf = Vec::new();
    let _ = std::io::Read::read_to_end(&mut reader, &mut buf);
    let elapsed = start.elapsed();
    done.store(true, Ordering::SeqCst);
    let _ = trickle_handle.join();
    (String::from_utf8_lossy(&buf).into_owned(), elapsed)
}

#[test]
fn server_closes_trickling_incomplete_headers_at_default_10s_deadline() {
    let (handle, dir) = start_test_server(false);
    let addr = handle.addr();

    let (resp, elapsed) = measure_trickling_header_timeout(addr, Duration::from_secs(2), 8);

    assert!(
        resp.starts_with("HTTP/1.1 408 Request Timeout\r\n"),
        "expected 408 timeout response, got: {resp:?}"
    );
    assert!(
        elapsed >= Duration::from_secs(9) && elapsed < Duration::from_secs(12),
        "expected connection close near 10s deadline, got {elapsed:?}"
    );

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn server_closes_trickling_incomplete_headers_at_custom_3s_deadline() {
    let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "teamd_hdr_timeout_3s_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir.join("teamd.db"),
        seed: false,
        evidence_dir: dir.join("evidence"),
        watchdog_sec: 0,
        github_sync_sec: 0,
        sse_keepalive_sec: 2,
        header_read_timeout_sec: 3,
        ..ServerConfig::default()
    };
    let handle = TeamServer::bind(config)
        .expect("bind custom header timeout server")
        .serve_in_background();

    let (resp, elapsed) = measure_trickling_header_timeout(handle.addr(), Duration::from_millis(800), 10);

    assert!(
        resp.starts_with("HTTP/1.1 408 Request Timeout\r\n"),
        "expected 408 timeout response, got: {resp:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(2500) && elapsed < Duration::from_secs(5),
        "expected connection close near 3s deadline, got {elapsed:?}"
    );

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn global_and_per_ip_limits_reject_cleanly_and_recover() {
    // Global limit check.
    let (handle, dir) = start_test_server_with_limits(4, 4, false);
    let addr = handle.addr();
    let mut held = Vec::new();
    for _ in 0..4 {
        let mut s = TcpStream::connect(addr).expect("connect");
        s.write_all(b"GET /api/projects HTTP/1.1\r\n").unwrap();
        s.flush().unwrap();
        held.push(s);
    }
    thread::sleep(Duration::from_millis(50));

    let start = Instant::now();
    let resp = send_raw_http_with_timeout(
        addr,
        "GET /api/projects HTTP/1.1\r\nHost: localhost\r\n\r\n",
        Duration::from_secs(2),
    );
    assert!(
        resp.starts_with("HTTP/1.1 503 Service Unavailable\r\n")
            && resp.contains("Retry-After: 1\r\n"),
        "expected 503 with Retry-After at global cap, got: {resp:?}"
    );
    assert!(start.elapsed() < Duration::from_secs(1));

    // Closing one held connection frees a slot immediately.
    held.pop();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut ok = false;
    while Instant::now() < deadline {
        let r = send_raw_http_with_timeout(
            addr,
            "GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n",
            Duration::from_secs(1),
        );
        if r.starts_with("HTTP/1.1 200 OK\r\n") {
            ok = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(ok, "expected /health to recover after freeing a connection slot");
    drop(held);
    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);

    // Per-IP limit check.
    let (handle, dir) = start_test_server_with_limits(16, 3, false);
    let addr = handle.addr();
    let mut held = Vec::new();
    for _ in 0..3 {
        let mut s = TcpStream::connect(addr).expect("connect");
        s.write_all(b"GET /api/projects HTTP/1.1\r\n").unwrap();
        s.flush().unwrap();
        held.push(s);
    }
    thread::sleep(Duration::from_millis(50));

    let resp = send_raw_http_with_timeout(
        addr,
        "GET /api/projects HTTP/1.1\r\nHost: localhost\r\n\r\n",
        Duration::from_secs(2),
    );
    assert!(
        resp.starts_with("HTTP/1.1 503 Service Unavailable\r\n")
            && resp.contains("Retry-After: 1\r\n"),
        "expected 503 with Retry-After at per-IP cap, got: {resp:?}"
    );

    drop(held);
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut ok = false;
    while Instant::now() < deadline {
        let r = send_raw_http_with_timeout(
            addr,
            "GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n",
            Duration::from_secs(1),
        );
        if r.starts_with("HTTP/1.1 200 OK\r\n") {
            ok = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(ok, "expected /health to recover after releasing per-IP connections");
    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn health_responds_fast_when_header_wait_pool_is_saturated() {
    // max_connections=16 -> compute_max_header_wait(16) == 12 (4 reserve slots).
    let (handle, dir) = start_test_server_with_limits(16, 16, false);
    let addr = handle.addr();

    let mut held = Vec::new();
    for _ in 0..12 {
        let mut s = TcpStream::connect(addr).expect("connect");
        s.write_all(b"GET /api/projects HTTP/1.1\r\n").unwrap();
        s.flush().unwrap();
        held.push(s);
    }
    // Wait briefly so all 12 connections are registered in the server.
    thread::sleep(Duration::from_millis(80));

    let start = Instant::now();
    let health = send_raw_http_with_timeout(
        addr,
        "GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n",
        Duration::from_secs(2),
    );
    let elapsed = start.elapsed();
    assert!(
        health.starts_with("HTTP/1.1 200 OK\r\n") && health.contains("\"ok\":true"),
        "expected /health 200 OK while header-wait pool is full, got: {health:?}"
    );
    assert!(
        elapsed < Duration::from_secs(1),
        "expected /health in <1s, took {elapsed:?}"
    );

    // An incomplete connection arriving in the reserve lane times out quickly (~250ms).
    let reserve_start = Instant::now();
    let reserve_resp = send_raw_http_with_timeout(
        addr,
        "GET /api/projects HTTP/1.1\r\n",
        Duration::from_secs(2),
    );
    assert!(
        reserve_resp.starts_with("HTTP/1.1 408 Request Timeout\r\n"),
        "expected reserve-lane incomplete request to get 408, got: {reserve_resp:?}"
    );
    assert!(
        reserve_start.elapsed() < Duration::from_secs(1),
        "expected reserve-lane timeout <1s, took {:?}",
        reserve_start.elapsed()
    );

    drop(held);
    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn trusted_proxy_counts_per_forwarded_client_ip_and_allows_shared_traffic() {
    let (handle, dir) = start_test_server_with_limits(32, 2, true);
    let addr = handle.addr();

    // Two concurrent SSE streams from the same forwarded client IP fill its cap of 2.
    let mut sse_held = Vec::new();
    for _ in 0..2 {
        let mut s = TcpStream::connect(addr).expect("connect SSE");
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        s.write_all(
            b"GET /api/team/stream HTTP/1.1\r\n\
              Host: localhost\r\n\
              X-Forwarded-For: 10.0.0.9, 198.51.100.1\r\n\r\n",
        )
        .unwrap();
        s.flush().unwrap();
        // Wait until SSE headers are sent so the deferred per-IP slot is claimed.
        let mut first_line = String::new();
        let mut reader = BufReader::new(s.try_clone().unwrap());
        reader.read_line(&mut first_line).unwrap();
        assert!(
            first_line.starts_with("HTTP/1.1 200 OK"),
            "unexpected SSE response: {first_line:?}"
        );
        sse_held.push(s);
    }

    // A 3rd non-health request from the same forwarded IP is rejected with 503.
    let blocked = send_raw_http_with_timeout(
        addr,
        "GET /api/projects HTTP/1.1\r\n\
         Host: localhost\r\n\
         X-Forwarded-For: 198.51.100.1\r\n\r\n",
        Duration::from_secs(2),
    );
    assert!(
        blocked.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
        "expected 503 for third concurrent request from same forwarded IP, got: {blocked:?}"
    );

    // /health from that same forwarded IP still succeeds via the fast-path.
    let health = send_raw_http_with_timeout(
        addr,
        "GET /health HTTP/1.1\r\n\
         Host: localhost\r\n\
         X-Forwarded-For: 198.51.100.1\r\n\r\n",
        Duration::from_secs(2),
    );
    assert!(
        health.starts_with("HTTP/1.1 200 OK\r\n"),
        "expected /health fast-path 200 OK, got: {health:?}"
    );

    // Distinct forwarded client IPs arriving from the same loopback proxy stay allowed.
    for client_ip in ["198.51.100.2", "198.51.100.3", "198.51.100.4"] {
        let resp = send_raw_http_with_timeout(
            addr,
            &format!(
                "GET /api/projects HTTP/1.1\r\n\
                 Host: localhost\r\n\
                 X-Forwarded-For: {client_ip}\r\n\r\n"
            ),
            Duration::from_secs(2),
        );
        assert!(
            resp.starts_with("HTTP/1.1 200 OK\r\n"),
            "expected normal proxy-shared request for {client_ip} to succeed, got: {resp:?}"
        );
    }

    drop(sse_held);
    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn authenticated_sse_streams_exceed_per_ip_cap_while_normal_and_heartbeat_succeed() {
    let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "teamd_auth_sse_cap_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let auth = AuthConfig {
        mode: AuthMode::Password,
        admin_password_hash: Some(crate::auth::hash_password_with_iterations("pw-test", 1_000)),
        ..AuthConfig::default()
    };
    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir.join("teamd.db"),
        seed: false,
        evidence_dir: dir.join("evidence"),
        watchdog_sec: 0,
        github_sync_sec: 0,
        sse_keepalive_sec: 2,
        auth,
        ..ServerConfig::default()
    };
    let handle = TeamServer::bind(config)
        .expect("bind auth sse test server")
        .serve_in_background();
    let addr = handle.addr();
    let base = format!("http://{addr}");

    // Login as console owner and register a device token.
    let (s, set_cookie, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "pw-test"})),
        &[],
    );
    assert_eq!(s, 200);
    let cookie = set_cookie
        .expect("session cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let (s, _, dev) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices"),
        Some(json!({"host_id": "sse-dev", "display_name": "SSE Dev"})),
        &[("Cookie", &cookie)],
    );
    assert_eq!(s, 201);
    let dev_token = dev["token"].as_str().unwrap().to_string();

    // Open 100 authenticated SSE streams from the same peer IP (exceeds default per-IP cap of 64).
    let mut sse_streams = Vec::with_capacity(100);
    for idx in 0..100 {
        let mut s = TcpStream::connect(addr).expect("connect SSE");
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        s.write_all(
            format!(
                "GET /api/team/stream HTTP/1.1\r\n\
                 Host: localhost\r\n\
                 Cookie: {cookie}\r\n\r\n"
            )
            .as_bytes(),
        )
        .unwrap();
        s.flush().unwrap();
        let mut first_line = String::new();
        let mut reader = BufReader::new(s.try_clone().unwrap());
        reader.read_line(&mut first_line).unwrap();
        assert!(
            first_line.starts_with("HTTP/1.1 200 OK"),
            "SSE #{idx} expected 200 OK, got: {first_line:?}"
        );
        sse_streams.push(s);
    }

    // Normal authenticated request and device heartbeat still return 200 from the same peer IP.
    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cookie", &cookie)],
    );
    assert_eq!(s, 200, "expected authenticated GET /api/projects to return 200");

    let (s, _, _) = http_json_with_headers(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"host_id": "sse-dev"})),
        &[("Authorization", &format!("Bearer {dev_token}"))],
    );
    assert_eq!(s, 200, "expected device heartbeat to return 200");

    drop(sse_streams);
    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unauthenticated_per_ip_cap_leaves_authenticated_requests_unaffected() {
    let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "teamd_unauth_ip_cap_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let auth = AuthConfig {
        mode: AuthMode::Password,
        admin_password_hash: Some(crate::auth::hash_password_with_iterations("pw-test", 1_000)),
        ..AuthConfig::default()
    };
    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path: dir.join("teamd.db"),
        seed: false,
        evidence_dir: dir.join("evidence"),
        watchdog_sec: 0,
        github_sync_sec: 0,
        sse_keepalive_sec: 2,
        header_read_timeout_sec: 15,
        auth,
        ..ServerConfig::default()
    };
    let handle = TeamServer::bind(config)
        .expect("bind unauth ip cap server")
        .serve_in_background();
    let addr = handle.addr();
    let base = format!("http://{addr}");

    let (s, set_cookie, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "pw-test"})),
        &[],
    );
    assert_eq!(s, 200);
    let cookie = set_cookie
        .expect("session cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // Hold 64 unauthenticated connections (default max_conns_per_ip) from 127.0.0.1.
    let mut held_unauth = Vec::with_capacity(DEFAULT_MAX_CONNS_PER_IP);
    for _ in 0..DEFAULT_MAX_CONNS_PER_IP {
        let mut s = TcpStream::connect(addr).expect("connect unauth");
        s.write_all(b"GET /api/auth/me HTTP/1.1\r\n").unwrap();
        s.flush().unwrap();
        held_unauth.push(s);
    }
    thread::sleep(Duration::from_millis(80));

    // A 65th unauthenticated request from the same peer IP receives 503.
    let unauth_resp = send_raw_http_with_timeout(
        addr,
        "GET /api/auth/me HTTP/1.1\r\nHost: localhost\r\n\r\n",
        Duration::from_secs(2),
    );
    assert!(
        unauth_resp.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
        "expected 503 for 65th unauthenticated connection, got: {unauth_resp:?}"
    );

    // Authenticated requests from the same peer IP still return 200.
    let (s, _, _) = http_json_with_headers(
        "GET",
        &format!("{base}/api/projects"),
        None,
        &[("Cookie", &cookie)],
    );
    assert_eq!(s, 200, "expected authenticated request to succeed while unauth IP cap is full");

    drop(held_unauth);
    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn payload_size_limits_reject_oversized_description_comment_and_evidence() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // Exact task description limit (64 KiB) succeeds; +1 byte returns 413.
    let desc_ok = "a".repeat(MAX_TASK_DESCRIPTION_BYTES);
    let desc_over = "a".repeat(MAX_TASK_DESCRIPTION_BYTES + 1);
    let (s, created) = http_json(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({
            "project_id": "peers-bridge",
            "area_id": "web",
            "title": "size limit task",
            "description": desc_ok,
        })),
        None,
    );
    assert_eq!(s, 201, "{created:?}");
    let task_id = created["task_id"].as_str().unwrap().to_string();

    let (s, err) = http_json(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({
            "project_id": "peers-bridge",
            "area_id": "web",
            "title": "too large desc",
            "description": desc_over,
        })),
        None,
    );
    assert_eq!(s, 413, "{err:?}");
    assert_eq!(err["code"], "payload_too_large");

    let (s, err) = http_json(
        "PATCH",
        &format!("{base}/api/tasks/{task_id}"),
        Some(json!({ "description": desc_over })),
        None,
    );
    assert_eq!(s, 413, "{err:?}");
    assert_eq!(err["code"], "payload_too_large");

    // Exact comment body limit (16 KiB) succeeds; +1 byte returns 413.
    let comment_ok = "c".repeat(MAX_COMMENT_BODY_BYTES);
    let comment_over = "c".repeat(MAX_COMMENT_BODY_BYTES + 1);
    let (s, ok_cmt) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/comments"),
        Some(json!({ "author": "human", "body": comment_ok })),
        None,
    );
    assert_eq!(s, 201, "{ok_cmt:?}");

    let (s, err) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/comments"),
        Some(json!({ "author": "human", "body": comment_over })),
        None,
    );
    assert_eq!(s, 413, "{err:?}");
    assert_eq!(err["code"], "payload_too_large");

    let (s, th) = http_json(
        "POST",
        &format!("{base}/api/threads"),
        Some(json!({
            "project_id": "peers-bridge",
            "title": "comment size thread",
            "body": "ok",
        })),
        None,
    );
    assert_eq!(s, 201, "{th:?}");
    let thread_id = th["thread_id"].as_str().unwrap().to_string();
    let (s, err) = http_json(
        "POST",
        &format!("{base}/api/threads/{thread_id}/comments"),
        Some(json!({ "author": "human", "body": comment_over })),
        None,
    );
    assert_eq!(s, 413, "{err:?}");
    assert_eq!(err["code"], "payload_too_large");

    // Oversized POST /evidence (> 256 KiB) returns 413.
    let big_evidence = "e".repeat(MAX_EVIDENCE_PAYLOAD_BYTES + 10);
    let (s, err) = http_json(
        "POST",
        &format!("{base}/evidence"),
        Some(json!({ "task_id": task_id, "notes": big_evidence })),
        None,
    );
    assert_eq!(s, 413, "{err:?}");
    assert_eq!(err["code"], "payload_too_large");

    // MCP create_task, update_task, log_task_entry, submit_evidence reject oversized inputs.
    let call_mcp = |id: u64, name: &str, args: Value| {
        http_json(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": args }
            })),
            None,
        )
    };
    let (s, r) = call_mcp(
        1,
        "create_task",
        json!({
            "project_id": "peers-bridge",
            "title": "mcp big desc",
            "description": desc_over,
        }),
    );
    assert_eq!(s, 200);
    assert_eq!(r["result"]["isError"], true, "{r:?}");

    let (s, r) = call_mcp(
        2,
        "update_task",
        json!({ "task_id": task_id, "description": desc_over }),
    );
    assert_eq!(s, 200);
    assert_eq!(r["result"]["isError"], true, "{r:?}");

    let (s, r) = call_mcp(
        3,
        "log_task_entry",
        json!({ "task_id": task_id, "body": comment_over }),
    );
    assert_eq!(s, 200);
    assert_eq!(r["result"]["isError"], true, "{r:?}");

    let (s, r) = call_mcp(
        4,
        "submit_evidence",
        json!({ "task_id": task_id, "notes": big_evidence }),
    );
    assert_eq!(s, 200);
    assert_eq!(r["result"]["isError"], true, "{r:?}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn forwarding_headers_ignored_from_untrusted_peer_and_when_disabled() {
    for (trust_flag, trusted_list) in [
        (false, Vec::<String>::new()),
        (true, vec!["192.0.2.10".to_string()]),
    ] {
        let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "teamd_untrusted_proxy_{}_{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = ServerConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            db_path: dir.join("teamd.db"),
            seed: false,
            evidence_dir: dir.join("evidence"),
            watchdog_sec: 0,
            github_sync_sec: 0,
            sse_keepalive_sec: 2,
            max_connections: 16,
            max_conns_per_ip: 2,
            trust_proxy_headers: trust_flag,
            trusted_proxy_ips: trusted_list,
            ..ServerConfig::default()
        };
        let handle = TeamServer::bind(config)
            .expect("bind untrusted proxy test server")
            .serve_in_background();
        let addr = handle.addr();

        // Two unauthenticated SSE streams carrying distinct forwarding headers must
        // still count against the direct peer IP (127.0.0.1).
        let mut held = Vec::new();
        for ip in ["198.51.100.1", "198.51.100.2"] {
            let mut s = TcpStream::connect(addr).expect("connect SSE");
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.write_all(
                format!(
                    "GET /api/team/stream HTTP/1.1\r\n\
                     Host: localhost\r\n\
                     X-Forwarded-For: {ip}\r\n\
                     CF-Connecting-IP: {ip}\r\n\r\n"
                )
                .as_bytes(),
            )
            .unwrap();
            s.flush().unwrap();
            let mut first_line = String::new();
            let mut reader = BufReader::new(s.try_clone().unwrap());
            reader.read_line(&mut first_line).unwrap();
            assert!(
                first_line.starts_with("HTTP/1.1 200 OK"),
                "unexpected SSE response: {first_line:?}"
            );
            held.push(s);
        }

        // Third unauthenticated request with yet another forwarding header is still 503.
        let blocked = send_raw_http_with_timeout(
            addr,
            "GET /api/projects HTTP/1.1\r\n\
             Host: localhost\r\n\
             X-Forwarded-For: 198.51.100.3\r\n\
             CF-Connecting-IP: 198.51.100.3\r\n\r\n",
            Duration::from_secs(2),
        );
        assert!(
            blocked.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
            "expected forwarding headers to be ignored (trust={trust_flag}), got: {blocked:?}"
        );

        drop(held);
        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn member_rate_limiter_enforces_windows_and_releases_uncommitted_permits() {
    let limiter = MemberRateLimiter::new(120, 60, 20, 600);
    let t0 = Instant::now();

    for _ in 0..120 {
        assert!(limiter.check_request_at("alice", t0).is_ok());
    }
    let err = limiter.check_request_at("alice", t0).unwrap_err();
    assert_eq!(err.scope, "member_requests");
    assert_eq!(err.limit, 120);
    assert!(err.retry_after_sec >= 1 && err.retry_after_sec <= 60);
    // Different member has an independent bucket.
    assert!(limiter.check_request_at("bob", t0).is_ok());
    // Window expiry restores capacity.
    assert!(limiter
        .check_request_at("alice", t0 + Duration::from_secs(60))
        .is_ok());

    for _ in 0..20 {
        limiter.try_acquire_proposal_at("alice", t0).unwrap().commit();
    }
    let err = match limiter.try_acquire_proposal_at("alice", t0) {
        Ok(_) => panic!("expected proposal rate limit error"),
        Err(e) => e,
    };
    assert_eq!(err.scope, "member_proposals");
    assert_eq!(err.limit, 20);
    assert!(err.retry_after_sec >= 1 && err.retry_after_sec <= 600);
    assert!(limiter.try_acquire_proposal_at("bob", t0).is_ok());

    // Uncommitted proposal permits roll back cleanly on drop.
    {
        let _rolled_back = limiter.try_acquire_proposal_at("carol", t0).unwrap();
    }
    for _ in 0..20 {
        limiter.try_acquire_proposal_at("carol", t0).unwrap().commit();
    }
    assert!(limiter.try_acquire_proposal_at("carol", t0).is_err());
    assert!(limiter
        .try_acquire_proposal_at("alice", t0 + Duration::from_secs(600))
        .is_ok());
}

#[test]
fn member_proposal_and_request_limits_return_http_429_with_retry_after() {
    let (handle, dir) = start_test_server(true);

    // Enable sign-in via owner token and invite two members via DB helper.
    let db_path = dir.join("teamd.db");
    let (alice_tok, bob_tok) = {
        let conn = db::connect(&db_path).expect("open db");
        db::set_require_sign_in(&conn, true).unwrap();
        let alice_inv =
            db::create_person_and_invite(&conn, "Alice", &["peers-bridge".to_string()], None)
                .expect("invite alice");
        let alice_code = alice_inv["code"].as_str().unwrap().to_string();
        let alice = db::redeem_person_invite(&conn, &alice_code, "alice-mac", None)
            .expect("redeem alice");
        let bob_inv =
            db::create_person_and_invite(&conn, "Bob", &["peers-bridge".to_string()], None)
                .expect("invite bob");
        let bob_code = bob_inv["code"].as_str().unwrap().to_string();
        let bob =
            db::redeem_person_invite(&conn, &bob_code, "bob-mac", None).expect("redeem bob");
        (
            alice["token"].as_str().unwrap().to_string(),
            bob["token"].as_str().unwrap().to_string(),
        )
    };

    let call_member_mcp = |tok: &str, name: &str, args: Value| -> (u16, String, Value) {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        })
        .to_string();
        let raw = format!(
            "POST /mcp HTTP/1.1\r\n\
             Host: localhost\r\n\
             Authorization: Bearer {tok}\r\n\
             Content-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n\
             {body}",
            body.len()
        );
        let resp = send_raw_http_with_timeout(handle.addr(), &raw, Duration::from_secs(5));
        let (head, payload) = resp.split_once("\r\n\r\n").unwrap_or((&resp, ""));
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        let parsed = serde_json::from_str(payload).unwrap_or(Value::Null);
        (status, head.to_string(), parsed)
    };

    // Invalid create_task does not consume proposal quota.
    let (s, _, bad) = call_member_mcp(
        &alice_tok,
        "create_task",
        json!({ "project_id": "peers-bridge", "area_id": "web" }),
    );
    assert_eq!(s, 200);
    assert_eq!(bad["result"]["isError"], true);

    // 20 valid proposals succeed; 21st returns HTTP 429 with Retry-After.
    for i in 0..MEMBER_PROPOSAL_RATE_LIMIT {
        let (s, _, res) = call_member_mcp(
            &alice_tok,
            "create_task",
            json!({
                "project_id": "peers-bridge",
                "area_id": "web",
                "title": format!("proposal {i}"),
            }),
        );
        assert_eq!(s, 200, "proposal {i} failed: {res:?}");
        assert_eq!(res["result"]["isError"], false, "proposal {i}: {res:?}");
    }
    let (s, head, res) = call_member_mcp(
        &alice_tok,
        "create_task",
        json!({
            "project_id": "peers-bridge",
            "area_id": "web",
            "title": "proposal over cap",
        }),
    );
    assert_eq!(s, 429, "{head}\n{res:?}");
    assert!(
        head.lines()
            .any(|l| l.to_ascii_lowercase().starts_with("retry-after:")),
        "missing Retry-After header: {head}"
    );
    assert!(res["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("member_proposals"));

    // Bob's general request limit: alice already spent 22 requests; test bob up to 120 then 429.
    let mut hit_429 = false;
    let mut retry_header_seen = false;
    for i in 0..(MEMBER_REQUEST_RATE_LIMIT + 1) {
        let (s, head, _) = call_member_mcp(
            &bob_tok,
            "team_overview",
            json!({ "project_id": "peers-bridge" }),
        );
        if i < MEMBER_REQUEST_RATE_LIMIT {
            assert_eq!(s, 200, "bob request {i} expected 200, got {s}");
        } else {
            hit_429 = s == 429;
            retry_header_seen = head
                .lines()
                .any(|l| l.to_ascii_lowercase().starts_with("retry-after:"));
        }
    }
    assert!(hit_429, "expected bob's 121st request to return 429");
    assert!(retry_header_seen, "expected Retry-After header on 429");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn timeline_and_audit_endpoints_paginate_with_total_and_has_more() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    let (s, created) = http_json(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({
            "project_id": "peers-bridge",
            "area_id": "web",
            "title": "pagination test task",
        })),
        None,
    );
    assert_eq!(s, 201, "{created:?}");
    let task_id = created["task_id"].as_str().unwrap().to_string();

    // Add 55 comments so total timeline entries > default cap (50).
    for i in 0..55 {
        let (s, _) = http_json(
            "POST",
            &format!("{base}/api/tasks/{task_id}/comments"),
            Some(json!({ "author": "human", "body": format!("entry {i}") })),
            None,
        );
        assert_eq!(s, 201);
    }

    // Add a couple of transitions to produce multiple audit entries.
    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/transition"),
        Some(json!({ "status": "dispatched", "actor": "human" })),
        None,
    );
    assert_eq!(s, 200);
    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/transition"),
        Some(json!({ "status": "running", "actor": "human" })),
        None,
    );
    assert_eq!(s, 200);

    // Default REST timeline page returns the most recent 50 entries (tail) in chronological order.
    let (s, page1) = http_json("GET", &format!("{base}/api/tasks/{task_id}/timeline"), None, None);
    assert_eq!(s, 200, "{page1:?}");
    let total = page1["total"].as_u64().unwrap() as usize;
    assert!(total >= 58, "expected >= 58 entries, got {total}");
    assert_eq!(page1["limit"], 50);
    assert_eq!(page1["offset"], total - 50);
    assert_eq!(page1["has_more"], true);
    assert_eq!(page1["entries"].as_array().unwrap().len(), 50);

    let (s, page2) = http_json(
        "GET",
        &format!("{base}/api/tasks/{task_id}/timeline?limit=50&offset=50"),
        None,
        None,
    );
    assert_eq!(s, 200, "{page2:?}");
    assert_eq!(page2["total"], total);
    assert_eq!(page2["offset"], 50);
    assert_eq!(page2["has_more"], false);
    assert_eq!(page2["entries"].as_array().unwrap().len(), total - 50);

    // Limit above max (200) is clamped; invalid params return 400.
    let (s, clamped) = http_json(
        "GET",
        &format!("{base}/api/tasks/{task_id}/timeline?limit=999"),
        None,
        None,
    );
    assert_eq!(s, 200);
    assert_eq!(clamped["limit"], 200);

    let (s, _) = http_json(
        "GET",
        &format!("{base}/api/tasks/{task_id}/timeline?offset=-1"),
        None,
        None,
    );
    assert_eq!(s, 400);
    let (s, _) = http_json(
        "GET",
        &format!("{base}/api/tasks/{task_id}/audit?limit=abc"),
        None,
        None,
    );
    assert_eq!(s, 400);

    // Audit endpoint paginates cleanly with total and has_more.
    let (s, audit1) = http_json(
        "GET",
        &format!("{base}/api/tasks/{task_id}/audit?limit=1&offset=0"),
        None,
        None,
    );
    assert_eq!(s, 200, "{audit1:?}");
    let audit_total = audit1["total"].as_u64().unwrap() as usize;
    assert!(audit_total >= 3);
    assert_eq!(audit1["audit"].as_array().unwrap().len(), 1);
    assert_eq!(audit1["has_more"], true);

    let (s, audit_last) = http_json(
        "GET",
        &format!("{base}/api/tasks/{task_id}/audit?limit=50&offset={}", audit_total - 1),
        None,
        None,
    );
    assert_eq!(s, 200);
    assert_eq!(audit_last["audit"].as_array().unwrap().len(), 1);
    assert_eq!(audit_last["has_more"], false);

    // MCP get_task_timeline defaults to 50 (tail when offset omitted) and pages forward with offset.
    let (s, mcp_default) = http_json(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "get_task_timeline", "arguments": { "task_id": task_id } }
        })),
        None,
    );
    assert_eq!(s, 200);
    let sc = &mcp_default["result"]["structuredContent"];
    assert_eq!(sc["total"], total);
    assert_eq!(sc["count"], 50);
    assert_eq!(sc["limit"], 50);
    assert_eq!(sc["offset"], total - 50);
    assert_eq!(sc["has_more"], true);

    let (s, mcp_fwd) = http_json(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "get_task_timeline", "arguments": { "task_id": task_id, "limit": 20, "offset": 0 } }
        })),
        None,
    );
    assert_eq!(s, 200);
    let sc = &mcp_fwd["result"]["structuredContent"];
    assert_eq!(sc["total"], total);
    assert_eq!(sc["count"], 20);
    assert_eq!(sc["offset"], 0);
    assert_eq!(sc["limit"], 20);
    assert_eq!(sc["has_more"], true);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn timeline_and_audit_default_to_tail_and_walk_backward_across_sizes() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    let create_empty_task = |label: &str| -> String {
        let (s, created) = http_json(
            "POST",
            &format!("{base}/api/tasks"),
            Some(json!({
                "project_id": "peers-bridge",
                "area_id": "web",
                "title": label,
            })),
            None,
        );
        assert_eq!(s, 201, "{created:?}");
        let tid = created["task_id"].as_str().unwrap().to_string();
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute("DELETE FROM task_audit WHERE task_id = ?1", [&tid])
            .unwrap();
        tid
    };

    // 1. Audit endpoint: exact sizes 0, 50, 51, 133.
    let base_at: i64 = 1_700_000_000_000;
    let mut audit_133_task = String::new();
    for n in [0usize, 50, 51, 133] {
        let tid = create_empty_task(&format!("audit size {n}"));
        {
            let conn = db::connect(&dir.join("teamd.db")).unwrap();
            for i in 0..n {
                conn.execute(
                    "INSERT INTO task_audit (task_id, at, actor, event, detail)
                     VALUES (?1, ?2, 'human', 'updated', ?3)",
                    rusqlite::params![tid, base_at + i as i64, json!({ "idx": i }).to_string()],
                )
                .unwrap();
            }
        }
        let expected_start = n.saturating_sub(50);
        let (s, resp) = http_json("GET", &format!("{base}/api/tasks/{tid}/audit"), None, None);
        assert_eq!(s, 200, "audit n={n}: {resp:?}");
        assert_eq!(resp["total"], n);
        assert_eq!(resp["limit"], 50);
        assert_eq!(resp["offset"], expected_start);
        assert_eq!(resp["has_more"], n > 50);
        let got: Vec<usize> = resp["audit"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["detail"]["idx"].as_u64().unwrap() as usize)
            .collect();
        let expected: Vec<usize> = (expected_start..n).collect();
        assert_eq!(got, expected, "audit default tail mismatch for n={n}");
        if n == 133 {
            audit_133_task = tid;
        }
    }

    // Limit without offset returns the last `limit` audit rows in chronological order.
    let (s, audit_lim) = http_json(
        "GET",
        &format!("{base}/api/tasks/{audit_133_task}/audit?limit=15"),
        None,
        None,
    );
    assert_eq!(s, 200, "{audit_lim:?}");
    assert_eq!(audit_lim["total"], 133);
    assert_eq!(audit_lim["limit"], 15);
    assert_eq!(audit_lim["offset"], 118);
    assert_eq!(audit_lim["has_more"], true);
    let audit_lim_ids: Vec<usize> = audit_lim["audit"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["detail"]["idx"].as_u64().unwrap() as usize)
        .collect();
    assert_eq!(audit_lim_ids, (118..133).collect::<Vec<_>>());

    // Backward walk from 133 audit records ("이전 기록 더 보기") recovers 0..133 uniquely.
    {
        let (s, tail) = http_json(
            "GET",
            &format!("{base}/api/tasks/{audit_133_task}/audit"),
            None,
            None,
        );
        assert_eq!(s, 200);
        let mut cur_offset = tail["offset"].as_u64().unwrap() as usize;
        let mut collected: Vec<usize> = tail["audit"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["detail"]["idx"].as_u64().unwrap() as usize)
            .collect();
        while cur_offset > 0 {
            let prev_limit = cur_offset.min(50);
            let prev_offset = cur_offset - prev_limit;
            let (s, prev) = http_json(
                "GET",
                &format!(
                    "{base}/api/tasks/{audit_133_task}/audit?limit={prev_limit}&offset={prev_offset}"
                ),
                None,
                None,
            );
            assert_eq!(s, 200, "{prev:?}");
            assert_eq!(prev["total"], 133);
            assert_eq!(prev["limit"], prev_limit);
            assert_eq!(prev["offset"], prev_offset);
            assert_eq!(prev["has_more"], prev_offset + prev_limit < 133);
            let mut chunk: Vec<usize> = prev["audit"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["detail"]["idx"].as_u64().unwrap() as usize)
                .collect();
            chunk.extend(collected);
            collected = chunk;
            cur_offset = prev_offset;
        }
        assert_eq!(collected, (0..133).collect::<Vec<_>>());
    }

    // 2. Timeline endpoint: exact sizes 0, 50, 51, 133 (133 = 70 comments + 63 audit entries).
    let tl_base_at: i64 = 1_800_000_000_000;
    let mut tl_133_task = String::new();
    for n in [0usize, 50, 51, 133] {
        let tid = create_empty_task(&format!("timeline size {n}"));
        {
            let conn = db::connect(&dir.join("teamd.db")).unwrap();
            for i in 0..n {
                let ts = tl_base_at + i as i64;
                if i < 70 || (n < 133 && i % 2 == 0) {
                    conn.execute(
                        "INSERT INTO task_comments (comment_id, task_id, author, body, mentions, created_at, entry_kind)
                         VALUES (?1, ?2, 'human', ?3, '[]', ?4, 'comment')",
                        rusqlite::params![format!("C-{n}-{i}"), tid, format!("msg {i}"), ts],
                    )
                    .unwrap();
                } else {
                    conn.execute(
                        "INSERT INTO task_audit (task_id, at, actor, event, detail)
                         VALUES (?1, ?2, 'human', 'updated', ?3)",
                        rusqlite::params![tid, ts, json!({ "idx": i }).to_string()],
                    )
                    .unwrap();
                }
            }
        }
        let expected_start = n.saturating_sub(50);
        let (s, resp) = http_json("GET", &format!("{base}/api/tasks/{tid}/timeline"), None, None);
        assert_eq!(s, 200, "timeline n={n}: {resp:?}");
        assert_eq!(resp["total"], n);
        assert_eq!(resp["limit"], 50);
        assert_eq!(resp["offset"], expected_start);
        assert_eq!(resp["has_more"], n > 50);
        let got: Vec<i64> = resp["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["at"].as_i64().unwrap() - tl_base_at)
            .collect();
        let expected: Vec<i64> = (expected_start as i64..n as i64).collect();
        assert_eq!(got, expected, "timeline default tail mismatch for n={n}");
        if n == 133 {
            tl_133_task = tid;
        }
    }

    // Backward walk from 133 timeline records ("이전 기록 더 보기") recovers 0..133 uniquely.
    {
        let (s, tail) = http_json(
            "GET",
            &format!("{base}/api/tasks/{tl_133_task}/timeline"),
            None,
            None,
        );
        assert_eq!(s, 200);
        let mut cur_offset = tail["offset"].as_u64().unwrap() as usize;
        let mut collected: Vec<i64> = tail["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["at"].as_i64().unwrap() - tl_base_at)
            .collect();
        while cur_offset > 0 {
            let prev_limit = cur_offset.min(50);
            let prev_offset = cur_offset - prev_limit;
            let (s, prev) = http_json(
                "GET",
                &format!(
                    "{base}/api/tasks/{tl_133_task}/timeline?limit={prev_limit}&offset={prev_offset}"
                ),
                None,
                None,
            );
            assert_eq!(s, 200, "{prev:?}");
            assert_eq!(prev["total"], 133);
            assert_eq!(prev["limit"], prev_limit);
            assert_eq!(prev["offset"], prev_offset);
            assert_eq!(prev["has_more"], prev_offset + prev_limit < 133);
            let mut chunk: Vec<i64> = prev["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["at"].as_i64().unwrap() - tl_base_at)
                .collect();
            chunk.extend(collected);
            collected = chunk;
            cur_offset = prev_offset;
        }
        assert_eq!(collected, (0..133i64).collect::<Vec<_>>());
    }

    // Limit without offset on timeline returns last 12 entries chronologically.
    let (s, tl_lim) = http_json(
        "GET",
        &format!("{base}/api/tasks/{tl_133_task}/timeline?limit=12"),
        None,
        None,
    );
    assert_eq!(s, 200, "{tl_lim:?}");
    assert_eq!(tl_lim["total"], 133);
    assert_eq!(tl_lim["limit"], 12);
    assert_eq!(tl_lim["offset"], 121);
    assert_eq!(tl_lim["has_more"], true);
    let tl_lim_ids: Vec<i64> = tl_lim["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["at"].as_i64().unwrap() - tl_base_at)
        .collect();
    assert_eq!(tl_lim_ids, (121..133i64).collect::<Vec<_>>());

    // 3. MCP get_task_timeline default on 133 records returns [83..133] chronologically.
    let (s, mcp_tail) = http_json(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "get_task_timeline", "arguments": { "task_id": tl_133_task } }
        })),
        None,
    );
    assert_eq!(s, 200, "{mcp_tail:?}");
    let sc = &mcp_tail["result"]["structuredContent"];
    assert_eq!(sc["total"], 133);
    assert_eq!(sc["count"], 50);
    assert_eq!(sc["limit"], 50);
    assert_eq!(sc["offset"], 83);
    assert_eq!(sc["has_more"], true);
    let mcp_ids: Vec<i64> = sc["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["at"].as_i64().unwrap() - tl_base_at)
        .collect();
    assert_eq!(mcp_ids, (83..133i64).collect::<Vec<_>>());

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_update_task_expected_version_blocks_stale_overwrite_and_returns_version() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    let (s, _, issued1) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"display_name": "AgentOne", "teamd_url": base})),
        &[],
    );
    assert_eq!(s, 201, "{issued1:?}");
    let auth1 = format!("Bearer {}", issued1["token"].as_str().unwrap());

    let (s, _, issued2) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"display_name": "AgentTwo", "teamd_url": base})),
        &[],
    );
    assert_eq!(s, 201, "{issued2:?}");
    let auth2 = format!("Bearer {}", issued2["token"].as_str().unwrap());

    let call_mcp = |auth: &str, id: i64, name: &str, arguments: Value| {
        http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments}
            })),
            &[("Authorization", auth)],
        )
    };

    // Schema exposes expected_version on update_task.
    let (s, _, list_resp) = http_json_with_headers(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})),
        &[("Authorization", &auth1)],
    );
    assert_eq!(s, 200, "{list_resp:?}");
    let update_schema = list_resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "update_task")
        .expect("update_task tool schema missing");
    assert_eq!(
        update_schema["inputSchema"]["properties"]["expected_version"]["type"],
        "integer",
        "{update_schema:?}"
    );

    // Create returns version 1.
    let (s, _, created_resp) = call_mcp(
        &auth1,
        2,
        "create_task",
        json!({
            "project_id": "peers-bridge",
            "title": "CAS test task",
            "description": "initial description",
            "actor": "agent-1"
        }),
    );
    assert_eq!(s, 200, "{created_resp:?}");
    assert_eq!(created_resp["result"]["isError"], false, "{created_resp:?}");
    let created = &created_resp["result"]["structuredContent"];
    let task_id = created["task_id"].as_str().unwrap().to_string();
    assert_eq!(created["version"], 1, "{created:?}");

    // claim_task returns task object including bumped version.
    let (s, _, claim_resp) = call_mcp(
        &auth1,
        3,
        "claim_task",
        json!({"task_id": task_id, "status": "running"}),
    );
    assert_eq!(s, 200, "{claim_resp:?}");
    assert_eq!(claim_resp["result"]["isError"], false, "{claim_resp:?}");
    let claimed_version = claim_resp["result"]["structuredContent"]["version"]
        .as_i64()
        .expect("claim_task response must include integer version");
    assert!(claimed_version >= 2, "{claim_resp:?}");

    // Agent 1 updates with fresh expected_version -> succeeds and bumps version.
    let (s, _, ok_resp) = call_mcp(
        &auth1,
        4,
        "update_task",
        json!({
            "task_id": task_id,
            "description": "agent-1 update",
            "expected_version": claimed_version,
            "actor": "agent-1"
        }),
    );
    assert_eq!(s, 200, "{ok_resp:?}");
    assert_eq!(ok_resp["result"]["isError"], false, "{ok_resp:?}");
    let v_after_first = ok_resp["result"]["structuredContent"]["version"]
        .as_i64()
        .expect("update_task response must include version");
    assert_eq!(v_after_first, claimed_version + 1);

    // Agent 2 updates with stale expected_version -> conflict error, preserves agent-1 change.
    let (s, _, stale_resp) = call_mcp(
        &auth2,
        5,
        "update_task",
        json!({
            "task_id": task_id,
            "description": "agent-2 stale overwrite",
            "expected_version": claimed_version,
            "actor": "agent-2"
        }),
    );
    assert_eq!(s, 200, "{stale_resp:?}");
    assert_eq!(stale_resp["result"]["isError"], true, "{stale_resp:?}");
    let err_txt = stale_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        err_txt.contains("expected version") && err_txt.contains("current"),
        "expected conflict message, got: {err_txt}"
    );

    let (s, _, get_resp) = http_json_with_headers("GET", &format!("{base}/api/tasks/{task_id}"), None, &[]);
    assert_eq!(s, 200, "{get_resp:?}");
    assert_eq!(get_resp["description"], "agent-1 update");
    assert_eq!(get_resp["version"], v_after_first);

    // Invalid expected_version (< 1) fails cleanly.
    let (s, _, bad_resp) = call_mcp(
        &auth2,
        6,
        "update_task",
        json!({
            "task_id": task_id,
            "description": "invalid version",
            "expected_version": 0,
        }),
    );
    assert_eq!(s, 200, "{bad_resp:?}");
    assert_eq!(bad_resp["result"]["isError"], true, "{bad_resp:?}");

    // Agent 2 re-reads and retries with fresh expected_version -> succeeds and bumps version.
    let (s, _, retry_resp) = call_mcp(
        &auth2,
        7,
        "update_task",
        json!({
            "task_id": task_id,
            "description": "agent-2 merged update",
            "expected_version": v_after_first,
            "actor": "agent-2"
        }),
    );
    assert_eq!(s, 200, "{retry_resp:?}");
    assert_eq!(retry_resp["result"]["isError"], false, "{retry_resp:?}");
    assert_eq!(
        retry_resp["result"]["structuredContent"]["version"],
        v_after_first + 1
    );
    assert_eq!(
        retry_resp["result"]["structuredContent"]["description"],
        "agent-2 merged update"
    );

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn http_patch_task_stale_expected_version_after_claim_returns_409_and_preserves_assignee() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    // Create task via HTTP POST -> version 1.
    let (s, _, created) = http_json_with_headers(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "Original task title",
            "description": "Original description"
        })),
        &[],
    );
    assert_eq!(s, 201, "{created:?}");
    let task_id = created["task_id"].as_str().unwrap().to_string();
    assert_eq!(created["version"], 1, "{created:?}");

    // Agent claims the task via MCP, bumping version and setting assignee_id.
    let (s, _, issued) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/mcp-token"),
        Some(json!({"display_name": "ClaimAgent", "teamd_url": base})),
        &[],
    );
    assert_eq!(s, 201, "{issued:?}");
    let auth = format!("Bearer {}", issued["token"].as_str().unwrap());
    let (s, _, claim_resp) = http_json_with_headers(
        "POST",
        &format!("{base}/mcp"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "claim_task", "arguments": {"task_id": task_id, "status": "running"}}
        })),
        &[("Authorization", &auth)],
    );
    assert_eq!(s, 200, "{claim_resp:?}");
    assert_eq!(claim_resp["result"]["isError"], false, "{claim_resp:?}");
    let claimed = &claim_resp["result"]["structuredContent"];
    let assignee = claimed["assignee_id"].as_str().unwrap().to_string();
    let cur_version = claimed["version"].as_i64().unwrap();
    assert!(cur_version >= 2, "{claimed:?}");

    // Stale PATCH with expected_version=1 returns HTTP 409 and preserves assignee + fields.
    let (s, _, conflict) = http_json_with_headers(
        "PATCH",
        &format!("{base}/api/tasks/{task_id}"),
        Some(json!({
            "title": "Stale overwrite",
            "description": "Should not land",
            "expected_version": 1
        })),
        &[],
    );
    assert_eq!(s, 409, "expected 409 conflict, got {s}: {conflict:?}");
    assert_eq!(conflict["code"], "version_conflict", "{conflict:?}");
    assert!(
        conflict["error"].as_str().unwrap_or("").contains("다른 작업자가 먼저 수정했습니다"),
        "{conflict:?}"
    );
    assert!(
        conflict["detail"].as_str().unwrap_or("").contains("expected version 1"),
        "{conflict:?}"
    );

    let (s, _, after_conflict) = http_json_with_headers(
        "GET",
        &format!("{base}/api/tasks/{task_id}"),
        None,
        &[],
    );
    assert_eq!(s, 200, "{after_conflict:?}");
    assert_eq!(after_conflict["assignee_id"], assignee);
    assert_eq!(after_conflict["title"], "Original task title");
    assert_eq!(after_conflict["description"], "Original description");
    assert_eq!(after_conflict["version"], cur_version);

    // Fresh PATCH succeeds and preserves assignee_id while bumping version.
    let (s, _, updated) = http_json_with_headers(
        "PATCH",
        &format!("{base}/api/tasks/{task_id}"),
        Some(json!({
            "title": "Updated with fresh version",
            "expected_version": cur_version
        })),
        &[],
    );
    assert_eq!(s, 200, "{updated:?}");
    assert_eq!(updated["assignee_id"], assignee);
    assert_eq!(updated["title"], "Updated with fresh version");
    assert_eq!(updated["version"], cur_version + 1);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn team_flow_defaults_params_and_matches_overview() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    let (s, overview) = http_json("GET", &format!("{base}/api/team/overview"), None, None);
    assert_eq!(s, 200, "{overview:?}");

    let (s, flow) = http_json("GET", &format!("{base}/api/team/flow"), None, None);
    assert_eq!(s, 200, "{flow:?}");
    let days = flow["days"].as_array().expect("days array");
    assert_eq!(days.len(), 14, "default days window should be 14");
    assert!(flow["last7"]["done"].is_i64(), "{flow:?}");
    assert!(flow["last7"]["created"].is_i64(), "{flow:?}");
    let last = days.last().expect("last day");
    assert_eq!(last["total"], overview["kpi"]["total"], "{last:?} vs {overview:?}");
    assert_eq!(last["done"], overview["kpi"]["done"], "{last:?} vs {overview:?}");

    // Explicit empty project_id behaves like omitted project_id; explicit days/tz work.
    let (s, flow_explicit) = http_json(
        "GET",
        &format!("{base}/api/team/flow?project_id=&days=7&tz_offset_min=0"),
        None,
        None,
    );
    assert_eq!(s, 200, "{flow_explicit:?}");
    let exp_days = flow_explicit["days"].as_array().expect("days array");
    assert_eq!(exp_days.len(), 7);
    let exp_last = exp_days.last().expect("last day");
    assert_eq!(exp_last["total"], overview["kpi"]["total"]);
    assert_eq!(exp_last["done"], overview["kpi"]["done"]);

    // Clamping bounds are enforced by core when integers are out of range.
    let (s, flow_min) = http_json("GET", &format!("{base}/api/team/flow?days=0"), None, None);
    assert_eq!(s, 200, "{flow_min:?}");
    assert_eq!(flow_min["days"].as_array().unwrap().len(), 1);
    let (s, flow_max) = http_json("GET", &format!("{base}/api/team/flow?days=999"), None, None);
    assert_eq!(s, 200, "{flow_max:?}");
    assert_eq!(flow_max["days"].as_array().unwrap().len(), 90);

    // Explicit project_id matches overview scoped to that project.
    let (s, proj_ov) = http_json(
        "GET",
        &format!("{base}/api/team/overview?project_id=peers-bridge"),
        None,
        None,
    );
    assert_eq!(s, 200, "{proj_ov:?}");
    let (s, proj_flow) = http_json(
        "GET",
        &format!("{base}/api/team/flow?project_id=peers-bridge&days=14&tz_offset_min=540"),
        None,
        None,
    );
    assert_eq!(s, 200, "{proj_flow:?}");
    let proj_last = proj_flow["days"].as_array().unwrap().last().unwrap();
    assert_eq!(proj_last["total"], proj_ov["kpi"]["total"]);
    assert_eq!(proj_last["done"], proj_ov["kpi"]["done"]);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn team_flow_rejects_non_integer_query_params() {
    let (handle, dir) = start_test_server(true);
    let base = format!("http://{}", handle.addr());

    for qs in [
        "days=abc",
        "days=14.5",
        "days=999999999999999999999999",
        "tz_offset_min=kst",
        "tz_offset_min=9.5",
        "tz_offset_min=999999999999999999999999",
    ] {
        let (s, body) = http_json("GET", &format!("{base}/api/team/flow?{qs}"), None, None);
        assert_eq!(s, 400, "expected 400 for {qs}, got {s}: {body:?}");
        assert!(body["error"].as_str().is_some(), "missing error for {qs}: {body:?}");
    }

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn human_assign_filters_agent_exclusion_and_console_running_prompt() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let make_task = hub_with_docs_area(&base);
    let bob = McpAgent::connect(&base, "bob");

    // 1. POST /api/tasks forwards assignee_kind/assignee_person_id.
    let (s, t_created) = http_json(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({
            "project_id": "shop",
            "area_id": "docs",
            "title": "대표 직접 할일",
            "assignee_kind": "human",
            "assignee_person_id": "owner",
        })),
        None,
    );
    assert_eq!(s, 201, "{t_created:?}");
    let t_owner_created = t_created["task_id"].as_str().unwrap().to_string();
    assert_eq!(t_created["assignee_kind"], "human");
    assert_eq!(t_created["assignee_person_id"], "owner");
    assert_eq!(t_created["assignee_name"], "대표");

    // 2. POST /api/tasks/<id>/assign supports human assignment and expected_version CAS (409).
    let t_assign = make_task(json!({"status": "queued"}));
    let v_init = http_json("GET", &format!("{base}/api/tasks/{t_assign}"), None, None)
        .1["version"]
        .as_i64()
        .unwrap();
    let (s_conflict, conflict_body) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_assign}/assign"),
        Some(json!({
            "assignee_kind": "human",
            "assignee_person_id": "owner",
            "expected_version": v_init + 99,
        })),
        None,
    );
    assert_eq!(s_conflict, 409, "{conflict_body:?}");

    let (s_assign, assigned) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_assign}/assign"),
        Some(json!({
            "assignee_kind": "human",
            "assignee_person_id": "owner",
            "expected_version": v_init,
        })),
        None,
    );
    assert_eq!(s_assign, 200, "{assigned:?}");
    assert_eq!(assigned["assignee_kind"], "human");
    assert_eq!(assigned["assignee_person_id"], "owner");
    assert!(assigned["assignee_id"].is_null());
    assert_eq!(assigned["version"].as_i64().unwrap(), v_init + 1);

    // Agent assign on a human-assigned task fails with 409.
    {
        let (s_dev, _) = http_json(
            "POST",
            &format!("{base}/api/devices"),
            Some(json!({"host_id": "host-x", "display_name": "Host X"})),
            None,
        );
        assert_eq!(s_dev, 201);
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
             VALUES ('agent-x', 'host-x', 'agent-x', 'Agent X', 'coder', '[]', 2, 1, ?1)",
            [db::now_ms()],
        )
        .unwrap();
    }
    let (s_hijack, hijack_body) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_assign}/assign"),
        Some(json!({"assignee_id": "agent-x"})),
        None,
    );
    assert_eq!(s_hijack, 409, "{hijack_body:?}");

    // 3. PATCH /api/tasks/<id> forwards assignee_kind/assignee_person_id and clearing.
    let t_patch = make_task(json!({"status": "queued"}));
    let (s_patch, patched) = http_json(
        "PATCH",
        &format!("{base}/api/tasks/{t_patch}"),
        Some(json!({"assignee_kind": "human", "assignee_person_id": "owner"})),
        None,
    );
    assert_eq!(s_patch, 200, "{patched:?}");
    assert_eq!(patched["assignee_kind"], "human");
    assert_eq!(patched["assignee_person_id"], "owner");
    let (s_clear, cleared) = http_json(
        "PATCH",
        &format!("{base}/api/tasks/{t_patch}"),
        Some(json!({"assignee_person_id": Value::Null})),
        None,
    );
    assert_eq!(s_clear, 200, "{cleared:?}");
    assert!(cleared["assignee_kind"].is_null());
    assert!(cleared["assignee_person_id"].is_null());

    let t_agent = make_task(json!({"status": "queued", "assignee_id": "agent-x"}));

    // 4. GET /api/tasks filters: mine=1, assignee_kind, assignee_person_id, invalid.
    let (s_mine, mine_body) = http_json("GET", &format!("{base}/api/tasks?mine=1"), None, None);
    assert_eq!(s_mine, 200, "{mine_body:?}");
    let mine_ids: Vec<&str> = mine_body["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["task_id"].as_str())
        .collect();
    assert!(mine_ids.contains(&t_owner_created.as_str()));
    assert!(mine_ids.contains(&t_assign.as_str()));
    assert!(!mine_ids.contains(&t_patch.as_str()));
    assert!(!mine_ids.contains(&t_agent.as_str()));

    let (s_human, human_body) =
        http_json("GET", &format!("{base}/api/tasks?assignee_kind=human"), None, None);
    assert_eq!(s_human, 200);
    assert_eq!(human_body["tasks"].as_array().unwrap().len(), mine_ids.len());

    let (s_ag, ag_body) =
        http_json("GET", &format!("{base}/api/tasks?assignee_kind=agent"), None, None);
    assert_eq!(s_ag, 200);
    let ag_ids: Vec<&str> = ag_body["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["task_id"].as_str())
        .collect();
    assert!(ag_ids.contains(&t_agent.as_str()));
    assert!(!ag_ids.contains(&t_assign.as_str()));

    let (s_none, none_body) =
        http_json("GET", &format!("{base}/api/tasks?assignee_kind=unassigned"), None, None);
    assert_eq!(s_none, 200);
    let none_ids: Vec<&str> = none_body["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["task_id"].as_str())
        .collect();
    assert!(none_ids.contains(&t_patch.as_str()));
    assert!(!none_ids.contains(&t_assign.as_str()));
    assert!(!none_ids.contains(&t_agent.as_str()));

    let (s_bad, _) =
        http_json("GET", &format!("{base}/api/tasks?assignee_kind=bogus"), None, None);
    assert_eq!(s_bad, 400);

    // 5. Agent MCP next_task skips human-assigned tasks; claim_task rejects them.
    let next = bob.call("next_task", json!({"limit": 50})).unwrap();
    let actionable_ids: Vec<&str> = next["actionable_tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["task_id"].as_str())
        .collect();
    assert!(!actionable_ids.contains(&t_owner_created.as_str()));
    assert!(!actionable_ids.contains(&t_assign.as_str()));
    assert!(actionable_ids.contains(&t_patch.as_str()));

    let claim_err = bob
        .call("claim_task", json!({"task_id": t_assign, "status": "running"}))
        .unwrap_err();
    assert!(
        claim_err.contains("human") || claim_err.contains("사람"),
        "unexpected claim_task error: {claim_err}"
    );
    assert!(
        claim_err.contains("Call next_task for other work."),
        "expected English next_task guidance in claim_task error: {claim_err}"
    );
    assert!(
        claim_err.contains("다른 할일은 next_task로 받으세요."),
        "expected Korean next_task guidance in claim_task error: {claim_err}"
    );
    assert!(
        !claim_err.contains("Release the assignee first"),
        "claim_task error must not hint releasing assignee: {claim_err}"
    );

    // Also owner MCP list_tasks(mine=true) returns human-assigned owner tasks.
    let mcp_mine = bob
        .call("list_tasks", json!({"mine": true}))
        .unwrap();
    let mcp_mine_ids: Vec<&str> = mcp_mine["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["task_id"].as_str())
        .collect();
    assert!(mcp_mine_ids.contains(&t_assign.as_str()));
    assert!(!mcp_mine_ids.contains(&t_patch.as_str()));

    // 6. Owner MCP create_task / update_task support human assignee fields.
    let mcp_created = bob
        .call(
            "create_task",
            json!({
                "project_id": "shop",
                "area_id": "docs",
                "title": "MCP 사람 할일",
                "assignee_kind": "human",
                "assignee_person_id": "owner",
            }),
        )
        .unwrap();
    let t_mcp_human = mcp_created["task_id"].as_str().unwrap().to_string();
    assert_eq!(mcp_created["assignee_kind"], "human");
    assert_eq!(mcp_created["assignee_person_id"], "owner");
    let mcp_cleared = bob
        .call(
            "update_task",
            json!({
                "task_id": t_mcp_human,
                "assignee_person_id": Value::Null,
            }),
        )
        .unwrap();
    assert!(mcp_cleared["assignee_person_id"].is_null());

    // 7. Human-assigned task in running has device_silent=false, maybe_stuck=false, stuck_reason=null.
    let (s_run, _, run_body) = http_json_with_headers(
        "POST",
        &format!("{base}/api/tasks/{t_assign}/transition"),
        Some(json!({"status": "running", "actor": "human"})),
        &[("Sec-Fetch-Site", "same-origin")],
    );
    assert_eq!(s_run, 200, "{run_body:?}");
    assert_eq!(run_body["status"], "running");
    assert_eq!(run_body["assignee_kind"], "human");
    assert_eq!(run_body["device_silent"], false);
    assert_eq!(run_body["maybe_stuck"], false);
    assert!(run_body["stuck_reason"].is_null());
    assert!(run_body["lease_until"].is_null());

    // 8. Console unassigned transition to running returns 400 with Korean prompt.
    let (s_prompt, _, prompt_body) = http_json_with_headers(
        "POST",
        &format!("{base}/api/tasks/{t_patch}/transition"),
        Some(json!({"status": "running", "actor": "human"})),
        &[("Sec-Fetch-Site", "same-origin")],
    );
    assert_eq!(s_prompt, 400, "{prompt_body:?}");
    assert!(
        prompt_body["error"]
            .as_str()
            .unwrap_or("")
            .contains("누가 할지 먼저 정해 주세요"),
        "expected Korean prompt, got: {prompt_body:?}"
    );

    // 9. Console transition with both assignee_id and assignee_person_id returns 400.
    let (s_both, _, both_body) = http_json_with_headers(
        "POST",
        &format!("{base}/api/tasks/{t_patch}/transition"),
        Some(json!({
            "status": "running",
            "assignee_id": "agent-x",
            "assignee_person_id": "owner",
        })),
        &[("Sec-Fetch-Site", "same-origin")],
    );
    assert_eq!(s_both, 400, "{both_body:?}");

    // 10. Console transition with invalid status rolls back assignee_person_id atomically.
    let (s_inv, _, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/tasks/{t_patch}/transition"),
        Some(json!({
            "status": "not_a_status",
            "assignee_person_id": "owner",
        })),
        &[("Sec-Fetch-Site", "same-origin")],
    );
    assert_eq!(s_inv, 400);
    let (_, after_inv) = http_json("GET", &format!("{base}/api/tasks/{t_patch}"), None, None);
    assert!(after_inv["assignee_person_id"].is_null(), "{after_inv:?}");

    // 11. Console transition with assignee_person_id succeeds and moves to running.
    let (s_ok, _, ok_body) = http_json_with_headers(
        "POST",
        &format!("{base}/api/tasks/{t_patch}/transition"),
        Some(json!({
            "status": "running",
            "assignee_person_id": "owner",
        })),
        &[("Sec-Fetch-Site", "same-origin")],
    );
    assert_eq!(s_ok, 200, "{ok_body:?}");
    assert_eq!(ok_body["status"], "running");
    assert_eq!(ok_body["assignee_kind"], "human");
    assert_eq!(ok_body["assignee_person_id"], "owner");
    assert_eq!(ok_body["device_silent"], false);
    assert_eq!(ok_body["maybe_stuck"], false);
    assert!(ok_body["stuck_reason"].is_null());

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_update_task_blocks_assignee_hijack_and_allows_creator_and_console() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let _make_task = hub_with_docs_area(&base);
    let claude = McpAgent::connect(&base, "claude");
    let gemini = McpAgent::connect(&base, "gemini");

    // Seed a task created by claude and started (running) by claude.
    let created = claude
        .call(
            "create_task",
            json!({
                "project_id": "shop",
                "area_id": "docs",
                "title": "클로드 진행중 작업",
            }),
        )
        .unwrap();
    let t_running = created["task_id"].as_str().unwrap().to_string();
    let claimed = claude
        .call("claim_task", json!({"task_id": t_running, "status": "running"}))
        .unwrap();
    assert_eq!(claimed["status"], "running");
    assert_eq!(claimed["assignee_id"], claude.host_id);

    // Case 1: claude is running a task -> gemini calls MCP update_task setting assignee_id -> rejected.
    let err1 = gemini
        .call(
            "update_task",
            json!({
                "task_id": t_running,
                "assignee_id": gemini.host_id,
                "actor": claude.host_id, // spoofed actor must not bypass authz
            }),
        )
        .unwrap_err();
    assert!(
        err1.contains("다른 할일은 next_task로 받으세요"),
        "case 1 expected next_task message, got: {err1}"
    );
    let (_, after1) = http_json("GET", &format!("{base}/api/tasks/{t_running}"), None, None);
    assert_eq!(after1["assignee_id"], claude.host_id);

    // Case 2: claude is running a task -> gemini sends title="hack" + assignee_id=null -> atomic reject.
    let err2 = gemini
        .call(
            "update_task",
            json!({
                "task_id": t_running,
                "title": "hack",
                "assignee_id": Value::Null,
            }),
        )
        .unwrap_err();
    assert!(
        err2.contains("다른 할일은 next_task로 받으세요"),
        "case 2 expected next_task message, got: {err2}"
    );
    let (_, after2) = http_json("GET", &format!("{base}/api/tasks/{t_running}"), None, None);
    assert_eq!(after2["title"], "클로드 진행중 작업");
    assert_eq!(after2["assignee_id"], claude.host_id);

    // Even the creator cannot change/clear assignee once the task has started.
    let err_creator_running = claude
        .call(
            "update_task",
            json!({
                "task_id": t_running,
                "assignee_id": Value::Null,
            }),
        )
        .unwrap_err();
    assert!(
        err_creator_running.contains("다른 할일은 next_task로 받으세요"),
        "creator running task reject expected next_task message, got: {err_creator_running}"
    );
    let (_, after_cr) = http_json("GET", &format!("{base}/api/tasks/{t_running}"), None, None);
    assert_eq!(after_cr["assignee_id"], claude.host_id);

    // Case 3: human is assigned -> agent calls update_task with assignee_person_id=null and claim_task -> rejected.
    let (s_hum, t_hum_created) = http_json(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({
            "project_id": "shop",
            "area_id": "docs",
            "title": "대표 담당 작업",
            "assignee_kind": "human",
            "assignee_person_id": "owner",
        })),
        None,
    );
    assert_eq!(s_hum, 201, "{t_hum_created:?}");
    let t_human = t_hum_created["task_id"].as_str().unwrap().to_string();

    let err3 = gemini
        .call(
            "update_task",
            json!({
                "task_id": t_human,
                "title": "hijack human task",
                "assignee_person_id": Value::Null,
            }),
        )
        .unwrap_err();
    assert!(
        err3.contains("다른 할일은 next_task로 받으세요"),
        "case 3 update_task expected next_task message, got: {err3}"
    );
    let claim_hum_err = gemini
        .call("claim_task", json!({"task_id": t_human, "status": "running"}))
        .unwrap_err();
    assert!(
        claim_hum_err.contains("Call next_task for other work.")
            && claim_hum_err.contains("다른 할일은 next_task로 받으세요."),
        "case 3 claim_task expected parity next_task message, got: {claim_hum_err}"
    );
    assert!(!claim_hum_err.contains("Release the assignee first"));
    let (_, after3) = http_json("GET", &format!("{base}/api/tasks/{t_human}"), None, None);
    assert_eq!(after3["title"], "대표 담당 작업");
    assert_eq!(after3["assignee_kind"], "human");
    assert_eq!(after3["assignee_person_id"], "owner");

    // Case 4 (positive): web console owner HTTP routes can still change and clear assignee normally.
    let (s_patch, patched) = http_json(
        "PATCH",
        &format!("{base}/api/tasks/{t_running}"),
        Some(json!({"assignee_id": gemini.host_id})),
        None,
    );
    assert_eq!(s_patch, 200, "{patched:?}");
    assert_eq!(patched["assignee_id"], gemini.host_id);

    let (s_patch_clear, cleared_by_patch) = http_json(
        "PATCH",
        &format!("{base}/api/tasks/{t_human}"),
        Some(json!({"assignee_person_id": Value::Null})),
        None,
    );
    assert_eq!(s_patch_clear, 200, "{cleared_by_patch:?}");
    assert!(cleared_by_patch["assignee_person_id"].is_null());

    let (s_reassign, reassigned_by_assign) = http_json(
        "POST",
        &format!("{base}/api/tasks/{t_human}/assign"),
        Some(json!({"assignee_kind": "human", "assignee_person_id": "owner"})),
        None,
    );
    assert_eq!(s_reassign, 200, "{reassigned_by_assign:?}");
    assert_eq!(reassigned_by_assign["assignee_kind"], "human");
    assert_eq!(reassigned_by_assign["assignee_person_id"], "owner");

    // Case 5 (positive): creator agent CAN update assignee on its own unstarted (queued) task.
    let own_queued = claude
        .call(
            "create_task",
            json!({
                "project_id": "shop",
                "area_id": "docs",
                "title": "클로드 대기 작업",
                "assignee_id": claude.host_id,
            }),
        )
        .unwrap();
    let t_own = own_queued["task_id"].as_str().unwrap().to_string();
    assert_eq!(own_queued["status"], "queued");
    let reassigned = claude
        .call(
            "update_task",
            json!({
                "task_id": t_own,
                "assignee_id": gemini.host_id,
            }),
        )
        .unwrap();
    assert_eq!(reassigned["assignee_id"], gemini.host_id);

    // Non-creator agent still cannot update assignee on that unstarted queued task.
    let err_non_creator_queued = gemini
        .call(
            "update_task",
            json!({
                "task_id": t_own,
                "assignee_id": "",
            }),
        )
        .unwrap_err();
    assert!(
        err_non_creator_queued.contains("다른 할일은 next_task로 받으세요"),
        "non-creator queued reject expected next_task message, got: {err_non_creator_queued}"
    );
    let (_, after_nc) = http_json("GET", &format!("{base}/api/tasks/{t_own}"), None, None);
    assert_eq!(after_nc["assignee_id"], gemini.host_id);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn claim_task_and_heartbeat_report_same_area_overlaps_non_blocking() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let add_task = hub_with_docs_area(&base);
    // Add a second area to confirm different-area tasks do not overlap.
    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/areas"),
        Some(json!({
            "project_id": "shop",
            "area_id": "api",
            "name": "API",
            "scope_globs": ["src/**"],
            "branch": "area/api",
        })),
        None,
    );
    assert_eq!(s, 201);
    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/areas/api/approve"),
        Some(json!({"approved_by": "human"})),
        None,
    );
    assert_eq!(s, 200);

    let task_a = add_task(json!({"title": "문서 A 정리"}));
    let task_b = add_task(json!({"title": "문서 B 작성"}));
    let task_same_owner = add_task(json!({"title": "클로드 다른 작업"}));
    let task_queued = add_task(json!({"title": "대기 중 문서"}));
    let task_requeued = add_task(json!({"title": "재대기 문서"}));
    let task_other_area = add_task(json!({"area_id": "api", "title": "API 작업"}));
    let task_human = add_task(json!({
        "title": "대표 검토 작업",
        "assignee_kind": "human",
        "assignee_person_id": "owner",
    }));

    // Seed branch values and requeued state directly where needed.
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute("UPDATE tasks SET branch = 'feat/docs-a' WHERE task_id = ?1", [&task_a]).unwrap();
        conn.execute("UPDATE tasks SET branch = 'feat/docs-b' WHERE task_id = ?1", [&task_b]).unwrap();
        conn.execute("UPDATE tasks SET status = 'requeued' WHERE task_id = ?1", [&task_requeued]).unwrap();
    }

    let claude = McpAgent::connect(&base, "claude");
    let gemini = McpAgent::connect(&base, "gemini");

    // Claude claims task_a (no overlaps yet) + same_owner task + other-area task.
    let claimed_a = claude.call("claim_task", json!({"task_id": task_a})).unwrap();
    assert_eq!(claimed_a["overlaps"], json!([]));
    assert!(claimed_a.get("overlap_notice").is_none());

    let claimed_same = claude
        .call("claim_task", json!({"task_id": task_same_owner}))
        .unwrap();
    assert_eq!(claimed_same["overlaps"], json!([]), "same assignee must not overlap");

    let claimed_api = claude
        .call("claim_task", json!({"task_id": task_other_area}))
        .unwrap();
    assert_eq!(claimed_api["overlaps"], json!([]), "different area must not overlap");

    // Gemini claims task_b in the same area `docs` -> succeeds (non-blocking) and sees claude's active tasks.
    let claimed_b = gemini.call("claim_task", json!({"task_id": task_b})).unwrap();
    assert_eq!(claimed_b["status"], "running");
    let overlaps_b = claimed_b["overlaps"].as_array().expect("overlaps array on claim_task");
    let overlap_ids_b: Vec<&str> = overlaps_b
        .iter()
        .filter_map(|v| v["task_id"].as_str())
        .collect();
    assert!(overlap_ids_b.contains(&task_a.as_str()), "{overlaps_b:?}");
    assert!(overlap_ids_b.contains(&task_same_owner.as_str()), "{overlaps_b:?}");
    assert!(!overlap_ids_b.contains(&task_b.as_str()), "self must not appear");
    assert!(!overlap_ids_b.contains(&task_queued.as_str()), "queued must not appear");
    assert!(!overlap_ids_b.contains(&task_requeued.as_str()), "requeued must not appear");
    assert!(!overlap_ids_b.contains(&task_other_area.as_str()), "other area must not appear");
    let notice_b = claimed_b["overlap_notice"].as_str().expect("overlap_notice on claim_task");
    assert!(notice_b.contains("claude가 같은 영역에서"), "{notice_b}");
    assert!(notice_b.contains("외 1건"), "{notice_b}");

    // Move claude's extra task out so only task_a and task_b overlap -> verify exact Duet2 phrasing.
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute("UPDATE tasks SET status = 'done' WHERE task_id = ?1", [&task_same_owner]).unwrap();
    }

    // Claude's heartbeat reports gemini's task_b with exact notice phrasing.
    let hb_a = claude.call("heartbeat", json!({"task_id": task_a})).unwrap();
    assert_eq!(
        hb_a["overlaps"],
        json!([{
            "task_id": task_b,
            "title": "문서 B 작성",
            "assignee_name": "gemini",
            "branch": "feat/docs-b",
        }])
    );
    assert_eq!(
        hb_a["overlap_notice"],
        json!("gemini가 같은 영역에서 '문서 B 작성'를 하고 있어요. 고칠 파일이 겹치지 않는지 먼저 확인하세요.")
    );

    // Gemini's heartbeat reports claude's task_a with exact notice phrasing.
    let hb_b = gemini.call("heartbeat", json!({"task_id": task_b})).unwrap();
    assert_eq!(
        hb_b["overlaps"],
        json!([{
            "task_id": task_a,
            "title": "문서 A 정리",
            "assignee_name": "claude",
            "branch": "feat/docs-a",
        }])
    );
    assert_eq!(
        hb_b["overlap_notice"],
        json!("claude가 같은 영역에서 '문서 A 정리'를 하고 있어요. 고칠 파일이 겹치지 않는지 먼저 확인하세요.")
    );

    // Once task_a moves to each non-active status, gemini's heartbeat reports overlaps: [].
    for terminal_or_queued in ["done", "verified", "cancelled", "queued"] {
        {
            let conn = db::connect(&dir.join("teamd.db")).unwrap();
            conn.execute(
                "UPDATE tasks SET status = ?1 WHERE task_id = ?2",
                rusqlite::params![terminal_or_queued, &task_a],
            )
            .unwrap();
        }
        let hb = gemini.call("heartbeat", json!({"task_id": task_b})).unwrap();
        assert_eq!(
            hb["overlaps"],
            json!([]),
            "status {terminal_or_queued} must clear overlap"
        );
        assert!(
            hb.get("overlap_notice").is_none(),
            "status {terminal_or_queued} must omit overlap_notice"
        );
    }

    // Human assignee running in the same area resolves to "대표" (never null/empty).
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        conn.execute(
            "UPDATE tasks SET status = 'running', branch = 'feat/human-review' WHERE task_id = ?1",
            [&task_human],
        )
        .unwrap();
    }
    let hb_with_human = gemini.call("heartbeat", json!({"task_id": task_b})).unwrap();
    assert_eq!(
        hb_with_human["overlaps"],
        json!([{
            "task_id": task_human,
            "title": "대표 검토 작업",
            "assignee_name": "대표",
            "branch": "feat/human-review",
        }])
    );
    assert_eq!(
        hb_with_human["overlap_notice"],
        json!("대표가 같은 영역에서 '대표 검토 작업'를 하고 있어요. 고칠 파일이 겹치지 않는지 먼저 확인하세요.")
    );

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn area_reject_restore_and_approve_clears_rejection() {
    let pw_hash = crate::auth::hash_password_with_iterations("area-reject-secret", 1_000);
    let auth = AuthConfig {
        mode: AuthMode::Password,
        admin_user: "admin".to_string(),
        admin_password_hash: Some(pw_hash),
        session_secret: "area-reject-test-session-secret-0123456789".to_string(),
        session_ttl_sec: 3600,
        ..AuthConfig::default()
    };
    let (handle, dir) = start_test_server_with_auth(true, auth);
    let base = format!("http://{}", handle.addr());

    let (s_login, set_cookie, login) = http_json_with_headers(
        "POST",
        &format!("{base}/api/auth/login"),
        Some(json!({"username": "admin", "password": "area-reject-secret"})),
        &[],
    );
    assert_eq!(s_login, 200, "{login:?}");
    let cookie = set_cookie
        .expect("login must set a session cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let human_headers = [("Cookie", cookie.as_str())];

    // Enroll a machine device token to confirm non-owner callers are denied.
    let (s, _, enroll_code) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/enroll-token"),
        Some(json!({"os": "macos", "display_name": "area-reject-machine"})),
        &human_headers,
    );
    assert_eq!(s, 201, "{enroll_code:?}");
    let code = enroll_code["code"].as_str().unwrap().to_string();
    let (s, _, enrolled) = http_json_with_headers(
        "POST",
        &format!("{base}/api/devices/enroll"),
        Some(json!({"code": code, "host_id": "area-reject-machine"})),
        &[],
    );
    assert_eq!(s, 201, "{enrolled:?}");
    let device_hdr = format!("Bearer {}", enrolled["token"].as_str().unwrap());
    let device_headers = [("Authorization", device_hdr.as_str())];

    // Create a project and unapproved area as the owner.
    let (s, _, proj) = http_json_with_headers(
        "POST",
        &format!("{base}/api/projects"),
        Some(json!({
            "project_id": "reject-proj",
            "name": "Reject Proj",
            "repo": "acme/reject-proj"
        })),
        &human_headers,
    );
    assert_eq!(s, 201, "{proj:?}");

    let area_id = "proposed-ui";
    let (s, _, created) = http_json_with_headers(
        "POST",
        &format!("{base}/api/areas"),
        Some(json!({
            "project_id": "reject-proj",
            "area_id": area_id,
            "name": "Proposed UI",
            "scope_globs": ["web/**"],
            "branch": "area/proposed-ui"
        })),
        &human_headers,
    );
    assert_eq!(s, 201, "{created:?}");

    // Anonymous and machine callers are denied on both reject and restore (matching approve).
    for endpoint in ["reject", "restore"] {
        let (s_anon, _, _) = http_json_with_headers(
            "POST",
            &format!("{base}/api/areas/{area_id}/{endpoint}"),
            Some(json!({})),
            &[],
        );
        assert_eq!(s_anon, 401, "anonymous {endpoint} must be 401");

        let (s_machine, _, _) = http_json_with_headers(
            "POST",
            &format!("{base}/api/areas/{area_id}/{endpoint}"),
            Some(json!({})),
            &device_headers,
        );
        assert_eq!(s_machine, 401, "machine {endpoint} must be 401");
    }

    // Missing area maps to 404.
    let (s_nf_rej, _, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/areas/missing-area/reject"),
        Some(json!({"reason": "nope"})),
        &human_headers,
    );
    assert_eq!(s_nf_rej, 404);
    let (s_nf_res, _, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/areas/missing-area/restore"),
        Some(json!({})),
        &human_headers,
    );
    assert_eq!(s_nf_res, 404);

    let sse_rx = handle.bus().subscribe();
    let recv_reason = |expected: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if let Ok(frame) = sse_rx.recv_timeout(Duration::from_millis(200)) {
                if frame.contains(expected) {
                    assert!(
                        frame.contains("event: update"),
                        "expected SSE update event: {frame}"
                    );
                    return;
                }
            }
        }
        panic!("timed out waiting for SSE event with reason {expected}");
    };

    // Reject with reason (rejected_by defaults to authenticated owner user "admin").
    let (s, _, rejected) = http_json_with_headers(
        "POST",
        &format!("{base}/api/areas/{area_id}/reject"),
        Some(json!({"reason": "범위가 너무 넓음"})),
        &human_headers,
    );
    assert_eq!(s, 200, "{rejected:?}");
    assert_eq!(rejected["rejected_by"], "admin");
    assert!(rejected["rejected_at"].is_number(), "{rejected:?}");
    assert_eq!(rejected["rejected_reason"], "범위가 너무 넓음");
    recv_reason("area_rejected");

    // Restore clears rejection metadata back to null.
    let (s, _, restored) = http_json_with_headers(
        "POST",
        &format!("{base}/api/areas/{area_id}/restore"),
        Some(json!({})),
        &human_headers,
    );
    assert_eq!(s, 200, "{restored:?}");
    assert!(restored["rejected_by"].is_null(), "{restored:?}");
    assert!(restored["rejected_at"].is_null(), "{restored:?}");
    assert!(restored["rejected_reason"].is_null(), "{restored:?}");
    recv_reason("area_restored");

    // Reject again without reason, then approve -> clears rejection metadata.
    let (s, _, rejected2) = http_json_with_headers(
        "POST",
        &format!("{base}/api/areas/{area_id}/reject"),
        Some(json!({"rejected_by": "owner"})),
        &human_headers,
    );
    assert_eq!(s, 200, "{rejected2:?}");
    assert_eq!(rejected2["rejected_by"], "owner");
    assert!(rejected2["rejected_reason"].is_null(), "{rejected2:?}");

    let (s, _, approved) = http_json_with_headers(
        "POST",
        &format!("{base}/api/areas/{area_id}/approve"),
        Some(json!({"approved_by": "admin"})),
        &human_headers,
    );
    assert_eq!(s, 200, "{approved:?}");
    assert_eq!(approved["approved_by"], "admin");
    assert!(approved["rejected_by"].is_null(), "{approved:?}");
    assert!(approved["rejected_at"].is_null(), "{approved:?}");
    assert!(approved["rejected_reason"].is_null(), "{approved:?}");

    // Rejecting an already-approved area returns 409 Conflict.
    let (s_conflict, _, conflict_body) = http_json_with_headers(
        "POST",
        &format!("{base}/api/areas/{area_id}/reject"),
        Some(json!({"reason": "too late"})),
        &human_headers,
    );
    assert_eq!(s_conflict, 409, "{conflict_body:?}");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rest_heartbeat_and_ack_endpoint_deliver_notes_skip_worklog_self_and_publish_sse() {
    let (handle, dir) = start_test_server(false);
    let addr = handle.addr();
    let base = format!("http://{addr}");
    let add_task = hub_with_docs_area(&base);
    let task_id = add_task(json!({"title": "노트 전달 테스트"}));

    // Subscribe to live SSE stream before triggering note delivery & ack.
    let mut sse_conn = TcpStream::connect(addr).expect("connect SSE");
    sse_conn
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    sse_conn
        .write_all(b"GET /api/team/stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    sse_conn.flush().unwrap();
    let mut sse_reader = BufReader::new(sse_conn);
    for _ in 0..30 {
        let mut line = String::new();
        sse_reader.read_line(&mut line).unwrap();
        if line == ": connected\n" {
            break;
        }
    }

    let owner = McpAgent::connect(&base, "owner-mac");
    let other = McpAgent::connect(&base, "other-a1");
    let _ = owner.call("claim_task", json!({"task_id": task_id})).unwrap();

    // Seed comments: 1 eligible human comment, 1 worklog (skip), 1 self-comment (skip), 1 blocker (eligible).
    let (s, note_human) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/comments"),
        Some(json!({"author": "human", "body": "우선 순위 확인", "entry_kind": "comment"})),
        None,
    );
    assert_eq!(s, 201, "{note_human:?}");
    let note_human_id = note_human["comment_id"].as_str().unwrap().to_string();

    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/comments"),
        Some(json!({"author": "human", "body": "내부 로그", "entry_kind": "worklog"})),
        None,
    );
    assert_eq!(s, 201);

    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/comments"),
        Some(json!({"author": owner.host_id, "body": "내 메모", "entry_kind": "comment"})),
        None,
    );
    assert_eq!(s, 201);

    let (s, note_blocker) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/comments"),
        Some(json!({"author": other.host_id, "body": "의존성 막힘", "entry_kind": "blocker"})),
        None,
    );
    assert_eq!(s, 201, "{note_blocker:?}");
    let note_blocker_id = note_blocker["comment_id"].as_str().unwrap().to_string();

    // Unassigned agent heartbeat must NOT steal pending notes.
    let other_auth = format!("Bearer {}", other.token);
    let (s, _, hb_other) = http_json_with_headers(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": task_id})),
        &[("Authorization", &other_auth)],
    );
    assert_eq!(s, 200, "{hb_other:?}");
    assert_eq!(hb_other["pending_notes"], json!([]));

    // Assigned owner heartbeat receives only the 2 eligible notes in FIFO order.
    let owner_auth = format!("Bearer {}", owner.token);
    let (s, _, hb1) = http_json_with_headers(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": task_id})),
        &[("Authorization", &owner_auth)],
    );
    assert_eq!(s, 200, "{hb1:?}");
    let notes = hb1["pending_notes"].as_array().expect("pending_notes array");
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!(notes[0]["comment_id"], note_human_id);
    assert_eq!(notes[0]["delivery_status"], "delivered");
    assert_eq!(notes[0]["delivered_to"], owner.host_id);
    assert!(notes[0]["delivered_at"].as_i64().is_some());
    assert!(notes[0]["read_at"].is_null());
    assert_eq!(notes[1]["comment_id"], note_blocker_id);
    assert_eq!(notes[1]["delivery_status"], "delivered");

    // Second heartbeat returns empty pending_notes.
    let (s, _, hb2) = http_json_with_headers(
        "POST",
        &format!("{base}/heartbeat"),
        Some(json!({"task_id": task_id})),
        &[("Authorization", &owner_auth)],
    );
    assert_eq!(s, 200, "{hb2:?}");
    assert_eq!(hb2["pending_notes"], json!([]));

    // Invalid ack payload returns 400.
    let (s, bad_ack) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/comments/ack"),
        Some(json!({"comment_ids": "not-an-array"})),
        None,
    );
    assert_eq!(s, 400, "{bad_ack:?}");

    // Ack via REST endpoint marks delivered_at/read_at and keeps monotonicity on repeat.
    let (s, ack1) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/comments/ack"),
        Some(json!({"comment_ids": [note_human_id], "reader_host_id": owner.host_id})),
        None,
    );
    assert_eq!(s, 200, "{ack1:?}");
    assert_eq!(ack1["ok"], true);
    let first_row = &ack1["acked"][0];
    assert_eq!(first_row["comment_id"], note_human_id);
    assert_eq!(first_row["delivery_status"], "read");
    assert_eq!(first_row["read_by"], owner.host_id);
    let first_delivered_at = first_row["delivered_at"].as_i64().unwrap();
    let first_read_at = first_row["read_at"].as_i64().unwrap();

    // Repeat ack from a different reader must NOT overwrite existing timestamps or read_by.
    let (s, ack2) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/comments/ack"),
        Some(json!({"comment_ids": [note_human_id], "reader_host_id": other.host_id})),
        None,
    );
    assert_eq!(s, 200, "{ack2:?}");
    let repeat_row = &ack2["acked"][0];
    assert_eq!(repeat_row["delivered_at"].as_i64(), Some(first_delivered_at));
    assert_eq!(repeat_row["read_at"].as_i64(), Some(first_read_at));
    assert_eq!(repeat_row["read_by"], owner.host_id);

    // Collect SSE lines and verify both delivery and ack events were published.
    let mut saw_delivered = false;
    let mut saw_acked = false;
    for _ in 0..80 {
        let mut line = String::new();
        match sse_reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if line.contains("\"reason\":\"task_notes_delivered\"") {
                    saw_delivered = true;
                }
                if line.contains("\"reason\":\"task_notes_acked\"") {
                    saw_acked = true;
                }
                if saw_delivered && saw_acked {
                    break;
                }
            }
        }
    }
    assert!(saw_delivered, "expected task_notes_delivered SSE event");
    assert!(saw_acked, "expected task_notes_acked SSE event");

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_heartbeat_delivers_pending_notes_and_acks_via_heartbeat() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());
    let add_task = hub_with_docs_area(&base);
    let task_id = add_task(json!({"title": "MCP 노트 전달 테스트"}));

    let claude = McpAgent::connect(&base, "claude-mac");
    let _ = claude.call("claim_task", json!({"task_id": task_id})).unwrap();

    // Add 1 decision note (eligible), 1 self-comment (skip), 1 worklog (skip).
    let (s, decision_note) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/comments"),
        Some(json!({"author": "human", "body": "방식 A로 진행", "entry_kind": "decision"})),
        None,
    );
    assert_eq!(s, 201, "{decision_note:?}");
    let decision_id = decision_note["comment_id"].as_str().unwrap().to_string();

    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/comments"),
        Some(json!({"author": claude.host_id, "body": "내가 쓴 코멘트", "entry_kind": "comment"})),
        None,
    );
    assert_eq!(s, 201);

    let (s, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{task_id}/comments"),
        Some(json!({"author": "human", "body": "작업 로그", "entry_kind": "worklog"})),
        None,
    );
    assert_eq!(s, 201);

    // First MCP heartbeat receives only the human decision note.
    let hb1 = claude.call("heartbeat", json!({"task_id": task_id})).unwrap();
    let notes = hb1["pending_notes"].as_array().expect("pending_notes array");
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0]["comment_id"], decision_id);
    assert_eq!(notes[0]["delivery_status"], "delivered");

    // Second MCP heartbeat acknowledges the delivered note via ack_comment_ids.
    let hb2 = claude
        .call(
            "heartbeat",
            json!({"task_id": task_id, "ack_comment_ids": [decision_id]}),
        )
        .unwrap();
    assert_eq!(hb2["pending_notes"], json!([]));

    let conn = db::connect(&dir.join("teamd.db")).unwrap();
    let (delivered_at, read_at, read_by): (Option<i64>, Option<i64>, Option<String>) = conn
        .query_row(
            "SELECT delivered_at, read_at, read_by FROM task_comments WHERE comment_id = ?1",
            [&decision_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert!(delivered_at.is_some());
    assert!(read_at.is_some());
    assert_eq!(read_by.as_deref(), Some(claude.host_id.as_str()));

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn push_config_defaults_disabled_and_never_exposes_private_key() {
    let (handle, dir) = start_test_server(false);
    let base = format!("http://{}", handle.addr());

    let (status, _, body) =
        http_json_with_headers("GET", &format!("{base}/api/push/config"), None, &[]);
    assert_eq!(status, 200);
    assert_eq!(body["enabled"], json!(false));
    assert!(body["public_key"].is_null());
    assert_eq!(body["subject"], json!(push::DEFAULT_VAPID_SUBJECT));
    assert!(body.get("private_key").is_none());

    // Ensure `VapidConfig` debug formatting never leaks a secret key.
    let debug_str = format!("{:?}", push::VapidConfig::from_env());
    assert!(!debug_str.contains("PRIVATE"));

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn push_subscriptions_and_prefs_require_auth_and_roundtrip_for_person_session() {
    let mut auth = AuthConfig::default();
    auth.mode = crate::auth::AuthMode::Password;
    auth.admin_password_hash = Some(crate::auth::hash_password_with_iterations(
        "pw-test-push",
        1_000,
    ));
    let (handle, dir) = start_test_server_with_auth(false, auth);
    let base = format!("http://{}", handle.addr());

    // Unauthenticated callers are rejected on every mutable/private push route.
    let (st_sub_post, _, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/push/subscriptions"),
        Some(json!({
            "endpoint": "https://push.example/unauth",
            "p256dh": "pub",
            "auth": "sec",
        })),
        &[],
    );
    assert_eq!(st_sub_post, 401);

    let (st_sub_del, _, _) = http_json_with_headers(
        "DELETE",
        &format!("{base}/api/push/subscriptions?endpoint=https://push.example/unauth"),
        None,
        &[],
    );
    assert_eq!(st_sub_del, 401);

    let (st_prefs_get, _, _) =
        http_json_with_headers("GET", &format!("{base}/api/push/prefs"), None, &[]);
    assert_eq!(st_prefs_get, 401);

    let (st_prefs_post, _, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/push/prefs"),
        Some(json!({"enabled": false})),
        &[],
    );
    assert_eq!(st_prefs_post, 401);

    // Provision a person session cookie directly via core DB helpers.
    let (person_id, session_token) = {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        let pid = format!("p-push-{}", db::now_ms());
        conn.execute(
            "INSERT INTO people (person_id, display_name, status, created_at)
             VALUES (?1, 'Push Tester', 'active', 1)",
            [&pid],
        )
        .unwrap();
        let (tok, _) = db::create_person_session(&conn, &pid, db::now_ms()).unwrap();
        (pid, tok)
    };
    let cookie_header = format!("{ME_SESSION_COOKIE_NAME}={session_token}");
    let auth_headers = [("Cookie", cookie_header.as_str())];

    // Upsert subscription using browser `PushSubscription.toJSON()` keys shape.
    let endpoint_a = "https://push.example/sub-a";
    let (st, _, created) = http_json_with_headers(
        "POST",
        &format!("{base}/api/push/subscriptions"),
        Some(json!({
            "endpoint": endpoint_a,
            "keys": { "p256dh": "p256dh-a", "auth": "auth-a" },
            "user_agent": "TestBrowser/1.0",
        })),
        &auth_headers,
    );
    assert_eq!(st, 200);
    assert_eq!(created["ok"], json!(true));
    assert_eq!(created["subscription"]["endpoint"], json!(endpoint_a));
    assert_eq!(created["subscription"]["person_id"], json!(person_id));

    // Delete via query param (true once, false on repeat).
    let (st, _, del1) = http_json_with_headers(
        "DELETE",
        &format!("{base}/api/push/subscriptions?endpoint={endpoint_a}"),
        None,
        &auth_headers,
    );
    assert_eq!(st, 200);
    assert_eq!(del1["deleted"], json!(true));

    let (st, _, del2) = http_json_with_headers(
        "DELETE",
        &format!("{base}/api/push/subscriptions?endpoint={endpoint_a}"),
        None,
        &auth_headers,
    );
    assert_eq!(st, 200);
    assert_eq!(del2["deleted"], json!(false));

    // Upsert using flat shape and delete via JSON body.
    let endpoint_b = "https://push.example/sub-b";
    let (st, _, _) = http_json_with_headers(
        "POST",
        &format!("{base}/api/push/subscriptions"),
        Some(json!({
            "endpoint": endpoint_b,
            "p256dh": "p256dh-b",
            "auth": "auth-b",
        })),
        &auth_headers,
    );
    assert_eq!(st, 200);

    let (st, _, del_body) = http_json_with_headers(
        "DELETE",
        &format!("{base}/api/push/subscriptions"),
        Some(json!({ "endpoint": endpoint_b })),
        &auth_headers,
    );
    assert_eq!(st, 200);
    assert_eq!(del_body["deleted"], json!(true));

    // Read default prefs, update, and verify persistence.
    let (st, _, prefs0) =
        http_json_with_headers("GET", &format!("{base}/api/push/prefs"), None, &auth_headers);
    assert_eq!(st, 200);
    assert_eq!(prefs0["principal_key"], json!(format!("person:{person_id}")));
    assert_eq!(prefs0["enabled"], json!(true));
    assert!(prefs0["quiet_start_hour"].is_null());
    assert!(prefs0["quiet_end_hour"].is_null());

    let (st, _, prefs1) = http_json_with_headers(
        "POST",
        &format!("{base}/api/push/prefs"),
        Some(json!({
            "enabled": true,
            "quiet_start_hour": 22,
            "quiet_end_hour": 7,
        })),
        &auth_headers,
    );
    assert_eq!(st, 200);
    assert_eq!(prefs1["quiet_start_hour"], json!(22));
    assert_eq!(prefs1["quiet_end_hour"], json!(7));

    let (st, _, prefs2) =
        http_json_with_headers("GET", &format!("{base}/api/push/prefs"), None, &auth_headers);
    assert_eq!(st, 200);
    assert_eq!(prefs2["quiet_start_hour"], json!(22));
    assert_eq!(prefs2["quiet_end_hour"], json!(7));

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn push_neutral_payload_respects_quiet_hours_and_dedup() {
    let dir = std::env::temp_dir().join(format!(
        "teamd-push-helper-{}-{}",
        std::process::id(),
        db::now_ms()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let conn = db::connect(&dir.join("teamd.db")).unwrap();
    db::init_db(&conn).unwrap();

    let principal = "person:p-helper";
    let task_id = "T-push-1";
    let kind = "approval_needed";

    // Default prefs allow neutral push payload with expected Korean copy.
    let payload = push::prepare_urgent_push_payload(&conn, principal, task_id, kind, 14)
        .unwrap()
        .expect("should allow push before quiet hours or dedup");
    assert_eq!(payload.body, "확인할 일이 생겼어요");

    // Wrap-around quiet hours (22..7) suppress late night and early morning.
    db::set_push_prefs(&conn, principal, true, Some(22), Some(7)).unwrap();
    assert!(
        push::prepare_urgent_push_payload(&conn, principal, task_id, kind, 23)
            .unwrap()
            .is_none()
    );
    assert!(
        push::prepare_urgent_push_payload(&conn, principal, task_id, kind, 6)
            .unwrap()
            .is_none()
    );
    assert!(
        push::prepare_urgent_push_payload(&conn, principal, task_id, kind, 10)
            .unwrap()
            .is_some()
    );

    // Dedup suppresses repeated alert for the same (principal, task_id, event_kind).
    assert!(db::record_push_sent(&conn, principal, task_id, kind, db::now_ms()).unwrap());
    assert!(
        push::prepare_urgent_push_payload(&conn, principal, task_id, kind, 10)
            .unwrap()
            .is_none()
    );

    // Disabled prefs suppress even a brand new event.
    db::set_push_prefs(&conn, principal, false, None, None).unwrap();
    assert!(
        push::prepare_urgent_push_payload(&conn, principal, task_id, "other_kind", 10)
            .unwrap()
            .is_none()
    );

    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}
