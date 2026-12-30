# peers-team Onboarding Playbook

This playbook turns the first successful install into a sustainable operating habit. It is organized by **role**, then by **Day-0 / Day-1 / Week-1 adoption milestones**.

Use it together with:

- [Quickstart](./quickstart.md) — first successful loopback run
- [MCP Guide](./mcp-guide.md) — agent client configuration and tool contracts
- [Deployment Guide](./deploy.md) — production relay/hub operations
- [Troubleshooting](./troubleshooting.md) — symptom-first diagnosis
- [Team Join](./team-join.md) — inviting team members and project-scoped access

---

## 1. Adoption path at a glance

```mermaid
flowchart LR
  A["Projects & Areas"] --> B["First Agent"]
  B --> C["CI Area Guard"]
  C --> D["ADR Decisions"]
  D --> E["Blind E2EE Relay"]
```

The order matters:

1. **Projects & Areas** define which repository and which file scopes agents may touch.
2. **First Agent** proves the task/heartbeat/evidence loop on a small reversible task.
3. **CI Area Guard** turns scope discipline into a GitHub-required check.
4. **ADR Decisions** make ambiguity and one-way-door risk explicit instead of chat folklore.
5. **Blind E2EE Relay** removes inbound-port/VPN friction for remote machines after the basic workflow is stable.

Do not start with a multi-machine fleet before one project, one approved area, and one verified task are healthy.

---

## 2. Role track A — Solo Developer (1 Mac)

### Goal

Use peers-team as a local control tower for one primary machine and one or more interactive AI clients.

### Best default architecture

```text
Mac
├── teamd on 127.0.0.1:8787
├── browser console
├── Claude Code / Codex / Cursor connected by zero-install MCP
└── optional peers-reporter only if unattended evidence watching is needed
```

### Day-0 — prove the loop locally

- [ ] Run the demo or a clean loopback `teamd` using [Quickstart](./quickstart.md).
- [ ] Verify `curl -fsS http://127.0.0.1:8787/health` returns `{"ok":true,"engine":"rust","version":"0.2.10"}`.
- [ ] Create or identify one project in `OWNER/REPO` form.
- [ ] Create one narrow area such as `docs` with non-overlapping `scope_globs`.
- [ ] Approve the area before creating implementation tasks.
- [ ] Connect one MCP client using the console-generated snippet.
- [ ] Verify `initialize` and `tools/list`; confirm 21 tools.
- [ ] Complete one reversible task, preferably documentation or a small test-only change.

Success signal: you can explain where the task is in the board, who holds its lease, and what evidence would be required for completion.

### Day-1 — make the workflow real

- [ ] Replace seed/demo data with a clean project database.
- [ ] Add `.peers-team/areas.json` to the target repository using the guide below.
- [ ] Create a small `docs` or `shared` task with explicit `task_id`, `fork_id`, and PR metadata conventions.
- [ ] Practice one `open_decision` for a harmless ambiguity so the human approval path is familiar before an emergency.
- [ ] Configure console auth if the service is reachable beyond loopback.

### Week-1 — harden without overbuilding

- [ ] Add required checks `ci-full` and `teamd-area-check` to the target repository.
- [ ] Use one consistent MCP client rather than configuring every client at once.
- [ ] Install `peers-reporter` only if you need unattended heartbeat/outbox/evidence scanning.
- [ ] Establish a backup habit for the SQLite database before upgrades.
- [ ] Review open ADRs and blocked tasks at least once.

### Solo anti-patterns

- Do not create one catch-all area with `**` or `**/*`; the server rejects overly broad globs and it defeats isolation.
- Do not treat `claim_task` as proof of completion. With a single agent nobody can check its work, so connect a second one on a different model with its own token, or close tasks yourself in the console.
- Do not expose a no-auth loopback demo to a LAN or public interface.

---

## 3. Role track B — Multi-Machine Power User (Mac + Linux + Windows)

### Goal

Coordinate heterogeneous devices while preserving offline tolerance and clear machine identity.

### Best default architecture

