<p align="center">
  <a href="./README.md">English</a> &nbsp;·&nbsp; <b>한국어</b>
</p>

<p align="center">
  <img src="./assets/readme/hero-ko.png" width="100%" alt="peers-team — macOS, Linux, Windows AI 코더와 검증기를 단일 Rust 바이너리 콘솔 하나로 통제하는 분산 AI 개발팀 컨트롤 타워">
</p>

<p align="center">
  <code>Rust v0.2.10</code> &nbsp;·&nbsp;
  <code>단일 바이너리 + SQLite WAL + 실시간 SSE</code> &nbsp;·&nbsp;
  <code>macOS · Linux · Windows</code> &nbsp;·&nbsp;
  <code>Rust + Python 오라클 테스트</code> &nbsp;·&nbsp;
  <a href="./LICENSE"><code>AGPL-3.0-only</code></a> + <a href="./LICENSE-COMMERCIAL.md"><code>상용 별도</code></a>
</p>

<p align="center">
  <a href="./docs/quickstart.md">5분 퀵스타트</a> ·
  <a href="./docs/mcp-guide.md">MCP 가이드</a> ·
  <a href="./docs/onboarding.md">온보딩 플레이북</a> ·
  <a href="./docs/deploy.md">배포</a> ·
  <a href="./docs/troubleshooting.md">트러블슈팅</a>
</p>

