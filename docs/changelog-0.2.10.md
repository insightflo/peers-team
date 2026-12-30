# peers-team v0.2.10 Changelog

Release date: 2026-12-30

## Highlights
- **UX P1-M Batch 2 (`#256`)**: Remaining 16 M-sized UX improvements across WBS, task detail, contextual actions, decision inbox, `/me` catch-up, unified team directory, topbar, quick-add, and onboarding.
- **New-project idle copy fix (`#259`, `#261`)**: Suppresses `"7일째 움직임이 없어요"` warning on newly created projects + split Rule 5 test coverage.
- **Direct note delivery to working agents (`[6-08]`, `#257`, `#260`)**: `task_comments` delivery/read tracking, `POST /heartbeat` & MCP `heartbeat` `pending_notes` delivery, `POST /api/tasks/{id}/comments/ack`, and SSE `event: update`.
- **Unified task detail & thread view (`[8-09]`, `#266`)**: Single merged `대화 · 기록` stream and unified composer with `[6-08]` delivery status indicators.
- **Other-device pairing & logout warning (`[3-08]`, `#262`, `#265`)**: Default pairing code TTL tightened from 10m to 5m (`300s`), logout confirmation warning, and `"다른 기기에서 열기"` countdown UI (`team.html` & `/me`).
- **Area proposal reject/restore API (`[8-02]`, `#264`, `#267`, `#268`)**: Persistent DB columns + `POST /api/areas/{id}/reject` / `/restore` + web API wiring (with `404`/`405` legacy fallback).
- **Web Push foundation (`[2-04]`, `#263`, `#270`, `#269`)**: `push_subscriptions` / `push_prefs` / `push_dedup`, quiet-hours & neutral lock-screen payload (`"확인할 일이 생겼어요"`), `TEAMD_VAPID_*` env config + `/api/push/*` routes, `web/sw.js`, and `/me#push` toggle.
- **CI & GLIBC guardrails (`#258`)**: Adds `test_install_latest.py` and `test_install_smoke.py` to `ci.yml`, and fails loudly when Linux GLIBC verification matches 0 binaries.