```text
Mac / Linux / Windows workers
├── optional zero-install MCP agents for interactive sessions
├── peers-reporter services for unattended devices
└── outbound-only connections to teamd or blind E2EE relay

teamd hub
├── SQLite WAL database
├── console + MCP + evidence endpoints
└── optional outbound relay uplink
```

### Day-0 — name devices before adding them

- [ ] Choose stable machine identities such as `mac-coder`, `linux-ci`, and `win-gpu`.
- [ ] Use one MCP token per machine/agent identity; do not share a token across machines.
- [ ] Install or configure the first reporter on one machine only.
- [ ] Confirm it appears in **⑥ 팀원·장치** and updates `last_seen_at`.

### Day-1 — add the second and third OS deliberately

- [ ] macOS: verify the user `launchd` service with `launchctl list | grep peers-team` or inspect the generated plist label.
- [ ] Linux: verify the user service with `systemctl --user status peers-team-reporter.service`.
- [ ] Windows: verify the logon task with `schtasks /query /tn PeersTeamReporter`.
- [ ] Confirm offline behavior by stopping network access briefly, generating/reporting evidence if applicable, then watching outbox flush after recovery.
- [ ] Document which machine is allowed to implement, which machine verifies, and which machine is only a reporter.

### Week-1 — introduce relay only after direct mode is understood

- [ ] Deploy or identify `wss://relay.example.com` using [the deployment guide](./deploy.md).
- [ ] Start `teamd` with `--relay-url` and `--relay-key-file`.
- [ ] Copy the startup `host_id` and `sign_pub` exactly.
- [ ] Configure reporters with `--relay-url`, `--relay-host-id`, and `--relay-host-pub`.
- [ ] Verify no inbound port is opened on worker machines.
- [ ] Keep generic MCP clients on ordinary HTTPS MCP unless they are relay-aware; do not paste a `wss://` relay URL into a generic MCP client field.

### Multi-machine anti-patterns

- Do not reuse one display name for multiple physical machines.
- Do not verify code on the same model family and same device when independent verification is required.
- Do not confuse `PEERS_HOST_ID` (reporter peer identity used by `scripts/run-reporter.sh`) with `PEERS_RELAY_HOST_ID`/`PEERS_RELAY_HOST_PUB` (pinned teamd relay identity).

---

## 4. Role track C — Team Lead / Ops Admin

### Goal

Operate peers-team as a governed multi-project control plane with auditable approval, CI enforcement, backup, and rollback.

### Day-0 — establish governance objects

- [ ] Register each repository as a project in `OWNER/REPO` format.
- [ ] Define areas with stable IDs, non-overlapping globs, branch mode, and owner device.
- [ ] Approve areas only after a human reviews scope boundaries.
- [ ] Decide which priority/status combinations are allowed to bypass nothing — in particular, P0 does not bypass evidence or one-way-door review.
- [ ] Configure console auth (`password`, `cloudflare`, or `both`) before exposing the UI outside loopback.

### Day-1 — enforce area discipline in CI

- [ ] Commit `.peers-team/areas.json` in the target repository.
- [ ] Add `ci-full` and `teamd-area-check` required checks using [the CI blueprint](./ci-blueprint.md).
- [ ] Require PR metadata lines `task_id`, `fork_id`, and `area` in the target repository.
- [ ] Protect `main` from direct pushes and force pushes; require review and strict status checks.
- [ ] Test one deliberate out-of-scope PR in a disposable branch and confirm `teamd-area-check` fails.

### Week-1 — operate as production infrastructure