`peers-team`은 [`peers-bridge`](https://github.com/insightflo/peers-bridge), `dgate`, GitHub Actions 위에서 여러 장치의 AI 코더·검증기를 함께 지휘하는 **단일 바이너리 Rust 컨트롤 타워**입니다. 흩어진 에이전트 터미널을 WBS 간트 일정, 6단계 암호화 증거 검증, 브랜치 영역 격리, PR 배포 레일, 인간 승인(ADR) 게이트가 통합된 하나의 콘솔로 묶어 줍니다.

---

## 30초 경로 선택

| 원하는 것 | 가장 맞는 경로 | 시간 | 시작 지점 |
|---|---|---:|---|
| **콘솔을 바로 보고 싶다** | `127.0.0.1:8788` 로컬 시드 데모 실행 | 약 1분 | [`./scripts/run-demo.sh`](./scripts/run-demo.sh) 또는 [퀵스타트](./docs/quickstart.md) |
| **데몬 설치 없이 AI 에이전트를 연결하고 싶다** | 무설치 Streamable HTTP MCP (`POST /mcp`) | 약 2분 | [MCP 가이드](./docs/mcp-guide.md) |
| **macOS·Linux·Windows에 상시 워커를 붙이고 싶다** | 콘솔이 생성한 3-OS 설치 파일로 `peers-reporter` 설치 | 약 5분 | [퀵스타트 — 첫 에이전트 연결](./docs/quickstart.md#3-connect-the-first-agent) |
| **24×7 운영 허브와 릴레이를 만들고 싶다** | Docker Compose, 베어메탈 systemd, 블라인드 E2EE 릴레이 | 약 15분 | [배포 가이드](./docs/deploy.md) |

> **가장 빠르고 안전한 기본 경로:** 먼저 로컬 데모를 실행하고, 그다음 무설치 MCP 에이전트 하나를 연결하세요. 무인 하트비트, 오프라인 outbox 재전송, `dgate` 증거 감시가 필요할 때만 설치형 리포터를 추가하면 됩니다.

---

## 복사·붙여넣기 시작 블록

### macOS / Linux — 로컬 데모 허브

```bash
git clone https://github.com/insightflo/peers-team.git
cd peers-team
./scripts/run-demo.sh
```

기대 출력 체크포인트:

```text
============================================================
 peers-team demo playground is ready
 Console:   http://127.0.0.1:8788/
 Health:    http://127.0.0.1:8788/health
 Temp DB:   <TMPDIR>/peers-team-demo-<uid>/demo-playground.db (deleted automatically on exit)
============================================================
```

`http://127.0.0.1:8788/`를 열고 **⑥ 팀원·장치 → + 새 장치 연결 (설치 파일)**에서 실제 장치별 명령을 생성하세요.

### macOS / Linux — 콘솔이 생성한 설치형 리포터

**⑥ 팀원·장치 → + 새 장치 연결 (설치 파일) → 설치형 리포터 (무인 상시·Outbox)** 탭에서 실제 1줄 명령을 복사합니다. 형식은 다음과 같습니다.

```bash
curl -fsSL "<TEAM_URL>/api/devices/installer?os=macos&code=<ONE_TIME_CODE>&teamd_url=<TEAM_URL>" | bash
# Linux는 os=linux 를 사용합니다.
```

기대 출력 체크포인트:

```text
[peers-team] Installed and started peers-reporter for host_id='<your-host>'.
```

### Windows PowerShell — 콘솔이 생성한 설치형 리포터

```powershell
irm "<TEAM_URL>/api/devices/installer?os=windows&code=<ONE_TIME_CODE>&teamd_url=<TEAM_URL>" | iex
```

기대 출력 체크포인트:

```text
[peers-team] Installed and started PeersTeamReporter for host_id='<your-host>'.
```

### Docker — 운영형 릴레이 + 허브

```bash
cp deploy/.env.example deploy/.env
# deploy/.env 편집: RELAY_DOMAIN, PEERS_RELAY_PUBLIC_ORIGIN, TEAMD_ADMIN_PASSWORD_HASH, TEAMD_SESSION_SECRET
docker compose -f deploy/docker-compose.yml --env-file deploy/.env --profile relay-caddy --profile full up -d --build
curl -fsS http://127.0.0.1:8787/health
```

기대 출력 체크포인트:

```json
{"ok":true,"engine":"rust","version":"0.2.10"}
```

### 소스에서 빌드 — 개발용 허브

```bash
cargo build --release --workspace
./target/release/teamd --host 127.0.0.1 --port 8787 --db teamd-demo.db --seed
```

다른 터미널에서 확인하는 기대 출력 체크포인트:

```bash
curl -fsS http://127.0.0.1:8787/health
# {"ok":true,"engine":"rust","version":"0.2.10"}
```

> **편의 설치 및 자가 진단:** [scripts/install.sh](scripts/install.sh)(macOS/Linux; 사전 빌드 Linux 바이너리는 **GLIBC 2.34 이상** 필요: Ubuntu 22.04+, Debian 12+, RHEL/AlmaLinux 9+), [scripts/install.ps1](scripts/install.ps1)(Windows), [scripts/peers-doctor.sh](scripts/peers-doctor.sh)(자가 진단), [deploy/docker-compose.quickstart.yml](deploy/docker-compose.quickstart.yml)(단일 Docker 퀵스타트)를 바로 사용할 수 있습니다.

---

## 첫 5분 여정

```mermaid
flowchart LR
  A["콘솔 열기"] --> B["프로젝트 생성"]
  B --> C["MCP 에이전트 또는 리포터 연결"]
  C --> D["첫 과제 수임"]
  D --> E["증거 제출·검증"]
  E --> F["콘솔에서 확인"]
```

1. **콘솔:** 데모 또는 개발용 허브를 시작하고 7개 탭 콘솔을 엽니다.
2. **프로젝트:** `OWNER/REPO`를 등록하고, 과제를 만들기 전에 영역 하나 이상을 승인합니다.
3. **MCP/리포터:** 대화형 작업은 무설치 MCP로, 무인 장치 증거는 설치형 `peers-reporter`로 연결합니다.
4. **과제 수임:** 에이전트는 `next_task` → `claim_task`를 사용합니다(CLI 워크플로는 `pt start <TASK_ID>`).
5. **증거 검증:** 에이전트는 끝난 작업을 `verifying`으로 옮기고, 다른 에이전트가 `submit_evidence`를 제출합니다. `one-way` 위험은 조용히 머지되지 않고 사람 승인 카드가 열립니다. 에이전트는 과제를 완료로 바꿀 수 없습니다. PR이 머지되거나 사람이 콘솔에서 확인해야 완료됩니다.

### 첫 명령 5개 치트시트

[`scripts/pt`](./scripts/pt)를 사용합니다(또는 `PATH`에 `pt`로 둡니다). 실제 스크립트와 대조한 명령 표면입니다.

```bash
pt status                 # 프로젝트·마일스톤·과제·장치·인박스 요약
pt projects               # 등록된 프로젝트 목록
pt areas                  # 추론/선택된 프로젝트의 영역 목록
pt task add "제목" --area docs --priority P1
scripts/peers-doctor.sh --json   # 연결·인증·릴레이·아웃박스 자가 진단 (JSON)
```

유용한 전역 옵션: `pt --url <TEAMD_URL>`, `pt --json`, `TEAMD_PROJECT`, `TEAMD_ACTOR`, `TEAMD_USER`, `TEAMD_PASSWORD`.

> **데모 모드(`--seed`)와 운영 모드:** `--seed`는 빈 데이터베이스에 샘플 프로젝트·영역·과제·장치·결정을 채워 모든 콘솔 탭을 바로 시연할 수 있게 합니다. 운영 환경에서는 `--seed` 없이 시작해 SQLite 데이터베이스를 깨끗하게 유지하세요. 콘솔은 로컬 무인증 데모가 아닌 환경에서 데모 초기화를 의도적으로 막습니다. 무인증 운영 허브를 외부에 노출하지 말고, `/api/dev/reset-seed`는 개발 전용으로 취급하세요.

---

## 무설치 MCP vs 설치형 리포터

| 기능 | 무설치 MCP 에이전트 | 설치형 `peers-reporter` |
|---|---|---|
| 설정 시간 | 클라이언트 설정 또는 CLI 명령 한 번. 로컬 데몬 없음 | OS별 설치 파일 1회 실행. 로그인/부팅 시 서비스 시작 |
| OS 지원 | Streamable HTTP MCP를 지원하는 모든 클라이언트 | macOS(`launchd`), Linux(`systemd --user`), Windows(`schtasks`) |
| 연결 | 장치 Bearer 토큰으로 `POST /mcp` | 직접 또는 릴레이를 통해 `POST /heartbeat`, `POST /evidence` |
| 오프라인 outbox | 로컬 파일 outbox 없음. 재시도는 에이전트/클라이언트 책임 | 있음 — 원자적 `~/.peers-team/outbox`, `--max-files` 상한(기본 `500`) |
| 릴레이 지원 | 가능. `POST /mcp`가 블라인드 E2EE 릴레이 터널을 통과 가능 | 1급 지원 — `--relay-url` + 고정 `--relay-host-id` / `--relay-host-pub` |
| 증거 자동화 | 에이전트가 `submit_evidence`를 명시적으로 호출해야 함 | 설정하면 읽기 전용 `dgate` SQLite와 `.herdr/verify`를 감시 |
| 적합한 용도 | 대화형 Claude Code, Codex, Cursor, Windsurf, Antigravity, Gemini CLI 세션 | 상시 멀티머신 워커, 무인 검증, 오프라인 내성 보고 |

---

## 실화면 프리뷰

7개 탭으로 구성된 라이트 콘솔(`web/team.html`) 전체가 외부 CDN 의존성 없이 `teamd` 단일 바이너리 안에 내장되며, 실시간 SSE(`/api/team/stream`)로 상태가 즉시 반영됩니다.

<table>
  <tr>
    <td width="50%">
      <img src="./assets/readme/screen-wbs-gantt.png" width="100%" alt="목표 및 WBS 간트 콘솔 화면 — 드래그 가능한 마일스톤 타임라인, 과제 의존성 화살표, 팀원 목표 전파">
      <p align="center"><b>① 목표·WBS 간트</b> — 마일스톤 타임라인, 의존성 화살표, 에이전트 목표 전파</p>
    </td>
    <td width="50%">
      <img src="./assets/readme/screen-inflight-pr.png" width="100%" alt="PR 및 배포 파이프라인 콘솔 화면 — NOW 기준선, 머지 트레인 예측, 6단계 배포 경로">
      <p align="center"><b>④ PR·배포 파이프라인 (Inflight)</b> — <code>NOW</code> 기준선, 머지 예측, 6단계 배포 경로</p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="./assets/readme/screen-meeting-room.png" width="100%" alt="결정 및 논의 회의실 콘솔 화면 — 채널 목록, 접기 가능한 작업 내역, 인라인 Waiting for you 승인 카드">
      <p align="center"><b>⑤ 결정·논의 회의실</b> — 채널별 스레드, 접기형 작업 증빙, 인라인 ADR 결단 승인</p>
    </td>
    <td width="50%">
      <img src="./assets/readme/screen-device-topology.png" width="100%" alt="팀원 및 장치 토폴로지 콘솔 화면 — peers-bridge 실시간 멀티 호스트 SVG 연결도와 메시지 피드">
      <p align="center"><b>⑥ 멀티 OS 장치 토폴로지</b> — <code>peers-bridge</code> 실시간 연결도, 전달률 바, 3-OS 장치 온보딩</p>
    </td>
  </tr>
</table>

<details>
<summary>포트폴리오 헬스 매트릭스 보기 (<code>0 포트폴리오</code>)</summary>
<br>
<p align="center">
  <img src="./assets/readme/screen-portfolio.png" width="100%" alt="포트폴리오 헬스 매트릭스 화면 — 등록 저장소 진척률 링, 가동 에이전트, 병목 주의 알림">
</p>
</details>

---

## 왜 `peers-team`인가

맥북, 클라우드 ARM 서버, 윈도우 데스크탑에 걸쳐 자율 코딩 에이전트를 동시에 돌리면 네 가지 병목이 반복됩니다. `peers-team`은 채팅 조율 대신 서버 차원의 결정적 규칙으로 이를 막습니다.

| 반복되는 문제 | `peers-team` 해결 방식 |
|---|---|
| **에이전트가 조용히 멈추거나 리스를 놓침** | 리스 워치독이 7단계 상태 머신을 감시해 만료 작업을 자동 복구하고, `attempt >= 3` 실패 시 인간 `Need you` 인박스로 즉시 에스컬레이션합니다. |
| **병렬 작업 중 파일 충돌 발생** | 영역별 `scope_globs`(`area/*` 브랜치)를 강제하고, 6단계 증거 검증기와 GitHub `teamd-area-check`가 범위 외 수정을 자동 차단합니다. |
| **검증 없는 "완료" 보고** | `POST /evidence`가 SHA-256 Bearer 인증, `fork_id`/커밋 일치, 영역 경계를 검증하며 `one-way` 변경 시 위험 논의 스레드를 자동 생성합니다. 에이전트가 직접 `verified`나 `done`으로 바꿀 수 없습니다. |
| **서버마다 데몬·토큰을 수동 세팅** | 대시보드 내장 3-OS 설치 파일(`macOS launchd`, `Linux systemd --user`, `Windows 작업 스케줄러`)로 1회용 코드 자동 등록과 원클릭 등록 해지를 지원합니다. |

---

## 아키텍처 및 상태 파이프라인

<p align="center">
  <img src="./assets/readme/architecture.svg" width="100%" alt="peers-team 3계층 아키텍처 — macOS, Linux, Windows peers-reporter가 단일 Rust teamd 허브로 증거를 전송하고 peers-bridge 및 GitHub과 동기화">
</p>

### Rust 워크스페이스 구성 (`Cargo.toml` v0.2.10)

| 크레이트 | 경로 | 역할 |
|---|---|---|
| `teamd-core` | [`crates/teamd-core`](./crates/teamd-core) | 11개 테이블 SQLite WAL 스키마, 리스 워치독·상태 머신, 6단계 증거 검증, SHA-256 장치·등록 코드 인증, 7섹션 PR 레일 |
| `teamd` | [`crates/teamd`](./crates/teamd) | 순수 Rust HTTP/1.1 & SSE 서버, 내장 `web/team.html`, 이중 콘솔 인증(`PBKDF2` / `Cloudflare Access JWT`), 3-OS 설치 스크립트 생성, GitHub & `peers-bridge` 동기화 |
| `peers-reporter` | [`crates/peers-reporter`](./crates/peers-reporter) | 3-OS 네이티브 데몬(`macOS ARM64`, `Linux aarch64/x64`, `Windows x64`) — 읽기 전용 `dgate` SQLite & `.herdr/verify` 감시, 원자적 `FileOutbox` + 지수 백오프(`2s → 60s`) |
| `peers-relay` | [`crates/peers-relay`](./crates/peers-relay) | 무상태 블라인드 E2EE WebSocket 릴레이. 데이터베이스, 평문 페이로드 접근, 장기 테넌트 ID 없음 |

<p align="center">
  <img src="./assets/readme/lifecycle.svg" width="100%" alt="queued에서 done까지 리스 워치독과 6단계 증거 검증으로 보호되는 7단계 과제 상태 머신">
</p>

릴리즈 자산은 `macos-aarch64`, `linux-aarch64`, `linux-x86_64`, `windows-x86_64` 대상으로 `peers-team-<tag>-<target>.tar.gz`(Unix) 또는 `.zip`(Windows) 형식과 `SHA256SUMS.txt`로 게시됩니다. Linux 사전 빌드 바이너리(`linux-x86_64`, `linux-aarch64`)는 **GLIBC 2.34 이상**(예: Ubuntu 22.04+, Debian 12+, RHEL/AlmaLinux 9+)이 필요합니다.

---

## 빠른 시작 세부 절차

### 1. 허브 서버(`teamd`) 빌드 및 실행

```bash
cargo build --release --workspace
./target/release/teamd --host 127.0.0.1 --port 8787 --db teamd-demo.db --seed
```

브라우저에서 **`http://127.0.0.1:8787`** 을 열면 즉시 콘솔을 확인할 수 있습니다. `8788` 포트의 비파괴형 데모 놀이터는 [`./scripts/run-demo.sh`](./scripts/run-demo.sh)를 사용하세요.

### 2. 워커 장치 연결 (3-OS 자동 설치 · 등록 해지)

1. **`⑥ 팀원·장치`** 탭에서 **`+ 새 장치 연결 (설치 파일)`** 버튼을 클릭합니다.
2. 대화형 에이전트는 **`무설치 MCP 연결 (권장)`**, 상시 리포터는 **`설치형 리포터 (무인 상시·Outbox)`**을 선택합니다.
3. 설치 파일이라면 대상 OS(**macOS / Linux / Windows**)와 장치 이름을 입력합니다.
4. 내려받은 설치 파일 또는 1줄 명령을 대상 서버에서 실행하면:
   - `POST /api/devices/enroll` 로 1회용 코드를 교환해 장치 토큰을 자동 발급받고
   - OS별 백그라운드 서비스(`launchd` / `systemd --user` / Windows 작업 스케줄러)로 `peers-reporter`를 자동 등록·기동합니다.
5. 더 이상 쓰지 않는 장치는 우측 인스펙터의 **`장치 등록 해지`** 버튼과 OS별 제거 스크립트로 깔끔하게 해지할 수 있습니다.

### 3. 웹 콘솔 로그인 인증 설정 (루프백 밖에서는 권장)

**ID/비밀번호**(순수 Rust PBKDF2-HMAC-SHA256 10만 회, `HttpOnly` HMAC 세션 쿠키, 60초 5회 실패 시 `429` 차단) 또는 **Cloudflare Access JWT**(`Cf-Access-Jwt-Assertion` / `CF_Authorization`) 중 하나 또는 둘 다 활성화할 수 있습니다. 장치 보고용 API(`/evidence`, `/heartbeat`, `/api/devices/enroll`)는 기존 장치 토큰 인증을 유지합니다. 정확한 인증 모드는 `none`, `password`, `cloudflare`, `both`입니다.

```bash
# 대화형 인증 모드 전환: none | password | cloudflare | both
./scripts/set-auth.sh
```

<details>
<summary>CLI 옵션 및 <code>peers-reporter</code> 수동 실행 방법</summary>

#### `teamd` 주요 옵션 (`crates/teamd/src/main.rs`)

| 옵션 | 기본값 | 설명 |
|---|---|---|
| `--host <HOST>` | `127.0.0.1` | 바인드 주소 |
| `--port <PORT>` | `8787` | 수신 포트 |
| `--db <PATH>` | `teamd.db` | SQLite WAL 데이터베이스 경로 |
| `--seed` | 꺼짐 | 빈 DB일 때 데모 워크스페이스 시드 생성 |
| `--evidence-dir <DIR>` | `.teamd-evidence` | 증거 번들 저장 디렉터리 |
| `--watchdog-sec <SECS>` | `15` | 리스 만료 스윕 주기 (`0`이면 비활성) |
| `--web-dir <DIR>` | 내장 | 외부 `team.html` 오버라이드 경로 |
| `--relay-url` / `--relay-key-file` | 환경변수 | `TEAMD_RELAY_URL`, `TEAMD_RELAY_KEY_FILE` |
| `--github-token` / `--broker-url` / `--broker-token` | 환경변수 | `GITHUB_TOKEN`, `PEERS_BROKER_URL`, `PEERS_BROKER_TOKEN` |
| `--github-sync-sec <SECS>` | `300` | GitHub 토큰이 있으면 이 주기로 브랜치·PR을 동기화하고, PR이 머지된 검증 완료 할일을 닫음 (`0`이면 비활성, `TEAMD_GITHUB_SYNC_SEC`) |
| `--require-cross-device` | 꺼짐 | 담당 장치가 아닌 다른 장치가 낸 증거만 인정 (`TEAMD_REQUIRE_CROSS_DEVICE`) |
| `--auth-mode` | `none` | `none`, `password`, `cloudflare`, `both` |
| `--hash-password-stdin` | — | `TEAMD_ADMIN_PASSWORD_HASH` 용 PBKDF2-HMAC-SHA256 해시 출력 |

#### `peers-reporter` 수동 실행 (`crates/peers-reporter/src/main.rs`)

```bash
# 셸 히스토리에 남기지 않고 토큰 파일(권한 0600) 생성:
mkdir -p ~/.config/peers-team && chmod 700 ~/.config/peers-team
(umask 077 && trap 'stty echo' EXIT && printf 'Token: ' >&2 && stty -echo && IFS= read -r tok && printf '\n' >&2 && printf '%s' "$tok" > ~/.config/peers-team/device.token)

./target/release/peers-reporter \
  --teamd-url http://127.0.0.1:8787 \
  --peer-id mac-coder \
  --token-file ~/.config/peers-team/device.token \
  --dgate-db /path/to/.dgate/dgate.db \
  --verify-dir /path/to/.herdr/verify
```

토큰이 프로세스 인자(argv)에 노출되지 않도록 `--token` 대신 `--token-file <PATH>`(`0600` 권한 파일 권장) 또는 `PEERS_DEVICE_TOKEN` 환경변수(검사 순서: `PEERS_TEAM_TOKEN` → `PEERS_DEVICE_TOKEN` → `TEAMD_DEVICE_TOKEN`)를 사용하세요(`--token`은 하위 호환으로 유지되며 stderr 경고를 출력합니다). 선택 옵션 `--verify-dir <DIR>`은 `.herdr/verify` 산출물을 스캔하고, `--task-map <PATH>`는 `fork_id → task_id` JSON 매핑 파일을 지정합니다.

블라인드 E2EE 릴레이 모드에서는 `--relay-url`, `--relay-host-id`, `--relay-host-pub`를 사용합니다. 이 릴레이 고정 변수들을 [`scripts/run-reporter.sh`](./scripts/run-reporter.sh)가 리포터 로컬 `--peer-id`로 매핑하는 `PEERS_HOST_ID`와 혼동하지 마세요.

</details>

---

## 7-탭 콘솔 구성

| 탭 | 화면 | 핵심 기능 |
|---|---|---|
| `0` | **포트폴리오** (`portfolio`) | 멀티 저장소 헬스 카드, 진척률 링, 활성·차단·PR·드리프트 KPI, 글로벌 프로젝트 전환 |
| `①` | **목표·WBS** (`wbs`) | WBS 간트 ↔ 캘린더 전환, 바 드래그·리사이즈, 의존성 화살표, 마일스톤 목표 전파 |
| `②` | **할일 보드** (`tasks`) | `LIVE` 스트립, 영역×장치 스윔레인, 4컬럼 칸반, 밀집 표 보기 |
| `③` | **영역·브랜치** (`areas`) | `scope_globs` 소유권 맵, `main ← area/* ← task/*` 브랜치 그래프, 권한 보드 |
| `④` | **PR·배포** (`inflight`) | 7섹션 PR 레일, `NOW` 기준선, `Need you` 바, 6단계 `Path to production` |
| `⑤` | **결정·논의** (`threads`) | 채널형 회의실, 접기형 작업 증빙, 인라인 ADR 승인 카드, 4-레인 & 2×2 사분면 뷰 |
| `⑥` | **팀원·장치** (`devices`) | 멀티 호스트 `peers-bridge` SVG 토폴로지, 전달률 바, 송수신 피드, 3-OS 설치·해지 |

---

## 검증 및 테스트

```bash
# Rust 워크스페이스 테스트
cargo test --workspace

# Python 레퍼런스 오라클 테스트
python3 -m unittest discover -s tests

# 온보딩 변경용 문서/보안 격리 게이트
./scripts/onboarding_gate.sh --baseline origin/main --skip-chrome
```

### 상세 문서

- [docs/quickstart.md](./docs/quickstart.md) — 기대 출력 체크포인트가 있는 첫 실행 완주 매뉴얼
- [docs/mcp-guide.md](./docs/mcp-guide.md) — MCP 클라이언트 쿡북, 21도구 레퍼런스, 보안, 릴레이 설정
- [docs/onboarding.md](./docs/onboarding.md) — 역할별 도입 플레이북과 `.peers-team/areas.json` 작성 가이드
- [docs/deploy.md](./docs/deploy.md) — 운영 배포, 이전, 업그레이드, 롤백
- [docs/troubleshooting.md](./docs/troubleshooting.md) — 증상 우선 진단 백과사전
- [TODO.md](./TODO.md) — 로드맵 및 완료 마일스톤 (`P0`–`P3`, Rust `R1`–`R5`, UI v4)
- [docs/design.md](./docs/design.md) — 핵심 아키텍처 및 SQLite WAL 스키마
- [docs/design-handoff.md](./docs/design-handoff.md) — UI 레이아웃 규약 및 실시간 HTTP/SSE API 명세
- [docs/ci-blueprint.md](./docs/ci-blueprint.md) — 대상 저장소 CI (`ci-full` + `teamd-area-check`) 및 브랜치 규칙
- [docs/relay-architecture.md](./docs/relay-architecture.md) — 블라인드 E2EE 릴레이 아키텍처와 전송 규약

---

## 문서 허브

[퀵스타트](./docs/quickstart.md) · [MCP 가이드](./docs/mcp-guide.md) · [온보딩](./docs/onboarding.md) · [배포](./docs/deploy.md) · [트러블슈팅](./docs/troubleshooting.md) · [English README](./README.md)

---

## 라이선스 및 기여 (CLA)

`peers-team`은 **InsightFlo**가 제공하는 **듀얼 라이선스(Dual Licensing)**를 따릅니다 (`Copyright 2026 InsightFlo`).

- **오픈소스**: **[GNU Affero General Public License v3.0](./LICENSE)** (`AGPL-3.0-only`, <https://www.gnu.org/licenses/agpl-3.0.html>) — AGPL-3.0 조건 준수 시 상업적 사용을 포함해 자유롭게 사용·수정·셀프 호스팅할 수 있습니다(수정본을 네트워크 서비스로 제공하는 경우 이용자에게 전체 대응 소스를 공개해야 합니다).
- **상용 라이선스 (별도)**: AGPL-3.0 소스 공개 의무 없이 사내 비공개 통합·상용 SaaS·OEM 재배포가 필요한 경우 별도 상용 라이선스를 제공합니다. 자세한 내용은 **[LICENSE-COMMERCIAL.md](./LICENSE-COMMERCIAL.md)**를 참고하거나 **[inflo@insightflo.si](mailto:inflo@insightflo.si)**로 문의하세요.
- **기여 및 CLA**: 외부 Pull Request 기여 시 **[기여자 라이선스 동의서 (`CLA.md`, v1.0)](./CLA.md)**에 PR 댓글로 직접 서명해야 합니다. 기여 절차 및 보안 비공개 제보(`inflo@insightflo.si`)는 **[CONTRIBUTING.md](./CONTRIBUTING.md)**를 참고하세요.
