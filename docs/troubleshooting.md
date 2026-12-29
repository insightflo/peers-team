# peers-team Troubleshooting Encyclopedia

Start with the symptom you can observe, not with the component you suspect. Every section gives a fast decision path, exact diagnostics, the likely causes, and the verification that proves the fix.

> **Redaction rule:** never paste device tokens, enrollment codes, session cookies, Cloudflare secrets, or private hostnames into tickets/chat. Replace them with `<DEVICE_TOKEN>`, `<ENROLL_CODE>`, and `team.example.com`/`relay.example.com` examples.

---

## 1. Universal first-response checklist

Run these before changing configuration.

### 1.1 teamd health

```bash
curl -i --max-time 5 "<TEAM_URL>/health"
```

Healthy checkpoint:

```json
{"ok":true,"engine":"rust","version":"0.2.0"}
```

Interpretation:

- `200` JSON → teamd is reachable; investigate auth/client/proxy layers next.
- connection refused/timeout → service, bind address, port, firewall, DNS, or network path.
- HTML/redirect → a reverse proxy or access layer is answering instead of teamd JSON.

### 1.2 relay health

```bash
curl -i --max-time 5 "https://relay.example.com/healthz"
```

Healthy checkpoint:

```json
{"ok":true,"version":"0.2.0","relay":"peers-relay","contract":"1.13","passes":"off"}
```

The contract value is the string `"1.13"`, not the number `13`.

### 1.3 Self-diagnosis with `scripts/peers-doctor.sh`

```bash
scripts/peers-doctor.sh --json --url "<TEAM_URL>" --relay-url "https://relay.example.com"
```

Run [scripts/peers-doctor.sh](../scripts/peers-doctor.sh) first to collect structured JSON checks for `/health`, `/mcp`, relay `/healthz`, auth/token permissions, outbox backlog, and `areas.json`; then use the manual recipes below for deeper inspection.

### 1.4 Linux teamd service logs

```bash
journalctl -u peers-teamd -n 120 --no-pager
journalctl -u peers-relay -n 120 --no-pager
```

Look for bind failures, missing env keys, relay key errors, auth misconfiguration, or repeated restarts.

### 1.5 macOS reporter service

```bash
launchctl list | grep -i peers
```

For the generated user agent, inspect the plist and logs under the user's peers-team config directory. A missing row means the agent is not loaded; a present row does not by itself prove successful delivery.

### 1.6 Windows reporter task

```powershell
schtasks /query /tn PeersTeamReporter /v /fo LIST
schtasks /run /tn PeersTeamReporter
schtasks /query /tn PeersTeamReporter
```

Check `Last Run Result`, command path, and whether the task is enabled for the correct user logon.

---

## 2. Master decision tree

```mermaid
flowchart TD
  A["Observed failure"] --> B{"Does /health return JSON 200?"}
  B -- "No: connection error" --> C["Can't Connect path"]
  B -- "No: HTML/redirect" --> D["Proxy / Access path"]
  B -- "Yes" --> E{"Which surface fails?"}
  E -- "Console login" --> F["401 Login Loop path"]
  E -- "Live console freezes" --> G["SSE Disconnected path"]
  E -- "MCP call" --> H["MCP error table / token path"]
  E -- "Remote reporter" --> I["Heartbeat Stale path"]
  E -- "Relay" --> J["Relay Offline path"]
  E -- "Windows command" --> K["PowerShell Quoting path"]
```

---

## 3. Symptom: Can't Connect

### Fast split

Run health from the same machine that runs teamd:

```bash
curl -i --max-time 5 "http://127.0.0.1:8787/health"
```

Then run it from the client machine using the remote URL:

```bash
curl -i --max-time 5 "<TEAM_URL>/health"
```

### Branch A — local loopback also fails

Likely causes:

1. `teamd` is not running.
2. It bound a different host/port.
3. It exited after a configuration error.
4. Another process occupies the port.

Diagnostics:

```bash
journalctl -u peers-teamd -n 120 --no-pager    # systemd host
ps aux | grep '[t]eamd'                         # process check
```

Expected healthy startup line:

```text
teamd (rust) listening on http://<host>:<port> db=<path> auth_mode=<mode>
```

Fix path:

