# Mobile UI/UX v2 Readability & Real-Phone Ergonomics Program (`MOB2-00` … `MOB2-R10`)

Engineering specification, visual-audit benchmark, and 4-gate verification contract for the peers-team Mobile UI/UX v2 redesign of the single-file [team.html](../web/team.html) dashboard.

Executable and governance artifacts:

- [mobile_ux_v2_gate.sh](../scripts/mobile_ux_v2_gate.sh) — hard 6-stage Mobile UX v2 isolation and real-ergonomics gate.
- [mobile_ux_v2_chrome_probe.mjs](../scripts/mobile_ux_v2_chrome_probe.mjs) — zero-dependency Headless Chrome/CDP ergonomics & 14-screen probe.
- [mobile-ux-rounds.md](./mobile-ux-rounds.md) — v1 mobile foundation specification (`MOB-00` … `MOB-R10`).
- [TODO.md](../TODO.md) — canonical local backlog mirror for issues `#33`–`#42`.

---

## 1. Why Mobile UX v2 (Real-Phone Visual Audit Findings & Before/After Targets)

Although Mobile UX v1 (`fa444d6`, `#23`–`#32`) established the mobile shell, bottom sheet, touch targets, and 0px horizontal overflow, a real-phone `390×844` visual audit exposed severe ergonomics, information-density, and readability regressions: duplicated navigation bars, floating FAB overlap over card CTAs, 370–640px of stacked chrome pushing real data below the fold, 9.5–11px micro-text inside 3-level nested borders, broken modal scrolling, and SSE re-renders snapping `scrollTop` back to `0`.

| Area / Defect | v1 Measured Baseline (`fa444d6`, `390×844`) | v2 Design Target | `--strict-v2` Gate Contract |
|---|---|---|---|
| **Double Navigation** | `#folderTabs` remains visible (`display: flex`, ~48px) directly duplicating `#mobBottomNav` | `#folderTabs` hidden on `<= 820px` & compact landscape; desktop `>= 1024px` unchanged | `#folderTabs` `display === 'none'` on 390px, visible on 1440px |
| **FAB Obstruction & Bottom Stack** | `#mobFab` (`52×52`, fixed `bottom: 66px`) overlaps card footers (20px portrait / 38px landscape) & collides at 128px with menu/scroll-top/toast/bulk bar | Dock `#mobFab` (`44×44` `+`) into mobile topbar right cluster; single non-colliding bottom stack (`84px + safe-area`) | `#mobFab >= 44×44` and `fabOverlapsMain === false` |
| **Portfolio (`0`) Above-the-Fold** | 1st project card starts at **`y = 506px`** behind ~374px chrome + 2×2 KPI boxes | Single-row 56px snap KPI strip + 1-row filter/sort/view bar; 1st card **`y <= 240px`** | Visible card `50 < top <= 310px` |
| **WBS / Calendar (`1`)** | 2-row toolbar + duplicate zoom bar; tapping `[캘린더]` stays stuck on tree | 3-segment + 1-row filter strip; timeline-only zoom bar; 1st row **`y <= 215px`**; instant 7-col Calendar + Agenda | Visible row `50 < top <= 300px`; calendar grid (`>= 7` cells) + agenda mounted |
| **Tasks Kanban (`2`)** | 1st card at **`y = 431px`**; `.tc-title` 13.5px below `.tc-hover-bar`; `.tc-chk` 0px content-box bug; 3-line `.live-strip` with vertical scrollbar | 36px 1-line LIVE ticker + 1-row toolbar + 3-row card (`15px` full-width title, `[이동 ⇄]` in footer); 1st card **`y <= 265px`** | `50 < top <= 320px`, title width `>= 230px`, font `>= 14px`, `.live-strip <= 48px` & no vertical scrollbar |
| **Areas (`3`)** | 1st card at **`y = 680px`** behind two 110px stacked callouts + dead `.baalda-summary-bar` | 48–52px `.mob-alert-strip` + 1-row `nowrap` filters; 1st `.area-card` **`y <= 270px`** | Visible `.area-card` `50 < top <= 320px` |
| **Inflight PRs (`4`)** | 1st PR **off-screen (`> 844px`)** behind 520px chrome + duplicate stage filter row + squished 2-line elliptical pills | 52px Need-You bar + single `nowrap` stage strip + 36px telemetry; 1st PR **`y <= 290px`** | Visible PR `50 < top <= 340px`, stage pills `maxPillH <= 48px` |
| **Threads (`5`) List & Master-Detail** | **640px** vertical chrome before 1st thread; 96px left `☆ ⏰` column crushes titles (~12 chars); dark active `#` white-on-white; broken master-detail | 44px horizontal channel chip strip; remove left `☆ ⏰` column; `15px` full-width titles (`y <= 240px`); guaranteed `← 목록` + `16px` composer | `50 < top <= 300px`, title width `>= 220px`, back button + `>= 16px` composer visible, dark active chip contrast `>= 4.5:1` |
| **Devices (`6`)** | 1st readable card at **`y = 773px`** behind microscopic SVG topology + 2 duplicate `오프라인 표시` toggles + dead `.collapse-bar` | Default mobile pane to `[장치 목록]` cards (`y <= 260px`, `16px` title); single offline toggle; `[토폴로지 맵]` 54dvh tab | Visible `.mob-dev-card` `50 < top <= 320px`, title `>= 14px`, `<= 1` visible offline toggle |
| **Modal Scrollability (`#modalForm`)** | `<form id="modalForm">` lacks flex constraints inside `overflow: hidden` `.modal-card` → long forms clipped | `#modalForm { display: flex; flex-direction: column; flex: 1; min-height: 0; }` + scrollable `.modal-body` | `#modalForm` `display === 'flex'` and `.modal-body` `overflowY` in `auto\|scroll` |
| **Scroll Retention on Refresh / SSE** | `renderMainView()` sets `el.innerHTML` without saving `scrollTop` → SSE yanks user back to `0` | Capture/restore `#mainView.scrollTop` when `state._lastScrollTab === state.tab`; 1.5s scroll guard in `userHoldsUi()` | Scrolling `#mainView` to `120px` + triggering `refreshAll()` keeps `scrollTop >= 100px` |
| **Typography & Card Surfaces** | 9.5–11px badges/chips/meta inside 3–4 nested borders ("box soup") | 1-layer flat cards (`12px` radius), borderless tinted chips, `15–16px` titles, `14px` body, `>= 12px` meta | Enforced across title font, contrast, pill height, and visual QA |

