#!/usr/bin/env node
// Zero-dependency Node + Headless Chrome rule test for v0.2.8 Item 11.
// Loads any web/team.html (pass --html <path>) against a fixed synthetic fixture covering:
//   - late milestone
//   - blocked task
//   - silent device
//   - decision (needs_human)
//   - PR (open, CI failing)
//   - invited person
// Checks:
//   1. No raw IDs (mcp-, PER-, T-01, THR-) in visible text outside copy-ID controls / code blocks / hidden attrs.
//   2. Single 5-tab top nav (홈, 목표·일정, 할일, 결정, 팀), no #iconRail, no #opsToolsMenu.
//   3. Decisions view exposes exactly 2 mode buttons (확인할 일, 대화).
//   4. Key counts, statuses, and item names carry data-ref or data-noref="..." (or data-list / data-noref-check).
// Prints exact offender list and exits non-zero on failure.

import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import http from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(__dirname, '..');

function parseArgs(argv) {
  let htmlPath = join(REPO_ROOT, 'web', 'team.html');
  let verbose = false;
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--html') {
      const next = argv[i + 1];
      if (!next || next.startsWith('--')) {
        console.error('Error: --html requires a file path');
        process.exit(2);
      }
      htmlPath = resolve(next);
      i++;
    } else if (arg.startsWith('--html=')) {
      htmlPath = resolve(arg.slice('--html='.length));
    } else if (arg === '--verbose') {
      verbose = true;
    } else if (arg === '-h' || arg === '--help') {
      console.log('Usage: node scripts/test_v028_ref_rules.mjs [--html <path/to/team.html>] [--verbose]');
      process.exit(0);
    } else {
      console.error(`Unknown argument: ${arg}`);
      process.exit(2);
    }
  }
  return { htmlPath, verbose };
}

