# Bare-Metal Linux `systemd` Operations Guide

Step-by-step setup, log inspection, atomic release rollback, and online SQLite backup for running `peers-team` (`teamd`, `peers-relay`, and optional dedicated `cloudflared` tunnel) on Linux with hardened `systemd` units.

---

## 1. Directory & Unit Layout

| Path | Owner / Mode | Purpose |
|---|---|---|
| `/opt/peers-team/releases/<sha>/` | `root:root` `0755` | Immutable release binaries (`teamd`, `peers-relay`) |
| `/opt/peers-team/current` | symlink | Atomic active release pointer (`ExecStart` target) |
| `/etc/peers-team/relay.env` | `root:peers-relay` `0640` | `peers-relay` environment config |
| `/etc/peers-team/teamd.env` | `root:peers-teamd` `0640` | `teamd` auth, relay URL, and integration env vars |
| `/etc/peers-team/tunnel.env` | `root:peers-relay` `0640` | Dedicated Cloudflare Tunnel `TUNNEL_TOKEN` (optional) |
| `/var/lib/peers-team/` | `peers-teamd:peers-teamd` `0750` | Persistent SQLite DB (`teamd.db`), `evidence/`, and `relay-host-key.json` |

Unit templates in this directory:
- [peers-relay.service](./peers-relay.service) + [peers-relay.env.example](./peers-relay.env.example)
- [peers-teamd.service](./peers-teamd.service) + [peers-teamd.env.example](./peers-teamd.env.example)
- [peers-relay-tunnel.service](./peers-relay-tunnel.service) + [cloudflared-relay.yml.example](./cloudflared-relay.yml.example)

---

## 2. Step-by-Step Setup

### 2.1 Install `peers-relay` (Recommended: Automated Installer)

Preview first without root using [install-relay-linux.sh](../install-relay-linux.sh):

```bash
bash deploy/install-relay-linux.sh \
  --dry-run \
  --binary ./target/release/peers-relay \
  --version v0.2.0 \
  --origin wss://relay.example.com \
  --trust-proxy-headers
```

Then install live (creates `peers-relay` user, `/opt/peers-team/releases/<ver>`, `/etc/peers-team/relay.env`, systemd unit, and verifies `GET /healthz`):

```bash
sudo bash deploy/install-relay-linux.sh \
  --binary ./target/release/peers-relay \
  --version v0.2.0 \
  --origin wss://relay.example.com \
  --trust-proxy-headers
```

### 2.2 Install `teamd` (Control Plane Daemon)

1. Create the dedicated unprivileged service account and config directory:

```bash
sudo groupadd --system peers-teamd || true
sudo useradd --system --gid peers-teamd --no-create-home --shell /usr/sbin/nologin peers-teamd || true
sudo install -d -o root -g root -m 0755 /etc/peers-team
```

2. Place the immutable binary into `/opt/peers-team/releases/<sha>/` and point `current`:

```bash
RELEASE_ID="v0.2.0" # or git short SHA, e.g. $(git rev-parse --short HEAD)
sudo install -d -m 0755 "/opt/peers-team/releases/${RELEASE_ID}"
sudo install -m 0755 ./target/release/teamd "/opt/peers-team/releases/${RELEASE_ID}/teamd"
# If peers-relay shares the same release directory, copy peers-relay here too.
sudo ln -sfn "/opt/peers-team/releases/${RELEASE_ID}" /opt/peers-team/current
```

3. Configure `/etc/peers-team/teamd.env` with strict `0640` permissions:

```bash
sudo cp deploy/systemd/peers-teamd.env.example /etc/peers-team/teamd.env
sudo chown root:peers-teamd /etc/peers-team/teamd.env
sudo chmod 0640 /etc/peers-team/teamd.env

# Generate PBKDF2-SHA256 admin password hash safely (no shell history leak):
printf '%s' 'replace-with-strong-password' | /opt/peers-team/current/teamd --hash-password-stdin
# Generate stable HMAC session secret:
openssl rand -hex 32
```

Edit `/etc/peers-team/teamd.env` to set `TEAMD_AUTH_MODE=password` (or `cloudflare`/`both`), `TEAMD_ADMIN_PASSWORD_HASH`, `TEAMD_SESSION_SECRET`, and optional `TEAMD_RELAY_URL=wss://relay.example.com` (`TEAMD_RELAY_KEY_FILE` is read from env and defaults to `/var/lib/peers-team/relay-host-key.json`).

4. Install and start the hardened unit (`StateDirectory=peers-team` automatically creates `/var/lib/peers-team` with `0750`):

```bash
sudo install -m 0644 deploy/systemd/peers-teamd.service /etc/systemd/system/peers-teamd.service
sudo systemctl daemon-reload
sudo systemctl enable --now peers-teamd.service
```

5. Run the read-only post-deploy smoke verifier ([quickstart-check.sh](../quickstart-check.sh)):

```bash
bash deploy/quickstart-check.sh --url http://127.0.0.1:8787 --relay-url wss://relay.example.com
```

### 2.3 Optional: Dedicated Cloudflare Tunnel Unit

See [cloudflare-access-guide.md](../cloudflare-access-guide.md) and [docs/deploy.md](../../docs/deploy.md) for Zero Trust setup. To run an isolated `cloudflared` tunnel:

