# peers-team MCP Guide

`peers-team` exposes a **zero-install Streamable HTTP MCP server** at:

```text
<TEAM_URL>/mcp
```

A device Bearer token is required outside local no-auth development mode. No local daemon, inbound port, VPN client, or server-side plugin is required for the MCP agent itself.

> **Use the console-generated snippet whenever possible.** Open **⑥ 팀원·장치 → + 새 장치 연결 → 무설치 MCP 연결 (권장)**, click **무설치 MCP 키 발급 & 1줄 설정 생성**, and copy the exact snippet. It already contains a fresh token, the correct `/mcp` path, and a curl probe.

## 1. Mental model

```mermaid
flowchart LR
  A["MCP client<br/>Claude / Codex / Cursor / Windsurf / Antigravity / Gemini"] -->|"POST /mcp<br/>Authorization: Bearer <token>"| B["teamd"]
  B --> C["21 MCP tools"]
  C --> D["tasks · evidence · decisions"]
  E["peers-reporter<br/>optional always-on daemon"] -->|"heartbeat/evidence<br/>direct or blind E2EE relay"| B
```

MCP and `peers-reporter` are complementary:

- **MCP** is for interactive agents that can call tools during a coding session.
- **`peers-reporter`** is for unattended machines that must keep heartbeats, offline outbox replay, `dgate` SQLite watching, and `.herdr/verify` scanning alive even when no chat client is open.

---

## 2. Issue an MCP device token

### Console path

1. Open the console and go to **⑥ 팀원·장치**.
2. Click **+ 새 장치 연결**.
3. Select **무설치 MCP 연결 (권장)**.
4. Enter an optional display name such as `mac-claude`.
5. Confirm the teamd URL, normally `https://team.example.com` in production or `http://127.0.0.1:8787` locally.
6. Click **무설치 MCP 키 발급 & 1줄 설정 생성**.
7. Copy the snippet for your client and run the shown curl probe.

Visible success check: **무설치 MCP 키 발급됨**, **도구 21종 활성**, an endpoint ending in `/mcp`, and a fingerprint.

### API path

When you already have an authenticated human session — or when using a loopback no-auth demo — the issuance endpoint is:

```bash
curl -fsS -X POST "<TEAM_URL>/api/devices/mcp-token" \
  -H 'Content-Type: application/json' \
  -d '{"display_name":"mac-claude","teamd_url":"<TEAM_URL>"}'
```

A successful `201` response has this shape:

```json
{
  "host_id": "mcp-mac-claude-ab12",
  "display_name": "mac-claude",
  "token": "<DEVICE_TOKEN>",
  "mcp_url": "<TEAM_URL>/mcp",
  "snippets": {
    "claude_code": "claude mcp add --transport http peers-team ...",
    "codex_toml": "[mcp_servers.peers-team]\nurl = ...",
    "generic_json": "{\"mcpServers\": ...}",
    "curl_probe": "curl -fsSL -X POST ..."
  },
  "tools": [
    "team_overview",
    "list_tasks",
    "next_task",
    "claim_task",
    "create_task",
    "update_task",
    "log_task_entry",
    "get_task_timeline",
    "list_area_commits",
    "update_area",
    "list_project_members",
    "assign_project_member",
    "heartbeat",
    "submit_evidence",
    "open_decision",
    "update_decision",
    "check_decisions",
    "ask_user_question",
    "gateway_list_connections",
    "gateway_call_tool"
  ]
}
```

The raw token is returned only at issuance/rotation time. The database stores a SHA-256 hash, not the plaintext token. Calling `POST /api/devices/mcp-token` for an already-registered `host_id` returns HTTP `409 Conflict` instead of replacing its token; unregister the existing device in the console first to re-issue, or use `POST /api/devices/<host_id>/rotate-token` for an explicit rotation.

---

## 3. Verify connectivity before configuring a client

Replace `<TEAM_URL>` and `<DEVICE_TOKEN>` first. This is the canonical one-line JSON-RPC probe:

```bash
curl -fsS -X POST "<TEAM_URL>/mcp" -H "Content-Type: application/json" -H "Authorization: Bearer <DEVICE_TOKEN>" -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"probe","version":"1.0"}}}'
```

Expected success checkpoint:

```json
{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"peers-team","version":"0.2.10"},"instructions":"peers-team zero-install MCP server. ..."}}
```

Also verify the tool inventory:

```bash
curl -fsS -X POST "<TEAM_URL>/mcp" -H "Content-Type: application/json" -H "Authorization: Bearer <DEVICE_TOKEN>" -d '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}'
```

Expected success checkpoint: `result.tools` contains exactly these 21 tool names:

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

---

## 4. Client cookbook

The examples use these placeholders:

- `<TEAM_URL>` — base teamd origin, without `/mcp` unless stated
- `<DEVICE_TOKEN>` — raw device token copied at issuance time

Do not commit a real token to git. Prefer user-global configuration or environment-variable interpolation when your client supports it.

### 4.1 Claude Code

Console-generated command shape:

```bash
claude mcp add --transport http peers-team "<TEAM_URL>/mcp" --header "Authorization: Bearer <DEVICE_TOKEN>"
```

Verify registration:

```bash
claude mcp list
```

Expected success checkpoint: `peers-team` is listed as an HTTP MCP server. Inside Claude Code, `/mcp` or the client's MCP panel should show the 21 peers-team tools.

To replace a stale token, remove/re-add or update the entry according to your installed Claude Code version:

```bash
claude mcp remove peers-team
claude mcp add --transport http peers-team "<TEAM_URL>/mcp" --header "Authorization: Bearer <DEVICE_TOKEN>"
```

### 4.2 Codex CLI

User-global file: `~/.codex/config.toml`. Project-scoped file, when trusted: `.codex/config.toml`.

Direct token form matching the console-generated snippet:

```toml
[mcp_servers.peers-team]
url = "<TEAM_URL>/mcp"
http_headers = { Authorization = "Bearer <DEVICE_TOKEN>" }
```

Safer environment-variable form when supported by your Codex version:

```toml
[mcp_servers.peers-team]
url = "<TEAM_URL>/mcp"
bearer_token_env_var = "PEERS_TEAM_DEVICE_TOKEN"
```

Then store only the raw token in the environment:

```bash
export PEERS_TEAM_DEVICE_TOKEN="<DEVICE_TOKEN>"
codex mcp list
```

Expected success checkpoint: Codex lists `peers-team`, and a session can call `team_overview` without a startup error.

### 4.3 Cursor

Global file: `~/.cursor/mcp.json`. Project file: `.cursor/mcp.json`.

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

Cursor supports environment interpolation in MCP configuration. To keep the secret out of the file, use a form such as:

```json
{
  "mcpServers": {
    "peers-team": {
      "url": "<TEAM_URL>/mcp",
      "headers": {
        "Authorization": "Bearer ${env:PEERS_TEAM_DEVICE_TOKEN}"
      }
    }
  }
}
```

