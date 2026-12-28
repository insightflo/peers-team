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
| 대화형 AI 에이전트를 지금 바로 연결 | **무설치 MCP (`POST /mcp`)** | 데몬·서비스·인바운드 포트 없이 20종 MCP 도구 사용 |
| 셸에서 사람/에이전트가 빠르게 상태 기록 | **`pt` CLI** | 마일스톤·과제·상태 전이·작업 이력·로스터·ADR 카드 등록에 최적 |
| 무인 상시 워커·오프라인 재전송·자동 증거 감시 | **설치형 `peers-reporter`** | 로그인/부팅 시 상주, atomic outbox, `dgate`/`.herdr/verify` 감시 |

가벼운 1회성 질문에는 등록하지 않습니다. 2개 이상 단계의 구현, 멀티머신 병렬 분배, PR/배포 추적, 승인 필요 작업에만 사용합니다.

## 2. 무설치 MCP 온보딩 (최우선 경로)

### 2.1 토큰 발급

사람이 콘솔을 조작할 수 있으면 **⑥ 팀원·장치 → + 새 장치 연결 → 무설치 MCP 연결 (권장) → 무설치 MCP 키 발급 & 1줄 설정 생성**을 사용합니다. 발급 결과에는 endpoint, 클라이언트 스니펫, curl probe, 지문, `도구 20종 활성`이 표시됩니다.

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

### 2.4 20종 MCP 도구 (+ `compact_tools=1` 메타 도구 2종)

기본 `tools/list`는 다음 20종을 노출합니다. 역할별로 묶으면 아래와 같습니다.

| 역할 | 도구 | 핵심 용도 |
|---|---|---|
| 컨텍스트·착수 | `team_overview` | 현재 프로젝트·마일스톤·할일 KPI·대기 결단 요약 조회 |
| 컨텍스트·착수 | `list_tasks` | 프로젝트·마일스톤·영역·상태별 할일 목록(설명·설계·체크리스트 포함) 조회 |
| 컨텍스트·착수 | `next_task` | 바로 착수 가능한 할일·다른 에이전트의 검증을 기다리는 할일(`tasks_to_check`)·열린 인박스·최근 확정 ADR 조회 |
| 실행 상태 | `claim_task` | 할일 수임 및 상태 전이(`running`/`verifying`/`blocked`). `verified`와 `done`은 에이전트가 직접 바꿀 수 없음(7.7) |
| WBS 상세 | `create_task` | WBS 상세 설명·설계·이슈·완료 기준 체크리스트를 포함한 새 할일 생성 |
| WBS 상세 | `update_task` | 할일 상세 설명·설계/이슈 링크·완료 기준 체크리스트 수정 및 완료 체크 |
| 작업 타임라인 | `log_task_entry` | 할일 통합 타임라인에 작업 이력(`worklog`)·코멘트·차단 사유(`blocker`)·결정 메모(`decision`) 기록 |
| 작업 타임라인 | `get_task_timeline` | 할일의 작업 이력·상태 변경 감사 로그·검증 증빙 통합 타임라인 조회 |
| 영역·브랜치 | `list_area_commits` | 영역·브랜치별 최근 커밋 이력·PR 변경 파일·개별 CI 체크 조회 |
| 영역·브랜치 | `update_area` | 영역 역할 설명(`description`)·범위·owner 갱신 |
| 팀원·장치 | `list_project_members` | 현재 프로젝트의 참여자·담당 영역·역할 로스터 조회 |
| 팀원·장치 | `assign_project_member` | 프로젝트 참여자 역할·담당 영역·메모 배정(또는 `remove: true`로 해제) |
| 실행 상태 | `heartbeat` | 에이전트·장치 온라인 생존 신호 및 활성 작업 리스 갱신 |
| 검증 | `submit_evidence` | 독립 검증 6단계 증빙(`checked_commands`, `artifacts`, `merge_danger`) 제출 |
| 사람 결단 | `open_decision` | 사람 승인이 필요한 결정·위험·차단(ADR) 카드 개설 |
| 사람 결단 | `update_decision` | 결정 카드의 질문·맥락·선택지·승인/거절 효과·외부 대기 상태 갱신 |
| 사람 결단 | `check_decisions` | 열린 인박스·스레드 결정·질문 카드 답변 상태 확인 |
| 사람 결단 | `ask_user_question` | 사람에게 구조화된 선택지/질문 카드 전송 및 답변 대기 |
| 게이트웨이 | `gateway_list_connections` | 중앙 MCP 게이트웨이 업스트림 연결 및 3계층 ACL 요약 조회 |
| 게이트웨이 | `gateway_call_tool` | 3계층 ACL 검증 후 중앙 게이트웨이 경유 업스트림 MCP 도구 호출 |

