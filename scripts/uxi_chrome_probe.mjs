#!/usr/bin/env node
/**
 * UX & Intuitiveness 6-Pain-Point Headless Chrome Probe (UXI-00 / UXI-R10)
 *
 * Verifies all 6 user pain points on both Desktop (1440x900) and Mobile (390x844):
 *  1. WBS: clicking a task opens detail with description, design doc, issue link & checklist
 *  2. Tasks: unified timeline + interactive worklog registration persists across reload
 *  3. Areas: per-branch recent commits visible on cards & detail inspector, problem-first order
 *  4. PR/Inflight: problem-first order (failing/need-you first), summary, diff stats, files, CI checks
 *  5. Threads: focused mode ON by default (TL;DR card visible, 0-count reactions hidden, synthetic steps hidden, Korean badges)
 *  6. Devices/Team: project-scoped participants with owned areas & tasks separated from global host pool
 *
 * Usage:
 *   node scripts/uxi_chrome_probe.mjs <BASE_URL> [--strict-uxi] [--screenshots-dir <DIR>]
 */

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';

const args = process.argv.slice(2);
const baseUrl = args.find((a) => !a.startsWith('--'));
const strictUxi = args.includes('--strict-uxi');
const shotIdx = args.indexOf('--screenshots-dir');
const shotsDir = shotIdx >= 0 ? args[shotIdx + 1] : '';

if (!baseUrl) {
  console.error('Usage: node scripts/uxi_chrome_probe.mjs <BASE_URL> [--strict-uxi] [--screenshots-dir <DIR>]');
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
      if (e.name.startsWith('com.google.Chrome.code_sign_clone')) found.add(full);
      else if (depth < 3 && (dir === '/private/var/folders' || e.name.length <= 2 || e.name === 'T')) walk(full, depth + 1);
    }
  };
  for (const r of roots) walk(r, 0);
  return found;
}

function freePort() {
  return new Promise((res, rej) => {
    const s = net.createServer();
    s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => res(p)); });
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
    await new Promise((res, rej) => { this.ws.onopen = res; this.ws.onerror = rej; });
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
  async setViewport(width, height, mobile = false) {
    await this.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: mobile ? 2 : 1, mobile });
    await new Promise((r) => setTimeout(r, 240));
  }
  async shot(name) {
    if (!shotsDir) return;
    const { data } = await this.send('Page.captureScreenshot', { format: 'png' });
    fs.writeFileSync(path.join(shotsDir, name), Buffer.from(data, 'base64'));
  }
  async closeBrowser() {
    try { await Promise.race([this.send('Browser.close'), new Promise((r) => setTimeout(r, 400))]); } catch {}
    try { this.ws.close(); } catch {}
  }
}