```bash
sudo install -m 0640 -o root -g peers-relay /dev/null /etc/peers-team/tunnel.env
# Write: TUNNEL_TOKEN=<CF_TUNNEL_TOKEN> into /etc/peers-team/tunnel.env
sudo install -m 0644 deploy/systemd/peers-relay-tunnel.service /etc/systemd/system/peers-relay-tunnel.service
sudo systemctl daemon-reload
sudo systemctl enable --now peers-relay-tunnel.service
```

---

## 3. `journalctl` Log Inspection & Troubleshooting

Check unit health and follow structured logs:

```bash
# Service status overview
systemctl status peers-teamd.service peers-relay.service peers-relay-tunnel.service --no-pager

# Last 100 lines for teamd or peers-relay
sudo journalctl -u peers-teamd.service -n 100 --no-pager
sudo journalctl -u peers-relay.service -n 100 --no-pager

# Live stream across all peers-team units
sudo journalctl -u peers-teamd.service -u peers-relay.service -u peers-relay-tunnel.service -f

# Filter warnings/errors since last boot
sudo journalctl -u peers-teamd.service -b -p warning..err --no-pager
```

Run the read-only self-diagnosis tool anytime:

```bash
bash scripts/peers-doctor.sh --url http://127.0.0.1:8787 --relay-url wss://relay.example.com
```

---

## 4. Atomic `/opt/peers-team/releases/<sha>` Upgrade & Rollback

Because `ExecStart` points through `/opt/peers-team/current`, upgrading or rolling back never overwrites a running binary in place.

### Atomic Upgrade

```bash
NEW_SHA="v0.2.1" # or commit SHA
sudo install -d -m 0755 "/opt/peers-team/releases/${NEW_SHA}"
sudo install -m 0755 ./target/release/teamd "/opt/peers-team/releases/${NEW_SHA}/teamd"
sudo install -m 0755 ./target/release/peers-relay "/opt/peers-team/releases/${NEW_SHA}/peers-relay"

# Record current release before switching
PREV_TARGET="$(readlink -f /opt/peers-team/current)"
echo "Previous release: ${PREV_TARGET}"

# Atomic symlink flip (temporary link + mv -Tf guarantees zero window without symlink)
sudo ln -s "/opt/peers-team/releases/${NEW_SHA}" /opt/peers-team/current.next
sudo mv -Tf /opt/peers-team/current.next /opt/peers-team/current

sudo systemctl restart peers-relay.service peers-teamd.service
bash deploy/quickstart-check.sh --url http://127.0.0.1:8787
```

### Instant Rollback

```bash
# 1. List available immutable releases
ls -lt /opt/peers-team/releases/

# 2. Switch symlink atomically back to the known-good release <PREV_SHA>
PREV_SHA="v0.2.0"
sudo ln -s "/opt/peers-team/releases/${PREV_SHA}" /opt/peers-team/current.next
sudo mv -Tf /opt/peers-team/current.next /opt/peers-team/current

# 3. Restart and re-verify
sudo systemctl restart peers-relay.service peers-teamd.service
curl -fsS http://127.0.0.1:8787/health
```

*(Note: `deploy/install-relay-linux.sh` performs this rollback automatically if `GET /healthz` fails after upgrading `peers-relay`.)*

---

## 5. Safe Online SQLite `.backup` Recipe

Never copy `/var/lib/peers-team/teamd.db` with `cp` while `teamd` is running (WAL frames can produce a torn backup). Use SQLite's online backup API (`sqlite3 .backup`) instead — it is safe while `teamd` serves live traffic:

```bash
BACKUP_DIR="/var/backups/peers-team"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
OUT_DB="${BACKUP_DIR}/teamd-${STAMP}.db"

sudo install -d -m 0700 "$BACKUP_DIR"

# 1. Consistent online snapshot (WAL-safe, zero downtime)
sudo sqlite3 /var/lib/peers-team/teamd.db ".timeout 5000" ".backup '${OUT_DB}'"
sudo chmod 0600 "$OUT_DB"

# 2. Verify snapshot integrity immediately
sudo sqlite3 "$OUT_DB" "PRAGMA integrity_check;"
# Expected output: ok

# 3. Back up the Ed25519 relay host identity alongside the DB (keeps host_id stable)
if sudo test -f /var/lib/peers-team/relay-host-key.json; then
  sudo install -m 0600 /var/lib/peers-team/relay-host-key.json "${BACKUP_DIR}/relay-host-key-${STAMP}.json"
fi
```

### Restoring from a Snapshot

```bash
sudo systemctl stop peers-teamd.service
sudo rm -f /var/lib/peers-team/teamd.db-wal /var/lib/peers-team/teamd.db-shm
sudo install -o peers-teamd -g peers-teamd -m 0640 "${OUT_DB}" /var/lib/peers-team/teamd.db
sudo systemctl start peers-teamd.service
curl -fsS http://127.0.0.1:8787/health
```

---

## 6. Safe Uninstall

Use [uninstall-linux.sh](../uninstall-linux.sh) — `--keep-data` is the default so your SQLite DB, evidence, host key, and `/etc/peers-team/` configs stay intact unless you explicitly pass both `--purge-data` and `--confirm-purge`:

```bash
# Preview without root or side-effects:
bash deploy/uninstall-linux.sh --dry-run

# Remove systemd units and /opt/peers-team while preserving data & configs:
sudo bash deploy/uninstall-linux.sh --keep-data
```
