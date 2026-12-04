<p align="center">
  <b>English</b> &nbsp;·&nbsp; <a href="./README.ko.md">한국어</a>
</p>

<p align="center">
  <img src="./assets/readme/hero.png" width="100%" alt="peers-team — Distributed AI development control tower coordinating macOS, Linux, and Windows coding agents from a single-binary Rust console">
</p>

<p align="center">
  <code>Rust v0.2.0</code> &nbsp;·&nbsp;
  <code>Single Binary + SQLite WAL + SSE</code> &nbsp;·&nbsp;
  <code>macOS · Linux · Windows</code> &nbsp;·&nbsp;
  <code>75 Rust + 72 Oracle Tests</code> &nbsp;·&nbsp;
  <a href="./LICENSE"><code>PolyForm-Noncommercial-1.0.0</code></a>
</p>

`peers-team` is a **single-binary Rust control tower** for running multi-device AI coders and verifiers across GitHub repositories—layered over [`peers-bridge`](https://github.com/insightflo/peers-bridge), `dgate`, and GitHub Actions. It turns scattered agent terminals into one auditable workspace with WBS Gantt scheduling, cryptographic evidence verification, branch-scope isolation, PR deploy rails, and human approval gates.

---

## Live Console Showcase

The entire 7-tab light console (`web/team.html`) is embedded directly inside the `teamd` binary with zero external CDN dependencies and real-time Server-Sent Events (`/api/team/stream`).

<table>
  <tr>
    <td width="50%">
      <img src="./assets/readme/screen-wbs-gantt.png" width="100%" alt="Goals and WBS Gantt console tab with draggable milestone timelines, task dependencies, and team broadcast">
      <p align="center"><b>① Goals &amp; WBS Gantt</b> — Milestone timelines, dependency arrows, and agent goal broadcasts</p>
    </td>
    <td width="50%">
      <img src="./assets/readme/screen-inflight-pr.png" width="100%" alt="Inflight PR and deploy pipeline console tab showing NOW baseline, PR health rail, and 6-step path to production">
      <p align="center"><b>④ Inflight PR &amp; Deploy Rail</b> — <code>NOW</code> baseline, merge-train forecast, and 6-step path to production</p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="./assets/readme/screen-meeting-room.png" width="100%" alt="Decision meeting room console tab with channel sidebar, collapsible agent work receipts, and inline Waiting for you ADR approval card">
      <p align="center"><b>⑤ Decision Meeting Room</b> — Channel threads, collapsible work receipts, and inline ADR approvals</p>
    </td>
    <td width="50%">
      <img src="./assets/readme/screen-device-topology.png" width="100%" alt="Team and Devices console tab showing live multi-host SVG topology over peers-bridge with delivery fuel bar and message inspector">
      <p align="center"><b>⑥ Multi-OS Device Topology</b> — Live <code>peers-bridge</code> mesh, delivery bar, and 3-OS device onboarding</p>
    </td>
  </tr>
</table>

<details>
<summary>View Portfolio Health Matrix (<code>0 Portfolio</code>)</summary>
<br>
<p align="center">
  <img src="./assets/readme/screen-portfolio.png" width="100%" alt="Portfolio health matrix showing registered repositories, progress rings, active agents, and bottleneck alerts">
</p>
</details>

---

## Why `peers-team`

Running multiple autonomous agents across laptops, cloud ARM boxes, and desktop GPUs breaks down in four predictable ways. `peers-team` replaces ad-hoc chat coordination with enforceable invariants:

| Failure Mode | `peers-team` Mechanism |
|---|---|
| **Agents silently stall or drop leases** | Lease-watched 7-stage state machine automatically recovers expired leases and escalates `attempt >= 3` into the human `Need you` inbox. |
| **Parallel agents edit overlapping files** | Each area owns explicit `scope_globs` (`area/*` branches); both the 6-point evidence verifier and GitHub `teamd-area-check` flag out-of-scope diffs. |
| **Unverified "done" claims** | `POST /evidence` enforces SHA-256 Bearer device auth, `fork_id` / commit binding, scope checks, and auto-opens a blocking risk thread on `one-way` changes. |
| **Manual daemon & credential setup per host** | Built-in 3-OS self-service installer downloads (`macOS launchd`, `Linux systemd --user`, `Windows Scheduled Task`) auto-enroll with one-time codes and support one-click revocation. |

---

## Architecture & Verification Pipeline

<p align="center">
  <img src="./assets/readme/architecture.svg" width="100%" alt="peers-team three-layer architecture: macOS, Linux, and Windows peers-reporter daemons sending verified evidence to the single-binary Rust teamd hub synced with peers-bridge and GitHub">
</p>

### Rust Workspace Crates (`Cargo.toml` v0.2.0)

| Crate | Path | Responsibility |
|---|---|---|
| `teamd-core` | [`crates/teamd-core`](./crates/teamd-core) | 11-table SQLite WAL schema, lease watchdog & state machine, 6-point evidence verifier, SHA-256 device & enrollment auth, 7-section PR rail. |
| `teamd` | [`crates/teamd`](./crates/teamd) | Pure-Rust HTTP/1.1 & SSE server, embedded `web/team.html`, dual console auth (`PBKDF2` / `Cloudflare Access JWT`), 3-OS installer generator, GitHub REST & `peers-bridge` sync. |
| `peers-reporter` | [`crates/peers-reporter`](./crates/peers-reporter) | Cross-OS native daemon (`macOS ARM64`, `Linux aarch64/x64`, `Windows x64`) watching read-only `dgate` SQLite & `.herdr/verify` via atomic `FileOutbox` with exponential backoff (`2s → 60s`). |

<p align="center">
  <img src="./assets/readme/lifecycle.svg" width="100%" alt="Seven-stage lease-watched task state machine from queued to done backed by automatic timeout escalation and 6-point evidence verification">
</p>

---

## Quick Start

### 1. Build & Launch the Hub (`teamd`)

```bash
cargo build --release --workspace
./target/release/teamd --host 127.0.0.1 --port 8787 --db teamd-demo.db --seed
```

Open **`http://127.0.0.1:8787`** in your browser.

### 2. Connect Worker Machines (3-OS Auto-Installer)

1. Open tab **`⑥ Team & Devices`** and click **`+ 새 장치 연결` (`+ Connect Device`)**.
2. Choose **macOS**, **Linux**, or **Windows** and enter a device name.
3. Download the generated installer script (or copy the one-line command) and run it on the target machine:
   - Exchanges the one-time enrollment code via `POST /api/devices/enroll`
   - Installs and starts the background `peers-reporter` service (`launchd` / `systemd --user` / Windows Scheduled Task)
4. Revoke any device anytime from the device inspector (**`장치 등록 해지`**) and run the matching OS uninstaller script.

### 3. Enable Console Authentication (Optional)

`teamd` supports **ID/Password** (pure-Rust PBKDF2-HMAC-SHA256 100k iterations, `HttpOnly` HMAC cookie, 5-fail/60s `429` rate limit) and **Cloudflare Access JWT** (`Cf-Access-Jwt-Assertion` / `CF_Authorization`), while keeping device API endpoints (`/evidence`, `/heartbeat`, `/api/devices/enroll`) authenticated by their own device tokens.

```bash
# Interactive mode switcher: none | password | cloudflare | both
./scripts/set-auth.sh
```

<details>
<summary>CLI flags &amp; manual <code>peers-reporter</code> invocation</summary>

#### `teamd` flags (`crates/teamd/src/main.rs`)

| Flag | Default | Description |
|---|---|---|
| `--host <HOST>` | `127.0.0.1` | Bind address |
| `--port <PORT>` | `8787` | Listen port |
| `--db <PATH>` | `teamd.db` | SQLite WAL database path |
| `--seed` | off | Populate demo workspace if DB is empty |
| `--evidence-dir <DIR>` | `.teamd-evidence` | Evidence artifact storage directory |
| `--watchdog-sec <SECS>` | `15` | Lease expiration sweep interval (`0` disables) |
| `--web-dir <DIR>` | embedded | Optional override directory for `team.html` |
| `--github-token` / `--broker-url` / `--broker-token` | env | `GITHUB_TOKEN`, `PEERS_BROKER_URL`, `PEERS_BROKER_TOKEN` |
| `--hash-password-stdin` | — | Print PBKDF2-HMAC-SHA256 password hash for `TEAMD_AUTH_PASSWORD_HASH` |

#### `peers-reporter` flags (`crates/peers-reporter/src/main.rs`)

```bash
./target/release/peers-reporter \
  --teamd-url http://127.0.0.1:8787 \
  --peer-id mac-coder \
  --token <DEVICE_TOKEN> \
  --dgate-db /path/to/.dgate/dgate.db \
  --verify-dir /path/to/.herdr/verify
```

</details>

---

## 7-Tab Console Overview

| Tab | View | Primary Capabilities |
|---|---|---|
| `0` | **Portfolio** (`portfolio`) | Multi-repo health cards, progress rings, active/blocked/PR/drift KPIs, global switcher |
| `①` | **Goals & WBS** (`wbs`) | WBS Gantt ↔ Calendar toggle, draggable bars, dependency arrows, milestone broadcast |
| `②` | **Task Board** (`tasks`) | `LIVE` strip, Area × Device swimlane, 4-column Kanban, dense table |
| `③` | **Areas & Branches** (`areas`) | `scope_globs` ownership map, `main ← area/* ← task/*` Git branch graph, access board |
| `④` | **PR & Deploy** (`inflight`) | 7-section PR rail, `NOW` baseline, `Need you` bar, 6-step `Path to production` |
| `⑤` | **Decisions & Threads** (`threads`) | Channel meeting room, collapsible work receipts, inline ADR approval cards, 4-lane & 2×2 views |
| `⑥` | **Team & Devices** (`devices`) | Multi-host `peers-bridge` SVG topology, delivery bar, Send/Receive feed, 3-OS onboarding & revocation |

---

## Verification & Reference Suite

```bash
# Rust workspace test suite (75 tests: teamd-core 39, teamd 27, peers-reporter 9)
cargo test --workspace

# Python reference oracle suite (72 tests)
python3 -m unittest discover -s tests
```

### Further Documentation

- [TODO.md](./TODO.md) — Roadmap & completed milestones (`P0`–`P3`, Rust `R1`–`R5`, UI v4)
- [docs/design.md](./docs/design.md) — System architecture & SQLite WAL schema
- [docs/design-handoff.md](./docs/design-handoff.md) — UI layout contract & live HTTP/SSE API schemas
- [docs/ci-blueprint.md](./docs/ci-blueprint.md) — Target repository CI (`ci-full` + `teamd-area-check`) & branch rulesets

---

## License

Licensed under the **[PolyForm Noncommercial License 1.0.0](./LICENSE)** (`PolyForm-Noncommercial-1.0.0`, <https://polyformproject.org/licenses/noncommercial/1.0.0>).
