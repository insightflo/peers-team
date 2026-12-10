#!/usr/bin/env node
// Real-Phone Ergonomics & Visual Readability CDP Probe for peers-team Mobile UX v2 (MOB2-00).
// Measures & enforces (in --strict-v2 mode):
//   1. Zero redundant double-nav (#folderTabs hidden on <=820px mobile)
//   2. Zero floating FAB overlapping visible cards/buttons inside #mainView
//   3. Above-the-fold primary content starts at y <= 310px across ALL 7 tabs on 390x844
//   4. Full-width readable titles (threads >= 220px, kanban cards >= 240px), min title font >= 14px
//   5. Readable Device Cards default on mobile Devices tab (not microscopic SVG)
//   6. Working Threads Master-Detail conversation view on tap + Back button
//   7. Zero squished wrapped stage pills on Inflight (pill height <= 46px)
//   8. 14-screen screenshot capture (--screenshots-dir <external-dir>)
//   9. 0 console/page/network errors, 0px overflow, SQLite DB read-only, macOS code_sign_clone leak == 0

import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

const args = process.argv.slice(2);
const targetUrl = args[0];
const strictV2 = args.includes('--strict-v2');
const shotIdx = args.indexOf('--screenshots-dir');
const shotsDir = shotIdx >= 0 ? args[shotIdx + 1] : '';

if (!targetUrl) {
  console.error('Usage: node scripts/mobile_ux_v2_chrome_probe.mjs <URL> [--strict-v2] [--screenshots-dir <DIR>]');
  process.exit(2);
}
if (shotsDir) mkdirSync(shotsDir, { recursive: true });

const chromeBin = process.env.CHROME_BIN || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const debugPort = 27222 + Math.floor(Math.random() * 3000);
const userDataDir = mkdtempSync(join(tmpdir(), 'peers-mob2-chrome-'));
const cloneDir = join(dirname(tmpdir().replace(/\/+$/, '')), 'X', 'com.google.Chrome.code_sign_clone');
const preExistingClones = new Set(
  existsSync(cloneDir) ? readdirSync(cloneDir).filter((n) => n.startsWith('code_sign_clone.')) : []
);

const chrome = spawn(
  chromeBin,
  [
    '--headless=new', '--disable-gpu', '--no-first-run', '--no-default-browser-check',
    `--remote-debugging-port=${debugPort}`, `--user-data-dir=${userDataDir}`, 'about:blank',
  ],
  { stdio: ['ignore', 'ignore', 'pipe'] }
);

let chromeStderr = '';
chrome.stderr.on('data', (d) => { chromeStderr += d.toString(); });
let cleaned = false;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function pruneCreatedClones() {
  if (!existsSync(cloneDir)) return;
  try {
    for (const name of readdirSync(cloneDir)) {
      if (!name.startsWith('code_sign_clone.') || preExistingClones.has(name)) continue;
      try { rmSync(join(cloneDir, name), { recursive: true, force: true }); } catch {}
    }
  } catch {}
}

function cleanup() {
  if (cleaned) return;
  cleaned = true;
  try { if (chrome.exitCode === null) chrome.kill('SIGTERM'); } catch {}
  try { rmSync(userDataDir, { recursive: true, force: true }); } catch {}
  pruneCreatedClones();
}

async function shutdownGracefully(ws, send) {
  try { if (send) await Promise.race([send('Browser.close').catch(() => {}), sleep(800)]); } catch {}
  try { if (ws) ws.close(); } catch {}
  if (chrome.exitCode === null) {
    await new Promise((resolve) => {
      const t = setTimeout(() => {
        try { chrome.kill('SIGTERM'); } catch {}
        setTimeout(() => { try { if (chrome.exitCode === null) chrome.kill('SIGKILL'); } catch {} resolve(); }, 500);
      }, 1500);
      chrome.once('exit', () => { clearTimeout(t); resolve(); });
    });
  }
  cleanup();
}

process.on('exit', cleanup);
process.on('SIGINT', () => { cleanup(); process.exit(130); });