`compact_tools=1`을 `/mcp` 쿼리(`<TEAM_URL>/mcp?compact_tools=1`) 또는 `X-MCP-Compact-Tools: 1` 헤더로 켜면 컨텍스트가 좁은 클라이언트용 메타 도구 2종만 노출합니다.

- `team_search_tools` — 키워드로 20종 도구와 입력 스키마를 검색합니다.
- `team_call_tool` — 검색한 실제 도구 이름과 JSON 인자를 전달해 간접 호출합니다. 메타 도구의 재귀 호출은 금지됩니다.

권장 자율 루프:

```text
team_overview/next_task/list_project_members
→ 필요하면 assign_project_member로 프로젝트 역할·담당 영역 등록
→ create_task/update_task로 설명·설계·이슈·완료 기준 보강
→ claim_task(status="running")
→ heartbeat(작업 중) + log_task_entry(진척·차단·결정)
→ get_task_timeline/list_area_commits로 맥락 재확인
→ 모호성·범위 외 파일·one-way door면 open_decision 또는 ask_user_question
→ 작업이 끝나면 worklog에 확인할 내용과 내 모델을 남기고 claim_task(status="verifying")
→ 다른 모델의 다른 에이전트가 확인하고 submit_evidence
→ check_decisions 후 다음 행동
```

`submit_evidence`는 자기 자신의 “완료 선언”이 아니라 독립 검증 결과입니다. 자기가 수임한 할일을 스스로 `pass`로 제출하면 서버가 거절합니다. `pass`에는 비어 있지 않은 `checked_commands`와 `artifacts`가 필요하고, `producer_model`은 구현 모델 계열과 달라야 하며, `merge_danger.door`/`blast_radius`와 안정적인 `idempotency_key`를 포함해야 합니다.

### 2.5 사람이 10초 안에 이해하는 등록 규약 (6대 메뉴 작성 규칙)

대시보드는 사람이 읽는 관제 화면입니다. 에이전트가 기계적 ID만 던지면 사람이 다시 파헤쳐야 하므로, 메뉴별로 아래 규칙을 지킵니다.

- **① 포트폴리오·마일스톤**: 완료된 프로젝트/마일스톤은 상태를 즉시 `done`/`archived`로 갱신하고, `goal_criteria`를 사람이 읽는 1줄로 기재합니다.
- **② 목표·WBS / ③ 할일 보드**: 제목은 60자 이내 동사형으로 유지합니다(진행 로그를 제목에 덧쓰지 않습니다). `description`, `acceptance_criteria`, 같은 프로젝트의 `milestone_id`를 반드시 채우고, 진행 경과·차단·결정 사유는 `log_task_entry` / `pt task log`로 기록합니다. `create_task`/`update_task`가 품질 미달이면 응답에 `data_quality_warnings`가 붙으니 무시하지 말고 보강합니다.
- **④ 영역·브랜치**: 영역 생성·갱신 시 `update_area` / `pt area update`로 사람이 이해하는 `description`(역할 1줄)을 기재합니다.
- **⑤ 결정·논의 (핵심)**:
  - 대표님 판단이 필요한 안건만 `waiting_on="human"`으로 열고, 반드시 `decision_question`(핵심 질문 1줄) + `context_summary`(현재 상황) + `options[]`(선택지·추천안) 또는 `approve_effect`/`reject_effect`를 채웁니다.
  - 외부 API 키 승인·타인 답장 등 외부 응답 대기는 절대 `waiting_on="human"`으로 방치하지 말고 반드시 `waiting_on="external"` + `waiting_reason`으로 등록하거나 `update_decision` / `pt decide update`로 전환합니다(대표 결단 대기함 오염 차단).
