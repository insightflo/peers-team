# peers-team v0.2.6 Changelog

## 주요 변경 사항

### 1. Linux 릴리스 바이너리 GLIBC 2.34 빌드 기준 고정
- Linux 릴리스 바이너리(`linux-x86_64`, `linux-aarch64`)를 `almalinux:9` (GLIBC 2.34) 컨테이너에서 빌드하도록 변경했습니다.
- `x86_64` 릴리스 빌드 러너를 `ubuntu-24.04`로 고정해 빌드 환경 편차를 줄였습니다.

### 2. GLIBC 상위 심볼 자동 차단 검사 추가
- 발행 및 PR 단계에서 Linux 릴리스 바이너리에 비-WEAK `GLIBC > 2.34` 심볼 요구가 포함되면 자동으로 차단하는 검사를 추가했습니다.

### 3. 클린 `almalinux:9` 컨테이너 실행 검증
- 클린 `almalinux:9` 컨테이너에서 `teamd --help`, `peers-relay --version`, `peers-reporter --help` 실행과 `teamd /health` HTTP `200` 응답을 확인하는 검증을 포함했습니다.

### 4. `scripts/install.sh` 교체 전 실행 확인 및 오류 안내
- `scripts/install.sh`가 설치 폴더 안에서 새 바이너리를 먼저 실행 확인한 뒤에만 기존 바이너리를 교체하도록 개선했습니다.
- 실행 확인에 실패하면 GLIBC 원인과 다음 조치를 안내하며, `--dry-run` 옵션 실행 시에는 시스템을 변경하지 않습니다.

### 5. Linux 최소 요구 사항 문서화 및 버전 갱신
- Linux 사전 빌드 바이너리의 최소 요구 사항(**GLIBC 2.34 이상**: Ubuntu 22.04+, Debian 12+, RHEL/AlmaLinux 9+)을 `README.md`, `README.ko.md`, `docs/quickstart.md`에 명시했습니다.
- 주요 문서의 현재 버전 예시를 `0.2.6`으로 갱신했습니다.

## 안내 및 업그레이드 참고
- **Linux 최소 요구 사항**: 사전 빌드된 Linux 바이너리(`linux-x86_64`, `linux-aarch64`)는 **GLIBC 2.34 이상**이 필요합니다(Ubuntu 22.04+, Debian 12+, RHEL/AlmaLinux 9+).
- **구버전 Linux 환경**: GLIBC 2.34 미만 배포판에서는 사전 빌드 바이너리가 실행되지 않으므로, 지원되는 배포판으로 업그레이드하거나 대상 환경에서 소스로부터 직접 빌드하세요.
