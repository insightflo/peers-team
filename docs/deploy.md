# Production Deployment & Migration Guide / 운영 배포 · 서버 이전 가이드

> **Scope**: Standalone deployment of `peers-relay` (stateless blind E2EE WebSocket relay) and optional self-hosted `teamd` + `peers-reporter` uplinks.
> **요약**: `peers-relay`는 완전 무상태(stateless)·무지식(blind) E2EE 릴레이로, 호스트의 다른 서비스·터널과 완전히 격리되어 동작하며 **클라이언트 키 교체 없이 5분 이내에 새 서버로 이전**할 수 있습니다.

---

## 1. Standalone Architecture / 독립 격리 아키텍처

```text
  macOS / Linux / Windows                    Dedicated Relay Host                     teamd Control Plane Host
  (peers-reporter + browsers)                (100% Stateless & Blind)                 (Mac / Linux / VPS / Docker)
  ┌──────────────────────────┐               ┌────────────────────────────────┐       ┌─────────────────────────────┐
  │ peers-reporter           │               │ TLS Edge (isolated):           │       │ teamd                       │
  │  --relay-url             │  outbound     │  Option A: Caddy (80/443)      │       │  --relay-url                │
  │    wss://relay.example.com ─── WSS ────▶ │  Option B: Dedicated CF Tunnel │ ◀─WSS─│    wss://relay.example.com  │
  │  --relay-host-id <ID>    │   (E2EE)      │            (0 inbound ports)   │(E2EE) │  --relay-key-file           │
  │  --relay-host-pub <PUB>  │               │               │                │       │    relay-host-key.json      │
  │  --token-file <PATH>     │               │               ▼                │       │  --db teamd.db              │
  └──────────────────────────┘               │  peers-relay (127.0.0.1:7788)  │       │  --evidence-dir evidence/   │
                                             │   • Zero disk state / no DB    │       │                             │
                                             │   • Zero plaintext / no keys   │       │ Owns: host_id & Ed25519 key │
                                             │   • GET /healthz               │       │       SQLite DB & evidence  │
                                             └────────────────────────────────┘       └─────────────────────────────┘
```

### Isolation Guarantees / 격리 원칙
- **Zero shared state**: `peers-relay` stores nothing on disk (no SQLite DB, no private keys, no device tokens, no plaintext payloads).
- **Dedicated ingress**: Caddy or `cloudflared` runs in its own container or dedicated systemd unit (`peers-relay-tunnel.service`) with `Wants=` (never `Requires=`) and never shares credentials or ingress rules with unrelated host services.
- **Origin pinning**: Setting `PEERS_RELAY_PUBLIC_ORIGIN=wss://relay.example.com` pins Ed25519 host challenge verification to your exact public URL and blocks cross-origin signature reflection.

---

