#!/usr/bin/env node
// Zero-dependency Headless Chrome CDP Mobile UI/UX probe for peers-team (MOB-00..MOB-R10).
// Verifies console errors == 0, page errors == 0, HTTP >= 400 == 0, read-only DB safety,
// 6-viewport matrix (360x800, 390x844, 430x932, 844x390 landscape, 768x1024, 1440x900),
// Light & Dark themes, strict 10-round mobile UX assertions (--strict-mobile, --wave1-only),
// optional visual QA screenshots (--screenshots-dir <dir>),
// and graceful CDP Browser.close + newly-created-only macOS code_sign_clone cleanup.

import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

function parseArgs(argv) {
  let targetUrl = '';
  let strictMobile = false;
  let wave1Only = false;
  let screenshotsDir = '';

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--strict-mobile') {
      strictMobile = true;
    } else if (arg === '--wave1-only') {
      wave1Only = true;
    } else if (arg === '--screenshots-dir') {
      const next = argv[i + 1];
      if (!next || next.startsWith('--')) {
        console.error('Error: --screenshots-dir requires a directory path');
        process.exit(2);
      }
      screenshotsDir = next;
      i++;
    } else if (arg.startsWith('--screenshots-dir=')) {
      screenshotsDir = arg.slice('--screenshots-dir='.length);
      if (!screenshotsDir) {
        console.error('Error: --screenshots-dir requires a non-empty directory path');
        process.exit(2);
      }
    } else if (arg.startsWith('--')) {
      console.error(`Unknown option: ${arg}`);
      process.exit(2);
    } else if (!targetUrl) {
      targetUrl = arg;
    } else {
      console.error(`Unexpected positional argument: ${arg}`);
      process.exit(2);
    }
  }

  return { targetUrl, strictMobile, wave1Only, screenshotsDir };
}

const { targetUrl, strictMobile, wave1Only, screenshotsDir } = parseArgs(process.argv.slice(2));
if (!targetUrl) {
  console.error(
    'Usage: node scripts/mobile_ux_chrome_probe.mjs <http://127.0.0.1:PORT> [--strict-mobile] [--wave1-only] [--screenshots-dir <dir>]'
  );
  process.exit(2);
}

if (screenshotsDir) {
  mkdirSync(screenshotsDir, { recursive: true });
}

const chromeBin =
  process.env.CHROME_BIN ||
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const debugPort = 25222 + Math.floor(Math.random() * 4000);
const userDataDir = mkdtempSync(join(tmpdir(), 'peers-mob-gate-chrome-'));
const cloneDir = join(dirname(tmpdir().replace(/\/+$/, '')), 'X', 'com.google.Chrome.code_sign_clone');
const preExistingClones = new Set(
  existsSync(cloneDir) ? readdirSync(cloneDir).filter((n) => n.startsWith('code_sign_clone.')) : []
);

const chrome = spawn(
  chromeBin,
  [
    '--headless=new',
    '--disable-gpu',
    '--no-first-run',
    '--no-default-browser-check',
    `--remote-debugging-port=${debugPort}`,
    `--user-data-dir=${userDataDir}`,
    'about:blank',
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
      if (!name.startsWith('code_sign_clone.')) continue;
      if (preExistingClones.has(name)) continue;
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
      const timer = setTimeout(() => {
        try { chrome.kill('SIGTERM'); } catch {}
        setTimeout(() => {
          try { if (chrome.exitCode === null) chrome.kill('SIGKILL'); } catch {}
          resolve();
        }, 600);
      }, 1500);
      chrome.once('exit', () => { clearTimeout(timer); resolve(); });
    });
  }
  cleanup();
}

process.on('exit', cleanup);
process.on('SIGINT', () => { cleanup(); process.exit(130); });
process.on('SIGTERM', () => { cleanup(); process.exit(143); });

