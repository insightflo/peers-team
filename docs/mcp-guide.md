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
  B --> C["8 MCP tools"]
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

Visible success check: **무설치 MCP 키 발급됨**, **도구 8종 활성**, an endpoint ending in `/mcp`, and a fingerprint.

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
    "heartbeat",
    "submit_evidence",
    "open_decision",
    "check_decisions"
  ]
}
```

The raw token is returned only at issuance/rotation time. The database stores a SHA-256 hash, not the plaintext token. If the same explicit `host_id` is reused, the endpoint rotates that device's token.

---

## 3. Verify connectivity before configuring a client

Replace `<TEAM_URL>` and `<DEVICE_TOKEN>` first. This is the canonical one-line JSON-RPC probe:

```bash
curl -fsS -X POST "<TEAM_URL>/mcp" -H "Content-Type: application/json" -H "Authorization: Bearer <DEVICE_TOKEN>" -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"probe","version":"1.0"}}}'
```

Expected success checkpoint:

```json
{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"peers-team","version":"0.2.0"},"instructions":"peers-team zero-install MCP server. ..."}}
```

Also verify the tool inventory:

```bash
curl -fsS -X POST "<TEAM_URL>/mcp" -H "Content-Type: application/json" -H "Authorization: Bearer <DEVICE_TOKEN>" -d '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}'
```

Expected success checkpoint: `result.tools` contains exactly these 8 tool names:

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

Expected success checkpoint: `peers-team` is listed as an HTTP MCP server. Inside Claude Code, `/mcp` or the client's MCP panel should show the 8 peers-team tools.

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

Expected success checkpoint: Cursor's MCP/tools panel shows `peers-team` and exposes the 8 tools.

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

Expected success checkpoint: `peers-team` is connected rather than permanently `loading` or `disconnected`, and the 8 tools appear in Cascade/Devin.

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

Expected success checkpoint: Antigravity's MCP manager shows `peers-team` connected and lists the 8 tools.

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

Expected success checkpoint: `/mcp` inside Gemini CLI shows `peers-team` and the 8 tools.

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

All tool calls use:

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

### 5.1 `team_overview`

Purpose: fetch project/milestone KPI summary, repository TODO progress, and pending decision counts.

Arguments: optional `project_id`, `milestone_id`.

Minimal example:

```json
{"name":"team_overview","arguments":{}}
```

Use it when: starting a session, summarizing portfolio state, or checking whether work is blocked.

### 5.2 `list_tasks`

Purpose: list tasks filtered by project, milestone, status, or area.

Arguments: optional `project_id`, `milestone_id`, `status`, `area_id`.

Minimal example:

```json
{"name":"list_tasks","arguments":{"status":"queued","area_id":"docs"}}
```

Use it when: inspecting the board before choosing work. `status` may be a comma-separated list accepted by the server-side task listing API.

### 5.3 `next_task`

Purpose: return actionable queued/dispatched/accepted/running tasks, open human inbox items, and recent resolved ADR decisions.

Arguments: optional `project_id`, `area_id`, `host_id`.

Minimal example:

```json
{"name":"next_task","arguments":{}}
```

Important behavior: the result is not just a single task. `structuredContent` contains:

- `caller`
- `actionable_tasks`
- `open_inbox`
- `recent_resolved_adrs`

Use it when: starting the autonomous loop. Always inspect `open_inbox` and recent ADRs before selecting implementation work.

### 5.4 `claim_task`

Purpose: claim or transition a task status and broadcast a live console update.

Required: `task_id`.

Optional: `status`, `actor`, `close_reason`.

Allowed status values in the exposed schema:

```text
queued, dispatched, accepted, running, verifying, verified, done, blocked, cancelled
```

Minimal example:

```json
{"name":"claim_task","arguments":{"task_id":"T-abc123","status":"running"}}
```

Use it when: starting work. Do not use it as a self-approved completion mechanism; completion still requires independent evidence.

### 5.5 `heartbeat`

Purpose: refresh device online status and optionally refresh the active task lease.

Arguments: optional `host_id`, `display_name`, `task_id`, `fork_id`, `phase`, `task_kind`.

Minimal example:

```json
{"name":"heartbeat","arguments":{"task_id":"T-abc123","fork_id":"fork-01","phase":"coding"}}
```

Security behavior: when the call is authenticated by a device Bearer token, the server binds `host_id` to that token's device and ignores attempts to spoof another device. Every authenticated MCP call also updates the device's `last_seen_at`, so an active MCP session is already a lightweight liveness signal; explicit heartbeats are still important for task lease state.

### 5.6 `submit_evidence`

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
- The verifier model family must differ from the implementer model family. Include `assignee_model` when the verifier knows the implementer model; `coder_model` is accepted by the MCP schema as a client-facing label, but the validator's compatibility path is `assignee_model`.
- If cross-device verification is required server-side, the verifier cannot be the same device as the assignee.
- `one-way` evidence opens or reuses a blocking risk/decision thread for human review instead of silently treating the change as safe.
- Use a stable `idempotency_key` for retries. Replaying the same key returns the cached result instead of duplicating audit/evidence rows.

### 5.7 `open_decision`

Purpose: open a decision, risk, blocker, agreement, or note thread for the human operator.

Required: `title`, `body`.

Optional: `project_id`, `kind`, `severity`, `area_id`, `task_id`, `needs_human`, `author`.

Allowed `kind` values in the exposed schema: `decision`, `risk`, `blocker`, `agreement`, `note`.

Allowed `severity` values: `info`, `warn`, `critical`.

Minimal example:

```json
{
  "name":"open_decision",
  "arguments":{
    "title":"Approve production migration?",
    "body":"The task changes a production migration path. Choose approve, revise, or cancel.",
    "kind":"decision",
    "severity":"critical",
    "task_id":"T-abc123",
    "needs_human":true
  }
}
```

Use it when: requirements are ambiguous, implementation would cross an area boundary, or the action is a one-way door.

### 5.8 `check_decisions`

Purpose: inspect inbox items and decision/ADR threads so agents follow human rulings.

Arguments: optional `project_id`, `status`.

Allowed `status` values: `open`, `needs_human`, `resolved`, `all`.

Minimal example:

```json
{"name":"check_decisions","arguments":{"status":"needs_human"}}
```

Use it when: before starting new work, after opening a decision, and before retrying a blocked task.

---

## 6. Recommended autonomous agent loop

```mermaid
sequenceDiagram
  participant A as Agent
  participant M as teamd MCP
  participant H as Human console
  A->>M: team_overview + next_task
  M-->>A: actionable tasks + inbox + resolved ADRs
  A->>M: claim_task(task_id, running)
  loop active work
    A->>M: heartbeat(task_id, fork_id, phase)
  end
  alt ambiguity or one-way door
    A->>M: open_decision(needs_human=true)
    M-->>H: decision card / push when broker configured
    A->>M: check_decisions(status)
  else normal completion path
    A->>M: submit_evidence(independent verifier verdict)
    M-->>A: accepted / rework / blocked / human review
  end
