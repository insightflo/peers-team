# Mobile UI/UX 10-Round Program (`MOB-00` … `MOB-R10`)

This document is the engineering reference for the peers-team mobile UI/UX program. It defines the isolation architecture, benchmark lineage, complete 10-round × 10-item specification, and multi-viewport verification contract for the single-file [team.html](../web/team.html) dashboard.

Primary executable artifacts:

- [mobile_ux_gate.sh](../scripts/mobile_ux_gate.sh) — hard 6-gate isolation verifier.
- [mobile_ux_chrome_probe.mjs](../scripts/mobile_ux_chrome_probe.mjs) — zero-dependency Headless Chrome/CDP mobile probe.
- [ui_ux_gate.sh](../scripts/ui_ux_gate.sh) and [onboarding_gate.sh](../scripts/onboarding_gate.sh) — neighboring regression gates that must remain green.

## 1. Architecture and Zero-DB Isolation Contract

### 1.1 Product architecture constraint

`web/team.html` is a buildless single-file application embedded and served by `teamd`. The mobile program is intentionally a presentation-layer-only program:

- No Rust crate, schema, migration, Cargo dependency, or backend endpoint is added or changed.
- All client interactions use only API routes already present in the frozen `teamd` contract.
- PWA installability uses an inline Data-URI Web App Manifest and inline SVG icon assets. This avoids new static files, backend route changes, service-worker persistence requirements, and database writes while still providing install metadata such as `theme-color` and icons.
- All validation interactions are read-only: opening tabs, sheets, modals, inspectors, drawers, menus, and diagnostic views is allowed; submitting mutation forms or invoking `POST`/`PATCH`/`DELETE` transitions is outside the probe contract.

### 1.2 `mobile_ux_gate.sh` six gates

| Gate | Exit on failure | Enforcement |
|---|---:|---|
| 1. Strict file-scope isolation | `10` | Any diff outside the approved mobile surface (`web/team.html`, approved docs/probe/gate files, `TODO.md`, `.herdr/*`) blocks the run before product validation. |
| 2. Frozen backend API contract | `11` | Statically extracts `/api/...`, `/health`, `/mcp`, `/heartbeat`, and `/evidence` references from `team.html` and rejects invented routes not in the frozen 37-route contract. |
| 3. Security, syntax, PII, and document hygiene | `12` | Rejects external CDN scripts/stylesheets, `eval`/`new Function`, private absolute paths, personal email patterns, JavaScript syntax errors, shell syntax errors, probe syntax errors, and broken relative Markdown links. |
| 4. Critical DOM and hook preservation | `13` | Requires the core/onboarding IDs and functions used by the UI and onboarding probes, including authentication, modal, inspector, footer, onboarding, guide, theme, SSE, API, refresh, pan-zoom, and reset hooks. |
| 5. Mobile accessibility/static contract | `14` | Always rejects WCAG 1.4.4 violations (`user-scalable=no` or `maximum-scale=1`). In `--strict-mobile` mode also requires `viewport-fit=cover`, safe-area support, mobile navigation/FAB hooks, manifest, `100dvh`, and reduced-motion support. |
| 6. Ephemeral Chrome + DB integrity | `15` | Starts an isolated temporary seeded `teamd`, captures SQLite schema/table counts/integrity before and after the probe, runs Headless Chrome, and fails on console/page/network errors, assertion failures, overflow violations, DB mutation, or Chrome startup/probe failure. |

A passing run ends with all six gates green and zero newly leaked macOS `com.google.Chrome.code_sign_clone` entries. The probe preserves a pre-existing-clone snapshot, asks the browser to close through CDP `Browser.close`, then removes only clones created by its own run.

### 1.3 Coexistence with neighboring gates

| Gate | Scope | Relationship to mobile gate |
|---|---|---|
| [mobile_ux_gate.sh](../scripts/mobile_ux_gate.sh) | Mobile shell, mobile ergonomics, strict mobile probe, DB immutability during mobile probing | Primary gate for `MOB-00` … `MOB-R10`; must pass in default mode throughout Wave 1 and in `--strict-mobile` mode when strict contracts land. |
| [ui_ux_gate.sh](../scripts/ui_ux_gate.sh) | Existing desktop UI/UX 5-gate regression program | Protects desktop non-regression. Mobile selectors and media queries must not break existing desktop hooks, tab behavior, viewport overflow, or visual contracts. |
| [onboarding_gate.sh](../scripts/onboarding_gate.sh) | Install/onboarding 6-gate regression program | Protects Connect Modal, Get Started, Doctor/manual, install scripts, onboarding hooks, and footer entry points that mobile rounds restyle but must not remove. |