async function waitForWsUrl() {
  const deadline = Date.now() + 12000;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`http://127.0.0.1:${debugPort}/json/list`);
      if (res.ok) {
        const list = await res.json();
        const page = list.find((t) => t.type === 'page' && t.webSocketDebuggerUrl);
        if (page) return page.webSocketDebuggerUrl;
      }
    } catch {}
    await sleep(150);
  }
  throw new Error(`Chrome CDP failed to start on port ${debugPort}: ${chromeStderr.slice(-300)}`);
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

  ws.addEventListener('message', (ev) => {
    const msg = JSON.parse(ev.data.toString());
    if (msg.id && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) reject(new Error(msg.error.message || JSON.stringify(msg.error)));
      else resolve(msg.result);
      return;
    }
    if (msg.method === 'Runtime.consoleAPICalled' && msg.params?.type === 'error') {
      consoleErrors.push((msg.params.args || []).map((a) => a.value ?? a.description ?? '').join(' '));
    } else if (msg.method === 'Runtime.exceptionThrown') {
      const ex = msg.params?.exceptionDetails;
      pageErrors.push(`${ex?.text || 'exception'}: ${ex?.exception?.description || ''}`);
    } else if (msg.method === 'Network.responseReceived') {
      const status = msg.params?.response?.status || 0;
      const url = msg.params?.response?.url || '';
      if (status >= 400 && !url.includes('favicon')) {
        failedRequests.push(`${status} ${url}`);
      }
    } else if (msg.method === 'Network.loadingFailed') {
      const err = msg.params?.errorText || 'load failed';
      const reqType = msg.params?.type || '';
      if (err !== 'net::ERR_ABORTED' && reqType !== 'EventSource') {
        failedRequests.push(`LOAD_FAIL(${reqType}): ${err}`);
      }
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

  await send('Page.enable');
  await send('Runtime.enable');
  await send('Network.enable');

  const viewportsChecked = [];
  const overflowIssues = [];
  const checksPassed = [];
  const assertions = [];
  const assertionFailures = [];
  const contrastSamples = [];
  const screenshotsSaved = [];

  function assert(cond, msg) {
    if (cond) {
      assertions.push(msg);
    } else {
      assertionFailures.push(msg);
    }
  }

  async function setViewport({ name, width, height, deviceScaleFactor, mobile }) {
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
    await sleep(220);
    if (name && !viewportsChecked.includes(name)) {
      viewportsChecked.push(name);
    }
  }

  async function setTheme(theme) {
    await evalJs(`(() => {
      const cur = document.documentElement.getAttribute('data-theme') || 'light';
      if (cur !== ${JSON.stringify(theme)}) {
        const btn = document.getElementById('btnThemeToggle');
        if (btn) btn.click();
        if ((document.documentElement.getAttribute('data-theme') || 'light') !== ${JSON.stringify(theme)}) {
          document.documentElement.setAttribute('data-theme', ${JSON.stringify(theme)});
        }
      }
    })()`);
    await sleep(140);
  }

  async function openInspectorAllView(listKind, labelText, waitMs = 220) {
    const wentHome = await evalJs(`(() => {
      const btn =
        document.querySelector('.folder-tab[data-tab="portfolio"]') ||
        document.querySelector('#mobBottomNav [data-mob-tab="portfolio"]') ||
        document.querySelector('[data-tab="portfolio"]');
      if (!btn) return false;
      btn.click();
      return true;
    })()`);
    if (!wentHome) return false;
    await sleep(180);
    const opened = await evalJs(`(async () => {
      const card =
        document.querySelector('#mainView .pf-card .pf-title') ||
        document.querySelector('#mainView .pf-card') ||
        document.querySelector('#mainView [data-project-id]');
      if (!card) return false;
      card.click();
      await new Promise((r) => setTimeout(r, 220));
      const allBtn =
        document.querySelector('#rightInspector button[data-list="${listKind}"]') ||
        Array.from(document.querySelectorAll('#rightInspector button, button')).find(
          (b) => (b.textContent || '').includes(${JSON.stringify(labelText)})
        );
      if (!allBtn) return false;
      allBtn.click();
      await new Promise((r) => setTimeout(r, 120));
      const insp = document.getElementById('rightInspector');
      if (insp && insp.classList.contains('mob-open')) {
        document.getElementById('btnMobCloseInsp')?.click();
      }
      return true;
    })()`);
    await sleep(waitMs);
    return Boolean(opened);
  }

  async function switchTab(tab, waitMs = 180) {
    if (tab === 'areas') return openInspectorAllView('area', '영역 모두 보기', waitMs);
    if (tab === 'inflight') return openInspectorAllView('pr', 'PR 모두 보기', waitMs);
    const clicked = await evalJs(`(() => {
      const btn =
        document.querySelector('.folder-tab[data-tab="${tab}"]') ||
        document.querySelector('#mobBottomNav [data-mob-tab="${tab}"]') ||
        document.querySelector('[data-tab="${tab}"]');
      if (!btn) return false;
      btn.click();
      return true;
    })()`);
    await sleep(waitMs);
    return Boolean(clicked);
  }

  async function pressEscape(waitMs = 160) {
    await send('Input.dispatchKeyEvent', {
      type: 'rawKeyDown',
      key: 'Escape',
      code: 'Escape',
      windowsVirtualKeyCode: 27,
      nativeVirtualKeyCode: 27,
    });
    await send('Input.dispatchKeyEvent', {
      type: 'keyUp',
      key: 'Escape',
      code: 'Escape',
      windowsVirtualKeyCode: 27,
      nativeVirtualKeyCode: 27,
    });
    await sleep(waitMs);
  }

  async function checkOverflow(label, enforce = true) {
    const ov = await evalJs(`(() => {
      const page = Math.round(document.documentElement.scrollWidth - document.documentElement.clientWidth);
      let modal = 0;
      const mb = document.getElementById('modalBackdrop');
      if (mb && !mb.hidden) {
        const m = mb.querySelector('.modal-card, .modal');
        if (m) modal = Math.max(modal, Math.round(m.scrollWidth - m.clientWidth));
      }
      const cmd = document.getElementById('cmdBackdrop');
      if (cmd && !cmd.hidden) {
        const d = cmd.querySelector('.cmd-dialog');
        if (d) modal = Math.max(modal, Math.round(d.scrollWidth - d.clientWidth));
      }
      return { page, modal };
    })()`);
    if (enforce && (ov.page > 2 || ov.modal > 2)) {
      overflowIssues.push({ label, ...ov });
    }
    checksPassed.push({ label, ...ov });
    return ov;
  }

  async function saveScreenshot(filename) {
    if (!screenshotsDir) return;
    const res = await send('Page.captureScreenshot', { format: 'png' });
    const outPath = join(screenshotsDir, filename);
    writeFileSync(outPath, Buffer.from(res.data, 'base64'));
    screenshotsSaved.push(filename);
  }

  async function assertClosedModals(label) {
    const st = await evalJs(`(() => {
      const mb = document.getElementById('modalBackdrop');
      const cb = document.getElementById('cmdBackdrop');
      return {
        modalHidden: Boolean(mb && mb.hidden),
        modalDisplay: mb ? getComputedStyle(mb).display : 'missing',
        cmdHidden: Boolean(cb && cb.hidden),
        cmdDisplay: cb ? getComputedStyle(cb).display : 'missing',
      };
    })()`);
    assert(
      st.modalHidden && st.modalDisplay === 'none' && st.cmdHidden && st.cmdDisplay === 'none',
      `${label}: closed #modalBackdrop/#cmdBackdrop have display:none (modal=${st.modalDisplay}, cmd=${st.cmdDisplay})`
    );
    return st;
  }

  async function sampleContrast(themeLabel) {
    const samples = await evalJs(`(() => {
      const fallbackBg = ${JSON.stringify(themeLabel)} === 'dark' ? [11, 17, 32] : [255, 255, 255];

      function parseRgba(str) {
        if (!str || str === 'transparent') return [0, 0, 0, 0];
        const m = str.match(/rgba?\\(\\s*([\\d.]+)[,\\s]+([\\d.]+)[,\\s]+([\\d.]+)(?:[,\\/\\s]+([\\d.]+))?\\s*\\)/i);
        if (!m) return [0, 0, 0, 0];
        return [parseFloat(m[1]), parseFloat(m[2]), parseFloat(m[3]), m[4] === undefined ? 1 : parseFloat(m[4])];
      }

      function composite(fg, bg) {
        const a = fg[3];
        if (a >= 1) return [fg[0], fg[1], fg[2]];
        return [
          fg[0] * a + bg[0] * (1 - a),
          fg[1] * a + bg[1] * (1 - a),
          fg[2] * a + bg[2] * (1 - a),
        ];
      }

      function resolveEffectiveBg(el) {
        const layers = [];
        let cur = el;
        while (cur && cur.nodeType === 1) {
          const rgba = parseRgba(getComputedStyle(cur).backgroundColor);
          if (rgba[3] > 0) layers.push(rgba);
          if (rgba[3] >= 0.999) break;
          cur = cur.parentElement;
        }
        let rgb = fallbackBg.slice();
        for (let i = layers.length - 1; i >= 0; i--) {
          rgb = composite(layers[i], rgb);
        }
        return rgb;
      }

      function relLum([r, g, b]) {
        const lin = [r, g, b].map((v) => {
          const s = v / 255;
          return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
        });
        return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
      }

      function contrastRatio(fgRgb, bgRgb) {
        const l1 = relLum(fgRgb);
        const l2 = relLum(bgRgb);
        return Number(((Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05)).toFixed(2));
      }

      function measure(name, el) {
        if (!el) return null;
        const cs = getComputedStyle(el);
        const bgRgb = resolveEffectiveBg(el);
        const fgRgba = parseRgba(cs.color);
        const fgRgb = composite(fgRgba, bgRgb);
        return {
          theme: ${JSON.stringify(themeLabel)},
          name,
          fg: cs.color,
          bg: 'rgb(' + bgRgb.map((n) => Math.round(n)).join(', ') + ')',
          ratio: contrastRatio(fgRgb, bgRgb),
        };
      }

      const out = [];
      const navActive = document.querySelector('#mobBottomNav .mob-nav-btn[aria-current="page"]')
        || document.querySelector('#mobBottomNav .mob-nav-btn.active');
      const navInactive = document.querySelector('#mobBottomNav .mob-nav-btn:not([aria-current="page"])');
      const sheetText = document.querySelector('#mobSidebarDrawer .mob-drawer-head b')
        || document.querySelector('#mobInboxSheet .mob-sheet-head h3')
        || document.querySelector('.mob-sheet.open .mob-sheet-row')
        || document.querySelector('#rightInspector .insp-head');
      const mainText = document.querySelector('#mainView .task-title')
        || document.querySelector('#mainView .pf-title')
        || document.querySelector('#mainView h2, #mainView h3')
        || document.getElementById('mainView');

      for (const [name, el] of [
        ['mob-nav-active', navActive],
        ['mob-nav-inactive', navInactive],
        ['mob-sheet-text', sheetText],
        ['main-primary-text', mainText],
      ]) {
        const m = measure(name, el);
        if (m) out.push(m);
      }
      return out;
    })()`);
    for (const s of samples || []) {
      contrastSamples.push(s);
    }
    return samples || [];
  }

  async function auditVisibleInputs(contextLabel) {
    return evalJs(`(() => {
      const els = Array.from(document.querySelectorAll(
        'input:not([type=hidden]):not([type=checkbox]):not([type=radio]):not([type=range]):not([type=file]), textarea, select'
      )).filter((el) => {
        const cs = getComputedStyle(el);
        if (cs.display === 'none' || cs.visibility === 'hidden' || parseFloat(cs.opacity) === 0) return false;
        const r = el.getBoundingClientRect();
        return r.width > 4 && r.height > 4;
      });
      const offenders = [];
      let minFont = 16;
      for (const el of els) {
        const fs = parseFloat(getComputedStyle(el).fontSize) || 16;
        if (fs < minFont) minFont = fs;
        if (fs < 16) {
          offenders.push({
            context: ${JSON.stringify(contextLabel)},
            tag: el.tagName.toLowerCase(),
            id: el.id || '',
            fontSize: fs,
          });
        }
      }
      return { count: els.length, minFont, offenders };
    })()`);
  }

  try {
    // -------------------------------------------------------------------------
    // 1. Desktop 1440x900 (Light + Dark) — non-regression baseline
    // -------------------------------------------------------------------------
    await setViewport({ name: '1440x900', width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
    await send('Page.navigate', { url: targetUrl });
    await sleep(600);
    await evalJs(`(async () => {
      const t0 = Date.now();
      while (Date.now() - t0 < 5000) {
        const chip = document.getElementById('topApiTxt');
        const main = document.getElementById('mainView');
        if (chip && !chip.textContent.includes('확인 중') && main && (main.innerText || '').trim().length > 10) break;
        await new Promise((r) => setTimeout(r, 100));
      }
    })()`);
    await sleep(250);

    await setTheme('light');
    await switchTab('portfolio');
    await checkOverflow('1440-light-portfolio', true);
    await saveScreenshot('mob-1440-desktop.png');

    if (strictMobile) {
      const desktopShell = await evalJs(`(() => {
        const ft = document.getElementById('folderTabs');
        const ftCs = ft ? getComputedStyle(ft) : null;
        const tabs = Array.from(document.querySelectorAll('#folderTabs .folder-tab')).map((el) => {
          const clone = el.cloneNode(true);
          clone.querySelectorAll('.ft-badge, .ft-num, .sr-only').forEach((n) => n.remove());
          return (clone.textContent || '').replace(/\\s+/g, ' ').trim();
        });
        const nav = document.getElementById('mobBottomNav');
        const navCs = nav ? getComputedStyle(nav) : null;
        const navRect = nav ? nav.getBoundingClientRect() : null;
        return {
          tabsVisible: Boolean(ft && ftCs && ftCs.display !== 'none'),
          tabs,
          hasIconRail: Boolean(document.getElementById('iconRail')),
          hasOpsToolsMenu: Boolean(document.getElementById('opsToolsMenu')),
          hasMobMoreTab: document.querySelectorAll('[data-mob-more-tab]').length > 0,
          mobNavHidden: !nav || !navCs || navCs.display === 'none' || !navRect || navRect.height === 0,
        };
      })()`);
      assert(desktopShell.tabsVisible, 'Desktop 1440x900: #folderTabs visible');
      assert(
        JSON.stringify(desktopShell.tabs) === JSON.stringify(['홈', '목표·일정', '할일', '결정', '팀']),
        `Desktop 1440x900: 5-tab top bar [홈, 목표·일정, 할일, 결정, 팀] (got ${JSON.stringify(desktopShell.tabs)})`
      );
      assert(!desktopShell.hasIconRail, 'Desktop 1440x900: removed #iconRail absent');
      assert(!desktopShell.hasOpsToolsMenu, 'Desktop 1440x900: removed #opsToolsMenu absent');
      assert(!desktopShell.hasMobMoreTab, 'Desktop 1440x900: removed [data-mob-more-tab] absent');
      assert(desktopShell.mobNavHidden, 'Desktop 1440x900: #mobBottomNav hidden');

      // Decisions 2-view contract check on desktop (확인할 일 / 대화)
      await switchTab('threads');
      const decModesDesk = await evalJs(`(() => {
        const btns = Array.from(document.querySelectorAll('#threadModeSwitch button[data-thmode]'));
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
      assert(
        JSON.stringify(decModesDesk.modes) === JSON.stringify(['inbox', 'room']) &&
        JSON.stringify(decModesDesk.labels) === JSON.stringify(['확인할 일', '대화']) &&
        decModesDesk.legacyCount === 0,
        `Desktop Decisions exposes strictly 2 views [확인할 일, 대화] (got ${JSON.stringify(decModesDesk)})`
      );
      await switchTab('portfolio');
    }

    await setTheme('dark');
    await checkOverflow('1440-dark-portfolio', true);
    await setTheme('light');

    // -------------------------------------------------------------------------
    // 2. Tablet 768x1024 (portrait, mobile: true, DPR 2)
    // -------------------------------------------------------------------------
    await setViewport({ name: '768x1024', width: 768, height: 1024, deviceScaleFactor: 2, mobile: true });
    for (const t of ['portfolio', 'wbs', 'tasks', 'threads', 'devices']) {
      await switchTab(t);
      await checkOverflow(`768-light-${t}`, strictMobile);
      if (t === 'portfolio') {
        if (strictMobile) {
          await assertClosedModals('Tablet 768x1024');
        }
        await saveScreenshot('mob-768-tablet.png');
      }
    }

    // -------------------------------------------------------------------------
    // 3. Mobile 390x844 (iPhone 14/15, Light + Dark, 5-tab + inspector all-views + sub-mode matrix)
    // -------------------------------------------------------------------------
    await setViewport({ name: '390x844', width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
    await setTheme('light');

    // 3a. 5 primary tabs + inspector-opened Areas / PR all-views in Light mode
    await switchTab('portfolio');
    await checkOverflow('390-light-portfolio', strictMobile);
    if (strictMobile) {
      await assertClosedModals('Mobile 390x844');
    }
    await saveScreenshot('mob-390-light-portfolio.png');

    // WBS: tree / timeline / calendar
    await switchTab('wbs');
    await checkOverflow('390-light-wbs', strictMobile);
    const wbsModes = await evalJs(`(() => {
      const segs = Array.from(document.querySelectorAll('#mobWbsSegSwitch [data-mob-wbs-seg]')).map((b) => b.dataset.mobWbsSeg);
      if (segs.length) return { kind: 'mob', modes: segs };
      const desk = Array.from(document.querySelectorAll('[data-wbsmode]')).map((b) => b.dataset.wbsmode);
      return { kind: 'desk', modes: desk };
    })()`);
    for (const mode of wbsModes.modes || []) {
      const sel = wbsModes.kind === 'mob'
        ? `#mobWbsSegSwitch [data-mob-wbs-seg="${mode}"]`
        : `[data-wbsmode="${mode}"]`;
      await evalJs(`document.querySelector(${JSON.stringify(sel)})?.click()`);
      await sleep(160);
      await checkOverflow(`390-light-wbs-${mode}`, strictMobile);
    }

    // Tasks: kanban / matrix (swimlane) / table
    await switchTab('tasks');
    for (const mode of ['kanban', 'matrix', 'table']) {
      await evalJs(`document.querySelector('[data-tmode="${mode}"]')?.click()`);
      await sleep(160);
      await checkOverflow(`390-light-tasks-${mode}`, strictMobile);
    }
    await evalJs(`document.querySelector('[data-tmode="kanban"]')?.click()`);
    await sleep(140);

    // Areas all-view (opened via Home -> project card -> inspector "영역 모두 보기"): map / baalda / table
    const areasOpenedMob = await switchTab('areas');
    if (strictMobile) {
      assert(areasOpenedMob, 'Mobile 390x844: "영역 모두 보기" opens via inspector');
    }
    if (areasOpenedMob) {
      for (const mode of ['map', 'baalda', 'table']) {
        await evalJs(`document.querySelector('[data-amode="${mode}"]')?.click()`);
        await sleep(160);
        await checkOverflow(`390-light-areas-${mode}`, strictMobile);
      }
      await evalJs(`document.querySelector('[data-amode="map"]')?.click()`);
      await sleep(120);
    }

    // PR all-view (opened via Home -> project card -> inspector "PR 모두 보기")
    const prsOpenedMob = await switchTab('inflight');
    if (strictMobile) {
      assert(prsOpenedMob, 'Mobile 390x844: "PR 모두 보기" opens via inspector');
    }
    if (prsOpenedMob) {
      await checkOverflow('390-light-inflight', strictMobile);
    }

    // Decisions (결정): 2-view inbox (확인할 일) / room (대화)
    await switchTab('threads');
    const decModesMob = await evalJs(`(() => {
      const btns = Array.from(document.querySelectorAll('#threadModeSwitch button[data-thmode]'));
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
    if (strictMobile) {
      assert(
        JSON.stringify(decModesMob.modes) === JSON.stringify(['inbox', 'room']) &&
        JSON.stringify(decModesMob.labels) === JSON.stringify(['확인할 일', '대화']) &&
        decModesMob.legacyCount === 0,
        `Mobile Decisions exposes strictly 2 views [확인할 일, 대화] (got ${JSON.stringify(decModesMob)})`
      );
    }
    for (const mode of ['inbox', 'room']) {
      await evalJs(`document.querySelector('#threadModeSwitch [data-thmode="${mode}"]')?.click()`);
      await sleep(160);
      await checkOverflow(`390-light-threads-${mode}`, strictMobile);
      if (mode === 'room') {
        await saveScreenshot('mob-390-light-threads.png');
      }
    }
    await evalJs(`document.querySelector('#threadModeSwitch [data-thmode="room"]')?.click()`);
    await sleep(120);

    // Devices
    await switchTab('devices');
    await checkOverflow('390-light-devices', strictMobile);

    // Light mode contrast spot-check (before switching to Dark)
    await switchTab('portfolio');
    const lightContrast = await sampleContrast('light');
    if (strictMobile && !wave1Only) {
      for (const s of lightContrast) {
        assert(s.ratio >= 4.5, `Light WCAG AA contrast >=4.5:1 on ${s.name} (got ${s.ratio}:1, fg=${s.fg}, bg=${s.bg})`);
      }
      assert(lightContrast.length >= 2, `Light mode contrast samples collected (${lightContrast.length})`);
    }

    // 3b. Dark mode on 390x844
    await setTheme('dark');
    await switchTab('devices');
    await checkOverflow('390-dark-devices', strictMobile);
    await saveScreenshot('mob-390-dark-devices.png');

    await switchTab('tasks');
    await evalJs(`document.querySelector('[data-tmode="kanban"]')?.click()`);
    await sleep(160);
    await checkOverflow('390-dark-tasks', strictMobile);
    await saveScreenshot('mob-390-dark-tasks.png');

    // Dark mode contrast spot-check
    const darkContrast = await sampleContrast('dark');
    if (strictMobile && !wave1Only) {
      for (const s of darkContrast) {
        assert(s.ratio >= 4.5, `Dark WCAG AA contrast >=4.5:1 on ${s.name} (got ${s.ratio}:1, fg=${s.fg}, bg=${s.bg})`);
      }
      assert(darkContrast.length >= 2, `Dark mode contrast samples collected (${darkContrast.length})`);
    }

    // 3c. Strict Mobile Interactive Assertions on 390x844 (all read-only!)
    if (strictMobile) {
      // (i) Bottom nav presence, exact 5 slots (홈/목표·일정/할일/결정/팀), >=44px targets, aria-current update
      const navAudit = await evalJs(`(() => {
        const nav = document.getElementById('mobBottomNav');
        if (!nav) return { present: false };
        const rect = nav.getBoundingClientRect();
        const btns = Array.from(nav.querySelectorAll('button'));
        const labels = btns.map((b) => {
          const span = b.querySelector('span:not(.mob-nav-badge)');
          return (span ? span.textContent : b.textContent || '').replace(/\\s+/g, ' ').trim();
        });
        const minH = btns.length ? Math.min(...btns.map((b) => Math.round(b.getBoundingClientRect().height))) : 0;
        const minW = btns.length ? Math.min(...btns.map((b) => Math.round(b.getBoundingClientRect().width))) : 0;
        return {
          present: rect.height >= 48 && getComputedStyle(nav).display !== 'none',
          height: Math.round(rect.height),
          slotCount: btns.length,
          labels,
          minH,
          minW,
        };
      })()`);
      assert(
        navAudit.present &&
        navAudit.slotCount === 5 &&
        JSON.stringify(navAudit.labels) === JSON.stringify(['홈', '목표·일정', '할일', '결정', '팀']),
        `Bottom nav visible >=48px with exact 5 slots [홈, 목표·일정, 할일, 결정, 팀] (got h=${navAudit.height}, slots=${navAudit.slotCount}, labels=${JSON.stringify(navAudit.labels)})`
      );
      assert(navAudit.minH >= 44 && navAudit.minW >= 44, `Bottom nav buttons >=44px (got ${navAudit.minW}x${navAudit.minH})`);

      // Verify aria-current="page" updates on tab switch
      const ariaSwitch = await evalJs(`(async () => {
        const b1 = document.querySelector('#mobBottomNav [data-mob-tab="portfolio"]');
        const b2 = document.querySelector('#mobBottomNav [data-mob-tab="tasks"]');
        if (!b1 || !b2) return { ok: false };
        b1.click();
        await new Promise((r) => setTimeout(r, 150));
        const a1 = b1.getAttribute('aria-current');
        b2.click();
        await new Promise((r) => setTimeout(r, 150));
        const a2 = b2.getAttribute('aria-current');
        const a1After = b1.getAttribute('aria-current');
        return { ok: a1 === 'page' && a2 === 'page' && a1After !== 'page', a1, a2, a1After };
      })()`);
      assert(ariaSwitch.ok, `Bottom nav aria-current="page" tracks active tab (${JSON.stringify(ariaSwitch)})`);

      // (ii) #rightInspector closed by default on mobile & #mainView width >= 340px
      const inspDefault = await evalJs(`(() => {
        const insp = document.getElementById('rightInspector');
        const main = document.getElementById('mainView');
        const mainRect = main ? main.getBoundingClientRect() : null;
        const inspCs = insp ? getComputedStyle(insp) : null;
        const closed = !insp || (!insp.classList.contains('mob-open') && (inspCs.visibility === 'hidden' || parseFloat(inspCs.opacity) <= 0.05 || inspCs.pointerEvents === 'none'));
        return { closed, mainWidth: mainRect ? Math.round(mainRect.width) : 0 };
      })()`);
      assert(inspDefault.closed, 'Mobile #rightInspector closed by default');
      assert(inspDefault.mainWidth >= 340, `Mobile #mainView width >=340px on 390px screen (got ${inspDefault.mainWidth}px)`);

      // Click a task/item card -> inspector opens as bottom sheet with .mob-sheet-grabber -> screenshot -> close
      const openedInsp = await evalJs(`(async () => {
        const card =
          document.querySelector('.task-card[data-task-id]') ||
          document.querySelector('[data-task-id]') ||
          document.querySelector('.pf-card') ||
          document.querySelector('.wbs-row');
        if (!card) return { found: false };
        card.click();
        await new Promise((r) => setTimeout(r, 240));
        const insp = document.getElementById('rightInspector');
        const grabber = insp ? insp.querySelector('.mob-sheet-grabber') : null;
        const cs = insp ? getComputedStyle(insp) : null;
        const rect = insp ? insp.getBoundingClientRect() : null;
        const closeBtn = document.getElementById('btnMobCloseInsp');
        const closeRect = closeBtn ? closeBtn.getBoundingClientRect() : null;
        return {
          found: true,
          open: Boolean(insp && insp.classList.contains('mob-open') && cs && cs.visibility !== 'hidden' && rect && rect.height > 120),
          hasGrabber: Boolean(grabber && grabber.getBoundingClientRect().height >= 24),
          closeBtnMin: closeRect ? Math.round(Math.min(closeRect.width, closeRect.height)) : 0,
        };
      })()`);
      assert(openedInsp.found && openedInsp.open, 'Task card click opens #rightInspector bottom sheet');
      assert(openedInsp.hasGrabber, 'Inspector bottom sheet renders .mob-sheet-grabber');
      if (openedInsp.closeBtnMin > 0) {
        assert(openedInsp.closeBtnMin >= 44, `Inspector close button >=44px (got ${openedInsp.closeBtnMin}px)`);
      }
      await checkOverflow('390-dark-inspector-open', true);
      await assertClosedModals('Mobile 390x844 inspector-open');
      await saveScreenshot('mob-390-dark-inspector.png');

      // Close inspector via #btnMobCloseInsp or Escape
      await evalJs(`document.getElementById('btnMobCloseInsp')?.click()`);
      await sleep(220);
      let inspClosedAfter = await evalJs(`!document.getElementById('rightInspector')?.classList.contains('mob-open')`);
      if (!inspClosedAfter) {
        await pressEscape(200);
        inspClosedAfter = await evalJs(`!document.getElementById('rightInspector')?.classList.contains('mob-open')`);
      }
      assert(inspClosedAfter, 'Inspector bottom sheet closes cleanly via close button or Escape');

      // (iii) #mobFab visible, opens speed-dial, closes cleanly
      const fabCheck = await evalJs(`(async () => {
        const fab = document.getElementById('mobFab');
        if (!fab) return { present: false };
        const cs = getComputedStyle(fab);
        const r = fab.getBoundingClientRect();
        const visible = !fab.classList.contains('is-hidden') && cs.display !== 'none' && parseFloat(cs.opacity) > 0.5 && r.width >= 44 && r.height >= 44;
        fab.click();
        await new Promise((r2) => setTimeout(r2, 160));
        const menu = document.getElementById('mobFabMenu');
        const menuOpened = Boolean(menu && !menu.hidden);
        fab.click();
        await new Promise((r2) => setTimeout(r2, 140));
        const menuClosed = Boolean(!menu || menu.hidden);
        return { present: true, visible, width: Math.round(r.width), height: Math.round(r.height), menuOpened, menuClosed };
      })()`);
      assert(fabCheck.present && fabCheck.visible, `#mobFab visible >=44px on main screen (${fabCheck.width}x${fabCheck.height})`);
      assert(fabCheck.menuOpened && fabCheck.menuClosed, '#mobFab speed-dial opens and closes cleanly');

      // (iv) #btnMobSearch -> #cmdBackdrop command palette sheet with >=16px input -> Escape close
      const cmdOpen = await evalJs(`(async () => {
        const btn = document.getElementById('btnMobSearch');
        if (!btn) return { hasBtn: false };
        btn.click();
        await new Promise((r) => setTimeout(r, 180));
        const bd = document.getElementById('cmdBackdrop');
        const inp = document.getElementById('cmdInput');
        const fontSize = inp ? parseFloat(getComputedStyle(inp).fontSize) : 0;
        return { hasBtn: true, opened: Boolean(bd && !bd.hidden), fontSize };
      })()`);
      assert(cmdOpen.hasBtn && cmdOpen.opened, '#btnMobSearch opens #cmdBackdrop command palette sheet');
      assert(cmdOpen.fontSize >= 16, `Command palette #cmdInput font-size >=16px (got ${cmdOpen.fontSize}px)`);
      await checkOverflow('390-dark-cmd-palette', true);
      await pressEscape(180);
      const cmdClosed = await evalJs(`Boolean(document.getElementById('cmdBackdrop')?.hidden)`);
      assert(cmdClosed, 'Command palette closes on Escape');

      // (v) #btnMobDrawer -> #mobSidebarDrawer + no legacy [data-mob-more-tab] + command palette quick-jump chips
      const drawerCheck = await evalJs(`(async () => {
        const legacyMoreTabs = document.querySelectorAll('[data-mob-more-tab]').length;
        const btn = document.getElementById('btnMobDrawer');
        if (!btn) return { hasBtn: false, legacyMoreTabs };
        btn.click();
        await new Promise((r) => setTimeout(r, 200));
        const drawer = document.getElementById('mobSidebarDrawer');
        const closeBtn = document.getElementById('btnMobDrawerClose');
        const closeRect = closeBtn ? closeBtn.getBoundingClientRect() : null;
        return {
          hasBtn: true,
          legacyMoreTabs,
          opened: Boolean(drawer && drawer.classList.contains('open')),
          hasBody: Boolean(document.getElementById('mobSidebarDrawerBody')),
          closeMin: closeRect ? Math.round(Math.min(closeRect.width, closeRect.height)) : 0,
        };
      })()`);
      assert(drawerCheck.legacyMoreTabs === 0, `Removed legacy [data-mob-more-tab] absent (got ${drawerCheck.legacyMoreTabs})`);
      assert(drawerCheck.hasBtn && drawerCheck.opened && drawerCheck.hasBody, '#btnMobDrawer opens #mobSidebarDrawer');
      if (drawerCheck.closeMin > 0) {
        assert(drawerCheck.closeMin >= 44, `#mobSidebarDrawer close control >=44px (got ${drawerCheck.closeMin}px)`);
      }
      await checkOverflow('390-dark-drawer', true);
      await evalJs(`document.getElementById('btnMobDrawerClose')?.click()`);
      await sleep(200);
      const drawerClosed = await evalJs(`!document.getElementById('mobSidebarDrawer')?.classList.contains('open')`);
      assert(drawerClosed, '#mobSidebarDrawer closes cleanly');

      // (vi) Onboarding entry renders cleanly on 390px (<=2px overflow, read-only)
      await evalJs(`(document.getElementById('btnOpenOnboardingFooter') || document.getElementById('btnOpenOnboarding'))?.click()`);
      await sleep(220);
      await checkOverflow('390-dark-onboarding', true);
      const onbInputs = await auditVisibleInputs('onboarding');
      assert(onbInputs.offenders.length === 0, `Onboarding visible inputs font-size >=16px (min=${onbInputs.minFont}px)`);

      // (vii) Connect Modal (openAddDeviceModal via #btnAddDevice / #btnTopAddDevice) -> bottom sheet + FAB auto-hide (read-only!)
      await switchTab('devices');
      const connectOpen = await evalJs(`(async () => {
        const trigger = document.getElementById('btnAddDevice') || document.getElementById('btnTopAddDevice');
        if (!trigger) return { triggered: false };
        trigger.click();
        await new Promise((r) => setTimeout(r, 220));
        const mb = document.getElementById('modalBackdrop');
        const fab = document.getElementById('mobFab');
        const fabCs = fab ? getComputedStyle(fab) : null;
        const fabHidden = !fab || fab.classList.contains('is-hidden') || fab.hidden
          || (fabCs && (fabCs.display === 'none' || fabCs.visibility === 'hidden' || parseFloat(fabCs.opacity) <= 0.05 || fabCs.pointerEvents === 'none'));
        return { triggered: true, opened: Boolean(mb && !mb.hidden), fabHidden };
      })()`);
      assert(connectOpen.triggered && connectOpen.opened, 'Connect Modal (openAddDeviceModal) opens on mobile');
      assert(connectOpen.fabHidden, '#mobFab auto-hides while modal is open');
      await checkOverflow('390-dark-connect-modal', true);
      const connectInputs = await auditVisibleInputs('connect-modal');
      assert(connectInputs.offenders.length === 0, `Connect Modal visible inputs font-size >=16px (min=${connectInputs.minFont}px)`);
      await evalJs(`document.getElementById('btnCloseModal')?.click()`);
      await sleep(200);
      const connectClosed = await evalJs(`Boolean(document.getElementById('modalBackdrop')?.hidden)`);
      assert(connectClosed, 'Connect Modal closes cleanly without submitting');

      // (viii) Guide / Doctor modal opens and closes cleanly (read-only!)
      const guideOpen = await evalJs(`(async () => {
        const btn = document.getElementById('btnOpenGuideModal');
        if (!btn) return { hasBtn: false };
        btn.click();
        await new Promise((r) => setTimeout(r, 220));
        const mb = document.getElementById('modalBackdrop');
        return { hasBtn: true, opened: Boolean(mb && !mb.hidden) };
      })()`);
      assert(guideOpen.hasBtn && guideOpen.opened, 'Guide/Doctor modal opens cleanly on mobile');
      await checkOverflow('390-dark-guide-modal', true);
      await evalJs(`document.getElementById('btnCloseModal')?.click()`);
      await sleep(200);
      const guideClosed = await evalJs(`Boolean(document.getElementById('modalBackdrop')?.hidden)`);
      assert(guideClosed, 'Guide/Doctor modal closes cleanly');

      // (ix) Visible inputs >=16px audit & mobile topbar touch target >=44px audit
      await switchTab('tasks');
      const mainInputs = await auditVisibleInputs('tasks-main');
      assert(mainInputs.offenders.length === 0, `Main view visible inputs font-size >=16px (min=${mainInputs.minFont}px)`);

      const topbarTouch = await evalJs(`(() => {
        const ids = ['btnMobDrawer', 'btnMobProjSwitch', 'btnMobSearch', 'btnMobAlert'];
        const bad = [];
        for (const id of ids) {
          const el = document.getElementById(id);
          if (!el) { bad.push(id + ':missing'); continue; }
          const r = el.getBoundingClientRect();
          if (Math.round(r.height) < 44 || Math.round(r.width) < 44) {
            bad.push(id + ':' + Math.round(r.width) + 'x' + Math.round(r.height));
          }
        }
        return bad;
      })()`);
      assert(topbarTouch.length === 0, `Mobile topbar touch targets >=44px (${topbarTouch.join(', ') || 'ok'})`);

      // (x) Round 6-10 contracts (skipped when --wave1-only)
      if (!wave1Only) {
        const pwaMeta = await evalJs(`(() => {
          const man = document.querySelector('link[rel="manifest"]');
          const href = man ? (man.getAttribute('href') || '') : '';
          let manifestValid = false;
          if (href.startsWith('data:application/manifest+json')) {
            try {
              const comma = href.indexOf(',');
              const raw = href.slice(comma + 1);
              const parsed = JSON.parse(href.includes(';base64,') ? atob(raw) : decodeURIComponent(raw));
              manifestValid = Boolean(parsed && parsed.name && Array.isArray(parsed.icons) && parsed.icons.length > 0);
            } catch {}
          }
          const themeMeta = document.querySelector('meta[name="theme-color"]');
          const vpMeta = document.querySelector('meta[name="viewport"]');
          const vpContent = (vpMeta?.getAttribute('content') || '').toLowerCase();
          let hasReducedMotionRule = false;
          for (const sheet of Array.from(document.styleSheets)) {
            try {
              for (const rule of Array.from(sheet.cssRules || [])) {
                if (rule.conditionText && rule.conditionText.includes('prefers-reduced-motion')) {
                  hasReducedMotionRule = true;
                  break;
                }
              }
            } catch {}
            if (hasReducedMotionRule) break;
          }
          return {
            manifestHrefOk: href.startsWith('data:application/manifest+json'),
            manifestValid,
            hasThemeColor: Boolean(themeMeta && (themeMeta.getAttribute('content') || '').trim().length > 0),
            hasViewportFitCover: vpContent.includes('viewport-fit=cover'),
            zoomSafe: !vpContent.includes('user-scalable=no') && !vpContent.includes('user-scalable=0') && !/maximum-scale\s*=\s*1(\.0+)?\b/.test(vpContent),
            hasReducedMotionRule,
          };
        })()`);
        assert(pwaMeta.manifestHrefOk && pwaMeta.manifestValid, 'Inline Data-URI PWA manifest present and valid JSON with icons');
        assert(pwaMeta.hasThemeColor, '<meta name="theme-color"> present');
        assert(pwaMeta.hasViewportFitCover && pwaMeta.zoomSafe, '<meta name="viewport"> includes viewport-fit=cover and preserves pinch-zoom');
        assert(pwaMeta.hasReducedMotionRule, 'CSS defines prefers-reduced-motion rule');

        // Verify prefers-reduced-motion media emulation works
        await send('Emulation.setEmulatedMedia', {
          features: [{ name: 'prefers-reduced-motion', value: 'reduce' }],
        });
        const reducedOk = await evalJs(`window.matchMedia('(prefers-reduced-motion: reduce)').matches`);
        await send('Emulation.setEmulatedMedia', { features: [] });
        assert(reducedOk, 'prefers-reduced-motion media query responds to reduced motion');

        // Desktop resize cleanup (390 -> 1440) closes open mobile drawer/sheets cleanly
        await evalJs(`document.getElementById('btnMobDrawer')?.click()`);
        await sleep(180);
        const openedBeforeResize = await evalJs(`Boolean(document.getElementById('mobSidebarDrawer')?.classList.contains('open'))`);
        await setViewport({ name: '1440x900', width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
        await sleep(220);
        const cleanedOnResize = await evalJs(`(() => {
          const sheet = document.getElementById('mobMoreSheet');
          const drawer = document.getElementById('mobSidebarDrawer');
          const bd = document.getElementById('mobBackdrop');
          const sbd = document.getElementById('mobSheetBackdrop');
          return {
            sheetClosed: !sheet || !sheet.classList.contains('open'),
            drawerClosed: !drawer || !drawer.classList.contains('open'),
            backdropsClosed: (!bd || !bd.classList.contains('open')) && (!sbd || !sbd.classList.contains('open')),
          };
        })()`);
        assert(
          openedBeforeResize && cleanedOnResize.sheetClosed && cleanedOnResize.drawerClosed && cleanedOnResize.backdropsClosed,
          `Resize 390->1440 cleanly closes open mobile drawer/sheet (${JSON.stringify(cleanedOnResize)})`
        );
      }
    } else if (screenshotsDir) {
      // Non-strict mode with --screenshots-dir: best-effort inspector screenshot on 390x844 dark
      await evalJs(`document.querySelector('.task-card[data-task-id], [data-task-id]')?.click()`);
      await sleep(220);
      await saveScreenshot('mob-390-dark-inspector.png');
      await evalJs(`document.getElementById('btnMobCloseInsp')?.click()`);
      await sleep(150);
    }

    // Return to Light mode for remaining mobile viewports
    await setTheme('light');

    // -------------------------------------------------------------------------
    // 4. Small Android 360x800 (mobile: true, DPR 2)
    // -------------------------------------------------------------------------
    await setViewport({ name: '360x800', width: 360, height: 800, deviceScaleFactor: 2, mobile: true });
    for (const t of ['portfolio', 'tasks', 'wbs', 'threads', 'devices']) {
      await switchTab(t);
      await checkOverflow(`360-light-${t}`, strictMobile);
    }

    // -------------------------------------------------------------------------
    // 5. Large iPhone 430x932 (mobile: true, DPR 3)
    // -------------------------------------------------------------------------
    await setViewport({ name: '430x932', width: 430, height: 932, deviceScaleFactor: 3, mobile: true });
    for (const t of ['portfolio', 'tasks', 'inflight']) {
      await switchTab(t);
      await checkOverflow(`430-light-${t}`, strictMobile);
    }

    // -------------------------------------------------------------------------
    // 6. Compact Mobile Landscape 844x390 (mobile: true, DPR 2)
    // -------------------------------------------------------------------------
    await setViewport({ name: '844x390', width: 844, height: 390, deviceScaleFactor: 2, mobile: true });
    await switchTab('portfolio');
    await checkOverflow('844x390-light-portfolio', strictMobile);
    await saveScreenshot('mob-844x390-landscape.png');

    await switchTab('tasks');
    await checkOverflow('844x390-light-tasks', strictMobile);
    if (strictMobile) {
      await assertClosedModals('Landscape 844x390');
      const landShell = await evalJs(`(() => {
        const nav = document.getElementById('mobBottomNav');
        const navCs = nav ? getComputedStyle(nav) : null;
        const navRect = nav ? nav.getBoundingClientRect() : null;
        const insp = document.getElementById('rightInspector');
        const inspCs = insp ? getComputedStyle(insp) : null;
        const inspClosed = !insp || (!insp.classList.contains('mob-open') && (inspCs.visibility === 'hidden' || parseFloat(inspCs.opacity) <= 0.05 || inspCs.pointerEvents === 'none'));
        const main = document.getElementById('mainView');
        const mainRect = main ? main.getBoundingClientRect() : null;
        return {
          navVisible: Boolean(nav && navCs && navCs.display !== 'none' && navRect && navRect.height >= 44),
          navHeight: navRect ? Math.round(navRect.height) : 0,
          inspClosed,
          mainWidth: mainRect ? Math.round(mainRect.width) : 0,
          mainHeight: mainRect ? Math.round(mainRect.height) : 0,
        };
      })()`);
      assert(landShell.navVisible, `Landscape 844x390 #mobBottomNav visible >=44px (got ${landShell.navHeight}px)`);
      assert(landShell.inspClosed, 'Landscape 844x390 #rightInspector closed by default');
      assert(landShell.mainWidth >= 780, `Landscape 844x390 #mainView width >=780px (got ${landShell.mainWidth}px)`);
      assert(landShell.mainHeight >= 220, `Landscape 844x390 #mainView visible height >=220px (got ${landShell.mainHeight}px)`);
    }

    const ok =
      consoleErrors.length === 0 &&
      pageErrors.length === 0 &&
      failedRequests.length === 0 &&
      overflowIssues.length === 0 &&
      assertionFailures.length === 0;

    const summary = {
      ok,
      strict_mobile: strictMobile,
      wave1_only: wave1Only,
      viewports_checked: viewportsChecked,
      assertions_count: assertions.length,
      checks_count: checksPassed.length,
      console_errors: consoleErrors,
      page_errors: pageErrors,
      failed_requests: failedRequests,
      overflow_issues: overflowIssues,
      contrast_samples: contrastSamples,
      screenshots_saved: screenshotsSaved,
      ...(assertionFailures.length ? { assertion_failures: assertionFailures } : {}),
    };
    console.log(JSON.stringify(summary, null, 2));

    await shutdownGracefully(ws, send);
    if (!summary.ok) process.exit(15);
  } catch (err) {
    await shutdownGracefully(ws, send);
    throw err;
  }
}

run().catch((err) => {
  console.error(err);
  cleanup();
  process.exit(15);
});
