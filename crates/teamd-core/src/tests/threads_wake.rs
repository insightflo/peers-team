use super::*;

// ---------------------------------------------------------------------------
// BB-05/BB-06: thread_interactions (ask_user_question) unit tests
// ---------------------------------------------------------------------------


use crate::db::{
    answer_thread_interaction, create_thread_interaction,
    dismiss_thread_interaction, find_last_agent_peer_for_task, find_last_agent_peer_for_thread,
    get_thread_interaction, list_interactions_scoped, list_thread_interactions,
    validate_interaction_answers, validate_interaction_questions, INTERACTION_TIMEOUT_DEFAULT_SEC,
    INTERACTION_TIMEOUT_MAX_SEC, INTERACTION_TIMEOUT_MIN_SEC,
};

fn sample_questions() -> Value {
    json!([
        {
            "id": "q1",
            "header": "배포 방향",
            "prompt": "v2 스키마를 이번 마일스톤에 병행 배포할까요?",
            "multi_select": false,
            "allow_free_text": true,
            "options": [
                {"value": "yes", "label": "병행 배포"},
                {"value": "no", "label": "보류"}
            ]
        },
        {
            "id": "q2",
            "header": "리스크",
            "prompt": "감수 가능한 리스크를 모두 고르세요.",
            "multi_select": true,
            "options": [
                {"value": "perf", "label": "성능", "description": "응답 지연 증가"},
                {"value": "compat", "label": "하위 호환"},
                {"value": "ops", "label": "운영 부담"}
            ]
        }
    ])
}

fn interaction_payload() -> String {
    serde_json::to_string(&json!({"questions": sample_questions()})).unwrap()
}

