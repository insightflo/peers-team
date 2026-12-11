#!/usr/bin/env node
// Real-Phone Ergonomics & Visual Readability CDP Probe for peers-team Mobile UX v2 (MOB2-00).
// Two modes:
//   - Default mode: passes exit 0 against baseline fa444d6 while reporting all ergonomics metrics.
//   - --strict-v2 mode: enforces ALL real-phone ergonomics, readability, above-the-fold Y-bounds,
//     zero double-nav, zero FAB overlap, working WBS Calendar & Threads Master-Detail transitions,
//     Devices card-first default, dark-mode active channel contrast (>=4.5:1), modal scrollability,
//     scroll-position retention across refreshAll(), and 14-screen capture (--screenshots-dir).
// Zero external dependencies (Node.js stdlib only); strict read-only DB safety & macOS
// com.google.Chrome.code_sign_clone leak guard (NEW_LEAKS == 0).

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
  const assertionFailures = [];
  const metrics = {};
  const screenshotsSaved = [];
  const tinyFontViolations = [];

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
    if (r.exceptionDetails) {
      throw new Error(`Eval error: ${r.exceptionDetails.text} ${r.exceptionDetails.exception?.description || ''}`);
    }
    return r.result?.value;
  };

  function assert(cond, msg) {
    if (cond) {
      assertions.push(msg);
    } else {
      assertionFailures.push(msg);
    }
  }

  async function setViewport({ width, height, deviceScaleFactor, mobile }) {
    const screenOrientation = mobile
      ? (width > height
          ? { type: 'landscapePrimary', angle: 90 }
          : { type: 'portraitPrimary', angle: 0 })
      : { type: 'landscapePrimary', angle: 0 };
    await send('Emulation.setDeviceMetricsOverride', {
      width,
      height,
      deviceScaleFactor,
      mobile,
      screenOrientation,
    });
    await send('Emulation.setTouchEmulationEnabled', {
      enabled: Boolean(mobile),
      maxTouchPoints: mobile ? 5 : 1,
    });
    await evalJs(`window.dispatchEvent(new Event('resize'))`);
    await sleep(240);
  }

  async function setTheme(theme) {
    await evalJs(`document.documentElement.setAttribute('data-theme', ${JSON.stringify(theme)})`);
    await sleep(140);
  }

  async function saveShot(name) {
    if (!shotsDir) return;
    const r = await send('Page.captureScreenshot', { format: 'png' });
    writeFileSync(join(shotsDir, name), Buffer.from(r.data, 'base64'));
    screenshotsSaved.push(name);
  }

  async function checkOverflow(label) {
    const ov = await evalJs(`(() => {
      const page = Math.round(document.documentElement.scrollWidth - document.documentElement.clientWidth);
      const mb = document.getElementById('modalBackdrop');
      let modal = 0;
      if (mb && !mb.hidden && getComputedStyle(mb).display !== 'none') {
        const c = mb.querySelector('.modal-card, .modal');
        if (c) modal = Math.round(c.scrollWidth - c.clientWidth);
      }
      return { page, modal };
    })()`);
    if (ov.page > 2 || ov.modal > 2) overflowIssues.push({ label, ...ov });
  }

  async function goTab(tab) {
    await evalJs(`(() => {
      const el =
        document.querySelector('#mobBottomNav [data-mob-tab="${tab}"]') ||
        document.querySelector('.folder-tab[data-tab="${tab}"]') ||
        document.querySelector('[data-tab="${tab}"]');
      if (el) el.click();
    })()`);
    await sleep(280);
  }

  async function touchSwipe(x, startY, endY, steps = 10) {
    const px = Math.round(x);
    await send('Input.dispatchTouchEvent', {
      type: 'touchStart',
      touchPoints: [{ x: px, y: Math.round(startY), radiusX: 8, radiusY: 8, force: 1, id: 1 }],
    });
    for (let i = 1; i <= steps; i++) {
      const y = Math.round(startY + ((endY - startY) * i) / steps);
      await send('Input.dispatchTouchEvent', {
        type: 'touchMove',
        touchPoints: [{ x: px, y, radiusX: 8, radiusY: 8, force: 1, id: 1 }],
      });
      await sleep(16);
    }
    await send('Input.dispatchTouchEvent', {
      type: 'touchEnd',
      touchPoints: [],
    });
    await sleep(220);
  }

  async function auditMinHtmlFont(label, rootSelector = '#mainView') {
    const res = await evalJs(`(() => {
      const root = document.querySelector(${JSON.stringify(rootSelector)});
      if (!root) return { checked: 0, tiny: [] };
      const tiny = [];
      let checked = 0;
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, null);
      const seen = new Set();
      let node;
      while ((node = walker.nextNode())) {
        if (!node.nodeValue || !node.nodeValue.trim()) continue;
        const el = node.parentElement;
        if (!el || seen.has(el)) continue;
        seen.add(el);
        if (el.closest('svg, .sr-only, [hidden], style, script')) continue;
        const st = getComputedStyle(el);
        if (el.offsetParent === null && st.position !== 'fixed') continue;
        if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) continue;
        const r = el.getBoundingClientRect();
        if (r.width <= 0 || r.height <= 0) continue;
        checked++;
        const fs = parseFloat(st.fontSize);
        if (fs < 11.5) {
          tiny.push({
            tag: el.tagName.toLowerCase(),
            cls: String(el.className || '').slice(0, 80),
            fontSize: Math.round(fs * 100) / 100,
            text: el.textContent.trim().slice(0, 40),
          });
        }
      }
      return { checked, tiny };
    })()`);
    metrics.minHtmlFonts = metrics.minHtmlFonts || {};
    metrics.minHtmlFonts[label] = { checked: res.checked, tinyCount: res.tiny.length, sample: res.tiny.slice(0, 5) };
    for (const item of res.tiny) tinyFontViolations.push({ view: label, ...item });
  }

  async function maybeCheckScrollRetention(tabName) {
    if (metrics.scrollRetention && metrics.scrollRetention.scrollable) return;
    const probe = await evalJs(`(() => {
      const el = document.getElementById('mainView');
      if (!el) return { scrollable: false, before: 0, scrollHeight: 0, clientHeight: 0 };
      const scrollable = el.scrollHeight > el.clientHeight + 120;
      if (scrollable) {
        el.scrollTop = 120;
        el.dispatchEvent(new Event('scroll'));
      }
      return {
        scrollable,
        before: Math.round(el.scrollTop),
        scrollHeight: el.scrollHeight,
        clientHeight: el.clientHeight,
      };
    })()`);
    if (!probe.scrollable) {
      if (!metrics.scrollRetention) {
        metrics.scrollRetention = {
          tab: tabName,
          scrollable: false,
          beforeRefresh: 0,
          afterRefresh: 0,
          retained: false,
        };
      }
      return;
    }
    await sleep(120);
    await evalJs(`(() => {
      if (typeof window.refreshAll === 'function') {
        window.refreshAll();
      } else if (document.getElementById('btnRefreshAll')) {
        document.getElementById('btnRefreshAll').click();
      } else if (typeof window.renderMainView === 'function') {
        window.renderMainView();
      }
    })()`);
    await sleep(600);
    const after = await evalJs(`(() => {
      const el = document.getElementById('mainView');
      const v = el ? Math.round(el.scrollTop) : 0;
      if (el) el.scrollTop = 0;
      return v;
    })()`);
    metrics.scrollRetention = {
      tab: tabName,
      scrollable: true,
      beforeRefresh: probe.before,
      afterRefresh: after,
      retained: after >= 100,
    };
  }

  await send('Page.enable');
  await send('Runtime.enable');
  await send('Network.enable');

  // -------------------------------------------------------------------------
  // 1. Desktop 1440x900 non-regression
  // -------------------------------------------------------------------------
  await setViewport({ width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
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
  metrics.desktop = desktopOk;
  assert(desktopOk.tabsVisible && desktopOk.navHidden, 'Desktop 1440x900 keeps #folderTabs visible and #mobBottomNav hidden');

  // -------------------------------------------------------------------------
  // 2. Mobile 390x844 Light & Dark Real Ergonomics Audit
  // -------------------------------------------------------------------------
  await setViewport({ width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await sleep(140);

  // Measure double-nav elimination + FAB visibility & non-overlap with #mainView
  const shellMetrics = await evalJs(`(() => {
    const ft = document.getElementById('folderTabs');
    const nav = document.getElementById('mobBottomNav');
    const fab = document.getElementById('mobFab');
    const main = document.getElementById('mainView');
    const ftDisplay = ft ? getComputedStyle(ft).display : 'none';
    const fabStyle = fab ? getComputedStyle(fab) : null;
    const fabRect = fab ? fab.getBoundingClientRect() : null;
    const mainRect = main ? main.getBoundingClientRect() : null;
    const fabVisible = Boolean(
      fab && !fab.hidden && fabStyle && fabStyle.display !== 'none' && fabStyle.visibility !== 'hidden' &&
      fabRect && fabRect.width >= 44 && fabRect.height >= 44
    );
    const fabOverlapsMain = Boolean(
      fabVisible && mainRect &&
      fabRect.bottom > mainRect.top + 4 && fabRect.top < mainRect.bottom - 4 &&
      fabRect.right > mainRect.left + 4 && fabRect.left < mainRect.right - 4
    );
    return {
      folderTabsHidden: ftDisplay === 'none',
      mobNavVisible: nav ? getComputedStyle(nav).display !== 'none' && nav.getBoundingClientRect().height >= 48 : false,
      fabPresent: fabVisible,
      fabWidth: fabRect ? Math.round(fabRect.width) : 0,
      fabHeight: fabRect ? Math.round(fabRect.height) : 0,
      fabPosition: fabStyle ? fabStyle.position : '',
      fabOverlapsMain,
    };
  })()`);
  metrics.shell = shellMetrics;

  // -------------------------------------------------------------------------
  // Tab 0: Portfolio (Light)
  // -------------------------------------------------------------------------
  await setTheme('light');
  await goTab('portfolio');
  await checkOverflow('390-light-portfolio');
  await saveShot('v2-01-390-light-portfolio.png');
  metrics.portfolio = await evalJs(`(() => {
    const isVis = (el) => {
      if (!el || el.offsetParent === null) return false;
      const st = getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && r.top > 0;
    };
    const cards = Array.from(document.querySelectorAll('#mainView .pf-card, #mainView .amos-card, #mainView .proj-card, #mainView [data-proj-card]')).filter(isVis);
    const first = cards[0] || null;
    return {
      visibleCount: cards.length,
      firstCardTop: first ? Math.round(first.getBoundingClientRect().top) : 9999,
    };
  })()`);
  metrics.portfolioFirstCardTop = metrics.portfolio.firstCardTop;
  await maybeCheckScrollRetention('portfolio');

  // -------------------------------------------------------------------------
  // Tab 1: WBS Tree + Calendar (Dark)
  // -------------------------------------------------------------------------
  await setTheme('dark');
  await goTab('wbs');
  await checkOverflow('390-dark-wbs-tree');
  await saveShot('v2-02-390-dark-wbs-tree.png');
  metrics.wbs = await evalJs(`(() => {
    const isVis = (el) => {
      if (!el || el.offsetParent === null) return false;
      const st = getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && r.top > 0;
    };
    const rows = Array.from(document.querySelectorAll('#mainView .wbs-ms-row, #mainView .wbs-ms-card, #mainView .wbs-row, #mainView [data-wbs-row]')).filter(isVis);
    const first = rows[0] || null;
    return {
      visibleCount: rows.length,
      firstRowTop: first ? Math.round(first.getBoundingClientRect().top) : 9999,
    };
  })()`);
  metrics.wbsFirstRowTop = metrics.wbs.firstRowTop;
  await auditMinHtmlFont('wbs-tree');
  const wbsClipBefore = await evalJs(`(() => {
    const main = document.getElementById('mainView');
    const wrap = document.querySelector('#mainView .wbs-wrap');
    const left = document.querySelector('#mainView .wbs-left');
    const check = (el) => {
      if (!el) return { found: false, notClipped: true, overflowY: '', scrollH: 0, clientH: 0 };
      const ov = getComputedStyle(el).overflowY;
      return {
        found: true,
        notClipped: ov !== 'hidden' || el.scrollHeight <= el.clientHeight + 8,
        overflowY: ov,
        scrollH: el.scrollHeight,
        clientH: el.clientHeight,
      };
    };
    if (main) main.scrollTop = 0;
    return {
      wrap: check(wrap),
      left: check(left),
      scrollable: Boolean(main && main.scrollHeight > main.clientHeight + 40),
      scrollBefore: main ? Math.round(main.scrollTop) : 0,
      mainScrollH: main ? main.scrollHeight : 0,
      mainClientH: main ? main.clientHeight : 0,
    };
  })()`);
  await touchSwipe(195, 620, 220, 10);
  const wbsSwipeAfter = await evalJs(`(() => {
    const main = document.getElementById('mainView');
    const after = main ? Math.round(main.scrollTop) : 0;
    if (main) main.scrollTop = 0;
    return after;
  })()`);
  metrics.wbsScroll = {
    wrapNotClipped: wbsClipBefore.wrap.notClipped,
    leftNotClipped: wbsClipBefore.left.notClipped,
    wrapOverflowY: wbsClipBefore.wrap.overflowY,
    leftOverflowY: wbsClipBefore.left.overflowY,
    scrollable: wbsClipBefore.scrollable,
    scrollBefore: wbsClipBefore.scrollBefore,
    scrollAfter: wbsSwipeAfter,
    delta: wbsSwipeAfter - wbsClipBefore.scrollBefore,
    mainScrollH: wbsClipBefore.mainScrollH,
    mainClientH: wbsClipBefore.mainClientH,
  };

  // Click [캘린더] segment and verify calendar grid cells + agenda container actually mount
  await evalJs(`(() => {
    const btns = Array.from(document.querySelectorAll('#mainView .mob-wbs-seg button, #mainView button'));
    const b = btns.find((x) => x.offsetParent !== null && x.textContent.trim().includes('캘린더'));
    if (b) b.click();
  })()`);
  await sleep(320);
  await checkOverflow('390-dark-wbs-calendar');
  await saveShot('v2-03-390-dark-wbs-calendar.png');
  metrics.wbsCalendar = await evalJs(`(() => {
    const isVis = (el) => {
      if (!el || el.offsetParent === null) return false;
      const st = getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    };
    const wrap = document.querySelector('#mainView .cal-wrap');
    const wrapOv = wrap ? getComputedStyle(wrap).overflowY : '';
    const calWrapNotClipped = !wrap || wrapOv !== 'hidden' || wrap.scrollHeight <= wrap.clientHeight + 8;
    const grid = document.querySelector('#mainView .cal-grid, #mainView .wbs-cal-grid, #mainView [data-cal-grid]');
    const cells = Array.from(document.querySelectorAll('#mainView .cal-grid .cal-cell, #mainView .cal-cell, #mainView [data-cal-date]')).filter(isVis);
    const agenda = document.querySelector('#mainView .mob-cal-agenda, #mainView .cal-agenda, #mainView [data-cal-agenda]');
    const treeRowsVis = Array.from(document.querySelectorAll('#mainView .wbs-row, #mainView .wbs-ms-row')).filter(isVis).length;
    return {
      hasGrid: isVis(grid),
      cellCount: cells.length,
      hasAgenda: isVis(agenda),
      treeRowsVisible: treeRowsVis,
      calWrapNotClipped,
      calWrapOverflowY: wrapOv,
      calWrapScrollH: wrap ? wrap.scrollHeight : 0,
      calWrapClientH: wrap ? wrap.clientHeight : 0,
    };
  })()`);

  // -------------------------------------------------------------------------
  // Tab 2: Tasks Kanban + Scroll Retention + Inspector Bottom Sheet (Dark)
  // -------------------------------------------------------------------------
  await goTab('tasks');
  await checkOverflow('390-dark-tasks');
  await saveShot('v2-04-390-dark-tasks.png');
  metrics.tasks = await evalJs(`(() => {
    const isVis = (el) => {
      if (!el || el.offsetParent === null) return false;
      const st = getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && r.top > 0;
    };
    const cards = Array.from(document.querySelectorAll('#mainView .task-card, #mainView .tcard')).filter(isVis);
    const card = cards[0] || null;
    const title = card ? card.querySelector('.tc-title, .task-title, h4, .title') : null;
    const pulse = Array.from(document.querySelectorAll('#mainView .live-strip, #mainView .live-pulse-bar, #mainView .pulse-strip, #mainView .tasks-live-strip')).find(isVis) || null;
    const pulseRect = pulse ? pulse.getBoundingClientRect() : null;
    const pulseHasVScroll = pulse ? (pulse.scrollHeight > pulse.clientHeight + 2) : false;
    return {
      visibleCount: cards.length,
      firstCardTop: card ? Math.round(card.getBoundingClientRect().top) : 9999,
      titleWidth: title ? Math.round(title.getBoundingClientRect().width) : 0,
      titleFont: title ? parseFloat(getComputedStyle(title).fontSize) : 0,
      pulsePresent: Boolean(pulse),
      pulseHeight: pulseRect ? Math.round(pulseRect.height) : 0,
      pulseHasVScroll,
    };
  })()`);

  // Scroll retention check (runs here if Tasks is scrollable; otherwise on Areas/Inflight)
  await auditMinHtmlFont('tasks');
  await maybeCheckScrollRetention('tasks');

  // Open task inspector bottom sheet, capture, audit height/swipe/font, then close cleanly
  await evalJs(`(() => {
    const c = Array.from(document.querySelectorAll('#mainView .task-card, #mainView .tcard')).find((el) => el.offsetParent !== null);
    if (c) c.click();
  })()`);
  await sleep(300);
  await saveShot('v2-05-390-dark-inspector.png');
  await auditMinHtmlFont('inspector', '#rightInspector');
  const inspBefore = await evalJs(`(() => {
    const body = document.getElementById('inspBody');
    if (!body) return { found: false, height: 0, scrollHeight: 0, clientHeight: 0, scrollBefore: 0, rect: null };
    const r = body.getBoundingClientRect();
    return {
      found: true,
      height: Math.round(r.height),
      scrollHeight: body.scrollHeight,
      clientHeight: body.clientHeight,
      scrollBefore: Math.round(body.scrollTop),
      scrollable: body.scrollHeight > body.clientHeight + 40,
      cx: Math.round(r.left + r.width / 2),
      startY: Math.round(r.bottom - Math.min(40, r.height * 0.15)),
      endY: Math.round(r.top + Math.min(40, r.height * 0.15)),
    };
  })()`);
  let inspScrollAfter = inspBefore.scrollBefore;
  if (inspBefore.found && inspBefore.scrollable) {
    await touchSwipe(inspBefore.cx, inspBefore.startY, inspBefore.endY, 10);
    inspScrollAfter = await evalJs(`Math.round(document.getElementById('inspBody')?.scrollTop || 0)`);
  }
  metrics.inspectorSheet = {
    found: inspBefore.found,
    bodyHeight: inspBefore.height,
    scrollHeight: inspBefore.scrollHeight,
    clientHeight: inspBefore.clientHeight,
    scrollable: inspBefore.scrollable,
    scrollBefore: inspBefore.scrollBefore,
    scrollAfter: inspScrollAfter,
    delta: inspScrollAfter - inspBefore.scrollBefore,
  };
  await evalJs(`document.getElementById('btnMobCloseInsp')?.click() || window.MobLayerStack?.closeTopLayer?.()`);
  await sleep(220);

  // -------------------------------------------------------------------------
  // Tab 3: Areas Cards + Git Graph (Dark)
  // -------------------------------------------------------------------------
  await goTab('areas');
  await checkOverflow('390-dark-areas');
  await saveShot('v2-06-390-dark-areas.png');
  metrics.areas = await evalJs(`(() => {
    const isVis = (el) => {
      if (!el || el.offsetParent === null) return false;
      const st = getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && r.top > 0;
    };
    const cards = Array.from(document.querySelectorAll('#mainView .area-card, #mainView [data-area-card]')).filter(isVis);
    const first = cards[0] || null;
    return {
      visibleCount: cards.length,
      firstCardTop: first ? Math.round(first.getBoundingClientRect().top) : 9999,
    };
  })()`);
  metrics.areasFirstCardTop = metrics.areas.firstCardTop;
  await auditMinHtmlFont('areas');
  await maybeCheckScrollRetention('areas');

  // Pre-scroll Areas Cards slightly before switching to Git Graph to verify sub-pane scrollTop resets to 0
  await evalJs(`(() => {
    const main = document.getElementById('mainView');
    if (main && main.scrollHeight > main.clientHeight + 80) main.scrollTop = 80;
    const b = Array.from(document.querySelectorAll('#mainView button')).find((x) => x.offsetParent !== null && x.textContent.trim().includes('Git 그래프'));
    if (b) b.click();
  })()`);
  await sleep(320);
  await checkOverflow('390-dark-git-graph');
  await saveShot('v2-07-390-dark-git-graph.png');
  const gitBefore = await evalJs(`(() => {
    const main = document.getElementById('mainView');
    const gitVp = document.getElementById('gitGraphViewport');
    const areaVp = document.getElementById('areaMapViewport');
    const pick = [gitVp, areaVp].find((el) => {
      if (!el || el.offsetParent === null) return false;
      const r = el.getBoundingClientRect();
      return r.width > 40 && r.height > 60 && r.top < 740 && r.bottom > 100;
    }) || null;
    const r = pick ? pick.getBoundingClientRect() : null;
    const visTop = r ? Math.max(80, r.top + 20) : 200;
    const visBot = r ? Math.min(720, r.bottom - 55) : 600;
    return {
      scrollTopOnEnter: main ? Math.round(main.scrollTop) : -1,
      scrollable: Boolean(main && main.scrollHeight > main.clientHeight + 40),
      targetId: pick ? pick.id : '',
      targetTouchAction: pick ? getComputedStyle(pick).touchAction : '',
      cx: r ? Math.round(r.left + r.width / 2) : 195,
      startY: Math.round(Math.max(visTop + 40, visBot)),
      endY: Math.round(Math.max(80, Math.max(visTop + 40, visBot) - 260)),
      hasActualBtn: Boolean(document.getElementById('btnMobGitActual')),
    };
  })()`);
  await touchSwipe(gitBefore.cx, gitBefore.startY, gitBefore.endY, 10);
  await sleep(220);
  const gitScrollAfter = await evalJs(`(() => {
    const main = document.getElementById('mainView');
    const after = main ? Math.round(main.scrollTop) : 0;
    if (main) main.scrollTop = 0;
    return after;
  })()`);
  metrics.areasGitSwipe = {
    scrollTopOnEnter: gitBefore.scrollTopOnEnter,
    targetId: gitBefore.targetId,
    targetTouchAction: gitBefore.targetTouchAction,
    hasActualBtn: gitBefore.hasActualBtn,
    scrollable: gitBefore.scrollable,
    scrollBefore: gitBefore.scrollTopOnEnter,
    scrollAfter: gitScrollAfter,
    delta: gitScrollAfter - gitBefore.scrollTopOnEnter,
  };

  // -------------------------------------------------------------------------
  // Tab 4: Inflight PR Rail (Dark)
  // -------------------------------------------------------------------------
  await goTab('inflight');
  await checkOverflow('390-dark-inflight');
  await saveShot('v2-08-390-dark-inflight.png');
  metrics.inflight = await evalJs(`(() => {
    const isVis = (el) => {
      if (!el || el.offsetParent === null) return false;
      const st = getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && r.top > 0;
    };
    const rows = Array.from(document.querySelectorAll('#mainView .inf-item, #mainView .inf-rail-row, #mainView .inf-pr-card, #mainView .inf-card, #mainView [data-pr-card], #mainView [data-inf-item]')).filter(isVis);
    const first = rows[0] || null;
    const titleEl = first ? first.querySelector('.inf-pr-title, .pr-title, h4, h3') : null;
    const titleRect = titleEl ? titleEl.getBoundingClientRect() : null;
    const cardRect = first ? first.getBoundingClientRect() : null;
    const titleVisible = Boolean(
      titleEl && isVis(titleEl) && titleRect && cardRect &&
      titleRect.bottom > cardRect.top && titleRect.top < cardRect.bottom &&
      titleRect.height >= 14 && titleRect.width >= 80
    );
    const titleTextLen = titleEl ? titleEl.textContent.trim().length : 0;
    const titleFontSize = titleEl ? parseFloat(getComputedStyle(titleEl).fontSize) : 0;
    const pills = Array.from(document.querySelectorAll('#mainView .inf-filter-pill, #mainView [data-inf-filter], #mainView [data-inf-stage], #mainView .inf-p2p-step')).filter((el) => {
      if (!el || el.offsetParent === null) return false;
      const st = getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    });
    const maxPillH = pills.length ? Math.max(...pills.map((p) => Math.round(p.getBoundingClientRect().height))) : 0;
    return {
      visibleCount: rows.length,
      firstPrTop: first ? Math.round(first.getBoundingClientRect().top) : 9999,
      maxPillH,
      pillCount: pills.length,
      titleVisible,
      titleTextLen,
      titleFontSize,
    };
  })()`);
  await auditMinHtmlFont('inflight');
  await maybeCheckScrollRetention('inflight');

  // -------------------------------------------------------------------------
  // Tab 5: Threads Dark-Mode Active Channel Contrast + Light List & Master-Detail
  // -------------------------------------------------------------------------
  await goTab('threads');
  metrics.threadsDarkContrast = await evalJs(`(() => {
    const parseRgba = (str) => {
      const m = String(str || '').match(/rgba?\\((\\d+\\.?\\d*),\\s*(\\d+\\.?\\d*),\\s*(\\d+\\.?\\d*)(?:,\\s*(\\d*\\.?\\d+))?\\)/);
      if (!m) return { r: 0, g: 0, b: 0, a: 0 };
      return { r: Number(m[1]), g: Number(m[2]), b: Number(m[3]), a: m[4] === undefined ? 1 : Number(m[4]) };
    };
    const composite = (fg, bg) => {
      const a = fg.a + bg.a * (1 - fg.a);
      if (a <= 0) return { r: 0, g: 0, b: 0, a: 0 };
      return {
        r: (fg.r * fg.a + bg.r * bg.a * (1 - fg.a)) / a,
        g: (fg.g * fg.a + bg.g * bg.a * (1 - fg.a)) / a,
        b: (fg.b * fg.a + bg.b * bg.a * (1 - fg.a)) / a,
        a,
      };
    };
    const effectiveBg = (el) => {
      const layers = [];
      let cur = el;
      while (cur && cur.nodeType === 1) {
        const bg = parseRgba(getComputedStyle(cur).backgroundColor);
        if (bg.a > 0) layers.push(bg);
        if (bg.a >= 0.999) break;
        cur = cur.parentElement;
      }
      let out = { r: 15, g: 23, b: 42, a: 1 };
      for (let i = layers.length - 1; i >= 0; i--) out = composite(layers[i], out);
      return out;
    };
    const relLum = ({ r, g, b }) => {
      const ch = [r, g, b].map((v) => {
        const s = v / 255;
        return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
      });
      return 0.2126 * ch[0] + 0.7152 * ch[1] + 0.0722 * ch[2];
    };
    const contrast = (c1, c2) => {
      const l1 = relLum(c1);
      const l2 = relLum(c2);
      const hi = Math.max(l1, l2);
      const lo = Math.min(l1, l2);
      return Math.round(((hi + 0.05) / (lo + 0.05)) * 100) / 100;
    };
    const isVis = (el) => {
      if (!el || el.offsetParent === null) return false;
      const st = getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    };
    const candidates = Array.from(document.querySelectorAll(
      '#mainView [data-room-cat].active, #mainView .mob-ch-chip.active, #mainView .ch-chip.active, #mainView .room-ch-chip.active, #mainView .ch-btn.active[data-room-cat], #mainView .ch-btn.active'
    )).filter(isVis);
    const chip = candidates[0] || null;
    if (!chip) return { found: false, ratio: 0, hashRatio: 0, minRatio: 0, text: '' };
    const bg = effectiveBg(chip);
    const fg = composite(parseRgba(getComputedStyle(chip).color), bg);
    const ratio = contrast(fg, bg);
    const hashEl =
      chip.querySelector('.ch-hash, .hash') ||
      Array.from(chip.querySelectorAll('span, b, strong')).find((s) => s.children.length === 0 && s.textContent.trim().startsWith('#')) ||
      null;
    let hashRatio = ratio;
    if (hashEl) {
      const hBg = effectiveBg(hashEl);
      const hFg = composite(parseRgba(getComputedStyle(hashEl).color), hBg);
      hashRatio = contrast(hFg, hBg);
    }
    return {
      found: true,
      text: chip.textContent.trim().slice(0, 40),
      ratio,
      hashRatio,
      minRatio: Math.min(ratio, hashRatio),
      fg: getComputedStyle(chip).color,
      bg: getComputedStyle(chip).backgroundColor,
    };
  })()`);

  // Switch to Light mode for Threads List + Master-Detail capture & verification
  await setTheme('light');
  await checkOverflow('390-light-threads-list');
  await saveShot('v2-09-390-light-threads-list.png');
  await auditMinHtmlFont('threads-list');
  metrics.threadsList = await evalJs(`(() => {
    const isVis = (el) => {
      if (!el || el.offsetParent === null) return false;
      const st = getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && r.top > 0;
    };
    const rows = Array.from(document.querySelectorAll(
      '#mainView .room-sub-row [data-room-thread], #mainView [data-room-thread], #mainView [data-thread-id], #mainView .room-thread-btn, #mainView .mob-thread-row'
    )).filter(isVis);
    const item = rows[0] || null;
    const title = item ? (item.querySelector('.ch-title, .rt-title, .mob-thread-title, .room-thread-title') || item) : null;
    return {
      visibleCount: rows.length,
      firstThreadTop: item ? Math.round(item.getBoundingClientRect().top) : 9999,
      titleWidth: title ? Math.round(title.getBoundingClientRect().width) : 0,
      titleFont: title ? parseFloat(getComputedStyle(title).fontSize) : 0,
    };
  })()`);

  await evalJs(`(() => {
    const isVis = (el) => {
      if (!el || el.offsetParent === null) return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && r.top > 0;
    };
    const item = Array.from(document.querySelectorAll(
      '#mainView .room-sub-row [data-room-thread], #mainView [data-room-thread], #mainView [data-thread-id], #mainView .room-thread-btn, #mainView .mob-thread-row'
    )).find(isVis);
    if (item) item.click();
  })()`);
  await sleep(340);
  await checkOverflow('390-light-thread-detail');
  await saveShot('v2-10-390-light-thread-detail.png');
  await auditMinHtmlFont('thread-detail');
  const threadDetailBase = await evalJs(`(() => {
    const isVis = (el) => {
      if (!el || el.offsetParent === null) return false;
      const st = getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    };
    const main = document.getElementById('mainView');
    const roomMain = document.querySelector('#mainView .room-shell[data-mob-room="detail"] .room-main, #mainView .room-main');
    const roomMainOv = roomMain ? getComputedStyle(roomMain).overflowY : '';
    const roomMainNotClipped = Boolean(roomMain && (roomMainOv !== 'hidden' || roomMain.scrollHeight <= roomMain.clientHeight + 8));
    const back = Array.from(document.querySelectorAll('#mainView button')).find(
      (b) => isVis(b) && (b.id === 'btnMobRoomBack' || b.textContent.includes('목록'))
    );
    const composer = Array.from(document.querySelectorAll('#mainView textarea')).find(isVis) || null;
    const composerWrap = document.querySelector('#mainView .room-composer-wrap');
    const nav = document.getElementById('mobBottomNav');
    const compRect = composerWrap ? composerWrap.getBoundingClientRect() : null;
    const navRect = nav ? nav.getBoundingClientRect() : null;
    const heading = document.querySelector('#mainView .room-head .room-title, #mainView .room-title');
    const headingScrollW = heading ? Math.round(heading.scrollWidth) : 0;
    const headingClientW = heading ? Math.round(heading.clientWidth) : 0;
    const headingNotClipped = Boolean(heading && headingClientW > 0 && headingScrollW <= headingClientW + 2);
    const scrollable = Boolean(main && main.scrollHeight > main.clientHeight + 40);
    return {
      hasBackBtn: Boolean(back),
      hasComposer: Boolean(composer),
      composerFont: composer ? parseFloat(getComputedStyle(composer).fontSize) : 0,
      headingScrollW,
      headingClientW,
      headingNotClipped,
      bodyScrollLocked: document.body.classList.contains('mob-scroll-lock'),
      roomMainNotClipped,
      roomMainOverflowY: roomMainOv,
      roomMainScrollH: roomMain ? roomMain.scrollHeight : 0,
      roomMainClientH: roomMain ? roomMain.clientHeight : 0,
      composerBottom: compRect ? Math.round(compRect.bottom) : 9999,
      navTop: navRect ? Math.round(navRect.top) : 0,
      composerClearsNav: Boolean(compRect && navRect && compRect.bottom <= navRect.top + 4),
      scrollable,
      scrollBefore: main ? Math.round(main.scrollTop) : 0,
      swipeStartY: 560,
    };
  })()`);
  let threadScrollAfter = threadDetailBase.scrollBefore;
  if (threadDetailBase.scrollable) {
    await touchSwipe(195, threadDetailBase.swipeStartY, 160, 10);
    await sleep(220);
    threadScrollAfter = await evalJs(`(() => {
      const main = document.getElementById('mainView');
      return main ? Math.round(main.scrollTop) : 0;
    })()`);
  }
  const threadComposerAtBottom = await evalJs(`(() => {
    const main = document.getElementById('mainView');
    if (main) main.scrollTop = main.scrollHeight;
    const composerWrap = document.querySelector('#mainView .room-composer-wrap');
    const nav = document.getElementById('mobBottomNav');
    const compRect = composerWrap ? composerWrap.getBoundingClientRect() : null;
    const navRect = nav ? nav.getBoundingClientRect() : null;
    if (main) main.scrollTop = 0;
    return {
      composerBottom: compRect ? Math.round(compRect.bottom) : 9999,
      navTop: navRect ? Math.round(navRect.top) : 0,
      composerClearsNav: Boolean(compRect && navRect && compRect.bottom <= navRect.top + 4),
    };
  })()`);
  metrics.threadDetail = {
    ...threadDetailBase,
    ...threadComposerAtBottom,
    scrollAfter: threadScrollAfter,
    scrollDelta: threadScrollAfter - threadDetailBase.scrollBefore,
  };

  // -------------------------------------------------------------------------
  // Tab 6: Devices Cards Default + Connect Modal Scrollability (Dark)
  // -------------------------------------------------------------------------
  await setTheme('dark');
  await goTab('devices');
  await checkOverflow('390-dark-devices');
  await saveShot('v2-11-390-dark-devices.png');
  await auditMinHtmlFont('devices');
  metrics.devices = await evalJs(`(() => {
    const isVis = (el) => {
      if (!el || el.offsetParent === null) return false;
      const st = getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && r.top > 0;
    };
    const cards = Array.from(document.querySelectorAll('#mainView .mob-dev-card, #mainView .dev-card, #mainView [data-dev-card], #mainView [data-mob-dev-card]')).filter(isVis);
    const card = cards[0] || null;
    const title = card ? card.querySelector('.mob-dev-card-title, .mob-dev-card-name, .dev-card-title, .mob-dev-card-head b, h3, h4, strong, b') : null;
    const offlineBtns = Array.from(document.querySelectorAll('#mainView button')).filter((b) => {
      if (!b || b.offsetParent === null) return false;
      const st = getComputedStyle(b);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = b.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && b.textContent.includes('오프라인');
    });
    const fab = document.getElementById('mobFab');
    const fabSt = fab ? getComputedStyle(fab) : null;
    const fabRect = fab ? fab.getBoundingClientRect() : null;
    const fabVisibleAfterUnwind = Boolean(
      fab && !fab.hidden && !fab.classList.contains('is-hidden') &&
      fabSt && fabSt.display !== 'none' && fabSt.visibility !== 'hidden' &&
      fabRect && fabRect.width >= 44 && fabRect.height >= 44
    );
    const bodyScrollLocked = document.body.classList.contains('mob-scroll-lock');
    return {
      hasReadableCard: Boolean(card),
      visibleCount: cards.length,
      firstCardTop: card ? Math.round(card.getBoundingClientRect().top) : 9999,
      titleFont: title ? parseFloat(getComputedStyle(title).fontSize) : 0,
      offlineToggleCount: offlineBtns.length,
      fabVisibleAfterUnwind,
      fabWidth: fabRect ? Math.round(fabRect.width) : 0,
      fabHeight: fabRect ? Math.round(fabRect.height) : 0,
      fabHasHiddenClass: Boolean(fab && fab.classList.contains('is-hidden')),
      bodyScrollLocked,
    };
  })()`);

  // Open Connect Modal (#btnAddDevice), verify #modalForm flex + .modal-body scrollable, close cleanly
  await evalJs(`document.getElementById('btnAddDevice')?.click()`);
  await sleep(300);
  await checkOverflow('390-dark-connect-modal');
  await saveShot('v2-12-390-dark-connect.png');
  metrics.modalScroll = await evalJs(`(() => {
    const backdrop = document.getElementById('modalBackdrop');
    const form = document.getElementById('modalForm');
    const body = backdrop ? backdrop.querySelector('.modal-body') : null;
    const modalOpen = Boolean(backdrop && !backdrop.hidden && getComputedStyle(backdrop).display !== 'none');
    const formDisplay = form ? getComputedStyle(form).display : '';
    const formMinH = form ? getComputedStyle(form).minHeight : '';
    const bodyOverflowY = body ? getComputedStyle(body).overflowY : '';
    return {
      modalOpen,
      formDisplay,
      formMinH,
      bodyOverflowY,
      bodyScrollable: bodyOverflowY === 'auto' || bodyOverflowY === 'scroll',
    };
  })()`);
  await evalJs(`document.getElementById('btnCloseModal')?.click() || window.MobLayerStack?.closeTopLayer?.()`);
  await sleep(200);

  // Switch Devices to Topology pane and verify #topoViewport touch-action is pan-y (not none)
  await evalJs(`document.querySelector('#mainView [data-mob-dev-pane="topo"]')?.click()`);
  await sleep(320);
  await checkOverflow('390-dark-devices-topo');
  metrics.devicesTopo = await evalJs(`(() => {
    const vp = document.getElementById('topoViewport');
    const box = document.getElementById('topoBox');
    const ta = vp ? getComputedStyle(vp).touchAction : '';
    return {
      found: Boolean(vp && vp.offsetParent !== null),
      fullscreen: Boolean(box && box.classList.contains('mob-fullscreen')),
      touchAction: ta,
      isPanY: ta.includes('pan-y') && ta !== 'none',
      hasActualBtn: Boolean(document.getElementById('btnMobTopoActual')),
    };
  })()`);
  await evalJs(`document.querySelector('#mainView [data-mob-dev-pane="cards"]')?.click()`);
  await sleep(220);

  // -------------------------------------------------------------------------
  // 3. Landscape 844x390 + Tablet 768x1024
  // -------------------------------------------------------------------------
  await goTab('portfolio');
  await setViewport({ width: 844, height: 390, deviceScaleFactor: 2, mobile: true });
  await sleep(160);
  await checkOverflow('844x390-landscape');
  await saveShot('v2-13-844x390-landscape.png');

  await setViewport({ width: 768, height: 1024, deviceScaleFactor: 2, mobile: true });
  await sleep(160);
  await checkOverflow('768x1024-tablet');

  // -------------------------------------------------------------------------
  // 4. --strict-v2 Real-Phone Ergonomics Assertions
  // -------------------------------------------------------------------------
  if (strictV2) {
    assert(shellMetrics.folderTabsHidden, 'No double-nav: #folderTabs display === "none" on mobile 390x844');
    assert(shellMetrics.mobNavVisible, '#mobBottomNav visible >=48px on mobile');
    assert(shellMetrics.fabPresent && !shellMetrics.fabOverlapsMain, `#mobFab >=44x44 and NEVER overlaps #mainView (present=${shellMetrics.fabPresent}, overlaps=${shellMetrics.fabOverlapsMain})`);

    assert(
      metrics.portfolio.firstCardTop > 50 && metrics.portfolio.firstCardTop <= 310,
      `Portfolio visible first project card 50<top<=310px (got ${metrics.portfolio.firstCardTop}px)`
    );
    assert(
      metrics.wbs.firstRowTop > 50 && metrics.wbs.firstRowTop <= 300,
      `WBS visible first milestone row 50<top<=300px (got ${metrics.wbs.firstRowTop}px)`
    );
    assert(
      metrics.wbsCalendar.hasGrid && metrics.wbsCalendar.cellCount >= 7 && metrics.wbsCalendar.hasAgenda,
      `WBS Calendar mounts grid (>=7 cells) & agenda on tap (grid=${metrics.wbsCalendar.hasGrid}, cells=${metrics.wbsCalendar.cellCount}, agenda=${metrics.wbsCalendar.hasAgenda})`
    );
    assert(
      metrics.tasks.firstCardTop > 50 && metrics.tasks.firstCardTop <= 320,
      `Tasks visible first Kanban card 50<top<=320px (got ${metrics.tasks.firstCardTop}px)`
    );
    assert(
      metrics.tasks.titleWidth >= 230,
      `Kanban card title readable width >=230px (got ${metrics.tasks.titleWidth}px)`
    );
    assert(
      metrics.tasks.titleFont >= 14,
      `Kanban card title computed font-size >=14px (got ${metrics.tasks.titleFont}px)`
    );
    assert(
      metrics.tasks.pulseHeight <= 48 && !metrics.tasks.pulseHasVScroll,
      `Tasks .live-strip height <=48px with zero vertical scrollbar (h=${metrics.tasks.pulseHeight}px, vScroll=${metrics.tasks.pulseHasVScroll})`
    );
    assert(
      metrics.scrollRetention.scrollable && metrics.scrollRetention.afterRefresh >= 100,
      `Scroll retention keeps #mainView.scrollTop >=100 after refreshAll() (scrollable=${metrics.scrollRetention.scrollable}, before=${metrics.scrollRetention.beforeRefresh}, after=${metrics.scrollRetention.afterRefresh})`
    );
    assert(
      metrics.areas.firstCardTop > 50 && metrics.areas.firstCardTop <= 320,
      `Areas visible first card 50<top<=320px (got ${metrics.areas.firstCardTop}px)`
    );
    assert(
      metrics.inflight.firstPrTop > 50 && metrics.inflight.firstPrTop <= 340,
      `Inflight visible first PR card 50<top<=340px (got ${metrics.inflight.firstPrTop}px)`
    );
    assert(
      metrics.inflight.titleVisible && metrics.inflight.titleTextLen >= 8 && metrics.inflight.titleFontSize >= 14,
      `Inflight first PR card renders visible title (len>=8, font>=14px; vis=${metrics.inflight.titleVisible}, len=${metrics.inflight.titleTextLen}, font=${metrics.inflight.titleFontSize}px)`
    );
    assert(
      metrics.inflight.pillCount > 0 && metrics.inflight.maxPillH > 0 && metrics.inflight.maxPillH <= 48,
      `Inflight stage pills single-line <=48px (count=${metrics.inflight.pillCount}, maxH=${metrics.inflight.maxPillH}px)`
    );
    assert(
      metrics.threadsDarkContrast.found && metrics.threadsDarkContrast.minRatio >= 4.5,
      `Dark-mode active channel chip contrast >=4.5:1 (found=${metrics.threadsDarkContrast.found}, ratio=${metrics.threadsDarkContrast.minRatio}:1)`
    );
    assert(
      metrics.threadsList.firstThreadTop > 50 && metrics.threadsList.firstThreadTop <= 300,
      `Threads visible first row 50<top<=300px (got ${metrics.threadsList.firstThreadTop}px)`
    );
    assert(
      metrics.threadsList.titleWidth >= 220,
      `Thread row readable title width >=220px (got ${metrics.threadsList.titleWidth}px)`
    );
    assert(
      metrics.threadDetail.hasBackBtn && metrics.threadDetail.hasComposer && metrics.threadDetail.composerFont >= 16,
      `Threads tap opens Master-Detail with Back button & >=16px composer (back=${metrics.threadDetail.hasBackBtn}, composer=${metrics.threadDetail.hasComposer}, font=${metrics.threadDetail.composerFont}px)`
    );
    assert(
      metrics.threadDetail.headingNotClipped,
      `Thread detail conversation heading wraps with zero horizontal clipping (scrollW=${metrics.threadDetail.headingScrollW}px, clientW=${metrics.threadDetail.headingClientW}px)`
    );
    assert(
      metrics.devices.hasReadableCard && metrics.devices.firstCardTop > 50 && metrics.devices.firstCardTop <= 320 && metrics.devices.titleFont >= 14,
      `Devices defaults to readable mobile cards 50<top<=320px & title>=14px (card=${metrics.devices.hasReadableCard}, top=${metrics.devices.firstCardTop}px, font=${metrics.devices.titleFont}px)`
    );
    assert(
      metrics.devices.fabVisibleAfterUnwind && !metrics.devices.fabHasHiddenClass && !metrics.devices.bodyScrollLocked,
      `Navigating from Thread Detail to Devices unwinds room-detail layer: #mobFab visible >=44x44 & body unlocked (vis=${metrics.devices.fabVisibleAfterUnwind}, ${metrics.devices.fabWidth}x${metrics.devices.fabHeight}, hiddenCls=${metrics.devices.fabHasHiddenClass}, locked=${metrics.devices.bodyScrollLocked})`
    );
    assert(
      metrics.devices.offlineToggleCount <= 1,
      `Devices has at most 1 visible offline toggle (got ${metrics.devices.offlineToggleCount})`
    );
    assert(
      metrics.modalScroll.modalOpen && metrics.modalScroll.formDisplay === 'flex' && metrics.modalScroll.bodyScrollable,
      `Connect modal #modalForm display==="flex" & .modal-body scrollable (open=${metrics.modalScroll.modalOpen}, display=${metrics.modalScroll.formDisplay}, overflowY=${metrics.modalScroll.bodyOverflowY})`
    );
    // Fix 7: Real CDP touch-swipe scroll, zero-clipping, inspector height, topology touch-action, & min-font guards
    assert(
      metrics.wbsScroll.wrapNotClipped && metrics.wbsScroll.leftNotClipped && (!metrics.wbsScroll.scrollable || metrics.wbsScroll.delta > 30),
      `WBS Tree unclipped & finger-swipe scrolls #mainView (wrapOk=${metrics.wbsScroll.wrapNotClipped}, leftOk=${metrics.wbsScroll.leftNotClipped}, scrollable=${metrics.wbsScroll.scrollable}, delta=${metrics.wbsScroll.delta}px)`
    );
    assert(
      metrics.wbsCalendar.calWrapNotClipped,
      `WBS Calendar .cal-wrap is not vertically clipped (overflowY=${metrics.wbsCalendar.calWrapOverflowY}, scrollH=${metrics.wbsCalendar.calWrapScrollH}, clientH=${metrics.wbsCalendar.calWrapClientH})`
    );
    assert(
      metrics.areasGitSwipe.scrollTopOnEnter === 0 && (!metrics.areasGitSwipe.scrollable || metrics.areasGitSwipe.delta > 30),
      `Areas Git Graph starts at scrollTop=0 & 1-finger swipe inside ${metrics.areasGitSwipe.targetId || 'svg-vp'} scrolls #mainView (enter=${metrics.areasGitSwipe.scrollTopOnEnter}, scrollable=${metrics.areasGitSwipe.scrollable}, delta=${metrics.areasGitSwipe.delta}px)`
    );
    assert(
      !metrics.threadDetail.bodyScrollLocked && metrics.threadDetail.roomMainNotClipped && metrics.threadDetail.composerClearsNav && (!metrics.threadDetail.scrollable || metrics.threadDetail.scrollDelta > 20),
      `Thread Detail unlocks body, unclips .room-main, clears #mobBottomNav & finger-swipes (locked=${metrics.threadDetail.bodyScrollLocked}, unclipped=${metrics.threadDetail.roomMainNotClipped}, compBot=${metrics.threadDetail.composerBottom}<=navTop=${metrics.threadDetail.navTop}, delta=${metrics.threadDetail.scrollDelta}px)`
    );
    assert(
      metrics.inspectorSheet.found && metrics.inspectorSheet.bodyHeight >= 380 && (!metrics.inspectorSheet.scrollable || metrics.inspectorSheet.delta > 20),
      `Inspector #inspBody visible height >=380px & finger-swipe scrolls when tall (h=${metrics.inspectorSheet.bodyHeight}px, scrollable=${metrics.inspectorSheet.scrollable}, delta=${metrics.inspectorSheet.delta}px)`
    );
    assert(
      metrics.devicesTopo.found && !metrics.devicesTopo.fullscreen && metrics.devicesTopo.isPanY,
      `Devices Topology non-fullscreen #topoViewport touch-action allows pan-y (found=${metrics.devicesTopo.found}, touchAction=${metrics.devicesTopo.touchAction})`
    );
    assert(
      tinyFontViolations.length === 0,
      `Zero visible mobile HTML text nodes <11.5px across all 8 views (found=${tinyFontViolations.length}${tinyFontViolations.length ? ': ' + JSON.stringify(tinyFontViolations.slice(0, 4)) : ''})`
    );
    if (shotsDir) {
      assert(screenshotsSaved.length === 14, `Captured all 14 screenshots (got ${screenshotsSaved.length})`);
    }
  }

  metrics.tinyFontViolationsCount = tinyFontViolations.length;
  metrics.tinyFontViolationsSample = tinyFontViolations.slice(0, 10);

  const ok =
    consoleErrors.length === 0 &&
    pageErrors.length === 0 &&
    failedRequests.length === 0 &&
    overflowIssues.length === 0 &&
    assertionFailures.length === 0;

  const summary = {
    ok,
    strict_v2: strictV2,
    assertions_count: assertions.length,
    assertion_failures: assertionFailures,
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
