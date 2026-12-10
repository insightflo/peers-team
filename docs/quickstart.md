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
{"ok":true,"engine":"rust","version":"0.2.0"}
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

Visible success check: the modal shows **무설치 MCP 키 발급됨**, **도구 8종 활성**, an endpoint ending in `/mcp`, and a SHA-256 fingerprint.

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
mcp-quickstart-mcp
http://127.0.0.1:8788/mcp
8
```

The exact host ID can differ if the display name is already present or normalized. The token itself is intentionally not echoed here. It is shown only once in the issuance response; store it in your MCP client configuration or a local secret manager.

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
{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","serverInfo":{"name":"peers-team","version":"0.2.0"}}}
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
heartbeat
submit_evidence
open_decision
check_decisions
```

If you receive HTML instead of JSON, a reverse proxy or Cloudflare Access policy is intercepting `/mcp`; use the exact checks in [the MCP guide](./mcp-guide.md#cloudflare-access-and-mcp-bearer-bypass).

---

## 5. Pick up the first task

Ask the server for the next eligible task:

```bash
curl -fsS -X POST "$TEAMD_URL/mcp" \
  -H "Authorization: Bearer $DEVICE_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"next_task","arguments":{}}}'
```

Expected output checkpoint: the JSON-RPC response contains `result.content[0].text`, and inside that text is a serialized task object with fields such as `task_id`, `title`, `status`, `area_id`, and `priority`. If the seeded queue is empty, the embedded payload contains `"task": null` and a message explaining that no eligible task is available.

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

Expected output checkpoint: the embedded task payload shows the task assigned to the MCP device/member and moved into `in_progress` or `assigned`, depending on whether it required verification. If another worker already holds the lease, you receive a conflict-style error instead; run `next_task` again rather than force-claiming.

---

## 6. Understand the implementation loop

Do not treat a claim as permission to merge anything. The expected autonomous loop is:

```text
next_task → claim_task → implement in the claimed area → heartbeat while working
  → open_decision for ambiguity or one-way-door risk
  → submit_evidence through an independent verifier
  → check_decisions / console review
```

The important boundaries are:

- `claim_task` creates a lease; it does not prove correctness.
- `heartbeat` keeps the lease fresh while work is active.
- `submit_evidence` is the verification handoff, not a self-declared “done” button.
- `open_decision` is mandatory for ambiguous scope, production deployment, payment/refund, deletion, migration, security, or other one-way-door changes.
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

The enrollment code expires and is single-use. If it expires, revoke/reissue it from the console instead of reusing a copied URL.

---

## 8. Stop or reset the demo safely

Stop the demo terminal with `Ctrl+C`. This stops the local process; it does not need a destructive cleanup step.

The demo database is separate from production data. To create a fresh playground, use the console's demo reset action only in the local no-auth demo context, or remove the demo database file after the server is stopped. Production databases must not be reset this way.

---

## First commands cheat-sheet

```bash
pt status                 # overall project/task/device/inbox summary
pt projects               # registered repositories
pt areas                  # branch ownership areas for the selected project
pt task add "Title" --area docs --priority P1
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
3. `401 Invalid or revoked device token` → the token was rotated/revoked or copied with whitespace; issue a new MCP token.
4. No task from `next_task` → the queue is empty, the task is blocked by dependencies, or it is already leased; inspect `pt status` and the console board.
5. Reporter never appears → check the OS service (`launchctl`, `systemctl --user`, or `schtasks`) and then use [the symptom-first guide](./troubleshooting.md).

---

## Documentation Hub

[README](../README.md) · [Quickstart](./quickstart.md) · [MCP Guide](./mcp-guide.md) · [Onboarding](./onboarding.md) · [Deploy](./deploy.md) · [Troubleshooting](./troubleshooting.md) · [Korean README](../README.ko.md)
