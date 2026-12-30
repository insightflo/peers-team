# peers-team 5-Minute Quickstart

This walkthrough takes a first-time operator from **empty terminal → running console → verified MCP agent → first task workflow**. It uses the seeded demo so you can inspect every tab without touching a production repository.

> **Timebox:** about 5 minutes after Git, Rust, and `curl` are installed. The first Rust build can take longer on a cold machine.
>
> **Safety:** the demo runs on loopback (`127.0.0.1:8788`) and uses a temporary per-user database that is deleted automatically on exit. Do not use `--seed` for production.

## What you will have at the end

```mermaid
flowchart LR
  A["Demo teamd console"] --> B["Health + pt verified"]
  B --> C["MCP device token"]
  C --> D["initialize + tools/list verified"]
  D --> E["First task claimed"]
  E --> F["Evidence/decision path understood"]
```

- A running `teamd` console at `http://127.0.0.1:8788/`
- A verified JSON health response
- A zero-install MCP device token
- A successful MCP `initialize` handshake
- A first task candidate from `next_task`
- A clear next step for reporter installation and production setup

---

## 0. Prerequisites

Required:

- macOS or Linux shell for the demo script
- Git
- Rust stable toolchain (`cargo`)
- `curl`
- Python 3 for readable JSON extraction in the examples
- For Linux prebuilt binaries (`linux-x86_64`, `linux-aarch64`): **GLIBC 2.34+** (e.g., Ubuntu 22.04+, Debian 12+, RHEL/AlmaLinux 9+)

Check the tools:

```bash
git --version && cargo --version && curl --version | head -n 1 && python3 --version
```

Expected output checkpoint: each command prints a version line. If `cargo` is missing, install Rust first; do not continue with a partial shell environment.

Clone and enter the repository:

```bash
git clone https://github.com/insightflo/peers-team.git
cd peers-team
```

Expected output checkpoint: `git clone` ends with `done.` or prints no error, and `pwd` ends in `/peers-team`.

---

## 1. Start the seeded demo hub

```bash
./scripts/run-demo.sh
```

Expected output checkpoint:

```text
============================================================
 peers-team demo playground is ready
 Console:   http://127.0.0.1:8788/
 Health:    http://127.0.0.1:8788/health
 Temp DB:   <TMPDIR>/peers-team-demo-<uid>/demo-playground.db (deleted automatically on exit)
============================================================
```

Keep this terminal open. The script builds missing release binaries on first run, prepares a separate demo database, and starts `teamd` on port `8788`.

Open the console:

```text
http://127.0.0.1:8788/
```

Visible success check: you see the 7-tab console, including `0 포트폴리오`, `① 목표·WBS`, `② 할일 보드`, `③ 영역·브랜치`, `④ PR·배포`, `⑤ 결정·논의`, and `⑥ 팀원·장치`.

---

## 2. Verify the API and CLI surface

In a second terminal, set the demo URL:

```bash
export TEAMD_URL="http://127.0.0.1:8788"
```

Expected output checkpoint: no output; this only sets a shell variable.

Check the health endpoint:

```bash
curl -fsS "$TEAMD_URL/health"
```

Expected output checkpoint:

```json
{"ok":true,"engine":"rust","version":"0.2.10"}
```

Check the `pt` operator CLI summary:

```bash
./scripts/pt --url "$TEAMD_URL" status
```

Expected output checkpoint: a human-readable summary with project, task, device, and inbox sections. Exact counts depend on the seed data.

Check the project and area lists:

```bash
./scripts/pt --url "$TEAMD_URL" projects
./scripts/pt --url "$TEAMD_URL" areas
```

Expected output checkpoint: at least one seeded project and multiple approved/unapproved areas are printed. If the tables are empty, the demo database was not seeded; stop and inspect the first terminal for startup errors.

---

## 3. Connect the first agent

The fastest first connection is **Zero-Install MCP**: no daemon, no service manager, no inbound port.

### Option A — use the console (recommended for humans)