---

## 2. OSS Benchmark References

| Benchmark | Adopted Mobile Pattern | Target Rounds |
|---|---|---|
| **Linear Mobile** | Context topbar (`View · Scope`), compact single-row filter/jump strips, calm 3-row issue cards with action sheet, fast status transitions | R01, R02, R04, R07 |
| **GitHub Mobile PR Inbox** | Glanceable attention banner, single-line stage filters, compact 6-dot pipeline bar, risk badge + 1-tap review CTA | R06 |
| **Toss TDS** | High-contrast 1-layer flat cards on subtle canvas (`#f3f5f8` light / 3-tier dark), clear typographic hierarchy (`15–17px` bold titles), one Primary CTA per surface | R02, R03, R08 |
| **Planka** | Touch-first mobile Kanban status jump pills, compact column headers with on-demand quick-add, full-width scannable task cards | R04 |
| **Plane** | Unified segmented view switchers (`[칸반\|스윔레인\|표]`, `[트리\|타임라인\|캘린더]`), sticky Filter/Display bottom sheet, compact project health metrics | R03, R04, R05 |
| **Slack Mobile** | Horizontal channel chip strip, full-width thread rows without left action clutter, reliable Master-Detail conversation view with sticky `← 목록` bar & `16px` composer | R07 |
| **Tailscale Mobile** | Card-first device status list with pulsing heartbeat freshness, inline peer chips, clean summary pill, optional map/detail drill-down | R08 |
| **Vaul / Radix Dialog** | Flex-bounded scrollable modal forms (`min-height: 0`), slim sheet grabber, layered `Esc`/backdrop stack (`MobLayerStack`), duplicate-back elimination | R01, R02, R09 |
| **ibelick `baseline-ui`** | Flat card separation, tabular numerals, balanced spacing rhythm, badge trimming (`<= 3` inline), elimination of sub-12px mobile text | R02, R03, R06, R09 |
| **ibelick `fixing-accessibility`** | `>= 44×44` touch targets, `>= 16px` anti-zoom inputs, WCAG AA `>= 4.5:1` (active dark chips `>= 7:1`), preserved pinch-zoom, clean `aria-current` | R01, R02, R07, R09 |
| **ibelick `fixing-motion-performance`** | GPU compositor-only (`transform`, `opacity`) transitions `<= 200ms`, zero layout thrash, full `prefers-reduced-motion` parity | R01, R02, R09 |

---

## 3. Complete 10-Round × 10-Item (100-Item) Specification Matrix

Tracked in GitHub issues `#33`–`#42` and mirrored in [TODO.md](../TODO.md).

### Round 1 — Eliminate Double-Nav, Smart Context Topbar & Docked `+` (`#33`)

