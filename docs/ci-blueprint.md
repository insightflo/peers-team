# 선행 ① CI · `area-check` · 브랜치 보호 블루프린트 v0.1

> 상태: 대상 저장소 적용용 설계 초안 (구현/배포 전). 2026-12-03.
> 근거: [design.md](design.md) §6.3·§9, `dgate` `merge_train.rs` (`DEFAULT_CI_LABEL = "ci-full"`, `check_merge_state == Clean`).

대상 저장소(예: `peers_bridge` 또는 신규 실습 저장소)에 아래 3가지를 붙이면 `peers-team` 선행 ① 조건이 충족된다.

1. **`.github/workflows/ci.yml`** — `ci-full` 라벨 및 PR 이벤트로 도는 테스트 워크플로
2. **`.github/workflows/area-check.yml`** + **`.peers-team/areas.json`** — PR 메타(`task_id`/`fork_id`/`area`)와 변경 파일의 `scope_globs` 위반을 물리 차단하는 required status check
3. **GitHub Ruleset (`main` 보호)** — 직접 push 금지, required review 1, required checks(`ci-full` + `teamd-area-check`)

---

## 1. `.peers-team/areas.json` (승인된 영역표 스냅샷)

`teamd`에서 사람이 승인(`approved_by`)한 영역표를 저장소에 커밋해 두어 GitHub Actions가 외부 서버 의존 없이 독립적으로 검사한다.

```json
{
  "schema": 1,
  "project": "peers-bridge",
  "areas": {
    "bridge": {
      "branch": "area/bridge",
      "scope_globs": ["bridge.py", "openbot_bridge.py", "schemas.py", "tests/**"]
    },
    "broker": {
      "branch": "area/broker",
      "scope_globs": ["broker.remote-hub.ts", "dashboard.html"]
    },
    "docs": {
      "branch": "area/docs",
      "scope_globs": ["README*.md", "docs/**"]
    },
    "shared": {
      "branch": "area/shared",
      "scope_globs": ["plugin.yaml", ".github/**", ".peers-team/**"]
    }
  }
}
```

---

## 2. `.github/workflows/ci.yml` (`dg merge-train` 호환)

`dgate` `merge_train.rs`는 PR에 `ci-full` 라벨을 붙인 뒤 CI 완료를 기다리므로 `pull_request`에 `labeled` 이벤트를 반드시 포함한다.

```yaml
name: ci-full

on:
  pull_request:
    types: [opened, synchronize, reopened, labeled]
  push:
    branches: [main]

concurrency:
  group: ci-${{ github.ref }}
  cancel-in-progress: true

jobs:
  ci-full:
    name: ci-full
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-python@v5
        with:
          python-version: "3.12"
      - name: Run unit tests
        run: python3 -m unittest discover -s tests -v
```

> 저장소 스택에 따라 `Run unit tests` 단계만 교체한다(예: Node/Bun이면 `bun test`, Rust면 `cargo test`). 잡 이름 `ci-full`은 Ruleset required check 이름과 일치시켜 고정한다.

---

## 3. `.github/workflows/area-check.yml` (`teamd-area-check`)

PR 본문 수정으로 메타를 고칠 때도 재실행되도록 `edited` 이벤트를 포함한다. 외부 패키지 없이 Python 표준 라이브러리(`fnmatch`/`PurePosixPath`)만으로 실행된다.