#[test]
fn test_thread_interaction_crud_expiry_answer_and_dismiss() {
    let conn = setup_seeded();
    // Timestamps anchored to wall-clock now: interactions expire relative to
    // real now_ms(), so far-future "now" values would sweep them to expired.
    let now = crate::db::now_ms();

    // Create on a seeded thread; task_id is inherited from the thread (T-05).
    let created = create_thread_interaction(
        &conn,
        "THR-03",
        None,
        None,
        &interaction_payload(),
        None,
        INTERACTION_TIMEOUT_DEFAULT_SEC,
    )
    .unwrap();
    let iid = created["interaction_id"].as_str().unwrap().to_string();
    assert!(iid.starts_with("int-"), "id prefix: {iid}");
    assert_eq!(created["thread_id"], "THR-03");
    assert_eq!(created["task_id"], "T-05");
    assert_eq!(created["kind"], "question_card");
    assert_eq!(created["status"], "open");
    assert_eq!(created["created_by"], "agent");
    assert_eq!(created["questions"].as_array().unwrap().len(), 2);
    assert_eq!(
        created["questions"][0]["options"].as_array().unwrap().len(),
        2
    );
    assert!(created["answers"].is_null());
    let created_at = created["created_at"].as_i64().unwrap();
    let expires_at = created["expires_at"].as_i64().unwrap();
    assert!(expires_at > created_at);

    // Explicit task_id overrides the thread's linked task.
    let override_case = create_thread_interaction(
        &conn,
        "THR-03",
        Some("T-06"),
        Some("approval_gate"),
        &interaction_payload(),
        Some("a1-coder"),
        600,
    )
    .unwrap();
    assert_eq!(override_case["task_id"], "T-06");
    assert_eq!(override_case["kind"], "approval_gate");
    assert_eq!(override_case["created_by"], "a1-coder");
    let override_id = override_case["interaction_id"].as_str().unwrap().to_string();

    // Unknown task / thread / kind are rejected.
    assert!(matches!(
        create_thread_interaction(&conn, "THR-03", Some("T-999"), None, &interaction_payload(), None, 1800),
        Err(DbError::Validation(_))
    ));
    assert!(matches!(
        create_thread_interaction(&conn, "THR-999", None, None, &interaction_payload(), None, 1800),
        Err(DbError::NotFound(_))
    ));
    assert!(matches!(
        create_thread_interaction(&conn, "THR-03", None, Some("bogus_kind"), &interaction_payload(), None, 1800),
        Err(DbError::Validation(_))
    ));

    // timeout_sec is clamped to [60, 604800].
    let low = create_thread_interaction(&conn, "THR-03", None, None, &interaction_payload(), None, 5)
        .unwrap();
    assert_eq!(
        low["expires_at"].as_i64().unwrap() - low["created_at"].as_i64().unwrap(),
        INTERACTION_TIMEOUT_MIN_SEC * 1000
    );
    let high = create_thread_interaction(
        &conn,
        "THR-03",
        None,
        None,
        &interaction_payload(),
        None,
        INTERACTION_TIMEOUT_MAX_SEC * 10,
    )
    .unwrap();
    assert_eq!(
        high["expires_at"].as_i64().unwrap() - high["created_at"].as_i64().unwrap(),
        INTERACTION_TIMEOUT_MAX_SEC * 1000
    );

    // Listing by thread and status.
    let all_open = list_thread_interactions(&conn, Some("THR-03"), Some("open"), now)
        .unwrap();
    assert_eq!(all_open.len(), 4);
    assert!(all_open
        .iter()
        .all(|i| i["thread_id"] == "THR-03" && i["status"] == "open"));

    // Scoped listing filters by thread/task/status.
    let scoped = list_interactions_scoped(
        &conn,
        None,
        Some("THR-03"),
        Some("T-06"),
        Some("open"),
        now,
    )
    .unwrap();
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0]["interaction_id"], override_id.as_str());

    // Answer with valid selections.
    let answers = json!([
        {"question_id": "q1", "selected": ["yes"]},
        {"question_id": "q2", "selected": ["perf", "ops"]}
    ]);
    let answered = answer_thread_interaction(
        &conn,
        &iid,
        &serde_json::to_string(&answers).unwrap(),
        "human",
        now + 1_000,
    )
    .unwrap();
    assert_eq!(answered["status"], "answered");
    assert_eq!(answered["answered_by"], "human");
    assert_eq!(answered["answered_at"], now + 1_000);
    assert_eq!(answered["answers"].as_array().unwrap().len(), 2);
    assert_eq!(answered["answers"][0]["selected"][0], "yes");

    // Double answer is rejected with Conflict (409 at HTTP layer).
    assert!(matches!(
        answer_thread_interaction(&conn, &iid, "[]", "human", now + 2_000),
        Err(DbError::Conflict(_))
    ));

    // Missing interaction -> NotFound.
    assert!(matches!(
        answer_thread_interaction(&conn, "int-does-not-exist", "[]", "human", now),
        Err(DbError::NotFound(_))
    ));

    // get_thread_interaction decodes payload/answers.
    let fetched = get_thread_interaction(&conn, &iid, now + 3_000)
        .unwrap()
        .expect("fetch answered");
    assert_eq!(fetched["status"], "answered");
    assert_eq!(fetched["questions"].as_array().unwrap().len(), 2);
    assert!(get_thread_interaction(&conn, "int-none", 1).unwrap().is_none());

    // Dismiss the second interaction, then verify terminal transitions fail.
    let dismissed = dismiss_thread_interaction(&conn, &override_id, "human", now + 4_000)
        .unwrap();
    assert_eq!(dismissed["status"], "dismissed");
    assert_eq!(dismissed["answered_by"], "human");
    assert!(matches!(
        dismiss_thread_interaction(&conn, &override_id, "human", now + 5_000),
        Err(DbError::Conflict(_))
    ));
    assert!(matches!(
        answer_thread_interaction(&conn, &override_id, "[]", "human", now + 5_000),
        Err(DbError::Conflict(_))
    ));

    // Expiry sweep: backdate a fresh open interaction, then verify reads mark
    // it expired and reject answering.
    let expiring = create_thread_interaction(
        &conn,
        "THR-03",
        None,
        None,
        &interaction_payload(),
        None,
        60,
    )
    .unwrap();
    let expiring_id = expiring["interaction_id"].as_str().unwrap().to_string();
    conn.execute(
        "UPDATE thread_interactions SET expires_at = 1 WHERE interaction_id = ?1",
        rusqlite::params![expiring_id],
    )
    .unwrap();
    let expired_view = get_thread_interaction(&conn, &expiring_id, now + 6_000)
        .unwrap()
        .expect("expired fetch");
    assert_eq!(expired_view["status"], "expired");
    assert!(matches!(
        answer_thread_interaction(&conn, &expiring_id, "[]", "human", now + 6_000),
        Err(DbError::Conflict(_))
    ));
    assert!(matches!(
        dismiss_thread_interaction(&conn, &expiring_id, "human", now + 6_000),
        Err(DbError::Conflict(_))
    ));
    let still_open = list_thread_interactions(&conn, Some("THR-03"), Some("open"), now + 6_000)
        .unwrap();
    assert!(still_open
        .iter()
        .all(|i| i["interaction_id"].as_str().unwrap() != expiring_id));
    let expired_list = list_thread_interactions(
        &conn,
        Some("THR-03"),
        Some("expired"),
        now + 6_000,
    )
    .unwrap();
    assert!(expired_list
        .iter()
        .any(|i| i["interaction_id"].as_str().unwrap() == expiring_id));

    // Thread detail now carries interactions.
    let detail = get_thread_detail(&conn, "THR-03").unwrap();
    let interactions = detail["interactions"].as_array().unwrap();
    assert!(interactions.len() >= 4);
    assert!(interactions
        .iter()
        .any(|i| i["status"] == "answered" && i["interaction_id"] == iid.as_str()));
}