The three gates overlap intentionally at DOM hooks and Chrome/DB integrity. Mobile work is valid only when mobile improvement does not weaken either neighboring contract.

## 2. OSS Benchmark Matrix

| Benchmark | Adopted mechanism | peers-team rounds/items |
|---|---|---|
| Vaul / shadcn Drawer | Bottom-sheet anchoring, grabber affordance, snap detents, drag/fling dismissal, backdrop and scroll isolation | R02-01, R02-02, R02-03, R02-04, R02-06, R04-09, R05-07, R06-04, R07-07, R08-04 |
| Radix / Base UI Dialog | Modal focus discipline, Escape layering, backdrop behavior, accessible dialog semantics, restoration of trigger focus | R02-08, R08-06, R10-01, R10-02 |
| Linear Mobile | Bottom navigation density, compact command surfaces, swipeable card hierarchy, fast status transition ergonomics | R01-04, R02-07, R03-04, R05-03, R05-04, R07-04 |
| Plane (`makeplane/plane`) | Responsive project work views, mobile card/list transformations, filter recovery, compact issue metadata | R03-10, R04-02, R04-03, R05-06, R05-09 |
| Planka | Mobile kanban column snapping, card-first board navigation, touch-friendly empty columns | R05-01, R05-02, R05-10 |
| GitHub Mobile | PR pipeline glanceability, compact repository metadata, copyable branch/SHA identifiers, review/attention surfacing | R06-07, R06-08, R06-09, R07-10 |
| OpenProject | Work-package table/card adaptation, Gantt/calendar mobile decomposition, enterprise filter density | R04-05, R04-07, R04-08, R04-10, R05-06 |
| Slack Mobile | Thread master/detail recovery, sticky composer, safe input zoom behavior, keyboard-aware sheets | R01-09, R07-01, R07-02, R07-03 |
| Telegram Mobile | Bottom-sheet layering, gesture polish, fast horizontal lane navigation, compact media/code handling | R02-02, R02-03, R07-05, R07-06, R07-10 |
| Apple Human Interface Guidelines / WCAG 2.2 AA | 44px-class touch targets, pinch zoom preserved, 16px input anti-zoom, contrast, reduced motion, safe-area insets | R01-01, R01-03, R03-01, R03-02, R09-06, R10-01, R10-02, R10-03 |
| ibelick `baseline-ui` | Craft rules for spacing, hierarchy, responsive rhythm, compact empty states, tabular numerals, balanced text | R03-07, R04-01, R04-04, R05-09, R08-01 |
| ibelick `fixing-accessibility` | ARIA labeling, focus traps/restoration, keyboard operability, zoom and contrast protection | R08-08, R10-01, R10-02, R10-03 |
| ibelick `fixing-motion-performance` | Transform/opacity-only compositor motion, passive listeners, reduced motion, no layout-thrash gesture loops | R01-10, R02-01, R09-05, R09-06, R09-07 |

## 3. Complete 10-Round × 10-Item Specification Matrix

The program backlog is tracked as GitHub issues `#23` through `#32`; the local canonical backlog mirror is [TODO.md](../TODO.md). Item IDs are stable verification identifiers: `R<round>-<item>`.

### Round 1 — Mobile app shell, `100dvh`, safe-area, bottom tab bar (`#23`)

