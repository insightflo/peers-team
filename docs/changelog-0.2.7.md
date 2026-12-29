# peers-team v0.2.7 Changelog

## 주요 변경 사항

### 1. 증거를 할일에 잇는 규칙 정리
- `fork_id`만으로 전달된 검증 결과는 제출 범위 안에서 대상 할일을 조회하도록 정리했습니다.
- 연결 확인이 필요한 검증 결과는 `verifying` 상태로 유지하고 소유자의 **확인할 일** 목록에 안내하도록 정리해, 추가 재전송 없이 확인할 수 있습니다.
- `target_head`가 나중에 도착하면 대기 중인 검증 결과를 즉시 다시 평가해 기존 확인 조건에 맞으면 자동으로 반영합니다.

### 2. 작업 단계 커밋 구분 및 `target_head` 자동 전달 안내
- `claim_task`, `heartbeat`, REST `/heartbeat` 및 전환 요청에서 선택형 `target_head`(현재 작업 커밋 SHA) 필드를 지원합니다.
- `fork_id`가 설정되어 있으나 유효한 `target_head`가 없는 경우 응답에 `target_head_hint` 안내를 함께 포함합니다.
- `pt start`와 `pt verify`를 Git 저장소 안에서 실행하면 `git rev-parse HEAD` 값을 `target_head`로 자동 전달하며, `--target-head` 옵션으로 직접 지정할 수도 있습니다.
- 사람이 지정한 `target_head`는 작업 단계가 정리되거나 `fork_id`가 비워져도 유지되며, 에이전트가 기록한 값은 정리 시 함께 비워집니다.
- `docs/mcp-guide.md`에 `target_head` 사용 방법과 `pt` 자동 전달 안내를 추가했습니다.

### 3. 확인할 일 중복 표시 정리 및 확인·기각 버튼
- **확인할 일**에 `link_unconfirmed`와 `link_conflict` 항목을 추가하고, 목록과 개수 표시가 항상 일치하도록 정리했습니다.
- 한 할일에 여러 대기 항목이 있을 때 중복 표시되지 않도록 식별 키를 정리했습니다.
- 홈·스레드/인박스·모바일 인박스 시트에서 소유자 전용 확인(`confirm-link`)·기각(`dismiss-link`) 버튼으로 바로 처리할 수 있으며, `link_conflict` 항목은 참고용 카드로 표시합니다.

### 4. 정상 흐름 회귀 수정 및 Python/Rust 일치
- Python 구현(`teamd`)에도 `target_head` 및 `fork_id` 메타데이터 컬럼, 정리 규칙, `target_head_hint` 응답을 맞춰 Rust 구현과 동작을 일치시켰습니다.
- 명시적 `task_id` 제출, `rework`, `fail` 등 기존 정상 흐름이 그대로 유지되도록 회귀 테스트를 보강했습니다.

### 5. 주요 문서 버전 갱신
- 주요 문서의 현재 버전 예시를 `0.2.6`에서 `0.2.7`으로 갱신했습니다.

## 안내 및 업그레이드 참고
- **Linux 최소 요구 사항**: 사전 빌드된 Linux 바이너리(`linux-x86_64`, `linux-aarch64`)는 v0.2.6과 동일하게 **GLIBC 2.34 이상**이 필요합니다(Ubuntu 22.04+, Debian 12+, RHEL/AlmaLinux 9+).
- **구버전 Linux 환경**: GLIBC 2.34 미만 배포판에서는 사전 빌드 바이너리가 실행되지 않으므로, 지원되는 배포판으로 업그레이드하거나 대상 환경에서 소스로부터 직접 빌드하세요.
- **기존 허브 호환**: `target_head`는 선택형 필드이므로 기존 워크플로와 그대로 호환되며, `pt start` / `pt verify`에서 Git 저장소 밖이거나 `git`을 사용할 수 없는 경우에도 기존처럼 동작합니다.