1. Open tab **⑥ 팀원·장치**.
2. Click **+ 새 장치 연결**.
3. Stay on **무설치 MCP 연결 (권장)**.
4. Optionally enter an agent/device name such as `quickstart-mcp`.
5. Keep the teamd URL as `http://127.0.0.1:8788` for this local demo.
6. Click **무설치 MCP 키 발급 & 1줄 설정 생성**.
7. Copy the **Claude Code**, **Codex / Cursor**, or **범용 JSON** snippet.
8. Run the displayed **1줄 연결 테스트 (curl)**.

Visible success check: the modal shows **무설치 MCP 키 발급됨**, **도구 21종 활성**, an endpoint ending in `/mcp`, and a SHA-256 fingerprint.

### Option B — issue the same token with `curl`

This is useful for terminals and automation. In the demo's default no-auth loopback mode:

```bash
MCP_ISSUE_JSON="$(curl -fsS -X POST "$TEAMD_URL/api/devices/mcp-token" \
  -H 'Content-Type: application/json' \
  -d '{"display_name":"quickstart-mcp","teamd_url":"http://127.0.0.1:8788"}')"
export DEVICE_TOKEN="$(printf '%s' "$MCP_ISSUE_JSON" | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')"
printf '%s\n' "$MCP_ISSUE_JSON" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d["host_id"]); print(d["mcp_url"]); print(len(d.get("tools", [])))'
```

Expected output checkpoint:

```text
mcp-quickstart-mcp-1a2b
http://127.0.0.1:8788/mcp
21
```

The four characters at the end of the host ID differ for every token. The token itself is intentionally not echoed here. It is shown only once in the issuance response; store it in your MCP client configuration or a local secret manager.

---

## 4. Verify the MCP handshake

Run a raw JSON-RPC `initialize` request:

```bash
curl -fsS -X POST "$TEAMD_URL/mcp" \
  -H "Authorization: Bearer $DEVICE_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"quickstart-curl","version":"0.1.0"}}}'
```

Expected output checkpoint: one JSON line containing:

```json
{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","serverInfo":{"name":"peers-team","version":"0.2.10"}}}
```

The response may contain additional fields such as `capabilities` and `instructions`; that is normal.

List the exposed tools:

```bash
curl -fsS -X POST "$TEAMD_URL/mcp" \
  -H "Authorization: Bearer $DEVICE_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
  | python3 -c 'import json,sys; d=json.load(sys.stdin); print("\n".join(t["name"] for t in d["result"]["tools"]))'
```

Expected output checkpoint:

```text
team_overview
list_tasks
next_task
claim_task
create_task
update_task
log_task_entry
get_task_timeline
list_area_commits
update_area
update_project
list_project_members
assign_project_member
heartbeat
submit_evidence
open_decision
update_decision
check_decisions
ask_user_question
gateway_list_connections
gateway_call_tool
```