| ID | Specification | Verification criterion |
|---|---|---|
| R01-01 | Add `viewport-fit=cover`, dynamic `#metaThemeColor`, and Apple/mobile web-app capability metadata. | Meta viewport contains no zoom ban; light `#f8fafc` and dark `#0b1120` theme colors synchronize in `applyTheme()`. |
| R01-02 | Add `100vh` fallback before every `100dvh`; replace layout `100vw` with `100%` where scrollbar width can overflow. | Document horizontal overflow is `<= 2px` in every strict viewport. |
| R01-03 | Apply safe-area insets to topbar, bottom nav, drawer, inspector sheet, modal cards, FAB, toast, and auth overlay. | No fixed control is clipped by rounded corners, home indicator, or display cutout in emulated viewports. |
| R01-04 | Add mobile-only 5-slot `#mobBottomNav`: portfolio/tasks/inflight/threads plus `#btnMobMore`. | At `<= 820px`, nav is visible, height `>= 48px`, has `>= 5` controls, all targets `>= 44px`, badges update, and `aria-current="page"` follows tab changes. |
| R01-05 | Add slim mobile topbar with drawer, project switcher, search/command, alert/more controls. | Mobile controls are visible at `<= 820px`; desktop topbar remains intact above `820px`. |
| R01-06 | Replace desktop rail/sidebar interaction on mobile with a slide-in drawer and backdrop. | `#iconRail` is hidden on mobile; drawer opens/closes by button, backdrop, Escape/swipe, locks body scroll, and exposes project/navigation links. |
| R01-07 | Collapse visual desktop footer on mobile without removing required footer hooks. | Footer hooks remain in DOM and programmatically clickable; visible mobile equivalents are available in the More sheet. |
| R01-08 | Add `#mobProjSheet` project switcher bottom sheet. | Sheet has 16px filter input, favorites/status/progress rows, 48px rows, and a full-width new-project CTA. |
| R01-09 | Track `visualViewport` keyboard inset in `--vvk-h` and adjust sheets/modals/composers. | Focused inputs scroll into view and bottom padding reflects the software keyboard without permanent layout shifts. |
| R01-10 | Add global touch polish: overscroll containment, tap-highlight removal, manipulation touch action, press feedback, active-tab autoscroll. | Buttons use compositor-only `transform`/`opacity` motion `<= 150ms`; active folder tab scrolls into view. |

### Round 2 — Vaul/Radix bottom-sheet inspector, snap points, gesture engine (`#24`)

| ID | Specification | Verification criterion |
|---|---|---|
| R02-01 | Mobile `#rightInspector` is closed by default and becomes a bottom sheet when opened. | On 390px portrait `#mainView` width is at least `340px`; opening an item slides the inspector up over a backdrop. |
| R02-02 | Add `.mob-sheet-grabber` and three snap detents (`peek`/`half`/`full`). | Grabber has a 44px hit height; sheet settles at configured `dvh` snap heights. |
| R02-03 | Implement velocity-aware fling dismissal. | Drag beyond 25% or downward velocity over `0.5px/ms` closes; otherwise nearest detent is selected. |
| R02-04 | Isolate sheet-body scrolling and hand off downward dismissal only at scroll top. | Long inspector content scrolls internally without document overscroll or accidental dismissal. |
| R02-05 | Add mobile inspector header controls for back, snap cycling, and close. | Controls are `>= 44px`; `#btnMobCloseInsp` closes cleanly. |
| R02-06 | Convert modal cards to bottom-anchored mobile sheets. | Modal width is viewport-safe, overflow `<= 2px`, header/footer remain accessible, safe-area padding present. |
| R02-07 | Convert command palette to a keyboard-aware mobile sheet. | `#cmdBackdrop` opens with visible input `>= 16px`, quick chips, 48px rows, visible cancel control, and Escape close. |
| R02-08 | Implement unified `MobLayerStack` for drawer/sheets/modal/palette/popover. | Escape or backdrop closes only the topmost layer and honors the uncopied-token close guard. |
| R02-09 | Add guarded mobile pull-to-refresh on `.main-surface`. | Pulling from scroll top by at least 64px reveals the pill and invokes only read/refresh behavior; pan-zoom and open sheets are unaffected. |
| R02-10 | Add sticky thumb-zone footer in inspector for quick actions. | `#inspQuickForm` or equivalent quick actions remain reachable while long content scrolls. |

### Round 3 — Touch ergonomics, 44px targets, anti-zoom, typography, forms (`#25`)

