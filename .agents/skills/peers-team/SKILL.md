---
name: peers-team
description: >-
  Automatically connect to, track, split, dispatch, and report multi-device AI coding work on the live peers-team
  control tower (:8787) through zero-install MCP or the `pt` CLI so the human never has to enter tasks manually
  in the browser UI. Use whenever the user asks to connect Claude/Codex/Cursor/Windsurf/Antigravity/Gemini to
  peers-team, split work across Mac/A1/Windows, track tasks or milestones, broadcast goals, open an approval/ADR
  decision card, submit verification evidence, or check team/PR/device status.
---

# peers-team — 에이전트 자동 관제 연동 스킬

사용자가 브라우저 대시보드(`http://127.0.0.1:8787`)에 일일이 수동 입력하지 않도록, 에이전트가 채팅 지시를 받으면 **무설치 MCP** 또는 **`pt` CLI**로 연결 상태·마일스톤·할일·진행 상태·검증 증거·결정 안건을 자동 기록·전파합니다.

## 1. 연결 방식 선택

| 상황 | 사용할 방식 | 이유 |
|---|---|---|
| 대화형 AI 에이전트를 지금 바로 연결 | **무설치 MCP (`POST /mcp`)** | 데몬·서비스·인바운드 포트 없이 8종 도구 사용 |
| 셸에서 사람/에이전트가 빠르게 상태 기록 | **`pt` CLI** | 마일스톤·과제·상태 전이·ADR 카드 등록에 최적 |
| 무인 상시 워커·오프라인 재전송·자동 증거 감시 | **설치형 `peers-reporter`** | 로그인/부팅 시 상주, atomic outbox, `dgate`/`.herdr/verify` 감시 |

가벼운 1회성 질문에는 등록하지 않습니다. 2개 이상 단계의 구현, 멀티머신 병렬 분배, PR/배포 추적, 승인 필요 작업에만 사용합니다.

## 2. 무설치 MCP 온보딩 (최우선 경로)

### 2.1 토큰 발급

사람이 콘솔을 조작할 수 있으면 **⑥ 팀원·장치 → + 새 장치 연결 → 무설치 MCP 연결 (권장) → 무설치 MCP 키 발급 & 1줄 설정 생성**을 사용합니다. 발급 결과에는 endpoint, 클라이언트 스니펫, curl probe, 지문, `도구 8종 활성`이 표시됩니다.

로컬 무인증 데모나 이미 인증된 자동화에서는 API로 발급할 수 있습니다.

```bash
curl -fsS -X POST "<TEAM_URL>/api/devices/mcp-token" \
  -H 'Content-Type: application/json' \
  -d '{"display_name":"<agent-name>","teamd_url":"<TEAM_URL>"}'
```

응답의 `token`은 발급/회전 시 한 번만 평문으로 보입니다. DB에는 SHA-256 해시만 저장되므로 분실하면 찾지 말고 회전합니다.

### 2.2 클라이언트 설정 스니펫

Claude Code:

```bash
claude mcp add --transport http peers-team "<TEAM_URL>/mcp" --header "Authorization: Bearer <DEVICE_TOKEN>"
```

Codex CLI (`~/.codex/config.toml` 또는 신뢰된 프로젝트의 `.codex/config.toml`):

```toml
[mcp_servers.peers-team]
url = "<TEAM_URL>/mcp"
http_headers = { Authorization = "Bearer <DEVICE_TOKEN>" }
```

범용 JSON 계열(Cursor 등). 클라이언트별 키가 다를 수 있으므로 상세는 `docs/mcp-guide.md`를 확인합니다.

```json
{
  "mcpServers": {
    "peers-team": {
      "url": "<TEAM_URL>/mcp",
      "headers": {
        "Authorization": "Bearer <DEVICE_TOKEN>"
      }
    }
  }
}
```

Windsurf/Antigravity는 보통 `serverUrl`, Gemini CLI는 `httpUrl`을 사용합니다. 같은 JSON을 모든 클라이언트에 그대로 붙여 넣지 말고 클라이언트 키를 확인합니다.