function buildSyntheticFixture(now = Date.now()) {
  const MIN = 60 * 1000;
  const HOUR = 60 * MIN;
  const DAY = 24 * HOUR;
  const dayIso = (ms) => new Date(ms).toISOString().slice(0, 10);

  const projectId = 'proj-alpha';
  const areaId = 'area-core';
  const lateMsId = 'ms-late-01';
  const blockedTaskId = 'T-01';
  const prTaskId = 'T-02';
  const runTaskId = 'T-03';
  const silentHostId = 'mcp-silent-01';
  const onlineHostId = 'mcp-online-01';
  const decisionThreadId = 'THR-01';
  const invitedPersonId = 'PER-01';

  const project = {
    project_id: projectId,
    name: '알파 서비스',
    description: 'v0.2.8 규칙 검증용 고정 프로젝트',
    repo_url: 'https://github.com/example/alpha-service',
    default_branch: 'main',
    deploy_env: 'staging',
    deploy_url: 'https://alpha.example.com',
    ci_ready: true,
    ruleset_ready: true,
    drift_warn_n: 20,
    archived: false,
    created_at: now - 30 * DAY,
    updated_at: now - 5 * MIN,
    stats: {
      active_tasks: 3,
      blocked_tasks: 1,
      open_prs: 1,
      drift_count: 0,
      needs_human: 1,
      inbox_count: 3,
    },
  };

  const milestone = {
    milestone_id: lateMsId,
    project_id: projectId,
    title: '결제 베타 오픈',
    description: '결제 API 연동 완료 목표',
    due_date: dayIso(now - 3 * DAY),
    due_at: now - 3 * DAY,
    status: 'active',
    health: 'late',
    progress_pct: 40,
    task_count: 3,
    done_count: 0,
    blocked_count: 1,
    created_at: now - 20 * DAY,
    updated_at: now - 1 * HOUR,
  };

  const area = {
    area_id: areaId,
    project_id: projectId,
    name: '결제 코어',
    path_prefix: 'src/billing/',
    owner_host_id: onlineHostId,
    owner_name: '맥북 프로',
    branch: 'feat/billing-core',
    drift_commits: 0,
    last_commit_at: now - 25 * MIN,
    status: 'active',
    active_task_count: 2,
    open_pr_count: 1,
  };

  const silentDevice = {
    host_id: silentHostId,
    display_name: '리눅스 워커',
    hostname: 'worker-a1',
    platform: 'linux',
    role: 'agent',
    status: 'silent',
    presence: 'silent',
    last_seen_at: now - 45 * MIN,
    last_heartbeat_at: now - 45 * MIN,
    project_ids: [projectId],
    person_id: '',
    current_task_id: blockedTaskId,
    revoked: false,
  };

  const onlineDevice = {
    host_id: onlineHostId,
    display_name: '맥북 프로',
    hostname: 'macbook-pro',
    platform: 'darwin',
    role: 'agent',
    status: 'online',
    presence: 'online',
    last_seen_at: now - 15 * 1000,
    last_heartbeat_at: now - 15 * 1000,
    project_ids: [projectId],
    person_id: '',
    current_task_id: runTaskId,
    revoked: false,
  };

  const invitedPerson = {
    person_id: invitedPersonId,
    display_name: '민수',
    email: 'minsu@example.com',
    role: 'member',
    status: 'invited',
    invite_pending: true,
    invited_at: now - 2 * DAY,
    project_ids: [projectId],
    device_count: 0,
    devices: [],
  };

  const blockedTask = {
    task_id: blockedTaskId,
    project_id: projectId,
    milestone_id: lateMsId,
    area_id: areaId,
    title: '웹훅 재시도 오류 수정',
    description: '외부 샌드박스 키가 없어 재현이 막혀 있습니다.',
    status: 'blocked',
    priority: 'P1',
    block_reason: '샌드박스 결제 키 발급 대기',
    host_id: silentHostId,
    assignee_host_id: silentHostId,
    assignee_name: '리눅스 워커',
    assignee_person_id: null,
    pr_number: null,
    branch: 'fix/webhook-retry',
    created_at: now - 5 * DAY,
    updated_at: now - 50 * MIN,
    due_date: dayIso(now - 1 * DAY),
    due_at: now - 1 * DAY,
  };

  const prTask = {
    task_id: prTaskId,
    project_id: projectId,
    milestone_id: lateMsId,
    area_id: areaId,
    title: '영수증 PDF 내보내기',
    description: 'PR #42 CI 검사 실패 확인 필요',
    status: 'verifying',
    priority: 'P1',
    host_id: onlineHostId,
    assignee_host_id: onlineHostId,
    assignee_name: '맥북 프로',
    pr_number: 42,
    pr_url: 'https://github.com/example/alpha-service/pull/42',
    pr_state: 'open',
    ci_status: 'failure',
    need_you: true,
    need_you_reason: 'CI 실패 — 로그 확인 필요',
    branch: 'feat/receipt-pdf',
    created_at: now - 4 * DAY,
    updated_at: now - 10 * MIN,
  };

  const runningTask = {
    task_id: runTaskId,
    project_id: projectId,
    milestone_id: lateMsId,
    area_id: areaId,
    title: '정산 집계 쿼리 최적화',
    description: '인덱스 적용 후 속도 측정 중',
    status: 'running',
    priority: 'P2',
    host_id: onlineHostId,
    assignee_host_id: onlineHostId,
    assignee_name: '맥북 프로',
    pr_number: null,
    branch: 'perf/settlement-query',
    created_at: now - 2 * DAY,
    updated_at: now - 2 * MIN,
  };

  const decisionThread = {
    thread_id: decisionThreadId,
    project_id: projectId,
    task_id: blockedTaskId,
    area_id: areaId,
    title: '결제 재시도 한도 정책 확정',
    summary: '최대 3회 vs 5회 지수 백오프 선택이 필요합니다.',
    status: 'needs_human',
    decision_class: 'one_way',
    kind: 'adr',
    urgency: 'high',
    impact: 'high',
    author_host_id: onlineHostId,
    author_name: '맥북 프로',
    message_count: 2,
    created_at: now - 18 * HOUR,
    updated_at: now - 20 * MIN,
    messages: [
      {
        message_id: 'msg-01',
        thread_id: decisionThreadId,
        author: '맥북 프로',
        author_type: 'agent',
        body: '결제 웹훅 실패 시 재시도 횟수를 3회로 둘지 5회로 둘지 결정이 필요합니다.',
        created_at: now - 18 * HOUR,
      },
      {
        message_id: 'msg-02',
        thread_id: decisionThreadId,
        author: '리눅스 워커',
        author_type: 'agent',
        body: '중복 청구는 멱등 키로 차단되므로 운영 알림 기준을 확정해 주세요.',
        created_at: now - 20 * MIN,
      },
    ],
  };

  const inflightItems = [
    {
      id: prTaskId,
      task_id: prTaskId,
      project_id: projectId,
      milestone_id: lateMsId,
      area_id: areaId,
      area_name: '결제 코어',
      title: '영수증 PDF 내보내기',
      stage: 'failing',
      status: 'verifying',
      pr_number: 42,
      pr_url: 'https://github.com/example/alpha-service/pull/42',
      pr_state: 'open',
      ci_status: 'failure',
      ci_summary: 'unit-tests failed',
      need_you: true,
      need_you_reason: 'CI 실패 — 확인 필요',
      host_id: onlineHostId,
      assignee: { host_id: onlineHostId, display_name: '맥북 프로' },
      assignee_person_id: null,
      branch: 'feat/receipt-pdf',
      updated_at: now - 10 * MIN,
      created_at: now - 4 * DAY,
    },
  ];

  const inboxItems = [
    {
      id: decisionThreadId,
      kind: 'decision',
      kind_label: '결정',
      project_id: projectId,
      task_id: blockedTaskId,
      thread_id: decisionThreadId,
      title: '결제 재시도 한도 정책 확정',
      reason: '승인 필수 결정 대기',
      tone: 'warn',
      created_at: now - 18 * HOUR,
      updated_at: now - 20 * MIN,
      target: { kind: 'decision', id: decisionThreadId },
    },
    {
      id: blockedTaskId,
      kind: 'blocked',
      kind_label: '막힘',
      project_id: projectId,
      task_id: blockedTaskId,
      title: '웹훅 재시도 오류 수정',
      reason: '샌드박스 결제 키 발급 대기',
      tone: 'danger',
      created_at: now - 5 * DAY,
      updated_at: now - 50 * MIN,
      target: { kind: 'task', id: blockedTaskId },
    },
    {
      id: `pr:${prTaskId}`,
      kind: 'pr',
      kind_label: 'PR 실패',
      project_id: projectId,
      task_id: prTaskId,
      pr_number: 42,
      title: '영수증 PDF 내보내기',
      reason: 'CI 실패 — 확인 필요',
      tone: 'danger',
      created_at: now - 4 * DAY,
      updated_at: now - 10 * MIN,
      target: { kind: 'pr', id: String(42) },
    },
  ];

  return {
    projects: [project],
    milestones: [milestone],
    areas: [area],
    devices: [onlineDevice, silentDevice],
    people: [invitedPerson],
    tasks: [blockedTask, prTask, runningTask],
    threads: [decisionThread],
    inflight: inflightItems,
    inbox: inboxItems,
    ids: {
      projectId,
      areaId,
      lateMsId,
      blockedTaskId,
      prTaskId,
      runTaskId,
      silentHostId,
      onlineHostId,
      decisionThreadId,
      invitedPersonId,
    },
  };
}

