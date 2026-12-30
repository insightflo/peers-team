#!/usr/bin/env node
/**
 * Mobile UX v3 Headless Chrome Probe (MOB3-00 / MOB3-R10)
 *
 * Verifies:
 *  - v0.2.8 5-tab top bar (홈, 목표·일정, 할일, 결정, 팀), no #iconRail/#opsToolsMenu/[data-mob-more-tab]
 *  - 2-view Decisions (확인할 일 / 대화), no legacy 4-lane/quadrant/table modes
 *  - Inspector-opened "영역 모두 보기" and "PR 모두 보기"
 *  - Mobile drawer simplification & #mobInboxSheet unified action center
 *  - User flow (Action Center jump -> #mobReturnPill visible -> 1-tap return to previous tab)
 *  - Data-area expansion (strict above-the-fold first data element Y across all views + thread detail)
 *  - Zero empty stage headers on mobile Inflight, 1-row Devices CTA bar, no redundant Areas CTA button
 *  - Read-First Mobile Inspector (.mob-edit-disclosure closed by default + cross-entity links)
 *  - Zero console/page/request errors, 0px horizontal overflow across 390/360/430/844/1440, NEW_LEAKS=0
 *
 * Usage:
 *   node scripts/mobile_ux_v3_chrome_probe.mjs <BASE_URL> [--strict-v3] [--screenshots-dir <DIR>]
 */

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';

const args = process.argv.slice(2);
const baseUrl = args.find((a) => !a.startsWith('--'));
const strictV3 = args.includes('--strict-v3');
const shotIdx = args.indexOf('--screenshots-dir');
const shotsDir = shotIdx >= 0 ? args[shotIdx + 1] : '';

if (!baseUrl) {
  console.error('Usage: node scripts/mobile_ux_v3_chrome_probe.mjs <BASE_URL> [--strict-v3] [--screenshots-dir <DIR>]');
  process.exit(2);
}

const CHROME_CANDIDATES = [
  process.env.CHROME_BIN,
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/usr/bin/google-chrome',
  '/usr/bin/chromium',
  '/usr/bin/chromium-browser',
].filter(Boolean);

const CHROME = CHROME_CANDIDATES.find((p) => fs.existsSync(p));
if (!CHROME) {
  console.error('Chrome/Chromium binary not found');
  process.exit(15);
}

if (shotsDir) fs.mkdirSync(shotsDir, { recursive: true });

function listCloneDirs() {
  const roots = [os.tmpdir(), '/private/var/folders'];
  const found = new Set();
  const walk = (dir, depth) => {
    if (depth > 3) return;
    let ents;
    try { ents = fs.readdirSync(dir, { withFileTypes: true }); } catch { return; }
    for (const e of ents) {
      if (!e.isDirectory()) continue;
      const full = path.join(dir, e.name);
      if (e.name.startsWith('com.google.Chrome.code_sign_clone')) {
        found.add(full);
      } else if (depth < 3 && (dir === '/private/var/folders' || e.name.length <= 2 || e.name === 'T')) {
        walk(full, depth + 1);
      }
    }
  };
  for (const r of roots) walk(r, 0);
  return found;
}

function freePort() {
  return new Promise((res, rej) => {
    const s = net.createServer();
    s.listen(0, '127.0.0.1', () => {
      const p = s.address().port;
      s.close(() => res(p));
    });
    s.on('error', rej);
  });
}

