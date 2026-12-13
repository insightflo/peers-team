# Mobile UI/UX v3 — 10 rounds, 100 items

> Scope: mobile menu simplification, more readable data area, and a shorter user flow. Wave 2 implementation (R01–R10) is complete; the After column below records the final verified probe metrics.

## MOB3-00 — Program boundary

Frozen baseline: [`b003552`](../TODO.md) (`BASELINE_SHA = b00355261fad8031d62da53c15b44b05525bfc75`). Zero DB, zero Rust, zero backend. The six-stage hard gate is [`mobile_ux_v3_gate.sh`](../scripts/mobile_ux_v3_gate.sh), with the Chrome probe [`mobile_ux_v3_chrome_probe.mjs`](../scripts/mobile_ux_v3_chrome_probe.mjs). Preserve all four existing gates: [`mobile_ux_v2_gate.sh`](../scripts/mobile_ux_v2_gate.sh), [`mobile_ux_gate.sh`](../scripts/mobile_ux_gate.sh), [`ui_ux_gate.sh`](../scripts/ui_ux_gate.sh), and [`onboarding_gate.sh`](../scripts/onboarding_gate.sh).

## Baseline and targets

Probe viewport: 390×844. Baseline frozen at `b003552`; After measured by the live `--strict-v3` Chrome probe on the final Wave 2 build (R01–R10 incl. the R10 visual-QA polish pass).

| Surface / measure | Baseline | Target | After |
|---|---:|---:|---:|
| Portfolio first project card Y | 178px | ≤172px | 166px |
| Portfolio Workspaces toggle / overflow | visible / 0px | visible / 0px | visible / 0px |
| WBS first milestone row Y | 164px | ≤158px | 154px |
| Tasks first card Y | 254px | ≤205px | 196px |
| Tasks card width (single-column focus) | 306px (second column chopped) | ≥330px | 350px |
| Inspector Read-First disclosure | false (5 raw inputs shown) | `details.mob-edit-disclosure` closed; bodyHeight ≥380px | closed by default; bodyHeight 421px |
| Areas first card Y / giant full-width CTA buttons | 222px / 5 | ≤192px / 0 | 186px / 0 |
| Inflight first PR card Y / empty 0-count stage headers | 286px / 3 | ≤205px / 0 | 204px / 0 |
| Threads list first row Y | 265px | ≤195px | 155px |
| Thread detail first message Y / header chrome | 489px (`modeSwitchVisible=true`, `metaAcc=false`) | ≤265px (+224px data space); mode switch hidden, metadata accordion closed | 250px; mode switch hidden, metadata accordion closed |
| Devices first card Y / same-row CTA / redundant “상세 보기” | 266px / false / 3 | ≤202px / true / 0 | 189px / true / 0 |
| `#mobMoreSheet` advanced settings disclosure | absent | `details.mob-more-adv` closed by default | present, closed by default |
| Action Center / Return Pill | absent / hidden | open, itemCount > 0; one-tap jump and return verified | open with 6 items; jump + one-tap return verified |

## Complete round specification

Each round is a ten-item issue-sized work package; the numbered requirements below are its acceptance checklist, grouped compactly. Issue links use the repository’s GitHub issue numbers.

### MOB3-R01 · #43 — Menu simplification and navigation diet
1. Reorganize `#mobMoreSheet` into two levels.
2. Put advanced settings in `<details class="mob-more-adv">`.
3. Keep advanced settings closed initially.
4. Lighten `#mobSidebarDrawer`.
5. Lighten `#mobProjSheet`.
6. Make `#mobFabMenu` context-first.
7. Reduce top bar to 48px.
8. Add active indicator to `#mobBottomNav`.
9. Keep navigation compact and touch-usable.
10. Meet WCAG AA.

### MOB3-R02 · #44 — Integrated Action Center and one-tap return
1. Add dedicated `#mobInboxSheet`.
2. Label it “지금 처리할 일”.
3. Aggregate five urgent item types.
4. Add `[data-act-jump]` direct navigation.
5. Make each jump one tap.
6. Add `#mobReturnPill`.
7. Label return affordance “← 방금 본 화면”.
8. Restore the previously viewed screen in one tap.
9. Connect KPI cross-tab jumps.
10. Connect inspector cross-tab jumps.

### MOB3-R03 · #45 — More conversation space in thread detail
1. Hide `[data-thmode]` on detail entry.
2. Remove duplicate `.room-head` chrome.
3. Consolidate metadata into `<details class="mob-room-meta-acc">`.
4. Keep the metadata disclosure closed by default.
5. Use a slim 48px detail bar.
6. Keep the ADR action bar 44px.
7. Prioritize message content above the fold.
8. Preserve a clear route back to the list.
9. Verify first message position against baseline.
10. Reach `firstMsgTop ≤265px` (baseline 489px).

### MOB3-R04 · #46 — Compress and Koreanize the thread list
1. Reduce the four-row toolbar to two rows.
2. Merge the empty multi-select row inline.
3. Koreanize the English kind strip.
4. Collapse filters behind “필터 ▾”.
5. Target `firstThreadTop ≤195px` (baseline 265px).
6. Use readable two-row thread cards.
7. Retain thread type filtering.
8. Keep selection controls available without a blank row.
9. Preserve the list-to-detail flow.
10. Verify the mobile list hierarchy.