| ID | Specification | Target / Verification |
|---|---|---|
| R01-01 | Hide `#folderTabs` on mobile (`<= 820px` and compact landscape) while keeping DOM intact for `switchTab`/`syncTabUi`. | `#folderTabs` `display === 'none'` on 390px; visible on 1440px. |
| R01-02 | Upgrade mobile topbar (`52px` portrait, `44px` landscape) with `#mobViewTitle` (from `TAB_META`) + compact project sub-label (`전체 ▾`). | Active tab title & project stay synced on every switch. |
| R01-03 | Dock `#mobFab` (`44×44` `+`) into mobile topbar right cluster (`position: static` on mobile, hidden on desktop `>= 821px` non-landscape). | `#mobFab >= 44×44`, `fabOverlapsMain === false`, hidden while modal open. |
| R01-04 | Upgrade `#mobFabMenu` into a docked top-right dropdown / action sheet (`52px` rows with 1-line subtitle, dismissible backdrop, `MobLayerStack`, preserves `hidden` toggle). | Opens/closes via `hidden` attribute (Advisor F1). |
| R01-05 | Polish `#mobBottomNav` (`56px + safe-area`), set `.main-scroll` `padding-bottom: calc(84px + safe-area)`, fix `.scroll-top-btn` to `fixed`, de-collide `.toast-wrap` & `.bulk-float-bar`. | Zero overlap across bottom nav, cards, toasts, and scroll-top. |
| R01-06 | Preserve `#mainView.scrollTop` in `renderMainView()` when `state._lastScrollTab === state.tab`; guard active scroll in `userHoldsUi()` for 1.5s. | `scrollTop` stays `>= 100px` after `refreshAll()`. |
| R01-07 | Hide desktop-only keyboard hint strings (`.mob-hide-kbd`, `⌘K`, hover hints) on mobile. | Zero desktop shortcut noise on `<= 820px`. |
| R01-08 | Hide horizontal strip scrollbars (`scrollbar-width: none`) and slim vertical scrollbars on mobile. | Clean horizontal chip/KPI strips with 0px page overflow. |
| R01-09 | Compress redundant H1/H2 `.sec-title` headers inside `#mainView` on mobile since topbar shows active tab title. | Reclaims 40–52px above the fold on every tab. |
| R01-10 | Polish `#mobSidebarDrawer` and `#mobMoreSheet` with clear active-tab highlight, project switch shortcut, and 1-tap refresh. | Active tab highlighted; `#mobMoreSheet h3` contrast `>= 4.5:1`. |

### Round 2 — Visual Hierarchy, Typography & Flat Card Design System (`#34`)

| ID | Specification | Target / Verification |
|---|---|---|
| R02-01 | De-boxify mobile cards into 1-layer flat surfaces (`border-radius: 12px`, `padding: 14px 16px`), making inner `.badge`/`.glob-chip`/metric chips borderless tinted fills. | Eliminates 3-level nested card borders. |
| R02-02 | Enforce mobile typography floor: titles `15–16px` bold (`line-height: 1.38`), body `14px`, metadata/badges `>= 12px`. | Zero 9.5–11px text on mobile cards. |
| R02-03 | Enforce `white-space: nowrap; flex-shrink: 0` on all mobile filter/status/stage pills. | Zero tall 2-line squished elliptical pills. |
| R02-04 | Calibrate dark-mode 3-tier elevation (`--bg` < `--surface` < `--surface-2`) with crisp borders and active chip contrast `>= 7:1`. | WCAG AA+ dark contrast across all views. |
| R02-05 | Calibrate light-mode mobile canvas (`#f3f5f8`) vs white `#ffffff` cards with subtle elevation shadow. | Immediate visual card separation in Light theme. |
| R02-06 | Enforce one Primary CTA per mobile screen/card; move secondary actions to compact outline or `⋯` sheet. | Reduces visual competition in footers/toolbars. |
| R02-07 | Trim inline card badges on mobile to top 3 essential badges (full metadata remains in inspector sheet). | Scannable mobile cards without badge clutter. |
| R02-08 | Standardize compact `.mob-alert-strip` (`min-height: 48px`, single horizontal row with CTA) replacing 110px stacked alert boxes. | Reused in Areas and Inflight. |
| R02-09 | Unify segmented controls (`.mob-wbs-seg`, `.mob-area-seg`, `.mob-thread-seg`, `.mob-dev-seg`) to one `42–44px` inset-track pill pattern. | Consistent touch target and active indicator. |
| R02-10 | Fix P0 `#modalForm` flex scroll (`display: flex; flex-direction: column; flex: 1; min-height: 0;` + `.modal-card { min-height: 0; }`) and slim `.mob-sheet-grabber` (`26px` visual). | Long modals scroll cleanly inside `.modal-body`. |

