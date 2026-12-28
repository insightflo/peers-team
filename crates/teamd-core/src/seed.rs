//! Realistic Korean demo seed data for `teamd-core` (100% parity with `teamd/seed.py`).

use rusqlite::Connection;
use serde_json::{json, Value};

use crate::db::{hash_token, now_ms, with_transaction, DbError};

const DAY_MS: i64 = 24 * 3600 * 1000;
const HOUR_MS: i64 = 3600 * 1000;
const MIN_MS: i64 = 60 * 1000;

/// Format epoch milliseconds as an RFC 3339 UTC timestamp (no external deps).
fn iso_utc(ms: i64) -> String {
    const SECS_PER_DAY: i64 = 86_400;
    let days = ms.div_euclid(SECS_PER_DAY);
    let secs_of_day = ms.rem_euclid(SECS_PER_DAY);
    // Howard Hinnant's civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 146_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    let hh = secs_of_day / 3600;
    let mm = (secs_of_day % 3600) / 60;
    let ss = secs_of_day % 60;
    format!("{year:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

/// Build one recent-commit JSON entry.
fn commit_json(sha: &str, message: &str, author: &str, ts: i64) -> Value {
    json!({
        "sha": sha,
        "short_sha": sha.chars().take(7).collect::<String>(),
        "message": message,
        "author": author,
        "date": iso_utc(ts),
        "url": format!("https://github.com/insightflo/peers-bridge/commit/{sha}"),
    })
}

/// Populate realistic Korean demo data.
///
/// When `force == false`, inserts only if the `projects` table is empty.
/// When `force == true`, clears all 10 tables in FK-safe order and re-inserts.
pub fn seed_demo_data(conn: &Connection, force: bool) -> Result<(), DbError> {
    let existing: i64 = conn.query_row("SELECT COUNT(*) FROM projects", [], |row| row.get(0))?;
    if existing > 0 && !force {
        return Ok(());
    }

    let ts = now_ms();

    with_transaction(conn, |c| {
        if force {
            for table in [
                "task_comments",
                "thread_comments",
                "threads",
                "task_audit",
                "evidence",
                "tasks",
                "project_members",
                "areas",
                "members",
                "devices",
                "person_invites",
                "person_projects",
                "people",
                "milestones",
                "projects",
            ] {
                c.execute(&format!("DELETE FROM {table}"), [])?;
            }
        }

        // 1. Project
        c.execute(
            "INSERT INTO projects (
                project_id, repo, default_branch, ci_ready, drift_warn_n, created_at
            ) VALUES (?1, ?2, 'main', 1, 20, ?3)",
            rusqlite::params!["peers-bridge", "insightflo/peers-bridge", ts - 14 * DAY_MS],
        )?;

        // 2. Milestones
        let milestones = [
            (
                "M1",
                "peers-bridge",
                "v0.2 분산 검증 파이프라인",
                "A1·맥 reporter 증거 수신 + area-check CI 통과 + 머지 트레인 1회 실증",
                ts - 7 * DAY_MS,
                ts + 2 * DAY_MS,
                "at_risk",
                10i64,
                ts - 10 * DAY_MS,
                ts - 1 * HOUR_MS,
            ),
            (
                "M2",
                "peers-bridge",
                "Phase 2 교차 장치 자동화",
                "교차 장치 verifier 자동 배정 + 선행 머지 후 리베이스 과제 자동 생성",
                ts + 3 * DAY_MS,
                ts + 14 * DAY_MS,
                "planned",
                20i64,
                ts - 7 * DAY_MS,
                ts - 2 * DAY_MS,
            ),
        ];
        {
            let mut stmt = c.prepare(
                "INSERT INTO milestones (
                    milestone_id, project_id, title, goal_criteria, start_at, due_at,
                    status, sort_order, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?;
            for m in &milestones {
                stmt.execute(rusqlite::params![
                    m.0, m.1, m.2, m.3, m.4, m.5, m.6, m.7, m.8, m.9
                ])?;
            }
        }

        // 3. Devices
        let devices = [
            (
                "a1",
                "A1 서버 (Ubuntu)",
                "100.64.0.11",
                hash_token("dev-token-a1-demo"),
                "active",
                ts - 2 * MIN_MS,
                ts - 14 * DAY_MS,
            ),
            (
                "win",
                "Windows 데스크탑",
                "100.64.0.22",
                hash_token("dev-token-win-demo"),
                "active",
                ts - 5 * MIN_MS,
                ts - 12 * DAY_MS,
            ),
            (
                "mac",
                "MacBook Pro (대표)",
                "100.64.0.33",
                hash_token("dev-token-mac-demo"),
                "active",
                ts - 1 * MIN_MS,
                ts - 14 * DAY_MS,
            ),
        ];
        {
            let mut stmt = c.prepare(
                "INSERT INTO devices (
                    host_id, display_name, tailscale_ip, token_hash, status,
                    last_seen_at, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for d in &devices {
                stmt.execute(rusqlite::params![d.0, d.1, d.2, d.3, d.4, d.5, d.6])?;
            }
        }

        // 4. Members (no active_tasks column — always computed live)
        let members = [
            (
                "a1-coder",
                "a1",
                "openbot-a1",
                "A1 코더",
                "coder",
                json!(["python", "sqlite", "api"]).to_string(),
                2i64,
                1i64,
                ts - 14 * DAY_MS,
            ),
            (
                "win-coder",
                "win",
                "openbot-win",
                "Win 코더",
                "coder",
                json!(["typescript", "web", "ui"]).to_string(),
                2i64,
                1i64,
                ts - 12 * DAY_MS,
            ),
            (
                "mac-coder",
                "mac",
                "openbot-mac-coder",
                "Mac 코더",
                "coder",
                json!(["python", "docs", "git"]).to_string(),
                2i64,
                1i64,
                ts - 14 * DAY_MS,
            ),
            (
                "mac-verifier",
                "mac",
                "openbot-mac-verifier",
                "Mac 검증자",
                "verifier",
                json!(["review", "security", "ci"]).to_string(),
                2i64,
                1i64,
                ts - 14 * DAY_MS,
            ),
        ];
        {
            let mut stmt = c.prepare(
                "INSERT INTO members (
                    peer_id, host_id, agent_id, display_name, role, skills,
                    capacity, active, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for m in &members {
                stmt.execute(rusqlite::params![
                    m.0, m.1, m.2, m.3, m.4, m.5, m.6, m.7, m.8
                ])?;
            }
        }

        // 5. Areas (with realistic git/PR context — UXI-R01)
        struct AreaSeed<'a> {
            area_id: &'a str,
            name: &'a str,
            scope_globs: String,
            branch: &'a str,
            branch_mode: &'a str,
            owner_host_id: &'a str,
            base_commit: &'a str,
            merge_order: String,
            branch_state: &'a str,
            head_sha: &'a str,
            ahead_by: i64,
            behind_by: i64,
            open_pr_number: Option<i64>,
            ci_status: Option<&'a str>,
            mergeable_state: Option<&'a str>,
            area_violation: i64,
            last_synced_at: Option<i64>,
            approved_by: Option<&'a str>,
            approved_at: Option<i64>,
            created_at: i64,
            recent_commits: Vec<Value>,
            pr_title: Option<&'a str>,
            pr_summary: Option<&'a str>,
            pr_additions: i64,
            pr_deletions: i64,
            pr_changed_files: i64,
            pr_files: Vec<Value>,
            ci_checks: Vec<Value>,
        }
        let ci = |name: &str, conclusion: &str| {
            json!({
                "name": name,
                "status": "completed",
                "conclusion": conclusion,
                "url": format!("https://github.com/insightflo/peers-bridge/actions/runs/{name}-run"),
            })
        };
        let file = |filename: &str, status: &str, additions: i64, deletions: i64, violation: bool| {
            json!({
                "filename": filename,
                "status": status,
                "additions": additions,
                "deletions": deletions,
                "violation": violation,
            })
        };
        let areas = [
            AreaSeed {
                area_id: "shared",
                name: "shared",
                scope_globs: json!(["src/shared/**"]).to_string(),
                branch: "area/shared",
                branch_mode: "direct",
                owner_host_id: "a1",
                base_commit: "9c1e4a2",
                merge_order: json!([]).to_string(),
                branch_state: "ready",
                head_sha: "a1b2c3d",
                ahead_by: 2,
                behind_by: 0,
                open_pr_number: Some(41),
                ci_status: Some("passing"),
                mergeable_state: Some("clean"),
                area_violation: 0,
                last_synced_at: Some(ts - 3 * MIN_MS),
                approved_by: Some("human"),
                approved_at: Some(ts - 10 * DAY_MS),
                created_at: ts - 10 * DAY_MS,
                recent_commits: vec![
                    commit_json("a1b2c3d4e5f60718293a4b5c6d7e8f9012345678", "feat(shared): v2 스키마 배열 필드 보장", "A1 코더", ts - 6 * HOUR_MS),
                    commit_json("b2c3d4e5f60718293a4b5c6d7e8f9012345678a1", "chore(shared): 타입 lint 규칙 추가", "A1 코더", ts - 2 * DAY_MS),
                    commit_json("c3d4e5f60718293a4b5c6d7e8f9012345678a1b2", "refactor(shared): 증거 메타 필드 표준화", "A1 코더", ts - 4 * DAY_MS),
                ],
                pr_title: Some("feat(shared): v2 스키마 배열 필드 보장"),
                pr_summary: Some("v2 스키마에서 area_progress·bottleneks 필드를 항상 배열로 보장하고 증거 메타 필드를 표준화한다. api·web 영역의 파생 타입 정리를 위해 먼저 병합이 필요하다."),
                pr_additions: 184,
                pr_deletions: 62,
                pr_changed_files: 2,
                pr_files: vec![
                    file("src/shared/types.ts", "modified", 142, 38, false),
                    file("src/shared/meta.ts", "added", 42, 0, false),
                ],
                ci_checks: vec![ci("cargo-test", "success"), ci("type-check", "success")],
            },
            AreaSeed {
                area_id: "api",
                name: "api",
                scope_globs: json!(["src/api/**"]).to_string(),
                branch: "area/api",
                branch_mode: "two_tier",
                owner_host_id: "a1",
                base_commit: "9c1e4a2",
                merge_order: json!(["shared"]).to_string(),
                branch_state: "active",
                head_sha: "d4e5f6a",
                ahead_by: 5,
                behind_by: 1,
                open_pr_number: Some(42),
                ci_status: Some("pending"),
                mergeable_state: Some("clean"),
                area_violation: 0,
                last_synced_at: Some(ts - 3 * MIN_MS),
                approved_by: Some("human"),
                approved_at: Some(ts - 10 * DAY_MS),
                created_at: ts - 10 * DAY_MS + 1000,
                recent_commits: vec![
                    commit_json("d4e5f6a7b8c90123456789abcdef0123456789ab", "feat(api): users.legacy_col 정리 마이그레이션", "A1 코더", ts - 5 * HOUR_MS),
                    commit_json("e5f6a708192a3b4c5d6e7f8091a2b3c4d5e6f70", "fix(api): 백업 스냅샷 보관 로직 보강", "A1 코더", ts - 1 * DAY_MS),
                    commit_json("f6a708192a3b4c5d6e7f8091a2b3c4d5e6f708", "test(api): 마이그레이션 롤백 시나리오 추가", "A1 코더", ts - 3 * DAY_MS),
                    commit_json("07a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a", "chore(api): 스키마 lint 규칙 동기화", "A1 코더", ts - 5 * DAY_MS),
                ],
                pr_title: Some("feat(api): users.legacy_col 정리 마이그레이션"),
                pr_summary: Some("users.legacy_col 삭제 마이그레이션을 적용한다. 백업 스냅샷 보관 후 DROP COLUMN을 진행하나 schema-migration-guard가 실패해 승인 대기 중이다."),
                pr_additions: 312,
                pr_deletions: 96,
                pr_changed_files: 3,
                pr_files: vec![
                    file("src/api/schema.sql", "modified", 128, 44, false),
                    file("src/api/migrations/001_drop_legacy.sql", "added", 76, 0, false),
                    file("src/api/backup.py", "modified", 108, 52, false),
                ],
                ci_checks: vec![ci("cargo-test", "success"), ci("schema-migration-guard", "failure")],
            },
            AreaSeed {
                area_id: "web",
                name: "web",
                scope_globs: json!(["src/web/**"]).to_string(),
                branch: "area/web",
                branch_mode: "two_tier",
                owner_host_id: "win",
                base_commit: "9c1e4a2",
                merge_order: json!(["shared", "api"]).to_string(),
                branch_state: "drift_warn",
                head_sha: "7890abc",
                ahead_by: 4,
                behind_by: 22,
                open_pr_number: Some(43),
                ci_status: Some("failing"),
                mergeable_state: Some("dirty"),
                area_violation: 1,
                last_synced_at: Some(ts - 3 * MIN_MS),
                approved_by: Some("human"),
                approved_at: Some(ts - 9 * DAY_MS),
                created_at: ts - 9 * DAY_MS,
                recent_commits: vec![
                    commit_json("7890abcdef0123456789abcdef0123456789abcd", "feat(web): DriftBadge 컴포넌트 추가", "Win 코더", ts - 3 * HOUR_MS),
                    commit_json("890abcdef0123456789abcdef0123456789abcde", "feat(web): 파이프라인 타임라인 라일 렌더링", "Win 코더", ts - 2 * DAY_MS),
                    commit_json("90abcdef0123456789abcdef0123456789abcdef", "fix(web): 모바일 스테이지 필터 터치 영역 수정", "Win 코더", ts - 4 * DAY_MS),
                ],
                pr_title: Some("feat(web): 영역·브랜치 드리프트 표시 구현"),
                pr_summary: Some("팀 대시보드에 영역·브랜치 드리프트 표시를 추가한다. DriftBadge 타입이 필요해 임시로 shared/types.ts를 수정했으나 area-scope-check가 실패했다."),
                pr_additions: 486,
                pr_deletions: 74,
                pr_changed_files: 3,
                pr_files: vec![
                    file("src/web/components/DriftBadge.tsx", "added", 216, 0, false),
                    file("src/web/views/Pipeline.tsx", "modified", 198, 58, false),
                    file("src/shared/types.ts", "modified", 72, 16, true),
                ],
                ci_checks: vec![
                    ci("cargo-test", "success"),
                    ci("area-scope-check", "failure"),
                    ci("web-build", "success"),
                ],
            },
            AreaSeed {
                area_id: "docs",
                name: "docs",
                scope_globs: json!(["docs/**"]).to_string(),
                branch: "area/docs",
                branch_mode: "direct",
                owner_host_id: "mac",
                base_commit: "9c1e4a2",
                merge_order: json!([]).to_string(),
                branch_state: "merged",
                head_sha: "9c1e4a2",
                ahead_by: 0,
                behind_by: 0,
                open_pr_number: Some(39),
                ci_status: Some("passing"),
                mergeable_state: Some("clean"),
                area_violation: 0,
                last_synced_at: Some(ts - 3 * MIN_MS),
                approved_by: Some("human"),
                approved_at: Some(ts - 11 * DAY_MS),
                created_at: ts - 11 * DAY_MS,
                recent_commits: vec![
                    commit_json("9c1e4a2b3c4d5e6f708192a3b4c5d6e7f8091a2b", "docs: v0.2 분산 검증 파이프라인 설계 문서", "Mac 코더", ts - 3 * DAY_MS),
                    commit_json("1e2f3a4b5c6d7e8f901a2b3c4d5e6f708192a3b4", "docs: CI 블루프린트 area-check 게이트 명시", "Mac 코더", ts - 4 * DAY_MS),
                ],
                pr_title: Some("docs: v0.2 분산 검증 파이프라인 설계"),
                pr_summary: Some("v0.2 분산 검증 파이프라인 설계 문서를 추가한다. 검증 대기 병목 분석과 area-check CI 게이트 설계를 포함한다."),
                pr_additions: 642,
                pr_deletions: 18,
                pr_changed_files: 2,
                pr_files: vec![
                    file("docs/specs/v0.2-pipeline.md", "added", 608, 0, false),
                    file("docs/README.md", "modified", 34, 18, false),
                ],
                ci_checks: vec![ci("cargo-test", "success"), ci("docs-link-check", "success")],
            },
            AreaSeed {
                area_id: "infra",
                name: "infra",
                scope_globs: json!([".github/**"]).to_string(),
                branch: "area/infra",
                branch_mode: "direct",
                owner_host_id: "mac",
                base_commit: "9c1e4a2",
                merge_order: json!([]).to_string(),
                branch_state: "provisioned",
                head_sha: "9c1e4a2",
                ahead_by: 0,
                behind_by: 0,
                open_pr_number: None,
                ci_status: None,
                mergeable_state: None,
                area_violation: 0,
                last_synced_at: None,
                approved_by: None,
                approved_at: None,
                created_at: ts - 1 * DAY_MS,
                recent_commits: vec![
                    commit_json("2f3a4b5c6d7e8f901a2b3c4d5e6f708192a3b4c", "ci(infra): area-scope-check 워크플로우 초안", "Mac 코더", ts - 12 * HOUR_MS),
                    commit_json("3a4b5c6d7e8f901a2b3c4d5e6f708192a3b4c5", "chore(infra): 셀프 호스티드 러너 라벨 정리", "Mac 코더", ts - 2 * DAY_MS),
                ],
                pr_title: None,
                pr_summary: None,
                pr_additions: 0,
                pr_deletions: 0,
                pr_changed_files: 0,
                pr_files: vec![],
                ci_checks: vec![],
            },
        ];
        {
            let mut stmt = c.prepare(
                "INSERT INTO areas (
                    area_id, project_id, name, scope_globs, branch, branch_mode,
                    owner_host_id, base_commit, merge_order, branch_state,
                    head_sha, ahead_by, behind_by, open_pr_number, ci_status,
                    mergeable_state, area_violation, last_synced_at,
                    approved_by, approved_at, created_at,
                    recent_commits_json, pr_title, pr_summary,
                    pr_additions, pr_deletions, pr_changed_files,
                    pr_files_json, ci_checks_json
                ) VALUES (
                    ?1, 'peers-bridge', ?2, ?3, ?4, ?5,
                    ?6, ?7, ?8, ?9,
                    ?10, ?11, ?12, ?13, ?14,
                    ?15, ?16, ?17,
                    ?18, ?19, ?20,
                    ?21, ?22, ?23,
                    ?24, ?25, ?26,
                    ?27, ?28
                )",
            )?;
            for a in &areas {
                stmt.execute(rusqlite::params![
                    a.area_id,
                    a.name,
                    a.scope_globs,
                    a.branch,
                    a.branch_mode,
                    a.owner_host_id,
                    a.base_commit,
                    a.merge_order,
                    a.branch_state,
                    a.head_sha,
                    a.ahead_by,
                    a.behind_by,
                    a.open_pr_number,
                    a.ci_status,
                    a.mergeable_state,
                    a.area_violation,
                    a.last_synced_at,
                    a.approved_by,
                    a.approved_at,
                    a.created_at,
                    serde_json::to_string(&a.recent_commits).unwrap(),
                    a.pr_title,
                    a.pr_summary,
                    a.pr_additions,
                    a.pr_deletions,
                    a.pr_changed_files,
                    serde_json::to_string(&a.pr_files).unwrap(),
                    serde_json::to_string(&a.ci_checks).unwrap(),
                ])?;
            }
        }

        // 6. Tasks (8 total: M1 x 6, M2 x 2; includes 2 subtasks T-03->T-02, T-05->T-04)
        struct TaskSeed<'a> {
            task_id: &'a str,
            milestone_id: &'a str,
            area_id: &'a str,
            parent_task_id: Option<&'a str>,
            title: &'a str,
            priority: &'a str,
            start_at: i64,
            due_at: i64,
            depends_on: String,
            sort_order: i64,
            assignee_id: Option<&'a str>,
            verifier_id: Option<&'a str>,
            status: &'a str,
            attempt: i64,
            broker_msg_id: Option<i64>,
            fork_id: Option<&'a str>,
            target_head: Option<&'a str>,
            branch: &'a str,
            pr_number: Option<i64>,
            merge_sha: Option<&'a str>,
            lease_until: Option<i64>,
            last_heartbeat: Option<i64>,
            reworks: i64,
            created_at: i64,
            updated_at: i64,
            description: &'a str,
            spec_path: Option<&'a str>,
            spec_url: Option<&'a str>,
            issue_number: Option<i64>,
            issue_url: Option<&'a str>,
            acceptance_criteria: Vec<Value>,
        }
        let ac = |id: &str, text: &str, done: bool| {
            json!({"id": id, "text": text, "done": done})
        };
        let tasks = [
            TaskSeed {
                task_id: "T-01",
                milestone_id: "M1",
                area_id: "docs",
                parent_task_id: None,
                title: "설계 문서 v0.2 및 CI 블루프린트 반영",
                priority: "P1",
                start_at: ts - 7 * DAY_MS,
                due_at: ts - 2 * DAY_MS,
                depends_on: json!([]).to_string(),
                sort_order: 10,
                assignee_id: Some("mac-coder"),
                verifier_id: Some("mac-verifier"),
                status: "done",
                attempt: 1,
                broker_msg_id: Some(101),
                fork_id: Some("fk_docs_01"),
                target_head: Some("e1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6c7d8e9f0"),
                branch: "area/docs",
                pr_number: Some(39),
                merge_sha: Some("9c1e4a2"),
                lease_until: None,
                last_heartbeat: Some(ts - 3 * DAY_MS),
                reworks: 0,
                created_at: ts - 6 * DAY_MS,
                updated_at: ts - 3 * DAY_MS,
                description: "v0.1 단일 검증자 구조의 병목을 분석해 v0.2 분산 검증 파이프라인 설계를 문서화한다. A1·맥 reporter 증거 이중 수신, area-check CI 게이트, 머지 트레인 1회 실증 시나리오를 포함한다.",
                spec_path: Some("docs/specs/v0.2-pipeline.md"),
                spec_url: Some("https://github.com/insightflo/peers-bridge/blob/main/docs/specs/v0.2-pipeline.md"),
                issue_number: Some(101),
                issue_url: Some("https://github.com/insightflo/peers-bridge/issues/101"),
                acceptance_criteria: vec![
                    ac("ac-1", "검증 대기 시간 p50/p95 병목 분석 수치 기재", true),
                    ac("ac-2", "area → CI → 머지 트레인 → 배포 파이프라인 다이어그램 포함", true),
                    ac("ac-3", "CI 블루프린트에 area-check 게이트 명시", true),
                ],
            },
            TaskSeed {
                task_id: "T-02",
                milestone_id: "M1",
                area_id: "shared",
                parent_task_id: None,
                title: "공통 타입 패키지(src/shared/types.ts) v2 스키마 정의",
                priority: "P0",
                start_at: ts - 6 * DAY_MS,
                due_at: ts - 1 * DAY_MS,
                depends_on: json!([]).to_string(),
                sort_order: 20,
                assignee_id: Some("a1-coder"),
                verifier_id: Some("mac-verifier"),
                status: "done",
                attempt: 1,
                broker_msg_id: Some(102),
                fork_id: Some("fk_shared_02"),
                target_head: Some("11223344556677889900aabbccddeeff00112233"),
                branch: "area/shared",
                pr_number: Some(40),
                merge_sha: Some("a1b2c3d"),
                lease_until: None,
                last_heartbeat: Some(ts - 2 * DAY_MS),
                reworks: 0,
                created_at: ts - 5 * DAY_MS,
                updated_at: ts - 2 * DAY_MS,
                description: "v1 응답 스키마의 null-가능 필드를 정리하고 v2 계약을 정의한다. area_progress·bottlenecks는 항상 배열을 보장하고 증거 메타 필드를 표준화한다.",
                spec_path: Some("docs/specs/v2-schema.md"),
                spec_url: Some("https://github.com/insightflo/peers-bridge/blob/main/docs/specs/v2-schema.md"),
                issue_number: Some(102),
                issue_url: Some("https://github.com/insightflo/peers-bridge/issues/102"),
                acceptance_criteria: vec![
                    ac("ac-1", "area_progress·bottleneks 필드 빈 경우 [] 보장", true),
                    ac("ac-2", "증거 메타 필드(task_id/fork_id/area) 표준화", true),
                    ac("ac-3", "v1→v2 마이그레이션 가이드 문서화", true),
                ],
            },
            TaskSeed {
                task_id: "T-03",
                milestone_id: "M1",
                area_id: "shared",
                parent_task_id: Some("T-02"),
                title: "증거 번들 해시·멱등키 유틸리티 추가",
                priority: "P1",
                start_at: ts - 3 * DAY_MS,
                due_at: ts + 1 * DAY_MS,
                depends_on: json!(["T-02"]).to_string(),
                sort_order: 30,
                assignee_id: Some("a1-coder"),
                verifier_id: Some("mac-verifier"),
                status: "verified",
                attempt: 1,
                broker_msg_id: Some(103),
                fork_id: Some("fk_shared_03"),
                target_head: Some("aabbccddeeff00112233445566778899aabbccdd"),
                branch: "area/shared",
                pr_number: Some(41),
                merge_sha: None,
                lease_until: None,
                last_heartbeat: Some(ts - 4 * HOUR_MS),
                reworks: 0,
                created_at: ts - 4 * DAY_MS,
                updated_at: ts - 4 * HOUR_MS,
                description: "증거 번들의 SHA-256 해시 계산과 멱등키 생성 유틸리티를 src/shared에 추가한다. 중복 수신 시 동일 증거로 병합되도록 키 파생 규칙을 정의한다.",
                spec_path: Some("docs/specs/v0.2-pipeline.md"),
                spec_url: Some("https://github.com/insightflo/peers-bridge/blob/main/docs/specs/v0.2-pipeline.md"),
                issue_number: Some(103),
                issue_url: Some("https://github.com/insightflo/peers-bridge/issues/103"),
                acceptance_criteria: vec![
                    ac("ac-1", "해시 유틸리티 유닛테스트 12개 통과", true),
                    ac("ac-2", "멱속키 파생 규칙 문서화", true),
                    ac("ac-3", "중복 수신 병합 시나리오 통합테스트", false),
                ],
            },
            TaskSeed {
                task_id: "T-04",
                milestone_id: "M1",
                area_id: "api",
                parent_task_id: None,
                title: "api 스키마 마이그레이션 (users.legacy_col 정리)",
                priority: "P0",
                start_at: ts - 2 * DAY_MS,
                due_at: ts + 1 * DAY_MS,
                depends_on: json!(["T-02"]).to_string(),
                sort_order: 40,
                assignee_id: Some("a1-coder"),
                verifier_id: Some("mac-verifier"),
                status: "blocked",
                attempt: 2,
                broker_msg_id: Some(104),
                fork_id: Some("fk_api_04"),
                target_head: Some("deadbeef00112233445566778899aabbccddeeff"),
                branch: "task/T-04",
                pr_number: Some(42),
                merge_sha: None,
                lease_until: None,
                last_heartbeat: Some(ts - 2 * HOUR_MS),
                reworks: 2,
                created_at: ts - 3 * DAY_MS,
                updated_at: ts - 1 * HOUR_MS,
                description: "users.legacy_col을 정리하는 one-way 마이그레이션을 적용한다. DROP COLUMN 전 백업 스냅샷 보관 절차와 롤백 불가 경고를 게이트에 포함해야 한다.",
                spec_path: Some("docs/specs/api-migration-001.md"),
                spec_url: Some("https://github.com/insightflo/peers-bridge/blob/main/docs/specs/api-migration-001.md"),
                issue_number: Some(104),
                issue_url: Some("https://github.com/insightflo/peers-bridge/issues/104"),
                acceptance_criteria: vec![
                    ac("ac-1", "백업 스냅샷 보관 후 DROP COLUMN 실행", false),
                    ac("ac-2", "schema-migration-guard CI 통과", false),
                    ac("ac-3", "롤백 불가 경고 배너 표시", true),
                ],
            },
            TaskSeed {
                task_id: "T-05",
                milestone_id: "M1",
                area_id: "api",
                parent_task_id: Some("T-04"),
                title: "원격 reporter 증거 수신 엔드포인트 구현",
                priority: "P1",
                start_at: ts - 1 * DAY_MS,
                due_at: ts + 2 * DAY_MS,
                depends_on: json!(["T-03"]).to_string(),
                sort_order: 50,
                assignee_id: Some("a1-coder"),
                verifier_id: Some("mac-verifier"),
                status: "verifying",
                attempt: 1,
                broker_msg_id: Some(105),
                fork_id: Some("fk_api_05"),
                target_head: Some("5566778899aabbccddeeff001122334455667788"),
                branch: "task/T-05",
                pr_number: Some(44),
                merge_sha: None,
                lease_until: Some(ts + 20 * MIN_MS),
                last_heartbeat: Some(ts - 5 * MIN_MS),
                reworks: 0,
                created_at: ts - 2 * DAY_MS,
                updated_at: ts - 15 * MIN_MS,
                description: "원격 reporter가 증거를 제출하는 POST /evidence 엔드포인트를 구현한다. 멱등키 중복 처리, 기기 토큰 인증, 검증 상태 전이를 포함한다.",
                spec_path: Some("docs/specs/v0.2-pipeline.md"),
                spec_url: Some("https://github.com/insightflo/peers-bridge/blob/main/docs/specs/v0.2-pipeline.md"),
                issue_number: Some(105),
                issue_url: Some("https://github.com/insightflo/peers-bridge/issues/105"),
                acceptance_criteria: vec![
                    ac("ac-1", "멱등키 중복 수신 시 동일 증거 병합", true),
                    ac("ac-2", "기기 토큰 인증 401/403 처리", true),
                    ac("ac-3", "검증 상태 전이 통합테스트", false),
                ],
            },
            TaskSeed {
                task_id: "T-06",
                milestone_id: "M1",
                area_id: "web",
                parent_task_id: None,
                title: "팀 대시보드 영역·브랜치 드리프트 표시 구현",
                priority: "P1",
                start_at: ts - 2 * DAY_MS,
                due_at: ts + 2 * DAY_MS,
                depends_on: json!(["T-02"]).to_string(),
                sort_order: 60,
                assignee_id: Some("win-coder"),
                verifier_id: Some("mac-verifier"),
                status: "running",
                attempt: 1,
                broker_msg_id: Some(106),
                fork_id: Some("fk_web_06"),
                target_head: Some("99887766554433221100ffeeddccbbaa99887766"),
                branch: "task/T-06",
                pr_number: Some(43),
                merge_sha: None,
                lease_until: Some(ts + 45 * MIN_MS),
                last_heartbeat: Some(ts - 2 * MIN_MS),
                reworks: 1,
                created_at: ts - 2 * DAY_MS,
                updated_at: ts - 2 * MIN_MS,
                description: "팀 대시보드에 영역별 브랜치 드리프트(behind_by) 경로를 DriftBadge로 표시한다. shared 타입 분리 전 임시 수정은 협의 스레드에서 처리한다.",
                spec_path: Some("docs/specs/drift-ui.md"),
                spec_url: Some("https://github.com/insightflo/peers-bridge/blob/main/docs/specs/drift-ui.md"),
                issue_number: Some(106),
                issue_url: Some("https://github.com/insightflo/peers-bridge/issues/106"),
                acceptance_criteria: vec![
                    ac("ac-1", "DriftBadge에 behind_by·mergeable_state 표시", true),
                    ac("ac-2", "영역 위반 배지 표시", false),
                    ac("ac-3", "모바일 화면 오버플로 없음", false),
                ],
            },
            TaskSeed {
                task_id: "T-07",
                milestone_id: "M2",
                area_id: "api",
                parent_task_id: None,
                title: "교차 장치 verifier 자동 배정 스케줄러",
                priority: "P1",
                start_at: ts + 3 * DAY_MS,
                due_at: ts + 10 * DAY_MS,
                depends_on: json!(["T-04"]).to_string(),
                sort_order: 70,
                assignee_id: None,
                verifier_id: None,
                status: "queued",
                attempt: 0,
                broker_msg_id: None,
                fork_id: None,
                target_head: None,
                branch: "task/T-07",
                pr_number: None,
                merge_sha: None,
                lease_until: None,
                last_heartbeat: None,
                reworks: 0,
                created_at: ts - 1 * DAY_MS,
                updated_at: ts - 1 * DAY_MS,
                description: "검증자·피검증자가 같은 호스트에 배정되지 않도록 교차 장치 verifier를 자동 배정하는 스케줄러를 구현한다. T-04 마이그레이션 완료 후 착수한다.",
                spec_path: Some("docs/specs/cross-device-verifier.md"),
                spec_url: Some("https://github.com/insightflo/peers-bridge/blob/main/docs/specs/cross-device-verifier.md"),
                issue_number: Some(107),
                issue_url: Some("https://github.com/insightflo/peers-bridge/issues/107"),
                acceptance_criteria: vec![
                    ac("ac-1", "같은 호스트 배정 방지 규칙 유닛테스트", false),
                    ac("ac-2", "배정 후보 부족 시 needs_human 스레드 개설", false),
                ],
            },
            TaskSeed {
                task_id: "T-08",
                milestone_id: "M2",
                area_id: "web",
                parent_task_id: None,
                title: "선행 머지 후 리베이스 일괄 트리거 UI",
                priority: "P2",
                start_at: ts + 6 * DAY_MS,
                due_at: ts + 12 * DAY_MS,
                depends_on: json!(["T-04"]).to_string(),
                sort_order: 80,
                assignee_id: None,
                verifier_id: None,
                status: "queued",
                attempt: 0,
                broker_msg_id: None,
                fork_id: None,
                target_head: None,
                branch: "task/T-08",
                pr_number: None,
                merge_sha: None,
                lease_until: None,
                last_heartbeat: None,
                reworks: 0,
                created_at: ts - 1 * DAY_MS + 1000,
                updated_at: ts - 1 * DAY_MS + 1000,
                description: "선행 영역 머지 시 drift_warn 상태 영역에 리베이스를 일괄 트리거하는 UI를 구현한다. 진행 상황과 실패 항목을 인플라이트 보드에 표시한다.",
                spec_path: Some("docs/specs/drift-ui.md"),
                spec_url: Some("https://github.com/insightflo/peers-bridge/blob/main/docs/specs/drift-ui.md"),
                issue_number: Some(108),
                issue_url: Some("https://github.com/insightflo/peers-bridge/issues/108"),
                acceptance_criteria: vec![
                    ac("ac-1", "드리프트 영역 일괄 리베이스 버튼", false),
                    ac("ac-2", "실패 항목 재시도 UI", false),
                    ac("ac-3", "진행률 표시", false),
                ],
            },
        ];
        {
            let mut stmt = c.prepare(
                "INSERT INTO tasks (
                    task_id, project_id, milestone_id, area_id, parent_task_id,
                    title, priority, start_at, due_at, depends_on, sort_order,
                    assignee_id, verifier_id,
                    status, attempt, broker_msg_id, fork_id, target_head, branch,
                    pr_number, merge_sha, lease_until, last_heartbeat, reworks,
                    close_reason, created_by, created_at, updated_at,
                    description, spec_url, spec_path, issue_url, issue_number,
                    acceptance_criteria_json
                ) VALUES (
                    ?1, 'peers-bridge', ?2, ?3, ?4,
                    ?5, ?6, ?7, ?8, ?9, ?10,
                    ?11, ?12,
                    ?13, ?14, ?15, ?16, ?17, ?18,
                    ?19, ?20, ?21, ?22, ?23,
                    NULL, 'human', ?24, ?25,
                    ?26, ?27, ?28, ?29, ?30,
                    ?31
                )",
            )?;
            for t in &tasks {
                stmt.execute(rusqlite::params![
                    t.task_id,
                    t.milestone_id,
                    t.area_id,
                    t.parent_task_id,
                    t.title,
                    t.priority,
                    t.start_at,
                    t.due_at,
                    t.depends_on,
                    t.sort_order,
                    t.assignee_id,
                    t.verifier_id,
                    t.status,
                    t.attempt,
                    t.broker_msg_id,
                    t.fork_id,
                    t.target_head,
                    t.branch,
                    t.pr_number,
                    t.merge_sha,
                    t.lease_until,
                    t.last_heartbeat,
                    t.reworks,
                    t.created_at,
                    t.updated_at,
                    t.description,
                    t.spec_url,
                    t.spec_path,
                    t.issue_url,
                    t.issue_number,
                    serde_json::to_string(&t.acceptance_criteria).unwrap(),
                ])?;
            }
        }

        // 7. Task Audit
        let audit_entries = [
            ("T-01", ts - 6 * DAY_MS, "human", "created", json!({"status": "queued", "area_id": "docs"})),
            ("T-01", ts - 5 * DAY_MS, "teamd", "transition", json!({"from": "queued", "to": "running", "assignee_id": "mac-coder"})),
            ("T-01", ts - 4 * DAY_MS, "mac-verifier", "evidence_verified", json!({"decision": "pass", "pr_number": 39})),
            ("T-01", ts - 3 * DAY_MS, "teamd", "transition", json!({"from": "verified", "to": "done", "merge_sha": "9c1e4a2"})),

            ("T-02", ts - 5 * DAY_MS, "human", "created", json!({"status": "queued", "area_id": "shared"})),
            ("T-02", ts - 4 * DAY_MS, "teamd", "transition", json!({"from": "queued", "to": "running", "assignee_id": "a1-coder"})),
            ("T-02", ts - 2 * DAY_MS, "teamd", "transition", json!({"from": "verified", "to": "done", "merge_sha": "a1b2c3d"})),

            ("T-03", ts - 4 * DAY_MS, "human", "created", json!({"status": "queued", "area_id": "shared"})),
            ("T-03", ts - 2 * DAY_MS, "teamd", "transition", json!({"from": "queued", "to": "running", "assignee_id": "a1-coder"})),
            ("T-03", ts - 4 * HOUR_MS, "mac-verifier", "transition", json!({"from": "verifying", "to": "verified", "pr_number": 41})),

            ("T-04", ts - 3 * DAY_MS, "human", "created", json!({"status": "queued", "priority": "P0", "area_id": "api"})),
            ("T-04", ts - 2 * DAY_MS, "teamd", "transition", json!({"from": "queued", "to": "running", "assignee_id": "a1-coder"})),
            ("T-04", ts - 6 * HOUR_MS, "mac-verifier", "rework_requested", json!({"reworks": 2, "reason": "one-way 마이그레이션 백업 계획 누락"})),
            ("T-04", ts - 1 * HOUR_MS, "teamd", "transition", json!({"from": "verifying", "to": "blocked", "reason": "reworks >= 2 및 one-way 위험 확인 필요"})),

            ("T-05", ts - 2 * DAY_MS, "human", "created", json!({"status": "queued", "area_id": "api"})),
            ("T-05", ts - 1 * DAY_MS, "teamd", "transition", json!({"from": "queued", "to": "running", "assignee_id": "a1-coder"})),
            ("T-05", ts - 15 * MIN_MS, "a1-coder", "transition", json!({"from": "running", "to": "verifying", "pr_number": 44})),

            ("T-06", ts - 2 * DAY_MS, "human", "created", json!({"status": "queued", "area_id": "web"})),
            ("T-06", ts - 1 * DAY_MS, "teamd", "transition", json!({"from": "queued", "to": "running", "assignee_id": "win-coder"})),
            ("T-06", ts - 2 * HOUR_MS, "teamd", "area_violation_detected", json!({"pr_number": 43, "file": "src/shared/types.ts"})),

            ("T-07", ts - 1 * DAY_MS, "human", "created", json!({"status": "queued", "depends_on": ["T-04"]})),
            ("T-07", ts - 12 * HOUR_MS, "teamd", "dependency_wait", json!({"waiting_for": "T-04"})),

            ("T-08", ts - 1 * DAY_MS + 1000, "human", "created", json!({"status": "queued", "depends_on": ["T-04"]})),
            ("T-08", ts - 12 * HOUR_MS, "teamd", "dependency_wait", json!({"waiting_for": "T-04"})),
        ];
        {
            let mut stmt = c.prepare(
                "INSERT INTO task_audit (task_id, at, actor, event, detail)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for (tid, at, actor, ev, detail) in &audit_entries {
                stmt.execute(rusqlite::params![tid, at, actor, ev, detail.to_string()])?;
            }
        }

        // 8. Threads (4 threads)
        struct ThreadSeed<'a> {
            thread_id: &'a str,
            area_id: &'a str,
            related_areas: String,
            milestone_id: &'a str,
            task_id: &'a str,
            kind: &'a str,
            severity: &'a str,
            status: &'a str,
            title: &'a str,
            created_by: &'a str,
            resolution: Option<&'a str>,
            decided_by: Option<&'a str>,
            decided_at: Option<i64>,
            created_at: i64,
            updated_at: i64,
        }
        let threads = [
            ThreadSeed {
                thread_id: "THR-01",
                area_id: "api",
                related_areas: json!(["api", "web"]).to_string(),
                milestone_id: "M1",
                task_id: "T-04",
                kind: "risk",
                severity: "warn",
                status: "needs_human",
                title: "[one-way] users.legacy_col 삭제 마이그레이션",
                created_by: "teamd",
                resolution: None,
                decided_by: None,
                decided_at: None,
                created_at: ts - 5 * HOUR_MS,
                updated_at: ts - 1 * HOUR_MS,
            },
            ThreadSeed {
                thread_id: "THR-02",
                area_id: "web",
                related_areas: json!(["web", "shared"]).to_string(),
                milestone_id: "M1",
                task_id: "T-06",
                kind: "blocker",
                severity: "critical",
                status: "needs_human",
                title: "[area-violation] web PR #43이 src/shared/types.ts 수정",
                created_by: "teamd",
                resolution: None,
                decided_by: None,
                decided_at: None,
                created_at: ts - 3 * HOUR_MS,
                updated_at: ts - 30 * MIN_MS,
            },
            ThreadSeed {
                thread_id: "THR-03",
                area_id: "api",
                related_areas: json!(["api", "web"]).to_string(),
                milestone_id: "M1",
                task_id: "T-05",
                kind: "agreement",
                severity: "info",
                status: "open",
                title: "api ↔ web 응답 스키마 v2 필드 병행 협의",
                created_by: "a1-coder",
                resolution: None,
                decided_by: None,
                decided_at: None,
                created_at: ts - 8 * HOUR_MS,
                updated_at: ts - 2 * HOUR_MS,
            },
            ThreadSeed {
                thread_id: "THR-04",
                area_id: "shared",
                related_areas: json!(["shared", "api", "web", "docs"]).to_string(),
                milestone_id: "M1",
                task_id: "T-02",
                kind: "decision",
                severity: "info",
                status: "resolved",
                title: "확정 ADR: 모든 PR 본문에 task_id/fork_id/area 메타 필수",
                created_by: "human",
                resolution: Some("모든 PR 본문 첫 3줄에 task_id:, fork_id:, area: 메타 라인을 필수로 기재하고 CI area-check로 검증한다."),
                decided_by: Some("human"),
                decided_at: Some(ts - 4 * DAY_MS),
                created_at: ts - 5 * DAY_MS,
                updated_at: ts - 4 * DAY_MS,
            },
        ];
        {
            let mut stmt = c.prepare(
                "INSERT INTO threads (
                    thread_id, project_id, area_id, related_areas, milestone_id,
                    task_id, kind, severity, status, title, created_by,
                    resolution, decided_by, decided_at, created_at, updated_at
                ) VALUES (?1, 'peers-bridge', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?;
            for th in &threads {
                stmt.execute(rusqlite::params![
                    th.thread_id,
                    th.area_id,
                    th.related_areas,
                    th.milestone_id,
                    th.task_id,
                    th.kind,
                    th.severity,
                    th.status,
                    th.title,
                    th.created_by,
                    th.resolution,
                    th.decided_by,
                    th.decided_at,
                    th.created_at,
                    th.updated_at,
                ])?;
            }
        }

        // 9. Thread Comments
        let comments = [
            (
                "CMT-01",
                "THR-01",
                "a1-coder",
                "users.legacy_col 삭제는 되돌릴 수 없는 one-way 마이그레이션입니다. 기존 백업 스냅샷 보관 후 DROP COLUMN 진행안을 올립니다.",
                json!(["area:web"]).to_string(),
                Some("PR#42"),
                ts - 4 * HOUR_MS,
            ),
            (
                "CMT-02",
                "THR-01",
                "mac-verifier",
                "web 클라이언트가 구 필드를 참조하는지 확인 완료 전까지 머지 보류(needs_human) 요청합니다.",
                json!(["area:api", "area:web"]).to_string(),
                Some("verdict:fk_api_04"),
                ts - 1 * HOUR_MS,
            ),
            (
                "CMT-03",
                "THR-02",
                "teamd",
                "PR #43 변경 파일 중 src/shared/types.ts가 web 영역 scope_globs(src/web/**) 범위를 벗어났습니다.",
                json!(["area:web", "area:shared"]).to_string(),
                Some("PR#43"),
                ts - 3 * HOUR_MS,
            ),
            (
                "CMT-04",
                "THR-02",
                "win-coder",
                "신규 DriftBadge 타입이 필요해 임시로 shared/types.ts를 수정했습니다. shared 분리 과제로 빼는 것이 맞을지 대표 결정 요청합니다.",
                json!(["area:shared"]).to_string(),
                Some("PR#43"),
                ts - 30 * MIN_MS,
            ),
            (
                "CMT-05",
                "THR-03",
                "win-coder",
                "@area:api v2 응답에서 area_progress와 bottlenecks 필드를 항상 배열로 보장해 주실 수 있나요?",
                json!(["area:api"]).to_string(),
                None,
                ts - 6 * HOUR_MS,
            ),
            (
                "CMT-06",
                "THR-03",
                "a1-coder",
                "@area:web 확인했습니다. 빈 경우에도 null 대신 []를 반환하도록 v2 응답 계약을 맞추겠습니다.",
                json!(["area:web"]).to_string(),
                Some("PR#44"),
                ts - 2 * HOUR_MS,
            ),
            (
                "CMT-07",
                "THR-04",
                "human",
                "영역 감사 자동화를 위해 모든 PR 본문에 task_id/fork_id/area 3개 메타 라인을 강제합니다.",
                json!(["area:shared"]).to_string(),
                Some("PR#40"),
                ts - 4 * DAY_MS,
            ),
        ];
        {
            let mut stmt = c.prepare(
                "INSERT INTO thread_comments (
                    comment_id, thread_id, author, body, mentions, evidence_ref, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for cm in &comments {
                stmt.execute(rusqlite::params![cm.0, cm.1, cm.2, cm.3, cm.4, cm.5, cm.6])?;
            }
        }

        // 10. Task Comments — worklog / blocker / decision entries (UXI-R01)
        let task_comments = [
            (
                "TCMT-01",
                "T-01",
                "mac-coder",
                "worklog",
                "v0.1 병목 분석 수치 정리 완료. p50 검증 대기 38분 → 문서 3장 초안 올림.",
                ts - 5 * DAY_MS,
            ),
            (
                "TCMT-02",
                "T-01",
                "mac-verifier",
                "decision",
                "ADR-04에 따라 모든 PR 본문 첫 3줄에 task_id/fork_id/area 메타 라인을 필수로 기재한다.",
                ts - 3 * DAY_MS,
            ),
            (
                "TCMT-03",
                "T-02",
                "a1-coder",
                "worklog",
                "v2 스키마 초안 커밋 2개 푸시. 배열 보장 필드 4개 정리 완료.",
                ts - 3 * DAY_MS,
            ),
            (
                "TCMT-04",
                "T-03",
                "a1-coder",
                "worklog",
                "해시 유틸리티 구현 완료, 유닛테스트 12개 통과. 중복 수신 병합 통합테스트 작성 중.",
                ts - 6 * HOUR_MS,
            ),
            (
                "TCMT-05",
                "T-04",
                "a1-coder",
                "blocker",
                "users.legacy_col DROP은 one-way 마이그레이션이다. 백업 스냅샷 보관 계획 확정 전까지 진행 불가.",
                ts - 6 * HOUR_MS,
            ),
            (
                "TCMT-06",
                "T-05",
                "a1-coder",
                "worklog",
                "POST /evidence 수신 엔드포인트 구현. 멱등키 중복 처리 포함, 검증 상태 전이 테스트 진행 중.",
                ts - 30 * MIN_MS,
            ),
            (
                "TCMT-07",
                "T-06",
                "win-coder",
                "worklog",
                "DriftBadge 컴포넌트 초안 완료. shared 타입 임시 수정 건은 THR-02에서 협의 중.",
                ts - 2 * HOUR_MS,
            ),
            (
                "TCMT-08",
                "T-07",
                "human",
                "decision",
                "교차 장치 배정은 T-04 마이그레이션 완료 후 착수한다. 후보 부족 시 needs_human 스레드로 승격.",
                ts - 12 * HOUR_MS,
            ),
        ];
        {
            let mut stmt = c.prepare(
                "INSERT INTO task_comments (
                    comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind
                ) VALUES (?1, ?2, ?3, ?4, '[]', NULL, ?5, ?6)",
            )?;
            for cm in &task_comments {
                stmt.execute(rusqlite::params![
                    // (comment_id, task_id, author, entry_kind, body, created_at)
                    cm.0,
                    cm.1,
                    cm.2,
                    cm.4,
                    cm.5,
                    cm.3,
                ])?;
            }
        }

        // 11. Project Members — explicit roster (UXI-R02)
        let project_members = [
            (
                "peers-bridge",
                "mac-coder",
                "리드",
                json!(["docs", "infra"]).to_string(),
                "설계 문서·영역 승인 담당. v0.2 파이프라인 전체 리뷰.",
            ),
            (
                "peers-bridge",
                "mac-verifier",
                "검증자",
                json!([]).to_string(),
                "one-way 리스크·증거 검증 최종 게이트 담당.",
            ),
            (
                "peers-bridge",
                "a1-coder",
                "백엔드",
                json!(["shared", "api"]).to_string(),
                "shared 타입·api 마이그레이션 담당.",
            ),
            (
                "peers-bridge",
                "win-coder",
                "프론트엔드",
                json!(["web"]).to_string(),
                "대시보드 UI·드리프트 표시 담당.",
            ),
        ];
        {
            let mut stmt = c.prepare(
                "INSERT INTO project_members (
                    project_id, peer_id, project_role, owned_area_ids_json, notes, assigned_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for pm in &project_members {
                stmt.execute(rusqlite::params![
                    pm.0,
                    pm.1,
                    pm.2,
                    pm.3,
                    pm.4,
                    ts - 9 * DAY_MS,
                ])?;
            }
        }

        Ok(())
    })
}