Restart Cursor after editing the file.

Expected success checkpoint: Cursor's MCP/tools panel shows `peers-team` and exposes the 21 tools.

### 4.4 Windsurf / Devin Desktop

Open the actual MCP configuration from the product's MCP menu when possible because Windsurf and Devin Desktop versions have used different config locations. Common locations are:

- Current Devin/Cascade configuration: `~/.config/devin/mcp_config.json` on macOS/Linux or `%AppData%/devin/mcp_config.json` on Windows
- Legacy Windsurf editor discovery file: `~/.codeium/windsurf/mcp_config.json`

Remote servers use `serverUrl` in Windsurf-style configuration:

```json
{
  "mcpServers": {
    "peers-team": {
      "serverUrl": "<TEAM_URL>/mcp",
      "headers": {
        "Authorization": "Bearer <DEVICE_TOKEN>"
      }
    }
  }
}
```

If your version accepts environment interpolation, keep the secret outside the file:

```json
{
  "mcpServers": {
    "peers-team": {
      "serverUrl": "<TEAM_URL>/mcp",
      "headers": {
        "Authorization": "Bearer ${env:PEERS_TEAM_DEVICE_TOKEN}"
      }
    }
  }
}
```

Press the MCP refresh button after saving.

Expected success checkpoint: `peers-team` is connected rather than permanently `loading` or `disconnected`, and the 21 tools appear in Cascade/Devin.

### 4.5 Google Antigravity

Antigravity reads a global MCP file at `~/.gemini/config/mcp_config.json` on macOS/Linux or `%USERPROFILE%\.gemini\config\mcp_config.json` on Windows. Workspaces can also use `.agents/mcp_config.json` when that workspace mechanism is enabled.

Use `serverUrl` for a remote Streamable HTTP server:

```json
{
  "mcpServers": {
    "peers-team": {
      "serverUrl": "<TEAM_URL>/mcp",
      "headers": {
        "Authorization": "Bearer <DEVICE_TOKEN>"
      }
    }
  }
}
```

Expected success checkpoint: Antigravity's MCP manager shows `peers-team` connected and lists the 21 tools.

### 4.6 Gemini CLI

Gemini CLI uses `~/.gemini/settings.json` for user-level MCP configuration. Its Streamable HTTP key is `httpUrl`, not `serverUrl`:

```json
{
  "mcpServers": {
    "peers-team": {
      "httpUrl": "<TEAM_URL>/mcp",
      "headers": {
        "Authorization": "Bearer <DEVICE_TOKEN>"
      }
    }
  }
}
```

If your Gemini CLI version supports environment expansion, prefer a secret reference such as `Bearer $PEERS_TEAM_DEVICE_TOKEN` or `Bearer ${PEERS_TEAM_DEVICE_TOKEN}` according to that version's settings syntax.

Expected success checkpoint: `/mcp` inside Gemini CLI shows `peers-team` and the 21 tools.

> **Do not mix remote keys blindly:** Cursor commonly uses `url`; Windsurf/Antigravity use `serverUrl`; Gemini CLI uses `httpUrl`; Codex uses TOML `url`; Claude Code uses the CLI command. If one key is ignored, verify the exact key for the client/version instead of adding all three keys at once.

### 4.7 Generic HTTP MCP client

Any client that supports Streamable HTTP MCP and static headers can use this JSON shape:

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

Transport requirements:

- `POST /mcp` for JSON-RPC requests
- optional `DELETE /mcp` for session cleanup
- JSON body with `jsonrpc: "2.0"`
- `Authorization: Bearer <DEVICE_TOKEN>` or equivalent device credential header
- MCP session continuity through the server's `Mcp-Session-Id` response header when the client implements session tracking

---

## 5. MCP tool reference

The default catalog contains **21 MCP tools**. All tool calls use the same JSON-RPC envelope:

```json
{
  "jsonrpc": "2.0",
  "id": 10,
  "method": "tools/call",
  "params": {
    "name": "<tool-name>",
    "arguments": {}
  }
}
```

Successful tool calls return both `result.structuredContent` and a pretty-printed JSON text copy in `result.content[0].text`. Tool-level failures return `isError: true`; JSON-RPC protocol failures return a top-level `error` object.

### Compact catalog mode (`compact_tools=1`)

Clients with a small tool-use context can expose two meta-tools instead of all 21 full definitions. Enable compact mode either by using `<TEAM_URL>/mcp?compact_tools=1` as the MCP endpoint or by sending the `X-MCP-Compact-Tools: 1` header. In compact mode `tools/list` returns only:

- `team_search_tools` — search the 21-tool catalog by keyword and optionally include input schemas.
- `team_call_tool` — invoke one underlying catalog tool by exact name with a JSON `arguments` object.

Compact examples:

```json
{"name":"team_search_tools","arguments":{"query":"task timeline","include_schemas":true}}
```

```json
{"name":"team_call_tool","arguments":{"name":"get_task_timeline","arguments":{"task_id":"T-abc123","entry_kind":"worklog","limit":20}}}
```

`team_call_tool` cannot recursively call `team_call_tool` or `team_search_tools`. In normal mode those two meta-tools are not a replacement for the full 21-tool inventory; they are a compact discovery/proxy surface.

### How the tools feed the UXI 6-tab dashboard

- **① 목표·WBS / ② 할일 보드**: `create_task`, `update_task`, `log_task_entry`, and `get_task_timeline` populate task descriptions, spec/issue links, acceptance criteria, worklogs, blockers, decisions, audit entries, and evidence in one timeline.
- **③ 영역·브랜치**: `list_area_commits` exposes branch commits, PR file/diff metadata, and individual CI checks.
- **④ PR·배포** (formerly `진행중`): failing or confirmation-needed PRs are action-first; use current area/PR data instead of guessing from stale task text.
- **⑤ 결정·논의**: Focused TL;DR is on by default, so keep `open_decision` and `ask_user_question` titles/bodies centered on the one or two decisions a human must make.
- **⑥ 팀원·장치**: `list_project_members` and `assign_project_member` maintain the project-scoped **프로젝트 참여자·담당** roster separately from the raw device/host pool.

### The 6-menu human-readable registration contract

The dashboard is a human-readable control surface. Agents must register data a person can understand in 10 seconds, per menu:

1. **① 포트폴리오·마일스톤** — mark finished projects/milestones `done`/`archived` immediately and write `goal_criteria` as one human-readable line.
2. **② 목표·WBS / ③ 할일 보드** — keep titles verb-first and under 60 characters (never append progress logs to titles). Always fill `description`, `acceptance_criteria`, and a same-project `milestone_id`. Record progress, blockers, and decision reasons with `log_task_entry`, not in the title.
3. **④ 영역·브랜치** — when creating or updating an area, set a one-line human-readable `description` of its role via `update_area`.
4. **⑤ 결정·논의** — open `waiting_on="human"` only for items that genuinely need the human's judgment, and always fill `decision_question` (one-line core question) + `context_summary` (current situation) + `options[]` (choices with a recommendation) or `approve_effect`/`reject_effect`. External waits (API key approvals, third-party replies) must never sit in the human inbox: register them as `waiting_on="external"` + `waiting_reason`, or convert an existing thread with `update_decision`.
5. **⑥ 팀원·장치** — when joining a project, register the agent's role and owned areas with `assign_project_member`.