### 2.3 연결 검증

```bash
curl -fsS -X POST "<TEAM_URL>/mcp" \
  -H 'Content-Type: application/json' \
  -H "Authorization: Bearer <DEVICE_TOKEN>" \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"probe","version":"1.0"}}}'
```

성공 기준: HTTP 200 + JSON-RPC `result` + `serverInfo.name="peers-team"`입니다. HTML 로그인 페이지가 오면 MCP 서버가 아니라 프록시/Cloudflare Access가 응답한 것입니다.

### 2.4 8종 MCP 도구

`team_overview`, `list_tasks`, `next_task`, `claim_task`, `heartbeat`, `submit_evidence`, `open_decision`, `check_decisions`

권장 자율 루프:

```text
team_overview/next_task
→ claim_task(status="running")
→ heartbeat(작업 중)
→ 모호성·범위 외 파일·one-way door면 open_decision
→ 독립 검증자가 submit_evidence
→ check_decisions 후 다음 행동
```

`submit_evidence`는 자기 자신의 “완료 선언”이 아니라 독립 검증 결과입니다. `pass`에는 비어 있지 않은 `checked_commands`와 `artifacts`가 필요하고, `producer_model`은 구현 모델 계열과 달라야 하며, `merge_danger.door`/`blast_radius`와 안정적인 `idempotency_key`를 포함해야 합니다.

## 3. `scripts/peers-doctor.sh` 트리거

설치기 트랙의 진단 스크립트가 존재하는 환경에서는 다음 상황에 먼저 실행합니다.

```bash
scripts/peers-doctor.sh --json --url "<TEAM_URL>"
```

트리거:

- `/health` 또는 `/mcp` 연결 실패
- 401/403/404 판별이 필요할 때
- 장치 서비스는 뜨지만 콘솔에 나타나지 않을 때
- 릴레이 `/healthz`, 토큰 파일 권한, outbox 적체, `areas.json` 검증이 필요할 때

이 파일은 병행 설치기 트랙 산출물이므로 현재 체크아웃에 없으면 링크/실행을 가정하지 말고 `docs/troubleshooting.md`의 수동 진단 레시피를 사용합니다.

## 4. 첫 실행 트러블슈팅 요약

| 증상 | 우선 확인 |
|---|---|
| HTML이 반환됨 | `/mcp`가 아니라 프록시 로그인/오류 페이지일 가능성. Access bypass와 path를 확인 |
| `401 Invalid or revoked` | 토큰 회전/폐기/공백 복사 여부 확인 후 재발급 |
| `404` | `<TEAM_URL>/mcp` 정확한지 확인. `/api/mcp`가 아님 |
| `-32602` | `tools/call`의 `params.name`, object 형태 `params.arguments`, 필수 `task_id` 확인 |
| `next_task`가 비어 있음 | 큐 비어 있음, dependency 미해결, 다른 워커 리스 보유 가능성 확인 |
| Windows quoting 실패 | PowerShell에서는 큰따옴표와 백틱 줄 continuation 사용. CMD/bash quoting과 혼용 금지 |

## 5. 빠른 명령 치트시트 (`pt`)

`pt`는 저장소의 `scripts/pt`입니다. `PATH`에 복사/링크해 `pt`로 쓸 수 있습니다.

환경변수:

- `TEAMD_URL` — 기본 `http://127.0.0.1:8787`
- `TEAMD_PROJECT` — 생략 시 현재 git 저장소/첫 active 프로젝트에서 추론
- `TEAMD_ACTOR` — 기본 `agent`
- `TEAMD_USER`, `TEAMD_PASSWORD` — password/both 인증 콘솔용 선택 자격

전역 옵션은 서브커맨드 앞에 둡니다: `pt --url "<TEAM_URL>" --json status`.

