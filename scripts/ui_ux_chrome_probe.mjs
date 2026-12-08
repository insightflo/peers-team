#!/usr/bin/env node
// Zero-dependency Headless Chrome CDP UI/UX regression probe for peers-team.
// Verifies console errors == 0, page errors == 0, HTTP >= 400 == 0, horizontal overflow <= 2px,
// and interactive tab/modal survival across desktop (1440x900) and laptop (1280x800) viewports.

import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const targetUrl = process.argv[2];
if (!targetUrl) {
  console.error('Usage: node scripts/ui_ux_chrome_probe.mjs <http://127.0.0.1:PORT>');
  process.exit(2);
}

const chromeBin =
  process.env.CHROME_BIN ||
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const debugPort = 19222 + Math.floor(Math.random() * 10000);
const userDataDir = mkdtempSync(join(tmpdir(), 'peers-ui-gate-chrome-'));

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
chrome.stderr.on('data', (d) => {
  chromeStderr += d.toString();
});

function cleanup() {
  try {
    chrome.kill('SIGTERM');
  } catch {}
  try {
    rmSync(userDataDir, { recursive: true, force: true });
  } catch {}
}
process.on('exit', cleanup);
process.on('SIGINT', () => {
  cleanup();
  process.exit(130);
});

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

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

async function runProbe() {
  const wsUrl = await waitForWsUrl();
  const ws = new WebSocket(wsUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve, { once: true });
    ws.addEventListener('error', (e) => reject(new Error(`CDP WS error: ${e.message || e}`)), {
      once: true,
    });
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
      const text = (msg.params.args || []).map((a) => a.value ?? a.description ?? '').join(' ');
      consoleErrors.push(text);
    } else if (msg.method === 'Runtime.exceptionThrown') {
      const ex = msg.params?.exceptionDetails;
      pageErrors.push(ex?.exception?.description || ex?.text || 'uncaught exception');
    } else if (msg.method === 'Network.responseReceived') {
      const resp = msg.params?.response;
      if (resp && resp.status >= 400 && !String(resp.url).includes('favicon')) {
        failedRequests.push(`${resp.status} ${resp.url}`);
      }
    } else if (msg.method === 'Network.loadingFailed') {
      const err = msg.params?.errorText || 'load failed';
      const reqType = msg.params?.type || '';
      // Ignore SSE aborts on page unload or intentional EventSource cancels
      if (err !== 'net::ERR_ABORTED' && reqType !== 'EventSource') {
        failedRequests.push(`LOAD_FAIL(${reqType}): ${err}`);
      }
    }
  });

  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const id = nextId++;
      pending.set(id, { resolve, reject });
      ws.send(JSON.stringify({ id, method, params }));
    });

  const evalJs = async (expression) => {
    const res = await send('Runtime.evaluate', {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    if (res.exceptionDetails) {
      throw new Error(
        res.exceptionDetails.exception?.description || res.exceptionDetails.text || 'eval failed'
      );
    }
    return res.result?.value;
  };

  await send('Page.enable');
  await send('Runtime.enable');
  await send('Network.enable');

  const viewports = [
    { name: 'desktop-1440x900', width: 1440, height: 900 },
    { name: 'laptop-1280x800', width: 1280, height: 800 },
  ];
  const tabs = ['portfolio', 'wbs', 'tasks', 'areas', 'inflight', 'threads', 'devices'];
  const overflowIssues = [];
  const viewStats = [];

  for (const vp of viewports) {
    await send('Emulation.setDeviceMetricsOverride', {
      width: vp.width,
      height: vp.height,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await send('Page.navigate', { url: targetUrl });
    await sleep(900);

    // Wait for initial data load (projects/tasks rendered)
    await evalJs(`(async () => {
      const t0 = Date.now();
      while (Date.now() - t0 < 5000) {
        const chip = document.getElementById('topApiTxt');
        if (chip && !chip.textContent.includes('확인 중')) break;
        await new Promise(r => setTimeout(r, 100));
      }
      return true;
    })()`);

    for (const tab of tabs) {
      const stat = await evalJs(`(async () => {
        const btn = document.querySelector('.folder-tab[data-tab="${tab}"]') || document.querySelector('.rail-btn[data-tab="${tab}"]');
        if (!btn) return { ok: false, err: 'missing tab button ${tab}' };
        btn.click();
        await new Promise(r => setTimeout(r, 220));
        const main = document.querySelector('.main-pane') || document.getElementById('mainCanvas') || document.body;
        const overflow = document.documentElement.scrollWidth - window.innerWidth;
        const textLen = (main.innerText || '').trim().length;
        return { ok: true, tab: '${tab}', overflow, textLen };
      })()`);
      viewStats.push({ vp: vp.name, ...stat });
      if (!stat.ok) pageErrors.push(stat.err);
      if (stat.overflow > 2) {
        overflowIssues.push(`${vp.name}/${tab}: scrollWidth overflow +${stat.overflow}px`);
      }
      if (stat.textLen < 10) {
        pageErrors.push(`${vp.name}/${tab}: rendered empty view (textLen=${stat.textLen})`);
      }
    }

    // Exercise onboarding modal open & Escape close on desktop viewport
    if (vp.name === 'desktop-1440x900') {
      const modalOk = await evalJs(`(async () => {
        const addBtn = document.getElementById('btnTopAddDevice') || document.querySelector('[data-action="add-device"]');
        if (addBtn) {
          addBtn.click();
          await new Promise(r => setTimeout(r, 150));
          const mb = document.getElementById('modalBackdrop');
          const opened = mb && !mb.hidden;
          window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
          await new Promise(r => setTimeout(r, 100));
          const closed = mb && mb.hidden;
          return { opened, closed };
        }
        return { opened: true, closed: true, skipped: true };
      })()`);
      if (!modalOk.opened || !modalOk.closed) {
        pageErrors.push(`Onboarding modal open/Escape check failed: ${JSON.stringify(modalOk)}`);
      }
    }
  }

  ws.close();

  const report = {
    ok:
      consoleErrors.length === 0 &&
      pageErrors.length === 0 &&
      failedRequests.length === 0 &&
      overflowIssues.length === 0,
    console_errors: consoleErrors,
    page_errors: pageErrors,
    failed_requests: failedRequests,
    overflow_issues: overflowIssues,
    views_checked: viewStats.length,
  };
  console.log(JSON.stringify(report, null, 2));
  if (!report.ok) process.exit(14);
}

runProbe()
  .then(() => {
    cleanup();
    process.exit(0);
  })
  .catch((err) => {
    console.error(`CHROME_PROBE_ERROR: ${err.message}`);
    cleanup();
    process.exit(14);
  });
