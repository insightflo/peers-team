# peers-team 시나리오 점검 v0.1

> `design.md` §4·§5·§8의 상태 기계·증거 계약·신뢰 경계를 6개 시나리오로 돌려본다. 각 단계는 peers_bridge/dgate의 실제 파일·함수에 근거를 붙였다(읽기만, 수정 없음). "미해결"은 설계가 아직 답하지 못한 부분이다.

공용 표기: `T` = teamd ledger의 과제 상태(`queued→dispatched→accepted→running→verified→done|blocked|requeued`), `F` = dgate fork 상태(`open|ok|fail|abandoned|rerouted|backprop_fail`, `db.rs:301-321`).

---

## 시나리오 1 — 단일 과제 지시 (사람 → 대표 에이전트 → dgate fork → verdict → done)

**전제**: 저장소에 CI·브랜치 보호가 있다(선행 ①). A1에 대표 에이전트 `a1-coder`(members.role=coder), 검증자 `mac-verifier`(다른 장치). 과제 "docs/design.md 오타 수정"은 `docs` 영역.

**흐름**
1. 사람이 Team 탭에서 과제 생성 → `T=queued`. teamd는 capacity(1)·role(coder)·영역 승인(`areas.approved_by` NOT NULL) 확인.
2. 배정 → teamd가 `POST /api/messages`(호스트 주소) → `resolveRecipient()`(`broker.remote-hub.ts:454`)이 `representativeChild()`(L446-449)로 `a1-coder`에 리다이렉트 → `insertMessageRow`(L265) → `T=dispatched`, `broker_msg_id` 기록.
3. A1 bridge가 `poll_and_deliver()`(`openbot_bridge.py:641`, `mark_delivered:False`)로 가져와 `OpenBotClient.send()`(L308) → `deliveries[]` 확인 → `/mark-message-delivered`(L670). teamd가 `/api/stream`에서 `delivered=1` 관측 → `T=accepted`.
4. 대표 에이전트가 `dg send`/dispatch로 fork 생성 → `forks.status=open`, `last_touch_ms` 기록. A1 reporter가 fork_id를 teamd로 push → `T=running`, `lease_until = now + TTL_CODING_MS(60분, engine.rs:40)`.
5. 코딩·검증: 담당 세션(Coder)이 PR을 올리고 Verifier 세션이 `.herdr/verify/<fork_id>-verdict.json`(`verdict.rs:563`)을 쓴다. 리드가 `dg backprop --fork <id> --verdict-file …`(`backprop.rs:14`) → `apply_verdict_to_fork`(`engine.rs:2704`) → `decision=pass`면 `F=ok`.
6. reporter가 증거 번들(verdict 원문·fork_id·target_head·intervals·artifacts)을 `POST /evidence`로 push. teamd 검증(§5) 통과 → `T=verified`.
7. PR 본문에 `task_id:`·`fork_id:`·`area:docs`. 사람이 required review 승인 → `dg merge-train --pr N`(`merge_train.rs:216`: update_branch → `ci-full` 라벨 → CI 대기 → Clean → squash) → teamd가 `gh pr view --json mergeCommit`로 `merge_sha` 기록 → `T=done`.

**상태 전이**: `queued → dispatched → accepted → running → verified → done` / dgate `open → ok`.

**실패 시**
- 3단계에서 A1 오프라인: 메시지는 `messages.delivered=0`으로 남고 호스트 재접속 후 `handlePollMessages()`(L774)로 흘러간다. teamd는 `accepted` 미진입 채 lease를 넘으면 `requeued`.
- 5단계 `decision=rework`: `rework_count++`, `T=running` 유지, 과제 `reworks++`.
- 5단계 `decision=fail|human`: `F=fail|backprop_fail`, teamd `T=blocked`.
- 6단계 증거 불일치(fork_id·target_head 다름, verifier=assignee): `T=blocked`, audit에 거부 사유.