```bash
# 1) 현재 상태 1줄 브리핑 (프로젝트·마일스톤·할일·기기·인박스)
pt status
pt projects                   # 등록 프로젝트 확인
pt areas                      # 영역 승인/브랜치/owner 확인
pt devices                    # 온라인 장치 확인
pt members                    # 배정 가능한 member 확인
pt inbox                      # 사람 결단 대기 항목 확인

# 2) 마일스톤 생성/수정/전파
pt milestone add "v0.3 자동화" --goal "완료 기준" --days 7 --broadcast
pt milestone update <M_ID> --status at_risk
pt milestone broadcast <M_ID>

# 3) 할일 등록/배정/전이
pt task add "작업 제목" --area server --priority P1 --days 3
pt task add "원격 작업" --area reporter --assignee a1 --dispatch
pt task assign <TASK_ID> mac --dispatch
pt task move <TASK_ID> running --actor agent

# 4) 빠른 상태 전이
pt start <TASK_ID>            # running
pt verify <TASK_ID>           # verifying
pt done <TASK_ID>             # done
pt block <TASK_ID> --reason "차단 사유"   # blocked (+ 사유가 있으면 Need-you 카드)

# 5) 사람 승인·ADR 결단 요청 (⑤ 결정·논의에 카드 생성)
pt ask "인증 방식 확정 (ID/PW vs CF Access)" --area server --kind decision --severity warn --body "선택 배경..."
pt reply <THREAD_ID> "검토 의견"
pt resolve <THREAD_ID> "확정 결론" --followup "후속 할일" --area server

# 6) GitHub PR/브랜치 + peers-bridge 피어 즉시 동기화
pt sync

# 7) 콘솔 URL 확인
pt url
```

## 6. 표준 에이전트 워크플로우

1. **착수 시**: `pt status` 또는 MCP `team_overview`/`next_task`로 현재 프로젝트·마일스톤·영역·열린 인박스를 확인합니다.
2. **새 작업 등록 시**: `pt task add`로 등록하고, 즉시 시작하면 `pt start <TASK_ID>` 또는 MCP `claim_task`로 `running` 전환합니다.
3. **멀티머신 분배 시**: 영역별(`--area`)로 작업을 나누고 `pt task add ... --assignee <host> --dispatch`로 배정합니다. 목표가 크면 `pt milestone broadcast <M_ID>`로 전파합니다.
4. **되돌리기 어려운 결정(one-way)·충돌·차단 시**: 임의로 밀어붙이지 말고 `pt ask`/`pt block --reason` 또는 MCP `open_decision`으로 승인 카드를 띄운 뒤 사용자에게 안내합니다.
5. **완료 시**: 독립 검증 증거가 있는 경우에만 완료 흐름으로 진행합니다. MCP 환경에서는 `submit_evidence`, CLI 운영 환경에서는 검증 결과를 확인한 뒤 `pt done <TASK_ID>`와 `pt sync`를 사용합니다.
6. **보고 시**: 내부 ID만 나열하지 말고, 어떤 작업이 `queued/running/verifying/blocked/done`인지와 사람이 눌러야 할 결정 카드가 있는지 함께 설명합니다.

## 7. 안전 경계

- 사람이 웹에 타이핑하게 만들지 않습니다. 채팅 지시는 에이전트가 `pt`/MCP로 기록합니다.
- 웹 대시보드는 관제·승인용입니다. 사용자는 진행률·PR·`⑤ 결정·논의` 승인 버튼만 사용하면 됩니다.
- 장치 토큰, enrollment code, 세션 쿠키를 로그·이슈·채팅에 남기지 않습니다.
- production 배포, DB/마이그레이션, 삭제, 결제/환불, 보안 정책 변경, 영역 밖 파일 수정은 반드시 사람 승인 카드로 에스컬레이션합니다.
- `docs/mcp-guide.md`, `docs/quickstart.md`, `docs/onboarding.md`, `docs/troubleshooting.md`가 존재하는 체크아웃에서는 상세 절차를 해당 문서와 먼저 대조합니다.