- Start the correct binary with explicit `--host` and `--port`.
- If the port is occupied, choose another port or stop the old process deliberately.
- If the database path is wrong, restart with the intended `--db` path; do not delete the database as a diagnostic shortcut.

Verify:

```bash
curl -fsS "http://127.0.0.1:8787/health"
```

### Branch B — loopback works, remote access fails

Likely causes:

1. `teamd` is bound to `127.0.0.1` rather than the LAN/public interface.
2. Firewall/security group blocks the port.
3. DNS points to the wrong host.
4. Reverse proxy/TLS is misconfigured.
5. Cloudflare Access intercepts before the backend.

Decision order:

1. Confirm the intended production architecture: direct HTTPS, reverse proxy, tunnel, or relay.
2. Confirm the server listens where the proxy expects it.
3. Test the backend health locally on the server.
4. Test the proxy public health URL.
5. Compare response headers/body: JSON means backend; HTML/redirect means edge/access layer.

Fix path:

- For reverse proxy deployment, keep teamd on loopback if the proxy is local and proxy to `127.0.0.1:8787`.
- For direct remote access, bind deliberately and protect with auth/firewall; do not accidentally expose no-auth mode.
- For Cloudflare, separate console access policy from machine `/mcp` bearer behavior.

Verify:

```bash
curl -i --max-time 5 "https://team.example.com/health"
```

Success is JSON `200`, not an HTML page.

---

## 4. Symptom: 401 Login Loop

First separate **human console login** from **device/MCP Bearer auth**. They are related but not interchangeable.

### 4.1 Human password login loops or returns 401

Checklist:

1. Correct env variable is `TEAMD_ADMIN_PASSWORD_HASH`, not `TEAMD_AUTH_PASSWORD_HASH`.
2. Generate the hash with the same binary/version family:
   ```bash
   teamd --hash-password-stdin
   ```
3. `TEAMD_SESSION_SECRET` is stable and long enough; changing it invalidates old sessions.
4. Browser time is reasonably correct.
5. Cookies are not blocked.
6. If teamd sits behind a reverse proxy, the proxy must preserve the scheme/host needed for cookie behavior. A `Secure` cookie will not be sent by the browser over plain HTTP.

Diagnostics:

```bash
journalctl -u peers-teamd -n 120 --no-pager
```

Then test login API shape rather than repeatedly using the UI:

```bash
curl -i -X POST "<TEAM_URL>/api/auth/login" \
  -H 'Content-Type: application/json' \
  -d '{"username":"<ADMIN_USER>","password":"<PASSWORD>"}'
```

Expected success checkpoint: JSON `200` plus a session cookie. Repeated failures can trigger rate limiting; stop scripted retries and fix the credential/hash first.

### 4.2 Cloudflare Access login loop

Likely causes:

1. Cloudflare Access succeeds at the edge but teamd rejects the JWT because audience, issuer/team domain, or allowed email does not match.
2. teamd expects Cloudflare JWT but the edge does not forward `Cf-Access-Jwt-Assertion` or `CF_Authorization`.
3. The user is not in the allowed email list.
4. A broad machine bypass accidentally bypasses the human console too, creating inconsistent auth behavior.

Fix path:

- Verify `TEAMD_CF_AUD`, `TEAMD_CF_TEAM_DOMAIN`, and `TEAMD_CF_ALLOWED_EMAILS` exactly against the Access application.
- Keep the interactive console protected; scope any machine bypass narrowly to `/mcp`.
- Do not debug Cloudflare by disabling all auth permanently.

Verify:

- Browser reaches console after Access login.
- API calls that require human auth do not return 401.
- `/mcp` without Bearer still returns JSON `401`, not Cloudflare HTML.

### 4.3 MCP/device Bearer 401

Typical body:

```json
{"jsonrpc":"2.0","id":null,"error":{"code":-32001,"message":"Invalid or revoked MCP device Bearer token."}}
```

Causes:

- token revoked or rotated;
- copied with whitespace/truncation;
- wrong teamd environment;
- device identity reused incorrectly.

Fix in one line (rotate the existing device token; calling `POST /api/devices/mcp-token` for an already-registered `host_id` returns HTTP `409 Conflict` unless you unregister it first):

```bash
curl -fsS -X POST "<TEAM_URL>/api/devices/<host_id>/rotate-token"
```