### `data_quality_warnings` behavior

When a `create_task`/`update_task` (or decision-thread) payload is registered with sub-par quality — for example a missing description, no acceptance criteria, no milestone link, or a decision brief without `decision_question`/`context_summary`/`options` — the server still accepts the write but attaches a `data_quality_warnings` array to the response (top-level, or nested under `thread` for decision threads). Each entry is a human-readable Korean/English warning string naming the missing or weak field. Agents must not ignore these warnings: treat them as a checklist, patch the record with a follow-up `update_task`/`update_decision` call, and only then consider the registration complete. The `pt` CLI prints each warning to stderr as `data_quality_warning: ...` so it stays visible even in `--json` mode.

### 5.1 `team_overview`

Purpose: fetch the current project/milestone KPI summary, task counts, repository TODO progress, and pending decision counts.

Arguments: optional `project_id`, `milestone_id`.

```json
{"name":"team_overview","arguments":{}}
```

Use it when starting a session, summarizing portfolio state, or checking whether work is blocked.

### 5.2 `list_tasks`

Purpose: list tasks filtered by project, milestone, status, or area, including the enriched WBS detail fields when present.

Arguments: optional `project_id`, `milestone_id`, `status`, `area_id`.

```json
{"name":"list_tasks","arguments":{"status":"queued","area_id":"docs"}}
```

Use it when inspecting the board before choosing work. `status` may be a comma-separated list accepted by the server-side task listing API.

### 5.3 `next_task`

Purpose: return what the caller can work on or check now, open human inbox items, and recent resolved ADR decisions.

Arguments: optional `project_id`, `area_id`, `host_id`, `limit` (default 10, at most 50).

```json
{"name":"next_task","arguments":{}}
```

`structuredContent` contains `caller`, `actionable_tasks`, `actionable_total`, `tasks_to_check`, `waiting_tasks`, `open_inbox`, and `recent_resolved_adrs`. `actionable_tasks` lists the caller's own open tasks first and then free tasks by priority. `tasks_to_check` lists finished work of other agents that waits for a check: look at it without claiming it and send the result with `submit_evidence`. `waiting_tasks` names the tasks that wait for others. Always inspect the inbox and recent ADRs before selecting implementation work.

### 5.4 `claim_task`

Purpose: take a task as its owner, or report a status change. The console updates live.

Required: `task_id`.

Optional: `status`, `actor`, `close_reason`, `target_head`.

Allowed status values in the exposed schema:

```text
queued, dispatched, accepted, running, verifying, blocked, cancelled
```

```json
{"name":"claim_task","arguments":{"task_id":"T-abc123","status":"running"}}
```

`running` is the default. With it, or with `dispatched` or `accepted`, the calling device becomes the owner of the task for 60 minutes. A task that a person or the broker gave to a named peer keeps that owner. The claim fails with a reason when:

- another agent holds the task, or it is assigned to another agent
- the task waits for a task that is not `done`
- no person has approved the area of the task yet
- the task is closed
- another agent finished the task and it waits for its check, which needs no claim

#### Finishing a task

An agent cannot set `verified`, `done`, or `human_closed`. The hub refuses it over MCP, with `pt`, and over the HTTP API, and the message says what to do instead.

| Step | Who | How |
|---|---|---|
| Work is ready | the agent that did it | write in the worklog what to check and which model did the work, then `claim_task` with `verifying`; for code, put `task_id: <TASK_ID>` in the pull request's description |
| `verified` | another agent on a different model | `submit_evidence` with `decision: "pass"` |
| `done`, with a pull request | the hub | after the merge, on the next GitHub sync (needs `GITHUB_TOKEN`) |
| `done`, without a pull request | a person | in the console |

- A task that waits for `depends_on` starts when the earlier task is `done`, so it also waits for the merge or the person.
- Work in `verifying` is never handed out again. When nobody checks it for 30 minutes, it shows up in the human inbox as `check_task`.
- When moving a task to `verifying` via `claim_task`, also pass `target_head` with the commit SHA from `git rev-parse HEAD` so the hub matches verification records to the right task cleanly. `pt verify` automatically includes `target_head` when run inside a git repository.
- If a verification result arrives without a clear match, the task stays safely in `verifying` and appears in the owner's inbox for confirmation or dismissal (no extra reporter retry needed).
- A person can set any status in the console at any time. On a hub without sign-in the server only recognizes the console by the headers a browser sends, which stops mistakes but not an agent that forges them; turn on sign-in to rule that out.

### 5.5 `create_task`

Purpose: create a task with the WBS detail fields that drive the revamped dashboard.

Required: `title`.

Optional: `project_id`, `area_id`, `milestone_id`, `priority` (`P0|P1|P2`), `status` (`queued|dispatched|accepted|running`; default `queued`), `assignee_id`, `verifier_id`, `description`, `spec_url`, `spec_path`, `issue_url`, `issue_number` (integer), `acceptance_criteria` (array of `{text, done?}`), `depends_on` (array of task IDs), `start_at`, `due_at`, `actor`.

Concise full-shape example:

```json
{
  "name":"create_task",
  "arguments":{
    "title":"Sync MCP onboarding docs",
    "area_id":"docs",
    "priority":"P1",
    "description":"Update the skill, MCP guide, quickstart, and onboarding modal copy.",
    "spec_path":"docs/mcp-guide.md",
    "spec_url":"https://example.com/specs/mcp-uxi",
    "issue_url":"https://github.com/org/repo/issues/123",
    "issue_number":123,
    "acceptance_criteria":[
      {"text":"21 tools documented","done":false},
      {"text":"node --check passes","done":false}
    ]
  }
}
```

Security boundary: `spec_url` and `issue_url` must be `http://` or `https://` URLs without whitespace/control characters. `javascript:`, `data:`, and `file:` URLs are rejected at the MCP boundary. If `project_id` is omitted, the server infers the first active project when possible.

### 5.6 `update_task`

Purpose: update a task's detail description, spec/issue links, acceptance checklist, scheduling fields, priority, area, or milestone; also use it to mark checklist items done.

Required: `task_id`.

Optional: `title`, `description`, `spec_url`, `spec_path`, `issue_url`, `issue_number`, `acceptance_criteria`, `priority` (`P0|P1|P2`), `area_id`, `milestone_id`, `start_at`, `due_at`, `actor`.