```

Operational loop:

1. Call `team_overview` if you lack project context.
2. Call `next_task` and read `actionable_tasks`, `open_inbox`, and `recent_resolved_adrs` together.
3. Select one task whose area and dependencies are clear.
4. Call `claim_task` with `status: "running"`.
5. Send `heartbeat` while actively working, including `fork_id` and `phase` when available.
6. Stop and call `open_decision` when any of these appear:
   - ambiguous requirements or conflicting instructions
   - production deployment, migration, deletion, payment, refund, or security policy impact
   - a required file outside the task's approved `scope_globs`
   - irreversible or difficult-to-reverse operation — a **one-way door**
7. Do not self-certify. Arrange an independent verifier and call `submit_evidence` with real commands and artifacts.
8. Call `check_decisions` before resuming blocked work or starting another dependent task.

---

## 7. Starter prompt templates

### 7.1 Autonomous task pickup

```text
You are connected to the peers-team MCP server. Start with team_overview and next_task. Read open_inbox and recent_resolved_adrs before choosing work. Pick exactly one clearly scoped actionable task, claim it with claim_task(status="running"), and send heartbeat updates while working. Stay inside the task area's approved scope_globs. If requirements are ambiguous, if a needed file is outside scope, or if the change is a one-way door (production, migration, deletion, payment, refund, security), stop and call open_decision instead of guessing. Do not mark work done by yourself; arrange independent verification and submit_evidence with checked_commands, artifacts, producer_model, assignee_model, merge_danger, and an idempotency_key.
```

### 7.2 Independent PR/task verification

```text
Act as an independent verifier, not the implementer. Use list_tasks and inspect the target task's task_id, fork_id, target_head, area, and branch. Reproduce the relevant checks yourself; do not trust the coder's summary. Verify that changed files stay within the area scope and that the checked commands actually passed. Then call submit_evidence exactly once with decision pass/rework/fail/human, a producer_model different from the implementer's model family, assignee_model, checked_commands, artifacts, merge_danger.door, merge_danger.blast_radius, and a stable idempotency_key. If evidence is insufficient or the door is one-way, choose rework or human rather than pass.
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
4. Rotate by reissuing an MCP token with the same explicit `host_id`; the old raw token is replaced by a new hash.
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