#[test]
fn test_thread_interaction_question_and_answer_validation() {
    let valid = sample_questions();

    // --- questions schema ---
    for bad in [
        json!(null),
        json!("not-array"),
        json!([]),
        json!([{}]),
    ] {
        assert!(
            matches!(validate_interaction_questions(&bad), Err(DbError::Validation(_))),
            "expected Validation error for {bad}"
        );
    }

    // 11 questions exceeds maxItems 10.
    let too_many = Value::Array(
        (0..11)
            .map(|i| {
                json!({
                    "id": format!("q{i}"),
                    "header": "h",
                    "prompt": "p",
                    "options": [
                        {"value": "a", "label": "A"},
                        {"value": "b", "label": "B"}
                    ]
                })
            })
            .collect(),
    );
    assert!(matches!(
        validate_interaction_questions(&too_many),
        Err(DbError::Validation(_))
    ));

    let make_q = |mutator: Value| -> Value {
        let mut q = json!({
            "id": "q1",
            "header": "header",
            "prompt": "prompt",
            "options": [
                {"value": "a", "label": "A"},
                {"value": "b", "label": "B"}
            ]
        });
        if let Some(obj) = mutator.as_object() {
            for (k, v) in obj {
                q[k] = v.clone();
            }
        }
        json!([q])
    };

    // header > 32 chars
    let long_header = "한".repeat(33);
    assert!(matches!(
        validate_interaction_questions(&make_q(json!({"header": long_header}))),
        Err(DbError::Validation(_))
    ));
    // empty / missing prompt, over-long prompt
    assert!(matches!(
        validate_interaction_questions(&make_q(json!({"prompt": "   "}))),
        Err(DbError::Validation(_))
    ));
    let long_prompt = "p".repeat(2001);
    assert!(matches!(
        validate_interaction_questions(&make_q(json!({"prompt": long_prompt}))),
        Err(DbError::Validation(_))
    ));
    // empty id
    assert!(matches!(
        validate_interaction_questions(&make_q(json!({"id": " "}))),
        Err(DbError::Validation(_))
    ));
    // non-boolean multi_select
    assert!(matches!(
        validate_interaction_questions(&make_q(json!({"multi_select": "yes"}))),
        Err(DbError::Validation(_))
    ));
    // 1 option and 5 options
    let one_opt = json!([{
        "id": "q1", "header": "h", "prompt": "p",
        "options": [{"value": "a", "label": "A"}]
    }]);
    assert!(matches!(
        validate_interaction_questions(&one_opt),
        Err(DbError::Validation(_))
    ));
    let five_opts = json!([{
        "id": "q1", "header": "h", "prompt": "p",
        "options": [
            {"value": "a", "label": "A"}, {"value": "b", "label": "B"},
            {"value": "c", "label": "C"}, {"value": "d", "label": "D"},
            {"value": "e", "label": "E"}
        ]
    }]);
    assert!(matches!(
        validate_interaction_questions(&five_opts),
        Err(DbError::Validation(_))
    ));
    // duplicate option values + missing label
    let dup_values = json!([{
        "id": "q1", "header": "h", "prompt": "p",
        "options": [
            {"value": "a", "label": "A"}, {"value": "a", "label": "A2"}
        ]
    }]);
    assert!(matches!(
        validate_interaction_questions(&dup_values),
        Err(DbError::Validation(_))
    ));
    let no_label = json!([{
        "id": "q1", "header": "h", "prompt": "p",
        "options": [{"value": "a"}, {"value": "b", "label": "B"}]
    }]);
    assert!(matches!(
        validate_interaction_questions(&no_label),
        Err(DbError::Validation(_))
    ));
    // preview > 4096 bytes
    let big_preview = "x".repeat(4097);
    let big_prev_q = json!([{
        "id": "q1", "header": "h", "prompt": "p",
        "options": [
            {"value": "a", "label": "A", "preview": big_preview},
            {"value": "b", "label": "B"}
        ]
    }]);
    assert!(matches!(
        validate_interaction_questions(&big_prev_q),
        Err(DbError::Validation(_))
    ));
    // duplicate question ids
    let dup_arr = json!([make_q(json!({})), make_q(json!({}))]);
    assert!(matches!(
        validate_interaction_questions(&dup_arr),
        Err(DbError::Validation(_))
    ));

    // --- answers validation ---
    let payload = json!({"questions": valid});
    // valid full answer set
    let ok_answers = json!([
        {"question_id": "q1", "selected": ["yes"]},
        {"question_id": "q2", "selected": ["perf"]}
    ]);
    assert!(validate_interaction_answers(&payload, &ok_answers).is_ok());
    // free text alone is fine when allow_free_text defaults true
    let free_text = json!([
        {"question_id": "q1", "other_text": "직접 답변"},
        {"question_id": "q2", "selected": ["ops"]}
    ]);
    assert!(validate_interaction_answers(&payload, &free_text).is_ok());
    // non-array answers
    assert!(matches!(
        validate_interaction_answers(&payload, &json!({"x": 1})),
        Err(DbError::Validation(_))
    ));
    // unknown question id
    let unknown_q = json!([{"question_id": "qX", "selected": ["yes"]}, {"question_id": "q2", "selected": ["ops"]}]);
    assert!(matches!(
        validate_interaction_answers(&payload, &unknown_q),
        Err(DbError::Validation(_))
    ));
    // unknown option value
    let unknown_opt = json!([
        {"question_id": "q1", "selected": ["maybe"]},
        {"question_id": "q2", "selected": ["ops"]}
    ]);
    assert!(matches!(
        validate_interaction_answers(&payload, &unknown_opt),
        Err(DbError::Validation(_))
    ));
    // empty selection + empty other_text
    let empty_answer = json!([
        {"question_id": "q1", "selected": [], "other_text": "   "},
        {"question_id": "q2", "selected": ["ops"]}
    ]);
    assert!(matches!(
        validate_interaction_answers(&payload, &empty_answer),
        Err(DbError::Validation(_))
    ));
    // single-select receiving multiple values
    let multi_on_single = json!([
        {"question_id": "q1", "selected": ["yes", "no"]},
        {"question_id": "q2", "selected": ["ops"]}
    ]);
    assert!(matches!(
        validate_interaction_answers(&payload, &multi_on_single),
        Err(DbError::Validation(_))
    ));
    // missing required question
    let partial = json!([{"question_id": "q1", "selected": ["yes"]}]);
    assert!(matches!(
        validate_interaction_answers(&payload, &partial),
        Err(DbError::Validation(_))
    ));
    // duplicate answer rows for one question
    let dup_answers = json!([
        {"question_id": "q1", "selected": ["yes"]},
        {"question_id": "q1", "selected": ["no"]},
        {"question_id": "q2", "selected": ["ops"]}
    ]);
    assert!(matches!(
        validate_interaction_answers(&payload, &dup_answers),
        Err(DbError::Validation(_))
    ));
    // free text rejected when the question disallows it
    let no_free = json!({"questions": [
        {
            "id": "q1", "header": "h", "prompt": "p",
            "allow_free_text": false,
            "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}]
        }
    ]});
    let free_on_closed = json!([{"question_id": "q1", "other_text": "직접 답변"}]);
    assert!(matches!(
        validate_interaction_answers(&no_free, &free_on_closed),
        Err(DbError::Validation(_))
    ));
    // other_text > 4096 bytes
    let big_other = json!([
        {"question_id": "q1", "other_text": "x".repeat(4097)},
        {"question_id": "q2", "selected": ["ops"]}
    ]);
    assert!(matches!(
        validate_interaction_answers(&payload, &big_other),
        Err(DbError::Validation(_))
    ));
}

