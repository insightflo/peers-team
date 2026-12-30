use super::*;
use std::time::Duration;

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(5))
        .build()
}

fn http_json(
    method: &str,
    url: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> (u16, Option<String>, Value) {
    let mut req = agent().request(method, url);
    for (k, v) in headers {
        req = req.set(k, v);
    }
    let resp = match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    };
    let r = match resp {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("HTTP {method} {url} failed: {e}"),
    };
    let status = r.status();
    let replay = r.header("x-idempotent-replay").map(str::to_string);
    let text = r.into_string().unwrap_or_default();
    let val = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
    (status, replay, val)
}

fn start_test_hub() -> (PathBuf, String, ServerHandle) {
    let dir = std::env::temp_dir().join(format!(
        "teamd_ux_p0_w2_{}_{}",
        std::process::id(),
        db::new_id("H")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("teamd.db");
    let conn = db::connect(&db_path).unwrap();
    db::init_db(&conn).unwrap();
    seed::seed_demo_data(&conn, false).unwrap();
    drop(conn);

    let server = TeamServer::bind(ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        db_path,
        seed: true,
        evidence_dir: dir.join("evidence"),
        public_url: Some("https://team.example.test".to_string()),
        watchdog_sec: 0,
        github_sync_sec: 0,
        ..ServerConfig::default()
    })
    .expect("bind server");
    let handle = server.serve_in_background();
    let base = format!("http://127.0.0.1:{}", handle.addr.port());
    (dir, base, handle)
}

fn issue_owner_browser_cookie(dir: &std::path::Path) -> String {
    let conn = db::connect(&dir.join("teamd.db")).unwrap();
    let secret = format!("{CREDENTIAL_PREFIX}{}", generate_random_hex(32));
    let secret_hash = db::hash_token(&secret);
    db::insert_access_credential(
        &conn,
        &format!("cred-{}", generate_random_hex(8)),
        "browser_session",
        "owner-test",
        "127.0.0.1",
        &secret_hash,
        None,
        false,
        None,
    )
    .unwrap();
    db::set_require_sign_in(&conn, true).unwrap();
    format!("{SESSION_COOKIE_NAME}={secret}")
}

#[test]
fn p0_303_member_check_approve_return_and_feedback_flow() {
    let (dir, base, handle) = start_test_hub();
    let owner_cookie = issue_owner_browser_cookie(&dir);
    let owner_hdrs = [
        ("Cookie", owner_cookie.as_str()),
        ("Sec-Fetch-Site", "same-origin"),
        ("Origin", base.as_str()),
    ];

    // Invite member + redeem device (issues both agent bearer token and /me web session cookie).
    let (s, _, inv) = http_json(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({"display_name": "서연", "project_ids": ["peers-bridge"]})),
        &owner_hdrs,
    );
    assert_eq!(s, 201, "{inv:?}");
    let person_id = inv["person_id"].as_str().unwrap().to_string();
    let code = inv["code"].as_str().unwrap().to_string();

    let redeem = agent()
        .post(&format!("{base}/join/redeem"))
        .set("Accept", "application/json")
        .send_json(json!({"code": code, "computer_name": "서연 맥북"}))
        .unwrap();
    assert_eq!(redeem.status(), 201);
    let me_cookie = redeem
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let redeem_val: Value = redeem.into_json().unwrap();
    let dev_token = redeem_val["token"].as_str().unwrap().to_string();
    let dev_auth = format!("Bearer {dev_token}");

    // Owner creates task assigned to 서연 in running.
    let (s, _, task) = http_json(
        "POST",
        &format!("{base}/api/tasks"),
        Some(json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "온보딩 문구 수정",
            "status": "running",
            "assignee_kind": "human",
            "assignee_person_id": person_id,
        })),
        &owner_hdrs,
    );
    assert_eq!(s, 201, "{task:?}");
    let tid = task["task_id"].as_str().unwrap().to_string();

    // Member clicks "다 했어요" (running -> verifying via /api/me/tasks/{id}/status).
    let me_hdrs = [
        ("Cookie", me_cookie.as_str()),
        ("Origin", base.as_str()),
        ("Sec-Fetch-Site", "same-origin"),
    ];
    let (s, _, done_res) = http_json(
        "POST",
        &format!("{base}/api/me/tasks/{tid}/status"),
        Some(json!({"status": "verifying"})),
        &me_hdrs,
    );
    assert_eq!(s, 200, "{done_res:?}");

    // Owner inbox shows "<name>님이 다 했대요" + meta.me_done=true, meta.member_name="서연".
    let (s, _, inbox) = http_json(
        "GET",
        &format!("{base}/api/inbox?project_id=peers-bridge"),
        None,
        &owner_hdrs,
    );
    assert_eq!(s, 200, "{inbox:?}");
    let mc = inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "member_check" && i["ref_id"] == tid)
        .expect("member_check inbox item");
    assert!(mc["subtitle"].as_str().unwrap().contains("서연님이 다 했대요"));
    assert_eq!(mc["meta"]["me_done"], true);
    assert_eq!(mc["meta"]["member_name"], "서연");

    // Security: device token, /api/me cookie, and missing Sec-Fetch-Site/Origin are REJECTED.
    let (s_dev_app, _, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{tid}/member-check/approve"),
        Some(json!({})),
        &[("Authorization", dev_auth.as_str())],
    );
    assert!(matches!(s_dev_app, 401 | 403), "got {s_dev_app}");

    let (s_dev_ret, _, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{tid}/member-check/return"),
        Some(json!({"note": "hack"})),
        &[("Authorization", dev_auth.as_str())],
    );
    assert!(matches!(s_dev_ret, 401 | 403), "got {s_dev_ret}");

    let (s_me_app, _, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{tid}/member-check/approve"),
        Some(json!({})),
        &me_hdrs,
    );
    assert!(matches!(s_me_app, 401 | 403), "got {s_me_app}");

    let (s_no_hdr, _, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{tid}/member-check/approve"),
        Some(json!({})),
        &[("Cookie", owner_cookie.as_str())],
    );
    assert_eq!(s_no_hdr, 403, "missing Origin/Sec-Fetch-Site must be 403");

    // Blank note on return -> 400 "고칠 점을 한 줄 적어 주세요."
    let (s_blank, _, blank_res) = http_json(
        "POST",
        &format!("{base}/api/tasks/{tid}/member-check/return"),
        Some(json!({"note": "   "})),
        &owner_hdrs,
    );
    assert_eq!(s_blank, 400, "{blank_res:?}");
    assert_eq!(blank_res["error"], "고칠 점을 한 줄 적어 주세요.");

    // Owner returns task with note -> verifying -> running, keeps assignee, records audit + comment.
    let (s_ret, _, ret_res) = http_json(
        "POST",
        &format!("{base}/api/tasks/{tid}/member-check/return"),
        Some(json!({"note": "두 번째 문단 오타만 고쳐 주세요."})),
        &owner_hdrs,
    );
    assert_eq!(s_ret, 200, "{ret_res:?}");
    assert_eq!(ret_res["task"]["status"], "running");
    assert_eq!(ret_res["task"]["assignee_kind"], "human");
    assert_eq!(ret_res["task"]["assignee_person_id"], person_id);
    assert_eq!(ret_res["comment"]["evidence_ref"], "member_check_return");

    // Verify task_audit detail.via == "owner_return" and detail.reason == note.
    {
        let conn = db::connect(&dir.join("teamd.db")).unwrap();
        let (via, reason): (String, String) = conn
            .query_row(
                "SELECT json_extract(detail, '$.via'), json_extract(detail, '$.reason')
                 FROM task_audit
                 WHERE task_id = ?1 AND event = 'transition'
                   AND json_extract(detail, '$.to') = 'running'
                 ORDER BY seq DESC LIMIT 1",
                [&tid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(via, "owner_return");
        assert_eq!(reason, "두 번째 문단 오타만 고쳐 주세요.");
    }

    // GET /api/me/tasks and GET /api/me/tasks/{id} surface return_feedback!
    let (s_list, _, me_list) = http_json(
        "GET",
        &format!("{base}/api/me/tasks"),
        None,
        &[("Cookie", me_cookie.as_str())],
    );
    assert_eq!(s_list, 200);
    let list_task = me_list["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task_id"] == tid)
        .unwrap();
    assert_eq!(
        list_task["return_feedback"]["note"],
        "두 번째 문단 오타만 고쳐 주세요."
    );
    assert!(list_task["return_feedback"]["by"].as_str().is_some());
    assert!(list_task["return_feedback"]["at"].as_i64().is_some());

    let (s_det, _, me_det) = http_json(
        "GET",
        &format!("{base}/api/me/tasks/{tid}"),
        None,
        &[("Cookie", me_cookie.as_str())],
    );
    assert_eq!(s_det, 200);
    assert_eq!(
        me_det["task"]["return_feedback"]["note"],
        "두 번째 문단 오타만 고쳐 주세요."
    );

    // Member re-clicks "다 했어요" -> return_feedback clears.
    let (s, _, _) = http_json(
        "POST",
        &format!("{base}/api/me/tasks/{tid}/status"),
        Some(json!({"status": "verifying"})),
        &me_hdrs,
    );
    assert_eq!(s, 200);
    let (_, _, me_det2) = http_json(
        "GET",
        &format!("{base}/api/me/tasks/{tid}"),
        None,
        &[("Cookie", me_cookie.as_str())],
    );
    assert!(me_det2["task"].get("return_feedback").is_none());

    // Owner clicks "확인했어요" -> verifying -> human_closed (owner_approved_member_done).
    let (s_app, _, app_res) = http_json(
        "POST",
        &format!("{base}/api/tasks/{tid}/member-check/approve"),
        Some(json!({})),
        &owner_hdrs,
    );
    assert_eq!(s_app, 200, "{app_res:?}");
    assert_eq!(app_res["task"]["status"], "human_closed");
    assert_eq!(app_res["task"]["close_reason"], "owner_approved_member_done");

    // Re-approving a closed task -> 409 Conflict.
    let (s_dup, _, _) = http_json(
        "POST",
        &format!("{base}/api/tasks/{tid}/member-check/approve"),
        Some(json!({})),
        &owner_hdrs,
    );
    assert_eq!(s_dup, 409);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn p0_901_idempotency_across_all_5_creation_endpoints_and_invite_secret_redaction() {
    let (dir, base, handle) = start_test_hub();
    let owner_cookie = issue_owner_browser_cookie(&dir);
    let owner_hdrs = [
        ("Cookie", owner_cookie.as_str()),
        ("Sec-Fetch-Site", "same-origin"),
        ("Origin", base.as_str()),
    ];

    // 1. POST /api/projects (Idempotency-Key header)
    let p_payload = json!({"project_id": "idem-proj", "repo": "acme/idem-proj", "name": "Idem"});
    let p_hdrs = [
        ("Cookie", owner_cookie.as_str()),
        ("Sec-Fetch-Site", "same-origin"),
        ("Origin", base.as_str()),
        ("Idempotency-Key", "proj-k1"),
    ];
    let (s1, r1, p1) = http_json("POST", &format!("{base}/api/projects"), Some(p_payload.clone()), &p_hdrs);
    let (s2, r2, p2) = http_json("POST", &format!("{base}/api/projects"), Some(p_payload), &p_hdrs);
    assert_eq!(s1, 201);
    assert!(r1.is_none());
    assert_eq!(s2, 201);
    assert_eq!(r2.as_deref(), Some("true"));
    assert_eq!(p1["project"]["project_id"], p2["project"]["project_id"]);
    let (sc, _, _) = http_json(
        "POST",
        &format!("{base}/api/projects"),
        Some(json!({"project_id": "idem-other", "repo": "acme/idem-other"})),
        &p_hdrs,
    );
    assert_eq!(sc, 409);

    // 2. POST /api/milestones (X-Idempotency-Key header)
    let m_payload = json!({"project_id": "idem-proj", "title": "M1", "goal_criteria": "ship"});
    let m_hdrs = [
        ("Cookie", owner_cookie.as_str()),
        ("Sec-Fetch-Site", "same-origin"),
        ("Origin", base.as_str()),
        ("X-Idempotency-Key", "ms-k1"),
    ];
    let (s1, r1, m1) = http_json("POST", &format!("{base}/api/milestones"), Some(m_payload.clone()), &m_hdrs);
    let (s2, r2, m2) = http_json("POST", &format!("{base}/api/milestones"), Some(m_payload), &m_hdrs);
    assert_eq!(s1, 201);
    assert!(r1.is_none());
    assert_eq!(s2, 201);
    assert_eq!(r2.as_deref(), Some("true"));
    assert_eq!(m1["milestone_id"], m2["milestone_id"]);

    // 3. POST /api/tasks (body idempotency_key + default "전체" area)
    let t_payload = json!({"project_id": "idem-proj", "title": "Task 1", "idempotency_key": "task-k1"});
    let (s1, r1, t1) = http_json("POST", &format!("{base}/api/tasks"), Some(t_payload.clone()), &owner_hdrs);
    let (s2, r2, t2) = http_json("POST", &format!("{base}/api/tasks"), Some(t_payload), &owner_hdrs);
    assert_eq!(s1, 201, "{t1:?}");
    assert!(r1.is_none());
    assert_eq!(s2, 201);
    assert_eq!(r2.as_deref(), Some("true"));
    assert_eq!(t1["task_id"], t2["task_id"]);
    assert_eq!(t1["area_name"], "전체");

    // 4. POST /api/threads
    let th_payload = json!({"project_id": "idem-proj", "kind": "risk", "title": "Risk 1", "idempotency_key": "thr-k1"});
    let (s1, r1, th1) = http_json("POST", &format!("{base}/api/threads"), Some(th_payload.clone()), &owner_hdrs);
    let (s2, r2, th2) = http_json("POST", &format!("{base}/api/threads"), Some(th_payload), &owner_hdrs);
    assert_eq!(s1, 201, "{th1:?}");
    assert!(r1.is_none());
    assert_eq!(s2, 201);
    assert_eq!(r2.as_deref(), Some("true"));
    assert_eq!(th1["thread_id"], th2["thread_id"]);

    // 5. POST /api/people/invite — secret code/join_url MUST NOT be stored or replayed!
    let i_payload = json!({"display_name": "지훈", "project_ids": ["idem-proj"]});
    let i_hdrs = [
        ("Cookie", owner_cookie.as_str()),
        ("Sec-Fetch-Site", "same-origin"),
        ("Origin", base.as_str()),
        ("Idempotency-Key", "inv-k1"),
    ];
    let (s1, r1, i1) = http_json("POST", &format!("{base}/api/people/invite"), Some(i_payload.clone()), &i_hdrs);
    assert_eq!(s1, 201, "{i1:?}");
    assert!(r1.is_none());
    let raw_code = i1["code"].as_str().unwrap().to_string();
    let raw_join_url = i1["join_url"].as_str().unwrap().to_string();
    assert!(!raw_code.is_empty());

    let (s2, r2, i2) = http_json("POST", &format!("{base}/api/people/invite"), Some(i_payload), &i_hdrs);
    assert_eq!(s2, 201, "{i2:?}");
    assert_eq!(r2.as_deref(), Some("true"));
    assert_eq!(i2["person_id"], i1["person_id"]);
    assert_eq!(i2["idempotent"], true);
    assert_eq!(i2["code_already_issued"], true);
    assert!(i2.get("code").is_none(), "replay must NOT expose code: {i2:?}");
    assert!(i2.get("join_url").is_none(), "replay must NOT expose join_url: {i2:?}");

    let conn = db::connect(&dir.join("teamd.db")).unwrap();
    let stored_json: String = conn
        .query_row(
            "SELECT response_json FROM idempotency_keys WHERE key = 'inv-k1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!stored_json.contains(&raw_code), "plaintext invite code leaked in DB");
    assert!(!stored_json.contains(&raw_join_url), "join_url leaked in DB");

    // Verify conflict returns 409.
    let (sc, _, _) = http_json(
        "POST",
        &format!("{base}/api/people/invite"),
        Some(json!({"display_name": "다른사람", "project_ids": ["idem-proj"]})),
        &i_hdrs,
    );
    assert_eq!(sc, 409);

    handle.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn p0_702_next_tasks_sorting_respects_mine_priority_sort_order_due_created() {
    let conn = Connection::open_in_memory().unwrap();
    db::init_db(&conn).unwrap();
    db::create_project(
        &conn,
        &json!({"project_id": "sort-p", "repo": "acme/sort-p"}),
    )
    .unwrap();
    db::create_device(
        &conn,
        &json!({"host_id": "mac", "display_name": "Mac", "token_hash": db::hash_token("t1")}),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO members (peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at)
         VALUES ('mac-coder', 'mac', 'claude', 'Claude', 'coder', '[]', 10, 1, 1000)",
        [],
    )
    .unwrap();

    let mk = |id: &str, prio: &str, sort_order: i64, due_at: Option<i64>, created_at: i64, assignee: Option<&str>| {
        db::create_task(
            &conn,
            &json!({
                "task_id": id,
                "project_id": "sort-p",
                "title": id,
                "priority": prio,
                "sort_order": sort_order,
                "due_at": due_at,
                "assignee_id": assignee,
            }),
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET created_at = ?1 WHERE task_id = ?2",
            rusqlite::params![created_at, id],
        )
        .unwrap();
    };

    mk("T-MINE-P2", "P2", 0, None, 100, Some("mac-coder"));
    mk("T-P0", "P0", 0, None, 200, None);
    mk("T-P1-MANUAL-2", "P1", 2, Some(100), 100, None);
    mk("T-P1-MANUAL-1", "P1", 1, Some(900), 900, None);
    mk("T-P1-DUE-LATE", "P1", 0, Some(500), 10, None);
    mk("T-P1-DUE-EARLY", "P1", 0, Some(200), 90, None);
    mk("T-P1-NODUE-OLD", "P1", 0, None, 50, None);
    mk("T-P1-NODUE-NEW", "P1", 0, None, 80, None);

    let all = db::list_tasks(&conn, Some("sort-p"), None, None, None).unwrap();
    let res = crate::mcp::claim::next_tasks(&conn, all, Some("mac"), 20).unwrap();
    let ids: Vec<&str> = res["actionable_tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["task_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![
            "T-MINE-P2",
            "T-P0",
            "T-P1-MANUAL-1",
            "T-P1-MANUAL-2",
            "T-P1-DUE-EARLY",
            "T-P1-DUE-LATE",
            "T-P1-NODUE-OLD",
            "T-P1-NODUE-NEW",
        ]
    );
}
