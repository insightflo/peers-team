# peers-team

> Distributed AI development team operating layer over [`peers-bridge`](https://github.com/insightflo/peers-bridge), `dgate`, and GitHub.

`peers-team` coordinates multi-device AI coders and verifiers across **4 core pillars**, **multi-project portfolio tracking**, and an **`inflight` PR/deploy rail**:

1. **Goals & WBS/Gantt** — Project → Milestone → Task hierarchy, draggable Gantt bars, dependency arrows, and agent goal broadcasts (`POST /api/milestones/<id>/broadcast`).
2. **Task Execution & Evidence** — Lease-watched task state machine (`queued → dispatched → accepted → running → verifying → verified → done`), 6-point verification (`POST /evidence`), and automatic `attempt >= 3` escalation.
3. **Area & Branch Lifecycle** — File-scope ownership (`scope_globs`), `main ← area/* ← task/*` drift/ahead-behind tracking, `area_violation` detection, and merge ordering.
4. **Decision Inbox & Area Threads** — Unified human decision inbox (`area_approval`, `thread`, `blocked_task`, `merge_pr`) and cross-area ADR threads with `@area` mentions.
5. **Multi-Project & Inflight PR Rail** — Portfolio switcher (`0`), 7-section PR lifecycle rail (`NOW` baseline, agent activity, `Need you` bar, 6-step `Path to production`).

---

## Workspace Architecture

### Rust Workspace (`Cargo.toml` v0.2.0)

| Crate | Path | Role |
|---|---|---|
| `teamd-core` | `crates/teamd-core` | SQLite 10-table WAL schema (`db`), demo seed (`seed`), lease watchdog & state machine (`state_machine`), 6-point evidence & Bearer auth (`evidence`), 7-section PR timeline (`inflight`). |
| `teamd` | `crates/teamd` | HTTP/1.1 & SSE `EventBus` (`http_proto`), GitHub REST sync (`github_sync`), `peers-bridge` client (`broker_client`), single-binary HTTP/SSE server (`server`) & CLI (`src/main.rs`) with embedded `web/team.html`. |
| `peers-reporter` | `crates/peers-reporter` | Device-local `dgate` SQLite (`SQLITE_OPEN_READ_ONLY`) & `.herdr/verify` watcher, schema-2 evidence builder, atomic `FileOutbox` (`write → sync_all → rename`) with exponential backoff (`2s → 60s`). |

### Python Reference Oracle & UI

- `teamd/` (`db.py`, `seed.py`, `state_machine.py`, `evidence.py`, `inflight.py`, `github_sync.py`, `broker_client.py`, `server.py`) — Runnable reference HTTP/SSE server and behavior oracle.
- `reporter/reporter.py` — Python reference reporter.
- `web/team.html` — Build-free single-file 7-tab light console.

---

## Quick Start

### 1. Rust Workspace Build & Tests

```bash
cargo build --release --workspace
cargo test --workspace
```

### 2. Run `teamd` Server (Rust Release Binary)

```bash
./target/release/teamd --host 127.0.0.1 --port 8787 --db teamd-demo.db --seed
```

Options (`crates/teamd/src/main.rs`):
- `--host <HOST>` (default `127.0.0.1`)
- `--port <PORT>` (default `8787`)
- `--db <PATH>` (default `teamd.db`)
- `--seed` (seed demo data if DB is empty)
- `--evidence-dir <DIR>` (default `.teamd-evidence`)
- `--github-token <TOKEN>` (default `GITHUB_TOKEN` env)
- `--broker-url <URL>` (default `PEERS_BROKER_URL` env)
- `--broker-token <TOKEN>` (default `PEERS_BROKER_TOKEN` env)
- `--watchdog-sec <SECS>` (default `15`, `0` disables)
- `--web-dir <DIR>` (optional override directory containing `team.html`; otherwise serves embedded `web/team.html`)

Open `http://127.0.0.1:8787` in a browser.

> **Python Reference Oracle** (optional): `python3 -m teamd.server --host 127.0.0.1 --port 8787 --db teamd-demo.db --seed` (optional `--web-dir web`).

### 3. Run `peers-reporter` (Rust Binary)

```bash
./target/release/peers-reporter \
  --teamd-url http://127.0.0.1:8787 \
  --peer-id mac \
  --token <DEVICE_TOKEN> \
  --dgate-db /path/to/.dgate/dgate.db \
  --verify-dir /path/to/.herdr/verify
```

Actual `peers-reporter` CLI flags (`crates/peers-reporter/src/main.rs`):
- `--teamd-url <URL>` (required): Base URL of `teamd`
- `--token <TOKEN>` (required): Device Bearer token for `teamd`
- `--peer-id <ID>`: Reporter `peer_id`
- `--dgate-db <PATH>`: Optional `dgate` SQLite path (opened read-only)
- `--verify-dir <DIR>`: Optional `.herdr/verify` directory to scan
- `--task-map <PATH>`: Optional JSON file mapping `fork_id -> task_id`
- `--outbox <DIR>`: Outbox directory (default: `~/.peers-team/outbox`)
- `--max-files <N>`: Max pending outbox files (default: `500`)
- `--timeout <SEC>`: HTTP timeout seconds (default: `10.0`)
- `--interval-sec <N>` / `--interval <N>`: Daemon poll interval seconds (default: `5.0`)
- `--flush-once`: Scan (if configured) and flush outbox once, then exit

### 4. Python Reference Tests

```bash
python3 -m unittest discover -s tests
```

Current verified test counts:
- `cargo test --workspace`: **59 passed** (`teamd-core` 34, `teamd` 16, `peers-reporter` 9)
- `python3 -m unittest discover -s tests`: **72 passed**

---

## 7-Tab Purpose-Driven Visual Console (`web/team.html`)

Light-mode console (`#eef4f1` canvas, `#ffffff` cards, `#222629` active pills, L-shaped bottom status bar, fixed right `인스펙터 | 피드` drawer):

| Tab | View | Purpose-Driven Default & Secondary Modes |
|---|---|---|
| `0` | **Portfolio** (`portfolio`) | Project health matrix (4-column cards, progress, active/blocked/PR/inbox/drift KPIs) + global project switcher |
| `①` | **Goals & WBS** (`wbs`) | Collapsible WBS tree + interactive Gantt chart (drag/resize bars, dependency arrows, milestone broadcast) |
| `②` | **Task Board** (`tasks`) | `LIVE` strip + assignee/device swimlane (default), area swimlane, 4-column Kanban, or dense table toggle |
| `③` | **Areas & Branches** (`areas`) | Area ownership cards (`scope_globs`, approval, merge order) + `main ← area/* ← task/*` Git branch graph |
| `④` | **PR & Deploy** (`inflight`) | 7-section `Inflight` PR rail (`NOW` line, phase pills, forecast, agent line) + `Need you` bar + 6-step `Path to production` |
| `⑤` | **Decisions & Threads** (`threads`) | Unresolved vs. resolved (ADR) decision board, `impact` scope badges, 2×2 risk/decision framing, fixed inspector |
| `⑥` | **Team & Devices** (`devices`) | Monoline SVG hub↔device↔agent topology with zoom/reset + live active task counts |

---

## Cross-Device Tailscale + Bearer Token Setup

1. **Register or rotate device token** on the hub (`POST /api/devices` or `POST /api/devices/<host_id>/rotate-token`). Raw tokens are returned once and stored as SHA-256 `token_hash` in `devices`.
2. **Bind `teamd` to the Tailscale interface** (e.g. `--host <TAILSCALE_IP> --port 8787`) so remote workers reach it over the tailnet.
3. **Run `peers-reporter` on each worker device** (e.g. `mac`, `a1`) with `--teamd-url http://<TAILSCALE_IP>:8787`, `--peer-id <ID>`, and `--token <DEVICE_TOKEN>`. Requests to `/evidence` and `/heartbeat` authenticate via `Authorization: Bearer <token>`.

---

## Further Documentation

- [TODO.md](TODO.md) — Sprint backlog (`P0`–`P3`, Rust `R1`–`R5`, UI v4)
- [docs/design.md](docs/design.md) — Core architecture & 10-table SQLite schema
- [docs/design-handoff.md](docs/design-handoff.md) — UI/UX v3 layout contract & live JSON API schemas
- [docs/ci-blueprint.md](docs/ci-blueprint.md) — Target repository CI (`ci-full` + `teamd-area-check`) & branch ruleset

---

## License

Licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE) (`PolyForm-Noncommercial-1.0.0`, <https://polyformproject.org/licenses/noncommercial/1.0.0>).
