# peers-team 시나리오 점검 v0.3

> `design.md` v0.2의 4개 기둥(PM·영역/브랜치·실행/신뢰·리스크/협의)과 수정된 증거 계약·네트워크 경계를 핵심 시나리오 9건으로 검증한다. 전체 17개 케이스(운영·장애 포함)의 인터랙티브 카탈로그는 [scenarios.html](scenarios.html)을 본다.

공용 표기:
- `T` = `teamd` 과제 상태 (`queued → dispatched → accepted → running → verifying → verified → done` / 예외 `blocked | requeued | cancelled | human_closed`)
- `B` = 영역 브랜치 상태 (`provisioned | active | drift_warn | ready | merged | archived`)
- `F` = `dgate` 로컬 fork 상태 (`open | ok | fail | abandoned | rerouted | backprop_fail`)
- `Th` = 논의 스레드 상태 (`open | needs_human | resolved | deferred`)

---

## 시나리오 1 — 단일 과제 실행부터 머지까지 (Phase 1 기준)

**전제**: 대상 저장소에 선행 ① CI(`ci-full` + `area-check`)와 main 보호 규칙이 적용돼 있다. `areas`의 `docs` 영역(`branch_mode=direct`, `area/docs`)이 승인 완료(`approved_by='human'`). A1의 `a1-coder`에 `DEVICE_TOKEN` 발급 완료.

**흐름**
1. 사람이 마일스톤 M1 아래 과제 생성(`priority=P1`, `area=docs`) → `T=queued`. `teamd`가 영역 승인·선행 `depends_on` 완료·담당자 capacity(집계 쿼리)를 확인.
2. 배정 → `teamd`가 브로커 `POST /api/messages`로 `[task:<id>]` + 영역 확정 합의 요약 발송 → `T=dispatched`(`lease_until=now+10m`).
3. A1 bridge 전달 완료(`delivered=1`) 관측 → `T=accepted`(`lease_until=now+10m`). *(브로커 스냅샷 100건 캡으로 `delivered=1`을 놓쳐도 4단계에서 `running` 직행 허용)*
4. 대표 에이전트가 `dgate` fork 생성 → A1 `reporter`가 Tailscale 경유 `POST /heartbeat`(Bearer `DEVICE_TOKEN`)로 `fork_id` 보고 → `T=running`(`lease_until=now+60m`), `B=active`.
5. 코딩 완료 후 PR 생성(본문에 `task_id:`·`fork_id:`·`area:docs`) → `T=verifying`(`lease_until=now+30m`). 동일 장치 내 **이종 모델 Verifier**가 `.herdr/verify/<fork_id>-verdict.json` 작성(`merge_danger` 포함, `producer_model != assignee_model`).
6. `reporter`가 로컬 outbox 기록 후 `POST /evidence` push → `teamd` 6항목 검증 통과(토큰·커밋 결속·`decision=pass`·`merge_danger` 유효·이종 모델·원자적 저장) → `T=verified`.
   - 만약 `merge_danger.door == "one-way"`라면 `risk`(`needs_human`) 스레드를 자동 생성해 대표 결정 대기함에 노출한다.
7. GitHub Actions `area-check` + `ci-full` 통과(`B=ready`) → 사람이 GitHub required review 승인 → **맥에서 `dg merge-train --pr N` 실행** → `teamd`가 GitHub REST API로 `merge_commit_sha` 확인 → `T=done`, `B=merged`, 마일스톤 진척률 자동 갱신.

**상태 전이**: `queued → dispatched → accepted → running → verifying → verified → done` / `B: provisioned → active → ready → merged`.

---

## 시나리오 2 — 3영역 병행 + 공용 파일 위반 → `shared` 분리·직렬 머지

**전제**: `api`(`src/api/**`), `web`(`src/web/**`), `docs`(`docs/**`) 승인 완료(`branch_mode=two_tier`, `main ← area/<name> ← task/<id>`).

**흐름**
1. 3개 과제가 A1·Windows·맥에서 병행 `running`. 각 장치의 `task/<id>` 브랜치에서 작업.
2. `web` 과제 중 공용 타입 `src/shared/types.ts` 수정 필요 발생 → PR 생성.
3. GitHub Actions `area-check`가 실패하고, `teamd`도 GitHub API `pulls/{n}/files` 조회로 `area_violation=1` 감지 → `T=blocked`, `api`/`web`/`shared` 관련 **`blocker` 스레드(`needs_human`, `critical`) 자동 개설**.
4. 대표 결정 대기함에서 확인 후 `shared` 영역 생성·승인 → 스레드 `resolution` 확정(`Th=resolved`) + 1클릭으로 `shared` 분리 과제 생성(`merge_order`에 `shared` 선행 지정).
5. `shared` PR 먼저 머지(`main` 갱신) → `teamd`가 GitHub API `compare/main...area/api`·`area/web`에서 `behind_by` 증가 관측 → `B=drift_warn` 표시(Phase 2에서 리베이스 과제 자동 생성).
6. 리베이스 후 `docs → api → web` 순서로 맥 `merge-train` 직렬 머지 → 마일스톤 통합 검증 과제 `done`.

