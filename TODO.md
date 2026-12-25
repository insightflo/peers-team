# peers-team 애자일 TODO 백로그

> 운영 방식: `dgate` 멀티워커(격리 worktree 병렬 코딩 + 이종 모델 독립 검증, Neon/Hydrogen 고속 모드) · 애자일 스프린트(뼈대·목업 → 수정 → 점진 완성)
> ID 규칙: `P<스프린트>-<순번>` (예: `P0-01` = Phase 0 / Sprint 0 첫 번째 항목)
> 설계 기준: [docs/design.md](docs/design.md) v0.2 · [docs/ui-spec.md](docs/ui-spec.md) v0.1 · [docs/scenarios.md](docs/scenarios.md) v0.3 · [docs/ci-blueprint.md](docs/ci-blueprint.md) v0.1 · [docs/design-handoff.md](docs/design-handoff.md) v3

---

## P0 (Sprint 0) — 실행 가능한 뼈대 + 클릭 가능한 5개 뷰 목업 (완료 ✅)

**목표**: 대표님이 브라우저에서 `team.html` 5개 뷰를 직접 클릭·조작하며 동선·항목·용어를 바로 피드백할 수 있는 실행 가능 프로토타입 완성.

### 공유 API 계약 (Track S0-A ↔ Track S0-B 공통)
- 정적 화면: `GET /` · `GET /team.html` → `web/team.html`
- 실시간 스트림: `GET /api/team/stream` (SSE: `event: update` 푸시 + keepalive)
- 요약: `GET /api/team/overview` (`?project_id=&milestone_id=`)
- 목표·일정: `GET/POST /api/milestones` (`?project_id=`) — 집계(`done_count`, `total_count`, `blocked_count`, `area_progress`, `bottlenecks`) 포함
- 과제: `GET/POST /api/tasks`, `POST /api/tasks/{id}/transition` (`status`, `close_reason?`, `actor?`), `GET /api/tasks/{id}/audit`
- 영역·브랜치: `GET/POST /api/areas`, `POST /api/areas/{id}/approve` (`approved_by`)
- 대표 결정 대기함: `GET /api/inbox` (`area_approval` · `thread` · `blocked_task` · `merge_pr` 4종 통합)
- 논의 스레드: `GET/POST /api/threads`, `GET /api/threads/{id}`, `POST /api/threads/{id}/comments`, `POST /api/threads/{id}/resolve` (`resolution`, `decided_by?`, `create_followup_task?`)
- 팀원·장치: `GET /api/devices` (하위 `members` + 실시간 집계 `active_tasks` 포함)
- 개발용 시드 초기화: `POST /api/dev/reset-seed`

### Track S0-A: `teamd` SQLite + 시드 + HTTP/SSE 서버 (`scope: teamd/**, tests/**`)
- [x] **P0-01** `teamd/db.py`: `design.md` §4 전체 10개 테이블 스키마(WAL, FK) + 실시간 집계 쿼리(`active_tasks`, 마일스톤 진척률, 대기함 집계)
- [x] **P0-02** `teamd/seed.py`: 실감 한국어 샘플 데이터(프로젝트 `peers-bridge`, 마일스톤 M1 `at_risk` / M2 `planned`, 장치 3대·팀원 4명, 영역 5개 `shared`/`api`/`web`/`docs`/`infra`, 과제 8건, 스레드 4건 — `one-way`·`area-violation`·`api↔web` 협의·확정 ADR)
- [x] **P0-03** `teamd/server.py`: Python stdlib `ThreadingHTTPServer`, 위 공유 API 전체 구현 + SSE 브로드캐스트 + CLI(`python3 -m teamd.server --port 8765 --seed`)
- [x] **P0-04** `tests/test_sprint0_api.py`: 스키마·시드·API 전 엔드포인트·상태 전이·감사 로그·영역 승인·스레드 결론/후속과제 단위·통합 테스트 통과

### Track S0-B: `web/team.html` 5개 뷰 클릭 가능 대시보드 (`scope: web/**`)
- [x] **P0-05** `web/team.html` 전역 셸: 빌드 없는 단일 HTML, 프로젝트/마일스톤 전역 필터, 클릭 가능한 KPI 스트립, SSE 연결 상태
- [x] **P0-06** 뷰 ① 목표·일정: 진척 바, 영역별 미니 배지, 병목·연쇄 대기 표시, 마일스톤 추가 모달
- [x] **P0-07** 뷰 ② 할일 보드: 칸반 6열 ↔ 표 토글, 종료 상태 필터, 과제 추가 모달
- [x] **P0-08** 뷰 ③ 영역·브랜치 현황판: 2단계 브랜치 트리 펼치기, 머지 순서 체인, `[영역 승인]`, `[리베이스 과제 생성]`
- [x] **P0-09** 뷰 ④ 대표 결정 대기함 & 영역 논의 공간: 4종 통합 대기함, 영역·유형·상태 필터, 코멘트(`@영역`), 결론 확정·ADR 보기, 1클릭 후속 과제 생성
- [x] **P0-10** 뷰 ⑤ 팀원·장치 가동판 + 우측 슬라이드 상세 드로어(`task_audit` 타임라인·빠른 상태 전이·스레드 상세)

### P0 검증·통합
- [x] **P0-11** Track S0-A · S0-B 독립 교차검증(Hydrogen/Neon) `pass` → 통합 머지 → `unittest`(9/9) + 라이브 API 대조 완료

---

## P1 (Sprint 1) — 핵심 상태 기계 · 임대(Lease) 감시 · 6항목 증거 검증기 (완료 ✅)
- [x] **P1-01** `teamd/state_machine.py`: 허용 전이 테이블, 15초 백그라운드 lease 만료 회수(`dispatched`/`accepted` 10m, `running` 10/60m, `verifying` 30m), `attempt≥3` 자동 `blocked` + `blocker` 스레드 개설
- [x] **P1-02** `teamd/evidence.py`: `POST /evidence` 6항목 검증(장치 토큰·커밋 결속·`pass`·`merge_danger` 필수/`one-way` 자동 리스크 스레드·이종 모델 계열·디스크 원문+단일 트랜잭션), `idempotency_key` 멱등
- [x] **P1-03** `teamd/server.py` · `web/team.html` 통합 배선: `/evidence`, `/heartbeat`, `/assign`, `/api/tasks/{id}/evidence`, `/api/devices` 및 `/rotate-token`, `LeaseWatchdog` 기동, UI 4종 실 액션 연결
- [x] **P1-04** `tests/test_state_machine.py` · `tests/test_evidence.py` · `tests/test_e2e_wiring.py` 전체 통과 및 이종 교차검증 `PASS`

---

## P2 (Sprint 2) — GitHub REST API 브랜치 동기화 · `peers-bridge` 연동 (완료 ✅)
- [x] **P2-01** `teamd/github_sync.py`: `urllib` 기반 `branches`·`compare`·`pulls`·`pulls/{n}/files`·`check-runs` 5분 동기화 + `[지금 동기화]` 엔드포인트 + 드리프트·`area_violation` 자동 감지
- [x] **P2-02** `teamd/broker_client.py`: `peers-bridge` `/api/peers`·`/api/stream` 읽기 구독 + `POST /api/messages` 배정(`[task:<id>]` + 영역 ADR 요약) 및 `@영역` 스레드 알림 발송
- [x] **P2-03** `tests/test_github_sync.py` · `tests/test_broker_client.py` (모의 HTTP 서버 기반) 전체 통과 및 이종 교차검증 `PASS`

---

## P3 (Sprint 3) — 원격 `reporter` · 선행 ① CI 적용 · 실전 E2E 실증 (완료 ✅)
- [x] **P3-01** `reporter/reporter.py`: 로컬 `dgate` forks/verdict 읽기(`mode=ro`) + `~/.peers-team/outbox/` 원자적 저장(`write→fsync→rename`) + 지수 백오프(2s→60s) Tailscale 전송 + E2E 연동 테스트 통과
- [x] **P3-02** `insightflo/peers-team`에 선행 ① CI(`.github/workflows/ci.yml` `ci-full` + `.github/workflows/area-check.yml` `teamd-area-check` + `.peers-team/areas.json`) + `ci-full` 라벨 + `main` Ruleset(`#28656842`) 실 적용 및 GitHub Actions GREEN 통과
- [x] **P3-03** 실제 3-OS 다중 장치(macOS ARM64 · A1 Oracle Linux 9 aarch64 · Windows x64)에서 네이티브 Rust `peers-reporter` 빌드·하트비트·A1 장애 outbox(`1→0`) 복구·Windows `one-way` 자동 위험 스레드·증거 수신(`verified`) 실환경 E2E 완주

---

## R (Rust Production Engine) — `teamd-core` + `peers-reporter` + `teamd` 단일 바이너리 (완료 ✅)

- [x] **R1** `crates/teamd-core` (`db.rs`, `seed.rs`, `tests.rs`): SQLite 10개 테이블(WAL, FK), WBS 계층 집계, 멀티 프로젝트 CRUD, 한국어 시드 이식 및 단위 테스트 통과
- [x] **R2** `crates/peers-reporter` (`lib.rs`, `main.rs`): 읽기 전용 `dgate` SQLite 감시, `.herdr/verify` 스캔, schema-2 증거 빌더, `FileOutbox` 원자 저장 및 CLI(`--teamd-url`, `--token`, `--peer-id`, `--dgate-db`, `--verify-dir`, `--task-map`, `--outbox`, `--max-files`, `--timeout`, `--interval-sec`, `--flush-once`) 구현 (9 tests PASS)
- [x] **R3** `crates/teamd` 프로토콜/연동 모듈 (`http_proto.rs`, `github_sync.rs`, `broker_client.rs`): HTTP/1.1 파서·SSE `EventBus`, GitHub REST 브랜치/PR/CI 동기화, `peers-bridge` 배정·멘션·브로드캐스트 구현 (11 tests PASS)
- [x] **R4** `crates/teamd-core` 엔진 완성 (`R4a` `state_machine.rs` + `LeaseWatchdog`, `R4b` `evidence.rs` 6항목 검증 + SHA-256 Bearer 인증, `R4c` `inflight.rs` 7섹션 PR/배포 타임라인) (`teamd-core` 34 tests PASS)
- [x] **R5** `crates/teamd/src/main.rs` · `server.rs` 단일 바이너리 HTTP/SSE 서버 통합 배선 (`--host`, `--port`, `--db`, `--seed`, `--web-dir` + `web/team.html` 내장 및 `cargo test --workspace` 59/59 E2E 통합 통과)

---

## UI v4 (Purpose-Driven Visualization) — 7탭 비목록 기본 뷰 + 보조 표 토글 (`web/team.html`) (완료 ✅)

- [x] **UI-01** 멀티 프로젝트 포트폴리오 매트릭스 (`0` 포트폴리오) + 전역 프로젝트 스위처 + 연속 L자 하단 상태 바(`[전체 | 레일 | 본문만]`) + 고정 우측 인스펙터(`인스펙터 | 피드`)
- [x] **UI-02** 목적 중심 7탭 시각화 레이아웃: ① WBS/간트↔캘린더(`wbs`), ② 할일 보드 칸반↔영역×장치 스윔레인(`tasks`), ③ 영역 소유권·Git 브랜치 그래프·Baalda 3열 권한 보드(`areas`), ④ Inflight PR 레일·6단계 `Path to production`(`inflight`), ⑤ Tucano×Teams/Slack×monday 회의실·4-레인·2×2 사분면(`threads`), ⑥ `peers-bridge` 전달률·아크·버블 모노라인 SVG 토폴로지(`devices`)
- [x] **UI-03** v4.2 픽셀 폴리싱 및 독립 실행 Rust 바이너리(`target/release/teamd`) 내장 기준 Headless Chrome 12화면 전수 검수(`console_errors: 0`, `page_errors: 0`, 가로 넘침 `0`) 완료

---

## P4 (Sprint 4) — 보안·푸시·텔레메트리 고도화 & Doriterm 호환 자체 릴레이 (`peers-relay`) (완료 ✅)

- [x] **P4-01** 보안·UX·텔레메트리 5종 반영: Cloudflare Access `ring` RS256 JWKS 서명 검증(`auth.rs`), `peers-bridge` `Need you`/`ADR` 선제 푸시 + `[선택지]` 1클릭 연동(`broker_client.rs`), `dgate` v2 토큰·비용 수집(`peers-reporter`) + 저장소 `TODO.md`/`.sdd`/`.todo-flow` 자동 스캔(`todo_scan.rs`), SSE 입력/드래그 보호 가드 및 오프라인 피어 숨김(`web/team.html`)
- [x] **P4-02** 자체 호스팅 Blind E2EE 릴레이 아키텍처 설계서 작성 (`docs/relay-architecture.md` — CF Workers DO vs Rust 단일 바이너리 2-트랙, 5B Mux, Noise IK/IKpsk2, CREDIT/BATCH, Session Resume, Wake-watch)
- [x] **P4-03** `web/team.html` Doriterm UX 이식 (`#fragment` 무로그 페어링 링크·SHA-256 지문·URL 즉시 제거, 브라우저 `Wake-watch` 슬립 복귀 재연결, 좌측 사이드바 `지금 결단 필요 / 가동 중` 블록) + `peers-bridge` 모바일 UX 참고 6종 전달
- [x] **P4-04** `crates/peers-reporter` 시스템 슬립/복귀 클럭 점프 감지(`WakeWatch`) 및 백오프 즉시 리셋 구현 + 단위 테스트 (13/13 PASS)
- [x] **P4-05** `crates/peers-relay` Doriterm 와이어 규격(`docs/transport.md` v1.13) 호환 단일 바이너리 Rust 자체 릴레이 구현 (`/healthz`, Ed25519 오리진 결속 업링크 인증, 5B Mux `OPEN`/`DATA`/`CLOSE`/`PAIR_SLOT`/`CREDIT`/`PASS`/`BATCH`, `GET /v1/pair/<slot>` 예산·레이트리밋, `pending(8)`→`active(32)` 공정 축출, `a:<n>` 4MiB 백프레셔, 90s 유휴 리퍼, `scripts/run-relay.sh`) + 전체 WebSocket E2E 테스트 (16/16 PASS, clippy 0 warnings)
- [x] **P4-06** 워크스페이스 전체 `RUSTFLAGS="-D warnings" cargo test --workspace` (108/108 PASS) + `clippy` 0경고 + 릴리즈 빌드 + 라이브 `:8787`/`:8788` 재기동·Chrome 보안 E2E 검증 + `peers-relay` 라이브 기동 + 이종 독립 검증(`PASS`) & 자문 관문 3(`[advisor:pass]`) 통과 및 `main` 커밋·푸시

---

## P5 (Sprint 5) — 무설치 에이전트 온보딩: `teamd` 내장 HTTP MCP + GitHub 원격 `TODO.md` (완료 ✅)