### Round 3 — Portfolio (`0`) Executive Cards & Compact KPI Strip (`#35`)

| ID | Specification | Target / Verification |
|---|---|---|
| R03-01 | Replace tall 2×2 KPI boxes (190px) with a single-row ~56px horizontal snap KPI metric strip (`활성`, `진척`, `장치`, `결단`) toggling filters on tap. | Saves ~130px vertical chrome. |
| R03-02 | Collapse redundant Portfolio header row on mobile while keeping `#btnOpenOnboarding` & `#btnNewProjectTop` in DOM/clickable for probes. | Onboarding strip slimmed to 1 line when incomplete. |
| R03-03 | Merge filter pills, sort, and `[카드\|표]` switch into one compact row (`height <= 44px`). | Single toolbar row above cards. |
| R03-04 | Bring first project card above the fold to **`y <= 240px`** on `390×844`. | Strict gate verifies `50 < top <= 310px`. |
| R03-05 | Redesign mobile project card: `17px` bold title + status + `%`, `6px` stacked progress bar, 4 borderless inline metric columns. | Zero inner-box soup. |
| R03-06 | Simplify project card footer to primary `[콘솔 진입]` (`flex: 1`) + compact `44×44` `[TODO]` & `[관리]`. | Clear single primary action. |
| R03-07 | Style inline `TODO.md` preview at `13.5–14px` with 1-line clamp, max 5 rows + expand toggle. | Readable without horizontal overflow. |
| R03-08 | Present Portfolio Executive Table mode as clean 3-line stacked cards on mobile. | Zero horizontal page overflow in Table mode. |
| R03-09 | Fold `보관 포함` toggle into the compact filter chip strip on mobile. | Eliminates extra checkbox row. |
| R03-10 | Polish `#mobProjSheet` with active checkmark, mini progress bar, and `>= 16px` instant filter input. | Fast project switching without iOS zoom. |

### Round 4 — Tasks Board (`2`) Linear/Planka Mobile Kanban & Cards (`#36`)

| ID | Specification | Target / Verification |
|---|---|---|
| R04-01 | Convert wrapped 3-line `.live-strip` with scrollbar into a `36px` single-line ticker pill opening an active-agents mini sheet on tap. | Strict gate: `.live-strip` height `<= 48px` & zero vertical scrollbar. |
| R04-02 | Collapse 3 stacked Tasks toolbars into one row: `[칸반\|스윔레인\|표]` segment + `[필터 (N)]` 44px button (Sort/Compact/Hide-Empty moved into Filter sheet). | Saves ~100px above the Kanban columns. |
| R04-03 | Render a crisp `40px` single-line Kanban status jump pill bar (`nowrap`, synced active state). | Instant column jump without wrapping. |
| R04-04 | Bring first Kanban task card above the fold to **`y <= 265px`** on `390×844` (3+ cards visible). | Strict gate: `50 < top <= 320px`. |
| R04-05 | Redesign `.task-card` into 3 flex rows: (1) borderless area/priority/ID meta, (2) full-width `15px` bold title (`>= 260px` target), (3) assignee + `[이동 ⇄]` button (removing `.tc-hover-bar` above title). | Strict gate: title width `>= 230px`, font `>= 14px`. |
| R04-06 | Fix P0 `.tc-chk` 0px content-box bug (`padding: 0; width: 20px; height: 20px` inside 44px tap label) and hide bulk checkboxes until `[선택]` mode is enabled. | Reclaims horizontal title width and fixes check glyph. |
| R04-07 | Compact Kanban column header (`38px`) with `+` quick-add toggle; hide bottom `+ 빠른 과제 추가` input until tapped. | Cleaner columns with more visible cards. |
| R04-08 | Polish `openMobTaskMoveSheet(taskId)` with current status badge, highlighted recommended next status, 52px rows, Copy ID, and Open Inspector. | Fast 2-tap status transition. |
| R04-09 | Unify mobile Tasks Table cards and Swimlane accordion cards to the same 3-row flat task card layout. | Consistent typography and affordances across modes. |
| R04-10 | Polish mobile Filter & Display bottom sheet with Status/Priority/Area/Device/Sort/Display toggles + sticky `[적용]`/`[초기화]` footer. | All inputs `>= 16px`, zero overflow. |

### Round 5 — WBS / Gantt / Calendar (`1`) Mobile View & Interactive Agenda (`#37`)

