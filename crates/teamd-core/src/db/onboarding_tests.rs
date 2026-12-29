    use super::*;
    use std::path::Path;

    fn setup_db() -> Connection {
        let conn = connect(Path::new(":memory:")).expect("connect in-memory");
        init_db(&conn).expect("init_db");
        conn
    }

    #[test]
    fn test_is_safe_git_branch_ref_accepts_expected_and_rejects_unsafe_refs() {
        for branch in [
            "main",
            "HEAD",
            "area/docs",
            "area/backend",
            "feat/x",
            "release-1.2.3",
            "user_name/feature",
        ] {
            assert!(is_safe_git_branch_ref(branch), "expected valid ref: {branch}");
        }

        let too_long = "a".repeat(256);
        for branch in [
            "",
            "-output=/tmp/pwned",
            "--output=/tmp/pwned",
            "/main",
            ".main",
            "main/",
            "main.",
            "main.lock",
            "main..next",
            "main//next",
            "main@{next",
            "main\\next",
            "main next",
            "main\tnext",
            "main\nnext",
            "main\x1fnext",
            "main\x7fnext",
            "main~next",
            "main^next",
            "main:next",
            "main?next",
            "main*next",
            "main[next",
            "main@next",
            "메인",
            too_long.as_str(),
        ] {
            assert!(!is_safe_git_branch_ref(branch), "expected unsafe ref: {branch:?}");
        }
    }

    #[test]
    fn test_create_area_rejects_git_option_injection_branch() {
        let conn = setup_db();
        conn.execute(
            "INSERT INTO projects (project_id, repo, created_at) VALUES ('P-SEC', 'acme/sec', 1000)",
            [],
        )
        .unwrap();

        let err = create_area(
            &conn,
            &json!({
                "project_id": "P-SEC",
                "name": "evil",
                "scope_globs": ["src/**"],
                "branch": "--output=/tmp/pwned"
            }),
        )
        .unwrap_err();
        assert!(matches!(err, DbError::Validation(_)));
        assert_eq!(err.to_string(), "브랜치 이름에는 영어, 숫자, -, /만 쓸 수 있어요");

        for branch in ["main", "area/docs", "area/backend", "feat/x"] {
            let created = create_area(
                &conn,
                &json!({
                    "project_id": "P-SEC",
                    "name": format!("ok-{}", branch.replace('/', "-")),
                    "scope_globs": [format!("src/{}/**", branch.replace('/', "-"))],
                    "branch": branch
                }),
            )
            .unwrap_or_else(|e| panic!("expected branch {branch} to be accepted: {e}"));
            assert_eq!(created["branch"], branch);
        }
    }

    #[test]
    fn test_create_area_unicode_and_space_names_derive_valid_unique_branches() {
        let conn = setup_db();
        conn.execute(
            "INSERT INTO projects (project_id, repo, created_at) VALUES ('P-UNI', 'acme/uni', 1000)",
            [],
        )
        .unwrap();

        let billing = create_area(
            &conn,
            &json!({
                "project_id": "P-UNI",
                "name": "billing",
                "scope_globs": ["src/billing/**"]
            }),
        )
        .unwrap();
        assert_eq!(billing["name"], "billing");
        assert_eq!(billing["branch"], "area/billing");

        let cases = [
            ("결제", "src/pay/**"),
            ("결제2", "src/pay2/**"),
            ("결제 화면", "src/pay-ui/**"),
            ("🚀 결제", "src/pay-emoji/**"),
            ("pay page", "src/pay-page/**"),
            ("pay  page", "src/pay-page2/**"),
        ];
        let mut seen_branches = std::collections::HashSet::new();
        let mut by_name = std::collections::HashMap::new();
        for (name, glob) in cases {
            let created = create_area(
                &conn,
                &json!({
                    "project_id": "P-UNI",
                    "name": name,
                    "scope_globs": [glob]
                }),
            )
            .unwrap_or_else(|e| panic!("expected area '{name}' to succeed: {e}"));
            assert_eq!(created["name"].as_str(), Some(name));
            let branch = created["branch"].as_str().unwrap().to_string();
            assert!(is_safe_git_branch_ref(&branch), "unsafe branch derived for '{name}': {branch}");
            assert!(seen_branches.insert(branch.clone()), "duplicate branch '{branch}' for '{name}'");
            by_name.insert(name, created);
        }

        for name in ["결제", "결제2", "결제 화면", "🚀 결제"] {
            let area = &by_name[name];
            let expected = format!("area/{}", area["area_id"].as_str().unwrap().to_ascii_lowercase());
            assert_eq!(area["branch"].as_str(), Some(expected.as_str()));
        }
        assert_eq!(by_name["pay page"]["branch"].as_str(), Some("area/pay-page"));
        let pay2_expected = format!(
            "area/{}",
            by_name["pay  page"]["area_id"].as_str().unwrap().to_ascii_lowercase()
        );
        assert_eq!(by_name["pay  page"]["branch"].as_str(), Some(pay2_expected.as_str()));

        // Explicit invalid branches fail with the exact Korean validation message.
        for bad in ["--output=/tmp/pwned", "브랜치", "pay page", "area/bad branch"] {
            let err = create_area(
                &conn,
                &json!({
                    "project_id": "P-UNI",
                    "name": "valid-name",
                    "scope_globs": ["src/bad/**"],
                    "branch": bad
                }),
            )
            .unwrap_err();
            assert!(matches!(err, DbError::Validation(_)));
            assert_eq!(err.to_string(), "브랜치 이름에는 영어, 숫자, -, /만 쓸 수 있어요");
        }

        // update_area with explicit invalid branch returns the same exact message,
        // and renaming to Hangul keeps the existing branch intact.
        let target_id = by_name["결제"]["area_id"].as_str().unwrap();
        let orig_branch = by_name["결제"]["branch"].as_str().unwrap();
        let upd_err = update_area(&conn, target_id, &json!({"branch": "한글브랜치"})).unwrap_err();
        assert!(matches!(upd_err, DbError::Validation(_)));
        assert_eq!(upd_err.to_string(), "브랜치 이름에는 영어, 숫자, -, /만 쓸 수 있어요");

        let renamed = update_area(&conn, target_id, &json!({"name": "결제 모듈"})).unwrap();
        assert_eq!(renamed["name"].as_str(), Some("결제 모듈"));
        assert_eq!(renamed["branch"].as_str(), Some(orig_branch));
    }

    #[test]
    fn test_create_and_validate_enrollment_code() {
        let conn = setup_db();

        // Empty os defaults to macos, tiny ttl is clamped to >= 60_000 ms
        let created = create_enrollment_code(
            &conn,
            "",
            "Mac Studio M2",
            "https://teamd.tailnet.ts.net",
            1_000,
        )
        .expect("create_enrollment_code");

        let raw_code = created["code"].as_str().expect("code string");
        assert!(raw_code.starts_with("enr_"));
        assert_eq!(created["os"], "macos");
        assert_eq!(created["display_name"], "Mac Studio M2");
        assert_eq!(created["teamd_url"], "https://teamd.tailnet.ts.net");
        let created_at = created["created_at"].as_i64().unwrap();
        let expires_at = created["expires_at"].as_i64().unwrap();
        assert_eq!(expires_at - created_at, 60_000);

        // Only the SHA-256 hash is persisted, never the raw code
        let stored_hash: String = conn
            .query_row(
                "SELECT code_hash FROM enrollment_codes WHERE code_hash = ?1",
                rusqlite::params![hash_token(raw_code)],
                |r| r.get(0),
            )
            .expect("hash stored");
        assert_eq!(stored_hash, hash_token(raw_code));
        assert_ne!(stored_hash, raw_code);

        // Non-consuming validation can be called repeatedly
        let v1 = validate_enrollment_code(&conn, raw_code).expect("validate #1");
        let v2 = validate_enrollment_code(&conn, raw_code).expect("validate #2");
        assert_eq!(v1["valid"], true);
        assert_eq!(v2["valid"], true);
        assert_eq!(v1["os"], "macos");
        assert_eq!(v1["teamd_url"], "https://teamd.tailnet.ts.net");

        // linux & windows accepted; unsupported os rejected
        let linux = create_enrollment_code(&conn, "linux", "CI Box", "", 1_800_000).unwrap();
        assert_eq!(linux["os"], "linux");
        assert_eq!(
            linux["expires_at"].as_i64().unwrap() - linux["created_at"].as_i64().unwrap(),
            1_800_000
        );
        let win = create_enrollment_code(&conn, "windows", "Win GPU", "", 1_800_000).unwrap();
        assert_eq!(win["os"], "windows");

        let bad_os = create_enrollment_code(&conn, "freebsd", "BSD", "", 1_800_000).unwrap_err();
        assert!(matches!(bad_os, DbError::Validation(_)));

        // Unknown code -> NotFound
        let missing = validate_enrollment_code(&conn, "enr_nonexistent").unwrap_err();
        assert!(matches!(missing, DbError::NotFound(_)));
    }

    #[test]
    fn test_enrollment_code_ttl_expiration() {
        let conn = setup_db();
        let created = create_enrollment_code(
            &conn,
            "macos",
            "Expiring Mac",
            "https://teamd.local",
            1_800_000,
        )
        .unwrap();
        let raw_code = created["code"].as_str().unwrap();

        // Simulate 30-min TTL expiration by moving expires_at into the past
        let past = now_ms() - 1_000;
        conn.execute(
            "UPDATE enrollment_codes SET expires_at = ?1 WHERE code_hash = ?2",
            rusqlite::params![past, hash_token(raw_code)],
        )
        .unwrap();

        let val_err = validate_enrollment_code(&conn, raw_code).unwrap_err();
        assert!(matches!(val_err, DbError::Validation(_)));

        let consume_err = consume_enrollment_code_and_register(
            &conn,
            raw_code,
            "mac-expired",
            Some("Expired Host"),
            Some("100.64.0.99"),
            Some("mac-expired:coder"),
            Some("coder"),
        )
        .unwrap_err();
        assert!(matches!(consume_err, DbError::Validation(_)));

        // Ensure device was NOT created on failed consumption
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM devices WHERE host_id = 'mac-expired'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn test_consume_enrollment_code_single_use_and_auto_register() {
        let conn = setup_db();
        let created = create_enrollment_code(
            &conn,
            "linux",
            "Worker Node 1",
            "https://teamd.local",
            1_800_000,
        )
        .unwrap();
        let raw_code = created["code"].as_str().unwrap();

        let enrolled = consume_enrollment_code_and_register(
            &conn,
            raw_code,
            "worker-01",
            None, // falls back to enrollment code display_name
            Some("100.64.1.10"),
            Some("worker-01:coder"),
            Some("verifier"),
        )
        .expect("consume and register");

        assert_eq!(enrolled["ok"], true);
        assert_eq!(enrolled["host_id"], "worker-01");
        assert_eq!(enrolled["display_name"], "Worker Node 1");
        assert_eq!(enrolled["tailscale_ip"], "100.64.1.10");
        assert_eq!(enrolled["status"], "active");
        let token = enrolled["token"].as_str().expect("token");
        assert!(!token.is_empty());

        // Verify device row and hashed token
        let (stored_hash, stored_status): (String, String) = conn
            .query_row(
                "SELECT token_hash, status FROM devices WHERE host_id = 'worker-01'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored_hash, hash_token(token));
        assert_eq!(stored_status, "active");

        // Verify member row was upserted
        let (role, active): (String, i64) = conn
            .query_row(
                "SELECT role, active FROM members WHERE peer_id = 'worker-01:coder'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(role, "verifier");
        assert_eq!(active, 1);

        // Single-use: both validate and second consume must return Conflict
        let reval = validate_enrollment_code(&conn, raw_code).unwrap_err();
        assert!(matches!(reval, DbError::Conflict(_)));

        let reconsume = consume_enrollment_code_and_register(
            &conn,
            raw_code,
            "worker-02",
            Some("Hijack"),
            None,
            None,
            None,
        )
        .unwrap_err();
        assert!(matches!(reconsume, DbError::Conflict(_)));

        // Re-enrolling same host_id with a new code preserves tailscale_ip when None and rotates token
        let created2 =
            create_enrollment_code(&conn, "linux", "Worker Node 1 Renamed", "", 1_800_000).unwrap();
        let enrolled2 = consume_enrollment_code_and_register(
            &conn,
            created2["code"].as_str().unwrap(),
            "worker-01",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(enrolled2["display_name"], "Worker Node 1 Renamed");
        assert_eq!(enrolled2["tailscale_ip"], "100.64.1.10");
        assert_ne!(enrolled2["token"].as_str().unwrap(), token);
    }

    #[test]
    fn test_unregister_device_revoke_and_purge() {
        let conn = setup_db();

        // Register two devices via enrollment codes
        let c1 = create_enrollment_code(&conn, "macos", "Mac Revoke", "", 1_800_000).unwrap();
        consume_enrollment_code_and_register(
            &conn,
            c1["code"].as_str().unwrap(),
            "host-revoke",
            None,
            Some("100.64.2.1"),
            Some("host-revoke:coder"),
            None,
        )
        .unwrap();

        let c2 = create_enrollment_code(&conn, "linux", "Linux Purge", "", 1_800_000).unwrap();
        consume_enrollment_code_and_register(
            &conn,
            c2["code"].as_str().unwrap(),
            "host-purge",
            None,
            Some("100.64.2.2"),
            Some("host-purge:coder"),
            None,
        )
        .unwrap();

        // Create project, area owned by host-purge, and task assigned/verified by host-purge:coder
        let now = now_ms();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at) VALUES ('p1', 'P1', 'acme/p1', ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, owner_host_id, base_commit, created_at)
             VALUES ('a1', 'p1', 'core', '[\"src/**\"]', 'area/core', 'host-purge', 'abc123', ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, assignee_id, verifier_id, created_by, created_at, updated_at)
             VALUES ('t1', 'p1', 'a1', 'Task 1', 'host-purge:coder', 'host-purge:coder', 'human', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();

        // 1. Revoke (purge = false)
        let revoked = unregister_device(&conn, "host-revoke", false).expect("revoke");
        assert_eq!(revoked["ok"], true);
        assert_eq!(revoked["host_id"], "host-revoke");
        assert_eq!(revoked["purged"], false);
        assert_eq!(revoked["status"], "revoked");

        let (tok, status): (String, String) = conn
            .query_row(
                "SELECT token_hash, status FROM devices WHERE host_id = 'host-revoke'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(tok, "");
        assert_eq!(status, "revoked");

        let member_active: i64 = conn
            .query_row(
                "SELECT active FROM members WHERE peer_id = 'host-revoke:coder'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(member_active, 0);

        // 2. Purge (purge = true) unlinks tasks & areas and deletes members & device row
        let purged = unregister_device(&conn, "host-purge", true).expect("purge");
        assert_eq!(purged["ok"], true);
        assert_eq!(purged["host_id"], "host-purge");
        assert_eq!(purged["purged"], true);
        assert_eq!(purged["status"], "deleted");

        let dev_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM devices WHERE host_id = 'host-purge'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(dev_count, 0);

        let mem_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM members WHERE host_id = 'host-purge'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(mem_count, 0);

        let (assignee, verifier): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT assignee_id, verifier_id FROM tasks WHERE task_id = 't1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(assignee.is_none());
        assert!(verifier.is_none());

        let owner: Option<String> = conn
            .query_row(
                "SELECT owner_host_id FROM areas WHERE area_id = 'a1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(owner.is_none());

        // 3. Non-existent device -> NotFound
        let not_found = unregister_device(&conn, "host-purge", true).unwrap_err();
        assert!(matches!(not_found, DbError::NotFound(_)));
    }

    #[test]
    fn test_unregister_device_purge_fallback_when_evidence_exists_and_revoked_token_rejected() {
        let conn = setup_db();
        let c = create_enrollment_code(&conn, "macos", "Evidence Host", "", 1_800_000).unwrap();
        let enrolled = consume_enrollment_code_and_register(
            &conn,
            c["code"].as_str().unwrap(),
            "host-ev",
            None,
            None,
            Some("host-ev:coder"),
            None,
        )
        .unwrap();
        let token = enrolled["token"].as_str().unwrap();
        let bearer = format!("Bearer {token}");

        // Active token authenticates cleanly before unregister
        let authed =
            crate::evidence::authenticate_device(&conn, Some(&bearer)).expect("auth active");
        assert_eq!(authed["host_id"], "host-ev");

        // Attach an evidence row referencing reporter_host_id = 'host-ev' (NOT NULL FK)
        let now = now_ms();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at) VALUES ('p1', 'P1', 'acme/p1', ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, owner_host_id, base_commit, created_at)
             VALUES ('a1', 'p1', 'core', '[\"src/**\"]', 'area/core', 'host-ev', 'abc123', ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, assignee_id, created_by, created_at, updated_at)
             VALUES ('t1', 'p1', 'a1', 'Task 1', 'host-ev:coder', 'human', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status, target_head,
                decision, reporter_host_id, reporter_peer_id, verdict_sha256, payload_path,
                valid, reported_at, received_at
            ) VALUES ('ev1', 'idem1', 't1', 'f1', 'ok', 'abc123', 'pass', 'host-ev', 'host-ev:coder', 'sha', '/tmp/ev.json', 1, ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();

        // Purge falls back cleanly to revoked (preserving evidence row) and invalidates Bearer token
        let res = unregister_device(&conn, "host-ev", true).expect("unregister fallback");
        assert_eq!(res["ok"], true);
        assert_eq!(res["purged"], false);
        assert_eq!(res["status"], "revoked");

        let auth_after = crate::evidence::authenticate_device(&conn, Some(&bearer));
        assert!(auth_after.is_err());

        let ev_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM evidence WHERE evidence_id = 'ev1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ev_count, 1);
    }

    #[test]
    fn test_legacy_db_upgrade_adds_local_path_and_telemetry_columns_idempotently() {
        let conn = connect(Path::new(":memory:")).expect("connect");
        conn.execute_batch(
            "CREATE TABLE projects (
                project_id TEXT PRIMARY KEY,
                repo TEXT NOT NULL UNIQUE,
                default_branch TEXT NOT NULL DEFAULT 'main',
                ci_ready INTEGER NOT NULL DEFAULT 0,
                drift_warn_n INTEGER NOT NULL DEFAULT 20,
                created_at INTEGER NOT NULL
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

        // Run init_db twice to verify idempotency
        init_db(&conn).expect("first init_db");
        init_db(&conn).expect("second init_db");

        let proj_cols = table_columns(&conn, "projects").unwrap();
        assert!(proj_cols.contains("local_path"));
        assert!(proj_cols.contains("remote_todos_json"));
        assert!(proj_cols.contains("remote_todos_synced_at"));

        let ev_cols = table_columns(&conn, "evidence").unwrap();
        for col in [
            "input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "cost_usd",
            "cost_status",
        ] {
            assert!(ev_cols.contains(col), "missing evidence.{col}");
        }
    }

    #[test]
    fn test_save_and_get_project_remote_todos() {
        let conn = setup_db();
        create_project(
            &conn,
            &json!({
                "project_id": "proj-remote-save",
                "repo": "acme/remote-save",
            }),
        )
        .expect("create project");

        assert!(get_project_remote_todos(&conn, "proj-remote-save")
            .expect("initial remote todos")
            .is_none());

        let summary = json!({
            "done": 3,
            "total": 5,
            "pct": 60,
            "sources": [{"path": "github:TODO.md", "done": 3, "total": 5}],
            "open_items": ["Remote open"],
        });
        let raw = serde_json::to_string(&summary).unwrap();
        save_project_remote_todos(&conn, "proj-remote-save", &raw, 123_456)
            .expect("save remote todos");

        let (parsed, synced_at) = get_project_remote_todos(&conn, "proj-remote-save")
            .expect("get remote todos")
            .expect("stored remote todos");
        assert_eq!(parsed, summary);
        assert_eq!(synced_at, 123_456);

        let (stored_json, stored_synced): (String, i64) = conn
            .query_row(
                "SELECT remote_todos_json, remote_todos_synced_at FROM projects WHERE project_id = 'proj-remote-save'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored_json, raw);
        assert_eq!(stored_synced, 123_456);

        let missing = save_project_remote_todos(&conn, "missing-project", &raw, 1).unwrap_err();
        assert!(matches!(missing, DbError::NotFound(_)));

        conn.execute(
            "UPDATE projects SET remote_todos_json = '{not-json' WHERE project_id = 'proj-remote-save'",
            [],
        )
        .unwrap();
        assert!(get_project_remote_todos(&conn, "proj-remote-save")
            .expect("invalid stored json")
            .is_none());
    }

    #[test]
    fn test_project_summary_remote_fallback_and_local_precedence() {
        let conn = setup_db();
        create_project(
            &conn,
            &json!({
                "project_id": "proj-remote-fallback",
                "repo": "acme/remote-fallback",
            }),
        )
        .expect("create project");

        let remote_summary = json!({
            "done": 3,
            "total": 5,
            "pct": 60,
            "sources": [{"path": "github:TODO.md", "done": 3, "total": 5}],
            "open_items": ["Remote open"],
            "source": "local"
        });
        let raw_remote = serde_json::to_string(&remote_summary).unwrap();
        save_project_remote_todos(&conn, "proj-remote-fallback", &raw_remote, 77_777)
            .expect("save remote");

        let remote_only = get_project(&conn, "proj-remote-fallback")
            .unwrap()
            .expect("project");
        assert_eq!(remote_only["summary"]["repo_todos"]["source"], "github");
        assert_eq!(remote_only["summary"]["repo_todos"]["done"], 3);
        assert_eq!(remote_only["summary"]["repo_todos"]["total"], 5);
        assert_eq!(
            remote_only["summary"]["repo_todos"]["open_items"],
            json!(["Remote open"])
        );

        let tmp_repo = std::env::temp_dir().join(format!(
            "teamd_remote_precedence_{}_{}",
            std::process::id(),
            new_id("")
        ));
        fs::create_dir_all(&tmp_repo).unwrap();
        fs::write(
            tmp_repo.join("TODO.md"),
            "- [x] Local done\n- [ ] Local open\n",
        )
        .unwrap();
        let local_path = tmp_repo.to_string_lossy().to_string();

        update_project(
            &conn,
            "proj-remote-fallback",
            &json!({ "local_path": local_path }),
        )
        .expect("set local path");
        let local_proj = get_project(&conn, "proj-remote-fallback")
            .unwrap()
            .expect("project");
        assert_eq!(local_proj["summary"]["repo_todos"]["source"], "local");
        assert_eq!(local_proj["summary"]["repo_todos"]["done"], 1);
        assert_eq!(local_proj["summary"]["repo_todos"]["total"], 2);
        assert_eq!(
            local_proj["summary"]["repo_todos"]["open_items"],
            json!(["Local open"])
        );

        let missing_local = tmp_repo.join("missing").to_string_lossy().to_string();
        update_project(
            &conn,
            "proj-remote-fallback",
            &json!({ "local_path": missing_local }),
        )
        .expect("set missing local path");
        let fallback_proj = get_project(&conn, "proj-remote-fallback")
            .unwrap()
            .expect("project");
        assert_eq!(fallback_proj["summary"]["repo_todos"]["source"], "github");
        assert_eq!(fallback_proj["summary"]["repo_todos"]["done"], 3);

        update_project(
            &conn,
            "proj-remote-fallback",
            &json!({ "local_path": "" }),
        )
        .expect("clear local path");
        let empty_local_proj = get_project(&conn, "proj-remote-fallback")
            .unwrap()
            .expect("project");
        assert_eq!(empty_local_proj["summary"]["repo_todos"]["source"], "github");

        conn.execute(
            "UPDATE projects SET remote_todos_json = 'not-json' WHERE project_id = 'proj-remote-fallback'",
            [],
        )
        .unwrap();
        let invalid_remote_proj = get_project(&conn, "proj-remote-fallback")
            .unwrap()
            .expect("project");
        assert!(invalid_remote_proj["summary"].get("repo_todos").is_none());

        let _ = fs::remove_dir_all(&tmp_repo);
    }

    #[test]
    fn test_projects_local_path_repo_todos_and_telemetry_overview() {
        let conn = setup_db();

        // Create a temporary repo with TODO.md and .sdd/specs/core/tasks.md
        let tmp_repo = std::env::temp_dir().join(format!(
            "teamd_proj_todos_{}_{}",
            std::process::id(),
            new_id("")
        ));
        fs::create_dir_all(tmp_repo.join(".sdd").join("specs").join("core")).unwrap();
        fs::write(
            tmp_repo.join("TODO.md"),
            "- [x] Wire telemetry\n- [ ] Ship UI panel\n```md\n- [ ] Ignored fenced\n```\n",
        )
        .unwrap();
        fs::write(
            tmp_repo.join(".sdd").join("specs").join("core").join("tasks.md"),
            "* [X] Add migration\n* [ ] Write release notes\n",
        )
        .unwrap();

        let repo_str = tmp_repo.to_string_lossy().to_string();

        // Create project with local_path
        let p1 = create_project(
            &conn,
            &json!({
                "project_id": "proj-alpha",
                "repo": "acme/alpha",
                "name": "Alpha",
                "local_path": repo_str,
            }),
        )
        .expect("create proj-alpha");
        assert_eq!(p1["local_path"], repo_str);
        assert_eq!(p1["summary"]["repo_todos"]["done"], 2);
        assert_eq!(p1["summary"]["repo_todos"]["total"], 4);
        assert_eq!(p1["summary"]["repo_todos"]["pct"], 50);
        assert_eq!(
            p1["summary"]["repo_todos"]["open_items"],
            json!(["Ship UI panel", "Write release notes"])
        );
        assert_eq!(p1["summary"]["telemetry"]["evidence_count"], 0);

        // Create second project without local_path (defaults to "")
        let p2 = create_project(
            &conn,
            &json!({
                "project_id": "proj-beta",
                "repo": "acme/beta",
            }),
        )
        .expect("create proj-beta");
        assert_eq!(p2["local_path"], "");
        assert!(p2["summary"].get("repo_todos").is_none());

        // Seed devices, areas, tasks, and evidence with telemetry for both projects
        let now = now_ms();
        conn.execute(
            "INSERT INTO devices (host_id, display_name, token_hash, status, created_at)
             VALUES ('h1', 'Host 1', 'hash', 'active', ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, approved_by, approved_at, created_at)
             VALUES ('a-alpha', 'proj-alpha', 'core', '[\"src/**\"]', 'area/core', 'abc', 'human', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, approved_by, approved_at, created_at)
             VALUES ('a-beta', 'proj-beta', 'core', '[\"src/**\"]', 'area/core', 'def', 'human', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, created_by, created_at, updated_at)
             VALUES ('T-A1', 'proj-alpha', 'a-alpha', 'Alpha Task', 'human', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, created_by, created_at, updated_at)
             VALUES ('T-B1', 'proj-beta', 'a-beta', 'Beta Task', 'human', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status, target_head,
                decision, reporter_host_id, reporter_peer_id, verdict_sha256, payload_path,
                valid, reported_at, received_at,
                input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_usd, cost_status
            ) VALUES
                ('EV-1', 'k1', 'T-A1', 'fk1', 'ok', '1111111', 'pass', 'h1', 'p1', 's1', '/tmp/1.json', 1, ?1, ?1, 1000, 400, 200, 50, 0.03, 'reported'),
                ('EV-2', 'k2', 'T-A1', 'fk2', 'ok', '2222222', 'rework', 'h1', 'p1', 's2', '/tmp/2.json', 1, ?1, ?1, 500, 100, 0, 0, 0.0, 'unknown'),
                ('EV-3', 'k3', 'T-B1', 'fk3', 'ok', '3333333', 'pass', 'h1', 'p1', 's3', '/tmp/3.json', 1, ?1, ?1, 2000, 800, 300, 100, 0.07, 'estimated')",
            rusqlite::params![now],
        )
        .unwrap();

        // Project-scoped telemetry summary
        let alpha_telem = get_telemetry_summary(&conn, Some("proj-alpha")).unwrap();
        assert_eq!(alpha_telem["total_input_tokens"], 1500);
        assert_eq!(alpha_telem["total_output_tokens"], 500);
        assert_eq!(alpha_telem["total_cache_tokens"], 250);
        assert!((alpha_telem["total_cost_usd"].as_f64().unwrap() - 0.03).abs() < 1e-9);
        assert_eq!(alpha_telem["evidence_count"], 2);
        assert_eq!(alpha_telem["cost_known_count"], 1);

        // Global telemetry summary & overview
        let ov_all = get_overview(&conn, None, None).unwrap();
        assert_eq!(ov_all["telemetry"]["total_input_tokens"], 3500);
        assert_eq!(ov_all["telemetry"]["total_output_tokens"], 1300);
        assert_eq!(ov_all["telemetry"]["total_cache_tokens"], 650);
        assert!((ov_all["telemetry"]["total_cost_usd"].as_f64().unwrap() - 0.10).abs() < 1e-9);
        assert_eq!(ov_all["telemetry"]["evidence_count"], 3);
        assert_eq!(ov_all["telemetry"]["cost_known_count"], 2);

        // Overview filtered by project_id + projects list carries per-project telemetry & repo_todos
        let ov_alpha = get_overview(&conn, Some("proj-alpha"), None).unwrap();
        assert_eq!(ov_alpha["telemetry"]["evidence_count"], 2);
        assert_eq!(ov_alpha["telemetry"]["total_input_tokens"], 1500);

        let projects = ov_alpha["projects"].as_array().unwrap();
        let alpha_proj = projects
            .iter()
            .find(|p| p["project_id"] == "proj-alpha")
            .unwrap();
        assert_eq!(alpha_proj["local_path"], repo_str);
        assert_eq!(alpha_proj["summary"]["repo_todos"]["done"], 2);
        assert_eq!(alpha_proj["summary"]["repo_todos"]["total"], 4);
        assert_eq!(alpha_proj["summary"]["telemetry"]["total_input_tokens"], 1500);
        assert_eq!(alpha_proj["summary"]["telemetry"]["cost_known_count"], 1);

        // update_project can clear or change local_path
        let updated = update_project(
            &conn,
            "proj-alpha",
            &json!({ "local_path": "/nonexistent/path/for/test" }),
        )
        .unwrap();
        assert_eq!(updated["local_path"], "/nonexistent/path/for/test");
        assert!(updated["summary"].get("repo_todos").is_none());

        let _ = fs::remove_dir_all(&tmp_repo);
    }