**미해결**
- `dg close --outcome ok`(`close.rs:12`)처럼 **사람이 수동으로 fork를 ok로 닫으면 verdict 파일이 없다.** 설계는 verdict 원문이 없으면 `verified` 불가이므로 이 경로는 `blocked`가 된다 — 의도된 동작인지 확인 필요(시나리오 4 참고).
- 대표 에이전트가 메시지를 받고 fork를 만들지 않고 답장만 하는 경우: `accepted`에 먼무름 → lease 만료로 `requeued`. 대표 에이전트 계약(프롬프트)에 "fork_id 회신" 의무를 넣어야 한다.

---

## 시나리오 2 — 3영역 프로젝트 병행(api / web / docs, 공용 타입 수정이 끼어들 때)

**전제**: `areas`에 `api`(`src/api/**`), `web`(`src/web/**`), `docs`(`docs/**`) 승인 완료. `base_commit` = main HEAD `abc123`. `depends_on=[]`.

**흐름**
1. 과제 3개 생성·배정: `api`→A1, `web`→Windows, `docs`→맥. 각각 시나리오 1의 2~4단계. 가지 `area/api`, `area/web`, `area/docs`.
2. `web` 작업 중 `src/shared/types.ts`(공용 타입) 수정 필요 발생 → **`src/shared/`는 어느 영역에도 없음**. 대표 에이전트가 가지에 포함해 PR을 올림.
3. teamd 변경 파일 감사(`git diff --name-only abc123..area/web`): `src/shared/types.ts`가 `web` scope 밖 → PR에 `area-violation` 표시, `T=blocked(영역 위반)`.
4. 사람이 결정: ① `shared` 영역 생성(승인) + 별도 과제로 분리 ② `web` scope에 `src/shared/types.ts`를 추가해 재승인. `scopes_overlap()`(`suggest_sublead.rs:54`)은 접두어 비교라 `src/shared/**`를 `api`와 `web` 양쪽에 넣으면 겹침으로 거부된다 → 한쪽만 갖거나 `shared`로 분리해야 한다.
5. `shared` 과제 먼저 머지(`depends_on` 역방향: api/web이 `shared`에 의존). 머지 후 `api`·`web`·`docs`에 리베이스 과제 생성.
6. merge-train 직렬: `shared → docs → api → web` 순서. 각 머지 뒤 teamd가 `merge_sha` 기록, 남은 영역 `base_commit` 갱신.
7. 마지막 통합 검증 과제(전체 CI + verifier) → `done`.

**상태 전이**: 3개 과제 병행 `running`, 1개 `blocked(area-violation)`, 리베이스 과제 3개 `queued→…→done`, 통합 검증 `done`.

**실패 시**
- 리베이스 충돌: 대표 에이전트가 해결 못 하면 `T=blocked`, 사람이 조정.
- 두 영역이 같은 PR에서 같은 파일을 수정해도 merge-train은 CI·Clean만 본다(`merge_train.rs`에 영역 개념 없음) → teamd 감사가 유일한 차단선. 이것이 없으면 조용히 머지된다.
- `base_commit`이 main HEAD에서 멀어지면(가지 수명) 재동기화 권고(임계치 미결정).

**미해결**
- import 정적 분석(예: `web`이 `api` 모듈을 import해 시그니처 변경에 깨짐)은 v0 범위 밖. CI가 잡을 뿐.
- 리베이스 과제를 자동 생성할지, 사람이 누를지.
- `depends_on`은 머지 순서일 뿐 코드 의존이 아님 — 이름 바꿀지(`merge_order`).

---

## 시나리오 3 — 장치 슬립·로그인 만료로 과제가 멈춤 (lease 만료·재배정)

**전제**: Windows 장치에 `win-coder`, 과제 `web`이 `T=running`(fork open, `last_touch_ms` 최근). Windows가 슬립되거나 OpenBot 세션 토큰이 만료됨.