```yaml
name: teamd-area-check

on:
  pull_request:
    types: [opened, synchronize, reopened, edited]

permissions:
  contents: read
  pull-requests: read

jobs:
  teamd-area-check:
    name: teamd-area-check
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0

      - name: Verify PR metadata and area scope
        env:
          PR_BODY: ${{ github.event.pull_request.body }}
          BASE_SHA: ${{ github.event.pull_request.base.sha }}
          HEAD_SHA: ${{ github.event.pull_request.head.sha }}
          HEAD_REF: ${{ github.head_ref }}
        run: |
          python3 - <<'PY'
          import json, os, re, subprocess, sys
          from pathlib import Path, PurePosixPath

          body = os.environ.get("PR_BODY", "") or ""
          head_ref = os.environ.get("HEAD_REF", "")

          # 1) PR 본문 메타 확인 (task_id, fork_id, area)
          def field(name: str) -> str:
              m = re.search(rf"(?im)^\s*{name}\s*:\s*([A-Za-z0-9_./-]+)", body)
              return m.group(1).strip() if m else ""

          area_name = field("area")
          task_id = field("task_id")
          fork_id = field("fork_id")

          missing = [k for k, v in [("area", area_name), ("task_id", task_id), ("fork_id", fork_id)] if not v]
          if missing:
              print(f"::error::PR 본문 메타 누락: {', '.join(missing)} (형식: area: <name>, task_id: <id>, fork_id: <id>)")
              sys.exit(1)

          # 2) 영역표 로드
          cfg_path = Path(".peers-team/areas.json")
          if not cfg_path.exists():
              print("::error::.peers-team/areas.json 이 없습니다.")
              sys.exit(1)
          areas = json.loads(cfg_path.read_text(encoding="utf-8")).get("areas", {})
          if area_name not in areas:
              print(f"::error::미등록 영역: {area_name} (허용: {', '.join(sorted(areas))})")
              sys.exit(1)

          globs = areas[area_name].get("scope_globs", [])

          # 3) 변경 파일 대조
          diff = subprocess.check_output(
              ["git", "diff", "--name-only", f"{os.environ['BASE_SHA']}..{os.environ['HEAD_SHA']}"],
              text=True,
          ).splitlines()

          def match_glob(path_str: str, pattern: str) -> bool:
              p = PurePosixPath(path_str)
              if pattern.endswith("/**"):
                  prefix = pattern[:-3].rstrip("/")
                  return path_str == prefix or path_str.startswith(prefix + "/")
              return p.match(pattern)

          violations = [f for f in diff if f and not any(match_glob(f, g) for g in globs)]
          if violations:
              print(f"::error::영역 '{area_name}' scope 밖 파일 변경 감지 ({len(violations)}건):")
              for v in violations:
                  print(f"  - {v}")
              print("조치: shared 영역으로 분리하거나 영역표 재승인이 필요합니다.")
              sys.exit(1)

          print(f"OK: area={area_name} task={task_id} fork={fork_id} files={len(diff)} (head={head_ref})")
          PY
```

### 체크 동작 규칙
- **PR 본문 필수 형식** (대표 에이전트 계약, `design.md` §6.1):
  ```text
  task_id: 01J...
  fork_id: fk_...
  area: docs
  ```
- **위반 시**: `teamd-area-check`가 exit 1로 실패 → GitHub Ruleset이 머지를 물리 차단 → `teamd`가 GitHub API로 실패와 위반 파일 목록을 감지해 `blocker` 스레드(`needs_human`)를 자동 개설.
- **2단계 브랜치(`task/<id> → area/<name>`)**: `area/<name>`을 base로 하는 PR에서도 동일하게 동작해 과제 PR 시점에 즉시 위반을 거른다.

---

## 4. GitHub Ruleset (`main` 보호) 적용 체크리스트

대상 저장소(`OWNER/REPO`)에 `gh`로 적용하거나 GitHub Settings → Rules → Rulesets에서 동일 설정을 켠다.

| 항목 | 설정값 |
|---|---|
| Target branch | `refs/heads/main` (선택: `refs/heads/area/*`도 강제 push 금지) |
| Direct push / Force push / Delete | **모두 금지** |
| Require pull request before merging | **활성**, Required approving reviews = **1**, Dismiss stale reviews = **활성** |
| Require status checks to pass | **활성** (Strict: up-to-date branch 권장) |
| Required check names | `ci-full`, `teamd-area-check` |
| Allow squash merging | **활성** (`dg merge-train`은 `--squash --delete-branch` 사용) |
| Pre-create label | `ci-full` 라벨 생성 (`gh label create ci-full -R OWNER/REPO`) |

### `gh` 적용 예시 명령 (실제 반영 시 대표 승인 후 실행)

```bash
# 1) ci-full 라벨 생성
gh label create ci-full --color 0E8A16 --description "Trigger full CI for merge-train" -R OWNER/REPO

# 2) main 보호 Ruleset 등록 (JSON 페이로드로 POST /repos/OWNER/REPO/rulesets)
gh api -X POST repos/OWNER/REPO/rulesets --input - <<'JSON'
{
  "name": "protect-main-peers-team",
  "target": "branch",
  "enforcement": "active",
  "conditions": { "ref_name": { "include": ["refs/heads/main"], "exclude": [] } },
  "rules": [
    { "type": "deletion" },
    { "type": "non_fast_forward" },
    {
      "type": "pull_request",
      "parameters": {
        "required_approving_review_count": 1,
        "dismiss_stale_reviews_on_push": true,
        "require_code_owner_review": false,
        "require_last_push_approval": false,
        "required_review_thread_resolution": false
      }
    },
    {
      "type": "required_status_checks",
      "parameters": {
        "strict_required_status_checks_policy": true,
        "required_status_checks": [
          { "context": "ci-full" },
          { "context": "teamd-area-check" }
        ]
      }
    }
  ]
}
JSON
```