- **⑥ 팀원·장치**: 프로젝트 착수 시 `assign_project_member` / `pt roster add`로 참여 에이전트 역할과 담당 영역을 등록합니다.

## 3. 개편된 대시보드(UXI) 에이전트 자동 기록 규약

개편된 6개 탭이 사람에게 “지금 무엇을 봐야 하는지”를 정확히 보여주도록, 에이전트는 아래 규약대로 구조화된 데이터를 남깁니다.

- **① WBS / ② 할일 보드**: 할일 등록·갱신 시 `description`, `spec_path`/`spec_url`, `issue_url`/`issue_number`, `acceptance_criteria`를 함께 입력합니다. 진척·차단·결정은 `log_task_entry` 또는 `pt task log --kind worklog|blocker|decision`으로 기록하고, 완료 조건 충족 시 `update_task` 또는 `pt task update --check`로 체크합니다.
- **③ 영역·브랜치**: 브랜치 커밋·PR·CI 현황은 `list_area_commits` 또는 `pt areas --commits`로 조회합니다. 영역 밖 파일이 필요하면 임의로 넘어가지 말고 결정 카드를 엽니다.
- **④ PR·배포** (구 `진행중`): `확인 필요·실패` PR이 최상단에 노출되며 `승인 필수`/`자동 가능` 기준으로 관리됩니다. PR 요약·변경 파일·CI 상태가 바뀌면 추측 대신 최신 커밋/체크를 다시 조회합니다.
- **⑤ 결정·논의**: 집중 보기(TL;DR) 기본 ON입니다. `open_decision`과 `ask_user_question`의 제목·본문은 핵심 결단 1~2줄 중심으로 간결하게 작성하고, 선택지·권장안·되돌릴 수 있는지 여부를 먼저 보여줍니다.
- **⑥ 팀원·장치**: 프로젝트별 참여자 로스터가 분리됩니다. 프로젝트 투입 시 `assign_project_member` 또는 `pt roster add`로 역할·담당 영역을 등록하고, 현재 로스터는 `list_project_members` 또는 `pt roster list`로 확인합니다.

## 4. `scripts/peers-doctor.sh` 트리거

다음 상황에서는 저장소의 `scripts/peers-doctor.sh`를 먼저 실행해 진단합니다.

```bash
scripts/peers-doctor.sh --json --url "<TEAM_URL>"
```

트리거:

- `/health` 또는 `/mcp` 연결 실패
- 401/403/404 판별이 필요할 때
- 장치 서비스는 뜨지만 콘솔에 나타나지 않을 때
- 릴레이 `/healthz`, 토큰 파일 권한, outbox 적체, `areas.json` 검증이 필요할 때

진단 결과를 확인한 뒤 추가 조치가 필요하면 `docs/troubleshooting.md`의 증상별 수동 진단 레시피를 이어서 적용합니다.

## 5. 첫 실행 트러블슈팅 요약

| 증상 | 우선 확인 |
|---|---|
| HTML이 반환됨 | `/mcp`가 아니라 프록시 로그인/오류 페이지일 가능성. Access bypass와 path를 확인 |
| `401 Invalid or revoked` | 토큰 회전/폐기/공백 복사 여부 확인 후 재발급 |
| `404` | `<TEAM_URL>/mcp` 정확한지 확인. `/api/mcp`가 아님 |
| `-32602` | `tools/call`의 `params.name`, object 형태 `params.arguments`, 필수 `task_id` 확인 |
| `next_task`가 비어 있음 | 큐 비어 있음, dependency 미해결, 다른 워커 리스 보유 가능성 확인 |
| Windows quoting 실패 | PowerShell에서는 큰따옴표와 백틱 줄 continuation 사용. CMD/bash quoting과 혼용 금지 |

