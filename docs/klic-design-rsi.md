# KLIC Design System Visual Refinement — RSI Spec & Log (`KLIC-RSI`)

> Reference extracted from live `https://design.klic.co.kr/` (`#tokens`, `#components`, `#blocks`) via `extract-taste` (`measure.mjs` + stylesheets) and audited with `improve-ui` + `baseline-ui` + `re0-loop` (`sip`).

## 1. Extracted KLIC Taste (`extract-taste` Measured Values)

- **Feels**: Calm, airy Korean-enterprise engineering system; porcelain light ground (`#fbfcfe`) & deep midnight-navy dark ground (`#101722`), crisp `1px` cool hairlines, single Cobalt Blue action anchor (`#245fc2` / `#91b6ff`), hairline-divided blocks, disciplined `150ms` micro-transitions, zero gradients or glow slop.
- **Rules**:
  1. Light ground `#fbfcfe`, panel `#ffffff`, soft `#f5f7fb`, selected `#eaf0fb`, hairline `#dfe5ee`, control border `#7e8fa7`/`#c7d3e3`, ink `#132c46` / `#52657b`, primary accent `#245fc2` (`on-accent: #ffffff`, contrast 6.27:1).
  2. Dark ground `#101722`, panel `#172132`, soft `#1d2b40`, selected `#20365c`, hairline `#31425c`, control border `#475c7a`, ink `#e8eef8` / `#a8b6cc`, primary accent `#91b6ff` (`on-accent: #132c46`, contrast 7.3:1).
  3. Semantic status: Light warning `#835600` on `#fef7e6`, danger `#b13c43` on `#fdf0f1`, success `#0d6e52` on `#eaf7f2`; Dark warning `#f1cc87`, danger `#ffa4aa`, success `#6ee7b7` on 13–14% tinted surfaces (all ≥ 4.5:1 WCAG AA).
  4. Geometry: Desktop control height `32px` (`2rem`, mobile `≥44px` preserved), card radius `8px` (`0.5rem`), control radius `6px`, shell panel/modal radius `12px`, `1px` crisp hairlines, soft shadow `0 8px 36px rgba(19,44,70,.04)` (light) / `0 8px 36px rgba(0,0,0,.22)` (dark).
  5. Typography: `"Inter","Pretendard Variable","Pretendard","Noto Sans KR",-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif`, body tracking `-0.02em`, headings `line-height: 1.35` + `text-wrap: balance`, body `text-wrap: pretty`, all counts/KPIs/badges `font-variant-numeric: tabular-nums`.
  6. Motion (`baseline-ui` + KLIC `motion.css`): zero `transition: all`; use explicit `color, border-color, background-color 0.15s ease` or `transform, opacity 0.15s ease-out` (`≤200ms`), plus `@media (prefers-reduced-motion: reduce)`.
- **Avoid**: harsh pure-black or glaring inverted-white selection blocks in dark mode, decorative `linear-gradient` on tabs/cards, `transition: all`, double-bordered nested boxes ("card soup"), multicolor competing accents.

## 2. `improve-ui` Surface Audit (Current `peers-team` vs KLIC Contract)

- **Audited surface**: `web/team.html` (single-file desktop + mobile control tower, Light & Dark themes)
- **Design sources**: KLIC `#tokens` / `#components` / `#blocks` live measurements (`/tmp/klic-taste/`), `baseline-ui` rules, existing 6-gate WCAG AA & mobile-height contracts.
- **Verified Findings to Address in Lap 1**:
  1. **Inverted-white selection noise & flat-black primary CTA** (`web/team.html:33-35,161,1659-1661,1697-1703`): Dark mode paints active sidebar/rail/tabs/pills/primary CTAs with glaring `#e5edf6` blocks while light mode uses heavy `#151c26`. **Fix**: Adopt KLIC Cobalt primary (`#245fc2`/`#fff` light, `#91b6ff`/`#132c46` dark) for primary CTAs and KLIC Selected tint (`#eaf0fb`/`#245fc2` light, `#20365c`/`#91b6ff` + crisp hairline border dark) for active nav, tree, filter, channel, and segmented items (WCAG AA ≥ 5.5:1 verified).
  2. **Legacy gradient folder tabs & `transition: all` slop** (`web/team.html:155,224,284,341-381,409,1031,1079`): Folder tabs use green-tinted `linear-gradient` + inset shadows + curved ears; buttons/rails/tabs use `transition: all`. **Fix**: Refactor `.folder-tabs`/`.folder-tab` to KLIC's clean underline tab strip (`2px solid var(--klic-accent)` active underline, tabular count pills, flat solid surfaces, hidden legacy `.ft-ear` curves) and replace `transition: all` with explicit `0.15s ease` property transitions + global `prefers-reduced-motion`.
  3. **Card-soup KPIs & nested borders** (`web/team.html:462-486,1077-1088,1642-1687`): 4 KPI cards render as 4 noisy detached boxes with a full-perimeter cyan border on active; project cards & inspector show heavy nested borders; radii (`16px`/`12px`/`9px`) and control heights (`30px`) drift from KLIC's `12px`/`8px`/`6px` + `32px` discipline. **Fix**: Adopt KLIC Joined Hairline Strip for `.kpi-grid-4` (`1px` internal hairlines, `8px` outer radius, subtle `2px` top accent bar on active), KLIC `8px` cards / `6px` controls / `32px` desktop control height, and hairline-divided inner stat rows.

## 3. RSI Lap Log (`re0-loop`)

- **Lap 0 (Baseline & Extraction)**: Captured KLIC `#tokens`, `#components`, `#blocks` (Desktop + Phone + 8 CSS sheets + `digest.md`) and current `peers-team` screenshots (`uxi-after/` @ `6c4073f`). Locked 4-tier token & component mapping above.
- **Lap 1 (Implementation `21ff53c`)**: 6/6 Chrome gates PASS (WCAG AA 12.24–14.33:1, 0 errors/overflow/tiny-fonts), 11 screenshots captured.
- **Lap 1 `re0-memo` & Visual QA**: Inspected 7 real PNGs and discovered 6 visual defects: (1) folder-tab seam/specificity plus non-flush view subtitle, (2) glaring inverted-white active filter/stage/kanban pills, (3) oversized/overlapping Threads TL;DR card, (4) translucent sticky PR action bar with weak bottom breathing room, (5) leftover legacy dark hex surfaces in dark theme, (6) double-bordered nested `.mini-4`/`.mini-2` stat grids.
- **Lap 2 (Refinement)**: Applied all 6 fixes cleanly: tabs specificity, unified KLIC selected filter pills, compact TL;DR strip, solid sticky PR actions, zero legacy dark hexes, and hairline-divided `.mini-4`/`.mini-2` grids.
- **Lap 2b (Gate & Advisor Polish)**: Restored mobile `.thr-tldr-card` vertical budget (`firstMsgTop <= 265px`), wrapped `.thr-tldr-actions` to eliminate right-edge clip, unified mobile `.room-ch-list .ch-btn.active` & `.ch-cnt` to KLIC Selected Blue (fixing Light mobile 1.00:1 contrast to 6.02:1 and Dark 7.95:1), and raised `.tree-item.active .t-cnt` / `.pf-pill.active .cnt` to `opacity:1` (≥5.26:1 WCAG AA).
