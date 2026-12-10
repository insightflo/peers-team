# Cloudflare Access (Zero Trust) Setup Guide

Protect the `peers-team` human web console (`team.example.com`) with Cloudflare Access email SSO while keeping `/mcp` (Streamable HTTP MCP) and worker device heartbeats working smoothly via `teamd`'s built-in Bearer token authentication.

---

## 1. Access Topology Overview

| Path / Hostname | Who calls it | Recommended Cloudflare Access Action | `teamd` Auth Handling |
|---|---|---|---|
| `team.example.com/*` (Console & `/api/*`) | Humans in browser | **Allow** by Email / Identity Provider | Verifies RS256 `Cf-Access-Jwt-Assertion` JWT via JWKS |
| `team.example.com/mcp` | AI agents (Claude Code, Cursor, Codex) | **Bypass** (Everyone) | `teamd` enforces `Authorization: Bearer <DEVICE_TOKEN>` |
| `team.example.com/health` | Monitoring / probes | **Bypass** (optional) | Read-only health JSON (no secrets) |
| `team.example.com/heartbeat`, `/evidence`, `/api/devices/enroll` | `peers-reporter` daemons | **Bypass** (if not using Blind E2EE relay) | `teamd` enforces device Bearer token or one-time enroll code |
| `relay.example.com/*` | `teamd` & `peers-reporter` over WSS | **No Access App** (public WSS endpoint) | End-to-end Ed25519 + X25519 encryption; relay is blind |

> **Why `/mcp` MUST bypass Cloudflare Access browser login:** AI coding clients send JSON-RPC `POST /mcp` with `Authorization: Bearer <DEVICE_TOKEN>` and cannot complete an interactive Cloudflare Access OTP/SSO browser redirect. Blocking `/mcp` with Access causes HTTP `302` or `403` errors.

---

## 2. Step 1 — Protect the Console with an Email Policy

1. Open **Cloudflare Zero Trust** -> **Access** -> **Applications** -> **Add an application** -> **Self-hosted**.
2. Set:
   - **Application name**: `peers-team Console`
   - **Application domain**: `team.example.com` (leave Path empty to cover `/`)
   - **Session duration**: `24 hours` (matches `teamd` default)
3. Add a **Policy**:
   - **Policy name**: `Team Operators`
   - **Action**: `Allow`
   - **Include rule**: **Emails** -> `admin@example.com` (or **Emails ending in** -> `@example.com`)
4. Save the application and copy:
   - **Application Audience (AUD) Tag** (`<CF_ACCESS_AUD_TAG>`)
   - Your **Team Domain** (e.g. `team.cloudflareaccess.com`)

---

## 3. Step 2 — Add the `/mcp` Bearer Bypass Application

Create a second path-scoped Self-hosted Application so Cloudflare Access passes `/mcp` traffic straight through to `teamd` (where `teamd` validates the per-device Bearer token):

1. **Access** -> **Applications** -> **Add an application** -> **Self-hosted**.
2. Set:
   - **Application name**: `peers-team MCP Endpoint`
   - **Subdomain / Domain**: `team.example.com`
   - **Path**: `mcp`
3. Add a **Policy**:
   - **Policy name**: `MCP Bearer Pass-Through`
   - **Action**: `Bypass`
   - **Include rule**: **Everyone**
4. Save. (If you also enroll remote `peers-reporter` daemons directly over HTTPS rather than through the Blind E2EE relay, repeat the same `Bypass` rule for `/heartbeat`, `/evidence`, and `/api/devices/enroll`.)

> **Security check:** Never run `TEAMD_AUTH_MODE=none` when bypassing `/mcp` on a public hostname. With `TEAMD_AUTH_MODE=cloudflare` or `both`, unauthenticated requests to `POST /mcp` are immediately rejected by `teamd` with HTTP `401` (`-32001 Authorization required`).

---

## 4. Step 3 — Service Token for CLI (`pt`) & CI Automation

When calling human-authenticated `/api/*` endpoints from scripts, CI pipelines, or `pt` through Cloudflare Access, use a **Cloudflare Access Service Token** instead of interactive browser cookies:

1. **Access** -> **Service Auth** -> **Service Tokens** -> **Create Service Token**.
2. Name it (e.g. `peers-team-cli`) and store the generated values securely (mode `0600`):
   - `CF_ACCESS_CLIENT_ID`
   - `CF_ACCESS_CLIENT_SECRET`
3. Edit the **peers-team Console** Access Application (`team.example.com`) and add a second policy:
   - **Policy name**: `CLI & CI Service Auth`
   - **Action**: `Service Auth`
   - **Include rule**: **Service Token** -> `peers-team-cli`
4. Pass both headers from automation:

```bash
curl -fsS https://team.example.com/api/team/overview \
  -H "CF-Access-Client-Id: ${CF_ACCESS_CLIENT_ID}" \
  -H "CF-Access-Client-Secret: ${CF_ACCESS_CLIENT_SECRET}"
```

*(Note: Service-Token JWTs do not carry a personal `email` claim. If your automation needs full `/api/*` access alongside `TEAMD_AUTH_MODE=both`, combine Service Auth headers with a signed `teamd` password session, or route agent workflows through `/mcp` with a device Bearer token.)*

---

## 5. Step 4 — Configure `teamd` JWT Verification

`teamd` cryptographically verifies Cloudflare Access RS256 signatures against `https://<TEAMD_CF_TEAM_DOMAIN>/cdn-cgi/access/certs` (cached 1h), checks `aud` against `TEAMD_CF_AUD`, and matches the JWT `email` against `TEAMD_CF_ALLOWED_EMAILS`.

### Option A: Docker Compose (`deploy/.env`)

See [deploy/.env.example](./.env.example):

```dotenv
# Use `cloudflare` (SSO only) or `both` (Cloudflare Access + local password fallback)
TEAMD_AUTH_MODE=both
TEAMD_ADMIN_USER=admin
TEAMD_ADMIN_PASSWORD_HASH=pbkdf2$...
TEAMD_SESSION_SECRET=<64-hex-chars>

TEAMD_CF_ALLOWED_EMAILS=admin@example.com,lead@example.com
TEAMD_CF_AUD=<CF_ACCESS_AUD_TAG>
TEAMD_CF_TEAM_DOMAIN=team.cloudflareaccess.com
```

### Option B: Bare-Metal / macOS (`scripts/set-auth.sh`)

```bash
# Preview without writing:
bash scripts/set-auth.sh --dry-run cloudflare "admin@example.com" "team.cloudflareaccess.com" "<CF_ACCESS_AUD_TAG>"

# Apply to chmod 600 ~/.config/peers-team/teamd.env:
bash scripts/set-auth.sh cloudflare "admin@example.com" "team.cloudflareaccess.com" "<CF_ACCESS_AUD_TAG>"
```

---

## 6. Step 5 — Verify End-to-End

Run both read-only verification scripts ([quickstart-check.sh](./quickstart-check.sh) and [peers-doctor.sh](../scripts/peers-doctor.sh)):

```bash
# 1. Confirm /health, /, /api/team/stream, and /mcp (should return 401 JSON-RPC, NOT 302/403)
bash deploy/quickstart-check.sh --url https://team.example.com --relay-url wss://relay.example.com

# 2. Confirm live read-only MCP initialize with a real device Bearer token
export PEERS_MCP_TOKEN="<DEVICE_TOKEN>"
bash scripts/peers-doctor.sh --url https://team.example.com --relay-url wss://relay.example.com --mcp-token-env PEERS_MCP_TOKEN
```

For full tunnel & relay deployment details, see [docs/deploy.md](../docs/deploy.md).