function startFixtureServer(htmlContent, fixture) {
  const sendJson = (res, data, code = 200) => {
    const body = JSON.stringify(data);
    res.writeHead(code, {
      'Content-Type': 'application/json; charset=utf-8',
      'Cache-Control': 'no-store',
    });
    res.end(body);
  };

  const server = http.createServer((req, res) => {
    const u = new URL(req.url || '/', 'http://127.0.0.1');
    const p = u.pathname;

    if (p === '/' || p === '/team' || p === '/team.html') {
      res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-store' });
      res.end(htmlContent);
      return;
    }
    if (p === '/favicon.ico') {
      res.writeHead(204);
      res.end();
      return;
    }
    if (p === '/api/events' || p === '/api/stream') {
      res.writeHead(200, {
        'Content-Type': 'text/event-stream; charset=utf-8',
        'Cache-Control': 'no-cache',
        Connection: 'keep-alive',
      });
      res.write(': connected\n\n');
      const iv = setInterval(() => {
        try { res.write(': ping\n\n'); } catch {}
      }, 15000);
      req.on('close', () => clearInterval(iv));
      return;
    }
    if (p === '/api/auth/me') {
      sendJson(res, { authenticated: true, auth_required: false, user: { username: 'tester', role: 'owner' } });
      return;
    }
    if (p === '/api/meta' || p === '/api/health') {
      sendJson(res, { ok: true, version: '0.2.8', demo: false, now: Date.now() });
      return;
    }
    if (p === '/api/projects') {
      sendJson(res, { projects: fixture.projects, items: fixture.projects });
      return;
    }
    if (p === '/api/team/overview') {
      sendJson(res, {
        projects: fixture.projects,
        summary: {
          project_count: 1,
          active_tasks: 3,
          blocked_tasks: 1,
          open_prs: 1,
          needs_human: 1,
          drift_count: 0,
          inbox_count: fixture.inbox.length,
        },
        milestones: fixture.milestones,
        devices: fixture.devices,
        threads: fixture.threads,
        tasks: fixture.tasks,
        areas: fixture.areas,
        inbox: fixture.inbox,
        recent_events: [],
        demo: false,
      });
      return;
    }
    if (p === '/api/team/flow') {
      sendJson(res, { days: [], completed_total: 0, created_total: 3, series: [] });
      return;
    }
    if (p === '/api/milestones') {
      sendJson(res, { milestones: fixture.milestones, items: fixture.milestones });
      return;
    }
    if (p === '/api/wbs') {
      sendJson(res, {
        project_id: fixture.ids.projectId,
        milestones: fixture.milestones.map((m) => ({
          ...m,
          tasks: fixture.tasks.filter((t) => t.milestone_id === m.milestone_id),
        })),
        tasks: fixture.tasks,
        unassigned_tasks: [],
      });
      return;
    }
    if (p === '/api/areas') {
      sendJson(res, { areas: fixture.areas, items: fixture.areas });
      return;
    }
    if (p === '/api/inflight') {
      sendJson(res, {
        items: fixture.inflight,
        prs: fixture.inflight,
        failing: fixture.inflight,
        need_you: fixture.inflight,
        review: [],
        queued: [],
        merged: [],
        landed: [],
      });
      return;
    }
    if (p === '/api/threads') {
      sendJson(res, { threads: fixture.threads, items: fixture.threads });
      return;
    }
    if (p.startsWith('/api/threads/')) {
      const tid = decodeURIComponent(p.slice('/api/threads/'.length));
      const found = fixture.threads.find((t) => t.thread_id === tid) || fixture.threads[0];
      sendJson(res, { ...found, thread: found, messages: found.messages || [] });
      return;
    }
    if (p === '/api/tasks') {
      sendJson(res, { tasks: fixture.tasks, items: fixture.tasks });
      return;
    }
    if (p.startsWith('/api/tasks/') && p.endsWith('/audit')) {
      sendJson(res, { events: [], items: [] });
      return;
    }
    if (p.startsWith('/api/tasks/')) {
      const tid = decodeURIComponent(p.slice('/api/tasks/'.length));
      const found = fixture.tasks.find((t) => t.task_id === tid) || fixture.tasks[0];
      sendJson(res, { ...found, task: found });
      return;
    }
    if (p === '/api/devices') {
      sendJson(res, { devices: fixture.devices, items: fixture.devices });
      return;
    }
    if (p === '/api/people') {
      sendJson(res, {
        people: fixture.people,
        items: fixture.people,
        sign_in_enabled: true,
      });
      return;
    }
    if (p === '/api/inbox') {
      sendJson(res, { items: fixture.inbox, count: fixture.inbox.length, inbox: fixture.inbox });
      return;
    }
    sendJson(res, { ok: true, items: [] });
  });

  return new Promise((resolvePromise, rejectPromise) => {
    server.on('error', rejectPromise);
    server.listen(0, '127.0.0.1', () => {
      const addr = server.address();
      resolvePromise({ server, url: `http://127.0.0.1:${addr.port}/` });
    });
  });
}