## 6. 빠른 명령 치트시트 (`pt`)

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
pt areas --commits --area server --limit 5   # 영역 커밋·PR·CI 요약
pt area update server --desc "MCP 서버·REST API 담당 영역"   # 영역 역할 1줄 설명
pt devices                    # 온라인 장치 확인
pt devices --project <PROJECT_ID>            # 프로젝트 참여 장치 표시
pt members                    # 배정 가능한 member 확인
pt inbox                      # 사람 결단 대기 항목 확인

# 2) 마일스톤 생성/수정/전파
pt milestone add "v0.3 자동화" --goal "완료 기준" --days 7 --broadcast
pt milestone update <M_ID> --status at_risk
pt milestone broadcast <M_ID>

# 3) 할일 등록: WBS 상세·설계·이슈·완료 기준까지 함께 입력
pt task add "작업 제목" --area server --priority P1 --days 3 \
  --desc "배경·범위·제외 범위·완료 조건" \
  --spec-path docs/specs/server.md \
  --spec-url "https://example.com/spec" \
  --issue-url "https://github.com/org/repo/issues/123" \
  --issue-number 123 \
  --criteria "게이트 통과" --criteria "문서 링크 정상"
pt task add "원격 작업" --area reporter --assignee a1 --dispatch

# 4) 할일 갱신·완료 기준 체크·통합 타임라인
pt task update <TASK_ID> --desc "수정된 상세 설명" --spec-path docs/specs/new.md
pt task update <TASK_ID> --check 1 --check "게이트"
pt task update <TASK_ID> --uncheck 2       # 필요 시 체크 해제
pt task log <TASK_ID> "구현 50% 완료" --kind worklog
pt task log <TASK_ID> "외부 API 권한 필요" --kind blocker --evidence artifacts/blocker.log
pt task log <TASK_ID> "옵션 B로 진행" --kind decision --mentions "mac,reviewer"
pt task timeline <TASK_ID> --kind all --limit 20

# 5) 배정/전이
pt task assign <TASK_ID> mac --dispatch
pt task move <TASK_ID> running --actor agent
pt start <TASK_ID>            # running
pt verify <TASK_ID>           # verifying
pt done <TASK_ID>             # 에이전트는 완료로 바꿀 수 없음. 지금 무엇이 남았는지 알려 줌
pt block <TASK_ID> --reason "차단 사유"   # blocked (+ 사유가 있으면 Need-you 카드)

# 6) 프로젝트 참여자 로스터 (⑥ 팀원·장치)
pt roster list --project <PROJECT_ID>
pt roster add <MEMBER_OR_PEER> --project <PROJECT_ID> --role implementer --areas server,docs --notes "담당 범위 메모"
pt roster remove <MEMBER_OR_PEER> --project <PROJECT_ID>

# 7) 사람 승인·ADR 결단 요청 (⑤ 결정·논의에 카드 생성)
pt decide "인증 방식 확정" --question "ID/PW와 CF Access 중 무엇으로 고정할까?" --option "*CF Access|관리 포인트 1개, 감사 로그 기본 제공" --option "ID/PW|구현 단순, 외부 의존 없음"
pt decide update <THR_ID> --waiting-on external --waiting-reason "외부 API 키 승인 회신 대기 (영업일 2~3일)"
pt ask "인증 방식 확정 (ID/PW vs CF Access)" --area server --kind decision --severity warn --body "선택 배경..."
pt reply <THREAD_ID> "검토 의견"
pt resolve <THREAD_ID> "확정 결론" --followup "후속 할일" --area server

# 8) 로그인 기기·액세스 자격 관리
pt access session
pt access pair --label "내 휴대폰" --ttl 600
pt access login --code XXXX-XXXX --label "내 휴대폰"
pt access devices
pt access revoke <CREDENTIAL_ID>
pt access require-sign-in --on      # 되돌릴 때는 --off