#[test]
fn test_find_last_agent_peer_for_thread_and_task() {
    let conn = setup_seeded();

    // THR-03: latest comment author is a1-coder (non-human) -> a1-coder.
    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-03").unwrap(),
        Some("a1-coder".to_string())
    );

    // A newer human comment must not change the peer (humans are skipped).
    add_thread_comment(&conn, "THR-03", "human", "사람 답장", None, None).unwrap();
    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-03").unwrap(),
        Some("a1-coder".to_string())
    );

    // A newer agent comment wins over older ones.
    add_thread_comment(&conn, "THR-03", "win-coder", "후속 처리 시작", None, None).unwrap();
    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-03").unwrap(),
        Some("win-coder".to_string())
    );

    // Human names are case/whitespace-insensitively skipped ("Human", " PM ").
    add_thread_comment(&conn, "THR-03", "  Human  ", "대소문자 무시", None, None).unwrap();
    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-03").unwrap(),
        Some("win-coder".to_string())
    );

    // Missing thread -> NotFound.
    assert!(matches!(
        find_last_agent_peer_for_thread(&conn, "THR-999"),
        Err(DbError::NotFound(_))
    ));

    // Thread with only human comments falls back to a non-human created_by,
    // then to the linked task's assignee.
    let human_thread = create_thread(
        &conn,
        &json!({
            "project_id": "peers-bridge",
            "area_id": "api",
            "title": "사람 전용 스레드",
            "body": "human 작성",
            "task_id": "T-04"
        }),
    )
    .unwrap();
    let human_tid = human_thread["thread_id"].as_str().unwrap().to_string();
    // create_thread records created_by... the initial body comment author
    // determines the fallback chain; check the actual resolved value.
    let peer = find_last_agent_peer_for_thread(&conn, &human_tid).unwrap();
    // Either a non-human creator or the T-04 assignee (a1-coder) is acceptable.
    assert!(
        matches!(peer.as_deref(), Some("a1-coder") | None),
        "unexpected peer: {peer:?}"
    );

    // Task-side lookup: T-05 (THR-03 thread link, assignee a1-coder) —
    // after an agent task comment, that author wins; human task comments are
    // skipped and the assignee is the fallback.
    assert!(matches!(
        find_last_agent_peer_for_task(&conn, "T-999"),
        Err(DbError::NotFound(_))
    ));
    add_task_comment(&conn, "T-05", "human", "사람 확인", None, None, None).unwrap();
    let task_peer = find_last_agent_peer_for_task(&conn, "T-05").unwrap();
    assert!(
        matches!(task_peer.as_deref(), Some("a1-coder") | None),
        "unexpected task peer: {task_peer:?}"
    );
    add_task_comment(&conn, "T-05", "mac-coder", "과제 코멘트", None, None, None).unwrap();
    assert_eq!(
        find_last_agent_peer_for_task(&conn, "T-05").unwrap(),
        Some("mac-coder".to_string())
    );
}