**흐름**
1. 브로커 `cleanStalePeers()`(L194, 30초 주로)가 heartbeat 누락 감지 → 호스트 `status='offline'`, 자식도 `setHostChildrenStatus`(L573)로 오프라인. **`kind='openbot'` 행 자체는 stale 처리되지 않는다**(L201) — 항상 호스트를 따라간다.
2. dgate 쪽: fork는 `open`으로 남고 `touch_fork`(L1774)가 더 이상 불리지 않음 → `settle_orphans()`(L2057)가 `now - last_touch > ttl_ms`이면 `F=abandoned, closed_by='ttl'`. 단, 이건 Windows가 깨어나 dgate가 돌 때만 실행된다.
3. teamd 쪽: reporter heartbeat 미수신. `lease_until`은 dgate TTL과 같은 60분 → 만료 → `T=requeued`, `attempt=1→2`, audit `lease_expired`. 다른 팀원(맥 `mac-coder`, capacity 여유)에게 재배정 → `queued→dispatched…`.
4. Windows 복귀: bridge 재접속·`_send_heartbeat`(L601). 새 메시지(있다면) 폴링. teamd는 같은 `fork_id`로 늦은 증거가 오면 **과제가 이미 다른 담당자에게 `running`이면 거부하고 audit에 `late_evidence`로 남긴다.**
5. 원 fork는 Windows dgate에서 `abandoned`로 닫힌다. 두 fork가 같은 가지를 썼다면 PR 충돌은 사람이 정리.

**상태 전이**: `running → requeued → queued → dispatched(맥)` / dgate `open → abandoned`(Windows).

**실패 시**
- `attempt ≥ 3`(`send.rs:22 DEFAULT_MAX_ATTEMPTS=3` 차용) → `blocked`, 사람에게 재배정·폐기 질문.
- 슬립이 짧아 lease 만료 전 복귀: heartbeat 재개, 상태 변화 없음.
- 복귀한 Windows가 옛 fork로 계속 작업해 PR을 올림: teamd는 그 fork_id를 모르므로 PR 메타(`fork_id`) 검사에서 걸러야 한다 — PR 생성은 merge-train 전에 teamd가 `task_id`를 대조한다.

**미해결**
- lease TTL을 과제 종류별로 어떻게 정하나(dgate의 10분/60분을 그대로 쓸지).
- 재배정 대상 자동 추천(같은 role·여유 capacity)을 v0에서 할지, 사람이 고를지.
- Windows에서 로그인 만료를 reporter가 어떻게 감지해 teamd에 알릴지(OpenBot API 오류 코드 전달).

---

## 시나리오 4 — 검증 rework 한도 초과로 에스컬레이션

**전제**: A1 과제 `api`, `T=running`. Verifier 세션이 두 번 `decision=rework`를 냄.

**흐름**
1. 1차 rework: `apply_verdict_to_fork`(`engine.rs:2704`) → `rework_count=1 < max_reworks=2`(L2861) → fork 유지, `F=open`. reporter가 rework 이벤트 push → teamd `reworks=1`, `T=running` 유지, lease 연장.
2. 2차 rework: `rework_count=2` → `2 >= 2` → **에스컬레이션**(`backprop.rs:14` exit 3, `escalate_human`). `F`는 `backprop_fail` 또는 `open` 중 dgate 동작에 따름.
3. reporter가 verdict 원문 2건을 즉시 push. teamd는 마지막 verdict `decision=rework` + `reworks ≥ 2` → `T=blocked`, audit `rework_limit`.
4. Team 탭에 사유·verdict 링크·findings 노출. 사람 선택: ① 다른 담당자에게 재배정(`requeued`, attempt+1) ② 과제 분할(영역 재정의) ③ 폐기(`blocked` 유지, 사유 기록).
5. `decision=human`이 처음부터 온 경우도 같은 경로로 `blocked`.

**상태 전이**: `running → (rework×2) → blocked`.

**실패 시**
- 리드가 `dg backprop` 없이 `dg close --fork <id> --ok 1`(수동 종료)로 닫으면 dgate는 ok지만 verdict 파일이 없음 → teamd는 `verified` 불가. **self-report 차단의 의도된 결과.** 다만 사람이 직접 ok로 닫은 경우의 처리 규칙(사람 승인으로 간주할지, 별도 `human_closed` 상태를 둘지)은 미해결.
- Verifier가 담당자와 같은 장치·같은 모델: `producer_model`·peer_id 검사에서 거부 → `blocked(검증자 미분리)`.