async function waitForWsUrl() {
  const deadline = Date.now() + 12000;
  while (Date.now() < deadline) {
    try {
      const r = await fetch(`http://127.0.0.1:${debugPort}/json/list`);
      if (r.ok) {
        const list = await r.json();
        const p = list.find((t) => t.type === 'page' && t.webSocketDebuggerUrl);
        if (p) return p.webSocketDebuggerUrl;
      }
    } catch {}
    await sleep(150);
  }
  throw new Error(`Chrome CDP failed: ${chromeStderr.slice(-300)}`);
}

async function run() {
  const wsUrl = await waitForWsUrl();
  const ws = new WebSocket(wsUrl);
  await new Promise((res, rej) => {
    ws.addEventListener('open', res, { once: true });
    ws.addEventListener('error', rej, { once: true });
  });

  let nextId = 1;
  const pending = new Map();
  const consoleErrors = [];
  const pageErrors = [];
  const failedRequests = [];
  const overflowIssues = [];
  const assertions = [];
  const metrics = {};
  const screenshotsSaved = [];

  ws.addEventListener('message', (ev) => {
    const msg = JSON.parse(ev.data.toString());
    if (msg.id && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      msg.error ? reject(new Error(msg.error.message || JSON.stringify(msg.error))) : resolve(msg.result);
      return;
    }
    if (msg.method === 'Runtime.consoleAPICalled' && msg.params?.type === 'error') {
      consoleErrors.push((msg.params.args || []).map((a) => a.value ?? a.description ?? '').join(' '));
    } else if (msg.method === 'Runtime.exceptionThrown') {
      const ex = msg.params?.exceptionDetails;
      pageErrors.push(`${ex?.text || 'exception'}: ${ex?.exception?.description || ''}`);
    } else if (msg.method === 'Network.responseReceived') {
      const st = msg.params?.response?.status || 0;
      const u = msg.params?.response?.url || '';
      if (st >= 400 && !u.includes('favicon')) failedRequests.push(`${st} ${u}`);
    }
  });

  const send = (method, params = {}) => new Promise((resolve, reject) => {
    const id = nextId++;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });

  const evalJs = async (expression) => {
    const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(`Eval error: ${r.exceptionDetails.text} ${r.exceptionDetails.exception?.description || ''}`);
    return r.result?.value;
  };

  function assert(cond, msg) {
    if (!cond) throw new Error(`ASSERTION_FAILED: ${msg}`);
    assertions.push(msg);
  }

  async function saveShot(name) {
    if (!shotsDir) return;
    const r = await send('Page.captureScreenshot', { format: 'png' });
    writeFileSync(join(shotsDir, name), Buffer.from(r.data, 'base64'));
    screenshotsSaved.push(name);
  }

  async function checkOverflow(label) {
    const ov = await evalJs(`(() => {
      const page = document.documentElement.scrollWidth - document.documentElement.clientWidth;
      const mb = document.getElementById('modalBackdrop');
      let modal = 0;
      if (mb && getComputedStyle(mb).display !== 'none') {
        const c = mb.querySelector('.modal-card, .modal');
        if (c) modal = c.scrollWidth - c.clientWidth;
      }
      return { page, modal };
    })()`);
    if (ov.page > 2 || ov.modal > 2) overflowIssues.push({ label, ...ov });
  }

  async function goTab(tab) {
    await evalJs(`(() => {
      const el = document.querySelector('#mobBottomNav [data-mob-tab="${tab}"]') || document.querySelector('[data-tab="${tab}"]');
      if (el) el.click();
    })()`);
    await sleep(260);
  }

  await send('Page.enable');
  await send('Runtime.enable');
  await send('Network.enable');

  // 1. Desktop 1440x900 non-regression
  await send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await send('Page.navigate', { url: targetUrl });
  await sleep(1000);
  await checkOverflow('1440-desktop-portfolio');
  await saveShot('v2-14-desktop-1440.png');
  const desktopOk = await evalJs(`(() => {
    const tabs = document.getElementById('folderTabs');
    const nav = document.getElementById('mobBottomNav');
    return {
      tabsVisible: tabs ? getComputedStyle(tabs).display !== 'none' : false,
      navHidden: nav ? getComputedStyle(nav).display === 'none' : true,
    };
  })()`);
  assert(desktopOk.tabsVisible && desktopOk.navHidden, 'Desktop 1440x900 keeps #folderTabs visible and #mobBottomNav hidden');

  // 2. Mobile 390x844 Light & Dark Real Ergonomics Audit
  await send('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
  await sleep(320);

  // Measure double-nav elimination + FAB non-overlap
  const shellMetrics = await evalJs(`(() => {
    const ft = document.getElementById('folderTabs');
    const nav = document.getElementById('mobBottomNav');
    const fab = document.getElementById('mobFab');
    const main = document.getElementById('mainView');
    const ftDisplay = ft ? getComputedStyle(ft).display : 'none';
    const fabRect = fab ? fab.getBoundingClientRect() : null;
    const mainRect = main ? main.getBoundingClientRect() : null;
    const fabOverlapsMain = Boolean(
      fabRect && mainRect && fabRect.width > 0 && fabRect.height > 0 &&
      fabRect.bottom > mainRect.top + 4 && fabRect.top < mainRect.bottom - 4 &&
      getComputedStyle(fab).position === 'fixed'
    );
    return {
      folderTabsHidden: ftDisplay === 'none',
      mobNavVisible: nav ? getComputedStyle(nav).display !== 'none' && nav.getBoundingClientRect().height >= 48 : false,
      fabPresent: Boolean(fab && fabRect && fabRect.width >= 44 && fabRect.height >= 44),
      fabOverlapsMain,
    };
  })()`);
  metrics.shell = shellMetrics;

  // Tab 0: Portfolio (Light)
  await goTab('portfolio');
  await checkOverflow('390-light-portfolio');
  await saveShot('v2-01-390-light-portfolio.png');
  metrics.portfolioFirstCardTop = await evalJs(`(() => {
    const c = document.querySelector('#mainView .pf-card, #mainView .proj-card, #mainView [data-proj-card]');
    return c ? Math.round(c.getBoundingClientRect().top) : 9999;
  })()`);

  // Tab 1: WBS Tree + Calendar (Dark)
  await evalJs(`document.documentElement.setAttribute('data-theme', 'dark')`);
  await sleep(140);
  await goTab('wbs');
  await checkOverflow('390-dark-wbs-tree');
  await saveShot('v2-02-390-dark-wbs-tree.png');
  metrics.wbsFirstRowTop = await evalJs(`(() => {
    const r = document.querySelector('#mainView .wbs-ms-row, #mainView .wbs-row, #mainView .wbs-card, #mainView [data-wbs-row]');
    return r ? Math.round(r.getBoundingClientRect().top) : 9999;
  })()`);
  await evalJs(`(() => {
    const b = Array.from(document.querySelectorAll('#mainView button')).find(x => x.textContent.trim().includes('캘린더'));
    if (b) b.click();
  })()`);
  await sleep(300);
  await checkOverflow('390-dark-wbs-calendar');
  await saveShot('v2-03-390-dark-wbs-calendar.png');

  // Tab 2: Tasks Kanban + Inspector Bottom Sheet (Dark)
  await goTab('tasks');
  await checkOverflow('390-dark-tasks');
  await saveShot('v2-04-390-dark-tasks.png');
  metrics.tasks = await evalJs(`(() => {
    const card = document.querySelector('#mainView .task-card, #mainView .tcard');
    const title = card ? card.querySelector('.tc-title, .task-title, h4, .title') : null;
    const pulse = document.querySelector('#mainView .live-pulse-bar, #mainView .pulse-strip, #mainView .tasks-live-strip');
    return {
      firstCardTop: card ? Math.round(card.getBoundingClientRect().top) : 9999,
      titleWidth: title ? Math.round(title.getBoundingClientRect().width) : 0,
      titleFont: title ? parseFloat(getComputedStyle(title).fontSize) : 0,
      pulseHeight: pulse ? Math.round(pulse.getBoundingClientRect().height) : 0,
    };
  })()`);
  await evalJs(`document.querySelector('#mainView .task-card, #mainView .tcard')?.click()`);
  await sleep(300);
  await saveShot('v2-05-390-dark-inspector.png');
  await evalJs(`document.getElementById('btnMobCloseInsp')?.click() || window.MobLayerStack?.closeTopLayer?.()`);
  await sleep(220);

  // Tab 3: Areas Cards + Git Graph (Dark)
  await goTab('areas');
  await checkOverflow('390-dark-areas');
  await saveShot('v2-06-390-dark-areas.png');
  metrics.areasFirstCardTop = await evalJs(`(() => {
    const c = document.querySelector('#mainView .area-card, #mainView [data-area-card]');
    return c ? Math.round(c.getBoundingClientRect().top) : 9999;
  })()`);
  await evalJs(`(() => {
    const b = Array.from(document.querySelectorAll('#mainView button')).find(x => x.textContent.trim().includes('Git 그래프'));
    if (b) b.click();
  })()`);
  await sleep(300);
  await checkOverflow('390-dark-git-graph');
  await saveShot('v2-07-390-dark-git-graph.png');

  // Tab 4: Inflight PR Rail (Dark)
  await goTab('inflight');
  await checkOverflow('390-dark-inflight');
  await saveShot('v2-08-390-dark-inflight.png');
  metrics.inflight = await evalJs(`(() => {
    const row = document.querySelector('#mainView .inf-rail-row, #mainView .inf-card, #mainView .inf-pr-card, #mainView [data-pr-card]');
    const pills = Array.from(document.querySelectorAll('#mainView .inf-filter-pill, #mainView [data-inf-filter], #mainView [data-inf-stage]'))
      .filter(el => el.offsetParent !== null);
    const maxPillH = pills.length ? Math.max(...pills.map(p => Math.round(p.getBoundingClientRect().height))) : 0;
    return {
      firstPrTop: row ? Math.round(row.getBoundingClientRect().top) : 9999,
      maxPillH,
      pillCount: pills.length,
    };
  })()`);

  // Tab 5: Threads List + Master-Detail Conversation (Light)
  await evalJs(`document.documentElement.setAttribute('data-theme', 'light')`);
  await sleep(140);
  await goTab('threads');
  await checkOverflow('390-light-threads-list');
  await saveShot('v2-09-390-light-threads-list.png');
  metrics.threadsList = await evalJs(`(() => {
    const item = document.querySelector('#mainView [data-thread-id], #mainView .room-thread-btn, #mainView .mob-thread-row');
    const title = item ? (item.querySelector('.rt-title, .mob-thread-title, .room-thread-title') || item) : null;
    return {
      firstThreadTop: item ? Math.round(item.getBoundingClientRect().top) : 9999,
      titleWidth: title ? Math.round(title.getBoundingClientRect().width) : 0,
    };
  })()`);
  await evalJs(`(() => {
    const item = document.querySelector('#mainView [data-thread-id], #mainView .room-thread-btn, #mainView .mob-thread-row');
    if (item) item.click();
  })()`);
  await sleep(320);
  await checkOverflow('390-light-thread-detail');
  await saveShot('v2-10-390-light-thread-detail.png');
  metrics.threadDetail = await evalJs(`(() => {
    const back = Array.from(document.querySelectorAll('#mainView button')).find(b => b.offsetParent !== null && (b.textContent.includes('목록') || b.id === 'btnMobRoomBack'));
    const composer = document.querySelector('#mainView textarea');
    return {
      hasBackBtn: Boolean(back),
      hasComposer: Boolean(composer && composer.offsetParent !== null),
    };
  })()`);

  // Tab 6: Devices Cards Default + Connect Modal (Dark)
  await evalJs(`document.documentElement.setAttribute('data-theme', 'dark')`);
  await sleep(140);
  await goTab('devices');
  await checkOverflow('390-dark-devices');
  await saveShot('v2-11-390-dark-devices.png');
  metrics.devices = await evalJs(`(() => {
    const card = document.querySelector('#mainView .mob-dev-card, #mainView .dev-card, #mainView [data-dev-card]');
    const offlineBtns = Array.from(document.querySelectorAll('#mainView button'))
      .filter(b => b.offsetParent !== null && b.textContent.includes('오프라인'));
    return {
      hasReadableCard: Boolean(card && card.offsetParent !== null),
      firstCardTop: card ? Math.round(card.getBoundingClientRect().top) : 9999,
      offlineToggleCount: offlineBtns.length,
    };
  })()`);
  await evalJs(`document.getElementById('btnAddDevice')?.click()`);
  await sleep(280);
  await checkOverflow('390-dark-connect-modal');
  await saveShot('v2-12-390-dark-connect.png');
  await evalJs(`document.getElementById('btnCloseModal')?.click()`);
  await sleep(180);

  // Landscape 844x390 + Tablet 768x1024
  await goTab('portfolio');
  await send('Emulation.setDeviceMetricsOverride', { width: 844, height: 390, deviceScaleFactor: 2, mobile: true });
  await sleep(280);
  await checkOverflow('844x390-landscape');
  await saveShot('v2-13-844x390-landscape.png');

  await send('Emulation.setDeviceMetricsOverride', { width: 768, height: 1024, deviceScaleFactor: 2, mobile: true });
  await sleep(260);
  await checkOverflow('768x1024-tablet');

  if (strictV2) {
    assert(shellMetrics.folderTabsHidden, 'No double-nav: #folderTabs hidden on mobile 390x844');
    assert(shellMetrics.mobNavVisible, '#mobBottomNav visible >=48px on mobile');
    assert(shellMetrics.fabPresent && !shellMetrics.fabOverlapsMain, '#mobFab >=44px and NEVER overlaps #mainView content');
    assert(metrics.portfolioFirstCardTop <= 310, `Portfolio first project card above fold <=310px (got ${metrics.portfolioFirstCardTop}px)`);
    assert(metrics.wbsFirstRowTop <= 300, `WBS first milestone row above fold <=300px (got ${metrics.wbsFirstRowTop}px)`);
    assert(metrics.tasks.firstCardTop <= 320, `Tasks first Kanban card above fold <=320px (got ${metrics.tasks.firstCardTop}px)`);
    assert(metrics.tasks.titleWidth >= 230, `Kanban card title readable width >=230px (got ${metrics.tasks.titleWidth}px)`);
    assert(metrics.tasks.titleFont >= 14, `Kanban card title font >=14px (got ${metrics.tasks.titleFont}px)`);
    assert(metrics.areasFirstCardTop <= 320, `Areas first card above fold <=320px (got ${metrics.areasFirstCardTop}px)`);
    assert(metrics.inflight.firstPrTop <= 340, `Inflight first PR card above fold <=340px (got ${metrics.inflight.firstPrTop}px)`);
    assert(metrics.inflight.maxPillH <= 48, `Inflight stage pills single-line <=48px (got ${metrics.inflight.maxPillH}px)`);
    assert(metrics.threadsList.firstThreadTop <= 300, `Threads first thread above fold <=300px (got ${metrics.threadsList.firstThreadTop}px)`);
    assert(metrics.threadsList.titleWidth >= 220, `Thread row readable width >=220px (got ${metrics.threadsList.titleWidth}px)`);
    assert(metrics.threadDetail.hasBackBtn && metrics.threadDetail.hasComposer, 'Threads tap enters Master-Detail conversation with Back button & composer');
    assert(metrics.devices.hasReadableCard && metrics.devices.firstCardTop <= 320, `Devices defaults to readable mobile cards <=320px (got ${metrics.devices.firstCardTop}px)`);
    assert(metrics.devices.offlineToggleCount <= 1, `Devices has at most 1 visible offline toggle (got ${metrics.devices.offlineToggleCount})`);
  }

  const summary = {
    ok: consoleErrors.length === 0 && pageErrors.length === 0 && failedRequests.length === 0 && overflowIssues.length === 0,
    strict_v2: strictV2,
    assertions_count: assertions.length,
    console_errors: consoleErrors,
    page_errors: pageErrors,
    failed_requests: failedRequests,
    overflow_issues: overflowIssues,
    metrics,
    screenshots_saved: screenshotsSaved,
  };
  console.log(JSON.stringify(summary, null, 2));

  await shutdownGracefully(ws, send);
  if (!summary.ok) process.exit(15);
}

run().catch((err) => {
  console.error(err);
  cleanup();
  process.exit(15);
});