| ID | Specification | Verification criterion |
|---|---|---|
| R03-01 | Enforce 44px-class mobile targets for buttons, nav, tabs, filters, checkboxes, and close controls. | Strict audit finds no sampled primary target below `44px` height or icon-only width. |
| R03-02 | Enforce `font-size >= 16px` on visible mobile text inputs, selects, and textareas. | Strict computed-style audit passes on all visible form controls. |
| R03-03 | Add `.mob-scroll-strip` for horizontal snap toolbars/filter bars. | Toolbars remain one-row scroll strips with edge fade and no document overflow. |
| R03-04 | Add `#mobFab` quick-create speed dial. | FAB is visible on mobile main screens, opens compact actions, is hidden on desktop and while modal/sheet/drawer layers are open. |
| R03-05 | Expose hover-only actions on touch devices. | Task/thread/calendar hover actions are reachable as visible compact buttons or `⋯` affordances under coarse pointers. |
| R03-06 | Fix mobile toast placement, z-index, and swipe dismissal. | Toasts fit safe margins above bottom nav, never clash with command palette z-order, and can be dismissed horizontally. |
| R03-07 | Polish mobile typography and numeric/tabular readability. | Headings use `clamp()`/balanced wrapping, long identifiers wrap safely, counts use tabular numerals. |
| R03-08 | Stack mobile forms into one column with mobile input modes. | Form grids become `1fr`, labels top-align, URL/branch/token fields use suitable `inputmode`/`autocapitalize` settings. |
| R03-09 | Optimize compact mobile landscape. | At `844×390`, main content visible height is at least `220px` and horizontal overflow is `<= 2px`. |
| R03-10 | Add active-filter recovery banner. | When filters/search are active, mobile users see count plus a 44px one-tap reset control. |

### Round 4 — Portfolio and WBS/Gantt/Calendar mobile views (`#26`)

| ID | Specification | Verification criterion |
|---|---|---|
| R04-01 | Portfolio KPI strip becomes 2×2 compact tile grid. | Tiles use tabular numbers and tapping toggles/applies the matching status filter. |
| R04-02 | Portfolio project cards become full-width mobile cards. | One-column layout has progress emphasis plus 44px favorite/TODO/open actions. |
| R04-03 | Executive table adapts to mobile cards or contained horizontal table. | Table mode never creates document-level horizontal overflow. |
| R04-04 | Onboarding progress and empty states stack vertically. | CTAs are full-width, at least 44px high, and remain visible at 360px width. |
| R04-05 | WBS fixed split is replaced by mobile tree/timeline/calendar segmented views. | At 390px the default tree list is usable; neither pane is collapsed to an unusable width. |
| R04-06 | WBS tree rows become responsive cards. | Indent guides, overdue tags, milestone progress, and 44px expand/open interactions are present. |
| R04-07 | Mobile Gantt supports one-finger panning and touch zoom controls. | `touch-action` permits panning; `[−]`, `[+]`, and Today controls are `>= 44px`; Today marker centers on mode switch. |
| R04-08 | Mobile calendar uses compact month grid plus selected-day agenda. | Date cells are at least 44px tall, event overflow is represented by dots/counts, agenda cards are tappable. |
| R04-09 | Calendar `+N` popover becomes a bottom sheet on mobile. | Sheet has grabber/close and is governed by `MobLayerStack`. |
| R04-10 | WBS/calendar toolbar filters move into horizontal snap strips. | Quick filter, critical path, zoom, and mode controls remain accessible with 0px page overflow. |

### Round 5 — Tasks board mobile kanban, touch move, swimlane, bulk actions (`#27`)

| ID | Specification | Verification criterion |
|---|---|---|
| R05-01 | Kanban columns become mobile scroll-snap pages. | `.kanban-cols` scrolls horizontally; columns use about `86vw` width with center snapping and no page overflow. |
| R05-02 | Add mobile kanban status jump pills. | Pills show counts, tapping centers the target column, and passive scroll syncing updates active state. |
| R05-03 | Add one-tap mobile status-transition action sheet. | A visible `[이동 ⇄]` control opens valid next states; probe does not submit transitions. |
| R05-04 | Add horizontal swipe gestures to task cards. | Right swipe offers move/open sheet; left swipe opens inspector; vertical scrolling remains smooth. |
| R05-05 | Swimlane matrix becomes area accordions on mobile. | Area headers show counts and expand/collapse at 44px height with stacked cards inside. |
| R05-06 | Tasks table becomes a mobile card list. | Priority, title clamp, status, assignee/device, branch chip, and inspector open interaction remain visible. |
| R05-07 | Add mobile facet-filter bottom sheet. | Status/priority/area/device/sort chips are 44px and footer Apply/Reset controls are sticky. |
| R05-08 | Reposition mobile multi-select bulk bar above bottom nav. | Bulk bar bottom offset clears nav and safe area; checkboxes/buttons are touch-sized. |
| R05-09 | Polish mobile task-card density and WIP signaling. | IDs use tabular numerals, titles clamp to two lines, metadata wraps cleanly, WIP warnings remain visible. |
| R05-10 | Add compact empty-column quick-add placeholders. | Empty columns expose full-width 44px add-task actions without expanding page width. |