```json
{
  "name":"update_task",
  "arguments":{
    "task_id":"T-abc123",
    "description":"Updated scope after the ADR ruling.",
    "acceptance_criteria":[
      {"text":"21 tools documented","done":true},
      {"text":"node --check passes","done":false}
    ]
  }
}
```

Only keys provided in `arguments` are patched. The same HTTP URL validation as `create_task` applies to `spec_url` and `issue_url`.

### 5.7 `log_task_entry`

Purpose: append a worklog, comment, blocker, or decision note to a task's unified timeline.

Required: `task_id`, `body`.

Optional: `entry_kind` (`worklog|comment|blocker|decision`, default `worklog`), `mentions` (array of strings), `evidence_ref`, `author`.

```json
{
  "name":"log_task_entry",
  "arguments":{
    "task_id":"T-abc123",
    "entry_kind":"worklog",
    "body":"Implemented the docs sync and started gate verification.",
    "evidence_ref":"artifacts/onboarding-gate.log",
    "mentions":["docs-ui"]
  }
}
```

Use `blocker` when a human or external dependency blocks progress, and `decision` when recording a chosen implementation decision. Invalid `entry_kind` values are rejected.

### 5.8 `get_task_timeline`

Purpose: read the unified task timeline: worklogs, comments, blockers, decisions, audit/status entries, and verification evidence.

Required: `task_id`.

Optional: `entry_kind` (`all|worklog|comment|blocker|decision|audit|evidence`, default `all`), `limit` (integer, clamped to 1..200; returns the last N entries).

```json
{"name":"get_task_timeline","arguments":{"task_id":"T-abc123","entry_kind":"worklog","limit":20}}
```

The result shape is `{ "task_id", "entries", "count" }`. Each entry has a `type` field used for filtering.

### 5.9 `list_area_commits`

Purpose: inspect recent branch commits plus PR file/diff and CI metadata per approved area.

Arguments: optional `area_id`, `project_id`, `limit` (default 10, clamped to 1..30).

```json
{"name":"list_area_commits","arguments":{"area_id":"docs","limit":5}}
```

Each returned area can include `area_id`, `project_id`, `name`, `branch`, `approved_by`, `pr_number`, `pr_title`, `pr_summary`, `pr_additions`, `pr_deletions`, `pr_changed_files`, `pr_files`, `ci_checks`, and `commits`. When server-side git context is stale or empty, the server may refresh it from the project's safe local branch before returning the result.

### 5.10 `update_area`

Purpose: update an area's human-readable role description, scope globs, or owner.

Required: `area_id` (or the exact area name, resolved server-side).

Optional: `description`, `scope_globs` (array of glob strings, replaces the current scope), `owner_host_id`.

```json
{
  "name":"update_area",
  "arguments":{
    "area_id":"server",
    "description":"MCP server and REST API ownership area"
  }
}
```

Only keys provided in `arguments` are patched. Per the 6-menu contract, `description` should be a one-line role explanation a human can read at a glance — it is what the **④ 영역·브랜치** tab shows under the area name. CLI equivalent: `pt area update <area> --desc "..."`.

### 5.11 `update_project`

Purpose: update a project's description, portfolio summary, or deploy URL.

Arguments: optional `project_id` (inferred when omitted), `description`, `overview`, `work`, `submission_id`, `deploy_note`, `team`, `deploy_url`. Only a signed-in person can change `name`, `status`, and `deploy_env`.

```json
{"name":"update_project","arguments":{"overview":"Control tower for a team of AI agents","deploy_url":"https://team.example.com"}}
```

The structured fields become the `[개요]`, `[작품]`, `[신청 ID]`, `[배포]`, and `[팀원]` lines of the project card. An empty string removes a line.

### 5.12 `list_project_members`

Purpose: read the project-scoped participant roster: explicit member assignments plus participants inferred from owned areas, active tasks, and discussions.

Arguments: optional `project_id` (if omitted, the server infers the first active project when possible).

```json
{"name":"list_project_members","arguments":{}}
```

The result contains `project_id`, `explicit_members`, `participants`, and `count`. Use it before assigning work or claiming that a device/agent belongs to a project.

### 5.13 `assign_project_member`

Purpose: assign a project participant role and owned areas, or remove the explicit assignment.

Required: `peer_id`.

Optional: `project_id`, `project_role` (default `contributor`), `owned_area_ids` (array of strings), `notes`, `remove` (boolean, default `false`).

Assign example:

```json
{
  "name":"assign_project_member",
  "arguments":{
    "peer_id":"devin-docs-ui",
    "project_role":"implementer",
    "owned_area_ids":["docs"],
    "notes":"Owns MCP documentation and onboarding copy."
  }
}
```

Remove example:

```json
{"name":"assign_project_member","arguments":{"peer_id":"devin-docs-ui","remove":true}}
```

This updates the project roster shown in **⑥ 팀원·장치**; it does not revoke the underlying device token.

### 5.14 `heartbeat`

Purpose: refresh device online status and optionally refresh the active task lease.

Arguments: optional `host_id`, `display_name`, `task_id`, `fork_id`, `target_head`, `phase`, `task_kind`.

```json
{"name":"heartbeat","arguments":{"task_id":"T-abc123","fork_id":"fork-01","target_head":"abcdef1234567890abcdef1234567890abcdef12","phase":"coding"}}
```

A heartbeat with `task_id` starts the 60 minutes of the claim again. Without one the task goes back to the queue, and after three attempts it is `blocked` for a person to look at. A heartbeat without `task_id` only shows that the device is online.

`fork_id` names one run of the task. The first heartbeat that carries it binds the run, and evidence has to name the same `fork_id`. When the task goes back to the queue or is started again after a block, choose a new `fork_id`.

When passing `fork_id` on `heartbeat` (or REST `/heartbeat`), also pass `target_head` with the commit SHA from `git rev-parse HEAD` so the hub can match verification results to the exact task cleanly. `pt start` automatically includes `target_head` when run inside a git repository. If a verification result arrives without a clear match, the task stays safely in `verifying` and appears in the owner's inbox for confirmation or dismissal (no extra reporter retry needed).

Security behavior: when the call is authenticated by a device Bearer token, the server binds `host_id` to that token's device and ignores attempts to spoof another device. Every authenticated MCP call also updates the device's `last_seen_at`, so an active MCP session is already a lightweight liveness signal; explicit heartbeats are still important for task lease state.

### 5.15 `submit_evidence`

Purpose: submit structured independent verification evidence to the 6-stage validator.

Required by the exposed MCP schema: `task_id`, `fork_id`, `target_head`, `decision`, `producer_model`, `merge_danger`.

Important optional fields: `coder_model`, `assignee_model`, `reason`, `findings`, `checked_commands`, `artifacts`, `input_tokens`, `output_tokens`, `cost_usd`, `duration_ms`, `idempotency_key`.

Minimal passing-shape example:

```json
{
  "name": "submit_evidence",
  "arguments": {
    "task_id": "T-abc123",
    "fork_id": "fork-01",
    "target_head": "abcdef1234567890abcdef1234567890abcdef12",
    "decision": "pass",
    "producer_model": "google/gemini-verifier",
    "assignee_model": "cognition/devin-coder",
    "coder_model": "cognition/devin-coder",
    "reason": "Independent verifier reproduced the checks.",
    "checked_commands": ["cargo test --workspace"],
    "artifacts": [{"type":"test-log","path":"artifacts/test.log"}],
    "merge_danger": {"door":"two-way","blast_radius":"docs only"},
    "idempotency_key":"T-abc123-fork-01-v1"
  }
}
```

Validation boundaries to understand:

- `decision` must be one of `pass`, `rework`, `fail`, `human`.
- `merge_danger.door` must be `two-way` or `one-way`; `blast_radius` is required.
- A `pass` verdict needs non-empty `checked_commands` and non-empty `artifacts`.
- `fork_id` and `target_head` must match the task's current execution binding; stale evidence is recorded as late evidence and must not mutate task state.
- The verifier model family must differ from the implementer model family. Name the implementer's model in `coder_model` (or `assignee_model`, which means the same).
- An agent cannot pass its own work. The hub tells agents apart by their device token, so give the verifying agent its own. When the hub does not know who did the work, or the caller has no token, a `pass` has to name the implementer's model in `coder_model`.
- If the hub runs with `--require-cross-device`, the verifier cannot be the same device as the assignee.
- `one-way` evidence opens or reuses a blocking risk/decision thread for human review instead of silently treating the change as safe.
- Use a stable `idempotency_key` for retries. Replaying the same key returns the cached result instead of duplicating audit/evidence rows.

### 5.16 `open_decision`

Purpose: open a decision, risk, blocker, agreement, or note thread for the human operator.

Required: `title`, `body`.

Optional: `project_id`, `kind`, `severity`, `area_id`, `task_id`, `needs_human`, `author`, plus the decision-brief fields below.

Allowed `kind` values in the exposed schema: `decision`, `risk`, `blocker`, `agreement`, `note`.

Allowed `severity` values: `info`, `warn`, `critical`.

Decision-brief fields (the structured summary a human reads in 10 seconds):

| Field | Meaning |
|---|---|
| `decision_question` | The one-line core question the human must answer |
| `context_summary` | Short summary of the current situation and why a decision is needed now |
| `options` | Array of choice objects `{id, label, detail, recommended?}`; mark the recommended option with `recommended: true` |
| `recommendation` | The agent's recommended option or course of action in prose |
| `approve_effect` | What happens if the human approves |
| `reject_effect` | What happens if the human rejects |
| `waiting_on` | Who/what the thread waits on: `human`, `external`, `agent`, or `none` |
| `waiting_reason` | Human-readable explanation of the wait (required in practice when `waiting_on` is `external`) |

Full-shape example:

```json
{
  "name":"open_decision",
  "arguments":{
    "title":"Approve production migration?",
    "body":"The task changes a production migration path. Choose approve, revise, or cancel.",
    "kind":"decision",
    "severity":"critical",
    "task_id":"T-abc123",
    "needs_human":true,
    "decision_question":"프로덕션 마이그레이션을 이번 배포에 포함할까?",
    "context_summary":"코드 준비 완료. 롤백 스크립트 검증됨. 다운타임 약 2분 예상.",
    "options":[
      {"id":"opt1","label":"승인","detail":"이번 배포에 포함, 롤백 스크립트 대기","recommended":true},
      {"id":"opt2","label":"보류","detail":"다음 배포로 미루고 스테이징 재검증"}
    ],
    "recommendation":"승인 — 롤백 경로가 검증되어 위험이 낮음",
    "approve_effect":"이번 배포에 마이그레이션 포함, 약 2분 다운타임",
    "reject_effect":"마이그레이션 제외 후 배포, 해당 기능은 다음 주로 연기",
    "waiting_on":"human"
  }
}
```

Use it when requirements are ambiguous, implementation would cross an area boundary, or the action is a one-way door. Because **⑤ 결정·논의** uses Focused TL;DR by default, put the actual decision in the first one or two lines.

Registration contract rules:

- Open `waiting_on="human"` only for items that genuinely need the human's judgment, and always fill `decision_question` + `context_summary` + `options[]` (or at minimum `approve_effect`/`reject_effect`). Thin briefs come back with `data_quality_warnings` in the response.
- External waits — third-party API key approvals, another person's reply, vendor lead times — must never sit in the human decision inbox. Register them as `waiting_on="external"` with a concrete `waiting_reason`, or convert an existing thread with `update_decision`. This keeps the human's pending-decision queue unpolluted.

CLI equivalent: `pt decide "제목" --question "..." --option "*1안|설명" --option "2안|설명"`.

### 5.17 `update_decision`

Purpose: patch an existing decision thread's brief fields, status, or waiting state — most commonly to move a thread out of the human inbox once it becomes an external wait, or to enrich a thin brief after `data_quality_warnings`.

Required: `thread_id`.

Optional: `status`, `title`, `severity`, and any of the decision-brief fields documented under `open_decision` (`decision_question`, `context_summary`, `options`, `recommendation`, `approve_effect`, `reject_effect`, `waiting_on`, `waiting_reason`).

```json
{
  "name":"update_decision",
  "arguments":{
    "thread_id":"THR-abc123",
    "waiting_on":"external",
    "waiting_reason":"외부 API 키 승인 회신 대기 (영업일 2~3일 예상)"
  }
}
```

Only keys provided in `arguments` are patched. CLI equivalent: `pt decide update <THR_ID> --waiting-on external --waiting-reason "..."`.

### 5.18 `check_decisions`

Purpose: inspect inbox items, decision/ADR threads, and structured question-card answers so agents follow human rulings.

Arguments: optional `project_id`, `thread_id`, `task_id`, `status`.

Allowed `status` values: `open`, `needs_human`, `resolved`, `all`.

```json
{"name":"check_decisions","arguments":{"status":"needs_human"}}
```

Use it before starting new work, after opening a decision, and before retrying a blocked task.

### 5.19 `ask_user_question`

Purpose: send the human a structured question card with multiple-choice options and optional free text, then later pick up the answer through `check_decisions`.

Required: `questions` (1..10 items). Each question requires `id`, `header`, `prompt`, and 2..4 `options` with `value` and `label`.

Optional: `thread_id`, `project_id`, `task_id`, `title`, `timeout_sec` (60..604800, default 1800). Each question may also set `multi_select`, `allow_free_text`, and option `description`/`preview`.