| ID | Specification | Target / Verification |
|---|---|---|
| R05-01 | Compress WBS mobile top chrome to `[트리\|타임라인\|캘린더]` 3-segment + 1-row quick-filter strip (`전체·지연·차단·진행`); first milestone **`y <= 215px`**. | Strict gate: `50 < top <= 300px`. |
| R05-02 | Scope zoom (`일간\|주간\|전체`) and `오늘로` controls strictly to `mobWbsPane === 'timeline'` and remove duplicate zoom bar. | Zero dead controls in Tree/Calendar panes. |
| R05-03 | Redesign mobile milestone header card: `M1` chip + `16px` bold title + `%` + `4px` progress bar + 1 meta line + compact `[전파]`. | Clear milestone hierarchy. |
| R05-04 | Redesign child WBS rows into 2 tight lines (guide + ID + `15px` title; meta + status + `⋯` action sheet) replacing loose `↑ ↓ +` buttons. | Eliminates cluttered inline micro-buttons. |
| R05-05 | Provide `44×44` expand/collapse hit area on milestone/parent rows and tap-to-open inspector sheet. | WCAG touch compliance on tree controls. |
| R05-06 | Enhance mobile Gantt readability: sticky `110px` left label column, 1-finger horizontal pan, `28px` rounded bars, crisp red `오늘` line. | Readable timeline without document overflow. |
| R05-07 | Present one compact `[일간\|주간\|전체] [오늘]` bar inside timeline pane only. | Single zoom/today control surface. |
| R05-08 | Guarantee tapping `[캘린더]` immediately switches `state.wbsMode = 'calendar'` & `state.mobWbsPane = 'calendar'`, mounting 7-col dot grid + Selected-Day Agenda cards. | Strict gate verifies `.cal-grid .cal-cell` (`>= 7`) and visible `.mob-cal-agenda`. |
| R05-09 | Render `< YYYY년 M월 >` + `[오늘]` (`44px` buttons) and clean empty-day agenda copy. | Easy month navigation on small screens. |
| R05-10 | Display active WBS quick-filter count with 1-tap reset chip. | Prevents hidden-filter confusion. |

### Round 6 — Areas (`3`) & Inflight PR Pipeline (`4`) Above-the-Fold (`#38`)

| ID | Specification | Target / Verification |
|---|---|---|
| R06-01 | Replace two 110px stacked Areas callouts + desktop hover hint with 48–52px `.mob-alert-strip`; fix dead `.baalda-summary-bar` class and hide on `cards`/`git` panes. | Reclaims ~280px vertical space. |
| R06-02 | Add single-row `nowrap` Areas filter strip so first `.area-card` starts at **`y <= 270px`**. | Strict gate: visible `.area-card` `50 < top <= 320px`. |
| R06-03 | Redesign mobile `.area-card` into 3 clean layers: `16px` name + approval pill; 1-tap branch copy + Ahead/Behind + borderless glob chips; permission counts + 44px CTA. | Flat, scannable area ownership card. |
| R06-04 | Polish mobile Git Graph pane with high-contrast nodes, readable default zoom, and floating `[−\|Fit\|+\|전체화면]` corner bar. | Legible branch graph on 390px. |
| R06-05 | Present Baalda permission board with `[쓰기\|참조\|금지]` 3-segment + area selector + 1-col flat rule cards. | Zero table squeeze on mobile. |
| R06-06 | Shrink Inflight `Need You` banner into a 52px single-line urgent alert strip (`🚨 대표 확인 N건 · PR #N [확인]`). | Immediately actionable without blocking the fold. |
| R06-07 | Delete duplicate Inflight stage filter row on mobile; render one `overflow-x: auto; white-space: nowrap` stage strip (`36–42px` pills). | Strict gate: `maxPillH <= 48px` with `pillCount > 0`. |
| R06-08 | Compress `.inflight-summary` into a 36px 1-line telemetry strip so first PR card starts at **`y <= 290px`**. | Strict gate: visible PR `50 < top <= 340px`. |
| R06-09 | Redesign mobile PR card: `#N` + `15px` bold title + risk pill + 6-dot progress bar + active stage + `[검토/승인]` CTA (`>= 12px` meta, zero 9.5px `.inf-copy-btn`). | Readable PR status at a glance. |
| R06-10 | Fold `one-way 위험만` & `GitHub 동기화` into compact inline chips next to telemetry bar. | Removes 2 full stacked button rows. |

### Round 7 — Threads (`5`) Slack/Linear Master-Detail & Readable Titles (`#39`)