**핵심 차단선**: v0.1의 "절차상 merge-train 전 감사" 대신, **GitHub Actions `area-check` required status check**가 기술적으로 머지를 물리 차단한다.

---

## 시나리오 3 — 장치 슬립·로그인 만료·대표 에이전트 무응답 (lease 만료·재배정)

**전제**: Windows `win-coder`에 과제 배정. Windows 슬립 또는 OpenBot 토큰 만료, 또는 대표 에이전트가 메시지만 받고 fork를 만들지 않음.

**흐름**
1. 케이스 A(전달 지연): `dispatched` 후 10분 경과 → `T=requeued`(`attempt+1`).
2. 케이스 B(fork 미생성): `accepted` 후 10분 경과 → `T=requeued`(`attempt+1`).
3. 케이스 C(실행 중 슬립): `running` 중 heartbeat 3회 누락 또는 60분 TTL 만료 → `T=requeued`(`attempt+1`), 맥 `mac-coder`로 재배정.
4. `attempt ≥ 3` 도달 시 `T=blocked` + `blocker` 스레드 자동 개설 → 대표가 재배정·분할·`cancelled` 결정.
5. Windows 복귀 후 옛 `fork_id`로 늦은 증거가 `POST /evidence`로 도착 → `teamd`가 현재 `tasks.fork_id` 불일치로 거부하고 `task_audit`에 `late_evidence` 기록(상태 불변).

---

## 시나리오 4 — 검증 rework 한도 초과 · `merge_danger` 오류 · 검증자 미분리

**흐름**
1. 1차 `decision=rework` → `reworks=1`, `T=running` 복귀(lease 갱신).
2. 2차 `decision=rework` → `reworks=2 >= 2` → `T=blocked` + `blocker` 스레드(verdict findings 링크 첨부).
3. `verdict.merge_danger` 누락(strict 위반) 또는 `producer_model`이 `assignee_model`과 동일 계열 → `evidence.valid=0`, `T=blocked`, 사유를 audit·스레드에 기록.
4. self-report 차단: 에이전트가 브로커 메시지로 "작업 완료했습니다"만 보냄 → `teamd`는 상태 전이 없음(`running` 유지).
5. 대표 예외 처리: 사람이 `dg close --ok` 등으로 수동 종료를 허용할 경우, 대표 결정 대기함에서 사유와 함께 **`T=human_closed`** 명시 승인(감사 로그에 승인자 영구 기록).

---

## 시나리오 5 — 허브·teamd 재시작 및 A1 전체 장애

**흐름**
1. **브로커만 재시작**: `teamd`와 각 장치 `reporter`는 Tailscale 직접 통신이라 증거 수신·GitHub 동기화 무중단. 배정 메시지는 `insertMessageRow` 성공 전까지 `T=queued` 유지 후 복구 시 재전송.
2. **`teamd` 재시작**: 각 장치 `reporter`가 로컬 outbox(`~/.peers-team/outbox/<key>.json`)에 보관 후 지수 백오프(2s→60s) 재전송. `teamd`는 `idempotency_key`로 중복 무시하고 `evidence + tasks + task_audit`를 단일 트랜잭션으로 커밋.
3. **A1 전체 장애**: 각 장치 dgate DB·outbox + GitHub 브랜치/PR이 살아 있으므로, 오프사이트 스냅샷(Phase 2) 복원 뒤 outbox 재전송 + GitHub API 재동기화로 장부를 수렴시킨다.

---

## 시나리오 6 — 목표·일정 지연 감지 및 우선순위 재조정 (신규 · PM 층)

**전제**: 마일스톤 M1("v0.2 분산 관제", `due_at` D-2)에 과제 6건이 매달려 있고, 그중 `api` 핵심 과제(`P0`)가 `blocked`, 후속 `web` 과제 2건이 `depends_on`으로 `queued` 대기 중.

**흐름**
1. `teamd` 진척 집계: 완료 2/6(33%), 마감 D-2 + `P0` `blocked` 감지 → 마일스톤 `status='at_risk'` 자동 표시 + `risk` 스레드 개설.
2. 대표가 `team.html` **목표·일정 뷰**에서 지연 원인(`api` `P0` blocker)과 연쇄 대기 과제 2건을 한눈에 확인.
3. 대표가 선택: ① `P2` 문서 과제 1건을 다음 마일스톤 M2로 이관 또는 `cancelled` ② `api` 과제를 여유 있는 장치로 재배정 ③ 필요 시 `due_at` 조정 → 마일스톤 상태·진척률 즉시 재계산.

---

## 시나리오 7 — 영역 브랜치 드리프트 감지 및 2단계 브랜치 동기화 (신규 · 브랜치 층)

**전제**: `main`에 `shared` 영역 PR 2건과 핫픽스가 머지되어 `area/web`이 `behind_by=22`(저장소 임계치 `drift_warn_n=20` 초과) 및 `mergeable_state=dirty` 상태.