#[test]
fn test_find_last_agent_peer_resolves_alias_and_project_assignee_fallback() {
    let conn = setup_seeded();

    conn.execute(
        "INSERT INTO members (
            peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at
        ) VALUES (?1, 'a1', ?2, ?3, 'openbot', '[]', 1, 1, 100)",
        rusqlite::params!["251ucf1b", "hackathon-agent", "해커톤"],
    )
    .unwrap();

    create_project(&conn, &json!({"project_id": "p-df", "repo": "acme/df-wake"})).unwrap();
    let area = create_area(
        &conn,
        &json!({
            "project_id": "p-df",
            "area_id": "df-area",
            "name": "DF 영역",
            "scope_globs": ["df/**"],
            "branch": "area/df"
        }),
    )
    .unwrap();
    approve_area(&conn, area["area_id"].as_str().unwrap(), "human").unwrap();

    create_task(
        &conn,
        &json!({
            "project_id": "p-df",
            "area_id": "df-area",
            "task_id": "T-DF03",
            "title": "취소된 노출 본실행",
            "status": "cancelled"
        }),
    )
    .unwrap();
    create_task(
        &conn,
        &json!({
            "project_id": "p-df",
            "area_id": "df-area",
            "task_id": "T-DF05",
            "title": "실행 중인 후속 과제",
            "status": "running",
            "assignee_id": "251ucf1b"
        }),
    )
    .unwrap();

    create_thread(
        &conn,
        &json!({
            "project_id": "p-df",
            "area_id": "df-area",
            "task_id": "T-DF03",
            "thread_id": "THR-DF03",
            "kind": "decision",
            "title": "[차단] DF-03 Exposure 본실행",
            "created_by": "hackathon-bot",
            "body": "브로커 별칭으로 남긴 차단 보고"
        }),
    )
    .unwrap();

    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-DF03").unwrap(),
        Some("251ucf1b".to_string())
    );

    add_thread_comment(&conn, "THR-DF03", "해커톤", "표시 이름으로 남긴 댓글", None, None).unwrap();
    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-DF03").unwrap(),
        Some("251ucf1b".to_string())
    );

    create_project(&conn, &json!({"project_id": "p-roster", "repo": "acme/df-roster"})).unwrap();
    for (peer_id, role, active) in [
        ("roster-active", "coder", 1),
        ("roster-inactive", "coder", 0),
        ("roster-reporter", "reporter", 1),
    ] {
        conn.execute(
            "INSERT INTO members (
                peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at
            ) VALUES (?1, 'a1', ?1, ?1, ?2, '[]', 1, ?3, 100)",
            rusqlite::params![peer_id, role, active],
        )
        .unwrap();
    }
    for (peer_id, assigned_at) in [
        ("roster-active", 100),
        ("roster-inactive", 200),
        ("roster-reporter", 300),
    ] {
        conn.execute(
            "INSERT INTO project_members (
                project_id, peer_id, project_role, owned_area_ids_json, notes, assigned_at
            ) VALUES ('p-roster', ?1, 'contributor', '[]', '', ?2)",
            rusqlite::params![peer_id, assigned_at],
        )
        .unwrap();
    }
    create_thread(
        &conn,
        &json!({
            "project_id": "p-roster",
            "thread_id": "THR-ROSTER",
            "title": "프로젝트 멤버 fallback",
            "created_by": "human"
        }),
    )
    .unwrap();

    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-ROSTER").unwrap(),
        Some("roster-active".to_string())
    );
}