const CHROME_CANDIDATES = [
  process.env.CHROME_BIN,
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/usr/bin/google-chrome',
  '/usr/bin/chromium',
  '/usr/bin/chromium-browser',
].filter(Boolean);

const chromeBin = CHROME_CANDIDATES.find((p) => existsSync(p));

function getCloneDirs() {
  const dir = join(dirname(tmpdir().replace(/\/+$/, '')), 'X', 'com.google.Chrome.code_sign_clone');
  if (!existsSync(dir)) return new Set();
  try {
    return new Set(readdirSync(dir).filter((n) => n.startsWith('code_sign_clone.')).map((n) => join(dir, n)));
  } catch {
    return new Set();
  }
}

async function waitForWsUrl(debugPort, stderrRef) {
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
    await new Promise((r) => setTimeout(r, 120));
  }
  throw new Error(`Chrome CDP failed to start on port ${debugPort}: ${stderrRef()}`);
}

const { htmlPath, verbose } = parseArgs(process.argv.slice(2));
if (!existsSync(htmlPath)) {
  console.error(`Error: HTML file not found: ${htmlPath}`);
  process.exit(2);
}
if (!chromeBin) {
  console.error('Error: Chrome/Chromium binary not found (set CHROME_BIN)');
  process.exit(2);
}