class CDP {
  constructor(wsUrl) {
    this.wsUrl = wsUrl;
    this.id = 0;
    this.pending = new Map();
    this.consoleErrors = [];
    this.pageErrors = [];
    this.failedRequests = [];
  }
  async connect() {
    this.ws = new WebSocket(this.wsUrl);
    await new Promise((res, rej) => {
      this.ws.onopen = res;
      this.ws.onerror = rej;
    });
    this.ws.onclose = () => {
      for (const { res } of this.pending.values()) res({});
      this.pending.clear();
    };
    this.ws.onmessage = (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id && this.pending.has(msg.id)) {
        const { res, rej } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) rej(new Error(msg.error.message));
        else res(msg.result);
      } else if (msg.method === 'Runtime.exceptionThrown') {
        this.pageErrors.push(msg.params?.exceptionDetails?.text || 'exception');
      } else if (msg.method === 'Runtime.consoleAPICalled' && msg.params?.type === 'error') {
        this.consoleErrors.push((msg.params.args || []).map((a) => a.value || a.description).join(' '));
      } else if (msg.method === 'Network.responseReceived') {
        const st = msg.params?.response?.status || 0;
        const u = msg.params?.response?.url || '';
        if (st >= 400 && !u.includes('favicon')) this.failedRequests.push(`${st} ${u}`);
      }
    };
  }
  send(method, params = {}) {
    const id = ++this.id;
    return new Promise((res, rej) => {
      this.pending.set(id, { res, rej });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
  async eval(expr) {
    const r = await this.send('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(`JS eval error: ${JSON.stringify(r.exceptionDetails)}`);
    return r.result?.value;
  }
  async setViewport(width, height, mobile = true) {
    await this.send('Emulation.setDeviceMetricsOverride', {
      width, height, deviceScaleFactor: mobile ? 2 : 1, mobile,
    });
    await new Promise((r) => setTimeout(r, 220));
  }
  async shot(name) {
    if (!shotsDir) return;
    const { data } = await this.send('Page.captureScreenshot', { format: 'png' });
    fs.writeFileSync(path.join(shotsDir, name), Buffer.from(data, 'base64'));
  }
  async closeBrowser() {
    try {
      await Promise.race([
        this.send('Browser.close'),
        new Promise((r) => setTimeout(r, 400)),
      ]);
    } catch {}
    try { this.ws.close(); } catch {}
  }
}

const clonesBefore = listCloneDirs();
const tmpProf = fs.mkdtempSync(path.join(os.tmpdir(), 'peers-mob3-prof-'));
const cdpPort = await freePort();
const chrome = spawn(CHROME, [
  '--headless=new', '--no-sandbox', '--disable-gpu', '--disable-dev-shm-usage',
  '--disable-extensions', `--remote-debugging-port=${cdpPort}`, `--user-data-dir=${tmpProf}`,
  'about:blank',
], { stdio: 'ignore' });

const assertions = [];
const assertionFailures = [];
const overflowIssues = [];
const shotsSaved = [];

function assert(cond, msg) {
  if (cond) assertions.push(msg);
  else assertionFailures.push(msg);
}

let cdp = null;
try {
  let wsUrl = null;
  for (let i = 0; i < 60; i++) {
    try {
      const tabs = await (await fetch(`http://127.0.0.1:${cdpPort}/json`)).json();
      const page = tabs.find((t) => t.type === 'page');
      if (page?.webSocketDebuggerUrl) { wsUrl = page.webSocketDebuggerUrl; break; }
    } catch {}
    await new Promise((r) => setTimeout(r, 100));
  }
  if (!wsUrl) throw new Error('Chrome CDP endpoint not ready');

  cdp = new CDP(wsUrl);
  await cdp.connect();
  await cdp.send('Page.enable');
  await cdp.send('Runtime.enable');
  await cdp.send('Network.enable');

  const checkOverflow = async (label) => {
    const ov = await cdp.eval(`(() => ({
      scrollW: document.documentElement.scrollWidth,
      innerW: window.innerWidth,
      diff: document.documentElement.scrollWidth - window.innerWidth,
    }))()`);
    if (ov.diff > 2) overflowIssues.push({ label, ...ov });
    return ov;
  };

  const setTheme = async (theme) => {
    await cdp.eval(`(() => {
      const cur = document.documentElement.getAttribute('data-theme') || 'light';
      if (cur !== ${JSON.stringify(theme)}) document.getElementById('btnThemeToggle')?.click();
    })()`);
    await new Promise((r) => setTimeout(r, 160));
  };

  const openInspectorAllView = async (listKind, labelText) => {
    await cdp.eval(`(() => {
      const home = document.querySelector('#mobBottomNav [data-mob-tab="portfolio"]')
        || document.querySelector('.folder-tab[data-tab="portfolio"]')
        || document.querySelector('[data-tab="portfolio"]');
      if (home) home.click();
    })()`);
    await new Promise((r) => setTimeout(r, 260));
    const opened = await cdp.eval(`(async () => {
      const card = document.querySelector('#mainView .pf-card .pf-title')
        || document.querySelector('#mainView .pf-card')
        || document.querySelector('#mainView [data-project-id]');
      if (!card) return false;
      card.click();
      await new Promise((r) => setTimeout(r, 280));
      const btn = document.querySelector('#rightInspector button[data-list="${listKind}"]')
        || [...document.querySelectorAll('#rightInspector button, button')].find((b) => (b.textContent || '').includes(${JSON.stringify(labelText)}));
      if (!btn) return false;
      btn.click();
      await new Promise((r) => setTimeout(r, 150));
      const insp = document.getElementById('rightInspector');
      if (insp && insp.classList.contains('mob-open')) {
        document.getElementById('btnMobCloseInsp')?.click();
      }
      return true;
    })()`);
    await new Promise((r) => setTimeout(r, 360));
    return Boolean(opened);
  };

  const switchTab = async (tab) => {
    if (tab === 'areas') return openInspectorAllView('area', '영역 모두 보기');
    if (tab === 'inflight') return openInspectorAllView('pr', 'PR 모두 보기');
    const ok = await cdp.eval(`(() => {
      const el = document.querySelector('#mobBottomNav [data-mob-tab="${tab}"]')
        || document.querySelector('.folder-tab[data-tab="${tab}"]')
        || document.querySelector('[data-tab="${tab}"]');
      if (!el) return false;
      el.click();
      return true;
    })()`);
    await new Promise((r) => setTimeout(r, 380));
    return Boolean(ok);
  };

  // 1. Desktop 1440x900 baseline regression check
  await cdp.setViewport(1440, 900, false);
  await cdp.send('Page.navigate', { url: baseUrl });
  await new Promise((r) => setTimeout(r, 1200));
  const desk = await cdp.eval(`(() => {
    const tabs = [...document.querySelectorAll('#folderTabs .folder-tab')].map((el) => {
      const clone = el.cloneNode(true);
      clone.querySelectorAll('.ft-badge, .ft-num, .sr-only').forEach((n) => n.remove());
      return (clone.textContent || '').replace(/\\s+/g, ' ').trim();
    });
    return {
      tabsVisible: getComputedStyle(document.getElementById('folderTabs')).display !== 'none',
      tabs,
      hasIconRail: Boolean(document.getElementById('iconRail')),
      hasOpsToolsMenu: Boolean(document.getElementById('opsToolsMenu')),
      hasMobMoreTab: document.querySelectorAll('[data-mob-more-tab]').length > 0,
      navHidden: getComputedStyle(document.getElementById('mobBottomNav')).display === 'none',
    };
  })()`);
  assert(
    desk.tabsVisible && desk.navHidden &&
    JSON.stringify(desk.tabs) === JSON.stringify(['홈', '목표·일정', '할일', '결정', '팀']) &&
    !desk.hasIconRail && !desk.hasOpsToolsMenu && !desk.hasMobMoreTab,
    `Desktop 1440x900 keeps 5-tab folderTabs without legacy rail/menu and hides mobile nav (${JSON.stringify(desk)})`
  );
  await checkOverflow('desktop-1440');

  // 2. Mobile 390x844 Light & Dark Audit
  await cdp.setViewport(390, 844, true);
  await new Promise((r) => setTimeout(r, 350));

  // Portfolio (Light)
  await setTheme('light');
  await switchTab('portfolio');
  await checkOverflow('390-light-portfolio');
  const pf = await cdp.eval(`(() => {
    const isVis = (el) => { if (!el) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.display !== 'none' && s.visibility !== 'hidden' && r.width > 0 && r.height > 0; };
    const card = [...document.querySelectorAll('#mainView .pf-card')].find(isVis);
    const wsBtn = document.querySelector('#pfViewSwitch [data-pf-view="workspaces"]');
    return {
      firstCardTop: card ? Math.round(card.getBoundingClientRect().top) : 9999,
      wsBtnVisible: isVis(wsBtn),
    };
  })()`);
  await cdp.shot('v3-01-390-light-portfolio.png');
  if (shotsDir) shotsSaved.push('v3-01-390-light-portfolio.png');

  // Switch Portfolio to Workspaces view on mobile and verify 0px overflow
  let pfWs = { ok: false, hDiff: 0 };
  if (pf.wsBtnVisible) {
    await cdp.eval(`document.querySelector('#pfViewSwitch [data-pf-view="workspaces"]')?.click()`);
    await new Promise((r) => setTimeout(r, 250));
    const ov = await checkOverflow('390-light-portfolio-workspaces');
    pfWs = await cdp.eval(`(() => ({ ok: Boolean(document.querySelector('#mainView .ws-matrix')), hDiff: document.documentElement.scrollWidth - window.innerWidth }))()`);
    await cdp.shot('v3-02-390-light-workspaces.png');
    if (shotsDir) shotsSaved.push('v3-02-390-light-workspaces.png');
    await cdp.eval(`document.querySelector('#pfViewSwitch [data-pf-view="grid"]')?.click()`);
    await new Promise((r) => setTimeout(r, 200));
  }

  // Dark mode for remaining tabs
  await setTheme('dark');

  // WBS
  await switchTab('wbs');
  await checkOverflow('390-dark-wbs');
  const wbs = await cdp.eval(`(() => {
    const isVis = (el) => { if (!el) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.display !== 'none' && s.visibility !== 'hidden' && r.width > 0 && r.height > 0; };
    const row = [...document.querySelectorAll('#mainView .wbs-ms-hdr, #mainView .wbs-row, #mainView .mob-wbs-ms')].find(isVis);
    return { firstRowTop: row ? Math.round(row.getBoundingClientRect().top) : 9999 };
  })()`);
  await cdp.shot('v3-03-390-dark-wbs.png');
  if (shotsDir) shotsSaved.push('v3-03-390-dark-wbs.png');

  // Tasks
  await switchTab('tasks');
  await checkOverflow('390-dark-tasks');
  const tasks = await cdp.eval(`(() => {
    const isVis = (el) => { if (!el) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.display !== 'none' && s.visibility !== 'hidden' && r.width > 0 && r.height > 0; };
    const card = [...document.querySelectorAll('#mainView .task-card')].find(isVis);
    const r = card ? card.getBoundingClientRect() : null;
    return {
      firstCardTop: r ? Math.round(r.top) : 9999,
      cardWidth: r ? Math.round(r.width) : 0,
    };
  })()`);
  await cdp.shot('v3-04-390-dark-tasks.png');
  if (shotsDir) shotsSaved.push('v3-04-390-dark-tasks.png');

  // Read-First Inspector Sheet check (click first task card)
  await cdp.eval(`(() => {
    const isVis = (el) => { if (!el) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.display !== 'none' && s.visibility !== 'hidden' && r.width > 0 && r.height > 0; };
    const card = [...document.querySelectorAll('#mainView .task-card')].find(isVis);
    if (card) card.click();
  })()`);
  await new Promise((r) => setTimeout(r, 380));
  const insp = await cdp.eval(`(() => {
    const el = document.getElementById('rightInspector');
    const body = document.getElementById('inspBody');
    const disc = body ? body.querySelector('details.mob-edit-disclosure') : null;
    return {
      open: Boolean(el && el.classList.contains('mob-open')),
      bodyHeight: body ? Math.round(body.getBoundingClientRect().height) : 0,
      hasEditDisclosure: Boolean(disc),
      editClosedByDefault: Boolean(disc && !disc.open),
    };
  })()`);
  await cdp.shot('v3-05-390-dark-inspector.png');
  if (shotsDir) shotsSaved.push('v3-05-390-dark-inspector.png');
  await cdp.eval(`document.getElementById('btnMobCloseInsp')?.click()`);
  await new Promise((r) => setTimeout(r, 220));

  // Areas all-view (opened via Home -> project card -> inspector "영역 모두 보기")
  const areasOpened = await switchTab('areas');
  await checkOverflow('390-dark-areas');
  const areas = await cdp.eval(`(() => {
    const isVis = (el) => { if (!el) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.display !== 'none' && s.visibility !== 'hidden' && r.width > 0 && r.height > 0; };
    const card = [...document.querySelectorAll('#mainView .area-card')].find(isVis);
    const bigCta = [...document.querySelectorAll('#mainView .area-card button')].filter((b) => isVis(b) && b.getBoundingClientRect().width > 240).length;
    return {
      openedViaInspector: ${JSON.stringify(areasOpened)},
      firstCardTop: card ? Math.round(card.getBoundingClientRect().top) : 9999,
      bigFullWidthCtaCount: bigCta,
    };
  })()`);
  await cdp.shot('v3-06-390-dark-areas.png');
  if (shotsDir) shotsSaved.push('v3-06-390-dark-areas.png');

  // PR all-view (opened via Home -> project card -> inspector "PR 모두 보기")
  const inflightOpened = await switchTab('inflight');
  await checkOverflow('390-dark-inflight');
  const inflight = await cdp.eval(`(() => {
    const isVis = (el) => { if (!el) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.display !== 'none' && s.visibility !== 'hidden' && r.width > 0 && r.height > 0; };
    const card = [...document.querySelectorAll('#mainView .inf-item')].find(isVis);
    const emptySecHeaders = [...document.querySelectorAll('#mainView .inf-sec-head')].filter((hdr) => {
      if (!isVis(hdr)) return false;
      const cntEl = hdr.querySelector('.badge');
      return cntEl && cntEl.textContent.trim() === '0';
    }).length;
    return {
      openedViaInspector: ${JSON.stringify(inflightOpened)},
      firstPrTop: card ? Math.round(card.getBoundingClientRect().top) : 9999,
      emptySecHeaders,
    };
  })()`);
  await cdp.shot('v3-07-390-dark-inflight.png');
  if (shotsDir) shotsSaved.push('v3-07-390-dark-inflight.png');

  // Decisions (Light): verify 2-view mode switch (확인할 일 / 대화), then inspect room list
  await setTheme('light');
  await switchTab('threads');
  const decisionModes = await cdp.eval(`(() => {
    const btns = [...document.querySelectorAll('#threadModeSwitch button[data-thmode]')];
    return {
      modes: btns.map((b) => b.dataset.thmode || ''),
      labels: btns.map((b) => {
        const clone = b.cloneNode(true);
        clone.querySelectorAll('.mob-seg-cnt, .badge, .sr-only').forEach((n) => n.remove());
        return (clone.textContent || '').replace(/\\s+/g, ' ').trim();
      }),
      legacyCount: document.querySelectorAll('[data-thmode="lanes"], [data-thmode="quadrant"], [data-thmode="table"]').length,
    };
  })()`);
  await cdp.eval(`document.querySelector('#threadModeSwitch [data-thmode="inbox"]')?.click()`);
  await new Promise((r) => setTimeout(r, 200));
  await checkOverflow('390-light-decisions-inbox');
  await cdp.eval(`document.querySelector('#threadModeSwitch [data-thmode="room"]')?.click()`);
  await new Promise((r) => setTimeout(r, 260));
  await checkOverflow('390-light-threads-list');
  const threadsList = await cdp.eval(`(() => {
    const isVis = (el) => { if (!el) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.display !== 'none' && s.visibility !== 'hidden' && r.width > 0 && r.height > 0; };
    const item = [...document.querySelectorAll('#mainView .room-sub-row .ch-btn, #mainView .ch-btn[data-room-thread]')].find(isVis);
    return {
      firstThreadTop: item ? Math.round(item.getBoundingClientRect().top) : 9999,
    };
  })()`);
  await cdp.shot('v3-08-390-light-threads-list.png');
  if (shotsDir) shotsSaved.push('v3-08-390-light-threads-list.png');

  // Threads Detail
  await cdp.eval(`(() => {
    const isVis = (el) => { if (!el) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.display !== 'none' && s.visibility !== 'hidden' && r.width > 0 && r.height > 0; };
    const item = [...document.querySelectorAll('#mainView .ch-btn[data-room-thread]')].find(isVis);
    if (item) item.click();
  })()`);
  await new Promise((r) => setTimeout(r, 450));
  await checkOverflow('390-light-thread-detail');
  const threadDetail = await cdp.eval(`(() => {
    const isVis = (el) => { if (!el) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.display !== 'none' && s.visibility !== 'hidden' && r.width > 0 && r.height > 0; };
    const firstMsg = [...document.querySelectorAll('#roomStream .msg-row')].find(isVis);
    const modeSwitch = [...document.querySelectorAll('#mainView [data-thmode]')].some(isVis);
    const metaAcc = document.querySelector('#mainView details.mob-room-meta-acc');
    return {
      firstMsgTop: firstMsg ? Math.round(firstMsg.getBoundingClientRect().top) : 9999,
      modeSwitchVisibleInDetail: modeSwitch,
      hasMetaAcc: Boolean(metaAcc),
      metaAccClosed: Boolean(metaAcc && !metaAcc.open),
    };
  })()`);
  await cdp.shot('v3-09-390-light-thread-detail.png');
  if (shotsDir) shotsSaved.push('v3-09-390-light-thread-detail.png');

  // Devices (Dark)
  await setTheme('dark');
  await switchTab('devices');
  await checkOverflow('390-dark-devices');
  const devices = await cdp.eval(`(() => {
    const isVis = (el) => { if (!el) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.display !== 'none' && s.visibility !== 'hidden' && r.width > 0 && r.height > 0; };
    const card = [...document.querySelectorAll('#mainView .mob-dev-card')].find(isVis);
    const addBtn = document.getElementById('btnAddDevice');
    const qrBtn = document.getElementById('btnOpenDeviceAccess') || [...document.querySelectorAll('#mainView button')].find((b) => isVis(b) && /QR/.test(b.textContent));
    const addR = addBtn && isVis(addBtn) ? addBtn.getBoundingClientRect() : null;
    const qrR = qrBtn && isVis(qrBtn) ? qrBtn.getBoundingClientRect() : null;
    const sameRow = Boolean(addR && qrR && Math.abs(addR.top - qrR.top) <= 6);
    const detailBtnInsideCards = [...document.querySelectorAll('#mainView .mob-dev-card button')].filter((b) => isVis(b) && b.textContent.includes('상세 보기')).length;
    return {
      firstCardTop: card ? Math.round(card.getBoundingClientRect().top) : 9999,
      ctaSameRow: sameRow,
      redundantDetailBtnCount: detailBtnInsideCards,
    };
  })()`);
  await cdp.shot('v3-10-390-dark-devices.png');
  if (shotsDir) shotsSaved.push('v3-10-390-dark-devices.png');

  // Menu Simplification: Mobile Drawer (#btnMobDrawer -> #mobSidebarDrawer) & no legacy [data-mob-more-tab]
  await cdp.eval(`document.getElementById('btnMobDrawer')?.click()`);
  await new Promise((r) => setTimeout(r, 280));
  const moreSheet = await cdp.eval(`(() => {
    const dr = document.getElementById('mobSidebarDrawer');
    const sh = document.getElementById('mobMoreSheet');
    const adv = sh ? sh.querySelector('details.mob-more-adv') : null;
    return {
      drawerOpen: Boolean(dr && dr.classList.contains('open')),
      legacyMobMoreTabCount: document.querySelectorAll('[data-mob-more-tab]').length,
      hasAdvDetails: Boolean(adv),
      advClosedByDefault: !adv || !adv.open,
    };
  })()`);
  await cdp.shot('v3-11-390-dark-drawer.png');
  if (shotsDir) shotsSaved.push('v3-11-390-dark-drawer.png');
  await cdp.eval(`document.getElementById('btnMobDrawerClose')?.click()`);
  await new Promise((r) => setTimeout(r, 220));

  // Action Center Flow + Return Pill
  await switchTab('portfolio');
  await cdp.eval(`document.getElementById('btnMobAlert')?.click()`);
  await new Promise((r) => setTimeout(r, 320));
  const actionCenter = await cdp.eval(`(() => {
    const sh = document.getElementById('mobInboxSheet');
    const items = sh ? sh.querySelectorAll('[data-act-jump], .mob-act-item') : [];
    return {
      present: Boolean(sh),
      open: Boolean(sh && sh.classList.contains('open')),
      itemCount: items.length,
    };
  })()`);
  await cdp.shot('v3-12-390-dark-action-center.png');
  if (shotsDir) shotsSaved.push('v3-12-390-dark-action-center.png');

  let returnFlow = { jumpedTab: '', returnPillVisible: false, returnedToPortfolio: false };
  if (actionCenter.open && actionCenter.itemCount > 0) {
    await cdp.eval(`document.querySelector('#mobInboxSheet [data-act-jump], #mobInboxSheet .mob-act-item')?.click()`);
    await new Promise((r) => setTimeout(r, 420));
    returnFlow = await cdp.eval(`(() => {
      const pill = document.getElementById('mobReturnPill');
      const isVis = (el) => { if (!el || el.hidden) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.display !== 'none' && r.width > 0 && r.height > 0; };
      const actBtn = document.querySelector('#mobBottomNav .mob-nav-btn[aria-current="page"]');
      return {
        jumpedTab: actBtn ? (actBtn.dataset.mobTab || '') : 'other',
        returnPillVisible: isVis(pill),
        returnedToPortfolio: false,
      };
    })()`);
    if (returnFlow.returnPillVisible) {
      await cdp.eval(`document.getElementById('mobReturnPill')?.click()`);
      await new Promise((r) => setTimeout(r, 380));
      returnFlow.returnedToPortfolio = await cdp.eval(`Boolean(document.querySelector('#mobBottomNav [data-mob-tab="portfolio"][aria-current="page"]'))`);
    }
  } else {
    await cdp.eval(`document.querySelector('[data-close-sheet="mobInboxSheet"]')?.click() || document.getElementById('btnMobCloseInsp')?.click()`);
  }

  // Extra viewports overflow check (360x800, 430x932, 844x390)
  for (const [w, h, lbl] of [[360, 800, '360x800'], [430, 932, '430x932'], [844, 390, '844x390']]) {
    await cdp.setViewport(w, h, true);
    await switchTab('tasks');
    await checkOverflow(`${lbl}-tasks`);
    await switchTab('inflight');
    await checkOverflow(`${lbl}-inflight`);
  }

  assert(cdp.consoleErrors.length === 0, `0 console errors (got ${cdp.consoleErrors.length})`);
  assert(cdp.pageErrors.length === 0, `0 page errors (got ${cdp.pageErrors.length})`);
  assert(cdp.failedRequests.length === 0, `0 failed requests (got ${cdp.failedRequests.length})`);
  assert(overflowIssues.length === 0, `0px horizontal overflow across all viewports (issues=${overflowIssues.length})`);

  if (strictV3) {
    assert(pf.firstCardTop > 40 && pf.firstCardTop <= 172, `Portfolio first card <=172px (got ${pf.firstCardTop}px)`);
    assert(pf.wsBtnVisible && pfWs.ok && pfWs.hDiff <= 2, `Portfolio mobile workspaces toggle visible & 0px overflow (${JSON.stringify(pfWs)})`);
    assert(wbs.firstRowTop > 40 && wbs.firstRowTop <= 158, `WBS first milestone row <=158px (got ${wbs.firstRowTop}px)`);
    assert(tasks.firstCardTop > 40 && tasks.firstCardTop <= 205, `Tasks first card <=205px (got ${tasks.firstCardTop}px, baseline 254px)`);
    assert(tasks.cardWidth >= 330, `Tasks single-column mobile focus width >=330px (got ${tasks.cardWidth}px)`);
    assert(insp.open && insp.hasEditDisclosure && insp.editClosedByDefault && insp.bodyHeight >= 360, `Inspector read-first disclosure closed by default (${JSON.stringify(insp)})`);
    assert(areas.openedViaInspector, 'Areas all-view ("영역 모두 보기") opens via inspector');
    assert(areas.firstCardTop > 40 && areas.firstCardTop <= 192, `Areas first card <=192px (got ${areas.firstCardTop}px, baseline 222px)`);
    assert(areas.bigFullWidthCtaCount === 0, `Areas cards have 0 redundant giant full-width CTA buttons (got ${areas.bigFullWidthCtaCount})`);
    assert(inflight.openedViaInspector, 'PR all-view ("PR 모두 보기") opens via inspector');
    assert(inflight.firstPrTop > 40 && inflight.firstPrTop <= 205, `Inflight first PR <=205px (got ${inflight.firstPrTop}px, baseline 283px)`);
    assert(inflight.emptySecHeaders === 0, `Inflight hides 0-count empty stage headers on mobile (got ${inflight.emptySecHeaders})`);
    assert(
      JSON.stringify(decisionModes.modes) === JSON.stringify(['inbox', 'room']) &&
      JSON.stringify(decisionModes.labels) === JSON.stringify(['확인할 일', '대화']) &&
      decisionModes.legacyCount === 0,
      `Decisions exposes strictly 2 views [확인할 일, 대화] (${JSON.stringify(decisionModes)})`
    );
    assert(threadsList.firstThreadTop > 40 && threadsList.firstThreadTop <= 195, `Threads list first row <=195px (got ${threadsList.firstThreadTop}px, baseline 265px)`);
    assert(threadDetail.firstMsgTop > 40 && threadDetail.firstMsgTop <= 265, `Thread detail first msg <=265px (got ${threadDetail.firstMsgTop}px, baseline ~490px)`);
    assert(!threadDetail.modeSwitchVisibleInDetail && threadDetail.hasMetaAcc && threadDetail.metaAccClosed, `Thread detail hides mode switcher & collapses meta header (${JSON.stringify(threadDetail)})`);
    assert(devices.firstCardTop > 40 && devices.firstCardTop <= 202, `Devices first card <=202px (got ${devices.firstCardTop}px, baseline 266px)`);
    assert(devices.ctaSameRow && devices.redundantDetailBtnCount === 0, `Devices 1-row CTA bar & no redundant card detail button (${JSON.stringify(devices)})`);
    assert(moreSheet.drawerOpen && moreSheet.legacyMobMoreTabCount === 0 && moreSheet.advClosedByDefault, `Mobile drawer opens cleanly & no legacy [data-mob-more-tab] (${JSON.stringify(moreSheet)})`);
    assert(actionCenter.present && actionCenter.open && actionCenter.itemCount > 0, `Action Center sheet opens from bell with actionable items (${JSON.stringify(actionCenter)})`);
    assert(returnFlow.returnPillVisible && returnFlow.returnedToPortfolio, `Return pill appears after cross-tab jump & returns cleanly (${JSON.stringify(returnFlow)})`);
  }

  const consoleErrors = [...cdp.consoleErrors];
  const pageErrors = [...cdp.pageErrors];
  const failedRequests = [...cdp.failedRequests];

  await cdp.closeBrowser();
  cdp = null;

  try { chrome.kill('SIGTERM'); } catch {}
  await new Promise((r) => setTimeout(r, 350));

  const clonesAfter = listCloneDirs();
  let newLeaks = 0;
  for (const d of clonesAfter) {
    if (!clonesBefore.has(d)) {
      try { fs.rmSync(d, { recursive: true, force: true }); } catch {}
      if (fs.existsSync(d)) newLeaks++;
    }
  }
  assert(newLeaks === 0, `Chrome clone leak guard NEW_LEAKS=0 (got ${newLeaks})`);

  const report = {
    ok: assertionFailures.length === 0,
    strict_v3: strictV3,
    assertions_count: assertions.length,
    assertion_failures: assertionFailures,
    console_errors: consoleErrors,
    page_errors: pageErrors,
    failed_requests: failedRequests,
    overflow_issues: overflowIssues,
    new_leaks: newLeaks,
    metrics: { pf, pfWs, wbs, tasks, insp, areas, inflight, decisionModes, threadsList, threadDetail, devices, moreSheet, actionCenter, returnFlow },
    screenshots_saved: shotsSaved,
  };
  console.log(JSON.stringify(report, null, 2));
  if (!report.ok) process.exit(15);
} catch (err) {
  console.error('PROBE_ERROR:', err?.stack || err);
  process.exitCode = 15;
} finally {
  if (cdp) await cdp.closeBrowser();
  try { chrome.kill('SIGKILL'); } catch {}
  await new Promise((r) => setTimeout(r, 250));
  try { fs.rmSync(tmpProf, { recursive: true, force: true }); } catch {}
}