## 2. Option A: Docker Compose + Caddy (Direct VPS, Auto-HTTPS)
> **적합 환경**: 공인 IP와 `80/443` 포트가 열린 모든 Linux VPS (Let's Encrypt TLS 자동 발급).

1. Point DNS `A` / `AAAA` record for `relay.example.com` to your VPS public IP and open TCP `80`, TCP `443`, and optionally UDP `443`.
2. Prepare `deploy/.env`:
   ```bash
   cp deploy/.env.example deploy/.env
   # Edit deploy/.env and set:
   #   RELAY_DOMAIN=relay.example.com
   #   PEERS_RELAY_PUBLIC_ORIGIN=wss://relay.example.com
   #   PEERS_RELAY_TRUST_PROXY_HEADERS=1
   ```
3. Build and start:
   ```bash
   docker compose -f deploy/docker-compose.yml --env-file deploy/.env \
     --profile relay-caddy up -d --build
   ```
4. Verify:
   ```bash
   curl -fsS https://relay.example.com/healthz
   # Expected: {"ok":true,"version":"0.2.10","relay":"peers-relay","contract":"1.13","passes":"off"}
   ```

---

## 3. Option B: Docker Compose + Dedicated Cloudflare Tunnel (Zero Open Ports)
> **적합 환경**: 방화벽 인바운드 포트 `0개`, 가정/사내 NAT 뒤 Linux 호스트, 또는 DDoS 보호가 필요한 서버.

1. In **Cloudflare Zero Trust → Networks → Tunnels**, create a **dedicated** tunnel exclusively for `peers-relay` (do not reuse tunnels belonging to other apps).
2. Add a Public Hostname route on that tunnel:
   - **Hostname**: `relay.example.com`
   - **Service**: `http://peers-relay:7788`
3. Copy the tunnel token into `deploy/.env`:
   ```bash
   cp deploy/.env.example deploy/.env
   # Set in deploy/.env:
   #   RELAY_DOMAIN=relay.example.com
   #   PEERS_RELAY_PUBLIC_ORIGIN=wss://relay.example.com
   #   PEERS_RELAY_TRUST_PROXY_HEADERS=1
   #   CF_TUNNEL_TOKEN=<CF_TUNNEL_TOKEN>
   ```
4. Start the stack (zero host ports published):
   ```bash
   docker compose -f deploy/docker-compose.yml --env-file deploy/.env \
     --profile relay-tunnel up -d --build
   ```
5. Verify via Cloudflare edge:
   ```bash
   curl -fsS https://relay.example.com/healthz
   ```

---

## 4. Option C: Bare-Metal Linux `systemd` (Immutable Releases & Atomic Rollback)
> **적합 환경**: Docker 없이 경량 단일 바이너리로 운영(Oracle ARM64 Free Tier, Debian/Ubuntu VPS 등).

### 4.1 Install or Upgrade `peers-relay`
Download the release archive (`linux-x86_64` or `linux-aarch64`) from GitHub Releases and verify `SHA256SUMS.txt`:

```bash
tar -xzf peers-team-v0.2.0-linux-aarch64.tar.gz
cd peers-team-v0.2.0-linux-aarch64

sudo ./deploy/install-relay-linux.sh \
  --binary ./peers-relay \
  --version v0.2.0 \
  --origin wss://relay.example.com \
  --host 127.0.0.1 \
  --port 7788 \
  --trust-proxy-headers
```

What `install-relay-linux.sh` does automatically:
- Creates dedicated nologin user `peers-relay`.
- Copies and self-checks (`--version`) the binary into immutable `/opt/peers-team/releases/<version>/peers-relay`.
- Creates `/etc/peers-team/relay.env` (`0640 root:peers-relay`) on first install and preserves it on subsequent upgrades (use `--force-env` to overwrite).
- Installs hardened `/etc/systemd/system/peers-relay.service` (`ProtectSystem=strict`, `ProtectHome=true`, `NoNewPrivileges=yes`, `CapabilityBoundingSet=`, `MemoryMax=256M`).
- Atomically swaps `/opt/peers-team/current`, restarts `peers-relay.service`, and verifies `GET http://127.0.0.1:7788/healthz` returns `"peers-relay"`.
- **Automatic rollback**: If `/healthz` fails after restart, `/opt/peers-team/current` is atomically reverted to the previous release and restarted.
- Keeps the last 5 releases and prunes older directories safely.

<a id="zero-downtime-upgrade-and-atomic-rollback"></a>

### 4.2 Zero-Downtime Upgrade & Atomic Rollback
```bash
sudo ./deploy/install-relay-linux.sh \
  --binary ./peers-relay \
  --version v0.2.2
```
If the post-restart `/healthz` probe fails, `install-relay-linux.sh` automatically reverts `/opt/peers-team/current` to the previous release and restores the prior service/env state. For manual rollback at any time:
```bash
sudo ln -sfn /opt/peers-team/releases/<prev-version> /opt/peers-team/current
sudo systemctl restart peers-relay
curl -fsS http://127.0.0.1:7788/healthz
```

### 4.3 Attach Isolated Dedicated Cloudflare Tunnel (Optional, Bare Metal)
To expose bare-metal `127.0.0.1:7788` with zero inbound ports:

```bash
# 1. Store dedicated tunnel token (never visible in `ps`)
sudo install -o root -g peers-relay -m 0640 /dev/null /etc/peers-team/tunnel.env
printf 'TUNNEL_TOKEN=%s\n' '<CF_TUNNEL_TOKEN>' | sudo tee /etc/peers-team/tunnel.env >/dev/null

# 2. Install isolated systemd unit (uses Wants=peers-relay.service, never Requires=)
sudo install -o root -g root -m 0644 deploy/systemd/peers-relay-tunnel.service \
  /etc/systemd/system/peers-relay-tunnel.service
sudo systemctl daemon-reload
sudo systemctl enable --now peers-relay-tunnel.service
```
*(In Cloudflare Zero Trust, point Public Hostname `relay.example.com` to `http://127.0.0.1:7788`. Alternatively, use locally-managed YAML via `deploy/systemd/cloudflared-relay.yml.example`.)*

---

## 5. Self-Hosted `teamd` & `peers-reporter` Connection / 호스트 · 리포터 연결

### 5.1 Self-Hosted `teamd` via Docker (`--profile full`)
Combine `--profile full` with either relay transport (`relay-caddy` or `relay-tunnel`):

```bash
# Generate PBKDF2-SHA256 admin password hash safely (avoids shell history):
printf '%s' 'replace-with-strong-password' | \
  docker compose -f deploy/docker-compose.yml run --rm -T teamd --hash-password-stdin

# Paste the hash into TEAMD_ADMIN_PASSWORD_HASH in deploy/.env, then start:
docker compose -f deploy/docker-compose.yml --env-file deploy/.env \
  --profile relay-caddy --profile full up -d --build
```

### 5.2 Self-Hosted `teamd` via Bare-Metal `systemd`
```bash
sudo groupadd --system peers-teamd
sudo useradd --system --gid peers-teamd --home-dir /nonexistent --no-create-home --shell /usr/sbin/nologin peers-teamd
sudo install -d -o root -g peers-teamd -m 0750 /etc/peers-team
RELEASE_ID="v0.2.10" # or a git short SHA
sudo install -d -m 0755 "/opt/peers-team/releases/${RELEASE_ID}"
sudo install -o root -g root -m 0755 ./teamd "/opt/peers-team/releases/${RELEASE_ID}/teamd"
sudo ln -sfn "/opt/peers-team/releases/${RELEASE_ID}" /opt/peers-team/current
sudo install -o root -g peers-teamd -m 0640 deploy/systemd/peers-teamd.env.example /etc/peers-team/teamd.env
# Edit /etc/peers-team/teamd.env (set TEAMD_RELAY_URL, TEAMD_RELAY_KEY_FILE, TEAMD_PUBLIC_URL, TEAMD_AUTH_MODE, TEAMD_ADMIN_PASSWORD_HASH, TEAMD_SESSION_SECRET)
# Note: peers-teamd.service and Docker Compose teamd configure relay key paths via the TEAMD_RELAY_KEY_FILE environment variable.
sudo install -o root -g root -m 0644 deploy/systemd/peers-teamd.service /etc/systemd/system/peers-teamd.service
sudo systemctl daemon-reload
sudo systemctl enable --now peers-teamd.service
```

If `peers-relay` already runs from `/opt/peers-team/current` on this host, install `teamd` into that same release directory instead of moving the link.

Before you upgrade, make a backup. [The systemd guide](../deploy/systemd/README.md) has the steps for an upgrade and rollback of `teamd` (section 4) and for a database backup and restore (section 5).

#### Public Hub URL for Invite & Join Links (`v0.2.3`) / 초대 · 참여 링크용 공개 허브 주소
Starting in `v0.2.3`, set `TEAMD_PUBLIC_URL` (or `--public-url`) to the external base URL of your hub before generating `/join` invite links on a loopback-bound `teamd` instance:

```bash
TEAMD_PUBLIC_URL=https://hub.example.com
```

- When `teamd` is reached through a loopback address (`127.0.0.1`, `localhost`, or `::1`) and neither `TEAMD_PUBLIC_URL` nor a per-request `public_url` override is provided, invite creation returns **HTTP `400`** (`"code": "public_url_not_configured"`) instead of generating a localhost-only link.
- Trailing slashes are stripped automatically; query strings, fragments, and userinfo are rejected.
- If `TEAMD_PUBLIC_URL` itself points to a loopback address, `teamd` logs a startup warning and includes a `warning` field in invite responses.

#### Reverse Proxy, Cloudflare Tunnel & Connection Limits (`v0.2.3`) / 리버스 프록시 · 터널 연결 제한 설정
When `teamd` runs behind a reverse proxy or a single Cloudflare Tunnel (`cloudflared`), incoming connections can share the proxy's peer IP. Configure proxy trust and connection limits explicitly so client addressing and per-client concurrency remain accurate:

```bash
# Forwarding header trust (default: false; 1/true/yes enables)
TEAMD_TRUST_PROXY_HEADERS=1
# Comma-separated IPv4/IPv6 or CIDR list (default: empty)
# Empty with TEAMD_TRUST_PROXY_HEADERS enabled trusts loopback peers only;
# when set, only listed peers are trusted (loopback is not implicitly added).
TEAMD_TRUSTED_PROXY_IPS=127.0.0.1,::1

# Optional header read deadline and connection concurrency caps (positive integers)
TEAMD_HEADER_READ_TIMEOUT_SEC=10        # default: 10 (positive integer seconds)
TEAMD_MAX_CONNECTIONS=256               # default: 256 (global cap)
TEAMD_MAX_CONNS_PER_IP=64               # default: 64 (unauthenticated connections only)
TEAMD_MAX_CONNS_PER_ACTOR=192           # default: 192 (authenticated per session/credential/device)
```

- **Trusted proxy check**:
  - `TEAMD_TRUST_PROXY_HEADERS` defaults to `false`; setting `1`, `true`, or `yes` enables forwarding-header parsing.
  - `TEAMD_TRUSTED_PROXY_IPS` defaults to empty and accepts a comma-separated IPv4/IPv6 or CIDR list. When `TEAMD_TRUST_PROXY_HEADERS` is enabled and `TEAMD_TRUSTED_PROXY_IPS` is empty, only loopback peers (`127.0.0.0/8`, `::1`, IPv4-mapped loopback) are trusted. When `TEAMD_TRUSTED_PROXY_IPS` is set, only listed peers are trusted (loopback is not implicitly added).
  - Only the rightmost valid `X-Forwarded-For` address is used; `CF-Connecting-IP` does not override it.
- **Connection limits & header timeout**:
  - `TEAMD_HEADER_READ_TIMEOUT_SEC` (default `10`, positive integer seconds) bounds the total deadline for receiving the request line and headers.
  - `TEAMD_MAX_CONNECTIONS` (default `256`) sets the global concurrent connection cap.
  - `TEAMD_MAX_CONNS_PER_IP` (default `64`) applies only to **unauthenticated** connections.
  - `TEAMD_MAX_CONNS_PER_ACTOR` (default `192`) caps **authenticated** connections per session, credential, or device, allowing multiple authenticated users behind a shared tunnel or NAT to connect independently of the per-IP bucket.
- **Unauthenticated traffic behind a shared tunnel**: Enable `TEAMD_TRUST_PROXY_HEADERS=1` and ensure `TEAMD_TRUSTED_PROXY_IPS` includes your `cloudflared` or reverse proxy peer address (or leave it empty if the proxy connects from loopback) so unauthenticated requests are grouped by the rightmost valid `X-Forwarded-For` address rather than sharing one tunnel peer bucket. You can also raise `TEAMD_MAX_CONNS_PER_IP` (positive integer) if your environment expects high unauthenticated concurrency from a single shared egress IP.

Check `teamd` relay status & public identity (`host_id` + `sign_pub`):
```bash
curl -fsS http://127.0.0.1:8787/health
```

### 5.3 Connect `peers-reporter` Through `peers-relay`
Every client pins `teamd`'s Ed25519 identity (`--relay-host-id` and `--relay-host-pub`) so the relay remains strictly untrusted/blind:

```bash
# Create the token file (mode 0600) without putting the token in shell history:
mkdir -p ~/.config/peers-team && chmod 700 ~/.config/peers-team
(umask 077 && trap 'stty echo' EXIT && printf 'Token: ' >&2 && stty -echo && IFS= read -r tok && printf '\n' >&2 && printf '%s' "$tok" > ~/.config/peers-team/device.token)

peers-reporter \
  --relay-url wss://relay.example.com \
  --relay-host-id <HOST_ID> \
  --relay-host-pub <SIGN_PUB_B64URL> \
  --token-file ~/.config/peers-team/device.token \
  --peer-id worker-01
```
*(Pass credentials with `--token-file <PATH>` (`0600` recommended) or `PEERS_DEVICE_TOKEN` (env fallback order: `PEERS_TEAM_TOKEN`, `PEERS_DEVICE_TOKEN`, `TEAMD_DEVICE_TOKEN`) instead of `--token` on argv. Optional flags: `--verify-dir <DIR>` for `.herdr/verify` artifacts and `--task-map <PATH>` for `fork_id` → `task_id` JSON mapping. Relay environment equivalents: `PEERS_RELAY_URL`, `PEERS_RELAY_HOST_ID`, `PEERS_RELAY_HOST_PUB`.)*

---

## 6. Migrating `peers-relay` to a New Server in <5 Minutes / 5분 무중단 서버 이전

### Why Zero Client Key Rotation Is Required / 키 교체가 전혀 필요 없는 이유
`host_id` and `sign_pub` live inside `teamd`'s `relay-host-key.json` — **not** on `peers-relay`. Because `peers-relay` holds no persistent state and no cryptographic identity of its own, moving the relay to any new VPS or region requires **zero re-enrollment, zero key rotation, and zero database migration**.

### Step-by-Step Cutover Checklist
1. **Provision the new server** using Option A, B, or C with the **exact same** `PEERS_RELAY_PUBLIC_ORIGIN=wss://relay.example.com`.
2. **Verify locally on the new server** before changing DNS:
   ```bash
   curl -fsS http://127.0.0.1:7788/healthz
   ```
3. **Cut over ingress**:
   - **Caddy (Option A)**: Update the DNS `A`/`AAAA` record for `relay.example.com` to the new server IP (lower TTL beforehand if desired). Caddy provisions a fresh Let's Encrypt certificate automatically.
   - **Cloudflare Tunnel (Option B / 4.3)**: Either move the Public Hostname `relay.example.com` to the new server's dedicated tunnel in Cloudflare Zero Trust, or switch DNS CNAME to the new tunnel ID.
4. **Confirm automatic reconnection** (typically within seconds):
   - On the `teamd` host: `curl -fsS http://127.0.0.1:8787/health` shows `"relay": { "connected": true, ... }` with the **same** `host_id` and `sign_pub`.
   - `peers-reporter` daemons automatically reconnect to `wss://relay.example.com` and flush queued outbox items without changing any CLI flags or tokens.
5. **Decommission the old server** after active connections drain (`systemctl stop peers-relay.service` or `docker compose down`).

---

## 7. Operations & Troubleshooting / 점검 · 트러블슈팅

| Check | Command | Expected Result |
|---|---|---|
| Relay health (local) | `curl -fsS http://127.0.0.1:7788/healthz` | `{"ok":true,...,"relay":"peers-relay",...}` |
| Relay health (public TLS) | `curl -fsS https://relay.example.com/healthz` | HTTP `200`, JSON with `"peers-relay"` |
| `teamd` health & uplink | `curl -fsS http://127.0.0.1:8787/health` | `{"ok":true,"engine":"rust",...,"relay":{...}}` |
| Systemd logs | `journalctl -u peers-relay -u peers-relay-tunnel -n 50 --no-pager` | Startup banner + origin display |
| Manual rollback (bare metal) | `sudo ln -sfn /opt/peers-team/releases/<prev> /opt/peers-team/current && sudo systemctl restart peers-relay` | Previous immutable binary restored |

### Common Pitfalls
- **Host auth fails after switching domains or ports**: `PEERS_RELAY_PUBLIC_ORIGIN` on `peers-relay` must match `TEAMD_RELAY_URL` (`--relay-url`) on `teamd` verbatim (scheme + host + non-default port, no trailing slash).
- **`peers-relay` refuses to bind `0.0.0.0`**: By design, non-loopback binds require `PEERS_RELAY_PUBLIC_ORIGIN` and/or `PEERS_RELAY_TRUST_PROXY_HEADERS=1` to prevent Host-header spoofing.
- **Invite link creation returns HTTP `400` (`public_url_not_configured`)**: On `v0.2.3+`, loopback-bound `teamd` instances require `TEAMD_PUBLIC_URL` (or `--public-url`, e.g. `https://hub.example.com`) before generating `/join` links, or a per-request `public_url` field.
- **Unexpected connection throttling behind Cloudflare Tunnel**: Behind a single tunnel, all requests arrive from one peer IP. Enable `TEAMD_TRUST_PROXY_HEADERS=1` (leave `TEAMD_TRUSTED_PROXY_IPS` empty for loopback-only trust, or list the proxy IP/CIDR explicitly; loopback is not implicitly added when set) so the rightmost valid `X-Forwarded-For` address is used. `TEAMD_MAX_CONNS_PER_IP` (default `64`) caps unauthenticated connections only; authenticated connections use `TEAMD_MAX_CONNS_PER_ACTOR` (default `192`).
- **Docker `full` profile without external TLS**: If testing locally without Caddy or Cloudflare Tunnel, leave `PEERS_RELAY_PUBLIC_ORIGIN` unset, keep `PEERS_RELAY_TRUST_PROXY_HEADERS=1`, and set `TEAMD_RELAY_URL=ws://peers-relay:7788`.

---

## 8. Universal Installers, Quick Evaluation & Post-Deploy Verification / 원라인 설치 · 빠른 평가 · 사후 검증

When working from a full checkout or release bundle that includes the companion installer and quickstart scripts:

- **Universal 1-line installers**: Use `scripts/install.sh` (macOS / Linux; supports `--dry-run`, `--version`, `--prefix`, `--uninstall`) or `scripts/install.ps1` (Windows PowerShell) to install prebuilt binaries from `https://github.com/insightflo/peers-team` releases with checksum verification.
- **Quick local Docker evaluation**: Use `deploy/docker-compose.quickstart.yml` to spin up an evaluation stack quickly before customizing `deploy/docker-compose.yml` and `deploy/.env` for production.
- **Post-deploy verification**: Run `scripts/peers-doctor.sh` (`--json`, `--url https://team.example.com`, `--relay-url https://relay.example.com`) for structured end-to-end health, auth, and outbox diagnostics, and `deploy/quickstart-check.sh` to validate the quickstart compose stack.
- **Safe Linux uninstaller**: Use `deploy/uninstall-linux.sh` (supports `--dry-run`) to cleanly stop and remove bare-metal `systemd` units and release symlinks without deleting your database or backups unless explicitly requested.

---

## Documentation Hub

[README](../README.md) · [Quickstart](quickstart.md) · [MCP Guide](mcp-guide.md) · [Onboarding Playbook](onboarding.md) · [Troubleshooting](troubleshooting.md) · [Korean README](../README.ko.md)