**미해결**
- 사람이 수동 `dg close --ok`한 경우의 상태(`human_closed` 도입?).
- 재배정 시 이전 담당자의 작업 가지를 어떻게 넘길지(이어서 vs 새 fork).
- `max_reworks`를 과제 유형별로 바꿀지(dgate 기본 2 고정).

---

## 시나리오 5 — 두 영역이 같은 파일을 고침 (비겹침 위반 감지·shared)

**전제**: `api`(`src/api/**`, A1), `web`(`src/web/**`, Windows). 둘 다 `src/config.py`를 수정해 각자 PR을 올림. `src/config.py`는 어느 scope에도 없음(공용).

**흐름**
1. 두 PR 모두 CI 통과. merge-train은 `check_merge_state==Clean`만 본다(`merge_train.rs:216`) — 첫 PR은 문제없이 머지됨.
2. teamd는 PR 생성 이벤트(reporter가 `gh pr list --json` 또는 PR 메타)를 받으면 변경 파일 감사: `git diff --name-only <base>..<head>` → 두 PR 모두 scope 밖 파일 → `area-violation`.
3. 첫 번째 PR이 아직 머지 전이라면 차단. 이미 머지된 뒤라면 두 번째 PR은 리베이스에서 충돌 → `blocked(충돌)`. **순서상 merge-train이 먼저 돌면 못 막는다** → 감사는 PR 생성 시점(merge-train 이전)에 반드시 실행되어야 한다.
4. 사람이 `shared` 영역 생성·승인, `src/config.py` 변경을 별도 과제로 분리. 원래 두 과제는 `shared` 머지 뒤 리베이스.
5. 재발 방지: `shared` scope은 여러 파일 패턴을 가질 수 있고, `scopes_overlap`은 `src/api/**` vs `src/shared/**`를 겹치지 않는다고 판정(`a.starts_with("{b}/")` 아님) — OK. 단, 누군가 `src/**`을 한 영역에 넣으면 모든 영역과 겹침 → 승인 단계에서 거부.

**상태 전이**: `verified(둘 다) → blocked(area-violation)` → 분리 후 `requeued → … → done`.

**실패 시**
- 감사가 PR 생성 전에 못 돌면 조용히 머지됨(아래 미해결).
- 같은 파일을 여러 과제가 순차적으로(충돌 없이) 고치면 CI는 통과하고 논리 충돌만 남음 — v0에서 잡을 수 없음.

**미해결**
- **감사 트리거**: GitHub webhook(CI 있는 저장소면 가능) vs reporter 폴링 vs PR 템플릿 강제. v0는 "PR 생성 후 merge-train 전 teamd 감사"를 절차로 강제하지만 기술적 강제는 GitHub ruleset(required status check에 `teamd-area-check` 넣기)이 필요 — CI 설계에 포함시킬지.
- import 그래프 수준 분석(파일은 달라도 의존)은 v1.
- `shared` 영역 담당자(사람/리드 에이전트).

---

## 시나리오 6 — 허브 재시작 중 보고 유실 (outbox·멱등)

**전제**: A1에서 브로커 프로세스 재시작(수 초~수십 초). 그 사이 A1 reporter가 verdict 증거를 push하려 하고, 맥 reporter는 heartbeat를 보내려 함.