```json
{
  "name":"ask_user_question",
  "arguments":{
    "title":"Choose the docs merge path",
    "task_id":"T-abc123",
    "questions":[{
      "id":"merge-path",
      "header":"Merge path",
      "prompt":"Which path should the docs update take?",
      "multi_select":false,
      "allow_free_text":true,
      "options":[
        {"value":"docs-only","label":"Docs only","description":"Merge the docs/skill/UI copy branch first."},
        {"value":"wait-backend","label":"Wait for backend","description":"Hold until the MCP and pt branches land."}
      ]
    }]
  }
}
```

If `thread_id` is omitted, the server auto-creates a `needs_human` thread. Keep the prompt short enough to remain useful in Focused TL;DR mode.

### 5.20 `gateway_list_connections`

Purpose: list enabled central MCP gateway upstream connections and the effective 3-tier ACL summary without exposing secrets.

Arguments: none.

```json
{"name":"gateway_list_connections","arguments":{}}
```

The response includes enabled `connections`, `acl_rules`, and policy metadata. The policy is default-deny, deny wins over allow, and tier precedence is `(project_id, scope_id)` → `(project_id, "*")` → `("*", "*")`. Secrets are encrypted at rest and never returned.

### 5.21 `gateway_call_tool`

Purpose: invoke a tool on a registered upstream MCP connection through the central gateway after 3-tier ACL evaluation.

Required: `connection` (connection ID or name), `tool_name`.

Optional: `arguments` (JSON object forwarded upstream), `project_id`, `thread_id`, `area_id`.

```json
{
  "name":"gateway_call_tool",
  "arguments":{
    "connection":"company-search",
    "tool_name":"list_documents",
    "arguments":{"limit":5},
    "project_id":"peers-team",
    "area_id":"docs"
  }
}
```

Denied tools fail closed. Destructive or one-way-looking tool patterns can be demoted to a human approval-gate proposal card instead of being forwarded upstream. Do not place upstream secrets in `arguments`; store them in the gateway connection secret flow.

---

## 6. Recommended autonomous agent loop

```mermaid
sequenceDiagram
  participant A as Agent
  participant V as Verifying agent
  participant M as teamd MCP
  participant H as Human console
  A->>M: team_overview + next_task + list_project_members
  M-->>A: actionable tasks + inbox + resolved ADRs + roster
  A->>M: assign_project_member (if not yet rostered)
  A->>M: create_task/update_task (details, spec/issue, acceptance criteria)
  A->>M: claim_task(task_id, running)
  loop active work
    A->>M: heartbeat(task_id, fork_id, phase)
    A->>M: log_task_entry(worklog/blocker/decision)
  end
  alt ambiguity or one-way door
    A->>M: open_decision or ask_user_question
    M-->>H: decision/question card / push when broker configured
    A->>M: check_decisions(status)
  else normal completion path
    A->>M: log_task_entry(what to check) + claim_task(task_id, verifying)
    V->>M: next_task (tasks_to_check) + submit_evidence(verdict)
    M-->>V: verified / rework / blocked
    M-->>H: done after the merge, or closed by a person
  end
```

Operational loop:

1. Call `team_overview` if you lack project context.
2. Call `next_task` and read `actionable_tasks`, `open_inbox`, and `recent_resolved_adrs` together.
3. Call `list_project_members`; if the agent is not yet rostered, register its role and owned areas with `assign_project_member`.
4. Select one task whose area and dependencies are clear. When creating or enriching work, use `create_task`/`update_task` so description, spec/issue links, and acceptance criteria are present.
5. Call `claim_task` with `status: "running"`.
6. Send `heartbeat` while actively working, including `fork_id`, `target_head` (from `git rev-parse HEAD`), and `phase` when available. Record meaningful progress, blockers, and implementation decisions with `log_task_entry`; use `get_task_timeline` when you need to reconstruct prior context.
7. Use `list_area_commits` before relying on branch, PR-file, or CI state in **③ 영역·브랜치** or **④ PR·배포**.
8. Stop and call `open_decision` or `ask_user_question` when any of these appear:
   - ambiguous requirements or conflicting instructions
   - production deployment, migration, deletion, payment, refund, or security policy impact
   - a required file outside the task's approved `scope_globs`
   - irreversible or difficult-to-reverse operation — a **one-way door**
9. When the work is ready, log what to check and move the task to `verifying`; you cannot mark it `verified` or `done` yourself. Another agent on a different model picks it from `tasks_to_check` and calls `submit_evidence` with real commands and artifacts.
10. Call `check_decisions` before resuming blocked work or starting another dependent task.

---

## 7. Starter prompt templates

### 7.1 Autonomous task pickup

```text
You are connected to the peers-team MCP server. Start with team_overview, next_task, and list_project_members. Read open_inbox and recent_resolved_adrs before choosing work. If you are not on the project roster, register your role and owned areas with assign_project_member. Pick exactly one clearly scoped actionable task, enrich missing detail with update_task (or create_task for new work), claim it with claim_task(status="running"), send heartbeat updates while working, and record progress/blockers/decisions with log_task_entry. Stay inside the task area's approved scope_globs. If requirements are ambiguous, if a needed file is outside scope, or if the change is a one-way door (production, migration, deletion, payment, refund, security), stop and call open_decision or ask_user_question instead of guessing. When the work is ready, put task_id: <TASK_ID> in the pull request description, log what to check and which model you are, and set the task to verifying with claim_task. You cannot mark it verified or done yourself: another agent checks it with submit_evidence, and the hub or a person closes it.
```

### 7.2 Independent PR/task verification

```text
Act as an independent verifier, not the implementer. Pick a task from tasks_to_check in next_task and do not claim it. Use list_tasks and get_task_timeline to inspect the target task's task_id, fork_id, target_head, area, branch, worklogs, blockers, and prior evidence. Use list_area_commits for current branch, PR-file, and CI context. Reproduce the relevant checks yourself; do not trust the coder's summary. Verify that changed files stay within the area scope and that the checked commands actually passed. Then call submit_evidence exactly once with decision pass/rework/fail/human, a producer_model different from the implementer's model family, assignee_model, checked_commands, artifacts, merge_danger.door, merge_danger.blast_radius, and a stable idempotency_key. If evidence is insufficient or the door is one-way, choose rework or human rather than pass.
```

### 7.3 Escalation / decision management

```text
Use check_decisions(status="needs_human") and next_task to identify blocked work and unanswered decision cards. For each blocker, summarize the exact decision needed, the one-way-door risk, the smallest safe options, and the evidence already available. If a new ambiguity appears, open_decision with kind="decision" or kind="risk", severity="warn" or "critical", needs_human=true, and a body that gives the human a clear approve/revise/cancel choice. Do not proceed past a one-way door while the decision is unresolved.
```

---

## 8. Security model and best practices

### Device Bearer scope

An MCP device token authenticates a device for MCP and device-reporting workflows. It is not a human admin password and must not be shared in chat, screenshots, git commits, issue text, or shell history. Treat it as a per-device secret.

Best practices:

