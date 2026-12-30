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
        const m = mb.querySelector('.modal-card, .modal');
        if (m) modalOv = m.scrollWidth - m.clientWidth;
      }
      return { page: diff, modal: modalOv };
    })()`);
    if (ov.page > 2 || ov.modal > 2) {
      overflowIssues.push({ label, ...ov });
    }
    checksPassed.push(label);
  }

  const assertions = [];
  function assert(cond, msg) {
    if (!cond) throw new Error(`ASSERTION_FAILED: ${msg}`);
    assertions.push(msg);
  }

  await send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await send('Page.navigate', { url: targetUrl });
  await sleep(1100);

  // 0. Baseline WAI-ARIA shell checks (ONB-R10)
  const shellAria = await evalJs(`(() => {
    const footer = document.querySelector('footer.bottom-bar');
    const layoutBtns = Array.from(document.querySelectorAll('#layoutModeSwitch button'));
    return {
      footerRole: footer?.getAttribute('role') || '',
      footerLabel: footer?.getAttribute('aria-label') || '',
      layoutPressedCount: layoutBtns.filter(b => b.hasAttribute('aria-pressed')).length,
      layoutBtnTotal: layoutBtns.length,
      hasGuideBtn: Boolean(document.getElementById('btnOpenGuideModal')),
      hasOnbFooterBtn: Boolean(document.getElementById('btnOpenOnboardingFooter')),
    };
  })()`);
  assert(shellAria.footerRole === 'contentinfo', 'footer.bottom-bar has role=contentinfo');
  assert(shellAria.layoutPressedCount === shellAria.layoutBtnTotal && shellAria.layoutBtnTotal === 3, 'layoutModeSwitch buttons expose aria-pressed');
  assert(shellAria.hasGuideBtn && shellAria.hasOnbFooterBtn, 'bottom bar has Onboarding & Guide/Doctor buttons');

  // 1. Get Started Onboarding Home (ONB-R07: Roles, Readiness, Est Time, Inline Why-Guide, Examples, Template Copy, Keyboard)
  await evalJs(`document.getElementById('btnOpenOnboarding')?.click()`);
  await sleep(320);
  const r07 = await evalJs(`(async () => {
    const hasDraft = Boolean(document.getElementById('obDraftInput'));
    const hasReady = Boolean(document.getElementById('obReadinessStrip'));
    const roles = Array.from(document.querySelectorAll('[data-ob-role]'));
    const roleKeys = roles.map(b => b.dataset.obRole);
    for (const k of ['team', 'ops', 'solo']) {
      document.querySelector('[data-ob-role="' + k + '"]')?.click();
    }
    const bannerTxt = document.getElementById('obRoleBanner')?.textContent || '';

    // Inline 30s why-guide toggle
    const whyBtn = document.querySelector('[data-ob-why="device"]');
    whyBtn?.click();
    const whyExpanded = whyBtn?.getAttribute('aria-expanded') === 'true';
    const whyPanelVisible = !document.getElementById('obWhyPanel_device')?.hidden;
    whyBtn?.click(); // close cleanly

    // Quick example prompt pills
    const exBtns = Array.from(document.querySelectorAll('[data-ob-example]'));
    exBtns[2]?.click(); // 보안 검토
    const draftAfterEx = document.getElementById('obDraftInput')?.value || '';
    const chipsTxt = document.getElementById('obDraftChips')?.textContent || '';

    // Blur textarea and test keyboard 1..5 step selection
    document.getElementById('obDraftInput')?.blur();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: '2', bubbles: true }));
    const step2Active = document.querySelector('[data-ob-step="device"]')?.classList.contains('is-active');

    // [10-02] Broken 6-template bundle removed; keep est-time badges check
    const copyTplCount = document.querySelectorAll('[data-ob-copy-tpl]').length;
    const estBadgeCount = document.querySelectorAll('.ob-est-badge').length;

    return {
      hasDraft, hasReady, roleCount: roles.length, roleKeys,
      bannerLen: bannerTxt.trim().length,
      whyExpanded, whyPanelVisible,
      exCount: exBtns.length, draftLen: draftAfterEx.length,
      chipsHasP0: chipsTxt.includes('P0'),
      step2Active, copyTplCount, estBadgeCount,
    };
  })()`);
  assert(r07.hasDraft && r07.hasReady, 'Get Started home mounted with readiness strip');
  assert(r07.roleCount === 3 && r07.bannerLen > 10, 'Get Started role pills (solo/team/ops) update banner');
  assert(r07.whyExpanded && r07.whyPanelVisible, 'Inline 30s why-guide toggles cleanly');
  assert(r07.exCount === 4 && r07.draftLen > 10 && !r07.chipsHasP0, 'Quick example pills fill draft and default to P1 without keyword auto-P0');
  assert(r07.step2Active, 'Keyboard 1-5 navigation activates checklist step');
  assert(r07.copyTplCount === 0 && r07.estBadgeCount === 5, 'Broken starter templates removed & 5 est-time badges present');
  await sleep(200);
  await checkOverflow('1440-light-onboarding-home');

  await evalJs(`document.documentElement.setAttribute('data-theme', 'dark')`);
  await sleep(160);
  await checkOverflow('1440-dark-onboarding-home');

  // 2. Connect / Add Device Modal 2.0 (ONB-R08: 5 MCP Presets, Live /health Check, 4-step Progress, 3 OS Tabs, E2EE Relay Toggle — strictly read-only!)
  await evalJs(`document.querySelector('[data-tab="devices"]')?.click()`);
  await sleep(320);
  await evalJs(`document.getElementById('btnAddDevice')?.click()`);
  await sleep(280);
  const r08 = await evalJs(`(async () => {
    const hasTabs = Boolean(document.getElementById('tabOnbMcp') && document.getElementById('tabOnbInstaller'));
    const stepCount = document.querySelectorAll('#onbStepper [data-onb-st]').length;
    const mcpBtns = Array.from(document.querySelectorAll('[data-mcp-client]'));
    const paths = [];
    for (const b of mcpBtns) {
      b.click();
      paths.push(document.getElementById('onbMcpConfigPathVal')?.textContent || '');
    }
    mcpBtns[0]?.click();

    // Live read-only /health check
    document.getElementById('btnOnbLiveCheck')?.click();
    await new Promise(r => setTimeout(r, 260));
    const liveTxt = document.getElementById('onbLiveCheckResult')?.textContent || '';

    // Installer tab: 3 OS buttons + Blind E2EE Relay toggle
    document.getElementById('tabOnbInstaller')?.click();
    const osBtns = Array.from(document.querySelectorAll('[data-inst-os]'));
    osBtns.forEach(b => b.click());
    const relayChk = document.getElementById('chkOnbRelayAutoFill');
    if (relayChk && !relayChk.checked) relayChk.click();
    await new Promise(r => setTimeout(r, 150));
    const relayVisible = !document.getElementById('onbRelayFlagsWrap')?.hidden;
    const relayCode = document.getElementById('onbRelayFlagsCode')?.textContent || '';

    document.getElementById('tabOnbMcp')?.click();
    return {
      hasTabs, stepCount,
      mcpPresetCount: mcpBtns.length,
      uniquePaths: new Set(paths.filter(Boolean)).size,
      liveHasMs: liveTxt.includes('ms'),
      osCount: osBtns.length,
      relayVisible,
      relayHasVar: relayCode.includes('PEERS_RELAY_URL'),
    };
  })()`);
  assert(r08.hasTabs && r08.stepCount === 4, 'Connect Modal 2.0 has MCP/Installer tabs & 4-step progress');
  assert(r08.mcpPresetCount === 5 && r08.uniquePaths === 5, 'Connect Modal 2.0 has 5 MCP presets with distinct config paths');
  assert(r08.liveHasMs, 'Live /health self-check reports latency in ms');
  assert(r08.osCount === 3 && r08.relayVisible && r08.relayHasVar, 'Installer tab has 3 OS buttons & Blind E2EE Relay auto-fill');
  await sleep(160);
  await checkOverflow('1440-dark-connect-modal');
  await evalJs(`document.documentElement.setAttribute('data-theme', 'light')`);
  await sleep(150);
  await checkOverflow('1440-light-connect-modal');
  await evalJs(`document.getElementById('btnCloseModal')?.click()`);
  await sleep(180);

  // 3. In-App Manual & Self-Diagnosis Doctor Modal (ONB-R09: 4 tabs, Doctor checks, 5 accordions, read-only recheck)
  await evalJs(`document.getElementById('btnOpenGuideModal')?.click()`);
  await sleep(260);
  const r09Guide = await evalJs(`(async () => {
    const tabs = Array.from(document.querySelectorAll('[data-guide-tab]'));
    const tabKeys = tabs.map(t => t.dataset.guideTab);
    for (const t of tabs) t.click();
    await new Promise(r => setTimeout(r, 220));
    document.getElementById('btnDoctorRecheck')?.click();
    await new Promise(r => setTimeout(r, 220));
    const checkRows = document.querySelectorAll('.doc-check-row').length;
    const accList = Array.from(document.querySelectorAll('details.doc-acc'));
    if (accList[0]) accList[0].open = true;
    const hasCopyReport = Boolean(document.getElementById('btnDoctorCopyReport'));
    return { tabCount: tabs.length, tabKeys, checkRows, accCount: accList.length, hasCopyReport };
  })()`);
  assert(r09Guide.tabCount === 4, 'Guide/Doctor modal has 4 accessible tabs');
  assert(r09Guide.checkRows >= 7 && r09Guide.accCount === 5 && r09Guide.hasCopyReport, 'Doctor has 7 checks, 5 troubleshooting accordions, and redacted report copy');
  await checkOverflow('1440-light-guide-modal');
  await evalJs(`document.documentElement.setAttribute('data-theme', 'dark')`);
  await sleep(150);
  await checkOverflow('1440-dark-guide-modal');
  await evalJs(`document.getElementById('btnCloseModal')?.click()`);
  await sleep(180);

  // 4. + 프로젝트 Modal Quick Starter Presets (ONB-R09: open -> click preset -> verify filled -> close without submitting!)
  await evalJs(`document.getElementById('btnNewProjectTop')?.click()`);
  await sleep(220);
  const r09Proj = await evalJs(`(() => {
    const presets = Array.from(document.querySelectorAll('[data-proj-preset]'));
    presets[1]?.click(); // 웹 + API 서비스
    return {
      presetCount: presets.length,
      branch: document.getElementById('mpBranch')?.value || '',
      env: document.getElementById('mpEnv')?.value || '',
      descLen: (document.getElementById('mpDesc')?.value || '').trim().length,
    };
  })()`);
  assert(r09Proj.presetCount === 3 && r09Proj.branch === 'main' && r09Proj.descLen > 10, 'Project modal 3 quick starter presets fill branch/env/description');
  await checkOverflow('1440-dark-project-modal');
  await evalJs(`document.getElementById('btnCloseModal')?.click()`);
  await sleep(160);

  // 5. Laptop (1280x800) & Tablet (1024x768) Onboarding, Connect & Guide Check
  for (const vp of [{ w: 1280, h: 800, tag: '1280' }, { w: 1024, h: 768, tag: '1024' }]) {
    await send('Emulation.setDeviceMetricsOverride', { width: vp.w, height: vp.h, deviceScaleFactor: 1, mobile: false });
    await evalJs(`document.getElementById('btnOpenOnboardingFooter')?.click()`);
    await sleep(240);
    await checkOverflow(`${vp.tag}-dark-onboarding`);
    await evalJs(`document.querySelector('[data-tab="devices"]')?.click()`);
    await sleep(240);
    await evalJs(`document.getElementById('btnAddDevice')?.click()`);
    await sleep(220);
    await checkOverflow(`${vp.tag}-dark-connect-modal`);
    await evalJs(`document.getElementById('btnCloseModal')?.click()`);
    await sleep(140);
    await evalJs(`document.getElementById('btnOpenGuideModal')?.click()`);
    await sleep(200);
    await checkOverflow(`${vp.tag}-dark-guide-modal`);
    await evalJs(`document.getElementById('btnCloseModal')?.click()`);
    await sleep(140);
  }

  // 6. Mobile (390x844, focus layout) Onboarding, Connect & Guide Modal Check
  await evalJs(`document.querySelector('[data-layout="focus"]')?.click()`);
  await send('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await evalJs(`document.getElementById('btnOpenOnboardingFooter')?.click()`);
  await sleep(280);
  await checkOverflow('390-mobile-onboarding');
  await evalJs(`document.querySelector('[data-tab="devices"]')?.click()`);
  await sleep(240);
  await evalJs(`document.getElementById('btnAddDevice')?.click()`);
  await sleep(240);
  await checkOverflow('390-mobile-connect-modal');
  await evalJs(`document.getElementById('btnCloseModal')?.click()`);
  await sleep(160);
  await evalJs(`document.getElementById('btnOpenGuideModal')?.click()`);
  await sleep(240);
  await evalJs(`document.querySelector('[data-guide-tab="doctor"]')?.click()`);
  await sleep(200);
  await checkOverflow('390-mobile-guide-modal');
  await evalJs(`document.getElementById('btnCloseModal')?.click()`);

  const summary = {
    ok: consoleErrors.length === 0 && pageErrors.length === 0 && failedRequests.length === 0 && overflowIssues.length === 0,
    console_errors: consoleErrors,
    page_errors: pageErrors,
    failed_requests: failedRequests,
    overflow_issues: overflowIssues,
    assertions_count: assertions.length,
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