### Round 6 — Areas/Git graph and Inflight PR mobile UX (`#28`)

| ID | Specification | Verification criterion |
|---|---|---|
| R06-01 | Add mobile Areas map/Baalda/table segmented switcher. | All three sub-modes are reachable on 390px without hidden or crushed panes. |
| R06-02 | Convert area cards to mobile cards with copyable globs/branches and touch approval. | Copy/approve affordances are at least 44px and do not trigger backend mutation during probing. |
| R06-03 | Make Git graph auto-fit with one-finger pan, pinch zoom, and touch controls. | SVG pan-zoom remains operable and does not capture normal document scroll outside the graph surface. |
| R06-04 | Add full-screen mobile Git graph modal/sheet. | Graph can expand into a viewport-safe layer with close/backdrop/Escape behavior. |
| R06-05 | Convert Baalda permission board to mobile segments or accordions. | Permission columns do not force horizontal document overflow. |
| R06-06 | Add mobile area-violation banner and jump action. | Violation messaging remains visible and routes attention without widening the page. |
| R06-07 | Convert Inflight PR rail to a one-column card stack. | PR cards preserve branch/SHA/status metadata in readable mobile hierarchy. |
| R06-08 | Compact the six-stage Path-to-Production stepper. | Stage labels/status fit mobile width or use horizontal snap without document overflow. |
| R06-09 | Keep `Need You` attention summary sticky and glanceable. | Attention items remain reachable while scrolling PR details. |
| R06-10 | Fit Inflight vertical timeline width to mobile. | Timeline content wraps and avoids horizontal overflow on 360px–430px devices. |

### Round 7 — Threads/decisions and devices/topology mobile UX (`#29`)

| ID | Specification | Verification criterion |
|---|---|---|
| R07-01 | Add mobile Threads room/lanes/quadrant segmented switcher. | All sub-modes are reachable and state is preserved across switches. |
| R07-02 | Implement room master/detail navigation with `← 목록`. | Opening a thread shows detail on mobile; back returns to the list without losing scroll context. |
| R07-03 | Add sticky mobile comment composer. | Composer input is `>= 16px`, send is `>= 44px`, and software keyboard does not occlude the field. |
| R07-04 | Add one-tap ADR action bar for approve/hold/resolve. | Actions are visible as touch-sized controls; the probe inspects but never submits them. |
| R07-05 | Convert four lanes to scroll-snap columns with jump pills. | Lane pagination mirrors mobile kanban behavior and preserves counts. |
| R07-06 | Convert quadrant view to mobile tabs or a one-column stack. | Quadrants remain legible without overlap at 360px–430px widths. |
| R07-07 | Make device topology auto-fit, pinch-zoomable, and node-detail capable. | Tapping a node opens a mobile detail sheet rather than relying on desktop hover. |
| R07-08 | Convert device list to mobile cards. | Device health, heartbeat freshness, and task counts remain legible in stacked cards. |
| R07-09 | Provide full-width add-device entry and offline-only toggle. | Both controls fit 360px width and remain at least 44px tall. |
| R07-10 | Make markdown/code blocks horizontally contained and copyable. | Code uses internal `overflow-x: auto`; copy controls are visible without page-level overflow. |

### Round 8 — Mobile onboarding, Connect Modal 2.0, Doctor, login (`#30`)