# 9) 중앙 MCP 게이트웨이 연결·3계층 ACL
pt gateway list
pt gateway add --name upstream --url "https://mcp.example.com/mcp" --auth-kind bearer --secret-env UPSTREAM_TOKEN
pt gateway acl-add --conn <MCPC_ID> --project <PROJECT_ID> --scope '*' --allow 'get_*,list_*' --deny 'delete_*' --require-approval 'deploy_*'
pt gateway acl-delete <RULE_ID>
pt gateway delete <MCPC_ID>

# 10) GitHub PR/브랜치 + peers-bridge 피어 즉시 동기화
pt sync

# 11) 콘솔 URL 확인
pt url
```

## 7. 표준 에이전트 워크플로우

1. **착수 시**: `pt status` 또는 MCP `team_overview`/`next_task`로 현재 프로젝트·마일스톤·영역·열린 인박스를 확인하고, `list_project_members`로 현재 프로젝트 로스터를 확인합니다.
2. **프로젝트 투입 시**: 아직 로스터에 없으면 `assign_project_member` 또는 `pt roster add`로 역할·담당 영역을 등록합니다.
3. **새 작업 등록 시**: `create_task` 또는 `pt task add`로 등록하면서 설명·설계·이슈·완료 기준을 함께 채웁니다. 즉시 시작하면 `claim_task`/`pt start`로 `running` 전환합니다.
4. **작업 중**: `heartbeat`를 유지하고, 진척·차단·결정은 `log_task_entry`/`pt task log`로 남깁니다. 완료 기준을 충족하면 `update_task`/`pt task update --check`로 체크합니다.
5. **멀티머신 분배 시**: 영역별(`--area`)로 작업을 나누고 `pt task add ... --assignee <host> --dispatch`로 배정합니다. 목표가 크면 `pt milestone broadcast <M_ID>`로 전파합니다.
6. **되돌리기 어려운 결정(one-way)·충돌·차단 시**: 임의로 밀어붙이지 말고 `open_decision`/`ask_user_question`/`pt ask`/`pt block --reason`으로 승인 카드를 띄운 뒤 사용자에게 안내합니다.
7. **완료 시**: 에이전트는 할일을 `verified`나 `done`으로 직접 바꿀 수 없습니다. 아래 순서로 넘깁니다.
   - **내 작업이 끝나면**: 코드 작업은 PR 본문에 `task_id: <TASK_ID>`를 적습니다. 확인할 내용과 내 모델을 worklog에 남기고 `claim_task(status="verifying")` 또는 `pt verify <TASK_ID>`로 옮긴 뒤 다른 할일을 진행합니다.
   - **남의 작업을 검증할 때**: `next_task`의 `tasks_to_check`에서 고르고, 수임하지 않은 채로 직접 확인한 뒤 `submit_evidence`를 제출합니다.
   - **그다음**: 검증을 통과하면 `verified`가 됩니다. PR이 병합되면 서버가 `done`으로 바꾸고, PR이 없는 할일은 사람이 콘솔에서 완료로 표시합니다.
   - **거절 메시지를 받으면**: 같은 요청을 반복하지 말고 메시지가 알려 주는 다음 단계를 따릅니다.
8. **보고 시**: 내부 ID만 나열하지 말고, 어떤 작업이 `queued/running/verifying/blocked/done`인지와 사람이 눌러야 할 결정 카드가 있는지 함께 설명합니다.

## 8. 안전 경계

- 사람이 웹에 타이핑하게 만들지 않습니다. 채팅 지시는 에이전트가 `pt`/MCP로 기록합니다.
- 웹 대시보드는 관제·승인용입니다. 사용자는 진행률·PR·`⑤ 결정·논의` 승인 버튼만 사용하면 됩니다.
- 장치 토큰, enrollment code, 세션 쿠키를 로그·이슈·채팅에 남기지 않습니다.
- production 배포, DB/마이그레이션, 삭제, 결제/환불, 보안 정책 변경, 영역 밖 파일 수정은 반드시 사람 승인 카드로 에스컬레이션합니다.
- `docs/mcp-guide.md`, `docs/quickstart.md`, `docs/onboarding.md`, `docs/troubleshooting.md`가 존재하는 체크아웃에서는 상세 절차를 해당 문서와 먼저 대조합니다.