**흐름**
1. `teamd`가 5분 주기 GitHub API `compare/main...area/web` 및 `pulls` 조회로 `behind_by=22`, `mergeable_state='dirty'` 감지.
2. `areas.branch_state`를 `drift_warn`으로 갱신하고, `web` 영역에 `risk` 스레드 자동 생성(`compare` 링크 포함).
3. `team.html` **영역·브랜치 현황판**에 `area/web`이 빨간 배지(`-22 behind · conflict`)로 노출.
4. 사람이 "리베이스 과제 생성" 클릭(Phase 2에서는 자동 생성) → `web` 담당 장치에 `rebase:web` 과제 배정 → `area/web`이 `main` 최신화 + CI 통과 → `B=ready` 복귀.

---

## 시나리오 8 — 영역 간 인터페이스 협의 & `one-way` 리스크 논의 → 합의 확정 (신규 · 리스크·협의 층)

**전제**: `web` 에이전트가 작업 중 `api`의 응답 스키마 변경이 필요하고, `api` 쪽 변경에는 DB 컬럼 삭제(`merge_danger.door='one-way'`)가 수반됨.

**흐름**
1. `web` 에이전트(또는 사람)가 `threads`에 `kind='agreement'`, `related_areas=['api','web']` 안건 생성 + `@area:api` 멘션.
2. `teamd`가 브로커 `POST /api/messages`로 `[thread:<id>]` 알림을 `api` 대표 에이전트에게 전송 → `api` 에이전트가 영향 범위·마이그레이션 대안을 코멘트로 회신.
3. `api` 구현 후 검증 단계에서 `merge_danger: { door: "one-way", blast_radius: "users.legacy_col 삭제" }`가 포함된 verdict 수신 → `teamd`가 `T=verified`로 올리되 동시에 `kind='risk', status='needs_human'` 스레드를 대표 결정 대기함에 자동 상정.
4. 대표가 대기함에서 두 스레드의 맥락과 `blast_radius`를 확인 후 `resolution` 확정("백업 테이블 보관 후 삭제, 응답 v2 필드 병행 유지") → `Th=resolved` + PR 머지 승인.
5. 확정된 `resolution`은 `api`·`web` 영역의 **확정 합의 목록(ADR)**에 영구 등록되어 이후 관련 과제 배정 메시지에 자동 첨부된다.

---

## 시나리오 9 — Phase 2 교차 장치 독립 검증 (`verifying` 상태 + verifier 직접 제출)

**전제**: Phase 2 활성화. `a1-coder`(A1)가 코딩, `mac-verifier`(맥)가 검증자로 배정됨.

**흐름**
1. `a1-coder`가 `task/<id>` 브랜치를 push하고 PR을 올리면 `teamd`가 `T=verifying`으로 전이하고, 브로커로 `mac-verifier`에게 `[task:<id>]` + PR 번호·`target_head` 검증 지시를 보낸다.
2. `mac-verifier`가 맥에서 해당 PR 체크아웃 → 독립 테스트·리뷰 → verdict JSON 작성.
3. **맥의 `reporter`가 맥 전용 `DEVICE_TOKEN`으로 `POST /evidence`를 직접 제출**한다.
4. `teamd`가 `evidence.reporter_host_id != assignee.host_id` AND `producer_model != assignee_model`을 모두 확인 → `T=verified`. A1 coder가 로컬 파일을 조작해도 맥 토큰이 없으므로 self-report 우회가 물리적으로 불가능하다.

---

## 점검 요약 (v0.2 해결 현황)

| 시나리오 | v0.1 대비 해결된 핵심 | 남은 확인(§11) |
|---|---|---|
| 1 단일 지시 | Tailscale+장치 토큰, `merge_danger` 필수 교정, 맥 merge-train, GitHub API | 선행 ① 첫 대상 저장소 |
| 2 3영역 병행 | GitHub Actions `area-check` 기술 강제, `blocker` 스레드 자동 생성 | — |
| 3 슬립·무응답 | `dispatched`/`accepted` 10분 타임아웃 명시, 늦은 증거 감사 | — |
| 4 rework·예외 | `human_closed`·`cancelled` 상태 도입, `producer_model` 이종 계열 명확화 | — |
| 5 장애 복구 | `evidence` 디스크+단일 트랜잭션, GitHub SSOT 재구성 | 오프사이트 스냅샷 주기 |
| 6 목표·일정 | `projects`/`milestones` 진척률·지연 경보·우선순위 관리 추가 | — |
| 7 브랜치 드리프트 | GitHub API `ahead/behind`·충돌 추적, 2단계 브랜치 전략 | — |
| 8 리스크·협의 | `threads` + `@영역` 브로커 알림 + `one-way` 자동 상정 + ADR 축적 | 머지 지연 SLA 시간 |
| 9 교차 검증 | Phase 2 `verifying` 상태 + verifier 장치 토큰 직접 제출로 위조 차단 | — |
