#!/usr/bin/env node
// Zero-dependency Headless Chrome CDP Onboarding & Install UX probe for peers-team (ONB-00).
// Verifies console errors == 0, page errors == 0, HTTP >= 400 == 0, horizontal overflow <= 2px,
// interactive onboarding home, Connect/MCP modal, In-App Manual/Doctor modal, Light & Dark modes,
// across Desktop (1440x900), Laptop (1280x800), Tablet (1024x768), and Mobile (390x844),
// with graceful CDP Browser.close + newly-created-only macOS code_sign_clone cleanup.

import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

const targetUrl = process.argv[2];
if (!targetUrl) {
  console.error('Usage: node scripts/onboarding_chrome_probe.mjs <http://127.0.0.1:PORT>');
  process.exit(2);
}

const chromeBin =
  process.env.CHROME_BIN ||
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const debugPort = 24222 + Math.floor(Math.random() * 5000);
const userDataDir = mkdtempSync(join(tmpdir(), 'peers-onb-gate-chrome-'));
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

  async function checkOverflow(label) {
    const ov = await evalJs(`(() => {
      const diff = document.documentElement.scrollWidth - document.documentElement.clientWidth;
      const mb = document.getElementById('modalBackdrop');
      let modalOv = 0;
      if (mb && !mb.hidden) {
        const m = mb.querySelector('.modal');
        if (m) modalOv = m.scrollWidth - m.clientWidth;
      }
      return { page: diff, modal: modalOv };
    })()`);
    if (ov.page > 2 || ov.modal > 2) {
      overflowIssues.push({ label, ...ov });
    }
    checksPassed.push(label);
  }

  await send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await send('Page.navigate', { url: targetUrl });
  await sleep(1100);

  // 1. Get Started Onboarding Home (Light & Dark)
  await evalJs(`document.getElementById('btnOpenOnboarding')?.click()`);
  await sleep(300);
  const onbOk = await evalJs(`Boolean(document.getElementById('obDraftInput'))`);
  if (!onbOk) throw new Error('Onboarding home did not mount (#obDraftInput missing)');

  // Test role selector pills if present (ONB-R07)
  await evalJs(`(() => {
    const roles = document.querySelectorAll('[data-ob-role]');
    roles.forEach(b => b.click());
    if (roles[0]) roles[0].click();
    const ex = document.querySelectorAll('[data-ob-example]');
    if (ex[0]) ex[0].click();
    const ta = document.getElementById('obDraftInput');
    if (ta && !ta.value) {
      ta.value = 'API 보안 검토 후 PR 검증 파이프라인 실행';
      ta.dispatchEvent(new Event('input', { bubbles: true }));
    }
  })()`);
  await sleep(220);
  await checkOverflow('1440-light-onboarding-home');

  await evalJs(`document.documentElement.setAttribute('data-theme', 'dark')`);
  await sleep(160);
  await checkOverflow('1440-dark-onboarding-home');

  // 2. Connect / Add Device Modal (MCP Presets + Installer OS Tabs — read-only, no DB writes)
  await evalJs(`(() => {
    document.querySelector('[data-tab="devices"]')?.click();
  })()`);
  await sleep(320);
  await evalJs(`document.getElementById('btnAddDevice')?.click()`);
  await sleep(280);
  const modalOk = await evalJs(`Boolean(document.getElementById('tabOnbMcp') && document.getElementById('tabOnbInstaller'))`);
  if (!modalOk) throw new Error('Connect modal missing MCP/Installer tabs');

  // Cycle MCP client presets & Installer tab (strictly read-only UI switching, zero POSTs)
  await evalJs(`(() => {
    document.querySelectorAll('[data-mcp-client]').forEach(b => b.click());
    document.getElementById('tabOnbInstaller')?.click();
    document.querySelectorAll('[data-inst-os]').forEach(b => b.click());
    document.getElementById('tabOnbMcp')?.click();
  })()`);
  await sleep(220);
  await checkOverflow('1440-dark-connect-modal');
  await evalJs(`document.documentElement.setAttribute('data-theme', 'light')`);
  await sleep(150);
  await checkOverflow('1440-light-connect-modal');
  await evalJs(`document.getElementById('btnCloseModal')?.click()`);
  await sleep(180);

  // 3. In-App Manual & Self-Diagnosis Modal if present (ONB-R09)
  const hasGuideBtn = await evalJs(`Boolean(document.getElementById('btnOpenGuideModal'))`);
  if (hasGuideBtn) {
    await evalJs(`document.getElementById('btnOpenGuideModal').click()`);
    await sleep(260);
    await evalJs(`document.querySelectorAll('[data-guide-tab]').forEach(b => b.click())`);
    await sleep(220);
    await checkOverflow('1440-light-guide-modal');
    await evalJs(`document.documentElement.setAttribute('data-theme', 'dark')`);
    await sleep(150);
    await checkOverflow('1440-dark-guide-modal');
    await evalJs(`document.getElementById('btnCloseModal')?.click()`);
    await sleep(180);
  }

  // 4. Laptop (1280x800) & Tablet (1024x768) Onboarding Check
  for (const vp of [{ w: 1280, h: 800, tag: '1280' }, { w: 1024, h: 768, tag: '1024' }]) {
    await send('Emulation.setDeviceMetricsOverride', { width: vp.w, height: vp.h, deviceScaleFactor: 1, mobile: false });
    await evalJs(`document.getElementById('btnOpenOnboarding')?.click()`);
    await sleep(240);
    await checkOverflow(`${vp.tag}-dark-onboarding`);
    await evalJs(`document.querySelector('[data-tab="devices"]')?.click()`);
    await sleep(240);
    await evalJs(`document.getElementById('btnAddDevice')?.click()`);
    await sleep(220);
    await checkOverflow(`${vp.tag}-dark-connect-modal`);
    await evalJs(`document.getElementById('btnCloseModal')?.click()`);
    await sleep(140);
  }

  // 5. Mobile (390x844, focus layout) Onboarding & Connect Modal Check
  await evalJs(`document.querySelector('[data-layout="focus"]')?.click()`);
  await send('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await evalJs(`document.getElementById('btnOpenOnboarding')?.click()`);
  await sleep(280);
  await checkOverflow('390-mobile-onboarding');
  await evalJs(`document.querySelector('[data-tab="devices"]')?.click()`);
  await sleep(240);
  await evalJs(`document.getElementById('btnAddDevice')?.click()`);
  await sleep(240);
  await checkOverflow('390-mobile-connect-modal');
  await evalJs(`document.getElementById('btnCloseModal')?.click()`);

  const summary = {
    ok: consoleErrors.length === 0 && pageErrors.length === 0 && failedRequests.length === 0 && overflowIssues.length === 0,
    console_errors: consoleErrors,
    page_errors: pageErrors,
    failed_requests: failedRequests,
    overflow_issues: overflowIssues,
    checks_count: checksPassed.length,
    checks: checksPassed,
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