| ID | Specification | Verification criterion |
|---|---|---|
| R08-01 | Stack Get Started into one column with mobile role segmentation. | Role selection is touch-sized and no onboarding card exceeds mobile width. |
| R08-02 | Convert onboarding checklist to touch accordions. | Step headers are at least 44px and expand/collapse without losing progress state. |
| R08-03 | Use 16px one-line draft inputs with example chips. | Inputs avoid iOS auto-zoom and chips wrap safely. |
| R08-04 | Convert Connect Modal to a mobile bottom sheet with horizontal MCP preset chips. | `openAddDeviceModal` opens a viewport-safe sheet with overflow `<= 2px`. |
| R08-05 | Make code snippets and copy/save/test actions mobile-friendly. | Snippet bodies scroll internally; full-width actions are at least 44px. |
| R08-06 | Integrate uncopied-token close guard with swipe/backdrop/layer stack. | Close confirmation is preserved; no accidental data-loss path bypasses the guard. |
| R08-07 | Convert Doctor/manual modal to mobile tabs and diagnostic cards. | Four tabs and diagnostic cards remain navigable without horizontal page overflow. |
| R08-08 | Make login overlay mobile-safe. | `100vh` fallback plus `100dvh`, 16px inputs, password visibility toggle, and safe-area padding are present. |
| R08-09 | Convert creation/edit modals to one-column mobile forms with sticky save. | Primary footer action remains reachable and does not submit during read-only probing. |
| R08-10 | Add mobile `#enroll=` handoff banner. | Enrollment fragments are visibly explained on small screens without exposing secrets in screenshots. |

### Round 9 — PWA installability, offline resilience, performance/motion (`#31`)

| ID | Specification | Verification criterion |
|---|---|---|
| R09-01 | Add inline Data-URI Web App Manifest and SVG app icons. | `<link rel="manifest" href="data:application/manifest+json,...">` exists and parseable manifest metadata includes icons/theme colors. |
| R09-02 | Add offline/SSE reconnect slim banner with one-tap reconnect. | Network/SSE state is surfaced without blocking content or mutating data. |
| R09-03 | Re-check health on `visibilitychange`/`pageshow`. | Returning to the app triggers read-only freshness checks. |
| R09-04 | Add `beforeinstallprompt` and iOS home-screen guidance chip. | Install guidance is dismissible and does not cover primary navigation. |
| R09-05 | Restrict motion to compositor-safe `transform`/`opacity` at `<= 200ms`. | No mobile shell animation animates layout properties such as width/height/top/left. |
| R09-06 | Respect `prefers-reduced-motion: reduce`. | Strict probe verifies reduced-motion media rule presence and effective behavior. |
| R09-07 | Use passive listeners and `requestAnimationFrame` throttling for scroll/gesture work. | Scroll synchronization does not thrash layout or block vertical scrolling. |
| R09-08 | Apply `content-visibility: auto` where safe for expensive mobile sections. | Rendering cost is reduced without breaking find-in-page, accessibility, or layout measurement. |
| R09-09 | Add mobile settings/reset integration in the More sheet. | `pt.mob.*` preferences reset cleanly while existing global reset hooks remain intact. |
| R09-10 | Clean up mobile layer state on breakpoint resize. | Resizing from 390px to 1440px closes mobile sheets/drawers and restores desktop shell without stale backdrops. |

### Round 10 — Accessibility, full probe, triple gate, cross-verification, release (`#32`)

| ID | Specification | Verification criterion |
|---|---|---|
| R10-01 | Complete ARIA/focus behavior for bottom nav, drawer, sheets, and dialogs. | Layers have appropriate roles/labels, focus trap, Escape close, and trigger-focus restoration. |
| R10-02 | Audit icon-only controls and decorative SVGs. | Icon-only controls expose accessible names; decorative SVGs use `aria-hidden`. |
| R10-03 | Verify WCAG AA contrast in light and dark themes. | Key mobile text/control samples measure at least `4.5:1` relative-luminance contrast. |
| R10-04 | Expand `mobile_ux_chrome_probe.mjs` to the six-viewport full matrix. | Probe covers 360×800, 390×844, 430×932, 844×390, 768×1024, and 1440×900 with structured JSON. |
| R10-05 | Pass strict mobile gate with zero Chrome clone leaks. | `./scripts/mobile_ux_gate.sh --strict-mobile` exits `0` and clone leak count is `0`. |
| R10-06 | Keep desktop UI and onboarding gates green. | `ui_ux_gate.sh` and `onboarding_gate.sh` pass with no regression. |
| R10-07 | Maintain this engineering reference. | [docs/mobile-ux-rounds.md](mobile-ux-rounds.md) remains synchronized with rounds, gates, and probe contracts. |
| R10-08 | Perform heterogeneous-model verification and backpropagate findings. | Independent review evidence is recorded and actionable findings are either fixed or explicitly deferred. |
| R10-09 | Complete advisor review and visual QA. | Advisor verdict and screenshot review cover light/dark portrait, landscape, tablet, and desktop. |
| R10-10 | Close program issues and release through the normal main/release path. | All ten round issues are closed only after merge, release build, deployment, and post-deploy verification evidence exists. |

