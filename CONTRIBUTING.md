# Contributing to peers-team

Thank you for contributing to `peers-team`!

## 1. Contributor License Agreement (CLA)

Because `peers-team` is dual-licensed under [GNU AGPL-3.0](./LICENSE) and a separate [Commercial License](./LICENSE-COMMERCIAL.md), all external contributors must agree to our [Contributor License Agreement (`CLA.md`)](./CLA.md) before a pull request can be merged.

Add the following line to your first PR description or comment:

```text
I have read the CLA Document (CLA.md) and I hereby sign the CLA.
```

## 2. Development & Verification Gates

Before opening a PR, run the appropriate verification checks:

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

## 3. Area Boundaries & Pull Requests

- Respect the area scope definitions in `.peers-team/areas.json` (`teamd-area-check` CI runs on every PR).
- Never commit personal paths, private IPs, tokens, `.env` files, or SQLite `.db` files.
- Keep commits concise and follow Conventional Commits (`feat:`, `fix:`, `docs:`, `chore:`).
