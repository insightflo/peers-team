# Contributing to peers-team

Thank you for contributing to `peers-team`! This project is dual-licensed by **InsightFlo** under the [GNU AGPL-3.0 (`AGPL-3.0-only`)](./LICENSE) and a separate [Commercial License](./LICENSE-COMMERCIAL.md).

## 1. Contributor License Agreement (Required)

Before any external pull request can be merged, you must agree to our **[Contributor License Agreement (`CLA.md`, v1.0)](./CLA.md)**.

After opening your first pull request, post a **PR comment** with the exact line below:

```text
I have read the CLA Document and I hereby sign the CLA.
```

- Do **not** rely on pre-filled template text — please explicitly post the sign-off line yourself in a PR comment.
- Automated verification runs via `.github/workflows/cla.yml` and reports the commit status `CLA / signature` (recording signed GitHub numeric user IDs on the `cla-signatures` branch). Comment `recheck` if you fixed unlinked commit emails.
- Your signature covers that pull request and all subsequent pull requests to `insightflo/peers-team`.
- For corporate contributions requiring a Corporate CLA (CCLA), email **[inflo@insightflo.si](mailto:inflo@insightflo.si)** with `[CCLA]` in the subject line before merge.

## 2. Development & Verification Gates

Run the relevant checks locally before opening a pull request:

- **Rust workspace changes (`crates/`)**:
  ```bash
  RUSTFLAGS="-D warnings" cargo test --workspace
  cargo clippy --workspace --all-targets -- -D warnings
  ```
- **UI-only changes (`web/team.html`)**:
  ```bash
  ./scripts/ui_ux_gate.sh --baseline HEAD
  ```
- **Install / Onboarding / Docs changes (`scripts/`, `deploy/`, `docs/`, `README*.md`, `web/team.html`)**:
  ```bash
  ./scripts/onboarding_gate.sh --baseline HEAD
  ```

## 3. Area Boundaries, Licensing Hygiene & Pull Requests

- Respect the area scope definitions in `.peers-team/areas.json` (`teamd-area-check` CI runs on every PR).
- Third-party code or assets must be compatible with `AGPL-3.0-only` and include proper upstream license notices.
- Never commit personal paths, private IPs, tokens, `.env` files, or SQLite `.db` files.
- Keep commits focused and follow Conventional Commits (`feat:`, `fix:`, `docs:`, `chore:`).

## 4. Security Vulnerability Reporting

Please **do not** open public GitHub issues for suspected security vulnerabilities. Report them privately to **[inflo@insightflo.si](mailto:inflo@insightflo.si)** with reproduction steps and affected components.
