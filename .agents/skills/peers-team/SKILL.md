---
name: peers-team
description: >-
  Automatically track, split, dispatch, and report multi-device AI coding work on the live peers-team
  control tower (:8787) via the `pt` CLI so the human never has to enter tasks manually in the browser UI.
  Use whenever the user asks to split work across Mac/A1/Windows, track tasks or milestones on the dashboard,
  broadcast goals to peers, open a human approval/ADR decision card, or check team/PR/device status.
---

# peers-team — 에이전트 자동 관제 연동 스킬

사용자가 브라우저 대시보드(`http://127.0.0.1:8787`)에 일일이 수동 입력하지 않도록, 에이전트가 채팅 지시를 받으면 **`pt` CLI** 로 마일스톤·할일·진행 상태·결정 안건을 자동 기록·전파합니다.

## 기본 원칙
1. **사람이 웹에 타이핑하게 만들지 않는다.** 채팅으로 받은 계획·할일 분배·차단 사유·결정 요청은 에이전트가 `pt` 로 즉시 기록한다.
2. **가벼운 1회성 질문에는 쓰지 않는다.** 2개 이상 단계의 구현, 멀티 머신(Mac/A1/Windows) 병렬 분배, PR/배포 추적, 승인 필요 작업에만 등록한다.
3. **웹 대시보드는 관제·승인용이다.** 에이전트가 `pt`로 상태를 올리면, 사용자는 브라우저에서 진행률·PR·`⑤ 결정·논의` 승인 버튼만 누르면 된다.

## 빠른 명령 치트시트 (`pt`)

환경변수: `TEAMD_URL` (기본 `http://127.0.0.1:8787`, 원격 터널 사용 시 `http://127.0.0.1:18787`), `TEAMD_PROJECT` (생략 시 현재 git 저장소 자동 감지).

```bash
# 1) 현재 상태 1줄 브리핑 (프로젝트·마일스톤·할일·기기·인박스)
pt status
pt areas                      # 승인된 영역(area) 목록 확인
pt devices                    # 온라인 장치 확인
pt inbox                      # 사람 결단 대기 항목 확인

# 2) 마일스톤 생성 (+ 팀원 전파)
pt milestone add "v0.3 자동화" --goal "완료 기준" --days 7 --broadcast

# 3) 할일 등록 (+ 담당자 배정 / peers-bridge 전파)
pt task add "작업 제목" --area server --priority P1 --assignee mac --days 3
pt task add "원격 작업" --area reporter --assignee a1 --dispatch

# 4) 작업 진행 상태 자동 전환 (작업 시작 → 검증 → 완료 / 차단)
pt start <TASK_ID>            # running
pt verify <TASK_ID>           # verifying
pt done <TASK_ID>             # done
pt block <TASK_ID> --reason "차단 사유"   # blocked + ⑤ 결정·논의에 긴급 안건 자동 생성

# 5) 사람 승인·ADR 결단 요청 (⑤ 결정·논의에 Waiting for you 카드 생성)
pt ask "인증 방식 확정 (ID/PW vs CF Access)" --area server --kind decision --severity warn --body "선택 배경..."
pt reply <THREAD_ID> "검토 의견"
pt resolve <THREAD_ID> "확정 결론" --followup "후속 할일" --area server

# 6) GitHub PR/브랜치 + peers-bridge 피어 즉시 동기화
pt sync
```

## 표준 에이전트 워크플로우

1. **착수 시**: `pt status`로 현재 프로젝트·마일스톤·영역 확인 → 새 작업이면 `pt task add` 등록 → 바로 `pt start <TASK_ID>` 전환.
2. **멀티 머신 분배 시**: 영역별(`--area`)로 작업을 나눠 `pt task add ... --assignee <host> --dispatch`로 배정하고, 목표가 크면 `pt milestone broadcast <M_ID>`로 전파.
3. **되돌리기 어려운 결정(`one-way`)·충돌·차단 시**: 임의로 밀어붙이지 말고 `pt ask` 또는 `pt block --reason`으로 `⑤ 결정·논의`에 승인 카드를 띄운 뒤 사용자에게 안내.
4. **완료 시**: 검증을 마친 뒤 `pt done <TASK_ID>` + `pt sync` 실행.