### MOB3-R05 · #47 — Tasks single-column focus
1. Compress the `LIVE` strip.
2. Compress mode controls.
3. Compress filter controls.
4. Hide duplicate column headers.
5. Focus on one full-width column (≥330px).
6. Target `firstCardTop ≤205px` (baseline 254px).
7. Use three-row task cards.
8. Keep card information readable.
9. Provide an add-task CTA in empty columns.
10. Verify the mobile board flow.

### MOB3-R06 · #48 — Dense Inflight pipeline without empty stages
1. Hide zero-count `.inf-sec-head` sections on mobile.
2. Reach `emptySecHeaders=0` (baseline 3).
3. Slim the “Need You” bar.
4. Slim the telemetry bar.
5. Target `firstPrTop ≤205px` (baseline 286px).
6. Use three-line PR cards.
7. Preserve stage information for populated sections.
8. Keep PR content scannable.
9. Avoid wasted vertical space.
10. Verify the pipeline at the mobile viewport.

### MOB3-R07 · #49 — Devices and Areas: remove duplicate CTAs
1. Put `#btnAddDevice` and `#btnOpenDeviceAccess` on one row.
2. Verify `ctaSameRow=true`.
3. Remove repeated “상세 보기” device actions.
4. Reach zero redundant detail buttons (baseline 3).
5. Target Devices `firstCardTop ≤202px` (baseline 266px).
6. Remove giant full-width Areas buttons.
7. Remove empty `+0/-0` bars.
8. Reach zero giant buttons (baseline 5).
9. Target Areas `firstCardTop ≤192px` (baseline 222px).
10. Verify both views’ data density and action hierarchy.

### MOB3-R08 · #50 — Portfolio, workspaces, and WBS readability
1. Target Portfolio `firstCardTop ≤172px` (baseline 178px).
2. Keep `#pfViewSwitch` Workspaces toggle visible on mobile.
3. Keep its horizontal overflow at 0px.
4. Add KPI deep links.
5. Add card-number deep links.
6. Connect deep links to the return pill.
7. Target WBS `firstRowTop ≤158px` (baseline 164px).
8. Keep WBS rows readable.
9. Preserve useful mobile controls.
10. Verify Portfolio and WBS at 390×844.

### MOB3-R09 · #51 — Read-First inspector and cross-entity navigation
1. Put Read-First summary at the top of `#inspBody`.
2. Add cross-entity jump chips.
3. Put `#inspQuickForm` in `<details class="mob-edit-disclosure">` on mobile.
4. Keep that disclosure closed by default.
5. Keep inputs at least 16px.
6. Target inspector body height ≥380px.
7. Keep raw inputs out of the initial view.
8. Preserve quick editing behind the disclosure.
9. Preserve desktop behavior without regression.
10. Verify cross-entity navigation and return flow.

### MOB3-R10 · #52 — Final gates, visual QA, independent review, deployment
1. Run `mobile_ux_v3_gate.sh --strict-v3`.
2. Pass all existing four gates without regressions.
3. Complete visual QA across 12 screens.
4. Record 12-screen Before/After evidence.
5. Complete independent cross-model verification.
6. Pass advisor gate 3.
7. Close all ten issues (#43–#52).
8. Complete A1 deployment readiness checks.
9. Deploy three binaries without downtime.
10. Record final results and evidence for release.

## Verification record — Wave 2 / Phase 5 (MOB3-R10 final)

Final verification on branch `mob3/polish` after the R10 visual-QA polish pass (single red Inflight banner CTA, Korean Read-First heading “핵심 요약”, balanced odd-cell Read-First/More grids, single thread-detail chevron, `switchTab()` inbox-sheet cleanup, final metrics recorded):

- [x] Six-stage v3 gate passes: `./scripts/mobile_ux_v3_gate.sh --strict-v3 --screenshots-dir <mob3-after>` — **6/6 gates PASS**, **24/24 strict assertions**, 0 console/page/request errors, 0px horizontal overflow across 390/360/430/844/1440, `NEW_LEAKS=0`, DB snapshot untouched (baseline `b003552`).
- [x] All four existing gates pass with zero regressions: `mobile_ux_v2_gate.sh --baseline HEAD --strict-v2` **6/6**, `mobile_ux_gate.sh --baseline HEAD --strict-mobile` **6/6**, `ui_ux_gate.sh --baseline HEAD` **5/5**, `onboarding_gate.sh --baseline HEAD` **6/6**.
- [x] All 12 Chrome-probe screens captured and visually QA'd (`v3-01` … `v3-12`: portfolio light + workspaces, WBS, tasks, Read-First inspector, areas, inflight, threads list + detail, devices, more sheet, action center).
- [x] Baseline table After column populated from the probe metrics above (every target met).
- [x] Database snapshot unchanged; `NEW_LEAKS=0`.
- [ ] Independent review and advisor gate evidence recorded.
- [ ] Issues #43–#52 closed; three-binary A1 deployment verified.

Related program context: [v2 rounds](./mobile-ux-v2-rounds.md) · [TODO](../TODO.md).