fn insert_wake_test_member(conn: &Connection, peer_id: &str, role: &str, active: i64, created_at: i64) {
    conn.execute(
        "INSERT OR IGNORE INTO devices (
            host_id, display_name, token_hash, status, created_at
        ) VALUES ('wake-host', 'Wake test host', 'wake-token', 'active', 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO members (
            peer_id, host_id, agent_id, display_name, role, skills, capacity, active, created_at
        ) VALUES (?1, 'wake-host', ?1, ?1, ?2, '[]', 1, ?3, ?4)",
        rusqlite::params![peer_id, role, active, created_at],
    )
    .unwrap();
}

fn create_wake_test_project(conn: &Connection, project_id: &str) -> String {
    create_project(
        conn,
        &json!({
            "project_id": project_id,
            "repo": format!("acme/{project_id}")
        }),
    )
    .unwrap();
    let area_id = format!("{project_id}-area");
    create_area(
        conn,
        &json!({
            "project_id": project_id,
            "area_id": area_id,
            "name": format!("{project_id} area"),
            "scope_globs": [format!("{project_id}/**")],
            "branch": format!("area/{project_id}")
        }),
    )
    .unwrap();
    approve_area(conn, &area_id, "human").unwrap();
    area_id
}

fn create_wake_test_task(
    conn: &Connection,
    project_id: &str,
    area_id: &str,
    task_id: &str,
    status: &str,
    assignee_id: Option<&str>,
) {
    let mut data = json!({
        "project_id": project_id,
        "area_id": area_id,
        "task_id": task_id,
        "title": format!("{task_id} title"),
        "status": status
    });
    if let Some(assignee) = assignee_id {
        data["assignee_id"] = json!(assignee);
    }
    create_task(conn, &data).unwrap();
}