| ID | Specification | Target / Verification |
|---|---|---|
| R07-01 | Replace 354px 7-row vertical `CHANNELS` list with a 44px 1-row horizontal scrollable channel chip strip and compact single-row kind filter. | Reclaims ~400px before first thread. |
| R07-02 | Fix dark-mode active channel chip `#` white-on-white contrast bug (`>= 7:1` target in Light & Dark). | Strict gate verifies dark active channel contrast `>= 4.5:1`. |
| R07-03 | Remove 96px left `☆ ⏰` (`.room-quick-tri`) column from mobile thread rows; render full-width `15px` bold title (`>= 250px` target, 2-line clamp) + meta snippet. | Strict gate: title width `>= 220px`. |
| R07-04 | Bring first thread row above the fold to **`y <= 240px`** (5+ threads visible). | Strict gate: `50 < top <= 300px`. |
| R07-05 | Guarantee tapping any thread row switches `state.mobRoomPane = 'detail'`, showing sticky top bar (`#btnMobRoomBack` `← 목록` 44×44 + title + pin/snooze) registered in `MobLayerStack`. | Strict gate verifies visible Back button on tap. |
| R07-06 | Render compact ADR decision summary at top of mobile conversation with 44px `[승인]/[보류]/[해결]` action bar. | One-tap human decision flow. |
| R07-07 | Format conversation messages with `12.5px` sender/time header, `14px` (`1.55` line-height) bubbles, and horizontally scrollable code blocks with copy button. | Zero code-block page overflow. |
| R07-08 | Keep sticky bottom conversation composer (`>= 16px` auto-growing textarea + 44×44 send + `safe-area-inset-bottom` + `--vvk-h` OSK lift). | Strict gate verifies visible composer with `fontSize >= 16px`. |
| R07-09 | Align 4-Lane mobile `86vw` Scroll-Snap columns + lane jump pills to unified `>= 14px` title and `nowrap` pill rules. | Consistent lane ergonomics. |
| R07-10 | Align 2×2 Quadrant mobile 4-segment switcher + full-width cards opening Master-Detail cleanly. | Seamless drill-down from every Threads mode. |

### Round 8 — Devices (`6`) Readable Cards Default & Clean Topology (`#40`)

| ID | Specification | Target / Verification |
|---|---|---|
| R08-01 | Add mobile 2-segment `.mob-dev-seg` (`[장치 목록 (N)\|토폴로지 맵]`) defaulting `state.mobDevPane = 'cards'` on `<= 820px` (desktop keeps full SVG topology). | Strict gate verifies readable `.mob-dev-card` on initial load. |
| R08-02 | Eliminate duplicate `오프라인 표시` toggle (`#btnMobHideOfflineToggle` vs `#btnTopoHideOffline`) and hide dead desktop `.collapse-bar` on mobile. | Strict gate: `offlineToggleCount <= 1`. |
| R08-03 | Compress Devices top bar to 1-line network summary pill + single full-width 44px `#btnAddDevice`; first `.mob-dev-card` **`y <= 260px`**. | Strict gate: `50 < top <= 320px`. |
| R08-04 | Redesign `.mob-dev-card`: pulsing status dot + `16px` bold name + OS + heartbeat; borderless agent chips + slots + outbox; `[상세 보기]` + `[관리 ⋯]`. | Strict gate: device card title `>= 14px`. |
| R08-05 | Open full device inspector bottom sheet on card tap (heartbeat, Tailscale/Relay path, agents, token rotate / unregister). | Full device ops without horizontal table scroll. |
| R08-06 | Render spacious `54dvh` canvas on `[토폴로지 맵]` tab with readable default zoom, single toggle bar, and `[−\|Fit\|+\|전체화면]` bar. | Usable touch topology when requested. |
| R08-07 | Provide `100dvh` topology fullscreen overlay with close bar, `MobLayerStack` `Esc` dismissal, and `Fit` recalculation. | Clean fullscreen entry/exit. |
| R08-08 | Render 1-line inline freshness legend (`● 신선 <2m · ● 지연 2~10m · ● 오프라인`) without clipping. | Compact legend clarity. |
| R08-09 | Highlight offline/stale count inside summary pill with 1-tap toggle. | Fast stale-host discovery. |
| R08-10 | Keep `#btnAddDevice` present, visible, and wired to `openAddDeviceModal()`. | Full compatibility with onboarding & mobile probes. |

### Round 9 — Inspector Sheet, Modals, Onboarding, Landscape & Tablet Polish (`#41`)