const htmlContent = readFileSync(htmlPath, 'utf8');
const fixture = buildSyntheticFixture();
const { server, url } = await startFixtureServer(htmlContent, fixture);

const debugPort = 29000 + Math.floor(Math.random() * 4000);
const userDataDir = mkdtempSync(join(tmpdir(), 'peers-v028-ref-rules-'));
const clonesBefore = getCloneDirs();
let chromeStderr = '';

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
chrome.stderr.on('data', (d) => { chromeStderr += d.toString(); });

let ws = null;
let cleaned = false;
function cleanup() {
  if (cleaned) return;
  cleaned = true;
  try { if (ws) ws.close(); } catch {}
  try { if (chrome.exitCode === null) chrome.kill('SIGTERM'); } catch {}
  try { rmSync(userDataDir, { recursive: true, force: true }); } catch {}
  const clonesAfter = getCloneDirs();
  for (const d of clonesAfter) {
    if (!clonesBefore.has(d)) {
      try { rmSync(d, { recursive: true, force: true }); } catch {}
    }
  }
  try { server.close(); } catch {}
}

process.on('exit', cleanup);
process.on('SIGINT', () => { cleanup(); process.exit(130); });
process.on('SIGTERM', () => { cleanup(); process.exit(143); });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// In-page audit helpers executed in Chrome for each rendered view/inspector.
const AUDIT_VIEW_FN = `function auditCurrentView(viewName) {
  const RAW_ID_RE = /\\b(?:mcp-[A-Za-z0-9_-]+|PER-[A-Za-z0-9_-]+|T-\\d{2,}|THR-[A-Za-z0-9_-]+)\\b/g;

  function isVisible(el) {
    if (!el || el.nodeType !== 1) return false;
    if (el.hidden || el.getAttribute('aria-hidden') === 'true') return false;
    const cs = getComputedStyle(el);
    if (cs.display === 'none' || cs.visibility === 'hidden' || parseFloat(cs.opacity) === 0) return false;
    if (el.classList && el.classList.contains('sr-only')) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }

  function isInsideExcludedForRawId(el) {
    let cur = el;
    while (cur && cur.nodeType === 1) {
      const tag = cur.tagName;
      if (tag === 'CODE' || tag === 'PRE' || tag === 'KBD' || tag === 'SCRIPT' || tag === 'STYLE' || tag === 'NOSCRIPT') {
        return true;
      }
      if (cur.id === 'btnInspCopyId' || cur.hasAttribute('data-copy-id')) return true;
      const title = (cur.getAttribute('title') || '');
      const aria = (cur.getAttribute('aria-label') || '');
      const txt = (cur.textContent || '');
      if (/번호\\s*복사|ID\\s*복사/i.test(title) || /번호\\s*복사|ID\\s*복사/i.test(aria)) return true;
      if (tag === 'BUTTON' && /번호\\s*복사|ID\\s*복사/i.test(txt)) return true;
      if (cur.classList && cur.classList.contains('copy-id-wrap')) return true;
      cur = cur.parentElement;
    }
    return false;
  }

  // 1. Raw ID offenders in visible text nodes
  const rawIdOffenders = [];
  const roots = [document.getElementById('mainView'), document.getElementById('rightInspector')].filter(Boolean);
  for (const root of roots) {
    if (!isVisible(root)) continue;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) {
      const val = (node.nodeValue || '').trim();
      if (!val) continue;
      RAW_ID_RE.lastIndex = 0;
      const matches = val.match(RAW_ID_RE);
      if (!matches) continue;
      const parent = node.parentElement;
      if (!parent || !isVisible(parent)) continue;
      if (isInsideExcludedForRawId(parent)) continue;
      for (const m of matches) {
        rawIdOffenders.push({
          view: viewName,
          match: m,
          tag: parent.tagName.toLowerCase(),
          cls: String(parent.getAttribute('class') || '').slice(0, 60),
          text: val.slice(0, 120),
        });
      }
    }
  }

  // 2. data-ref / data-noref offenders for key counts, statuses, and item names
  const KEY_SELECTORS = [
    ['count', '#mainView .mini-cell, #mainView .kpi-card .k-val, #mainView .hm-working-sub-btn, #mainView .hm-unassigned-more, #mainView .hm-inbox-cnt'],
    ['status', '#mainView .hm-kind-pill, #mainView .traffic-pill, #mainView .hm-ms-meta-empty, #mainView .pf-card .badge'],
    ['item-name', '#mainView .hm-inbox-title, #mainView .hm-ms-title, #mainView .hm-unassigned-chip, #mainView .hm-person-name, #mainView .task-card, #mainView .wbs-row, #mainView .mob-dev-card-title, #mainView .inf-item-title, #mainView .insp-ref-row-title'],
    ['inspector-item', '#rightInspector .insp-ref-row-title, #rightInspector .uxi-link-chip'],
  ];

  function hasRefOrNoRef(el) {
    let cur = el;
    let depth = 0;
    while (cur && cur.nodeType === 1 && depth < 4) {
      if (cur.hasAttribute('data-ref') && String(cur.getAttribute('data-ref') || '').trim().length > 0) return true;
      if (cur.hasAttribute('data-noref') && String(cur.getAttribute('data-noref') || '').trim().length > 0) return true;
      if (cur.hasAttribute('data-list') && String(cur.getAttribute('data-list') || '').trim().length > 0) return true;
      if (cur.getAttribute('data-noref-check') === 'ok') return true;
      cur = cur.parentElement;
      depth++;
    }
    // Also accept if a direct interactive child inside a wrapper card carries data-ref / data-noref / data-list
    if (el.querySelector && el.querySelector(':scope > [data-ref], :scope > [data-noref], :scope > [data-list], :scope > a[href]')) {
      return true;
    }
    return false;
  }

  const refOffenders = [];
  const seen = new Set();
  for (const [role, selector] of KEY_SELECTORS) {
    for (const el of document.querySelectorAll(selector)) {
      if (!isVisible(el)) continue;
      if (seen.has(el)) continue;
      seen.add(el);
      const txt = (el.innerText || el.textContent || '').replace(/\\s+/g, ' ').trim();
      if (!txt) continue;
      if (hasRefOrNoRef(el)) continue;
      refOffenders.push({
        view: viewName,
        role,
        tag: el.tagName.toLowerCase(),
        cls: String(el.getAttribute('class') || '').slice(0, 80),
        text: txt.slice(0, 100),
      });
    }
  }

  return { view: viewName, rawIdOffenders, refOffenders };
}`;

