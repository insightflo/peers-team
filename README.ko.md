<p align="center">
  <a href="./README.md">English</a> &nbsp;·&nbsp; <b>한국어</b>
</p>

<p align="center">
  <img src="./assets/readme/hero-ko.png" width="100%" alt="peers-team — macOS, Linux, Windows AI 코더와 검증기를 단일 Rust 바이너리 콘솔 하나로 통제하는 분산 AI 개발팀 컨트롤 타워">
</p>

<p align="center">
  <code>Rust v0.2.0</code> &nbsp;·&nbsp;
  <code>단일 바이너리 + SQLite WAL + 실시간 SSE</code> &nbsp;·&nbsp;
  <code>macOS · Linux · Windows</code> &nbsp;·&nbsp;
  <code>Rust 75 + Oracle 72 테스트</code> &nbsp;·&nbsp;
  <a href="./LICENSE"><code>PolyForm-Noncommercial-1.0.0</code></a>
</p>

`peers-team`은 [`peers-bridge`](https://github.com/insightflo/peers-bridge), `dgate`, GitHub Actions 위에서 여러 장치의 AI 코더·검증기를 함께 지휘하는 **단일 바이너리 Rust 컨트롤 타워**입니다. 흩어진 에이전트 터미널을 WBS 간트 일정, 6단계 암호화 증거 검증, 브랜치 영역 격리, PR 배포 레일, 인간 승인(ADR) 게이트가 통합된 하나의 콘솔로 묶어 줍니다.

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
| **검증 없는 "완료" 보고** | `POST /evidence`가 SHA-256 Bearer 인증, `fork_id`/커밋 일치, 영역 경계를 검증하며 `one-way` 변경 시 위험 논의 스레드를 자동 생성합니다. |
| **서버마다 데몬·토큰을 수동 세팅** | 대시보드 내장 3-OS 설치 파일(`macOS launchd`, `Linux systemd --user`, `Windows 작업 스케줄러`)로 1회용 코드 자동 등록과 원클릭 등록 해지를 지원합니다. |

---

## 아키텍처 및 상태 파이프라인

<p align="center">
  <img src="./assets/readme/architecture.svg" width="100%" alt="peers-team 3계층 아키텍처 — macOS, Linux, Windows peers-reporter가 단일 Rust teamd 허브로 증거를 전송하고 peers-bridge 및 GitHub과 동기화">
</p>

### Rust 워크스페이스 구성 (`Cargo.toml` v0.2.0)

| 크레이트 | 경로 | 역할 |
|---|---|---|
| `teamd-core` | [`crates/teamd-core`](./crates/teamd-core) | 11개 테이블 SQLite WAL 스키마, 리스 워치독·상태 머신, 6단계 증거 검증, SHA-256 장치·등록 코드 인증, 7섹션 PR 레일 |
| `teamd` | [`crates/teamd`](./crates/teamd) | 순수 Rust HTTP/1.1 & SSE 서버, 내장 `web/team.html`, 이중 콘솔 인증(`PBKDF2` / `Cloudflare Access JWT`), 3-OS 설치 스크립트 생성, GitHub & `peers-bridge` 동기화 |
| `peers-reporter` | [`crates/peers-reporter`](./crates/peers-reporter) | 3-OS 네이티브 데몬(`macOS ARM64`, `Linux aarch64/x64`, `Windows x64`) — 읽기 전용 `dgate` SQLite & `.herdr/verify` 감시, 원자적 `FileOutbox` + 지수 백오프(`2s → 60s`) |

<p align="center">
  <img src="./assets/readme/lifecycle.svg" width="100%" alt="queued에서 done까지 리스 워치독과 6단계 증거 검증으로 보호되는 7단계 과제 상태 머신">
</p>

---

## 빠른 시작

### 1. 허브 서버(`teamd`) 빌드 및 실행

```bash
cargo build --release --workspace
./target/release/teamd --host 127.0.0.1 --port 8787 --db teamd-demo.db --seed
```

브라우저에서 **`http://127.0.0.1:8787`** 을 열면 즉시 콘솔을 확인할 수 있습니다.

### 2. 워커 장치 연결 (3-OS 자동 설치 · 등록 해지)

1. **`⑥ 팀원·장치`** 탭에서 **`+ 새 장치 연결 (설치 파일)`** 버튼을 클릭합니다.
2. 대상 OS(**macOS / Linux / Windows**)와 장치 이름을 입력합니다.
3. 내려받은 설치 파일 또는 1줄 명령을 대상 서버에서 실행하면:
   - `POST /api/devices/enroll` 로 1회용 코드를 교환해 장치 토큰을 자동 발급받고
   - OS별 백그라운드 서비스(`launchd` / `systemd --user` / Windows 작업 스케줄러)로 `peers-reporter`를 자동 등록·기동합니다.
4. 더 이상 쓰지 않는 장치는 우측 인스펙터의 **`장치 등록 해지`** 버튼과 OS별 제거 스크립트로 깔끔하게 해지할 수 있습니다.

### 3. 웹 콘솔 로그인 인증 설정 (선택)

**ID/비밀번호**(순수 Rust PBKDF2-HMAC-SHA256 10만 회, `HttpOnly` HMAC 세션 쿠키, 60초 5회 실패 시 `429` 차단) 또는 **Cloudflare Access JWT**(`Cf-Access-Jwt-Assertion` / `CF_Authorization`) 중 하나 또는 둘 다 활성화할 수 있습니다. 장치 보고용 API(`/evidence`, `/heartbeat`, `/api/devices/enroll`)는 기존 장치 토큰 인증을 유지합니다.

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
| `--github-token` / `--broker-url` / `--broker-token` | 환경변수 | `GITHUB_TOKEN`, `PEERS_BROKER_URL`, `PEERS_BROKER_TOKEN` |
| `--hash-password-stdin` | — | `TEAMD_AUTH_PASSWORD_HASH` 용 PBKDF2-HMAC-SHA256 해시 출력 |

#### `peers-reporter` 수동 실행 (`crates/peers-reporter/src/main.rs`)

```bash
./target/release/peers-reporter \
  --teamd-url http://127.0.0.1:8787 \
  --peer-id mac-coder \
  --token <DEVICE_TOKEN> \
  --dgate-db /path/to/.dgate/dgate.db \
  --verify-dir /path/to/.herdr/verify
```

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
# Rust 워크스페이스 테스트 (총 75건: teamd-core 39, teamd 27, peers-reporter 9)
cargo test --workspace

# Python 레퍼런스 오라클 테스트 (총 72건)
python3 -m unittest discover -s tests
```

### 상세 문서

- [TODO.md](./TODO.md) — 로드맵 및 완료 마일스톤 (`P0`–`P3`, Rust `R1`–`R5`, UI v4)
- [docs/design.md](./docs/design.md) — 핵심 아키텍처 및 SQLite WAL 스키마
- [docs/design-handoff.md](./docs/design-handoff.md) — UI 레이아웃 규약 및 실시간 HTTP/SSE API 명세
- [docs/ci-blueprint.md](./docs/ci-blueprint.md) — 대상 저장소 CI (`ci-full` + `teamd-area-check`) 및 브랜치 규칙

---

## 라이선스

본 프로젝트는 **[PolyForm Noncommercial License 1.0.0](./LICENSE)** (`PolyForm-Noncommercial-1.0.0`, <https://polyformproject.org/licenses/noncommercial/1.0.0>) 라이선스를 따릅니다.