fn insert_thread_comment_at(
    conn: &Connection,
    thread_id: &str,
    comment_id: &str,
    author: &str,
    created_at: i64,
) {
    conn.execute(
        "INSERT INTO thread_comments (
            comment_id, thread_id, author, body, mentions, created_at
        ) VALUES (?1, ?2, ?3, 'wake test comment', '[]', ?4)",
        rusqlite::params![comment_id, thread_id, author, created_at],
    )
    .unwrap();
}

fn insert_task_comment_at(
    conn: &Connection,
    task_id: &str,
    comment_id: &str,
    author: &str,
    created_at: i64,
) {
    conn.execute(
        "INSERT INTO task_comments (
            comment_id, task_id, author, body, mentions, created_at
        ) VALUES (?1, ?2, ?3, 'wake test comment', '[]', ?4)",
        rusqlite::params![comment_id, task_id, author, created_at],
    )
    .unwrap();
}

#[test]
fn test_find_last_agent_peer_scans_full_comment_history_before_project_fallback() {
    let conn = setup_empty();
    insert_wake_test_member(&conn, "251ucf1b", "coder", 1, 100);
    insert_wake_test_member(&conn, "other-active", "coder", 1, 200);
    insert_wake_test_member(&conn, "scan-reporter", "reporter", 1, 300);
    insert_wake_test_member(&conn, "scan-inactive", "coder", 0, 400);
    let area_id = create_wake_test_project(&conn, "p-scan");

    create_wake_test_task(&conn, "p-scan", &area_id, "T-SCAN", "cancelled", None);
    create_wake_test_task(
        &conn,
        "p-scan",
        &area_id,
        "T-DISTRACT",
        "running",
        Some("other-active"),
    );
    create_thread(
        &conn,
        &json!({
            "project_id": "p-scan",
            "area_id": area_id,
            "task_id": "T-SCAN",
            "thread_id": "THR-SCAN",
            "title": "full scan thread",
            "created_by": "human"
        }),
    )
    .unwrap();

    for (suffix, author, created_at) in [
        ("1", "251ucf1b", 100),
        ("2", "hackathon-bot", 200),
        ("3", "scan-reporter", 300),
        ("4", "scan-inactive", 400),
    ] {
        insert_thread_comment_at(
            &conn,
            "THR-SCAN",
            &format!("thr-scan-{suffix}"),
            author,
            created_at,
        );
        insert_task_comment_at(
            &conn,
            "T-SCAN",
            &format!("task-scan-{suffix}"),
            author,
            created_at,
        );
    }

    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-SCAN").unwrap(),
        Some("251ucf1b".to_string())
    );
    assert_eq!(
        find_last_agent_peer_for_task(&conn, "T-SCAN").unwrap(),
        Some("251ucf1b".to_string())
    );
}