- [ ] Put SQLite backup and evidence directory backup on a schedule.
- [ ] Practice the zero-downtime upgrade/rollback procedure in [the deployment guide](./deploy.md#zero-downtime-upgrade-and-atomic-rollback).
- [ ] Deploy the blind E2EE relay with pinned host identity and documented rollback.
- [ ] Review device inventory, rotate/revoke stale tokens, and remove unused installers.
- [ ] Establish a weekly ADR review: unresolved `needs_human`, repeated `rework`, and evidence rejection reasons.
- [ ] Document who may approve areas, who may merge one-way-door work, and who may rotate production credentials.

### Ops anti-patterns

- Do not let GitHub branch protection rely only on social convention; required checks must physically block merges.
- Do not bypass Cloudflare Access for the whole host just to make `/mcp` work.
- Do not upgrade without a restorable SQLite backup and a tested symlink rollback path.

---

## 5. Day-0 / Day-1 / Week-1 adoption checklist

### Day-0 — first proof

| Milestone | Minimum proof | Owner |
|---|---|---|
| Projects & Areas | One project exists; at least one approved non-overlapping area exists | Operator |
| First Agent | MCP `initialize` + `tools/list` succeeds with 21 tools | Agent operator |
| First Task | One task is claimed and heartbeated | Agent |
| Evidence Path | One independent evidence payload shape is understood or tested in demo | Verifier |
| Safety | Auth boundary and demo-vs-production difference are understood | Human |

### Day-1 — repository integration

| Milestone | Minimum proof | Owner |
|---|---|---|
| Projects & Areas | `.peers-team/areas.json` committed in target repo | Team lead |
| CI Area Guard | `teamd-area-check` fails an intentionally out-of-scope test PR | Team lead |
| ADR Decisions | One decision card is opened, answered, and resolved | Human + agent |
| Reporter | At least one machine survives restart/logon and reconnects | Device owner |
| Backup | Database backup file is produced once and restore location is known | Ops |

### Week-1 — steady-state operations

| Milestone | Minimum proof | Owner |
|---|---|---|
| CI Area Guard | `ci-full` + `teamd-area-check` are required checks on `main` | Team lead |
| ADR Decisions | No stale `needs_human` cards without owner/next action | Team lead |
| Blind E2EE Relay | Reporter delivery succeeds through outbound-only relay path | Ops |
| Upgrade Safety | Symlink rollback rehearsal completed on non-production copy | Ops |
| Token Hygiene | Unused devices revoked; tokens not committed or shared | Ops |

---

## 6. `.peers-team/areas.json` authoring guide

### Purpose

`.peers-team/areas.json` is the **repository-committed snapshot** of approved area ownership. GitHub Actions can enforce it without needing live access to teamd. The teamd database remains the operational control-plane state; the JSON file is the portable CI contract.

### Minimal CI contract

```json
{
  "schema": 1,
  "project": "example-repo",
  "areas": {
    "shared": {
      "branch": "area/shared",
      "scope_globs": [".github/**", ".peers-team/**", "schemas/**"]
    },
    "api": {
      "branch": "area/api",
      "scope_globs": ["src/api/**", "tests/api/**"],
      "merge_order": ["shared"]
    },
    "web": {
      "branch": "area/web",
      "scope_globs": ["src/web/**", "tests/web/**"],
      "merge_order": ["shared", "api"]
    },
    "docs": {
      "branch": "area/docs",
      "scope_globs": ["README*.md", "docs/**"]
    }
  }
}
```

The reference `teamd-area-check` implementation reads `areas.<name>.scope_globs`; extra keys such as `merge_order` are preserved as documentation/operational metadata and ignored by that particular CI script. Do not treat the JSON snapshot as a replacement for human approval or the teamd runtime database.

### Field rules

| Field | Rule | Practical guidance |
|---|---|---|
| `schema` | integer schema marker | keep `1` unless the repository contract is deliberately migrated |
| `project` | project identifier | match the teamd project ID where possible |
| `areas` | object keyed by area name | keep keys stable; do not rename casually |
| `branch` | long-lived integration branch for the area | normally `area/<name>` |
| `scope_globs` | list of allowed path globs | narrow, explicit, non-overlapping |
| `merge_order` | optional list of prerequisite area IDs/names | use stable IDs; list prerequisites in merge order |

### Glob authoring rules

Good examples:

```json
["src/api/**", "tests/api/**"]
```

```json
["README.md", "README.ko.md", "docs/**"]
```

```json
[".github/workflows/ci.yml", ".peers-team/**"]
```

Avoid:

```json
["**"]
```

```json
["**/*"]
```

```json
["src/**"]
```

Why: overly broad patterns make every parallel agent collision invisible. The teamd area creation path rejects `*`, `**`, and `**/*` as overly broad, and statically rejects obvious overlap between existing and new area globs.

Practical rules:

1. Prefer directory prefixes (`src/api/**`) over broad extension patterns (`**/*.rs`).
2. Put shared workflows and metadata in an explicit `shared` or `infra` area.
3. Do not let two areas both match the same file. If overlap is unavoidable, split the file or create a narrower shared area.
4. Treat generated files, lockfiles, and migration files deliberately; they often need `shared`, not an implementation area.
5. Include test paths near the implementation area when they change together.

### `merge_order` and dependency chains

In teamd's operational model, `merge_order` is a JSON list of prerequisite areas. Read it as:

```text
merge_order: ["shared", "api"]  →  merge shared first, then api, then this area
```

Example chain:

```text
shared → api → web
```

Corresponding metadata:

```json
"api": {"merge_order": ["shared"]},
"web": {"merge_order": ["shared", "api"]}
```

Authoring rules:

- Use stable explicit area IDs/names such as `shared`, `api`, `web`; do not rely on generated opaque IDs in hand-authored files.
- Keep chains acyclic. `api` cannot depend on `web` if `web` depends on `api`.
- Keep the list complete enough for merge ordering. If `web` needs both `shared` and `api`, list both.
- Do not confuse area dependency ordering with task-level `depends_on`; area order controls integration sequencing, task dependencies control work readiness.
- After a prerequisite area merges, expect dependent areas to show drift/behind state until rebased or synchronized.

### Violation prevention loop

1. Agent claims a task in exactly one area.
2. PR body contains metadata:
   ```text
   task_id: <TASK_ID>
   fork_id: <FORK_ID>
   area: <AREA_NAME>
   ```
3. `teamd-area-check` diffs `BASE_SHA..HEAD_SHA` and matches every changed file against the area's `scope_globs`.
4. Out-of-scope files fail the required check before merge.
5. The correct resolution is one of:
   - move the out-of-scope change into a separate area/task PR;
   - ask for a human area re-approval if ownership truly changed;
   - create/update a `shared` area through a decision card.
6. Never “fix” a violation by broadening the area to `**`.

---

## 7. ADR decision operating model

Use an ADR decision card when:

- requirements are ambiguous or contradictory;
- the implementation must cross an approved area boundary;
- a change affects production deployment, migration, deletion, payment/refund, security policy, or another one-way door;
- evidence verification fails repeatedly and a human must choose rework direction.

A good decision card contains:

```text
Decision needed: approve / revise / cancel
Context: what changed and why
Risk: blast radius + whether the door is one-way
Options: smallest safe alternatives
Evidence: commands already run and artifacts available
Deadline/blocker: what cannot proceed until answered
```

The agent should call `check_decisions` before resuming blocked work. A human answer in chat is not automatically an auditable ADR unless it is recorded in the decision thread.

---

## 8. Privacy & Security FAQ

### Does teamd require an external database or SaaS control plane?

No. The core `teamd` server uses a local SQLite database in WAL mode. The embedded console is served by the same binary. Back up the SQLite database and evidence directory like other production state.

### Does the embedded console use external CDNs?

No. `web/team.html` is embedded in `teamd` and is designed to run without external CDN dependencies. This reduces supply-chain and offline-operation risk.

### Can the blind relay read task contents or evidence payloads?

The relay is designed as a **blind** transport: it routes opaque/encrypted frames and does not need plaintext task, code, or evidence content to operate. Treat this as an architectural boundary, not a reason to expose tokens in plaintext elsewhere.

### Does using the relay require opening inbound ports?

No. Host and reporter/client sides initiate outbound WebSocket connections. You do not need router port forwarding, inbound firewall openings, or a VPN client for the relay path.

### Is the relay host identity secret?

`host_id` and `sign_pub` are public pinning material, not passwords. The private relay host key file must remain private and persistent. Device Bearer tokens and enrollment codes remain secrets even though relay identity values can be shared with clients.

### Are device tokens stored in plaintext?

No. teamd stores SHA-256 token hashes. Raw device tokens are shown only at creation/rotation. Enrollment codes are also stored hashed and are single-use/expiring.

### Is no-auth mode safe?

Only for loopback development/demo use. If the console or APIs are reachable by other machines, use `password`, `cloudflare`, or `both`, keep `/mcp` Bearer-authenticated, and do not expose a seeded/resettable demo database.

### Does Cloudflare Access replace device Bearer tokens?

No. Cloudflare Access is an edge/human-console control. `/mcp` machine access still needs device Bearer authorization at teamd. A correct deployment can use both layers without conflating them.

---

## 9. Bilingual glossary (EN + KO)

| Term | English meaning | 한국어 의미 |
|---|---|---|
| **Area** | A named ownership boundary with approved `scope_globs` and an integration branch. | **영역** — 승인된 파일 경로 범위(`scope_globs`)와 통합 브랜치를 가진 작업 소유 경계. |
| **Lease** | A time-bound task execution claim that must be refreshed by heartbeat; expiry lets the watchdog recover the task. | **리스** — 하트비트로 갱신해야 하는 시간 제한 작업 점유권. 만료되면 워치독이 작업을 회수합니다. |
| **Evidence** | Structured verifier output binding task, fork, commit, commands, artifacts, model identity, telemetry, and merge risk. | **증거** — 작업·포크·커밋·검증 명령·산출물·모델·비용/시간·머지 위험을 묶은 검증 결과 묶음. |
| **ADR** | Architecture/approval decision record; the auditable human decision thread rather than an informal chat answer. | **ADR(아키텍처 결정 기록)** — 채팅 발언이 아니라 추적 가능한 결정 스레드에 남는 사람 승인/설계 결론. |
| **One-way Door** | A difficult-to-reverse action such as production migration, deletion, payment/refund, or security policy change. | **일방통행문** — 되돌리기 어려운 변경. 운영 배포, 삭제, 마이그레이션, 결제/환불, 보안 정책 변경 등이 해당합니다. |
| **Blind E2EE Relay** | Outbound-only relay that forwards opaque/end-to-end-encrypted frames without plaintext access. | **블라인드 E2EE 릴레이** — 양쪽이 아웃바운드로 접속하고, 릴레이는 평문을 보지 않고 암호문/불투명 프레임만 전달하는 중계기입니다. |
| **Outbox** | Reporter-local atomic retry queue for heartbeat/evidence delivery when the network or hub is unavailable. | **아웃박스** — 네트워크/허브 장애 동안 리포터가 보고를 안전하게 보관했다가 다시 보내는 로컬 원자적 대기열입니다. |
| **WakeWatch** | Sleep/wake and network-change recovery behavior that probes/reconnects quickly after visibility, pageshow, online, or clock-jump events. | **웨이크워치** — 노트북 절전 복귀, 네트워크 복구, 시계 점프를 감지해 연결을 빠르게 다시 확인하는 재연결 메커니즘입니다. |

---

## 10. Graduation criteria

You are ready to scale beyond the first setup when all of these are true:

- [ ] At least one project has approved non-overlapping areas.
- [ ] An MCP agent can complete `initialize`, `next_task`, `claim_task`, and `heartbeat` without operator intervention.
- [ ] Evidence is independent and includes commands, artifacts, merge danger, and model identity.
- [ ] `teamd-area-check` physically blocks an out-of-scope PR.
- [ ] One ADR has been opened and resolved through the console/thread workflow.
- [ ] Production auth is enabled if anything is reachable outside loopback.
- [ ] Database backup and rollback have been rehearsed.
- [ ] Relay use, if enabled, is pinned with the correct `host_id`/`sign_pub` and no inbound worker ports.

---

## Documentation Hub

[README](../README.md) · [Quickstart](./quickstart.md) · [MCP Guide](./mcp-guide.md) · [Onboarding](./onboarding.md) · [Deploy](./deploy.md) · [Troubleshooting](./troubleshooting.md) · [Korean README](../README.ko.md)