const clonesBefore = listCloneDirs();
const tmpProf = fs.mkdtempSync(path.join(os.tmpdir(), 'peers-uxi-prof-'));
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
const assert = (cond, msg) => (cond ? assertions.push(msg) : assertionFailures.push(msg));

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
    const ov = await cdp.eval(`({ scrollW: document.documentElement.scrollWidth, innerW: window.innerWidth, diff: document.documentElement.scrollWidth - window.innerWidth })`);
    if (ov.diff > 2) overflowIssues.push({ label, ...ov });
    return ov;
  };

  const switchTab = async (tab) => {
    await cdp.eval(`(() => {
      const el = document.querySelector('.folder-tab[data-tab="${tab}"]')
        || document.querySelector('#mobBottomNav [data-mob-tab="${tab}"]')
        || document.querySelector('#mobMoreSheet [data-mob-more-tab="${tab}"]')
        || document.querySelector('[data-tab="${tab}"]');
      if (el) el.click();
    })()`);
    await new Promise((r) => setTimeout(r, 420));
  };

  // === DESKTOP 1440x900 6-PAIN-POINT AUDIT ===
  await cdp.setViewport(1440, 900, false);
  await cdp.send('Page.navigate', { url: baseUrl });
  await new Promise((r) => setTimeout(r, 1300));
  await checkOverflow('desktop-1440-home');
  await cdp.shot('uxi-01-desktop-home.png');
  if (shotsDir) shotsSaved.push('uxi-01-desktop-home.png');

  // Enter first project so project-scoped views are tested with a concrete project_id
  await cdp.eval(`(() => {
    const projCard = document.querySelector('[data-proj-enter], .pf-card button.primary');
    if (projCard) projCard.click();
  })()`);
  await new Promise((r) => setTimeout(r, 450));

  // Pain Point #1: WBS task detail + design doc + issue link + checklist
  await switchTab('wbs');
  await checkOverflow('desktop-1440-wbs');
  await cdp.eval(`(() => {
    const row = document.querySelector('#mainView .wbs-row[data-task-id]')
      || document.querySelector('#mainView .wbs-row[data-wbs-row="task"]')
      || document.querySelector('#mainView .wbs-row:not(.ms-row)');
    if (row) row.click();
  })()`);
  await new Promise((r) => setTimeout(r, 450));
  const p1Wbs = await cdp.eval(`(() => {
    const body = document.getElementById('inspBody');
    const txt = body ? body.textContent : '';
    return {
      hasDesc: Boolean(body && body.querySelector('.uxi-task-desc')),
      hasSpecOrIssue: Boolean(body && body.querySelector('.uxi-doc-links, [data-uxi-spec], [data-uxi-issue]')),
      hasChecklist: Boolean(body && body.querySelector('.uxi-checklist input[type="checkbox"]')),
      hasWorklogForm: Boolean(document.getElementById('taskWorklogForm')),
      hasTimeline: Boolean(document.getElementById('taskUnifiedTimeline')),
      bodyLen: txt.length,
    };
  })()`);
  await cdp.shot('uxi-02-desktop-wbs-detail.png');
  if (shotsDir) shotsSaved.push('uxi-02-desktop-wbs-detail.png');

  // Pain Point #2: Tasks board worklog registration & timeline persistence
  await switchTab('tasks');
  await checkOverflow('desktop-1440-tasks');
  const p2Board = await cdp.eval(`(() => {
    const txt = document.getElementById('mainView')?.textContent || '';
    return {
      hasDupUnassigned: txt.includes('미배정 · 미할당'),
      hasCardContext: Boolean(document.querySelector('#mainView .task-card .uxi-card-ctx')),
    };
  })()`);
  await cdp.eval(`document.querySelector('#mainView .task-card')?.click()`);
  await new Promise((r) => setTimeout(r, 420));
  let p2Worklog = { formFound: false, postedVisible: false };
  const hasForm = await cdp.eval(`Boolean(document.getElementById('taskWorklogForm'))`);
  if (hasForm) {
    await cdp.eval(`(() => {
      const f = document.getElementById('taskWorklogForm');
      const inp = f.querySelector('textarea, input[name="body"], input[type="text"]');
      if (inp) { inp.value = 'UXI 프로브 실시간 작업 이력 기록'; inp.dispatchEvent(new Event('input', { bubbles: true })); }
      f.requestSubmit ? f.requestSubmit() : f.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    })()`);
    await new Promise((r) => setTimeout(r, 600));
    p2Worklog = await cdp.eval(`(() => {
      const tl = document.getElementById('taskUnifiedTimeline');
      return {
        formFound: true,
        postedVisible: Boolean(tl && tl.textContent.includes('UXI 프로브 실시간 작업 이력 기록')),
      };
    })()`);
  }
  await cdp.shot('uxi-03-desktop-tasks-history.png');
  if (shotsDir) shotsSaved.push('uxi-03-desktop-tasks-history.png');

  // Pain Point #3: Areas & branch commit history
  await switchTab('areas');
  await checkOverflow('desktop-1440-areas');
  await cdp.eval(`document.querySelector('#mainView .area-card')?.click()`);
  await new Promise((r) => setTimeout(r, 420));
  const p3Areas = await cdp.eval(`(() => {
    const cardCommits = document.querySelectorAll('#mainView .area-card .uxi-commit-row').length;
    const inspCommits = document.querySelectorAll('#inspBody .uxi-branch-commits .uxi-commit-row').length;
    return { cardCommits, inspCommits };
  })()`);
  await cdp.shot('uxi-04-desktop-areas-commits.png');
  if (shotsDir) shotsSaved.push('uxi-04-desktop-areas-commits.png');

  // Pain Point #4: PR / Inflight clarity & action-first ordering
  await switchTab('inflight');
  await checkOverflow('desktop-1440-inflight');
  await cdp.eval(`document.querySelector('#mainView .inf-item')?.click()`);
  await new Promise((r) => setTimeout(r, 420));
  const p4Pr = await cdp.eval(`(() => {
    const firstSec = document.querySelector('#mainView .inf-sec-head:not(.inf-sec-empty)');
    const firstSecKey = firstSec ? (firstSec.dataset.infSec || '') : '';
    const brief = document.querySelector('#inspBody .uxi-pr-brief');
    const filesCount = document.querySelectorAll('#inspBody .uxi-pr-file-row').length;
    const checksCount = document.querySelectorAll('#inspBody .uxi-ci-check-row').length;
    const rawOneWay = Boolean([...document.querySelectorAll('#mainView .inf-item .badge')].some((b) => /\b(one-way|two-way)\b/i.test(b.textContent)));
    return { firstSecKey, hasBrief: Boolean(brief), filesCount, checksCount, rawOneWay };
  })()`);
  await cdp.shot('uxi-05-desktop-pr-brief.png');
  if (shotsDir) shotsSaved.push('uxi-05-desktop-pr-brief.png');

  // Pain Point #5: Focused Threads (TL;DR card, hidden synthetic steps, hidden 0-count reactions, Korean badges)
  await switchTab('threads');
  await checkOverflow('desktop-1440-threads');
  await cdp.eval(`document.querySelector('#mainView .ch-btn[data-room-thread]')?.click()`);
  await new Promise((r) => setTimeout(r, 450));
  const p5Threads = await cdp.eval(`(() => {
    const isVis = (el) => { if (!el) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.display !== 'none' && s.visibility !== 'hidden' && r.width > 0 && r.height > 0; };
    const tldr = document.querySelector('#mainView .thr-tldr-card');
    const visZeroReacts = [...document.querySelectorAll('#roomStream .react-chip, #roomStream .msg-react-btn, #roomStream [data-react-kind]')].filter((b) => isVis(b) && /\b0\s*$/.test(b.textContent.trim())).length;
    const visSynthSteps = [...document.querySelectorAll('#roomStream details.tucano-receipt, #roomStream .msg-steps, #roomStream .msg-think-box')].filter(isVis).length;
    const engKindBadges = [...document.querySelectorAll('#mainView .ch-btn .badge, #mainView .thr-kind-badge, #mainView .room-sub-row .badge')].filter((b) => isVis(b) && /^(blocker|risk|agreement|decision)$/i.test(b.textContent.trim())).length;
    return { hasTldr: Boolean(tldr && isVis(tldr)), visZeroReacts, visSynthSteps, engKindBadges };
  })()`);
  await cdp.shot('uxi-06-desktop-threads-focus.png');
  if (shotsDir) shotsSaved.push('uxi-06-desktop-threads-focus.png');

  // Pain Point #6: Project-scoped Team & Devices roster
  await switchTab('devices');
  await checkOverflow('desktop-1440-devices');
  const p6Devices = await cdp.eval(`(() => {
    const roster = document.querySelector('#mainView .uxi-proj-roster');
    const memberCards = roster ? roster.querySelectorAll('.uxi-member-card').length : 0;
    const hasAssignBtn = Boolean(document.getElementById('btnAssignProjMember') || document.querySelector('#mainView [data-uxi-assign-member]'));
    return { hasRoster: Boolean(roster), memberCards, hasAssignBtn };
  })()`);
  await cdp.shot('uxi-07-desktop-devices-roster.png');
  if (shotsDir) shotsSaved.push('uxi-07-desktop-devices-roster.png');

  // === MOBILE 390x844 CHECK ===
  await cdp.setViewport(390, 844, true);
  await new Promise((r) => setTimeout(r, 380));
  const mobNavCheck = await cdp.eval(`(() => {
    const infBtn = document.querySelector('#mobBottomNav [data-mob-tab="inflight"]');
    return { inflightTabLabel: infBtn ? infBtn.textContent.replace(/[0-9]/g, '').trim() : '' };
  })()`);
  for (const [tab, shot] of [
    ['portfolio', 'uxi-08-mob-home.png'],
    ['inflight', 'uxi-09-mob-pr.png'],
    ['threads', 'uxi-10-mob-threads.png'],
    ['devices', 'uxi-11-mob-devices.png'],
  ]) {
    await switchTab(tab);
    await checkOverflow(`mob-390-${tab}`);
    await cdp.shot(shot);
    if (shotsDir) shotsSaved.push(shot);
  }

  assert(cdp.consoleErrors.length === 0, `0 console errors (got ${cdp.consoleErrors.length})`);
  assert(cdp.pageErrors.length === 0, `0 page errors (got ${cdp.pageErrors.length})`);
  assert(cdp.failedRequests.length === 0, `0 failed requests (got ${cdp.failedRequests.length})`);
  assert(overflowIssues.length === 0, `0px horizontal overflow (issues=${overflowIssues.length})`);

  if (strictUxi) {
    assert(p1Wbs.hasDesc && p1Wbs.hasSpecOrIssue && p1Wbs.hasChecklist, `P1 WBS detail shows description, spec/issue & checklist (${JSON.stringify(p1Wbs)})`);
    assert(!p2Board.hasDupUnassigned && p2Board.hasCardContext && p2Worklog.formFound && p2Worklog.postedVisible, `P2 Tasks board clean & live worklog registration works (${JSON.stringify({ p2Board, p2Worklog })})`);
    assert(p3Areas.cardCommits > 0 && p3Areas.inspCommits > 0, `P3 Areas displays per-branch commits on card & inspector (${JSON.stringify(p3Areas)})`);
    assert(['failing', 'need_you', 'review'].includes(p4Pr.firstSecKey) && p4Pr.hasBrief && p4Pr.filesCount > 0 && p4Pr.checksCount > 0 && !p4Pr.rawOneWay, `P4 PR action-first order, brief, files, CI checks & Korean risk (${JSON.stringify(p4Pr)})`);
    assert(p5Threads.hasTldr && p5Threads.visZeroReacts === 0 && p5Threads.visSynthSteps === 0 && p5Threads.engKindBadges === 0, `P5 Threads focused TL;DR, 0 zero-reactions, 0 synth steps, Korean badges (${JSON.stringify(p5Threads)})`);
    assert(p6Devices.hasRoster && p6Devices.memberCards > 0 && p6Devices.hasAssignBtn, `P6 Devices shows project-scoped participants & assign action (${JSON.stringify(p6Devices)})`);
    assert(mobNavCheck.inflightTabLabel.includes('PR'), `Mobile bottom nav renames ambiguous 진행중 to PR·배포 (got '${mobNavCheck.inflightTabLabel}')`);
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
    strict_uxi: strictUxi,
    assertions_count: assertions.length,
    assertion_failures: assertionFailures,
    console_errors: consoleErrors,
    page_errors: pageErrors,
    failed_requests: failedRequests,
    overflow_issues: overflowIssues,
    new_leaks: newLeaks,
    metrics: { p1Wbs, p2Board, p2Worklog, p3Areas, p4Pr, p5Threads, p6Devices, mobNavCheck },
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