| ID | Specification | Target / Verification |
|---|---|---|
| R09-01 | Remove duplicate inner `← 이전` back button inside mobile inspector bottom sheet when header already shows `←`. | Clean single back affordance. |
| R09-02 | Improve inspector form readability (`8px` label-input gap, `16px` controls, dark `color-scheme: dark` date icon, smooth body scroll). | Zero iOS zoom; clear dark pickers. |
| R09-03 | Highlight active state in sticky bottom quick-status transition bar with `safe-area-inset-bottom`. | Thumb-reachable status updates. |
| R09-04 | Polish Connect Modal 2.0 mobile flow (compact 4-step strip, inline `✓ 복사됨` feedback, smooth `#modalForm` scrolling). | Strict gate verifies `#modalForm` flex & `.modal-body` scrollable. |
| R09-05 | Compact Get Started Onboarding top utility bar so Role Selection & 5-Step Checklist sit above the fold while preserving all 10 Advisor F5 hooks. | `onboarding_gate.sh` 6/6 PASS. |
| R09-06 | Polish In-App Manual/Doctor modal with underline 4-tab bar, left color stripes on 7 Doctor rows, and 44px copy button. | Fast mobile self-diagnosis. |
| R09-07 | Polish `#cmdBackdrop` Command Palette (instant focus, quick-jump chips, `52px` result rows, `>= 16px` input). | Fast keyboard/touch jumping. |
| R09-08 | Optimize Mobile Landscape (`844×390`): `44px` topbar + `44px` bottom nav + 2-column Portfolio/Devices card grids. | 0px overflow on `844×390` capture. |
| R09-09 | Optimize Tablet (`768×1024`): balanced 2-column grids on Portfolio, Areas, and Devices (`640px–820px`). | 0px overflow on `768×1024`. |
| R09-10 | Polish `#authOverlay` login card mobile contrast, spacing, and OSK scroll clearance. | Clean auth flow with software keyboard open. |

### Round 10 — 14-Screen Visual QA, Quad-Gate Verification & Rollout (`#42`)

| ID | Specification | Target / Verification |
|---|---|---|
| R10-01 | Pass all `--strict-v2` ergonomic assertions in [mobile_ux_v2_chrome_probe.mjs](../scripts/mobile_ux_v2_chrome_probe.mjs) with 14/14 screenshots captured. | Exit `0`, 0 console/page/network/overflow errors. |
| R10-02 | Pass [mobile_ux_v2_gate.sh](../scripts/mobile_ux_v2_gate.sh) `--strict-v2` 6/6 with SQLite DB immutability and `NEW_LEAKS=0`. | Zero DB mutation; zero leaked macOS Chrome clones. |
| R10-03 | Pass [mobile_ux_gate.sh](../scripts/mobile_ux_gate.sh) `--strict-mobile --baseline HEAD` 6/6 with zero v1 regression. | Preserves Advisor F1–F4 compatibility rules. |
| R10-04 | Pass [ui_ux_gate.sh](../scripts/ui_ux_gate.sh) `--baseline HEAD` 5/5 (desktop 1024/1280/1440 non-regression). | Desktop `#folderTabs`, topology, and inspector unchanged. |
| R10-05 | Pass [onboarding_gate.sh](../scripts/onboarding_gate.sh) `--baseline HEAD` 6/6 (all 10 onboarding hooks & Connect 2.0 flow). | Preserves Advisor F5 hooks. |
| R10-06 | Record measured v2 Before/After metrics from `--strict-v2` JSON output in this document. | Quantitative closure of every audited defect. |
| R10-07 | Conduct 14-screen human/vision visual QA (`v2-01` … `v2-14`) across Light, Dark, Landscape, and Desktop. | Zero visual clipping, contrast defects, or overlap. |
| R10-08 | Run heterogeneous cross-review and single-pass polish (`R2 PASS`) for any discovered edge defects. | Clean review closure without scope creep. |
| R10-09 | Complete final advisor checkpoint verification (`[advisor:pass]`). | Confirms architecture, accessibility, and zero-DB invariants. |
| R10-10 | Run full Rust test suite, release build, close issues `#33`–`#42`, and deploy zero-downtime update. | Production verification green. |

---

## 4. 4-Gate Isolation Architecture & Backward Compatibility

Mobile UX v2 is strictly presentation-layer-only (`web/team.html`, docs, and verification scripts). No Rust crate, SQLite schema, migration, Cargo dependency, or backend route may change.

### 4.1 `mobile_ux_v2_gate.sh` 6-Stage Pipeline