**흐름**
1. reporter는 push 전 로컬 outbox 파일(`~/.peers-team/outbox/<idempotency_key>.json`)에 먼저 쓴다(`write→fsync→rename`). 전송 실패(HTTP 오류·타임아웃)면 outbox에 유지.
2. 재시도: 지수 백오프(2s→4s→…최대 60s), 다음 poll 주기에 항상 outbox부터 비운다. `run_forever()`(L879)의 2초 backoff와 같은 패턴.
3. 브로커 복귀. teamd가 살아 있으면(A1 same host, 브로커와 별개 프로세스) 증거는 애초에 유실되지 않는다 — teamd `POST /evidence`는 브로커를 거치지 않는다(§3). 유실 위험은 **teamd 자체가 재시작되는 경우**로 좁혀진다.
4. teamd 재시작 중 push 실패 → outbox 유지 → 복귀 후 재전송 → `idempotency_key`(fork_id:target_head:verdict_sha256)로 중복 여부 확인 → 최초 1회만 `task_audit` append.
5. 브로커 재시작 중 teamd가 보내려던 배정 메시지: `POST /api/messages` 실패 → `T=queued` 유지(아직 `dispatched`로 바꾸지 않음) → 복귀 후 재전송. **dispatched 전환은 브로커 응답(`insertMessageRow` 성공) 후에만** 한다.
6. 브로커가 유실한 것: 미전달 메시지는 SQLite(`messages.delivered=0`)에 남아 있어 `handlePollMessages`(L774)로 복구. 첨부는 `ATTACHMENT_DIR`(A1 로컬) — 브로커 재시작엔 안전, 디스크 장애엔 취약(검토 A).

**상태 전이**: 변화 없음(`running` 유지) → 복귀 후 `verified`. audit엔 `evidence_retry` 1건.

**실패 시**
- teamd가 증거를 받았지만 audit 쓰기 직전 크래시: 트랜잭션 하나로 묶어(evidence insert + task update + audit) 원자성 확보.
- 같은 fork에 verdict가 덮어써져(재검증) 두 번 push: `idempotency_key`가 다르므로 둘 다 저장, teamd는 `reported_at`이 최신인 것을 `verified` 판정에 쓰고 이전 것은 이력으로 남긴다.
- 브로커 장애이 길어(수 분 이상) 여러 과제가 lease 만료: `requeued`되지만, 복귀 후 늦은 heartbeat가 오면 attempt은 유지하고 `running` 복귀는 하지 않음(재배정 우선) — 한 번 재배정되면 되돌리지 않는다.

**미해결**
- outbox 보존 기간·크기 상한.
- teamd도 A1에 있으므로 A1 전체 장애엔 여전히 취약(검토 A) — ledger·evidence 오프사이트 복제 주기.
- 브로커 `POST /api/messages` 타임아웃과 "보냈지만 응답 유실" 구분: 브로커 쪽 중복 메시지 가능. `clientMessageId`와 같은 역할을 할 과제 태그(`[task:<id>]`)로 브로커 메시지를 멱등 조회해 `dispatched` 복구 가능 — 구현 세부.

---

## 점검 요약

| 시나리오 | 설계가 막는 것 | 설계가 못 막는 것(미해결) |
|---|---|---|
| 1 단일 지시 | delivered≠완료 혼동, self-report | 수동 `dg close --ok`, 대표 에이전트 fork 미생성 |
| 2 3영역 병행 | scope 밖 변경 감사, 직렬 머지 | import 의존, 리베이스 자동화 여부 |
| 3 장치 슬립 | lease 만료·재배정, 늦은 증거 거부 | TTL 정책, 옛 fork PR |
| 4 rework 한도 | 한도 초과 blocked, 검증자 분리 | 사람 수동 close 상태, 가지 인수인계 |
| 5 같은 파일 | PR 생성 시 감사 → shared 분리 | 감사 트리거 기술적 강제, 순차 논리 충돌 |
| 6 허브 재시작 | outbox·멱등, 트랜잭션 원자성 | A1 전체 장애, 배정 메시지 중복 |

**시나리오 점검 결과 설계에 추가할 것**: ① PR 생성 시점 영역 감사를 merge-train 이전에 강제하는 방법(GitHub required status check 권장) ② 사람 수동 `dg close --ok`의 상태 정의 ③ 대표 에이전트 계약에 fork_id 회신·PR 메타 의무 포함 ④ 늦은 증거·옛 fork PR 처리 규칙 ⑤ 팀 ledger·증거 오프사이트 복제 주기.