- [x] **P5-01** `crates/teamd/src/mcp.rs` · `server.rs`: Streamable HTTP MCP 서버(`POST /mcp`, JSON-RPC 2.0, `initialize`/`tools/list`/`tools/call`, 8개 핵심 도구: `team_overview`, `list_tasks`, `next_task`, `claim_task`, `heartbeat`, `submit_evidence`, `open_decision`, `check_decisions`), 장치 Bearer 자동 하트비트·이중 인증, `POST /api/devices/mcp-token` 스니펫 발급 + 통합 테스트
- [x] **P5-02** `crates/teamd-core/src/{todo_scan.rs,db.rs}` · `crates/teamd/src/github_sync.rs`: GitHub `GET /repos/{owner}/{repo}/contents/TODO.md` 원격 체크박스 파싱·캐시(`remote_todos_json`) 및 `local_path` 없는 프로젝트 `repo_todos` 폴백 지원 + 단위/모의 HTTP 테스트
- [x] **P5-03** `web/team.html`: 새 장치/에이전트 연결 모달 `⚡ 무설치 MCP 연결 (권장)` 기본 탭화(Claude Code / Codex·Cursor / 범용 JSON 프리셋 · 1클릭 키 발급 · 복사 · curl 검증 · SHA-256 지문) + 기존 `📦 설치형 리포터` 보조 탭(`#fragment` 공유 링크 포함) 유지 (`baseline-ui`·`fixing-accessibility` 적용)
- [x] **P5-04** 워크스페이스 전체 `RUSTFLAGS="-D warnings" cargo test --workspace` (117/117 PASS) + 릴리즈 빌드 + 라이브 `:8787`/`:8788` 재기동 + 실전 `/mcp` E2E & Chrome UI 검수 + 이종 독립 검증(`Gemini 4 Neon` `PASS`) · 자문 관문 3(`Gemini 4 Carbon` `[advisor:pass]`) 통과 및 `main` 커밋·푸시

---

## P6 (Sprint 6) — `:8787` 프로덕션 인증 확정 & `teamd`·`peers-reporter` Blind E2EE 릴레이 터널 (완료 ✅)

- [x] **P6-00** `:8787` 프로덕션 인증 `TEAMD_AUTH_MODE=password` 적용 (`chmod 600 ~/.config/peers-team/console-credentials.env` · `scripts/pt` 자동 인증 연동 · 미인증 `401` 검증 · 대표 결정 대기함 ADR 스레드 `THR-01M99DV2H40BDKQD5N69X3EKC4` 확정)
- [x] **P6-01** `crates/peers-relay/src/tunnel.rs`: `ring` 기반 무추가의존성 1.5-RTT E2EE 터널 엔진 (`Ed25519` 호스트 신원 핀닝 + 양측 Ephemeral `X25519` PFS + `HKDF-SHA256` + `ChaCha20-Poly1305` AEAD, `HostKeypair` `0600` 영속화, `HostUplinkBridge` Doriterm `a:<total>` 수신 ACK·`WakeWatch`·자동 재연결·비동기 포워딩·세션 리퍼, `RelayClientConfig` + `relay_http_request`) + 단위·MitM 변조 차단·블라인드 와이어 스니핑·>4.8 MiB ACK 테스트
- [x] **P6-02** `crates/teamd`: `--relay-url` / `--relay-key-file` (`TEAMD_RELAY_URL`, `TEAMD_RELAY_KEY_FILE`) 아웃바운드 업링크 브리지 통합 및 `GET /health` 릴레이 상태(`host_id`, `sign_pub`, `connected`) 노출
- [x] **P6-03** `crates/peers-reporter`: `--relay-url` / `--relay-host-id` / `--relay-host-pub` (`PEERS_RELAY_*`) E2EE 전송기 통합 (기존 `FileOutbox`·백오프·`WakeWatch` 100% 유지) + 3-자 실전 E2E (`TeamServer` ↔ `RelayServer` ↔ `ReporterClient` `POST /heartbeat`·`/evidence` 통과 + 평문 토큰/페이로드 릴레이 0B 노출 검증)
- [x] **P6-04** 워크스페이스 전체 `RUSTFLAGS="-D warnings" cargo test --workspace` (124/124 PASS) + `clippy` 0경고 + 릴리즈 빌드 + 라이브 `:8787`/`:8788` 재기동 + 이종 독립 검증(`Gemini 4 Neon` `PASS`) & 자문 관문 3(`Gemini 4 Carbon` `[advisor:pass]`) 통과 및 `main` 커밋·푸시

---

## UIX (UI/UX 10-Round × 10-Item Polish Program) — DB·백엔드 무영향 UI/UX 격리 게이트 기반 100대 개선 (완료 ✅)

> 기준선(Backend/DB Freeze): `d2ed7107c04e3083c25a697e515d42df3d315af6` · 벤치마크: `makeplane/plane`, `hcengineering/platform (Huly)`, `Linear`, `GitHub Projects/Primer`, `opf/openproject`, `plankanban/planka`, `vikunja/vikunja`, `Vercel`, `Grafana`, `ibelick/ui-skills` (`baseline-ui` · `improve-ui` · `fixing-accessibility`)
> 하드 게이트: `./scripts/ui_ux_gate.sh` (매 라운드 필수 통과 — `crates/`·DB·API 계약·Cargo 변경 시 `exit 10..14` 물리 차단)