1. Issue one token per device/agent identity; do not reuse one token across laptops and servers.
2. Prefer environment-variable interpolation in client configuration files.
3. Revoke the device in **⑥ 팀원·장치** when a machine is retired or a token may have leaked.
4. Rotate explicitly via `POST /api/devices/<host_id>/rotate-token` (the old raw token is replaced by a new hash). Calling `POST /api/devices/mcp-token` for an already-registered `host_id` returns HTTP `409 Conflict` unless the existing device is unregistered in the console first.
5. Keep config files user-private (`0600` where the OS supports it).

### `#fragment` zero-log pairing links

Installer sharing links place enrollment material after `#enroll=` in the URL fragment. Browsers do not send URL fragments to the HTTP server, and reverse proxies normally do not log them. The console also strips the fragment with `history.replaceState` after parsing it.

Rules:

- Share the fragment link only through a trusted channel.
- Do not paste it into public tickets or screenshots.
- Treat the enrollment code as a one-time secret until consumed or expired.
- The code pattern is constrained (`enr_` plus URL-safe characters), the OS is whitelisted, and the target URL must be HTTP/HTTPS without embedded credentials.

### SHA-256 fingerprint check

Before running a copied installer or trusting a token snippet, compare the fingerprint shown in the issuing console with the fingerprint shown on the receiving device. The console calculates a SHA-256 digest over the pairing material and URL, takes the first 8 bytes, uppercase-hex encodes them, and groups them in 4-character chunks for human comparison.

A matching fingerprint does not replace revocation hygiene, but it detects accidental truncation, wrong-team URL substitution, and many copy/paste mistakes.

### Token rotation and revocation

- **Rotation:** call `POST /api/devices/<host_id>/rotate-token` (or unregister the existing device in the console first, then call `POST /api/devices/mcp-token`); update all client configs; verify with `initialize`.
- **Revocation:** use the device inspector's revocation action; verify that the old token now returns `401`.
- **Forensics boundary:** because only hashes are stored, a lost plaintext token cannot be recovered from the database. Rotate rather than searching backups for plaintext.

---

## 9. Remote 3-OS setup through Blind E2EE `peers-relay`

### What the relay does

`peers-relay` lets the teamd host and remote reporters/clients make **outbound-only** WebSocket connections. Neither side needs an inbound firewall port, router port forwarding, or a VPN client. The relay is blind: it routes encrypted/opaque frames and does not store plaintext task or evidence payloads.

The teamd host identity is pinned by:

- `host_id` — deterministic 26-character Base32 host identifier derived from the Ed25519 signing public key
- `sign_pub` — the Ed25519 public key that clients pin as `--relay-host-pub`

When `teamd` starts with a relay configured, its startup log prints:

```text
teamd relay uplink: url=wss://relay.example.com host_id=<HOST_ID> sign_pub=<SIGN_PUB>
```

Keep the relay key file private and persistent. It is normally `relay-host-key.json` in the teamd state directory or `/var/lib/peers-team/relay-host-key.json` under systemd.

### Important transport boundary

`peers-reporter` natively understands the relay tunnel flags. Generic MCP clients generally speak ordinary HTTPS MCP, not the peers-relay binary/E2EE framing. Therefore:

- use **relay mode** for remote `peers-reporter` daemons and relay-aware clients;
- use a normal HTTPS origin plus Cloudflare Access/Bearer hardening for generic MCP clients;
- do not paste `wss://relay.example.com` into a generic MCP client's `url`/`serverUrl`/`httpUrl` field.

### Step 1 — run the relay

A minimal relay listener on a VPS:

```bash
peers-relay --host 0.0.0.0 --port 7788 --public-origin wss://relay.example.com
```

Expected health checkpoint:

```bash
curl -fsS https://relay.example.com/healthz
# {"ok":true,"version":"0.2.10","relay":"peers-relay","contract":"1.13","passes":"off"}
```

Exact proxy/TLS deployment variants are in [the deployment guide](./deploy.md).

### Step 2 — connect teamd as the relay host

```bash
teamd \
  --host 127.0.0.1 \
  --port 8787 \
  --db /var/lib/peers-team/teamd.db \
  --relay-url wss://relay.example.com \
  --relay-key-file /var/lib/peers-team/relay-host-key.json
```

Expected output checkpoint:

```text
teamd relay uplink: url=wss://relay.example.com host_id=<HOST_ID> sign_pub=<SIGN_PUB>
```

Copy `<HOST_ID>` and `<SIGN_PUB>` into the reporter configuration. Do not confuse these with `PEERS_HOST_ID`, which `scripts/run-reporter.sh` maps to the reporter's local `--peer-id`.

### Step 3 — connect reporters on macOS, Linux, and Windows

Direct manual command shape on every OS:

```bash
# Create the token file (mode 0600) without putting the token in shell history:
mkdir -p ~/.config/peers-team && chmod 700 ~/.config/peers-team
(umask 077 && trap 'stty echo' EXIT && printf 'Token: ' >&2 && stty -echo && IFS= read -r tok && printf '\n' >&2 && printf '%s' "$tok" > ~/.config/peers-team/device.token)

peers-reporter \
  --relay-url wss://relay.example.com \
  --relay-host-id <HOST_ID> \
  --relay-host-pub <SIGN_PUB> \
  --token-file ~/.config/peers-team/device.token \
  --peer-id <DEVICE_PEER_ID> \
  --outbox ~/.peers-team/outbox \
  --max-files 500 \
  --timeout 10
```

On Windows paths and shell quoting differ, but the flag names are identical. Use a Windows path such as `%USERPROFILE%\.peers-team\outbox` and keep the relay URL in quotes:

```powershell
peers-reporter.exe `
  --relay-url "wss://relay.example.com" `
  --relay-host-id "<HOST_ID>" `
  --relay-host-pub "<SIGN_PUB>" `
  --token-file "$env:USERPROFILE\.peers-team\device.token" `
  --peer-id "<DEVICE_PEER_ID>" `
  --outbox "$env:USERPROFILE\.peers-team\outbox"
```

Environment-variable equivalents (prefer `--token-file` or `PEERS_DEVICE_TOKEN` — checked in order `PEERS_TEAM_TOKEN`, `PEERS_DEVICE_TOKEN`, `TEAMD_DEVICE_TOKEN` — over passing `--token` on argv; optional `--verify-dir <DIR>` scans `.herdr/verify` and `--task-map <PATH>` maps `fork_id` to `task_id`):

```bash
export PEERS_RELAY_URL="wss://relay.example.com"
export PEERS_RELAY_HOST_ID="<HOST_ID>"
export PEERS_RELAY_HOST_PUB="<SIGN_PUB>"
export PEERS_DEVICE_TOKEN="<DEVICE_TOKEN>"
```

Expected success checkpoint: the device appears in **⑥ 팀원·장치**, `last_seen_at` updates, and evidence/heartbeat delivery continues after temporarily interrupting direct teamd access. The relay itself remains blind; successful delivery is proven at the teamd device/task state, not by inspecting plaintext on the relay.