## 4. Multi-Viewport Verification Matrix

| Viewport | Emulation | Theme/mode coverage | Required checks |
|---|---|---|---|
| `360×800` small Android | `mobile: true`, `deviceScaleFactor: 2`, touch enabled | Light smoke | Portfolio, tasks, WBS, threads, devices render without crash; strict mode overflow `<= 2px`. |
| `390×844` iPhone 14/15 | `mobile: true`, `deviceScaleFactor: 2`, touch enabled | Light + Dark full matrix | All 7 tabs and key sub-modes; bottom nav; inspector sheet; FAB; command palette; More sheet; onboarding/connect/guide modals; input font; touch targets; strict overflow. |
| `430×932` iPhone Pro Max | `mobile: true`, `deviceScaleFactor: 3`, touch enabled | Light smoke | Portfolio, tasks, inflight render without crash; strict overflow `<= 2px`. |
| `844×390` mobile landscape | `mobile: true`, landscape dimensions, touch enabled | Light smoke | Compact shell remains usable, `#mainView` visible height `>= 220px`, strict overflow `<= 2px`. |
| `768×1024` tablet portrait | `mobile: true`, `deviceScaleFactor: 2`, touch enabled | Light smoke | Key tabs render without crash; strict overflow `<= 2px`; layout must not incorrectly use the narrow-phone shell if tablet rules differ. |
| `1440×900` desktop | `mobile: false`, `deviceScaleFactor: 1` | Light + Dark non-regression | Desktop `#iconRail` visible, `#mobBottomNav` hidden, desktop overflow `<= 2px` (target `0px`), no mobile-only fixed layers left open after resize. |

### Touch emulation parameters

Mobile viewports enable CDP touch emulation with `maxTouchPoints: 5`. Desktop uses non-mobile emulation. The probe uses CDP Input events only where a DOM click is insufficient; all interactions remain read-only.

### Theme coverage

Light and dark coverage is mandatory on 390×844 and 1440×900. Theme switches must not create console errors, horizontal overflow, stale mobile layers, or unreadable key contrast samples.

## 5. Probe CLI and Read-Only Contract

Usage:

```sh
node scripts/mobile_ux_chrome_probe.mjs <url> [--strict-mobile] [--wave1-only] [--screenshots-dir <dir>]
```

- Default mode is the Wave 1 baseline-compatible mode: zero console/page/HTTP failures, desktop non-regression, and multi-viewport no-crash smoke with relaxed overflow enforcement where the pre-mobile baseline is expected to be non-compliant.
- `--strict-mobile` enforces the complete strict assertion matrix and overflow limit across the mobile rounds.
- `--wave1-only` limits strict assertions to Rounds 1–5 and skips Round 6–10 contracts such as manifest, contrast, and resize-cleanup checks.
- `--screenshots-dir <dir>` writes PNG artifacts outside the git repository. Required visual-QA artifact names are `mob-390-light-portfolio.png`, `mob-390-dark-tasks.png`, `mob-390-dark-inspector.png`, `mob-390-light-threads.png`, `mob-390-dark-devices.png`, `mob-844x390-landscape.png`, `mob-768-tablet.png`, and `mob-1440-desktop.png`.

The probe prints structured JSON containing `ok`, `strict_mobile`, `wave1_only`, `viewports_checked`, `assertions_count`, `checks_count`, `console_errors`, `page_errors`, `failed_requests`, `overflow_issues`, `contrast_samples`, and `screenshots_saved`. Exit code is `0` when `ok` is true and `15` otherwise.

## 6. Verification Commands

Default Wave 1 gate:

```sh
node --check scripts/mobile_ux_chrome_probe.mjs
./scripts/mobile_ux_gate.sh
```

Strict mobile gate, once strict contracts are implemented:

```sh
./scripts/mobile_ux_gate.sh --strict-mobile
```

Screenshot capture for visual QA must write outside the repository, for example to a temporary directory chosen by the operator:

```sh
node scripts/mobile_ux_chrome_probe.mjs <url> --strict-mobile --screenshots-dir /tmp/peers-mob-shots
```

No screenshot artifact belongs inside the git worktree.