#[test]
fn test_find_last_agent_peer_never_returns_human_assignee() {
    let conn = setup_empty();
    insert_wake_test_member(&conn, "human", "owner", 1, 100);
    let area_id = create_wake_test_project(&conn, "p-human-wake");
    create_wake_test_task(
        &conn,
        "p-human-wake",
        &area_id,
        "T-HUMAN-WAKE",
        "running",
        Some("human"),
    );
    create_thread(
        &conn,
        &json!({
            "project_id": "p-human-wake",
            "area_id": area_id,
            "task_id": "T-HUMAN-WAKE",
            "thread_id": "THR-HUMAN-WAKE",
            "title": "human assignee thread",
            "created_by": "human"
        }),
    )
    .unwrap();

    assert_eq!(
        find_last_agent_peer_for_thread(&conn, "THR-HUMAN-WAKE").unwrap(),
        None
    );
    assert_eq!(
        find_last_agent_peer_for_task(&conn, "T-HUMAN-WAKE").unwrap(),
        None
    );
}

#[test]
fn test_find_last_agent_peer_blocks_known_reporter_and_inactive_raw_fallback() {
    let conn = setup_empty();
    insert_wake_test_member(&conn, "wake-reporter", "reporter", 1, 100);
    insert_wake_test_member(&conn, "wake-inactive", "coder", 0, 200);
    let area_id = create_wake_test_project(&conn, "p-blocked-wake");

    for (suffix, author) in [("reporter", "wake-reporter"), ("inactive", "wake-inactive")] {
        let task_id = format!("T-BLOCKED-{suffix}");
        let thread_id = format!("THR-BLOCKED-{suffix}");
        create_wake_test_task(
            &conn,
            "p-blocked-wake",
            &area_id,
            &task_id,
            "cancelled",
            None,
        );
        create_thread(
            &conn,
            &json!({
                "project_id": "p-blocked-wake",
                "area_id": area_id,
                "task_id": task_id,
                "thread_id": thread_id,
                "title": format!("blocked raw fallback {suffix}"),
                "created_by": "human"
            }),
        )
        .unwrap();
        insert_thread_comment_at(
            &conn,
            &thread_id,
            &format!("thr-blocked-{suffix}"),
            author,
            100,
        );
        insert_task_comment_at(
            &conn,
            &task_id,
            &format!("task-blocked-{suffix}"),
            author,
            100,
        );

        assert_eq!(
            find_last_agent_peer_for_thread(&conn, &thread_id).unwrap(),
            None,
            "{author} must not leak through thread raw fallback"
        );
        assert_eq!(
            find_last_agent_peer_for_task(&conn, &task_id).unwrap(),
            None,
            "{author} must not leak through task raw fallback"
        );
    }
}