If you receive HTML instead of JSON, a reverse proxy or Cloudflare Access policy is intercepting `/mcp`; use the exact checks in [the MCP guide](./mcp-guide.md#cloudflare-access-and-mcp-bearer-bypass).

The default catalog contains these 21 tools:

| Tool | First-use meaning |
|---|---|
| `team_overview` | Current project, milestone, task KPI, and waiting-decision summary. |
| `list_tasks` | Task list filtered by project, milestone, area, or status, including detail fields. |
| `next_task` | What you can work on now, what still waits, open inbox items, and recent resolved ADRs. |
| `claim_task` | Take a task as its owner, or report a status change. |
| `create_task` | Create a task with description, spec/issue links, and acceptance criteria. |
| `update_task` | Update task details and check acceptance criteria. |
| `log_task_entry` | Append a worklog, comment, blocker, or decision to the task timeline. |
| `get_task_timeline` | Read the unified worklog, audit, decision, and evidence timeline. |
| `list_area_commits` | Inspect area branch commits, PR file changes, and CI checks. |
| `update_area` | Update an area description, scope globs, or owner so humans understand the boundary. |
| `update_project` | Update a project's description, portfolio summary, or deploy URL. |
| `list_project_members` | Read the project-scoped participant and ownership roster. |
| `assign_project_member` | Assign or remove a project participant role and owned areas. |
| `heartbeat` | Refresh device/agent liveness and the active task lease. |
| `submit_evidence` | Submit independent verification evidence. |
| `open_decision` | Open a human decision, risk, blocker, agreement, or note card. |
| `update_decision` | Update decision status, question/context/options, effects, or external waiting state. |
| `check_decisions` | Check inbox items and human decision/question answers. |
| `ask_user_question` | Send the human a structured question card and wait for an answer. |
| `gateway_list_connections` | List central MCP gateway connections and ACL summaries. |
| `gateway_call_tool` | Call an upstream MCP tool through the gateway after ACL checks. |

### Compact catalog mode (`compact_tools=1`)

Clients with a small tool-use context can use `<TEAM_URL>/mcp?compact_tools=1` as the endpoint or send the `X-MCP-Compact-Tools: 1` header. In that mode `tools/list` exposes only two meta-tools:

- `team_search_tools` — search the 21-tool catalog and optionally include input schemas.
- `team_call_tool` — invoke one catalog tool by exact name with a JSON `arguments` object.

```json
{"name":"team_search_tools","arguments":{"query":"task timeline","include_schemas":true}}
```

```json
{"name":"team_call_tool","arguments":{"name":"get_task_timeline","arguments":{"task_id":"<TASK_ID>","limit":20}}}
```

### Concise examples for the WBS, branch, and roster tools

These seven tools populate the revamped dashboard detail surfaces. Replace placeholders such as `<TASK_ID>` and `<MEMBER_OR_PEER>` with real values returned by the server.

`create_task`:

```json
{"name":"create_task","arguments":{"title":"Update onboarding docs","area_id":"docs","priority":"P1","description":"Synchronize quickstart and onboarding copy.","spec_path":"docs/quickstart.md","spec_url":"https://example.com/specs/mcp-uxi","issue_url":"https://github.com/org/repo/issues/123","issue_number":123,"acceptance_criteria":[{"text":"21 tools documented","done":false},{"text":"Gates pass","done":false}]}}
```

`update_task`:

```json
{"name":"update_task","arguments":{"task_id":"<TASK_ID>","description":"Updated scope after review.","acceptance_criteria":[{"text":"21 tools documented","done":true},{"text":"Gates pass","done":false}]}}
```

`log_task_entry`:

```json
{"name":"log_task_entry","arguments":{"task_id":"<TASK_ID>","entry_kind":"worklog","body":"Implemented the docs sync and started verification.","evidence_ref":"artifacts/onboarding-gate.log","mentions":["docs-ui"]}}
```

`get_task_timeline`:

```json
{"name":"get_task_timeline","arguments":{"task_id":"<TASK_ID>","entry_kind":"all","limit":20}}
```

`list_area_commits`:

```json
{"name":"list_area_commits","arguments":{"area_id":"docs","limit":5}}
```

`list_project_members`:

```json
{"name":"list_project_members","arguments":{}}
```

`assign_project_member`:

```json
{"name":"assign_project_member","arguments":{"peer_id":"<MEMBER_OR_PEER>","project_role":"implementer","owned_area_ids":["docs"],"notes":"Owns MCP documentation and onboarding copy."}}
```

Use `assign_project_member` only for the project roster shown under **⑥ 팀원·장치 → 프로젝트 참여자·담당**; it does not revoke or replace the underlying device token.

---

## 5. Pick up the first task

Every open task of the sample project either has an owner or waits for a blocked one, so add one that is free:

```bash
./scripts/pt --url "$TEAMD_URL" task add "Try the quickstart" --area docs --priority P2 \
  --desc "Practice task" --criteria "Claimed once"
```

Expected output checkpoint: `Created task: T-… [queued] area=docs`.

Ask the server for the next eligible task:

```bash
curl -fsS -X POST "$TEAMD_URL/mcp" \
  -H "Authorization: Bearer $DEVICE_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"next_task","arguments":{}}}'
```

Expected output checkpoint: the JSON-RPC response contains `result.content[0].text`, and inside that text is a serialized result with `caller`, `actionable_tasks`, `actionable_total`, `waiting_tasks`, `open_inbox`, and `recent_resolved_adrs`. Your task is in `actionable_tasks`, with fields such as `task_id`, `title`, `status`, `area_id`, and `priority`. `waiting_tasks` names the tasks that cannot start yet and what they wait for.

For a CLI-first view, compare the board:

```bash
./scripts/pt --url "$TEAMD_URL" status
```

Expected output checkpoint: task counts match the board you see in the console, although individual statuses can change if an agent is actively working.

### Claim a task safely

Replace `<TASK_ID>` with the ID returned by `next_task`:

```bash
curl -fsS -X POST "$TEAMD_URL/mcp" \
  -H "Authorization: Bearer $DEVICE_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"claim_task","arguments":{"task_id":"<TASK_ID>"}}}'
```

Expected output checkpoint: the embedded task payload shows your device as `assignee_id` and the status `running`. The task is yours for 60 minutes, and each `heartbeat` with its `task_id` starts the 60 minutes again. If another agent holds the task, or it waits for another task or for a person to approve its area, you get an error that says so; run `next_task` again.

---

## 6. Understand the implementation loop

Do not treat a claim as permission to merge anything. The expected autonomous loop is:

```text
team_overview / next_task / list_project_members
  → assign_project_member if the agent is not yet on the project roster
  → create_task / update_task to enrich description, spec/issue links, and acceptance criteria
  → claim_task → implement in the claimed area → heartbeat while working
  → log_task_entry for progress, blockers, and decisions; get_task_timeline to re-read context
  → list_area_commits for branch, PR, and CI state
  → open_decision or ask_user_question for ambiguity or one-way-door risk
  → claim_task with status "verifying" when the work is ready
  → submit_evidence through an independent verifier
  → done after the merge, or closed by a person in the console
  → check_decisions / console review
```

The important boundaries are:

- `claim_task` creates a lease; it does not prove correctness, and it cannot set `verified` or `done`.
- `heartbeat` with the `task_id` keeps the lease while work is active. Without one for 60 minutes, the task goes back to the queue for another agent.
- `create_task` and `update_task` feed **① 목표·WBS** and **② 할일 보드** with descriptions, spec/issue links, and acceptance criteria.
- `log_task_entry` and `get_task_timeline` keep progress, blockers, decisions, audits, and evidence in one task timeline.
- `list_area_commits` feeds **③ 영역·브랜치** and the **④ PR·배포** pipeline with current branch, PR-file, and CI state.
- `list_project_members` and `assign_project_member` maintain the **⑥ 팀원·장치 → 프로젝트 참여자·담당** roster separately from raw connected devices.
- `submit_evidence` is the verification handoff, not a self-declared “done” button.
- `open_decision` or `ask_user_question` is mandatory for ambiguous scope, production deployment, payment/refund, deletion, migration, security, or other one-way-door changes.
- `check_decisions` tells the agent whether a human answered, asked for revision, or closed the card.

Starter prompts and full argument schemas are in [the MCP guide](./mcp-guide.md).

---

## 7. Optional: install a persistent reporter

Use this only after the MCP loop is clear. A reporter is for unattended machines, offline outbox replay, and automatic evidence watching.

1. Open **⑥ 팀원·장치 → + 새 장치 연결**.
2. Select **설치형 리포터 (무인 상시·Outbox)**.
3. Choose **macOS**, **Linux / A1**, or **Windows**.
4. Click **1회용 연결 코드 발급 & 설치 파일 준비**.
5. Copy either the installer download or the one-line command onto the target machine.

macOS/Linux command shape:

```bash
curl -fsSL "<TEAM_URL>/api/devices/installer?os=macos&code=<ONE_TIME_CODE>&teamd_url=<TEAM_URL>" | bash
```

Windows PowerShell command shape:

```powershell
irm "<TEAM_URL>/api/devices/installer?os=windows&code=<ONE_TIME_CODE>&teamd_url=<TEAM_URL>" | iex
```

Expected output checkpoint on macOS/Linux:

```text
[peers-team] Installed and started peers-reporter for host_id='<your-host>'.
```

Expected output checkpoint on Windows:

```text
[peers-team] Installed and started PeersTeamReporter for host_id='<your-host>'.
```

On Linux the reporter runs as a user service, which stops when that user logs out. On a server, run `sudo loginctl enable-linger "$(id -un)"` once so that it keeps running.

The enrollment code expires and is single-use. If it expires, revoke/reissue it from the console instead of reusing a copied URL.

---

## 8. Stop or reset the demo safely

Stop the demo terminal with `Ctrl+C`. This stops the local process; it does not need a destructive cleanup step.

The demo database is separate from production data. To create a fresh playground, use the console's demo reset action only in the local no-auth demo context, or remove the demo database file after the server is stopped. Production databases must not be reset this way.

---

## First commands cheat-sheet

After putting `scripts/pt` on your `PATH` as `pt` — or while prefixing these commands with `./scripts/pt` inside the repository checkout:

```bash
pt status                 # overall project/task/device/inbox summary
pt projects               # registered repositories
pt areas                  # branch ownership areas for the selected project
pt areas --commits --area docs --limit 5   # area commits, PR file changes, and CI checks
pt devices --project "<PROJECT_ID>"        # devices participating in one project
pt roster list --project "<PROJECT_ID>"    # project participant/owner roster
pt roster add "<MEMBER_OR_PEER>" --project "<PROJECT_ID>" --role implementer --areas docs
pt task add "Title" --area docs --priority P1 \
  --desc "Scope, exclusions, and completion notes" \
  --spec-path docs/specs/docs.md \
  --spec-url "https://example.com/spec" \
  --issue-url "https://github.com/org/repo/issues/123" \
  --issue-number 123 \
  --criteria "Gates pass" --criteria "Docs links resolve"
pt task update "<TASK_ID>" --check 1       # mark an acceptance criterion done
pt task log "<TASK_ID>" "Progress note" --kind worklog
pt task timeline "<TASK_ID>" --kind all --limit 20
pt access session                          # inspect the current sign-in/access session
pt gateway list                            # list central MCP gateway connections/ACL summary
scripts/peers-doctor.sh --json   # JSON self-diagnostics for health, auth, relay, and outbox
```

Useful `pt` environment variables:

```bash
export TEAMD_URL="http://127.0.0.1:8788"
export TEAMD_PROJECT="<project-id>"   # optional project selection
export TEAMD_ACTOR="<actor-name>"     # optional audit actor label
```

---

## Demo mode vs production mode

| Topic | Demo (`--seed`) | Production |
|---|---|---|
| Purpose | Explore UI and practice the workflow | Coordinate real repositories and agents |
| Database | Pre-populated sample data | Starts clean; no seed data |
| Bind address | Loopback by default | Put behind authentication and controlled networking |
| Reset | Demo reset is for local experimentation | Do not reset a live database; use backup/rollback runbooks |
| Auth | Often `none` on loopback | Use `password`, `cloudflare`, or `both` outside loopback |

The console blocks the demo reset action outside the local no-auth demo context. Treat `/api/dev/reset-seed` as development-only. For production, start `teamd` **without** `--seed` and follow [the deployment guide](./deploy.md).

---

## Troubleshooting in 60 seconds

1. `curl: (7) Failed to connect` → the demo terminal is stopped or the port differs; rerun `./scripts/run-demo.sh` and verify `curl -fsS "$TEAMD_URL/health"`.
2. HTML instead of JSON from `/mcp` → a proxy login page is intercepting the endpoint; see [Troubleshooting](./troubleshooting.md) and [Cloudflare Access checks](./mcp-guide.md#cloudflare-access-and-mcp-bearer-bypass).
3. `401 Invalid or revoked device token` → the token was rotated/revoked or copied with whitespace; rotate it via `POST /api/devices/<host_id>/rotate-token` (calling `POST /api/devices/mcp-token` with an already-registered `host_id` returns HTTP `409 Conflict` unless unregistered first).
4. No task from `next_task` → the queue is empty, another agent holds the tasks, or they wait for other tasks (see `waiting_tasks`); add one as in [step 5](#5-pick-up-the-first-task) or inspect `pt status` and the console board.
5. Reporter never appears → check the OS service (`launchctl`, `systemctl --user`, or `schtasks`) and then use [the symptom-first guide](./troubleshooting.md).

---

## Documentation Hub

[README](../README.md) · [Quickstart](./quickstart.md) · [MCP Guide](./mcp-guide.md) · [Onboarding](./onboarding.md) · [Deploy](./deploy.md) · [Troubleshooting](./troubleshooting.md) · [Korean README](../README.ko.md)