Then update the client config (or token file) with the new raw token and verify `initialize`. In authenticated production mode, rotate through the console or an authenticated human session rather than unauthenticated API access.

---

## 5. Symptom: SSE Disconnected / Console stops updating

The console uses Server-Sent Events at `/api/team/stream` for live updates.

### Confirm the stream directly

```bash
curl -N --max-time 15 -H 'Accept: text/event-stream' "<TEAM_URL>/api/team/stream"
```

Healthy checkpoint: the connection remains open and emits event data when state changes. Use `Ctrl+C` to end the test.

### Decision split

#### A. Stream never starts or immediately returns 401/HTML

Cause: auth/proxy layer, not SSE itself.

Fix: solve login/access first. In password mode use an authenticated browser session; do not embed session cookies in shared commands.

#### B. Stream starts locally but drops through proxy

Likely causes:

- reverse proxy buffering;
- short proxy read timeout;
- HTTP/2 or compression behavior that breaks long-lived events;
- tunnel idle timeout;
- browser sleep/network transition.

Fix path:

1. Disable response buffering for `/api/team/stream` in the reverse proxy.
2. Raise read/idle timeouts for SSE.
3. Do not compress or transform event-stream responses.
4. Confirm browser reconnect behavior after network recovery.

The console includes wake recovery logic: it probes/reconnects on `visibilitychange`, `pageshow`, `online`, and clock jumps detected when the interval delta exceeds about 10 seconds. If manual refresh works but automatic recovery never happens, test another browser/profile and inspect browser console errors.

#### C. Stream is open but no rows update

Cause may be data-plane rather than transport: no state change is occurring, wrong project filter, or device/agent is not reporting.

Verify:

```bash
curl -fsS "<TEAM_URL>/health"
./scripts/pt --url "<TEAM_URL>" status
```

