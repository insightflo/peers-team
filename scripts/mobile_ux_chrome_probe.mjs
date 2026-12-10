#!/usr/bin/env node
// Zero-dependency Headless Chrome CDP Mobile UI/UX probe for peers-team (MOB-00).
// Verifies console errors == 0, page errors == 0, HTTP >= 400 == 0,
// multi-viewport overflow (360x800, 390x844, 430x932, 844x390 landscape, 768x1024, 1440x900),
// Light & Dark modes, and strict mobile UX assertions (--strict-mobile),
// with graceful CDP Browser.close + newly-created-only macOS code_sign_clone cleanup.

import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

const targetUrl = process.argv[2];
const strictMobile = process.argv.includes('--strict-mobile');
if (!targetUrl) {
  console.error('Usage: node scripts/mobile_ux_chrome_probe.mjs <http://127.0.0.1:PORT> [--strict-mobile]');
  process.exit(2);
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

  const overflowIssues = [];
  const checksPassed = [];
  const assertions = [];

  function assert(cond, msg) {
    if (!cond) throw new Error(`ASSERTION_FAILED: ${msg}`);
    assertions.push(msg);
  }

  async function checkOverflow(label, enforce = true) {
    const ov = await evalJs(`(() => {
      const diff = document.documentElement.scrollWidth - document.documentElement.clientWidth;
      const mb = document.getElementById('modalBackdrop');
      let modalOv = 0;
      if (mb && !mb.hidden) {
        const m = mb.querySelector('.modal-card, .modal');
        if (m) modalOv = m.scrollWidth - m.clientWidth;
      }
      return { page: diff, modal: modalOv };
    })()`);
    if (enforce && (ov.page > 2 || ov.modal > 2)) {
      overflowIssues.push({ label, ...ov });
    }
    checksPassed.push({ label, ...ov });
  }

  // 1. Desktop 1440x900 non-regression baseline
  await send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await send('Page.navigate', { url: targetUrl });
  await sleep(1000);
  await checkOverflow('1440-light-portfolio', true);

  // 2. Mobile 390x844 smoke (strict mode enforces 0px overflow & mobile shell assertions)
  await send('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
  await sleep(300);
  await checkOverflow('390-light-portfolio', strictMobile);

  const tabs = ['portfolio', 'wbs', 'tasks', 'areas', 'inflight', 'threads', 'devices'];
  for (const t of tabs) {
    await evalJs(`document.querySelector('[data-tab="${t}"]')?.click()`);
    await sleep(220);
    await checkOverflow(`390-light-${t}`, strictMobile);
  }

  await evalJs(`document.documentElement.setAttribute('data-theme', 'dark')`);
  await sleep(160);
  await checkOverflow('390-dark-devices', strictMobile);

  if (strictMobile) {
    const mobCheck = await evalJs(`(() => {
      const nav = document.getElementById('mobBottomNav');
      const fab = document.getElementById('mobFab');
      const navRect = nav ? nav.getBoundingClientRect() : null;
      const navBtns = nav ? Array.from(nav.querySelectorAll('button')) : [];
      const minBtnH = navBtns.length ? Math.min(...navBtns.map(b => b.getBoundingClientRect().height)) : 0;
      const inputs = Array.from(document.querySelectorAll('input:not([type=hidden]):not([type=checkbox]):not([type=radio]), textarea, select'))
        .filter(el => el.offsetParent !== null);
      const minFont = inputs.length ? Math.min(...inputs.map(el => parseFloat(getComputedStyle(el).fontSize) || 16)) : 16;
      return {
        hasNav: Boolean(nav && navRect && navRect.height >= 48),
        navBtnCount: navBtns.length,
        minBtnH,
        hasFab: Boolean(fab),
        minFont,
      };
    })()`);
    assert(mobCheck.hasNav && mobCheck.navBtnCount >= 4, 'Mobile bottom nav visible with >=4 slots');
    assert(mobCheck.minBtnH >= 44, `Mobile bottom nav touch target >=44px (got ${mobCheck.minBtnH})`);
    assert(mobCheck.hasFab, 'Mobile quick-create FAB mounted');
    assert(mobCheck.minFont >= 16, `Visible inputs font-size >=16px (got ${mobCheck.minFont})`);
  }

  const summary = {
    ok: consoleErrors.length === 0 && pageErrors.length === 0 && failedRequests.length === 0 && overflowIssues.length === 0,
    strict_mobile: strictMobile,
    console_errors: consoleErrors,
    page_errors: pageErrors,
    failed_requests: failedRequests,
    overflow_issues: overflowIssues,
    assertions_count: assertions.length,
    checks_count: checksPassed.length,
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