### Service-manager notes

- macOS installer path uses a user `launchd` agent.
- Linux installer path uses `systemd --user`.
- Windows installer path uses a Scheduled Task at logon.

The generated 3-OS installers are direct teamd-URL oriented. For relay mode, install the reporter service manually or adapt the service environment to include `PEERS_RELAY_URL`, `PEERS_RELAY_HOST_ID`, and `PEERS_RELAY_HOST_PUB`.

---

<a id="cloudflare-access-and-mcp-bearer-bypass"></a>

## 10. Cloudflare Access and `/mcp` Bearer bypass

Cloudflare Access can protect the human console while still allowing machine-to-machine MCP calls. The crucial rule is:

> Bypass Cloudflare Access only for the exact `/mcp` machine path. Do not bypass the whole hostname. `teamd` still enforces the device Bearer token on `/mcp`.

### Verify what layer is answering

Without a token:

```bash
curl -i -X POST "https://team.example.com/mcp" \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"ping"}'
```

Desired teamd behavior in authenticated production mode:

```text
HTTP/... 401
Content-Type: application/json

{"jsonrpc":"2.0","id":null,"error":{"code":-32001,"message":"Authorization required: supply Bearer device token or authenticated session."}}
```

Undesired Cloudflare interception looks like one of these:

```text
HTTP/... 302
Location: https://<team>.cloudflareaccess.com/...
```

or an HTML login/error page even though the request used `Content-Type: application/json`.

With a valid token:

```bash
curl -i -X POST "https://team.example.com/mcp" \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer <DEVICE_TOKEN>" \
  -d '{"jsonrpc":"2.0","id":1,"method":"ping"}'
```

Expected success checkpoint: HTTP `200` plus a JSON-RPC body containing `"result":{}`. If you receive HTML, Cloudflare Access or another edge proxy is still intercepting the path before teamd.

### Policy checklist

1. Put the human console behind Cloudflare Access as normal.
2. Add a narrowly-scoped Access rule/application path for `/mcp` that bypasses interactive login for machine requests.
3. Do not weaken device authorization: `/mcp` must still require a valid Bearer token in production auth mode.
4. Verify both negative and positive cases: no token → JSON `401`; valid token → JSON-RPC `200`.
5. Do not use browser cookies as the automation contract; MCP clients should use the device Bearer token.

---

## 11. Error table

| Symptom | Most likely cause | Exact one-line fix |
|---|---|---|
| `401 Invalid or revoked MCP device Bearer token` | token revoked, rotated, truncated, or extra whitespace | Rotate via `POST /api/devices/<host_id>/rotate-token` (duplicate `POST /api/devices/mcp-token` returns HTTP `409`) or re-copy the token, then run `curl -fsS -X POST "<TEAM_URL>/mcp" -H "Authorization: Bearer <DEVICE_TOKEN>" -H 'Content-Type: application/json' -d '{"jsonrpc":"2.0","id":1,"method":"ping"}'`. |
| `401 Authorization required: supply Bearer device token or authenticated session` | no `Authorization` header reached teamd | Add `-H "Authorization: Bearer <DEVICE_TOKEN>"` to the exact `/mcp` POST or configure the client header. |
| `403` or HTML from Cloudflare Access | interactive Access policy intercepts `/mcp` before teamd | Create/verify a Cloudflare Access bypass scoped only to `/mcp`, then confirm no-token requests return JSON `401`, not HTML. |
| `404` | wrong path, wrong port, or reverse proxy route missing | Use `<TEAM_URL>/mcp` exactly — not `/`, `/sse`, or `/api/mcp` — and verify `curl -fsS <TEAM_URL>/health`. |
| JSON-RPC `-32602 Invalid params` | missing `task_id`, unknown tool name, or `arguments` not an object | Send `params={"name":"<valid_tool>","arguments":{...}}` with all required fields such as `task_id`. |
| JSON-RPC `-32601 Method not found` | client used a non-supported method | Use only `initialize`, `ping`, `tools/list`, `tools/call`, and `notifications/initialized`. |
| JSON-RPC `-32700 Parse error` | malformed JSON or shell quoting ate quotes | Use single quotes around the JSON in POSIX shells or here-doc/`--data-binary` instead of nested unescaped quotes. |
| HTTP `400` with `Invalid Request` | missing `jsonrpc":"2.0"` or missing `method` | Include both top-level fields in every request. |
| TLS certificate error | invalid/expired edge certificate or wrong hostname | Fix the certificate for `team.example.com`; do not bypass TLS verification in production. |
| CORS error in a browser-based client | browser Origin/Referer policy blocks cross-origin use | Run the MCP client as a native/desktop client or put MCP on the same trusted origin; do not solve CORS by weakening Bearer auth. |
| Client stays `loading`/`disconnected` | wrong remote key (`url` vs `serverUrl` vs `httpUrl`) or stale config file | Open the client's real MCP config editor, use the exact key for that client, restart/refresh, then rerun `initialize`. |
| `Task … stays …: an agent cannot mark work done itself` | agents cannot finish a task themselves | Follow the message: move the task to `verifying`, or leave it when it already waits for its check or merge. See 5.4. |
| `You did the work of task …` | the implementer and the verifier share one device token | Issue a separate token for the verifying agent. |
| `submit_evidence` reports `same_model_family` | verifier and implementer are in the same model family | Use a verifier from a different model family and include accurate `producer_model` and `assignee_model`. |
| `submit_evidence` reports `missing_pass_evidence` | pass verdict lacks commands or artifacts | Provide non-empty `checked_commands` and `artifacts`, then retry with a new idempotency key for a genuinely new verdict. |
| `target_head_mismatch` or `late_evidence` | evidence was produced for a stale commit/fork | Re-verify the current `fork_id`/`target_head` and resubmit with a fresh idempotency key. |

---

## 12. Operational checklist

Before saying an MCP setup is complete, verify:

- [ ] `curl <TEAM_URL>/health` returns `{"ok":true,"engine":"rust",...}`
- [ ] `initialize` returns JSON-RPC `200`, not HTML
- [ ] `tools/list` shows exactly 21 tools
- [ ] `team_overview` succeeds
- [ ] `next_task` returns `actionable_tasks`, `waiting_tasks`, `open_inbox`, and `recent_resolved_adrs`
- [ ] the client config file does not commit the raw token to git
- [ ] Cloudflare Access negative test returns JSON `401`, not an HTML login page
- [ ] the agent prompt includes the one-way-door escalation rule

---

## Documentation Hub

[README](../README.md) · [Quickstart](./quickstart.md) · [MCP Guide](./mcp-guide.md) · [Onboarding](./onboarding.md) · [Deploy](./deploy.md) · [Troubleshooting](./troubleshooting.md) · [Korean README](../README.ko.md)