let exitCode = 1;
try {
  const wsUrl = await waitForWsUrl(debugPort, () => chromeStderr.slice(-400));
  ws = new WebSocket(wsUrl);
  await new Promise((res, rej) => {
    ws.addEventListener('open', res, { once: true });
    ws.addEventListener('error', rej, { once: true });
  });

  let nextId = 1;
  const pending = new Map();
  const pageErrors = [];
  ws.addEventListener('message', (ev) => {
    const msg = JSON.parse(ev.data.toString());
    if (msg.id && pending.has(msg.id)) {
      const { resolve: r, reject: j } = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) j(new Error(msg.error.message || JSON.stringify(msg.error)));
      else r(msg.result);
    } else if (msg.method === 'Runtime.exceptionThrown') {
      const ex = msg.params?.exceptionDetails;
      pageErrors.push(`${ex?.text || 'exception'}: ${ex?.exception?.description || ''}`);
    }
  });

  const send = (method, params = {}) =>
    new Promise((res, rej) => {
      const id = nextId++;
      pending.set(id, { resolve: res, reject: rej });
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
  await send('Emulation.setDeviceMetricsOverride', {
    width: 1440,
    height: 900,
    deviceScaleFactor: 1,
    mobile: false,
  });

  await send('Page.navigate', { url });
  await sleep(600);
  await evalJs(`(async () => {
    const t0 = Date.now();
    while (Date.now() - t0 < 5000) {
      const main = document.getElementById('mainView');
      if (main && (main.innerText || '').trim().length > 10) break;
      await new Promise((r) => setTimeout(r, 100));
    }
  })()`);
  await sleep(300);

  const navAudit = await evalJs(`(() => {
    const tabs = Array.from(document.querySelectorAll('#folderTabs .folder-tab')).map((el) => {
      const clone = el.cloneNode(true);
      clone.querySelectorAll('.ft-badge, .ft-num, .sr-only').forEach((n) => n.remove());
      return (clone.textContent || '').replace(/\\s+/g, ' ').trim();
    });
    return {
      tabs,
      hasIconRail: Boolean(document.getElementById('iconRail')),
      hasOpsToolsMenu: Boolean(document.getElementById('opsToolsMenu')),
      mobMoreTabCount: document.querySelectorAll('[data-mob-more-tab]').length,
    };
  })()`);

  const allRawIdOffenders = [];
  const allRefOffenders = [];
  const viewsAudited = [];

  async function audit(name) {
    const res = await evalJs(`(${AUDIT_VIEW_FN})(${JSON.stringify(name)})`);
    viewsAudited.push(name);
    allRawIdOffenders.push(...res.rawIdOffenders);
    allRefOffenders.push(...res.refOffenders);
    if (verbose) {
      console.log(`[view] ${name}: rawIds=${res.rawIdOffenders.length} missingRef=${res.refOffenders.length}`);
    }
  }

  async function clickTab(tab) {
    const ok = await evalJs(`(() => {
      const btn = document.querySelector('.folder-tab[data-tab="${tab}"]') || document.querySelector('[data-tab="${tab}"]');
      if (!btn) return false;
      btn.click();
      return true;
    })()`);
    await sleep(300);
    return ok;
  }

  // 1. Home + project inspector
  await clickTab('portfolio');
  await audit('home');
  const pfClicked = await evalJs(`(() => {
    const card = document.querySelector('#mainView .pf-card .pf-title') || document.querySelector('#mainView .pf-card');
    if (!card) return false;
    card.click();
    return true;
  })()`);
  await sleep(300);
  if (pfClicked) await audit('home+project-inspector');

  // 2. WBS (late milestone + task inspector)
  await clickTab('wbs');
  await audit('wbs');
  const msClicked = await evalJs(`(() => {
    const row = document.querySelector('#mainView .wbs-ms-row, #mainView [data-wbs-row="ms"]');
    if (!row) return false;
    row.click();
    return true;
  })()`);
  await sleep(250);
  if (msClicked) await audit('wbs+milestone-inspector');

  // 3. Tasks (blocked task + inspector)
  await clickTab('tasks');
  await audit('tasks');
  const taskClicked = await evalJs(`(() => {
    const card = document.querySelector('#mainView .task-card[data-task-id="T-01"]') || document.querySelector('#mainView .task-card');
    if (!card) return false;
    card.click();
    return true;
  })()`);
  await sleep(250);
  if (taskClicked) await audit('tasks+blocked-task-inspector');

  // 4. Areas all-view (opened via inspector "영역 모두 보기")
  await clickTab('portfolio');
  const areaOpened = await evalJs(`(async () => {
    const card = document.querySelector('#mainView .pf-card .pf-title') || document.querySelector('#mainView .pf-card');
    if (card) card.click();
    await new Promise((r) => setTimeout(r, 200));
    const btn = document.querySelector('#rightInspector button[data-list="area"]')
      || Array.from(document.querySelectorAll('#rightInspector button, button')).find((b) => (b.textContent || '').includes('영역 모두 보기'));
    if (btn) { btn.click(); return true; }
    const fallback = document.querySelector('.folder-tab[data-tab="areas"]');
    if (fallback) { fallback.click(); return true; }
    return false;
  })()`);
  await sleep(320);
  if (areaOpened) {
    await audit('areas-all-view');
    await evalJs(`document.querySelector('#mainView .area-card, #mainView [data-area-id]')?.click()`);
    await sleep(220);
    await audit('areas+inspector');
  }

  // 5. PR all-view (opened via inspector "PR 모두 보기")
  await clickTab('portfolio');
  const prOpened = await evalJs(`(async () => {
    const card = document.querySelector('#mainView .pf-card .pf-title') || document.querySelector('#mainView .pf-card');
    if (card) card.click();
    await new Promise((r) => setTimeout(r, 200));
    const btn = document.querySelector('#rightInspector button[data-list="pr"]')
      || Array.from(document.querySelectorAll('#rightInspector button, button')).find((b) => (b.textContent || '').includes('PR 모두 보기'));
    if (btn) { btn.click(); return true; }
    const fallback = document.querySelector('.folder-tab[data-tab="inflight"]');
    if (fallback) { fallback.click(); return true; }
    return false;
  })()`);
  await sleep(320);
  if (prOpened) {
    await audit('pr-all-view');
    await evalJs(`document.querySelector('#mainView .inf-item, #mainView [data-pr-number]')?.click()`);
    await sleep(220);
    await audit('pr+inspector');
  }

  // 6. Decisions (2-view check: 확인할 일 / 대화)
  await clickTab('threads');
  const decisionsAudit = await evalJs(`(() => {
    const btns = Array.from(document.querySelectorAll('#threadModeSwitch button[data-thmode]'));
    return {
      modes: btns.map((b) => b.dataset.thmode || ''),
      labels: btns.map((b) => {
        const clone = b.cloneNode(true);
        clone.querySelectorAll('.mob-seg-cnt, .badge, .sr-only').forEach((n) => n.remove());
        return (clone.textContent || '').replace(/\\s+/g, ' ').trim();
      }),
      legacyModes: Array.from(document.querySelectorAll('[data-thmode="lanes"], [data-thmode="quadrant"], [data-thmode="table"]')).map((b) => b.dataset.thmode),
    };
  })()`);
  await audit('decisions-inbox');
  await evalJs(`document.querySelector('#threadModeSwitch button[data-thmode="room"]')?.click()`);
  await sleep(300);
  await evalJs(`document.querySelector('#mainView .ch-btn[data-room-thread]')?.click()`);
  await sleep(280);
  await audit('decisions-room');

  // 7. Team (silent device + invited person)
  await clickTab('devices');
  await audit('team');
  await evalJs(`(() => {
    const dev = document.querySelector('#mainView [data-ref="device:mcp-silent-01"]')
      || document.querySelector('#mainView [data-host-id="mcp-silent-01"]');
    if (dev) dev.click();
  })()`);
  await sleep(250);
  await audit('team+silent-device-inspector');
  await evalJs(`(() => {
    const per = document.querySelector('#mainView [data-ref="person:PER-01"]')
      || Array.from(document.querySelectorAll('#mainView button, #mainView tr')).find((el) => (el.textContent || '').includes('민수'));
    if (per) per.click();
  })()`);
  await sleep(250);
  await audit('team+invited-person-inspector');

  const expectedTabs = ['홈', '목표·일정', '할일', '결정', '팀'];
  const navFailures = [];
  if (JSON.stringify(navAudit.tabs) !== JSON.stringify(expectedTabs)) {
    navFailures.push(`Expected 5-tab top bar ${JSON.stringify(expectedTabs)}, got ${JSON.stringify(navAudit.tabs)}`);
  }
  if (navAudit.hasIconRail) navFailures.push('Removed #iconRail is still present');
  if (navAudit.hasOpsToolsMenu) navFailures.push('Removed #opsToolsMenu is still present');

  const decisionFailures = [];
  if (
    JSON.stringify(decisionsAudit.labels) !== JSON.stringify(['확인할 일', '대화']) ||
    decisionsAudit.legacyModes.length > 0
  ) {
    decisionFailures.push(
      `Expected Decisions 2-view ["확인할 일","대화"] with no legacy modes, got labels=${JSON.stringify(decisionsAudit.labels)} modes=${JSON.stringify(decisionsAudit.modes)} legacy=${JSON.stringify(decisionsAudit.legacyModes)}`
    );
  }

  const ok =
    navFailures.length === 0 &&
    decisionFailures.length === 0 &&
    allRawIdOffenders.length === 0 &&
    allRefOffenders.length === 0;

  const report = {
    ok,
    html: htmlPath,
    views_audited: viewsAudited,
    page_errors: pageErrors,
    nav_audit: navAudit,
    nav_failures: navFailures,
    decisions_audit: decisionsAudit,
    decision_failures: decisionFailures,
    raw_id_offenders_count: allRawIdOffenders.length,
    raw_id_offenders: allRawIdOffenders,
    ref_offenders_count: allRefOffenders.length,
    ref_offenders: allRefOffenders,
  };

  console.log(JSON.stringify(report, null, 2));
  exitCode = ok ? 0 : 1;
} catch (err) {
  console.error('TEST_ERROR:', err?.stack || err);
  exitCode = 1;
} finally {
  try { await ws?.close?.(); } catch {}
  cleanup();
}

process.exit(exitCode);