- **Rotation:** issue a new token for the same `host_id`; update all client configs; verify with `initialize`.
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
# {"ok":true,"version":"0.2.0","relay":"peers-relay","contract":"1.13","passes":"off"}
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
peers-reporter \
  --relay-url wss://relay.example.com \
  --relay-host-id <HOST_ID> \
  --relay-host-pub <SIGN_PUB> \
  --token <DEVICE_TOKEN> \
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
  --token "<DEVICE_TOKEN>" `
  --peer-id "<DEVICE_PEER_ID>" `
  --outbox "$env:USERPROFILE\.peers-team\outbox"
```

Environment-variable equivalents:

```bash
export PEERS_RELAY_URL="wss://relay.example.com"
export PEERS_RELAY_HOST_ID="<HOST_ID>"
export PEERS_RELAY_HOST_PUB="<SIGN_PUB>"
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
| `401 Invalid or revoked MCP device Bearer token` | token revoked, rotated, truncated, or extra whitespace | Reissue/re-copy the token, then run `curl -fsS -X POST "<TEAM_URL>/mcp" -H "Authorization: Bearer <DEVICE_TOKEN>" -H 'Content-Type: application/json' -d '{"jsonrpc":"2.0","id":1,"method":"ping"}'`. |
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
| `submit_evidence` reports `same_model_family` | verifier and implementer are in the same model family | Use a verifier from a different model family and include accurate `producer_model` and `assignee_model`. |
| `submit_evidence` reports `missing_pass_evidence` | pass verdict lacks commands or artifacts | Provide non-empty `checked_commands` and `artifacts`, then retry with a new idempotency key for a genuinely new verdict. |
| `target_head_mismatch` or `late_evidence` | evidence was produced for a stale commit/fork | Re-verify the current `fork_id`/`target_head` and resubmit with a fresh idempotency key. |

---

## 12. Operational checklist

Before saying an MCP setup is complete, verify:

- [ ] `curl <TEAM_URL>/health` returns `{"ok":true,"engine":"rust",...}`
- [ ] `initialize` returns JSON-RPC `200`, not HTML
- [ ] `tools/list` shows exactly 8 tools
- [ ] `team_overview` succeeds
- [ ] `next_task` returns `actionable_tasks`, `open_inbox`, and `recent_resolved_adrs`
- [ ] the client config file does not commit the raw token to git
- [ ] Cloudflare Access negative test returns JSON `401`, not an HTML login page
- [ ] the agent prompt includes the one-way-door escalation rule

---

## Documentation Hub

[README](../README.md) · [Quickstart](./quickstart.md) · [MCP Guide](./mcp-guide.md) · [Onboarding](./onboarding.md) · [Deploy](./deploy.md) · [Troubleshooting](./troubleshooting.md) · [Korean README](../README.ko.md)