If `pt` cannot authenticate, solve auth first. If tasks exist but devices are stale, continue with [Agent Heartbeat Stale](#7-symptom-agent-heartbeat-stale).

---

## 6. Symptom: Relay Offline

### Fast split

```bash
curl -i --max-time 5 "https://relay.example.com/healthz"
```

#### A. `/healthz` fails

The relay or its edge/proxy is down. Check service logs:

```bash
journalctl -u peers-relay -n 120 --no-pager
```

For immutable release deployments, confirm the current symlink and service environment:

```bash
readlink -f /opt/peers-team/current
systemctl cat peers-relay
```

#### B. `/healthz` works but teamd has no uplink

Look for the startup line:

```text
teamd relay uplink: url=wss://relay.example.com host_id=<HOST_ID> sign_pub=<SIGN_PUB>
```

If absent:

- `TEAMD_RELAY_URL`/`--relay-url` is missing;
- `TEAMD_RELAY_KEY_FILE`/`--relay-key-file` is missing or unreadable;
- teamd started before relay configuration was added;
- systemd override/environment file was edited but the service was not restarted/reloaded correctly.

Diagnostics:

```bash
systemctl cat peers-teamd
journalctl -u peers-teamd -n 160 --no-pager
```

#### C. teamd uplink exists but reporters cannot connect

Check pinning first:

- `--relay-host-id` must be the 26-character relay `host_id` of the target teamd.
- `--relay-host-pub` must be the matching Ed25519 `sign_pub`.
- `--relay-url` must be the relay WebSocket URL, not the teamd HTTP URL.

Do not confuse:

- `PEERS_RELAY_HOST_ID` / `PEERS_RELAY_HOST_PUB` — pinned target teamd relay identity
- `PEERS_HOST_ID` — local reporter identity used by `scripts/run-reporter.sh` as `--peer-id`

#### D. Generic MCP client fails with relay URL

Expected cause: generic MCP clients speak ordinary HTTP MCP, not peers-relay's binary/E2EE framing. Do not put `wss://relay.example.com` into a generic MCP `url`/`serverUrl`/`httpUrl` field. Use HTTPS `<TEAM_URL>/mcp` for generic MCP and reserve relay mode for `peers-reporter` or relay-aware clients.

Verify after fixing:

1. Relay `/healthz` returns contract `"1.13"`.
2. teamd prints relay uplink `host_id`/`sign_pub`.
3. Reporter appears/updates in **⑥ 팀원·장치**.
4. Heartbeat/evidence succeeds after direct inbound access is disabled.

---

## 7. Symptom: Agent Heartbeat Stale

First distinguish device liveness from task lease freshness:

- Any authenticated MCP call updates the device `last_seen_at` lightly.
- A task lease needs explicit task heartbeat/state continuity while the task is active.
- A reporter can be online as a service but stale for a specific task if `task_id`, `fork_id`, or outbox delivery is wrong.

### Diagnostics by OS

macOS:

```bash
launchctl list | grep -i peers
```

Linux user service:

```bash
systemctl --user status peers-team-reporter.service --no-pager
journalctl --user -u peers-team-reporter.service -n 120 --no-pager
```

Linux system teamd service:

```bash
journalctl -u peers-teamd -n 120 --no-pager
```

Windows:

```powershell
schtasks /query /tn PeersTeamReporter /v /fo LIST
```

### Outbox inspection

Default reporter outbox:

```text
~/.peers-team/outbox
```

A growing backlog means delivery is failing, not merely delayed. Run a one-shot flush/scanned delivery when the binary is configured:

```bash
# Create the token file (mode 0600) without putting the token in shell history:
mkdir -p ~/.config/peers-team && chmod 700 ~/.config/peers-team
(umask 077 && trap 'stty echo' EXIT && printf 'Token: ' >&2 && stty -echo && IFS= read -r tok && printf '\n' >&2 && printf '%s' "$tok" > ~/.config/peers-team/device.token)
chmod 600 ~/.config/peers-team/device.token

peers-reporter \
  --teamd-url "<TEAM_URL>" \
  --token-file "$HOME/.config/peers-team/device.token" \
  --peer-id "<PEER_ID>" \
  --outbox "$HOME/.peers-team/outbox" \
  --flush-once
```

Pass credentials via `--token-file <PATH>` (`0600` recommended) or the `PEERS_DEVICE_TOKEN` environment variable (env fallback order: `PEERS_TEAM_TOKEN`, `PEERS_DEVICE_TOKEN`, `TEAMD_DEVICE_TOKEN`) rather than `--token` on argv so tokens are not exposed in process listings. Optional flags: `--verify-dir <DIR>` scans `.herdr/verify` artifacts and `--task-map <PATH>` maps `fork_id` to `task_id` via JSON.

For relay mode, include `--relay-url`, `--relay-host-id`, and `--relay-host-pub` instead of relying on direct `<TEAM_URL>` access.

### Common causes and fixes

| Cause | Evidence | Fix |
|---|---|---|
| Service not running | no launchd/systemd/schtasks row | reinstall/start service, then verify device appears |
| Linux user service stopped at logout | the device goes offline when you log out | `sudo loginctl enable-linger "$(id -un)"` |
| Token revoked/rotated | repeated 401 in reporter logs | rotate via `POST /api/devices/<host_id>/rotate-token` (duplicate `mcp-token` registration returns `409`) and update service env/file |
| Wrong teamd URL | connection refused/DNS/TLS errors | correct `<TEAM_URL>` or relay settings |
| Clock skew | timestamps/lease behavior inconsistent | enable OS time sync and retry |
| Outbox full/corrupt path | flush errors or backlog at `--max-files` | inspect files, fix auth/network, then flush; do not delete evidence casually |
| Wrong task/fork binding | heartbeat/evidence rejected for task | re-read current `task_id`/`fork_id`/`target_head` |
| Device spoofing prevented | host binding mismatch | use the token belonging to the intended device host |

Verify recovery:

1. Device `last_seen_at` updates in **⑥ 팀원·장치**.
2. Task heartbeat appears in task state/audit.
3. Outbox count decreases after connectivity is restored.
4. No repeated 401/403 in service logs.

---

## 8. Symptom: Windows PowerShell Quoting Failures

### Rule 1 — use `curl.exe`, not legacy `curl` alias

In Windows PowerShell, `curl` may resolve to `Invoke-WebRequest` rather than the curl executable. Use:

```powershell
curl.exe -i --max-time 5 "<TEAM_URL>/health"
```

### Rule 2 — do not use bash single-quote JSON rules in PowerShell

 fragile:

```powershell
curl.exe -X POST "<TEAM_URL>/mcp" -H "Authorization: Bearer <DEVICE_TOKEN>" -d '{"jsonrpc":"2.0"}'
```

More robust PowerShell form:

```powershell
$Body = @{
  jsonrpc = "2.0"
  id = 1
  method = "ping"
} | ConvertTo-Json -Compress

curl.exe -X POST "<TEAM_URL>/mcp" `
  -H "Content-Type: application/json" `
  -H "Authorization: Bearer <DEVICE_TOKEN>" `
  --data-raw "$Body"
```

PowerShell line continuation uses the backtick `` ` ``, not bash's backslash `\`.

### Rule 3 — quote installer URLs as one argument

```powershell
irm "<TEAM_URL>/api/devices/installer?os=windows&code=<ONE_TIME_CODE>&teamd_url=<TEAM_URL>" | iex
```

If `irm` fails because of execution policy or network restrictions, download the script first, inspect it, then run the local file deliberately. Do not bypass execution policy globally just for convenience.

### Rule 4 — use Windows paths in Windows commands

```powershell
--outbox "$env:USERPROFILE\.peers-team\outbox"
```

Do not paste `~/.peers-team/outbox` into a native Windows service command and assume tilde expansion.

---

## 9. MCP-specific quick matrix

| Symptom | Most likely cause | First fix |
|---|---|---|
| HTML instead of JSON | Cloudflare/reverse proxy intercept | verify `/mcp` bypass and exact path |
| `401` JSON | missing/invalid/revoked Bearer | rotate via `POST /api/devices/<host_id>/rotate-token` (duplicate `mcp-token` registration returns `409`) and rerun `initialize` |
| `403` HTML | edge access denied | narrow `/mcp` machine bypass; do not bypass whole console |
| `404` | wrong endpoint | use `<TEAM_URL>/mcp` |
| `-32602` | invalid tool params | include required `task_id`; make `arguments` an object |
| `-32700` | malformed JSON | fix shell quoting/use `--data-binary` |
| TLS error | certificate/hostname mismatch | fix certificate; do not disable TLS verification in production |
| client `disconnected` | wrong config key | use `url`, `serverUrl`, or `httpUrl` required by that client |

Full tool contracts and client-specific snippets are in [the MCP guide](./mcp-guide.md).

---

## 10. Upgrade and rollback quick triage

Detailed production procedure: [Zero-downtime upgrade and atomic rollback](./deploy.md#zero-downtime-upgrade-and-atomic-rollback).

Use this quick decision path when an upgrade fails:

1. **Do not keep restarting blindly.** Capture `journalctl -u peers-teamd -n 120 --no-pager` and the exact release directory.
2. Confirm which release is active:
   ```bash
   readlink -f /opt/peers-team/current
   ```
3. Confirm the previous release directory still exists under `/opt/peers-team/releases/<sha-or-tag>`.
4. Confirm a backup exists and is restorable:
   ```bash
   ls -l /var/lib/peers-team/backups/teamd-*.db
   ```
5. Roll back the symlink atomically to the previous known-good release, restart the service, and verify `/health`.
6. Only after service recovery, investigate the new release in a non-production copy.

Never delete the database, evidence directory, or relay host key as an upgrade workaround.

---

## 11. Diagnostic recipes by component

### teamd

```bash
curl -fsS "<TEAM_URL>/health"
journalctl -u peers-teamd -n 120 --no-pager
systemctl cat peers-teamd
```

### peers-relay

```bash
curl -fsS "https://relay.example.com/healthz"
journalctl -u peers-relay -n 120 --no-pager
systemctl cat peers-relay
```

### peers-reporter on Linux user service

```bash
systemctl --user status peers-team-reporter.service --no-pager
journalctl --user -u peers-team-reporter.service -n 120 --no-pager
```

### peers-reporter on macOS launchd

```bash
launchctl list | grep -i peers
ls -la "$HOME/Library/LaunchAgents" | grep -i peers
```

### peers-reporter on Windows Scheduled Tasks

```powershell
schtasks /query /tn PeersTeamReporter /v /fo LIST
schtasks /end /tn PeersTeamReporter
schtasks /run /tn PeersTeamReporter
```

### `pt` API smoke

```bash
./scripts/pt --url "<TEAM_URL>" status
./scripts/pt --url "<TEAM_URL>" projects
./scripts/pt --url "<TEAM_URL>" areas
./scripts/pt --url "<TEAM_URL>" devices
```

If `pt` returns 401 in password/both mode, set `TEAMD_USER` and `TEAMD_PASSWORD` or use the local credential file mechanism described in `scripts/pt`. Do not put passwords in shared shell history.

---

## 12. Escalation packet

When asking for help, collect this redacted bundle:

```text
1. Symptom and first observed time
2. `<TEAM_URL>/health` status/body classification (not secrets)
3. `/mcp` result classification: JSON 200, JSON 401, HTML, redirect, timeout
4. relay `/healthz` result if relay is used
5. relevant `journalctl`/launchd/schtasks excerpts with secrets removed
6. OS, client type, config key used (`url`/`serverUrl`/`httpUrl`)
7. whether the failure is local loopback, LAN, reverse proxy, Cloudflare, or relay path
8. exact change made immediately before the failure
```

Do not include raw tokens, enrollment codes, session cookies, password hashes, Cloudflare secrets, or unredacted private infrastructure names.

---

## 13. Privacy & Security Quick FAQ and Bilingual Glossary (EN / KO)

### Privacy & Security FAQ (Troubleshooting Essentials)

- **Can `peers-relay` read task contents, tokens, or evidence?** No. `peers-relay` is stateless and blind—it forwards opaque E2EE frames and stores zero disk state or plaintext.
- **Are raw device tokens or enrollment codes stored in SQLite?** No. `teamd` stores SHA-256 hashes only; raw tokens are displayed once on creation/rotation, and enrollment codes are single-use and expiring.
- **Does the console depend on external CDNs or a SaaS control plane?** No. `web/team.html` is embedded directly in `teamd` with zero external CDNs, backed by local SQLite (WAL mode).
- **Does Cloudflare Access replace `/mcp` Bearer tokens?** No. Cloudflare Access guards the human console; `/mcp` machine access should use a narrow path bypass while `teamd` continues enforcing per-device Bearer tokens.

For the full Privacy & Security FAQ, see [Onboarding Playbook — Privacy & Security FAQ](./onboarding.md#8-privacy--security-faq).

### Bilingual Glossary Quick Reference (EN / KO)

| Term | English | 한국어 |
|---|---|---|
| **Area** | Approved path-ownership boundary (`scope_globs`) and integration branch | **영역** — 승인된 파일 경로 범위(`scope_globs`)와 통합 브랜치 소유 경계 |
| **Lease** | Time-bound task claim refreshed by heartbeat before watchdog recovery | **리스** — 하트비트로 갱신하는 시간 제한 작업 점유권 |
| **Evidence** | Independent verifier verdict binding commit, commands, artifacts, model, and merge danger | **증거** — 커밋·명령·산출물·모델·머지 위험을 묶은 독립 검증 결과 |
| **ADR** | Auditable human approval or architecture decision thread | **ADR** — 결정 스레드에 남는 추적 가능한 사람 승인·설계 결론 |
| **One-way Door** | Hard-to-reverse action (prod deploy, migration, deletion, security/payment) | **일방통행문** — 되돌리기 어려운 고위험 변경 (운영 배포·마이그레이션·삭제·보안) |
| **Blind E2EE Relay** | Outbound-only stateless relay forwarding encrypted frames with zero plaintext visibility | **블라인드 E2EE 릴레이** — 인바운드 포트 없이 암호문만 전달하는 무지식 중계기 |
| **Outbox** | Reporter-local atomic retry queue during hub/network outages | **아웃박스** — 네트워크·허브 장애 시 리포터가 보고를 안전하게 보관·재전송하는 대기열 |
| **WakeWatch** | Sleep/wake and network-change reconnect trigger (`visibilitychange`, `pageshow`, `online`) | **웨이크워치** — 절전 복귀·네트워크 변경 시 즉시 재연결을 시도하는 복구 로직 |

Full glossary and adoption criteria: [Onboarding Playbook — Bilingual Glossary](./onboarding.md#9-bilingual-glossary-en--ko).

---

## Documentation Hub

[README](../README.md) · [Quickstart](./quickstart.md) · [MCP Guide](./mcp-guide.md) · [Onboarding](./onboarding.md) · [Deploy](./deploy.md) · [Troubleshooting](./troubleshooting.md) · [Korean README](../README.ko.md)