- [x] **UIX-00** UI/UX 전용 격리 게이트 선구축 (`scripts/ui_ux_gate.sh` + `scripts/ui_ux_chrome_probe.mjs`): ① UI 파일 외 변경 시 `exit 10` 물리 차단(네거티브 테스트 검증) ② 35개 동결 API 계약 검증(`exit 11`) ③ 무CDN·무`eval`·무PII·`node --check`(`exit 12`) ④ 핵심 DOM/훅 20종 회귀 가드(`exit 13`) ⑤ 격리 임시 `teamd` + Headless Chrome 14화면(1440×900·1280×800) + SQLite 스키마/행수 무변경 스냅샷 검증(`exit 14`)
- [x] **UIX-R01** Round 1 (#2) — 글로벌 커맨드 팔레트(`⌘K`) & 키보드 퍼스트 내비게이션 10종 (모달 커맨드 팔레트, 퍼지 통합 검색, 최근 명령 히스토리, `↑/↓/Enter/Esc` combobox, `G+0..6` 코드 점프, `C/N/M/D` 빠른 생성, `?` 단축키 치트시트, `J/K` 리스트 커서, 고대비 포커스 링, OS별 키캡 표기)
- [x] **UIX-R02** Round 2 (#3) — 셸 인체공학·테마/밀도·저장 뷰·URL 상태 10종 (라이트/다크 테마 토글, Comfort/Compact 밀도 전환, URL 해시 상태 동기화(`#enroll=` 보존), 우측 인스펙터 폭 드래그 리사이즈, 좌측 사이드바 섹션 접기, 로컬 저장 필터 뷰, 클릭 가능 브레드크럼, 스택형 토스트 알림, 스크롤 탑 플로팅 버튼, `tabular-nums`·`text-balance`·`prefers-reduced-motion`)
- [x] **UIX-R03** Round 3 (#4) — 포트폴리오 매트릭스 & 멀티 프로젝트 임원 요약 10종 (카드/고밀도 표 전환, 다중 정렬, 상태 필터 필, 프로젝트 즐겨찾기 핀, 위험 가중 스택 진척 바, 카드 내 `TODO.md` 빠른 미리보기, 포트폴리오 KPI 요약 스트립, 빈 상태 1클릭 필터 초기화, 프로젝트 컬러 닷·GitHub 바로가기, 초기 로딩 스켈레톤)
- [x] **UIX-R04** Round 4 (#5) — WBS·간트 타임라인·캘린더 정밀 UX 10종 (실시간 수직 `오늘(Today)` 기준선 + `[오늘로 이동]`, 주말/비근무일 음영, 간트 줌 단축키(`+`/`-`/`0`), WBS 모두 펼치기/접기 + 트리 가이드선, 지연/초과 `D+N` 배지, 간트 바 호버 리치 툴팁, 차단·지연 크리티컬 패스 강조 토글, 캘린더 오늘 점프·`+N more` 팝오버, WBS 빠른 필터 필, `Shift+휠`/드래그 가로 패닝)
- [x] **UIX-R05** Round 5 (#6) — 할일 보드 칸반·스윔레인·패싯 필터·일괄 작업 10종 (조합형 패싯 필터 필 바, 칸반 열별 소프트 WIP 한도 경고, 멀티 체크박스 + 하단 플로팅 일괄 상태 전이 바, 빈 칸반 열 접기, 카드 호버 퀵액션 툴바, 카드 밀도/필드 표시 옵션, 정렬 컨트롤, 드래그앤드롭 드롭존 강조, 스윔레인 그룹화(영역/장치/마일스톤), `queued` 열 인라인 빠른 과제 추가)
- [x] **UIX-R06** Round 6 (#7) — 영역·Git 브랜치 그래프·권한 보드 UX 10종 (영역 상태 필터 칩, Ahead/Behind 분기 막대 + 브랜치명 1클릭 복사, 머지 순서 체인 호버 하이라이트, 스코프 글롭 컬러 칩 + 클릭 복사, 영역 위반 알림 배너 + 원클릭 점프, Baalda 3열 권한 보드 가독성 폴리싱, 미승인 영역 상단 콜아웃, 영역 카드 메트릭 정돈, 키보드 `↑/↓` 인스펙터 연동, 표 뷰 정렬 헤더)
- [x] **UIX-R07** Round 7 (#8) — Inflight PR 파이프라인 & Path-to-Production 관측성 10종 (파이프라인 단계 필터 스트립, 6단계 Path-to-Production 인터랙티브 스테퍼, 시맨틱 CI 상태 필(색상+아이콘), Need-You 에스컬레이션 상단 배너, PR 번호·브랜치·SHA 1클릭 복사, `one-way` 위험 배지 및 필터, 스테이지 스윔레인 모두 펼치기/접기, 예상 대비 리드타임 델타 배지, 안전한 GitHub PR 외부 링크, 마지막 동기화 시각 + 인라인 동기화 버튼)
- [x] **UIX-R08** Round 8 (#9) — 결정 대기함·회의실·스레드 트리아지 UX 10종 (Priority vs Other 트리아지 탭, 클라이언트 로컬 핀/스누즈 큐, 좌측 인체공학적 퀵트리아지 액션 바, 스레드 키보드 트리아지(`J/K/P/R`), XSS 안전 마크다운-라이트 렌더러, `@멘션` 자동완성 팝오버, `Cmd/Ctrl+Enter` 전송 + 자동높이 입력창, ADR 결론 배너 구분, 스레드 유형 필터 + 미확인 닷, 회의실 스티키 헤더 + 연결 과제/영역 점프)
- [x] **UIX-R09** Round 9 (#10) — 장치·토폴로지·인스펙터·온보딩 폴리싱 10종 (토폴로지 줌 %·Fit 리셋·온라인만 저장, 노드 호버 연결선 스포트라이트, 토폴로지 미니 범례·헬스 스트립, 하트비트 신선도 미터, 인스펙터 스티키 헤더 + `← 이전 항목` 히스토리 스택, 인스펙터 ID/딥링크 복사 버튼, 피드 유형 필터 + 로컬 지우기, 온보딩 복사 확인·URL 힌트·단계 배지, 토큰 모달 마스킹 토글, 로그인 비밀번호 표시·CapsLock 경고)
- [x] **UIX-R10** Round 10 (#11) — WAI-ARIA 접근성·시각 완성도·모션 성능·최종 E2E 검수 10종 (랜드마크·헤딩·폴더탭 roving tabindex, 전체 아이콘 버튼 `aria-label` & SVG `aria-hidden`, 모든 모달 포커스 트랩 & 복귀, 폼 `aria-describedby`/`aria-invalid`, 라이트/다크 WCAG AA 대비 보정, 컴포지터 전용 모션(`transform`/`opacity` ≤200ms), 1280/1440/1024 반응형 무오버플로우, 7탭 빈 상태 단일 CTA 통일, UI 설정(`pt.*`) 초기화 기능, 확장 Chrome 21화면 프로브 + UI/UX 게이트 + `Gemini 4 Neon` `PASS` · `Gemini 4 Carbon` `[advisor:pass]` 최종 검증 + 릴리즈 재기동·푸시)

---

## ONB (Install & Onboarding 10-Round × 10-Item Program) — DB·백엔드 무영향 설치·매뉴얼·온보딩 100대 개선 (완료 ✅)

> 기준선(Backend/DB Freeze): `136f32152948f9d3959a85ec3d6c13eb9047decb` · 벤치마크: `uv`, `rustup`, `mise`, `tailscale`, `supabase`, `coolify`, `pocketbase`, `dokploy`, `stripe-cli`, `gh`, `vercel`, `Linear`, `PostHog`, `Cal.com`, `n8n`, `dify`, `cloudflare/cloudflared`, `modelcontextprotocol`, `Grafana`, `GitHub Primer`
> 하드 게이트: `./scripts/onboarding_gate.sh` (매 라운드·통합 필수 통과 — `crates/`·DB·Cargo·API 계약·셸/JS 구문·문서 링크·PII·Chrome/DB 변조 시 `exit 10..15` 물리 차단)

- [x] **ONB-00** 설치·온보딩 전용 6단계 격리 게이트 선구축 (`scripts/onboarding_gate.sh` + `scripts/onboarding_chrome_probe.mjs`): ① DB/Rust/Cargo 변경 시 `exit 10` 물리 차단(네거티브 테스트 검증) ② 37개 동결 API 계약 검증(`exit 11`) ③ 무CDN·무`eval`·무PII·`PEERS_RELAY_SIGN_PUB` 차단·`node --check`·`bash -n`·JSON·마크다운 상대 링크 무결성(`exit 12`) ④ 핵심+온보딩 DOM/훅 23종 회귀 가드(`exit 13`) ⑤ 설치기/래퍼/진단기 8종 `/bin/bash` `--dry-run` 무부작용 스모크(`exit 14`) ⑥ 격리 임시 `teamd` + Headless Chrome 16체크(Light/Dark · 1440/1280/1024/390) + SQLite 스키마/행수 무변경 스냅샷 검증(`exit 15`, `code_sign_clone=0`)
- [x] **ONB-R01** Round 1 (#12) — 1-Line 유니버설 설치기 & 프리플라이트 10종 (`scripts/install.sh`, `scripts/install.ps1`, `--dry-run`/`--version`/`--prefix`/`--uninstall`, 셸 PATH 안내, 프리플라이트 점검, `deploy/install-relay-linux.sh` 프리플라이트, `run-demo`/`run-teamd`/`run-relay`/`run-reporter`/`set-auth` 초보자 가이드 및 Bash 3.2 빈 배열 가드)
- [x] **ONB-R02** Round 2 (#13) — 자가 진단 Doctor CLI & 환경 헬스 체크 10종 (`scripts/peers-doctor.sh` `--json`/`--url`/`--relay-url`/`--verbose`, 바이너리·버전 점검, `/health`·릴레이 `/healthz` 프로브, `0600` 권한 감사, 서비스·포트·outbox·MCP 드라이체크·`areas.json` 검증, 종료코드 계약 및 자동 마스킹 요약)
- [x] **ONB-R03** Round 3 (#14) — 셀프호스팅 Docker · Compose · Caddy · Systemd 퀵스타트 팩 10종 (`deploy/.env.example`, `docker-compose.yml`, `docker-compose.quickstart.yml`, `Caddyfile`, `quickstart-check.sh`, `systemd/README.md`, `cloudflare-access-guide.md`, `uninstall-linux.sh`, `deploy/examples/` 스타터 4종, 게이트 구문 검증)
- [x] **ONB-R04** Round 4 (#15) — 60초 README & 퀵스타트 퍼널 10종 (`README.md`/`README.ko.md` 30초 경로 선택 매트릭스, 1줄 설치 블록, 첫 5분 Mermaid 다이어그램, MCP vs 리포터 비교표, `docs/quickstart.md` 5분 완주 매뉴얼, 기대 출력 체크포인트, 첫 5명령 치트시트, 데모 vs 운영 모드 안내, 영/한 동기화, 문서 허브 푸터)
- [x] **ONB-R05** Round 5 (#16) — MCP & 멀티 에이전트 클라이언트 연결 완전 매뉴얼 10종 (`docs/mcp-guide.md` 6종 클라이언트 쿡북, 복붙 스니펫·`curl` 검증, MCP 8도구 레퍼런스, 권장 에이전트 루프, 보안 모범 사례, 3-OS E2EE 릴레이 워크스루, CF Access `/mcp` 예외 검증, `.agents/skills/peers-team/SKILL.md` 최신화, 스타터 프롬프트 3종, 오류 코드표)
- [x] **ONB-R06** Round 6 (#17) — 역할별 온보딩 플레이북 & 트러블슈팅 백과사전 10종 (`docs/onboarding.md` 3역할 트랙, Day-0/1/Week-1 체크리스트, `.peers-team/areas.json` 작성 가이드, `docs/troubleshooting.md` 증상별 의사결정 트리·진단 레시피, 무중단 업그레이드/롤백 플레이북, `docs/deploy.md` 크로스링크, 프라이버시 FAQ, 한/영 용어 사전, 문서 링크 자동 검증)
- [x] **ONB-R07** Round 7 (#18) — 인앱 시작하기(Get Started) 역할별 위자드 & 체크리스트 고도화 10종 (`web/team.html` 역할 선택 필, 실시간 `/health` 준비 상태 스트립, 예상 소요시간·5/5 축하 상태, 각 단계 펼침형 30초 가이드, 한 줄 초안 예시 필 4종, 템플릿 프롬프트 복사, `⌘K` 온보딩 재진입, 포트폴리오 진행률 스트립+Undo, `1~5` 키보드 내비, 라이트/다크 3단 대비)
- [x] **ONB-R08** Round 8 (#19) — 무마찰 장치·에이전트 연결 모달 2.0 10종 (`web/team.html` MCP 5종 클라이언트 프리셋+설정 경로 힌트, 브라우저 내 라이브 `/health`·`/mcp` 도달성 자가 점검, OS 자동 감지, 4단계 진행 바, SSE 실시간 첫 연결 감지 배너, 첫 지시 프롬프트 복사 카드, 설치형 리포터 3-OS+E2EE 릴레이 자동 채움(`PEERS_RELAY_HOST_PUB`), `#fragment`/SHA-256·미복사 닫기 가드(`⌘K`/`openModal` 포함), 설정 JSON 다운로드, 모바일/WCAG AA 대비)
- [x] **ONB-R09** Round 9 (#20) — 인앱 인터랙티브 매뉴얼 · 자가 진단 Doctor 모달 · 빈 상태 코칭 10종 (`web/team.html` `#btnOpenGuideModal` 4탭 인앱 매뉴얼, 브라우저 자가 진단 체크리스트+마스킹 리포트 복사, 트러블슈팅 아코디언 5종, 7탭 빈 상태 코칭+가이드 링크, 로그인 오버레이 온보딩 힌트, 핵심 개념 툴팁, `⌘K` 가이드 인덱싱, `+ 프로젝트` 빠른 프리셋 3종, `pt.onboarding.*` 리셋 통합)
- [x] **ONB-R10** Round 10 (#21) — 접근성 · 모바일 온보딩 · 6단계 게이트 · 이종 교차검증 & 실운영 배포 10종 (WAI-ARIA 전수 점검, `390px`/`1024px` 오버플로 0px, WCAG AA 대비, 컴포지터 모션, `onboarding_chrome_probe.mjs` 16체크 전수 검증, `onboarding_gate.sh` 6단계+`ui_ux_gate.sh` 5단계 통과, 셸/JSON/문서 전수 검증, `pi` `deepseek-v4.1-flash` 이종 교차검증 `PASS` + `kiro-cli` `claude-opus-5.5` `[advisor:pass]`, 시각 QA 7화면·이슈 10건 종료·`team.insightflo.si` 실운영 배포)

---

## Mobile UI/UX 10-Round Improvement (`MOB-00` ~ `MOB-R10`, 무DB/무백엔드 격리 게이트 · 100항목) (완료 ✅)

- [x] **MOB-00** 6단계 모바일 UI/UX 하드 격리 게이트 구축 (`scripts/mobile_ux_gate.sh`, `scripts/mobile_ux_chrome_probe.mjs`): ① DB/Rust/백엔드 파일 격리(`exit 10`, 네거티브 테스트 실증) ② 동결 API 계약 39경로 검증(`exit 11`) ③ 무CDN·무`eval`·PII·`node --check`·`bash -n`·문서 링크 무결성(`exit 12`) ④ 핵심+온보딩 DOM/훅 27종 회귀 가드(`exit 13`) ⑤ WCAG 핀치줌 보호 및 모바일 정적 계약(`exit 14`) ⑥ 격리 임시 `teamd` + Headless Chrome 6뷰포트 53어서션 프로브 + SQLite 무변경 스냅샷 검증(`exit 15`, `code_sign_clone` 신규 누수 0)
- [x] **MOB-R01** Round 1 (#23) — 모바일 앱 셸 · `100dvh` · Safe-Area · 네이티브형 하단 탭바 10종 (`viewport-fit=cover`/동적 `theme-color`, `100vh`/`100dvh` 전역 전환, `safe-area-inset-*`, `<=820px` + 가로 모드 5슬롯 하단 탭바 `#mobBottomNav` + 더보기 시트, 슬림 52/44px 헤더, 오프캔버스 사이드바 드로어, 슬림 하단 상태 필, 프로젝트 스위처 바텀시트, `visualViewport` OSK 대응, `overscroll-behavior`·컴포지터 프레스 피드백)
- [x] **MOB-R02** Round 2 (#24) — Vaul/Radix 스타일 바텀시트 인스펙터 · 스냅 포인트 · 터치 제스처 엔진 10종 (모바일 인스펙터 GPU `translateY` 바텀시트, 그립 핸들+3단 스냅 42%/68%/92dvh, 속도 플링 닫기, 스크롤 격리 핸드오프, 인스펙터 44px 헤더 제어, 전 모달 하단 시트화+`[hidden]` 강제, 모바일 명령 팔레트 시트, `MobLayerStack` 단일 스택 닫기, Pull-to-Refresh, Sticky 하단 퀵 액션)
- [x] **MOB-R03** Round 3 (#25) — 터치 인체공학 · 44px 타깃 · iOS 자동확대 차단 · 모바일 타이포/폼 10종 (핵심 타깃 >=44px, 전 입력 `>=16px`, 수평 스냅 툴바 `.mob-scroll-strip`, 플로팅 퀵 생성 FAB `#mobFab` 스피드다이얼, 터치 기기 호버 액션 가시화, 토스트 안전 배치+스와이프/`touchcancel` 복원+데스크톱/모바일 z-index 분리, `clamp`/`tabular-nums`/`overflow-wrap` 타이포, 1열 폼+`inputmode`, 가로 모드 `844×390` 모바일 셸 최적화, 활성 필터 초기화 배너)
- [x] **MOB-R04** Round 4 (#26) — 포트폴리오(`0`) & WBS/간트·캘린더(`1`) 모바일 전용 뷰 10종 (KPI 2×2 타일 필터 연동, 프로젝트 카드 1열+44px 액션 바, 포트폴리오 표 반응형 카드 전환, 온보딩/빈 상태 풀폭 CTA, WBS 모바일 3세그먼트 `[트리|타임라인|캘린더]`, WBS 트리 모바일 카드·지연 배지, 간트 1핑거 패닝+오늘 센터링, 캘린더 월간 도트+하단 아젠다, `+N 더보기` 바텀시트+`MobLayerStack`/재렌더 정리, 상단 필터 스냅 바)
- [x] **MOB-R05** Round 5 (#27) — 할일 보드(`2`) 모바일 칸반 · 터치 상태 이동 · 스윔레인 · 일괄 작업 10종 (칸반 `86vw` Scroll-Snap 열 페이지네이션, 상단 상태 필 점프 바+동기화, 원탭 `[이동 ⇄]` 상태 액션 시트, 카드 좌/우 터치 스와이프+`touchcancel` 복원, 스윔레인 아코디언 변환, 표 뷰 모바일 카드 리스트, 패싯 필터 바텀시트, 멀티 선택 하단 플로팅 일괄 전이 바, 카드 밀도·WIP 경고, 빈 열 원탭 추가)
- [x] **MOB-R06** Round 6 (#28) — 영역·Git 브랜치 그래프(`3`) & Inflight PR 레일(`4`) 모바일 UX 10종 (영역 3세그먼트 전환기, 영역 카드+글롭/브랜치 원탭 복사+44px 승인, Git 그래프 자동 Fit·1핑거 패닝·2핑거 핀치 줌·터치 컨트롤, Git 그래프 전체화면 모달, Baalda 권한 보드 모바일 세그먼트/아코디언, 영역 위반 배너+점프, Inflight PR 1열 카드 스택, 6단계 Path-to-Production 컴팩트 바, `Need You` Sticky 요약, Inflight 세로 타임라인 폭 맞춤)
- [x] **MOB-R07** Round 7 (#29) — 결정·논의(`5`) & 장치·토폴로지(`6`) 모바일 커뮤니케이션/관제 UX 10종 (논의 3세그먼트 전환기, 회의실 마스터-디테일 전환 `← 목록`, Sticky 댓글 컴포저 `16px`+44px 전송, ADR 카드 원탭 `[승인/보류/해결]` 액션 바, 4-레인 Scroll-Snap 열+필 점프, 2×2 사분면 모바일 탭/1열 스택, 장치 SVG 토폴로지 자동 Fit·핀치 줌·노드 바텀시트, 장치 목록 모바일 카드, 단일 풀폭 `[+ 새 장치 연결]`+오프라인 토글, 마크다운/코드 블록 `overflow-x: auto`+복사)
- [x] **MOB-R08** Round 8 (#30) — 모바일 온보딩 · Connect Modal 2.0 · 인앱 Doctor · 로그인 오버레이 10종 (시작하기 1열+역할 3등분 세그먼트, 체크리스트 터치 아코디언, 한 줄 초안 16px+예시 칩, Connect Modal 바텀시트+5 MCP 프리셋 수평 칩, 코드 스니펫+풀폭 복사/저장/테스트 버튼, 미복사 토큰 닫기 가드 스와이프/백드롭 연동, Doctor 모달 4탭+7진단 카드, 로그인 오버레이 `100dvh`+16px+표시 토글, 생성 모달 1열+Sticky 저장, `#enroll=` 모바일 배너)
- [x] **MOB-R09** Round 9 (#31) — PWA 설치성 · 오프라인/네트워크 회복력 · 모바일 성능 & 컴포지터 모션 10종 (인라인 Data-URI Web App Manifest+SVG 앱 아이콘, 오프라인/SSE 재연결 슬림 배너+원탭 재연결, `visibilitychange`/`pageshow` 복귀 헬스 점검, `beforeinstallprompt`+iOS 홈 화면 추가 가이드 칩, GPU 컴포지터(`transform`/`opacity`) <=200ms 모션, `prefers-reduced-motion` 존중, `{ passive: true }`+`rAF` 스로틀링, `content-visibility: auto`, 더보기 시트 모바일 설정+`pt.mob.*`/`mobWbsPane`/`mobInspSnap` 리셋 통합, 브레이크포인트 리사이즈 상태 정리)
- [x] **MOB-R10** Round 10 (#32) — 모바일 접근성(WCAG AA) · 멀티 뷰포트 프로브 · 3중 게이트 · 이종 교차검증 & 실운영 배포 10종 (하단 탭바/드로어/시트 ARIA·포커스 트랩·복원, 아이콘 버튼 `aria-label`·장식 SVG `aria-hidden`, 라이트/다크 WCAG AA 5.74~17.13:1 대비, `mobile_ux_chrome_probe.mjs` 6뷰포트 53어서션 전수 검증, `mobile_ux_gate.sh --strict-mobile` 6/6 PASS, `ui_ux_gate.sh` 5/5+`onboarding_gate.sh` 6/6 동시 무회귀, `docs/mobile-ux-rounds.md`, `pi` `deepseek-v4.1-flash` 이종 교차검증 R2 `PASS` 0건 결함+`dg backprop`, `glm-5.3` 자문 관문 3 `[advisor:pass]`+8화면 시각 QA, 이슈 10건 종료·`main` 푸시·릴리즈 빌드)

---

## Mobile UI/UX v2 Readability & Real-Phone Ergonomics Redesign (`MOB2-00` ~ `MOB2-R10`, 무DB/무백엔드 격리 게이트 · 100항목) (완료 ✅)

- [x] **MOB2-00** 6단계 모바일 가독성·실사용성 v2 하드 격리 게이트 구축 (`scripts/mobile_ux_v2_gate.sh`, `scripts/mobile_ux_v2_chrome_probe.mjs`): ① DB/Rust/백엔드 격리(`exit 10`, 네거티브 테스트 실증) ② 동결 API 39경로 ③ 무CDN/PII/구문/링크 ④ 핵심·모바일 34훅 보존 ⑤ WCAG 핀치줌 보호 ⑥ 14화면 실사용성 계량 프로브(이중내비 0, FAB 비겹침, 7탭 Above-the-Fold, 제목 폭, 장치 기본카드, 스레드 마스터-디테일, 비찌그러짐 필, SQLite 불변, `NEW_LEAKS=0`)
- [x] **MOB2-R01** Round 1 (#33) — 이중 내비 제거 · 스마트 컨텍스트 상단바 · 비간섭 퀵생성(+) 10종 (`#folderTabs` 모바일 숨김, 52px 컨텍스트 상단바 `탭명 · 프로젝트 ▾`, `#mobFab` 상단바 우측 `+` 도킹으로 카드 가림 0건, `#mobFabMenu` 52px 액션 시트+포커스·방향키 로빙, 하단 `84px+safe-area` 여백, `renderPreservingScroll` 재렌더 `scrollTop` 보존, 데스크톱 키보드 힌트 숨김, 스크롤바 정제, 중복 H1 압축, 드로어·더보기 활성 강조)
- [x] **MOB2-R02** Round 2 (#34) — 모바일 정보 위계 · 타이포그래피 · 카드 디자인 시스템(탈박스화) 10종 (중첩 테두리 제거·1단 플랫 카드, 제목 15~16px Bold·본문 14px·메타 ≥12px, 필터 필 `44px` `nowrap` 강제, 다크 모드 활성 `#` 12.22:1 고대비·3단 명도 분리, 라이트 `#f4f6f9` vs `#fff` 분리, 화면당 Primary CTA 1개, 카드 인라인 배지 ≤3개, 52px 단일 `.mob-alert-strip`, `.mob-seg` 통일, `#modalForm` flex 스크롤 복구)
- [x] **MOB2-R03** Round 3 (#35) — 포트폴리오(`0`) 모바일 임원 카드 & 컴팩트 KPI 스트립 리디자인 10종 (1행 56px 수평 KPI 필+필터 연동, 상단 중복 헤더/버튼 정리, 1행 필터+정렬+표 바, 첫 프로젝트 카드 `506px → 178px`, 17px 카드·6px 진척 바·4열 클린 수치, 주 `[콘솔 진입]`+`[관리]`, TODO 미리보기 14px, 임원 표 카드 정비, 보관 토글 칩화, `#mobProjSheet` 정돈)
- [x] **MOB2-R04** Round 4 (#36) — 할일 보드(`2`) Linear/Planka급 모바일 칸반 & 카드 리디자인 10종 (`LIVE 맥박` 36px 1줄 티커, 1행 `[칸반|스윔레인|표]+[필터]+[선택]` 바, 44px 상태 점프 필, 첫 카드 `431px → 254px`, 카드 3행 리디자인(메타/풀폭 288px 15px 제목/담당자+`[이동 ⇄]`), 멀티 선택 평상시 숨김+`.tc-chk` 복구, iPad 가로 `.tc-hover-bar` 유지, 38px 열 헤더+확장형 추가, 이동 시트 추천 강조, 필터 시트 Sticky 적용)
- [x] **MOB2-R05** Round 5 (#37) — WBS·간트·캘린더(`1`) 모바일 전용 뷰 & 인터랙티브 아젠다 리디자인 10종 (상단 3세그먼트+1행 상태 필·첫 마일스톤 `295px → 164px`, 타임라인 전용 줌/`오늘로` 분리, 마일스톤 헤더+4px 진행 바+`[전파]`, 하위 행 2행 정리+`[⋯]` 메뉴, 44px 접기/펼치기, 간트 110px 라벨+28px 바+오늘선, `[캘린더]` 7열 35셀 도트 그리드+하단 아젠다, `< 월 >`+`[오늘]`, 빠른 필터 건수/해제)
- [x] **MOB2-R06** Round 6 (#38) — 영역·Git 브랜치(`3`) & Inflight PR 파이프라인(`4`) Above-the-Fold 리디자인 10종 (영역 상단 경고 2개+죽은 `baalda-summary-bar` 정리·52px 압축 스트립, 첫 영역 카드 `680px → 222px`, 영역 카드 3단 재구성, Git 그래프 가독 줌+하단 플로팅 바, Baalda `[쓰기|참조|금지]` 세그먼트, Inflight `Need You` 52px 1줄 바, 찌그러진 원형 필 제거·44px `nowrap` 단계 스트립, 36px 텔레메트리·**첫 PR 카드 `>844px → 286px`**, PR `#`+15px 제목+위험 배지+CI+6도트+CTA 복원, `one-way`/동기화 컴팩트화)
- [x] **MOB2-R07** Round 7 (#39) — 결정·논의(`5`) Slack/Linear급 마스터-디테일 & 대화 UI 리디자인 10종 (340px 세로 채널 목록 → 44px 1줄 수평 채널 칩, 다크 활성 `#` 12.22:1 고대비, 좌측 `☆ ⏰` 제거·풀폭 285px 15px 스레드 제목, 첫 스레드 `640px → 213px`, 마스터-디테일 대화 전환+Sticky `← 목록`·핀·스누즈+탭 전환 레이어 해제, 대화 제목 0px 우측 잘림 줄바꿈, ADR `[승인/보류/해결]` 44px 바, 모바일 전용 `16px` 댓글창, 4-레인 통일, 2×2 사분면 4탭 리스트)
- [x] **MOB2-R08** Round 8 (#40) — 팀원·장치(`6`) 가독성 우선 장치 카드 기본 뷰 & 읽기 쉬운 토폴로지 리디자인 10종 (모바일 `[장치 목록 | 토폴로지 맵]` 2세그먼트·기본 `장치 목록` 16px 카드 3대 즉시 표시, 중복 `오프라인 표시` 2→1 통합·첫 장치 카드 `773px → 214px`, 1줄 네트워크 요약+단일 `[+ 새 장치 연결]`, 카드 탭 인스펙터, 토폴로지 56dvh 대형 캔버스+전체화면 `topofs` 탭/리셋/리사이즈 해제, 1줄 범례, `#btnAddDevice` 호환)
- [x] **MOB2-R09** Round 9 (#41) — 바텀시트 인스펙터 · 모달 · 온보딩 · 가로/태블릿 디테일 폴리싱 10종 (인스펙터 중복 `←`/`← 이전` 통합, 폼 8px 간격·16px 입력·다크 날짜 아이콘 대비, Sticky 상태 전이 바 강조, Connect Modal 컴팩트화·`#modalForm` 스크롤, 시작하기 상단 거대 버튼 2개 1행 축소, Doctor 4탭 언더라인+컬러 스트라이프, 명령 팔레트 52px 결과 행, 가로 `844×390` 2열 그리드+상단 `+` 복원, 태블릿 `768×1024` 2열 카드 그리드, 로그인 오버레이 정돈)
- [x] **MOB2-R10** Round 10 (#42) — 14화면 시각 QA · 실사용성 계량 프로브 · 4중 게이트 · 이종 교차검증 & 실운영 배포 10종 (`mobile_ux_v2_chrome_probe.mjs` 14화면 26어서션 전수 통과, `mobile_ux_v2_gate.sh --strict-v2` 6/6 PASS+`NEW_LEAKS=0`, 기존 3중 게이트 동시 무회귀, `docs/mobile-ux-v2-rounds.md` Before/After 메트릭, 14화면 육안 시각 QA+폴리싱 `ef11733`, `DeepSeek V4.1` 이종 재검증 R2 `PASS` 0건 결함, `GLM-5.3` 자문 관문 3 `[advisor:pass]`, Rust 133/133+릴리즈 빌드+이슈 10건 종료+A1 실운영 무중단 배포)
- [x] **MOB2-R11** 모바일 실터치 스크롤·클리핑·가독성 7종 후속 핫픽스 (`303abaf`·`c205e1e`): WBS 트리/간트/캘린더 unclip + `#mainView > *` flex-shrink 차단, 스레드 상세 `room-detail` body 스크롤 잠금 해제·하단 댓글창 자연 도킹, SVG 1핑거 세로 스크롤 통과 + `100%` 버튼, 칸반 가로 열 스와이프 공존 + 서브패널 스크롤 리셋, 인스펙터 `82dvh`(`#inspBody` `421px`), 모바일 비-SVG 텍스트 전수 `>=12px`(`0/586` 위반), 실제 CDP `Input.dispatchTouchEvent` 프로브(`33/33` PASS) + 4중 격리 게이트 + 이종 교차검증 `PASS` + A1 실운영 배포

---

## BB (`get-bb/bb` MIT 선별 도입 로드맵 · `BB-01` ~ `BB-12`)

> 원칙: `get-bb/bb`(MIT)의 검증된 UX·프로토콜·보안 계약만 Clean-room으로 `peers-team` Rust 단일 바이너리 + 무빌드 `web/team.html` + `dgate`에 이식 (AGPL-3.0 + 상용 듀얼 라이선스 정합성 유지). 권장 순서: **Phase BB-A → BB-B → BB-C**.

### Phase BB-A — 모바일 QR · 1회용 페어링 & DPoP 기기 인증 (`door: one-way` · Anneal 검증 포함)
- [x] **BB-01** `crates/teamd-access-invariants`: `can_manage_access`, `can_enable_require_sign_in`(셀프 잠금 방지 `409`), `can_consume_pairing_code`(1회성·만료), `can_use_credential`(폐기 단조성·DPoP 결속) 순수 `#![no_std]` 불변식 & Google Anneal Lean 4 증명 추가 + `.github/workflows/anneal.yml` CI 연동 (GitHub Actions `anneal-verify` 3/3 `crate_verified` PASS)
- [x] **BB-02** `crates/teamd-core/src/db.rs` · `crates/teamd/src/auth.rs`: `app_settings` + `pairing_codes` + `access_credentials` 테이블, 10분 1회용 페어링 코드 원자적 소비, `ring` 기반 RFC 9449 DPoP(`EdDSA`/`ES256` · `jkt` 결속 · `jti` 리플레이 캐시), `local-access-token`(`0600`) 및 `409 sign_in_this_device_first` 가드 구현
- [x] **BB-03** `crates/teamd/src/server.rs` · `scripts/pt`: `/api/access/{session,pair,exchange,credentials,require-sign-in}` 라우트 및 `pt access session|pair|login|devices|revoke|require-sign-in` CLI 연동 + 단위/E2E 보안 테스트 (164 Rust tests + 실기 `pt access`/`409` E2E PASS)
- [x] **BB-04** `web/team.html`: 설정→기기(Devices) 관리 UI, 무CDN 순수 JS QR SVG + 10분 카운트다운 + `#pair=` 무로그 프래그먼트 자동 수신 + `Require sign-in` 셀프 잠금 방지 자동 페어링 플로우 + 4중 게이트 API 허용 목록 동기화 (4중 격리 게이트 전수 PASS)

### Phase BB-B — 구조화 선택 카드 & 일괄 지시 · 유휴 에이전트 깨우기 (`door: two-way`)
- [x] **BB-05** `crates/teamd-core/src/db.rs` · `crates/teamd/src/mcp.rs`: `thread_interactions` 테이블, `ask_user_question` MCP 도구(1~10문항 · 2~4옵션 · `preview` · 자동 `Other` · 30m~7d 만료) 및 `check_decisions` 응답 반환
- [x] **BB-06** `crates/teamd/src/server.rs` · `broker_client.rs`: `POST /api/threads/bulk-reply`(순차 전송 · 부분 실패 정확 보고 · `queue`/`steer`) + 태스크/스레드 댓글 `notify_last_agent` 유휴 에이전트 깨우기 브리지 연동 (170 Rust tests PASS)
- [x] **BB-07** `web/team.html`: 스레드 인라인 구조화 선택 카드(모바일 `>=48px` · 접이식 `preview` · `Other`), 멀티 스레드 체크 + 일괄 지시 컴포저(부분 실패 시 미전송 수신자/초안 보존), `::task{id}` 인라인 카드 및 에이전트 깨우기 토글 (4중 격리 게이트 전수 PASS)

### Phase BB-C — 워크트리 프로비저닝 표준 & 중앙 MCP 게이트웨이 (`door: two-way` → `one-way`)
- [x] **BB-08** `dgate` + `peers-team`: `.worktreeinclude` 안전 복사기(심볼릭 링크 차단 · 추적 파일 우선 · 프로비저닝 로그) 및 `.peers-env-setup.sh`/`.peers-env-teardown.sh` 훅 규격화 + 테스트 (`tests/test_worktree_provision.py` 8/8 PASS)
- [x] **BB-09** `crates/teamd/src/mcp.rs`: `team_search_tools` + `team_call_tool` 메타 도구 모드(`?compact_tools=1`, `X-MCP-Compact-Tools: 1`) 추가 (AGY 등 도구 상한 클라이언트 대응)
- [x] **BB-10** `crates/teamd/src/mcp_gateway.rs`: 중앙 MCP 연결 레지스트리(`ChaCha20-Poly1305` 암호화 저장 · `conn_id` AAD · SSRF 방어 · 프로젝트/스레드/도구 3계층 ACL · 에이전트 제안 승인 카드 `approval_gate` · 머신 `403` 격리)
- [x] **BB-11** `web/team.html`: 워크스페이스 통합 뷰(Conductor 스타일 프로젝트›워크스페이스 행 · 실행 글리프 · PR 상태 · `+added -removed` diff 카운트 · 실패 턴 원클릭 Resend/Continue, 4중 격리 게이트 전수 PASS)
- [x] **BB-12** 전 구간 `RUSTFLAGS="-D warnings" cargo test --workspace` (178/178 PASS) + Python 90/90 + Rust/Python Parity 35/35 + Google Anneal CI(`anneal-verify` 3/3 `crate_verified`) + 4중 UI/모바일 격리 게이트 + 이종 교차검증(Claude Sonnet 5.5 `PASS`, 0 High/0 Medium) 및 A1 무중단 배포

---

## Mobile UI/UX v3 Menu Simplification, Data-Area Readability & User Flow (`MOB3-00` ~ `MOB3-R10`, 무DB/무백엔드 격리 게이트 · 100항목) (완료 ✅)

- [x] **MOB3-00** 6단계 모바일 메뉴 단순화·데이터 영역 확장·동선 v3 하드 격리 게이트 구축 (`scripts/mobile_ux_v3_gate.sh`, `scripts/mobile_ux_v3_chrome_probe.mjs`, 기준 커밋 `b003552`): ① DB/Rust/백엔드 격리(`exit 10`, 네거티브 테스트 실증) ② 동결 API 49경로 ③ 무CDN/PII/구문/링크 ④ 핵심·모바일·BB 39훅 보존 ⑤ WCAG 핀치줌·v3 정적 계약(`exit 14`) ⑥ 12화면 데이터 영역·메뉴·액션센터·복귀 동선 프로브 + SQLite 불변 + `NEW_LEAKS=0`
- [x] **MOB3-R01** Round 1 (#43) — 모바일 메뉴 단순화 & 네비게이션 다이어트 10종 (`#mobMoreSheet` 2단 재편 + `<details class="mob-more-adv">` 고급 설정 접기 + 2+1 대칭 타일 그리드, `#mobSidebarDrawer`·`#mobProjSheet` 경량화, 컨텍스트 우선 `#mobFabMenu`, 슬림 48px 상단바, `#mobBottomNav` 활성 인디케이터, WCAG AA)
- [x] **MOB3-R02** Round 2 (#44) — 모바일 사용자 동선 최적화 — 통합 액션 센터 & 원탭 복귀 10종 (전용 `#mobInboxSheet` "지금 처리할 일" 5종 긴급 집계 6건, `[data-act-jump]` 1탭 직행, `#mobReturnPill` `← 방금 본 화면` 복귀 필, `switchTab()` 시트 정리, KPI/인스펙터 크로스탭 점프 연동)
- [x] **MOB3-R03** Round 3 (#45) — 결정·논의(Threads) 상세 대화 영역 +239px 확장 다이어트 10종 (상세 진입 시 `[data-thmode]` 숨김, `.room-head` 중복 헤더 `<details class="mob-room-meta-acc">` 기본 닫힘 통합·단일 화살표, 슬림 48px 상세바·44px ADR 바, `firstMsgTop 489px → 250px`)
- [x] **MOB3-R04** Round 4 (#46) — 결정·논의(Threads) 목록 4단 툴바 → 2단 압축 & 한글화 10종 (빈 `[다중 선택]` 행 인라인 병합, 영문 kind 스트립 한글화+`필터 ▾` 접기, `firstThreadTop 265px → 155px`, 2행 고가독 스레드 카드)
- [x] **MOB3-R05** Round 5 (#47) — 할일 보드(Tasks) 싱글 컬럼 포커스 & 상단 컨트롤 압축 10종 (`LIVE` 28px·모드·필터 바 압축, 중복 열 헤더 숨김, 싱글 컬럼 풀폭 `306px → 350px`, `firstCardTop 254px → 196px`, 3행 밀도 카드 + 빈 열 CTA)
- [x] **MOB3-R06** Round 6 (#48) — Inflight PR 레일 빈 단계 제거 & 고밀도 파이프라인 뷰 10종 (0건 `.inf-sec-head` 모바일 숨김 `emptySecHeaders 3 → 0`, 슬림 단일 CTA `Need You`·텔레메트리 바, `firstPrTop 286px → 204px`, 3줄 PR 카드)
- [x] **MOB3-R07** Round 7 (#49) — 장치(Devices) & 영역(Areas) 중복 CTA 제거 · 데이터 밀도 극대화 10종 (Devices `#btnAddDevice`+`#btnOpenDeviceAccess` 1행 2열 `ctaSameRow=true`, 카드 내 중복 `[상세 보기]` `3 → 0`·`firstCardTop 266px → 189px`, Areas 거대 풀폭 버튼 `5 → 0`·빈 `+0/-0` 바 제거·`firstCardTop 222px → 186px`)
- [x] **MOB3-R08** Round 8 (#50) — 포트폴리오(Portfolio) · 워크스페이스 & WBS 모바일 가독성 강화 10종 (포트폴리오 `firstCardTop 178px → 166px`, `#pfViewSwitch` 모바일 워크스페이스 `0px` 오버플로, KPI/카드 수치 딥링크+복귀 필, WBS `firstRowTop 164px → 154px`)
- [x] **MOB3-R09** Round 9 (#51) — Read-First 모바일 인스펙터 & 크로스 엔티티 빠른 이동 10종 (`#inspBody` 최상단 `핵심 요약` 2열 균형 그리드 + 크로스 엔티티 점프 칩, `#inspQuickForm` `<details class="mob-edit-disclosure">` 모바일 기본 닫힘·`bodyHeight=421px`·`>=16px` 입력 유지, 데스크톱 100% 무회귀)
- [x] **MOB3-R10** Round 10 (#52) — 5중 게이트 · 12화면 시각 QA · 이종 교차검증 · A1 실운영 배포 10종 (`mobile_ux_v3_gate.sh --strict-v3` 6/6 + 기존 4중 게이트 전수 PASS, `docs/mobile-ux-v3-rounds.md`, 12화면 Before/After 육안 시각 QA+폴리싱 `86e213b`, `gpt-6-luna` 이종 교차검증 R2 `PASS` 0건 결함, 자문 관문 3 `[advisor:pass]`, Rust 테스트/릴리즈, 이슈 10건 종료, A1 3종 바이너리 무중단 배포)

---

## UX & Intuitiveness Benchmark & 6-Pain-Point Overhaul (`UXI-00` ~ `UXI-R10`, 무파괴 확장 게이트 · 100항목) (완료 ✅)

- [x] **UXI-00** 6단계 사용성·직관성 풀스택 격리 게이트 & 벤치마킹 기준선 구축 (`scripts/uxi_gate.sh`, `scripts/uxi_chrome_probe.mjs`, `docs/ux-intuitiveness-benchmark.md`, 기준 커밋 `b25498a`): ① 동결 불변식/릴레이/리포터 크레이트 격리(`exit 10`, 네거티브 테스트 실증) ② Rust 테스트+레거시 DB 무손실 마이그레이션(`exit 11`) ③ 보안·PII·구문·링크(`exit 12`) ④ 핵심+모바일+UXI 훅(`exit 13`) ⑤ 6대 페인포인트 라이브 API 스모크(`exit 14`) ⑥ 데스크톱+모바일 Headless Chrome 6대 페인포인트 인터랙션 프로브+`NEW_LEAKS=0`(`exit 15`)
- [x] **UXI-R01** Round 1 (#53) — 확장 SQLite 스키마 · 무손실 마이그레이션 · 리치 데모 시드 10종 (`tasks` `description`/`spec_url`/`spec_path`/`issue_url`/`issue_number`/`acceptance_criteria_json`, `areas` `recent_commits_json`/`pr_summary`/`pr_files_json`/`ci_checks_json`, `project_members` 테이블, `task_comments.entry_kind`, 2프로젝트 리치 시드, 레거시 DB 무손실 테스트 — `4cf42b7` 완료)
- [x] **UXI-R02** Round 2 (#54) — 백엔드 API & GitHub/로컬 Git 동기화 풍부화 10종 (`github_sync` 커밋·PR diff/파일·CI 체크 영속화+로컬 `git log` 폴백, `inflight` 문제 우선 정렬+PR 컨텍스트, `GET /api/areas/{id}/commits`, `GET /api/tasks/{id}/timeline`, `GET /api/devices?project_id=` 참여자 집계, `GET/POST/DELETE /api/projects/{id}/members`, 기존 5중 게이트 API 허용 목록 동기화 — `4cf42b7` · 183/183 Rust 테스트 PASS)
- [x] **UXI-R03** Round 3 (#55) — Pain Point #1: WBS 작업 상세 · 관련 설계 · 이슈 통합 뷰 10종 (Linear/Plane/Huly 스타일 통합 드로어, 상세 설명+편집, 설계서/이슈 링크 카드, 인터랙티브 완료 기준 체크리스트, WBS 행 인라인 배지, 마일스톤 목표/할일 추가 — `e63ceea` 완료)
- [x] **UXI-R04** Round 4 (#56) — Pain Point #2: 할일 보드 세부 이력 등록 & 통합 활동 타임라인 10종 (작업 이력/코멘트/차단 사유/결정 메모 등록 폼 `#taskWorklogForm`, 통합 타임라인 `#taskUnifiedTimeline`+필터, `+ 새 할일` 설계/이슈 입력 확장, 카드 컨텍스트 칩, `미배정·미할당` 중복 제거·`[상태 변경]` 정비 — `e63ceea` 완료)
- [x] **UXI-R05** Round 5 (#57) — Pain Point #3: 영역·브랜치별 커밋 이력 & 직관적 상태 요약 10종 (영역 카드 최근 커밋 2건+상세 10건 타임라인 `.uxi-branch-commits`, 미승인/위반 최상단 정렬, 암호 숫자→쉬운 한글 상태 요약+규칙 접기, Git 그래프 노드 커밋 연동 — `e63ceea` 완료)
- [x] **UXI-R06** Round 6 (#58) — Pain Point #4: PR 파악력 극대화 — Graphite/Linear Reviews 브리프 10종 (`확인 필요·실패` 최상단 정렬, 단계·위험 배지 전면 한글화 `승인 필수`/`자동 가능`, 3초 PR 카드 요약+`+N -M`+실패 체크명, `.uxi-pr-brief` 변경 파일+CI 체크+커밋+원클릭 승인 — `37d9b71`·`d83cc4d` 완료)
- [x] **UXI-R07** Round 7 (#59) — Pain Point #5: 결정·논의 집중 모드 & 노이즈 제거 10종 (Zulip/Linear 스타일 상단 TL;DR 결단 카드 `.thr-tldr-card`, 집중 보기 기본 ON으로 합성 `steps`·0건 반응 숨김+토글, 영문 배지 전면 한글화, `AGENT PEERS (DM)` 기본 접힘 분리 — `37d9b71`·`d83cc4d` 완료)
- [x] **UXI-R08** Round 8 (#60) — Pain Point #6: 프로젝트별 팀원·참여자 & 담당 현황 분리 10종 (`이 프로젝트 참여자·담당 현황` `.uxi-proj-roster` 최상단 분리, 역할·담당 영역·진행 할일·실행 장치 카드, `+ 참여자 배정` CRUD, 전역 장치 풀 분리·프로젝트 참여 배지·쉬운 상태 문구, 토폴로지 프로젝트 강조 — `37d9b71`·`d83cc4d` 완료)
- [x] **UXI-R09** Round 9 (#61) — 전역 직관성 · 쉬운 한국어 용어 통일 · 홈 시선 유도 10종 (`진행중`→`PR·배포` 통일, 홈 상단 `지금 확인 필요 N건` 시선 유도 카드, 모호 버튼 정비, 클릭 어포던스 `›`, 탭별 1줄 역할 안내, WCAG AA/모바일 폰트 준수 — `37d9b71`·`d83cc4d` 완료)
- [x] **UXI-R10** Round 10 (#62) — 6중 게이트 · 데스크톱/모바일 11화면 시각 QA · 이종 교차검증 · A1 실운영 배포 10종 (`uxi_gate.sh --strict-uxi` 노스킵 6/6 + 기존 5중 게이트 + Rust 186/186 + Python 90/90 전수 PASS, 11화면 시각 QA, `gpt-6-luna` R2 `PASS` + `pi:kiro/claude-opus-5.5` 자문 관문 3 `[advisor:pass]` + `safeHttpUrl`/`--end-of-options` 보안 강화 `673cb42`, 이슈 `#53`–`#62` 종료, A1 DB 백업 및 3종 바이너리 무중단 배포)

---

## Agent UX Auto-Discovery & Tool Sync (`AGX-01` ~ `AGX-05` · MCP · `pt` CLI · Skill · UI · A1 배포) (완료 ✅)

- [x] **AGX-01** `crates/teamd/src/mcp.rs` + `crates/teamd/src/server.rs`: MCP 서버 도구 11종 → **18종** 확장 (`create_task`, `update_task`, `log_task_entry`, `get_task_timeline`, `list_area_commits`, `list_project_members`, `assign_project_member`), `initialize.instructions` UXI 작업 루프 현행화, `http(s)://` URL 검증, `P0|P1|P2` 우선순위 일치, 비-사람 장치 토큰 쓰기 경계, `compact_tools=1` 검색 호환 및 Rust E2E 테스트 보강 (`5eb547d` · `22829e0`)
- [x] **AGX-02** `scripts/pt` + `tests/test_pt_cli.py`: `pt task add` 설명/설계/이슈/완료기준(`--desc`/`--spec-url`/`--spec-path`/`--issue-url`/`--issue-number`/`--criteria`), `pt task update` 체크리스트 토글(`--check`/`--uncheck`), `pt task log`(`worklog|comment|blocker|decision`), `pt task timeline`, `pt areas --commits`, `pt roster list|add|remove`, `pt devices --project` 추가 및 단위·모의 HTTP 테스트 17종 작성 (`3203a03`)
- [x] **AGX-03** `.agents/skills/peers-team/SKILL.md` + `docs/mcp-guide.md` + `docs/onboarding.md` + `docs/quickstart.md` + `web/team.html`: 에이전트 스킬(전역 심볼릭 링크 자동 반영)·문서·인앱 온보딩/매뉴얼 모달을 18종 MCP 도구·신규 `pt` 명령·UXI 6대 탭 기록 규약으로 일괄 현행화 (`548ada4` · `22829e0`)
- [x] **AGX-04** 통합 검증: `RUSTFLAGS="-D warnings" cargo test --workspace` (188/188 PASS), Python 107/107 PASS, 6중 UI/모바일/온보딩/UXI Chrome 격리 게이트 PASS, `glm-zcode/glm-5.3` R2 독립 교차검증 `PASS` + `dg backprop` v1 역귀속 완료 + `pi:kiro/claude-opus-5.5` 자문 최종 관문(`G3 R2`) `[advisor:pass]` (`45bbb3f`)
- [x] **AGX-05** A1 실운영(`team.insightflo.si`) 무중단 재배포(`/opt/peers-team/releases/45bbb3f`, DB 백업·SELinux 컨텍스트 적용) 및 라이브 `/health`(`ok:true`, `relay.connected:true`), `/mcp` `initialize`/`tools/list`(18종), HTML 마커 검증 완료

---

## KLIC Design System Visual Refinement RSI (`KLIC-RSI-01` ~ `KLIC-RSI-05` · `extract-taste` · `improve-ui` · `baseline-ui` · `re0-loop` · `dgate`) (완료 ✅)

- [x] **KLIC-RSI-01** Lap 0 — KLIC 디자인 시스템(`design.klic.co.kr/#tokens`, `#components`, `#blocks`) 실측 추출(`extract-taste`) + `peers-team` 현재 화면 Before 시각 베이스라인 캡처(데스크톱·모바일 Light/Dark) 및 `docs/klic-design-rsi.md` 토큰·컴포넌트·블록 매핑 계약 수립 (`dfa2e15`)
- [x] **KLIC-RSI-02** Lap 1 — KLIC 4계층 시맨틱 토큰(`#fbfcfe`/`#ffffff`/`#132c46`/`#52657b`/`#dfe5ee`/`#245fc2`/`#f5f7fb`/`#eaf0fb`, Dark `#101722`/`#172132`/`#e8eef8`/`#a8b6cc`/`#31425c`/`#91b6ff` + `#132c46`) + 컴포넌트 프리미티브(언더라인 탭·결합 헤어라인 KPI·`≤200ms` 명시 트랜지션·`prefers-reduced-motion`, `transition:all` 0건) `web/team.html` 1차 구현 (`21ff53c`, `devin` 격리 워크트리)
- [x] **KLIC-RSI-03** Lap 1 실측 QA & `re0-memo` — 6중 Chrome 게이트 전수 PASS + Lap 1 7화면 실사 시각 검수로 6대 잔여 결함(다크 탭 특이성·반전 흰색 필터 필·TL;DR 카드 공백·PR 액션 그라데이션·레거시 다크 hex·이중 테두리 미니 그리드)을 `re0-memo`로 도출 (`docs/klic-design-rsi.md`)
- [x] **KLIC-RSI-04** Lap 2 & Lap 2b RSI 리파인먼트 — `re0-memo` 6건 + `Claude Opus 5.5` Gate 3 발견(모바일 라이트 `.room-ch-list .ch-btn.active .ch-cnt` 대비 `1.00:1→6.02:1`, 다크 `7.95:1`, 활성 카운트 `opacity:1` AA `≥5.26:1`) + `mobile_ux_v3` `firstMsgTop`(`268px→258px`)·`.thr-tldr-actions` 줄바꿈 전량 보완 (`dc091bd`, `d8b6ab9`, `devin`), 6중 Chrome 게이트 전수 PASS + `glm-zcode/glm-5.3` R2 `PASS`(`dg backprop` `valid:true`, `fk_080b81394d54`) + `pi:kiro/claude-opus-5.5` 자문 최종 관문(`G3 R2`, `fk_93a1a903f593`) `[advisor:pass]`
- [x] **KLIC-RSI-05** `main` 병합(`19248bd`), `dg worktree remove` sha256 체크포인트 정리(`.herdr/checkpoints/klic-ship/klic-lap1`), A1 실운영(`team.insightflo.si`, `/opt/peers-team/releases/19248bd`, DB 백업·SELinux 컨텍스트 적용) 무중단 재배포 및 라이브 `/health`(`ok:true`, `relay.connected:true`)·HTML KLIC 토큰(`transition:all` 0건) 검증 완료

---

## Human-Readable Data Structure & Live Remediation (`HDB-01` ~ `HDB-06` · 전 메뉴 등록 구조 개편 · 결단 브리프 · A1 실데이터 정비) (완료 ✅)

- [x] **HDB-01** `crates/teamd-core/src/db.rs` + `crates/teamd/src/server.rs`: 6대 메뉴 사람 중심 등록 스키마 확장(`threads` 결단 브리프 8컬럼 `decision_question`/`context_summary`/`options_json`/`recommendation`/`approve_effect`/`reject_effect`/`waiting_on`/`waiting_reason`, `areas.description`), `PATCH /api/threads/{id}`·`PATCH /api/areas/{id}`, 선택지 기반 `/resolve`, `waiting_on=external` 인박스 분리, 중복 `[blocked]` 스레드 자동 방지, 교차 프로젝트 `milestone_id` 차단, 비종료 전이 `task_comments` 자동 기록, `assignee_name`·`related_area_names`·`milestone_title` 이름 해석 및 가짜 `9c1e4a2` 제거 (`fd36a35`, `cea9791`)
- [x] **HDB-02** `crates/teamd/src/mcp.rs`: MCP 서버 도구 18종 → **20종** 확장(`update_decision`, `update_area` 추가 + 기기 토큰 사람 결단 해결·강등 및 승인 `scope_globs` 변경 차단 가드 + `open_decision` 결단 브리프/`waiting_on` 필드 확장 + `data_quality_warnings` 가이드 반환 + `initialize.instructions` 사람 중심 등록 규약 현행화) 및 Rust 단위·E2E 보안 테스트 보강 (`6ad9788`, `765a801`)
- [x] **HDB-03** `web/team.html`: 전 메뉴 사람 중심 렌더링 개편 — 결정·논의 검은 ULID 디버그 박스 제거·10초 결단 브리프 카드(선택지 라디오/승인·반려 효과/외부 대기 배너/미구조화 안건 정리 요청)·중복 결단 버튼 3곳→1곳 통합(`firstMsgTop 258px→211px`), 포트폴리오 구조화 요약, WBS·할일 보드 담당자 실명·한글 타임라인·가짜 브랜치 숨김, 영역 설명·PR·배포 현황 카드, 팀원 한글 역할·해지 장치 접기, 인앱 20종 표기 정합 (`4201899`, `edc107a`, `ae54792`, `765a801`)
- [x] **HDB-04** `scripts/pt` + `tests/test_pt_cli.py` + `.agents/skills/peers-team/SKILL.md` + `docs/`: `pt decide` 결단 브리프/`--waiting-on` 옵션·`pt decide update`·`pt area update` 추가, Python 테스트 114/114 PASS, 에이전트 스킬·문서 20종 MCP 및 6대 메뉴 등록 규약 현행화 (`80c40bd`, `0e06e21`)
- [x] **HDB-05** 통합 검증: 3개 병렬 워크트리 통합, `RUSTFLAGS="-D warnings" cargo test --workspace` (192/192 PASS), Python 114/114 PASS, 6중 Chrome 게이트 전수 PASS + 시각 QA + `glm-zcode/glm-5.3` R2 독립 검증 `PASS`(`dg backprop` `valid:true`, `fk_e80a9672dfb3`) + `pi:kiro/claude-opus-5.5` 자문 관문 3 R2 `[advisor:pass]` (`fk_9d8abc43192a`) (`765a801`)
- [x] **HDB-06** `main` 병합(`75a1589`), `dg worktree remove` 4개 워크트리 체크포인트 정리, A1 실운영(`team.insightflo.si`, `/opt/peers-team/releases/75a1589`, DB 백업 `teamd-pre-hdb-20261214-141341.db`) 무중단 재배포, 149건 실데이터 정비 적용(프로젝트 7·마일스톤 11·할일 설명 48/48·작업이력 32건·영역 설명 20/20·`HACK-04` 외부대기 전환·`project_members` 19건) 및 라이브 `/health`·`/mcp`(20종)·HTML 검증 완료

---

## Archived Project Discovery UX (`ARC-01` ~ `ARC-02` · 프로젝트 전환기 보관 토글 · 완료 필터 보관 통합) (완료 ✅)

- [x] **ARC-01** `web/team.html`: ① 모바일 프로젝트 전환 시트(`#mobProjSheet` · `#btnMobProjSheetArchived`)·모바일 좌측 드로어(`#btnMobDrArchived`)·좌측 사이드바 프로젝트 헤더(`#sideToggleArchived`)·데스크톱 상단 드롭다운(`__toggle_archived__`)에 `종료·보관 포함` 토글 추가(`localStorage` 유지 + `보관` 배지 표시), ② 포트폴리오 `완료·보관` 필터(`data-pf-filter="done"` / KPI `진척`) 선택 시 종료·보관(`archived`) 프로젝트를 자동 로드·통합 표시 + 사이드바 `지금 결단 필요` 외부 대기 제외 및 `DEFAULT_MCP_TOOLS` 20종 정합 (`6ac7933`)
- [x] **ARC-02** 6중 Chrome 게이트 전수 PASS + `glm-zcode/glm-5.3` 독립 검증 `PASS`(`dg backprop` `valid:true`, `fk_37be4f5ba5fb`) + `pi:kiro/claude-opus-5.5` 자문 관문 3 `[advisor:pass]` (`fk_3fda9bfe42ef`) → `main` 병합(`6641945`) · `dg worktree remove` 체크포인트 정리 · A1 실운영(`team.insightflo.si`, `/opt/peers-team/releases/6641945`, DB 백업·SELinux 적용) 무중단 재배포 및 라이브 확인 완료

---

## Circle (Linear-Style) UX Pattern Extraction (`CIR-01` ~ `CIR-03` · 방향 A 선별 이식) (완료 ✅)

- [x] **CIR-01** `web/team.html`: ① 할일 표·WBS 인라인 1클릭 상태/우선순위/담당자 피커 팝오버(`#cirInlinePopover`, `Esc`/외부 클릭 닫기, 모바일 액션 시트 연동), ② 프로젝트 인스펙터 Linear식 Properties Rail + 영역별 SVG Capacity Ring(`.cir-cap-ring`), ③ PR 브리프(`.uxi-pr-brief`) 변경 파일 카테고리 자동 분류(`구현 코드`/`테스트`/`문서·설정` + 카테고리별 `+N -M`), ④ 결정·논의 `j`/`k` 키보드 순회 + `nuqs`식 URL 해시 필터 동기화(`pf`/`tstat`/`istg`/`rkind`) (`84c3dd9` · 6중 Chrome 게이트 1차 PASS)
- [x] **CIR-01b** `web/team.html`: 인라인 피커 API 호출 `api()` 경유 통일(A1 인증 쿠키·에러 처리)·토스트 등급·모바일 12px 바닥·필터 URL 해시 누락 보완 (`1710d5d`)
- [x] **CIR-01c** `web/team.html`: 좌측 사이드바 마일스톤·영역·할일·안건 및 상단 마일스톤 드롭다운 클릭 시 해당 탭 자동 이동 → 접힘 해제 → 선택·인스펙터 활성화 → 중앙 스크롤 및 포커스 펄스(`.side-focus-pulse`) 강조 수정 (`a65f24e`)
- [x] **CIR-01d** `web/team.html`: `glm-5.3`·`Opus 5.5` 교차검증 R1 발견 5건 수정 — ① `threads` 탭 `j`/`k` `openRoomThread` 스코프 크래시(`ReferenceError` → `target.click()`), ② 다크모드 `.cir-pop-item` 보조라벨 대비 WCAG AA 보강(`4.15:1→≥6.5:1`, `11.5px`), ③ URL 해시 `tstat` allowlist 검증, ④ 모바일 시트 선택 표시 `.active` 클래스 정합, ⑤ PR 파일 분류 경로 세그먼트 정규식 정밀화 (`5a42eba`)
- [x] **CIR-01e** `web/team.html`: `Opus 5.5` R2 정밀 보완 2건 — `.cir-pop-sub` 활성 상태 `opacity:.9` 제거(`4.36:1→5.26:1` Light AA 충족) 및 PR 파일 분류 정규식 `test_*.py` 포함·`configurator.ts` 오분류 제거 (`852b9c0`)
- [x] **CIR-02** 6중 Chrome 게이트(`uxi`/`ui_ux`/`onboarding`/`mobile_ux`/`mobile_ux_v2`/`mobile_ux_v3`) 전수 PASS + 시각 QA + `openscale/deepseek/deepseek-v4.1-flash` R3 독립 검증 `PASS`(`dg backprop` `valid:true`, `fk_ff69b00b699d`) + `pi:kiro/claude-opus-5.5` R3 자문 관문 3(`[advisor:pass]`, `fk_d3e45704a8a7`)
- [x] **CIR-03** `main` 병합(`dea6171`), `dg worktree remove` 체크포인트 정리(`.herdr/checkpoints/cir-ship/cir-ui`), A1 실운영(`team.insightflo.si`, `/opt/peers-team/releases/dea6171`, DB 백업 `teamd-pre-cir-20261215-050820.db`) 무중단 재배포 및 라이브 `/health`·5대 HTML 마커 검증 완료

---

## KLIC Block-Grade Design & Layout Overhaul (`KDX-01` ~ `KDX-06` · 상단 다이어트 · 배지 노이즈 제거 · WBS SVG 간트 · 에이전트 라이프사이클 · PR 파이프라인 · OS 터미널) (완료 ✅)

- [x] **KDX-01** `web/team.html`: **상단 크롬 다이어트 & 배지 노이즈 제거** — `PR·배포` 상단 8겹 크롬을 2단 이내로 접어 실제 PR 목록이 첫 화면 65%+ 차지하도록 재배치(보조 배포 스트립/요약 스트립 통합 접기), `PR·배포`·`결정·논의`·`할일` 카드의 과밀 컬러 배지(6~8개)를 **핵심 상태 1~2개 컬러 배지 + 중립 인라인 메타 텍스트(`·`)**로 톤 다운 (`c218f89`)
- [x] **KDX-02** `web/team.html`: **WBS 간트 KLIC `gantt-flux-wbs-svg` 수준 업그레이드** — 마일스톤/하위작업 시각 계층 분리, 간트 바 내부 하단 3px 진행률 채움(fill bar) 및 완료 비율 표기, 직각/유선형 SVG 의존선 토글(`.kdx-gantt-curve` / `#btnWbsCurveToggle`) 및 임계경로(Critical Path) 시각 강조 (`d306eda`, `3fbaa9e`)
- [x] **KDX-03** `web/team.html`: **할일 보드 KLIC `agent-task-lifecycle` 업그레이드** — 할일 탭 상단에 **6단계 라이프사이클 비율 분포 바(대기·실행·검증·승인·차단·완료)** + 에이전트별 원클릭 필터 칩 레일(`.kdx-lifecycle-bar`) 추가 (`6af38e7`)
- [x] **KDX-04** `web/team.html`: **PR·배포 KLIC `env-promotion-pipeline` + `timeline-pr-review-chain` & 장치 연결 OS 터미널 프리뷰** — PR·배포 6단계 숫자 박스를 연결형 승격 파이프라인(화살표/진행 노드)으로 격상, PR 인스펙터에 커밋→CI→리뷰→승인→머지 실행 체인 타임라인(`.kdx-pr-chain`) 추가, 장치 연결/온보딩 모달에 Mac/Linux/Windows OS별 터미널 스타일 프리뷰(`.kdx-term-card`) 적용 (`c218f89`)
- [x] **KDX-05** 6중 Chrome 게이트(`uxi`/`ui_ux`/`onboarding`/`mobile_ux`/`mobile_ux_v2`/`mobile_ux_v3`) 전수 PASS + 데스크톱/모바일 Light·Dark Before/After 시각 QA + `openscale/deepseek/deepseek-v4.1-flash` R3 독립 검증 `PASS`(`dg backprop` `valid:true`, `fk_63e4be8c1d1d`) + `pi:kiro/claude-opus-5.5` 자문 관문 3 R3(`[advisor:pass]`, `fk_100d5f11449f`) (`0e466a0`)
- [x] **KDX-06** `main` 병합(`1342916`), `dg worktree remove` 체크포인트 정리, A1 실운영(`team.insightflo.si`, `/opt/peers-team/releases/1342916`) 무중단 재배포 및 라이브 `/health`·6대 HTML 마커 검증 완료

---

## Plane-Inspired Power-User UX Package (`PLN-01` ~ `PLN-03` · AGPL-3.0 코드 무복사 · UX 개념 독자 구현) (완료 ✅)

- [x] **PLN-01** `web/team.html`: Plane 핵심 UX 4종 독자 구현 (Zero backend change) — ① **다중 선택 일괄 작업 바**(`.pln-bulk-bar`: 할일 표 체크박스 다중 선택·전체 선택 + 하단 플로팅 액션바로 상태/우선순위/담당자/마일스톤 일괄 `PATCH /api/tasks/{id}` + 부분 실패 요약), ② **그룹 하단 인라인 빠른 추가**(`.pln-quick-add`), ③ **상세 피크 오버뷰 3단 전환 + 연속 탐색**(`.pln-peek-bar`: 사이드/모달/전체화면 3단 토글 + `↑`/`↓` 6개 전 탭 연속 이동), ④ **표시 컬럼 토글 & 저장된 필터 뷰**(`.pln-col-menu` / `.pln-saved-views`) (`6af38e7`, `4554ebd`, `3fbaa9e`, `0e466a0`)
- [x] **PLN-02** 6중 Chrome 게이트 전수 PASS + 11화면 시각 QA + `openscale/deepseek/deepseek-v4.1-flash` R3 독립 검증 `PASS`(`fk_63e4be8c1d1d`) + `pi:kiro/claude-opus-5.5` 자문 관문 3 R3(`[advisor:pass]`)
- [x] **PLN-03** `main` 병합(`1342916`), `dg worktree remove` 정리, A1 실운영(`team.insightflo.si`, `/opt/peers-team/releases/1342916`) 무중단 재배포 및 라이브 마커 확인 완료

---

## 100-Point Design Audit Full Overhaul (`DA100-W1` ~ `DA100-W4` · 실증 디자인 결함 100건 4-Wave 전면 개편 · `design-audit-100.md`) (완료 ✅)

- [x] **DA100-W1a** `web/team.html`: **Wave 1 Band A — 전역 크롬·인스펙터·모바일 P0 결함 9건** (#22 상단/홈/사이드바 경고 수치 단일 소스 통일, #23 토스트 위치 이동으로 인스펙터 `전송` 겹침 해소, #31 팀원 인스펙터 `전송 (peers-bridge)` 클리핑·하단 여백 해소 및 미지원 탭 빠른 코멘트 숨김 #33, #32 프로젝트 인스펙터 `진척도`·`저장소` 중복 제거, #91 모바일 다크 `회의실` 흰색 눈부심 제거, #92 모바일 `에이전트 1:1 메시지` 우측 `▾` 잘림 수정, #93~95 모바일 하단 배지·스크롤 페이드·점 간격 수정) (`1f831f3`)
- [x] **DA100-W1b** `web/team.html`: **Wave 1 Band B — WBS·칸반·PR·영역·논의 P0 결함 13건** (#51~53 WBS `오늘` 배지 눈금 겹침 해소·기준선 `z-index` 바 아래로 내림·좌측 작업명 열 확장, #61~63 칸반 5열 영문 괄호 삭제·`one-way` 클리핑 해소·빠른추가 플레이스홀더 정리, #72 데스크톱 `.mob-inf-telemetry` 누출 차단, #73~75 PR 카드 칩/타임라인 라벨 클리핑 해소 및 `자동 가능`+`CI 실패` 모순 배지 제거, #76 영역 SVG 텍스트 가독성 확대, #81 결정·논의 TL;DR 이중 스크롤·하단 침범 해소) (`77bea6d`)
- [x] **DA100-W1v** Wave 1 + KDX + PLN 통합 보완(`mobile_ux_v3` `tasks.firstCardTop=197px`, `Opus` `cyclePlnInspector` 6개 전 탭 ID·`--emerald` 토큰·간트 채움 대비, 시각 QA `.inf-pr-quick`/칸반 `tc-top` 클리핑, `INF:` 접두사 정합 `3fbaa9e`·`0e466a0`) 및 6중 Chrome 게이트 + 11화면 실측 시각 QA + `openscale/deepseek/deepseek-v4.1-flash` (`dg backprop` `valid:true`, `fk_63e4be8c1d1d`) + `Opus 5.5` `[advisor:pass]` → `main` 병합(`1342916`) · A1 무중단 배포 완료
- [x] **DA100-W2a** `web/team.html`: **Wave 2 Band A — 쉘·홈·인스펙터 다이어트 14건** (#21 상단바 12→6 컨트롤 압축·`#topUtilMenu`, #24 좌측 레일 번호 정리, #25~28 상단 모호 버튼·사이드바 빈 뷰·하단바 9→4 `#bottomHelpMenu`, #34~37 WBS 편집 아코디언 기본 접기+데스크톱 토글·리사이저 그립·URL 축약, #41~46 홈 카드 배지 ≤2개·진행률 단일화·`전체 프로젝트 현황`·적응형 그리드·KPI 색 위계 정리) (`035333b`)
- [x] **DA100-W2b** `web/team.html`: **Wave 2 Band B — WBS·할일·영역·PR·논의·팀원 다이어트 14건** (#54~57 WBS 행 조작 호버 공개·툴바 압축·마일스톤 계층·`에이전트 공유`·`팀 공지`, #64~68 칸반 196px·카드 메타 1줄화·가동 중 띠 톤다운·차단 버튼 2열화, #77~80 영역 경계 아크 우회(`topY=58, arcY=8`)·경고 배너 단일화·PR 요약 중복 제거·PR 간트 라벨 비겹침, #82~85 결정·논의 중앙↔인스펙터 `연관 근거` 분리·`+ 새 안건 열기` 축소·버튼 위계, #87~90/#96 팀원 카드 `⋯` 메뉴·칩 구분·에이전트 메시지 송수신 톤 정돈) (`84c71b2`)
- [x] **DA100-W2v** Wave 2 통합 검증 완료 (Waves 2+3+4 일괄 통합 `dccba40` · 6중 Chrome 게이트 + 11화면 시각 QA + `openscale/deepseek/deepseek-v4.1-flash` R2 `PASS` + `Opus 5.5` `[advisor:pass]`)
- [x] **DA100-W3a** `web/team.html`: **Wave 3 Band A — CSS 토큰·아키텍처 정상화 15건** (#01/#07 레거시 Tailwind/하드코딩 hex 전량 시맨틱 토큰 치환, #03~05 radius 4단·shadow 3단·z-index 5단, #08~09 Pretendard/SUIT+Geist Mono 스택·다크 `.btn.primary` `#2563eb`/`#ffffff` AA 5.17:1, #86 `PEER_COLORS`/`PEER_COLORS_DARK` 아바타 AA 5.02–9.93:1 + 다크 텍스트 전용 `tx` 5.87–12.47:1) (`33058d2`, `7af8eda`)
- [x] **DA100-W3b** `web/team.html`: **Wave 3 Band B — 타이포·단색 아이콘·전면 한글화 15건** (#11~12 데스크톱 `11.5px` 하한, #13 핵심 이모지 정리, #14~15 영문 라벨/은어 전면 한글화(`프로젝트 요약`/`PR 상세`/`안건 채널`/`에이전트 팀원`/`중앙 허브`/`확인 필요`/`예상 배포`/`배포 완료`/`수정 허용 범위`/`커밋 차이`/`승인 필수`), #16~18 `tabular-nums`·`word-break:keep-all`·`text-wrap:balance`) (`a1e6d8a`)
- [x] **DA100-W3v** Wave 3 통합 검증 완료 (Waves 2+3+4 일괄 통합 `dccba40` · 6중 Chrome 게이트 + Light/Dark AA 실측 + `openscale/deepseek/deepseek-v4.1-flash` R2 `PASS` + `Opus 5.5` `[advisor:pass]`)
- [x] **DA100-W4** `web/team.html`: **Wave 4 — 스켈레톤·접근성·모션·모바일 폴리싱 20건** (#29 단색 SVG 테마 토글, #38~39 모달 Tab 포커스 트랩·배경 스크롤 잠금·통일 `AlertDialog` `제외하기` 위험 버튼, #69~70 칸반 드롭존·정렬 헤더 호버, #97 모바일 홈 `최근 에이전트 활동` 피드, #98 구조화 스켈레톤 쉬머, #99 전역 `:focus-visible`, #100 `≤180ms` compositor 전용 마이크로 모션 + `prefers-reduced-motion`) (`30463d0`, `7af8eda`)
- [x] **DA100-W4v** Wave 2+3+4 1차 통합 검증(`dccba40`, 실측 약 58/100 반영 확인 · 잔여 42건은 아래 `DA100-GAP` 트랙으로 재오픈해 전수 마감)

---

## User UX Priority & 100-Audit Gap Closure (`UXP-01` ~ `UXP-04`, `DA100-GAP-01` ~ `DA100-GAP-03`, `DA100-F1` ~ `DA100-F4`, `UXP-V`) (완료 ✅)

> 배경: 100선 실측 감사 결과 58건 반영·42건 부분/미반영(`!important` 419건·`:root` 밖 hex 94건·OS 이모지 112건·영문/은어 잔존·WBS 스플리터/세부 폴리싱 10건)을 솔직히 재오픈하고, 대표님 직결 4대 UX 요구(WBS 항목별 리사이즈·PR·배포 좌우/행간격 리사이즈·전역 되돌리기·짧은 숫자 ID)와 함께 비겹침 병렬 워크트리로 전량 마감했다.

- [x] **UXP-01** `web/team.html`: **WBS 좌우 드래그 스플리터 & 항목별(컬럼별) 너비 드래그 조정** (`#53` 완전 구현) — 좌측 WBS 기본 폭을 컴팩트 `46%`(모바일·저높이 가로모드 제외, 드래그 `26%`~`74%`, 더블클릭 초기화)로 전환, 8px 스플리터(`#wbsSplitter`) + 헤더 5열(`작업명`·`담당`·`시작~마감`·`상태`·`조작`) 10px 리사이즈 핸들(`.wbs-col-resizer`, `localStorage` `pt.wbs.splitPct`/`pt.wbs.colWidths`) 및 공유 `calc()` 트랙 폭으로 `WBS 작업명` 탄력 확장·헤더↔긴제목 행 `0px` 정렬 유지 (`b0a07ad`, `582aec5`, `15e7078`, `9ff8a3b`, `f0f37ac`)
- [x] **UXP-02** `web/team.html`: **전역 되돌리기(Undo) 엔진** — depth-20 `UndoStack`, 작업별 `_undoCollector` + `commitUndoBatch`(부분 실패 시 남은 건수 라벨 갱신), 실행 취소 가능 토스트에만 명시 바인딩되는 `undoToastAction(entryId)`, 상단 상시 노출 `#btnGlobalUndo`(`↶ 되돌리기`), 실제 오버레이/모달 가드(`isAnyModalOrOverlayOpen`) 연동 `⌘Z`/`Ctrl+Z`, 무음 no-op 폴백 없는 `POST /transition` 복원 및 중첩 `unscheduled_tasks` 재귀 조회 (`b7f78a7`, `844d187`, `b4a42ee`, `9ff8a3b`, `f0f37ac`)
- [x] **UXP-03** `web/team.html`: **사람용 짧은 숫자 중심 ID (`fmtHumanId`)** — 기존 짧은 ID(`T-01`, `M1`)는 유지하고 긴 ULID(>6자)는 FNV-1a 결정적 순수 숫자 코드(`#NNNN` 5자 / 마일스톤 `#NNN` 4자)로 홈·WBS·간트·캘린더·할일(칸반/표/스윔레인)·일괄선택·영역 SVG·PR·논의·인스펙터·모바일 시트/토스트 전 구간 통일(내부 `value`/`data-*`/API/툴팁 `title`/`ID 복사`만 원문 유지) (`91ad270`, `4c2c494`, `54121a4`, `b4a42ee`, `9ff8a3b`)
- [x] **UXP-04** `web/team.html`: **PR·배포(Inflight) 좌우 드래그 스플리터 & 행 높이·간격 3단계 조절 + 잔여 ULID 제거** — `.inflight-board` 8px 스플리터(`#infSplitter`, `26%`~`76%`, 더블클릭 48% 초기화, `pt.inf.splitPct`) + 3단계 행 높이·간격 전환(`[조밀 86px | 보통 106px | 여유 132px]` `#infDensitySwitch`, `pt.inf.density`) + 좌/우 스크롤 양방향 동기화 + PR 카드 잔여 ULID `fmtHumanId()` 적용 및 `.rail-seg` 다크 AA 명암비 통일 (`4c2c494`, `15e7078`)
- [x] **DA100-GAP-01** `web/team.html`: **CSS 토큰·아키텍처 실제 마감** (`#01`~`#06`) — `:root` 밖 라이트 비백색 하드코딩 hex `0건`, 레거시 다크 hex `0건`, `transition:all` `0건`, 데스크톱 raw `border-radius`(`999/10/12/6px`) `125→0건` 토큰화, 데스크톱 불필요 `!important` 축소(`419→371`; 잔여 371건은 모바일 `@media(max-width:820px)` 328건 + `[hidden]`/`.sr-only`/`prefers-reduced-motion` 43건으로 모바일 Chrome 게이트 보호 목적 의도 유지) (`034e1be`, `a06b574`, `15e7078`)
- [x] **DA100-GAP-02** `web/team.html`: **OS 이모지 단색 SVG 전면 교체 & 잔여 영문/은어 100% 한글화** (`#13`~`#15`) — 48종 Lucide 스타일 단색 SVG 헬퍼 `icoSvg()` 도입으로 컬러 OS 이모지(`[\U0001F300-\U0001FAFF]`) `112+→0건`(`esc(icoSvg)`/`textContent` 누수 0건), 잔여 `one-way`/`two-way`/`Drift`/`드리프트`/`Need you`/`PEER LINK`/`MILESTONE` UI 표기 한글 통일 (`c397d56`, `d93e946`, `9bae992`, `54121a4`)
- [x] **DA100-GAP-03** `web/team.html`: **누락된 디자인 감사 세부 UX 10건 마감** (`#30` 사이드바 보관 스위치 필, `#40` 인스펙터 기본 요약 3줄 KPI+CTA, `#47` `보관 포함` 필터바 통합, `#48` 프로젝트 1+ 시 가이드 버튼 축소, `#58` 마일스톤 다이아몬드 `+6px`, `#59` 간트 좌우 페이드·grab 커서, `#60` 캘린더 오늘 링+도트, `#90` 팀원·장치 데스크톱 세그먼트, `#98` 구조화 스켈레톤) (`c397d56`, `a06b574`, `9bae992`)
- [x] **DA100-F1** `web/team.html` (`<style>` `L1..L5855`): **CSS 아키텍처·토큰 최종 마감** (`#02~#06`, `#60`) — `.ico-svg`·`.cal-cell.is-today`·`.dev-desk-seg`·시맨틱 유틸리티 추가, 데스크톱 raw `border-radius` `125→0건` 정규화 및 다크 토스트/간트/마일스톤 AA 명암비 보정 (`a06b574`, `15e7078`)
- [x] **DA100-F2** `web/team.html` (`L5856..L10550`): **단색 SVG 아이콘 헬퍼(`icoSvg`) 도입 + HTML 셸·온보딩·사이드바 OS 이모지 0건화 & 한글화** (`d93e946`)
- [x] **DA100-F3** `web/team.html` (`L10551..L17650`): **6대 메인 뷰 OS 이모지 0건화 · 잔여 영문 0건화 · 세부 UX(`#47`/`#48`/`#90`) 마감** (`9bae992`)
- [x] **DA100-F4** `web/team.html` (`L17651..EOF`): **인스펙터·모달·Doctor·커맨드팔레트 OS 이모지 0건화 & 한글화 + 마일스톤 ULID 제거** (`54121a4`)
- [x] **UXP-V** 전 트랙 통합(`f0f37ac`) → 6중 Chrome 게이트(`ui_ux`/`onboarding`/`mobile_ux`/`mobile_ux_v2`/`mobile_ux_v3`/`uxi`) 전수 PASS + `openscale/deepseek/deepseek-v4.1-flash` R4 독립 검증 `PASS`(`dg backprop` `valid:true`, `fk_a4ca47741355`) + `devin` Fusion R1–R2 결함 20건 전량 수정 후 **`devin` `claude-opus-5-5-xhigh`** Gate 3 R4 `[advisor:pass]`(`fk_ddd5e1be5df1`, P0/P1/P2 0건) → `main` 병합(`21eadc0`) · A1 실운영(`/opt/peers-team/releases/21eadc0`, DB 백업·`/health` `ok:true`·라이브 12대 마커·OS 이모지 `0건`) 무중단 재배포 완료 · 전 브랜치/워크트리 정리 및 로컬 `main` 최신화

---

## Recent Shipped Improvements (`WBS-P3` · `PF-UNI` · `PF-LIVE` · `WAKE-01`) (완료 ✅)

- [x] **WBS-P3** `web/team.html`: WBS 기본 가로 오버플로 `0px` 보정 및 1:1 좌측 경계 컬럼 리사이저 마감 → `main`(`79b32f8`) · A1 무중단 배포 완료
- [x] **PF-UNI** `web/team.html`, `crates/teamd/src/mcp.rs`, `crates/teamd/src/server.rs`: 포트폴리오 카드 3줄(`개요`·`작품`·`신청 ID`) 고정·글자수 제한(`clipCardText`)·카드 높이 `0px` 통일 + MCP 21번째 도구 `update_project` 추가 + A1 실운영 4개 프로젝트 설명 정규화 → `main`(`ec2728b`) · A1 무중단 배포 완료
- [x] **PF-LIVE** `crates/teamd-core/src/db.rs`, `web/team.html`: 포트폴리오 실시간 실행 Liveness(최근 10분 활동 + `+2분` 시계 오차 가드 + 활성 실행 리스 + worklog 하트비트 갱신) 기반 스피너 vs `진행·유휴`/`대기 중` 정직 구분 + 30초 자동 갱신(195/195 테스트 · UXI 6대 게이트 · DeepSeek R2 · Gemini 4 Carbon Gate 3 `[advisor:pass]`) → `main`(`4e4b620`) · A1 무중단 배포 완료
- [x] **WAKE-01** `crates/teamd-core/src/db.rs`, `crates/teamd/src/server.rs`, `web/team.html`: `에이전트에 정리 요청` 3중 버그 수정(`notify_last_agent` 교정 + `notify_wake` 호환 + `wake_attempted_peer` 노출 + SSE 재렌더 내성 `state.briefReqInFlight` + `allPeerMembers()` 표시명 알림 + 댓글 전체 이력 스캔·등록 에이전트/프로젝트 활성 담당자 폴백·human/reporter/비활성 차단; 200/200 테스트 · UXI 6대 게이트 · DeepSeek R2 `dg backprop PASS` · Gemini 4 Carbon Gate 3 `[advisor:pass]`) → `main`(`f117e03`) · A1 무중단 배포 완료

---

## Focus-First Progressive Disclosure UI Redesign (`FOC-01` ~ `FOC-05` · 크롬 다이어트 · 메인 3축 · 운영 도구 분리 · 맥락 점프) (완료 ✅)

- [x] **FOC-01** `web/team.html`: **1단계 크롬 다이어트 & 온디맨드 인스펙터** — 데스크톱 우측 인스펙터 기본 닫힘(`.app.insp-closed`·항목 클릭 시 자동 오픈·`×`/`Esc`/상단 `상세` 토글), 좌측 사이드바 기본 접힘(`layoutMode='rail'`) + 슬림 레일(주 3축 + 구분선 + 보조 3개), 조건부 상단바(정상 `API·SSE`·빈 `되돌리기`·`0건` 알림·무관 필터 숨김), 데스크톱 하단 상태바·중복 부제목 정리(DOM/Gate 4 훅 100% 보존) (`77e7614`)
- [x] **FOC-02** `web/team.html`: **2단계 메인 3축(`현황 · 작업 · 결정`) + `운영 도구 ▾` + 3-way 작업 전환 + 맥락 점프** — 상단 탭 3축 압축 및 활성 운영 탭 승격, `운영 도구 ▾` 팝오버(`z-index:28/50` · 다크 모드 숨김 탭 구체성 보정), `WBS·간트 | 캘린더 | 할일 보드` 단일 3-way 전환기 통합(모바일 `<=820px` 자동 숨김), 포트폴리오 카드 수치(`완료·실행·PR·미결정·에이전트`) 클릭 시 프로젝트 전환·크롬 동기화 즉시 점프 (`77e7614`, `490211c`, `30b828b`)
- [x] **FOC-03** Chrome 3대 게이트(`uxi_gate` 12/12 + `mobile_ux_gate` 53/53 + `onboarding_gate` 16/16 = 81/81, 오류/오버플로 0건) + R2/R3 전용 Chrome CDP 프로브(`UI_FOCUS_R2_E2E_PASS=1`, `UI_FOCUS_R3_ALL_3_CARBON_FIXES_PASS=1`) + `openscale/deepseek/deepseek-v4.1-flash --thinking max` R3 독립 검증 `dg backprop PASS` (`fk_4e56f3108585`) (`30b828b`)
- [x] **FOC-04** Gemini 4 Carbon Gate 3 R2 전면 실측 감사(`advisor-pass-ui-focus-r2.json`) 3건 전량 해결 후 GLM-5.3 max Gate 3 R3 재감사 `[advisor:pass]`(`advisor-pass-ui-focus-r3.json`, `fk_d852fc92e86c`, 0 findings) (`30b828b`)
- [x] **FOC-05** `main` 병합, A1 실운영(`team.insightflo.si`) 무중단 배포, 워크트리·브랜치 정리 및 로컬 `main` 최신화 완료

---

## Modularization Overhaul (`MOD-01` ~ `MOD-04` · 거대 단일 파일 무회귀 분할 · `modularization_plan.md`) (완료 ✅)

- [x] **MOD-01** `web/src/{css,html,js}/*`, `scripts/build_team_html.py`, `scripts/uxi_gate.sh`: **Wave 1 — `web/team.html`(24,001줄) 무회귀 소스 분할** — CSS·HTML·JS를 24개 도메인 모듈(`web/src/` + `manifest.json`)로 분리, 경로 탈출·심볼릭 링크 차단 및 atomic write 실패 정리까지 보강된 Python 어셈블러(`scripts/build_team_html.py --check`)와 `uxi_gate.sh` 동기화 가드 반영, `web/team.html` **SHA-256 100% 바이트 동일**·`git diff --check` 0건 검증·GLM-5.3 max `[advisor:pass]`·DeepSeek `--thinking max` `dg backprop PASS`(`fk_5913dc46f590`) 후 `main` 병합 (`ff53ae7`)
- [x] **MOD-02** `crates/teamd-core/src/db/*`: **Wave 2 — `db.rs`(8,928줄) 도메인 모듈 분할** — `mod`/`schema`/`projects`/`tasks`/`milestones`/`areas`/`threads`/`devices`/`auth_mcp`/`onboarding_tests` 10개 모듈로 분리 및 `pub use` 재노출(외부 API 0줄 변경), DeepSeek `--thinking max` 독립 검증 `dg backprop PASS`(`fk_6485cce8d960`) · 전체 워크스페이스 테스트 0경고 통과 후 `main` 병합 (`9366838`)
- [x] **MOD-03** `crates/teamd/src/server/*`: **Wave 3 — `server.rs`(8,568줄) 라우트·인증·테스트 모듈 분할** — `mod`/`access`/`mcp_gateway`/`routes_get`/`routes_post`/`interactions`/`routes_mutate`/`tests` 8개 모듈로 분리(외부 API 0줄 변경), GLM-5.3 max 독립 검증 `dg backprop PASS`(`fk_85fe9e88ea11`) 후 `main` 병합 (`1855c34` / `93d59e8`)
- [x] **MOD-04** `crates/teamd/src/mcp/*`, `crates/teamd-core/src/tests/*`: **Wave 4 — `mcp.rs`(3,199줄) 5개 모듈(`mod`/`helpers`/`execute`/`definitions`/`tests`) + `teamd-core/src/tests.rs`(2,747줄) 5개 도메인 테스트 모듈 분할** (레거시 Python 파일은 비파괴 보존) — 교차 모델 독립 검증(`fk_32941aa61d1f` DeepSeek max PASS · `fk_68199fa5eac8` GLM-5.3 max PASS) 및 전체 워크스페이스 테스트 0경고 통과 후 `main` 병합 (`9f9cc21`, `7eaafc9`)

---

## Portfolio Card Visual Polish (`PF-CLEAN-01` · 색점 제거 · 이중 선택 버그 수정 · AI slop 테두리 제거) (완료 ✅)

- [x] **PF-CLEAN-01** `web/src/js/04-onboarding-portfolio.js`, `web/src/js/03-api-sse-chrome.js`, `web/src/js/02-mobile-layers-undo.js`, `web/src/css/{02-shell-components,05-mobile,07-klic-focus-layer}.css` → `scripts/build_team_html.py`: **포트폴리오 카드 시각 정리 (Option 1)** — ① 별표 옆 비인터랙티브 색점(`.pf-card-dot`) 제거, ② `isCur || isSel` 이중 선택 버그 수정 및 데스크톱/모바일 인스펙터 닫힘 시 프로젝트 `state.selected` 즉시 해제, ③ 두꺼운 파란 테두리·상단 바(`.amos-card.active-proj`) 제거하고 전체 `1px` 중립 외곽선 통일 + 인스펙터 열림 카드 1개에만 `shadow-md`·`열람 중` 뱃지 표시 → Chrome 6대 게이트(`uxi_gate.sh` 12/12) + 실브라우저 CDP(`PF_CLEAN_01_LIVE_CDP_PASS=1`) + DeepSeek `--thinking max` 독립 검증 `pass`(`fk_b17bc393e60b`) 후 `main` 병합 및 A1 배포 (`409530d` / `ccfb86b`)

---

## Work & Threads Tabs UI Polish (`WT-01` ~ `WT-03` · 할일 보드 · 결정 탭 · WBS 간트 정리) (완료 ✅)

- [x] **WT-01** `web/src/js/06-view-tasks.js`, `web/src/js/03-api-sse-chrome.js`, `web/src/js/02-mobile-layers-undo.js`, `web/src/css/{03-views-desktop,07-klic-focus-layer}.css`: **할일 보드 상단 5줄 중복 툴바 압축 + 닫힌 인스펙터 파란 테두리 제거** — 데스크톱 중복 필터(`task-facet-bar`, `pln-saved-views`, `컴팩트 카드`, `빈 열 접기`, `kdxLifecycleHtml`)를 기본 접힘 `필터 ▾` 패널(`.task-filters-drawer`)로 수납, `.task-card.selected`는 인스펙터 열림 시에만 중립 윤곽·`shadow-md` 표시 (`f4d47f0` / `3c4c14f`)
- [x] **WT-02** `web/src/js/09-view-threads.js`, `web/src/css/{03-views-desktop,07-klic-focus-layer}.css`: **결정 탭 `10초 결단 브리프` 상단 잘림 수정 + 중복 요약 카드·이중 좌측 컬러바 제거** — `#inlineWaitCard` 존재 시 `#roomStream` 스크롤을 브리프 상단에 맞추고(`waitTopDelta=+26px`), `.thr-tldr-card.is-brief-active`를 1줄(`26px`) 요약 바로 축약(Gate 4/6 `.thr-tldr-card` 훅 유지), 두꺼운 좌측 컬러바 제거·중립 `1px` 테두리 통일 (`f4d47f0` / `3c4c14f`)
- [x] **WT-03** `web/src/js/05-view-wbs.js`, `web/src/css/{03-views-desktop,07-klic-focus-layer}.css`: **WBS 간트 `오늘` 배지 날짜 겹침 해소 + 18개 툴바 컨트롤 정리** — `.gantt-ticks`/`.wbs-thead` `48px` 정렬 및 `오늘` 배지 상단 전용 레인 분리(`12.17` 겹침 제거), 보조 제어(`펼침`/`접기`/`차단·지연 강조`/`유선형`/`설계 연결됨`)를 `#wbsOptsMenu`(`표시 ▾`) 팝오버로 수납 → `build_team_html.py` 재조립·Chrome 6대 게이트(12/12)·실화면 캡처·DeepSeek max 독립 검증 `pass`(`fk_ae87f002ccb7`) 후 `main` 병합 및 A1 배포 (`f4d47f0` / `3c4c14f`)

---

## Ops Tools & Mobile 390px Polish (`OPS-01` · `OPS-02` · `MOB-01`) (완료 ✅)

- [x] **OPS-01** `web/src/js/07-view-areas.js`: **영역·브랜치 상단 맵 SVG 텍스트 겹침 및 잘림 해소** — `cardW` 확장(`160`→`196`), `머지 #...`·`커밋 지연` 텍스트를 영역명 우측(`y+46`, 최대 11자 안전 축약)으로 분리해 `활성 N건 · +a/-b`와 겹침 완전 제거, 에이전트 필 폭 확장(`86px`/`pid.slice(0,9)`, 2개+`+N` 배지) (`8bba664` / `2b79edb`)
- [x] **OPS-02** `web/src/js/08-view-inflight.js`, `web/src/js/03-api-sse-chrome.js`, `web/src/js/02-mobile-layers-undo.js`, `web/src/css/03-views-desktop.css`: **`PR·배포` 중복 필터 알약 바 정리 + 닫힌 인스펙터 선택 하이라이트 제거** — 데스크톱(≥821×481)에서 필터 없을 때 중복 알약 바 숨김·필터 활성 시 `표시 중: N/M건` + `필터 해제` 1줄 노출(모바일 알약 유지), `.inf-item.selected`는 인스펙터 열림 시에만 중립 표면(`var(--surface-2)`) 표시 및 데스크톱/모바일 닫힘 시 즉시 해제 (`8bba664` / `2b79edb`)
- [x] **MOB-01** `web/src/css/05-mobile.css`: **모바일 390px 포트폴리오 헤더 순서 교정 + 결정 목록 초기 파란 테두리 제거** — 모바일 포트폴리오 카드 `pf-mob-pct` `order:3`, `traffic-pill`·`badge.danger/warn` `order:4` 정렬(`☆ 제목 25%` 1행 + 상태·차단 2행), 모바일 결정 목록 `.room-sub-row .ch-btn.active` 중립 카드 테두리 통일 → `build_team_html.py`·Chrome 6대 게이트(12/12)·전후 실캡처·DeepSeek max 독립 검증 `pass`(`fk_fd571b9b9d3b`) 후 `main` 병합 및 A1 배포 (`8bba664` / `2b79edb`)

---

## Repository Review Fixes (`PR #69` · `#63`~`#68` 통합 · 완료 ✅)

- [x] **REV-01** `PR #69` (`23e7ecf`): **코드 검토 · 테스트 · `clippy` 검증 완료** — Rust 워크스페이스 215/215 PASS(`RUSTFLAGS="-D warnings"`), Python 125/125 PASS, `clippy` 신규 경고 0건(기존 `main` 52건 + 동결 `peers-relay-invariants` 5건), GitHub `ci-full`·`anneal-verify` PASS
- [x] **REV-02** `PR #69` (`#63`~`#68`): **대표님 승인(`0`) 후 merge commit 일괄 병합 완료 (`08d2419`)** — `gh pr ready 69` + `gh pr merge 69 --merge --admin` (개별 PR `#63`~`#68` 전부 `MERGED` 자동 전환, `protect-main-peers-team` ruleset 무변경 유지)
- [x] **REV-03** **A1 실운영 배포 완료 (`08d2419`)** — DB 백업(`/var/backups/peers-team/teamd-20261225-110700.db`) 후 3종 바이너리(`teamd`·`peers-reporter` 신규 빌드 + `peers-relay` 유지) 원자적 교체(`/opt/peers-team/releases/08d2419`), `peers-teamd`·`peers-relay` `active`, `relay.connected=true`, 교차 사이트 차단(`Origin: https://evil.example` → `HTTP 403`) 실측 확인