| Stage | Exit Code | Enforcement |
|---|---:|---|
| **Gate 1 — File-Scope Isolation** | `10` | Blocks any change outside `web/team.html`, `TODO.md`, `docs/mobile-ux-v2-rounds.md`, `scripts/mobile_ux_v2_gate.sh`, `scripts/mobile_ux_v2_chrome_probe.mjs`, and `.herdr/*`. |
| **Gate 2 — Frozen Backend API Contract** | `11` | Extracts all `/api/...`, `/health`, `/mcp`, `/heartbeat`, `/evidence` references from [team.html](../web/team.html) and rejects invented routes. |
| **Gate 3 — Security, PII, Syntax & Links** | `12` | Rejects external CDNs, `eval`/`new Function`, private absolute paths or personal emails, JS/Bash syntax errors, and broken relative Markdown links in this document. |
| **Gate 4 — Critical Core / Onboarding / Mobile v1 Hooks** | `13` | Verifies all 34 critical DOM IDs and JS functions (`authOverlay`, `modalBackdrop`, `mobBottomNav`, `mobFab`, `mobFabMenu`, `renderOnboardingHome`, `openAddDeviceModal`, `refreshAll`, etc.). |
| **Gate 5 — Static Ergonomics & WCAG Zoom** | `14` | Rejects `user-scalable=no` / `maximum-scale=1`; in `--strict-v2` also verifies `viewport-fit=cover`, `100dvh`, `safe-area-inset-bottom`, `rel="manifest"`, `prefers-reduced-motion`, and `MOB_MEDIA_QUERY`. |
| **Gate 6 — Ephemeral `teamd` + Chrome Ergonomics Probe + DB Immutability** | `15` | Launches an isolated seeded `teamd`, snapshots SQLite schema/row-counts/integrity before and after [mobile_ux_v2_chrome_probe.mjs](../scripts/mobile_ux_v2_chrome_probe.mjs), enforces 0 errors / 0px overflow / DB immutability, and cleans up created `code_sign_clone` entries (`NEW_LEAKS=0`). |

### 4.2 Two-Mode Execution Contract

- **Default mode** (`./scripts/mobile_ux_v2_gate.sh`): Runs all 6 gates and measures every v2 ergonomics metric without failing strict v2 assertions — guaranteed exit `0` against baseline `fa444d6` and during incremental Wave 1 development.
- **Strict v2 mode** (`./scripts/mobile_ux_v2_gate.sh --strict-v2 [--screenshots-dir <DIR>]`): Enforces every real-phone ergonomics assertion (zero double-nav, zero FAB overlap, above-the-fold Y-coordinates across all 7 tabs with `top > 50` guards, readable card/thread widths and fonts, working WBS Calendar & Threads Master-Detail transitions, Devices card default & single offline toggle, dark active channel `>= 4.5:1` contrast, `#modalForm` flex scrollability, `scrollTop` retention across `refreshAll()`, and optional 14-screen PNG capture).

### 4.3 Quad-Gate Coexistence & Compatibility Invariants

| Gate | Script | Protected Surface |
|---|---|---|
| **Mobile UX v2 Gate** | [mobile_ux_v2_gate.sh](../scripts/mobile_ux_v2_gate.sh) | Real-phone ergonomics, above-the-fold density, readability, scroll retention, modal scrollability, 14-screen QA |
| **Mobile UX v1 Gate** | [mobile_ux_gate.sh](../scripts/mobile_ux_gate.sh) | Mobile shell, bottom sheet detents, 44px touch targets, 16px anti-zoom inputs, PWA manifest, `MobLayerStack` |
| **Desktop UI/UX Gate** | [ui_ux_gate.sh](../scripts/ui_ux_gate.sh) | Desktop `1024px` / `1280px` / `1440px` layout, `#folderTabs`, right inspector, SVG topology, zero desktop regressions |
| **Onboarding Gate** | [onboarding_gate.sh](../scripts/onboarding_gate.sh) | Get Started Home, Connect Modal 2.0, Doctor/Manual modal, install flows, all 10 onboarding DOM hooks |

Mandatory cross-gate invariants (Advisor F1–F5):
1. **F1 (`#mobFabMenu`)**: Always toggle via HTML `hidden` attribute (`hidden = true/false`), never class-only visibility.
2. **F2 (`#mobFab` during modals)**: Hide `#mobFab` via `hidden` / `.is-hidden` / `display: none` / `visibility: hidden` whenever a modal is open.
3. **F3 (Contrast anchors)**: Preserve `.pf-title` / `.task-title` (or `h2`/`h3`) and `#mobMoreSheet .mob-sheet-head h3` at `>= 4.5:1` contrast in both themes.
4. **F4 (Anti-zoom inputs)**: Every visible `<input>`, `<select>`, and `<textarea>` on mobile (including sheets and conversation composer) must compute to `font-size >= 16px`.
5. **F5 (Onboarding hooks)**: Preserve `obDraftInput`, `obReadinessStrip`, `[data-ob-role]`×3, `obRoleBanner`, `[data-ob-why]`/`obWhyPanel_device`, `[data-ob-example]`×4, `obDraftChips`, `[data-ob-step]`, `[data-ob-copy-tpl]`≥4, and `.ob-est-badge`×5.
