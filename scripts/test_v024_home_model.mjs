#!/usr/bin/env node
/**
 * Standalone Node VM regression tests for v0.2.4 buildHomeModel.
 *
 * Usage:
 *   node scripts/test_v024_home_model.mjs [--html <path>]
 *
 * Defaults --html to web/team.html relative to repo root.
 * Zero external dependencies; extracts functions verbatim from the HTML via brace matching.
 */

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const DEFAULT_HTML = path.resolve(__dirname, '..', 'web', 'team.html');

function parseArgs(argv) {
  let htmlPath = DEFAULT_HTML;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--html') {
      const next = argv[i + 1];
      if (!next) {
        console.error('Missing value for --html');
        process.exit(2);
      }
      htmlPath = path.resolve(next);
      i += 1;
    } else if (arg.startsWith('--html=')) {
      htmlPath = path.resolve(arg.slice('--html='.length));
    } else {
      console.error(`Unknown argument: ${arg}`);
      process.exit(2);
    }
  }
  return { htmlPath };
}

function findMatchingDelimiter(src, openIdx, openCh, closeCh) {
  let depth = 0;
  let braceDepth = 0;
  let inSingle = false;
  let inDouble = false;
  let inTemplate = false;
  let inLineComment = false;
  let inBlockComment = false;
  const templateExprStack = [];

  const isRegexAllowedBefore = idx => {
    let j = idx - 1;
    while (j >= 0 && /\s/.test(src[j])) j -= 1;
    if (j < 0) return true;
    const prev = src[j];
    if ('(,=:[!&|?{};~+-*%^<>'.includes(prev)) return true;
    const wordMatch = /[a-zA-Z0-9_$]+$/.exec(src.slice(Math.max(0, j - 16), j + 1));
    if (wordMatch && /^(?:return|throw|case|in|of|typeof|void|delete|new|else|do|yield|await)$/.test(wordMatch[0])) {
      return true;
    }
    return false;
  };

  for (let i = openIdx; i < src.length; i += 1) {
    const ch = src[i];
    const next = src[i + 1];

    if (inLineComment) {
      if (ch === '\n') inLineComment = false;
      continue;
    }
    if (inBlockComment) {
      if (ch === '*' && next === '/') {
        inBlockComment = false;
        i += 1;
      }
      continue;
    }
    if (inSingle) {
      if (ch === '\\') { i += 1; continue; }
      if (ch === "'") inSingle = false;
      continue;
    }
    if (inDouble) {
      if (ch === '\\') { i += 1; continue; }
      if (ch === '"') inDouble = false;
      continue;
    }
    if (inTemplate) {
      if (ch === '\\') { i += 1; continue; }
      if (ch === '`') { inTemplate = false; continue; }
      if (ch === '$' && next === '{') {
        templateExprStack.push(braceDepth);
        inTemplate = false;
        i += 1;
        continue;
      }
      continue;
    }

    if (ch === '/' && next === '/') { inLineComment = true; i += 1; continue; }
    if (ch === '/' && next === '*') { inBlockComment = true; i += 1; continue; }
    if (ch === '/' && isRegexAllowedBefore(i)) {
      let inClass = false;
      i += 1;
      while (i < src.length) {
        const rc = src[i];
        if (rc === '\\') { i += 2; continue; }
        if (rc === '[') inClass = true;
        else if (rc === ']') inClass = false;
        else if (rc === '/' && !inClass) break;
        else if (rc === '\n') break;
        i += 1;
      }
      while (i + 1 < src.length && /[a-z]/i.test(src[i + 1])) i += 1;
      continue;
    }
    if (ch === "'") { inSingle = true; continue; }
    if (ch === '"') { inDouble = true; continue; }
    if (ch === '`') { inTemplate = true; continue; }

    if (ch === '}' && templateExprStack.length > 0 && braceDepth === templateExprStack[templateExprStack.length - 1]) {
      templateExprStack.pop();
      inTemplate = true;
      continue;
    }
    if (ch === '{') braceDepth += 1;
    else if (ch === '}') braceDepth -= 1;

    if (ch === openCh) depth += 1;
    else if (ch === closeCh) {
      depth -= 1;
      if (depth === 0) return i;
    }
  }
  throw new Error(`Unmatched delimiter ${openCh}${closeCh} at ${openIdx}`);
}

function findMatchingBrace(src, openIdx) {
  return findMatchingDelimiter(src, openIdx, '{', '}');
}

function extractFunction(src, name) {
  const re = new RegExp(`(?:^|\\n)[ \\t]*(function\\s+${name}\\s*\\()`);
  const match = re.exec(src);
  if (!match) throw new Error(`Function not found: ${name}`);
  const start = match.index + match[0].indexOf('function');
  const openParen = src.indexOf('(', start);
  const closeParen = findMatchingDelimiter(src, openParen, '(', ')');
  const openBrace = src.indexOf('{', closeParen + 1);
  if (openBrace < 0) throw new Error(`Opening brace not found for: ${name}`);
  const endBrace = findMatchingBrace(src, openBrace);
  return src.slice(start, endBrace + 1);
}

function extractHomeModelBlock(html) {
  const startMarker = 'const HOME_DAY_MS =';
  const startIdx = html.indexOf(startMarker);
  if (startIdx < 0) throw new Error(`Could not find ${startMarker}`);

  const endMarker = 'globalThis.hmAssigneeLabel = hmAssigneeLabel;';
  let endIdx = html.indexOf(endMarker, startIdx);
  if (endIdx >= 0) {
    const closeBrace = html.indexOf('}', endIdx);
    endIdx = closeBrace >= 0 ? closeBrace + 1 : endIdx + endMarker.length;
  } else {
    const fnIdx = html.indexOf('function buildHomeModel(', startIdx);
    if (fnIdx < 0) throw new Error('Could not find buildHomeModel');
    const openBrace = html.indexOf('{', fnIdx);
    endIdx = findMatchingBrace(html, openBrace) + 1;
  }

  const block = html.slice(startIdx, endIdx);
  const idleConstMatch = html.match(/(?:^|\n)\s*const\s+HM_INLINE_EMPTY_IDLE_MS\s*=\s*[^;]+;/);
  const idleConst = idleConstMatch ? idleConstMatch[0].trim() : '';
  const draftFn = extractFunction(html, 'hasUnsavedReplyDraft');
  const holdsFn = extractFunction(html, 'userHoldsUi');
  return { block, idleConst, draftFn, holdsFn };
}

function createMockDocument(elements = []) {
  return {
    body: {},
    activeElement: null,
    querySelectorAll(selector) {
      const tokens = String(selector || '')
        .split(',')
        .map(s => s.trim())
        .filter(Boolean);
      return elements.filter(el => tokens.some(tok => {
        if (tok.startsWith('#')) return el.id === tok.slice(1);
        if (tok.startsWith('.')) return (el.classes || []).includes(tok.slice(1));
        return false;
      }));
    },
  };
}

function loadVm(html) {
  const { block, idleConst, draftFn, holdsFn } = extractHomeModelBlock(html);
  const ctxObj = {
    console,
    Date,
    Math,
    Number,
    String,
    Boolean,
    Array,
    Object,
    Set,
    Map,
    RegExp,
    JSON,
    Infinity,
    NaN,
    isFinite,
    isNaN,
    state: {},
    window: { getSelection: () => null },
    document: createMockDocument([]),
  };
  ctxObj.globalThis = ctxObj;
  const ctx = vm.createContext(ctxObj);
  vm.runInContext(
    `${block}\n${idleConst}\n${holdsFn}\n${draftFn}\nglobalThis.userHoldsUi = userHoldsUi;\nglobalThis.hasUnsavedReplyDraft = hasUnsavedReplyDraft;`,
    ctx,
    { filename: 'extracted-home-model.js' }
  );
  return { ctx, draftFn, holdsFn };
}

const HOUR_MS = 3600000;
const DAY_MS = 86400000;
const NOW = Date.parse('2026-12-29T10:00:00+09:00');

function createDuet2Fixture() {
  return {
    now: NOW,
    projects: [
      { project_id: 'proj-shop', name: '쇼핑몰 앱' },
      { project_id: 'proj-admin', name: '관리자 도구' },
    ],
    areas: [
      { area_id: 'web', name: 'web' },
      { area_id: 'api', name: 'api' },
      { area_id: 'mkt', name: '마케팅' },
    ],
    people: [
      { person_id: 'owner', display_name: '대표', status: 'active' },
      { person_id: 'p-minji', display_name: '민지', status: 'active', invited_by_name: '대표' },
    ],
    devices: [
      {
        host_id: 'dev-a1b2c3d4e5f6',
        display_name: 'dev-a1b2c3d4e5f6',
        presence: 'online',
        last_seen_at: NOW - 20_000,
        members: [
          { peer_id: 'codex', display_name: 'codex' },
          { peer_id: 'p-minji', display_name: '민지', person_id: 'p-minji' },
        ],
      },
      {
        host_id: 'mac-office',
        display_name: 'Mac 사무실',
        presence: 'slow',
        last_seen_at: NOW - 4 * 60_000,
        members: [
          { peer_id: 'claude', display_name: 'claude' },
        ],
      },
      {
        host_id: 'win-legacy',
        display_name: 'Windows 작업 PC',
        presence: 'silent',
        last_seen_at: NOW - 45 * 60_000,
        members: [
          { peer_id: 'gemini', display_name: 'gemini' },
        ],
      },
    ],
    milestones: [
      {
        milestone_id: 'ms-checkout',
        project_id: 'proj-shop',
        title: '결제 개편',
        status: 'active',
        start_at: NOW - 7 * DAY_MS,
        due_at: Date.parse('2026-12-28T23:59:00+09:00'),
        bottlenecks: [
          { task_id: 't-nonblock', status: 'running', title: '문서 정리', waiting_task_ids: ['x1', 'x2', 'x3'] },
          { task_id: 't-pg-key', status: 'blocked', title: 'PG 키 발급', waiting_task_ids: ['t-pay-e2e', 't-receipt'] },
        ],
      },
      {
        milestone_id: 'ms-search',
        project_id: 'proj-shop',
        title: '검색 개선',
        status: 'at_risk',
        start_at: NOW - 3 * DAY_MS,
        due_at: Date.parse('2026-12-31T18:00:00+09:00'),
        bottlenecks: [
          { task_id: 't-ignore-ok', status: 'verified', title: '캐시 점검', waiting_task_ids: ['a', 'b', 'c'] },
          { task_id: 't-pg-key', status: 'blocked', title: 'PG 키 발급', waiting_task_ids: ['t-pay-e2e', 't-receipt'] },
        ],
      },
      {
        milestone_id: 'ms-launch-pr',
        project_id: 'proj-shop',
        title: '출시 홍보',
        status: 'planned',
        start_at: NOW + 3 * DAY_MS,
        due_at: NOW + 10 * DAY_MS,
      },
      {
        milestone_id: 'ms-empty',
        project_id: 'proj-shop',
        title: '보조 목표',
        status: 'active',
      },
      {
        milestone_id: 'ms-admin-v1',
        project_id: 'proj-admin',
        title: '정산 대시보드',
        status: 'active',
        start_at: NOW - 5 * DAY_MS,
        due_at: Date.parse('2026-12-30T18:00:00+09:00'),
      },
    ],
    tasks: [
      {
        task_id: 't-pay-done',
        project_id: 'proj-shop',
        milestone_id: 'ms-checkout',
        area_id: 'api',
        title: '결제 API 정리',
        status: 'done',
        assignee_id: 'claude',
        updated_at: NOW - 2 * DAY_MS,
      },
      {
        task_id: 't-pg-key',
        project_id: 'proj-shop',
        milestone_id: 'ms-checkout',
        area_id: 'web',
        title: 'PG 키 발급',
        status: 'blocked',
        assignee_kind: 'human',
        assignee_person_id: 'p-minji',
        block_reason: '사업자 서류 승인 대기',
        updated_at: NOW - 6 * HOUR_MS,
      },
      {
        task_id: 't-pay-e2e',
        project_id: 'proj-shop',
        milestone_id: 'ms-checkout',
        area_id: 'web',
        title: '결제 UI 연동',
        status: 'running',
        assignee_id: 'codex',
        depends_on: ['t-pg-key'],
        updated_at: NOW - 30_000,
      },
      {
        task_id: 't-receipt',
        project_id: 'proj-shop',
        milestone_id: 'ms-checkout',
        area_id: 'web',
        title: '영수증 화면 점검',
        status: 'running',
        assignee_kind: 'human',
        assignee_person_id: 'p-minji',
        updated_at: NOW - 1 * HOUR_MS,
      },
      {
        task_id: 't-search-verifying',
        project_id: 'proj-shop',
        milestone_id: 'ms-search',
        area_id: 'api',
        title: '검색어 자동완성',
        status: 'verifying',
        assignee_id: 'claude',
        updated_at: NOW - 2 * HOUR_MS,
      },
      {
        task_id: 't-gemini-stuck',
        project_id: 'proj-shop',
        milestone_id: 'ms-search',
        area_id: 'api',
        title: '인덱스 리빌드',
        status: 'running',
        assignee_id: 'gemini',
        device_presence: 'silent',
        device_silent_minutes: 45,
        updated_at: NOW - 45 * 60_000,
      },
      // Ready unassigned in 쇼핑몰 앱 (#1)
      {
        task_id: 't-shop-ready-1',
        project_id: 'proj-shop',
        milestone_id: 'ms-search',
        area_id: 'web',
        title: '필터 배지 정렬',
        status: 'queued',
        depends_on: ['t-pay-done'],
        start_at: NOW - HOUR_MS,
      },
      // Ready unassigned in 쇼핑몰 앱 (#2)
      {
        task_id: 't-shop-ready-2',
        project_id: 'proj-shop',
        milestone_id: 'ms-search',
        area_id: 'api',
        title: '검색 로그 수집',
        status: 'requeued',
      },
      // NOT ready: future start_at (출시 홍보 +3d)
      {
        task_id: 't-shop-future',
        project_id: 'proj-shop',
        milestone_id: 'ms-launch-pr',
        area_id: 'mkt',
        title: '출시 배너 배포',
        status: 'queued',
        start_at: NOW + 3 * DAY_MS,
      },
      // NOT ready: unfinished dep
      {
        task_id: 't-shop-dep-wait',
        project_id: 'proj-shop',
        milestone_id: 'ms-checkout',
        area_id: 'web',
        title: '후속 정산 테스트',
        status: 'queued',
        depends_on: ['t-pg-key'],
      },
      // Excluded: cancelled & unapproved proposals
      {
        task_id: 't-shop-cancelled',
        project_id: 'proj-shop',
        milestone_id: 'ms-checkout',
        area_id: 'web',
        title: '취소된 구버전 작업',
        status: 'cancelled',
      },
      {
        task_id: 't-shop-proposal-1',
        project_id: 'proj-shop',
        milestone_id: 'ms-checkout',
        area_id: 'web',
        title: '제안 중인 할인 배너',
        status: 'queued',
        proposed_by_person_id: 'p-minji',
        approved_at: null,
      },
      {
        task_id: 't-shop-proposal-2',
        project_id: 'proj-shop',
        milestone_id: 'ms-search',
        area_id: 'web',
        title: '승인 대기 추천 카드',
        status: 'queued',
        proposal_status: 'pending',
      },
      // Ready unassigned in second project 관리자 도구 (#3 in 모든 프로젝트)
      {
        task_id: 't-admin-ready-1',
        project_id: 'proj-admin',
        milestone_id: 'ms-admin-v1',
        area_id: 'api',
        title: 'CSV 내보내기 점검',
        status: 'queued',
      },
      {
        task_id: 't-admin-done',
        project_id: 'proj-admin',
        milestone_id: 'ms-admin-v1',
        area_id: 'api',
        title: '권한 체크 추가',
        status: 'done',
      },
    ],
    inbox: [],
    flow: null,
  };
}

function clone(v) {
  return JSON.parse(JSON.stringify(v));
}

function run() {
  const { htmlPath } = parseArgs(process.argv.slice(2));
  const html = fs.readFileSync(htmlPath, 'utf8');
  const { ctx, draftFn, holdsFn } = loadVm(html);
  const { buildHomeModel, deriveParticipantStatus, hmDueCalendarMeta, userHoldsUi, hasUnsavedReplyDraft } = ctx;

  let passed = 0;
  function test(name, fn) {
    fn();
    passed += 1;
    console.log(`PASS ${name}`);
  }

  // 1. All 7 status sentence rules + Rule 3+4 combined + null-safety
  test('status rule 1: late milestone with unverified remaining tasks', () => {
    const m = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      projects: [{ project_id: 'p1', name: '쇼핑몰 앱' }],
      milestones: [{ milestone_id: 'm1', project_id: 'p1', title: '결제', due_at: Date.parse('2026-12-28T23:59:00+09:00') }],
      tasks: [{ task_id: 't1', project_id: 'p1', milestone_id: 'm1', status: 'running' }],
    });
    assert.equal(m.status.rule, 1);
    assert.equal(m.status.tone, 'danger');
    assert.match(m.status.headline, /결제 목표가 1일 늦었어요/);
  });

  test('status rule 2: at_risk milestone prioritizes status=blocked bottleneck', () => {
    const m = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      projects: [{ project_id: 'p1', name: '쇼핑몰 앱' }],
      milestones: [{
        milestone_id: 'm1',
        project_id: 'p1',
        title: '검색',
        status: 'at_risk',
        due_at: Date.parse('2026-12-31T18:00:00+09:00'),
        total_count: 4,
        done_count: 1,
        bottlenecks: [
          { task_id: 'b-run', status: 'running', title: '문서 작업', waiting_task_ids: ['1', '2', '3', '4'] },
          { task_id: 'b-blk', status: 'blocked', title: '권한 승인', waiting_task_ids: ['t2', 't3'] },
        ],
      }],
      tasks: [{ task_id: 't1', project_id: 'p1', milestone_id: 'm1', status: 'running' }],
    });
    assert.equal(m.status.rule, 2);
    assert.equal(m.status.tone, 'warn');
    assert.match(m.status.headline, /검색 목표가 늦어질 수 있어요/);
    assert.match(m.status.subtext, /권한 승인 할일부터 풀면 2개가 움직여요/);
    assert.doesNotMatch(m.status.subtext, /문서 작업/);
  });

  test('status rule 3: stalled tasks (blocked + silent agent)', () => {
    const m = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      projects: [{ project_id: 'p1', name: '쇼핑몰 앱' }],
      milestones: [{ milestone_id: 'm1', project_id: 'p1', title: '결제', due_at: NOW + 5 * DAY_MS }],
      tasks: [
        { task_id: 't1', project_id: 'p1', milestone_id: 'm1', status: 'blocked' },
        { task_id: 't2', project_id: 'p1', milestone_id: 'm1', status: 'running', assignee_id: 'gemini', device_presence: 'silent' },
      ],
    });
    assert.equal(m.status.rule, 3);
    assert.equal(m.status.tone, 'warn');
    assert.equal(m.status.headline, '멈춘 할일이 2개 있어요');
    assert.equal(m.status.subtext, '막힘 1개 · 신호 없음 1개');
  });

  test('status rule 3+4 combined: stalled task plus late verified-only milestone', () => {
    const m = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      projects: [{ project_id: 'p1', name: '쇼핑몰 앱' }],
      milestones: [
        { milestone_id: 'm-late-v', project_id: 'p1', title: '약관 정리', due_at: Date.parse('2026-12-27T18:00:00+09:00') },
      ],
      tasks: [
        { task_id: 't-v', project_id: 'p1', milestone_id: 'm-late-v', status: 'verified' },
        { task_id: 't-blk', project_id: 'p1', status: 'blocked' },
      ],
    });
    assert.equal(m.status.rule, 3);
    assert.equal(m.status.tone, 'warn');
    assert.match(m.status.headline, /멈춘 할일이 1개 있어요\. 약관 정리 목표는 확인만 하면 끝나요\./);
    assert.equal(m.status.milestoneId, 'm-late-v');
  });

  test('status rule 4: late milestone with all remaining tasks verified', () => {
    const m = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      projects: [{ project_id: 'p1', name: '쇼핑몰 앱' }],
      milestones: [{ milestone_id: 'm1', project_id: 'p1', title: '약관 정리', due_at: Date.parse('2026-12-28T23:59:00+09:00') }],
      tasks: [{ task_id: 't1', project_id: 'p1', milestone_id: 'm1', status: 'verified' }],
    });
    assert.equal(m.status.rule, 4);
    assert.equal(m.status.tone, 'info');
    assert.equal(m.status.headline, '약관 정리 목표는 확인만 하면 끝나요');
  });

  test('status rule 5: no movement for 7 days when flow.last7.done=0 and liveWorking=0', () => {
    const m = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      projects: [{ project_id: 'p1', name: '쇼핑몰 앱' }],
      milestones: [{ milestone_id: 'm1', project_id: 'p1', title: '결제', due_at: NOW + 5 * DAY_MS }],
      tasks: [{ task_id: 't1', project_id: 'p1', milestone_id: 'm1', status: 'queued' }],
      flow: { days: [{ date: '2026-12-29', total: 1, done: 0 }], last7: { done: 0, created: 1 } },
    });
    assert.equal(m.status.rule, 5);
    assert.equal(m.status.tone, 'muted');
    assert.equal(m.status.headline, '7일째 움직임이 없어요');
  });

  test('status rule 5: newly created project avoids 7-day idle warning across timestamp formats and scopes', () => {
    const flowZero = { days: [{ date: '2026-12-29', total: 1, done: 0 }], last7: { done: 0, created: 1 } };

    // ISO created_at within 7 days
    const iso = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      projects: [{ project_id: 'p1', name: '신규 앱', created_at: new Date(NOW - 2 * 60 * 60 * 1000).toISOString() }],
      milestones: [{ milestone_id: 'm1', project_id: 'p1', title: '초기 설정', due_at: NOW + 5 * DAY_MS }],
      tasks: [{ task_id: 't1', project_id: 'p1', milestone_id: 'm1', status: 'queued' }],
      flow: flowZero,
    });
    assert.equal(iso.status.rule, 5);
    assert.equal(iso.status.headline, '아직 시작한 할일이 없어요');

    // Unix epoch seconds created_at within 7 days
    const sec = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      projects: [{ project_id: 'p1', name: '신규 앱', created_at: Math.floor((NOW - 2 * DAY_MS) / 1000) }],
      milestones: [{ milestone_id: 'm1', project_id: 'p1', title: '초기 설정', due_at: NOW + 5 * DAY_MS }],
      tasks: [{ task_id: 't1', project_id: 'p1', milestone_id: 'm1', status: 'queued' }],
      flow: flowZero,
    });
    assert.equal(sec.status.rule, 5);
    assert.equal(sec.status.headline, '아직 시작한 할일이 없어요');

    // Missing project created_at, but task was created recently
    const taskAge = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      projects: [{ project_id: 'p1', name: '신규 앱' }],
      milestones: [{ milestone_id: 'm1', project_id: 'p1', title: '초기 설정', due_at: NOW + 5 * DAY_MS }],
      tasks: [{ task_id: 't1', project_id: 'p1', milestone_id: 'm1', status: 'queued', created_at: NOW - 60 * 60 * 1000 }],
      flow: flowZero,
    });
    assert.equal(taskAge.status.rule, 5);
    assert.equal(taskAge.status.headline, '아직 시작한 할일이 없어요');

    // All-projects scope where only the new project has remaining tasks
    const allScope = buildHomeModel({
      now: NOW,
      projectId: '',
      projects: [
        { project_id: 'p-old', name: '이전 앱', created_at: NOW - 30 * DAY_MS },
        { project_id: 'p-new', name: '신규 앱', created_at: NOW - 3 * 60 * 60 * 1000 },
      ],
      milestones: [{ milestone_id: 'm1', project_id: 'p-new', title: '초기 설정', due_at: NOW + 5 * DAY_MS }],
      tasks: [
        { task_id: 't-old', project_id: 'p-old', status: 'done', created_at: NOW - 25 * DAY_MS },
        { task_id: 't-new', project_id: 'p-new', milestone_id: 'm1', status: 'queued', created_at: NOW - 2 * 60 * 60 * 1000 },
      ],
      flow: flowZero,
    });
    assert.equal(allScope.status.rule, 5);
    assert.equal(allScope.status.headline, '아직 시작한 할일이 없어요');
  });

  test('status rule 6: all tasks done', () => {
    const m = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      projects: [{ project_id: 'p1', name: '쇼핑몰 앱' }],
      milestones: [{ milestone_id: 'm1', project_id: 'p1', title: '결제', due_at: NOW + 5 * DAY_MS }],
      tasks: [{ task_id: 't1', project_id: 'p1', milestone_id: 'm1', status: 'done' }],
    });
    assert.equal(m.status.rule, 6);
    assert.equal(m.status.tone, 'ok');
    assert.equal(m.status.headline, '할일을 모두 끝냈어요');
  });

  test('status rule 7: on-track vs pre-start only', () => {
    const active = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      projects: [{ project_id: 'p1', name: '쇼핑몰 앱' }],
      milestones: [{ milestone_id: 'm1', project_id: 'p1', title: '결제', start_at: NOW - DAY_MS, due_at: NOW + 3 * DAY_MS }],
      tasks: [{ task_id: 't1', project_id: 'p1', milestone_id: 'm1', status: 'running' }],
    });
    assert.equal(active.status.rule, 7);
    assert.equal(active.status.tone, 'ok');
    assert.equal(active.status.headline, '순조로워요');

    const planned = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      projects: [{ project_id: 'p1', name: '쇼핑몰 앱' }],
      milestones: [{ milestone_id: 'm1', project_id: 'p1', title: '출시 홍보', start_at: NOW + 3 * DAY_MS, due_at: NOW + 9 * DAY_MS }],
      tasks: [{ task_id: 't1', project_id: 'p1', milestone_id: 'm1', status: 'queued' }],
    });
    assert.equal(planned.status.rule, 7);
    assert.equal(planned.status.tone, 'muted');
    assert.equal(planned.status.headline, '시작 전 목표가 있어요');
  });

  test('null-safety: missing data emits no fake 0 or 정상', () => {
    const m = buildHomeModel({
      now: NOW,
      tasks: null,
      milestones: null,
      devices: null,
      inbox: null,
      flow: null,
    });
    assert.equal(m.hasData, false);
    assert.equal(m.status.rule, 'unknown');
    assert.equal(m.status.headline, '상태 집계 없음');
    assert.doesNotMatch(`${m.status.headline} ${m.status.subtext}`, /정상|순조로/);
    for (const kpi of m.kpis) {
      assert.equal(kpi.display, '—', `KPI ${kpi.key} must display —`);
      assert.equal(kpi.sub, '집계 없음', `KPI ${kpi.key} sub must be 집계 없음`);
      assert.notEqual(kpi.value, 0, `KPI ${kpi.key} must not invent 0`);
    }

    const empty = buildHomeModel({ now: NOW, tasks: [], milestones: [], devices: [], inbox: [], flow: null });
    assert.equal(empty.status.rule, 'empty');
    assert.doesNotMatch(`${empty.status.headline} ${empty.status.subtext}`, /정상|순조로/);
    assert.equal(empty.kpiMap.pct, null);
  });

  // 2. Duet2 exact 쇼핑몰 앱 & 모든 프로젝트 fixture + 1->2->3 transitions
  test('Duet2 쇼핑몰 앱 fixture: rules, 5-seg bar, overlap, unassignedReady=2, dedup, raw host hidden', () => {
    const fx = createDuet2Fixture();
    const m = buildHomeModel({ ...fx, projectId: 'proj-shop' });

    assert.equal(m.status.rule, 1);
    assert.match(m.status.headline, /^결제 개편 목표가 1일 늦었어요$/);
    assert.equal(m.flow, null);
    assert.equal(m.unassignedReadyCount, 2);

    // 5-segment sum invariant + 0-task milestone
    for (const ms of m.milestones) {
      const s = ms.segments;
      assert.equal(s.done + s.active + s.verify + s.blocked + s.todo, ms.total);
    }
    const emptyMs = m.milestones.find(ms => ms.milestoneId === 'ms-empty');
    assert.ok(emptyMs);
    assert.equal(emptyMs.isEmpty, true);
    assert.equal(emptyMs.pct, null);
    assert.match(emptyMs.summaryAria, /할일 없음/);

    // Overlap: codex and 민지 both running in web
    const webOverlap = m.possibleOverlaps.find(o => o.areaId === 'web');
    assert.ok(webOverlap);
    assert.equal(webOverlap.summary, 'codex와 민지, web');

    // Participant dedup (민지 appears once as human, never 신호 없음) & raw device IDs hidden
    const minjiRows = m.participants.filter(p => p.name === '민지');
    assert.equal(minjiRows.length, 1);
    assert.equal(minjiRows[0].kind, 'human');
    assert.notEqual(minjiRows[0].statusLabel, '신호 없음');
    for (const p of m.participants) {
      assert.doesNotMatch(p.computer, /dev-a1b2c3d4e5f6/);
    }

    // Sum invariant: sum(workingCounts) === participants.length
    const wcSum = Object.values(m.workingCounts).reduce((a, b) => a + b, 0);
    assert.equal(wcSum, m.participants.length);
    assert.equal(m.kpiMap.workingTotal, m.participants.length);
    assert.equal(m.kpiMap.workingActive, m.workingCounts['일하는 중']);
  });

  test('Duet2 모든 프로젝트 fixture: overview prefix and unassignedReady=3', () => {
    const fx = createDuet2Fixture();
    const m = buildHomeModel({ ...fx, projectId: '' });
    assert.equal(m.status.rule, 1);
    assert.match(m.status.headline, /^쇼핑몰 앱: 결제 개편 목표가 1일 늦었어요$/);
    assert.equal(m.unassignedReadyCount, 3);
  });

  test('Duet2 state transitions: 1 -> 2 -> 3', () => {
    const fx = createDuet2Fixture();
    // Step 1
    const s1 = buildHomeModel({ ...fx, projectId: 'proj-shop' });
    assert.equal(s1.status.rule, 1);

    // Step 2: fix ms-checkout due date to future -> ms-search (at_risk) becomes Rule 2
    const fx2 = clone(fx);
    fx2.milestones.find(ms => ms.milestone_id === 'ms-checkout').due_at = NOW + 5 * DAY_MS;
    const s2 = buildHomeModel({ ...fx2, projectId: 'proj-shop' });
    assert.equal(s2.status.rule, 2);
    assert.match(s2.status.headline, /^검색 개선 목표가 늦어질 수 있어요$/);
    assert.match(s2.status.subtext, /PG 키 발급 할일부터 풀면 2개가 움직여요/);

    // Step 3: clear at_risk on ms-search while blocked/stuck tasks remain -> Rule 3
    const fx3 = clone(fx2);
    fx3.milestones.find(ms => ms.milestone_id === 'ms-search').status = 'active';
    const s3 = buildHomeModel({ ...fx3, projectId: 'proj-shop' });
    assert.equal(s3.status.rule, 3);
    assert.equal(s3.status.headline, '멈춘 할일이 2개 있어요');
    assert.equal(s3.status.subtext, '막힘 1개 · 신호 없음 1개');
  });

  // 3. Calendar-date due_at
  test('hmDueCalendarMeta: 오늘까지예요 / 오늘 마감이 지났어요 / 1일 지남', () => {
    const todayFuture = hmDueCalendarMeta(Date.parse('2026-12-29T18:00:00+09:00'), NOW);
    assert.equal(todayFuture.isLate, false);
    assert.equal(todayFuture.isTodayPast, false);
    assert.equal(todayFuture.dueLabel, '오늘까지예요');
    assert.equal(todayFuture.dueBadge, '오늘');

    const todayPast = hmDueCalendarMeta(Date.parse('2026-12-29T09:00:00+09:00'), NOW);
    assert.equal(todayPast.isLate, true);
    assert.equal(todayPast.isTodayPast, true);
    assert.equal(todayPast.dueLabel, '오늘 마감이 지났어요');
    assert.equal(todayPast.dueBadge, '오늘 지남');

    // Only ~10h earlier, still previous calendar day -> 1일 지남
    const yesterday = hmDueCalendarMeta(Date.parse('2026-12-28T23:59:00+09:00'), NOW);
    assert.equal(yesterday.isLate, true);
    assert.equal(yesterday.daysOverdue, 1);
    assert.equal(yesterday.dueBadge, '1일 지남');
    assert.equal(yesterday.dueLabel, '1일 늦었어요');

    // Server stale health=late on today-future due date must NOT show late
    const notLateModel = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      milestones: [{
        milestone_id: 'm1',
        project_id: 'p1',
        title: '오늘 목표',
        health: 'late',
        due_at: Date.parse('2026-12-29T18:00:00+09:00'),
      }],
      tasks: [{ task_id: 't1', project_id: 'p1', milestone_id: 'm1', status: 'running' }],
    });
    assert.equal(notLateModel.kpiMap.lateMilestones, 0);
  });

  // 4. "마감하기" strictly for PR-less verified (!pr_number), "확인하기" for pr_number or member_check
  test('inbox action guard: 마감하기 only for PR-less non-member_check verified', () => {
    const m = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      milestones: [],
      tasks: [
        { task_id: 't-plain', project_id: 'p1', title: '일반 검증', status: 'verified', updated_at: NOW - 10_000 },
        { task_id: 't-pr', project_id: 'p1', title: 'PR 검증', status: 'verified', pr_number: 182, updated_at: NOW - 20_000 },
        { task_id: 't-mc', project_id: 'p1', title: '멤버 확인', status: 'verified', member_check: true, updated_at: NOW - 30_000 },
        { task_id: 't-vk', project_id: 'p1', title: '멤버 검증 종류', status: 'verified', verify_kind: 'member_check', updated_at: NOW - 40_000 },
        { task_id: 't-inb-pr', project_id: 'p1', title: '인박스 PR', status: 'verified', updated_at: NOW - 50_000 },
        { task_id: 't-inb-ok', project_id: 'p1', title: '인박스 마감 가능', status: 'verified', updated_at: NOW - 60_000 },
      ],
      inbox: [
        { id: 'i1', kind: 'merge_pr', project_id: 'p1', task_id: 't-inb-pr', pr_number: 180, created_at: NOW - 50_000 },
        { id: 'i2', kind: 'member_check', project_id: 'p1', task_id: 't-mc', created_at: NOW - 30_000 },
        { id: 'i3', kind: 'unattributed_check', project_id: 'p1', task_id: 't-inb-ok', created_at: NOW - 60_000 },
      ],
    });
    const labelsFor = tid => Array.from((m.inboxItems.find(x => x.targetId === tid)?.actions || []), a => a.label);

    assert.deepEqual(labelsFor('t-plain'), ['마감하기', '확인하기']);
    assert.deepEqual(labelsFor('t-inb-ok'), ['마감하기', '확인하기']);
    assert.deepEqual(labelsFor('t-pr'), ['확인하기']);
    assert.deepEqual(labelsFor('t-mc'), ['확인하기']);
    assert.deepEqual(labelsFor('t-vk'), ['확인하기']);
    assert.deepEqual(labelsFor('t-inb-pr'), ['확인하기']);
  });

  // 5. deriveParticipantStatus 5-state priority
  test('deriveParticipantStatus: exact 5-state priority & human never 신호 없음', () => {
    // 1. Silent device beats running/blocked/verifying
    assert.equal(
      deriveParticipantStatus({ kind: 'agent', presence: 'silent' }, [{ status: 'running' }, { status: 'blocked' }]).statusLabel,
      '신호 없음'
    );
    // Stuck task beats running for agent
    assert.equal(
      deriveParticipantStatus({ kind: 'agent', presence: 'online' }, [{ status: 'running', _stuck: true }]).statusLabel,
      '신호 없음'
    );
    // Human NEVER gets 신호 없음
    assert.equal(
      deriveParticipantStatus({ kind: 'human', presence: 'silent', deviceSilent: true }, [{ status: 'running', maybe_stuck: true }]).statusLabel,
      '일하는 중'
    );
    // 2. accepted/running beats blocked/verifying
    assert.equal(
      deriveParticipantStatus({ kind: 'agent', presence: 'online' }, [{ status: 'accepted' }, { status: 'blocked' }, { status: 'verifying' }]).statusLabel,
      '일하는 중'
    );
    // 3. blocked beats verifying/verified/queued
    assert.equal(
      deriveParticipantStatus({ kind: 'agent', presence: 'online' }, [{ status: 'blocked' }, { status: 'verified' }, { status: 'queued' }]).statusLabel,
      '막힘'
    );
    // 4. verifying/verified beats queued
    assert.equal(
      deriveParticipantStatus({ kind: 'agent', presence: 'online' }, [{ status: 'verified' }, { status: 'queued' }]).statusLabel,
      '검증 기다림'
    );
    // 5. Only queued or empty -> 쉬는 중
    assert.equal(
      deriveParticipantStatus({ kind: 'agent', presence: 'online' }, [{ status: 'queued' }]).statusLabel,
      '쉬는 중'
    );
    assert.equal(
      deriveParticipantStatus({ kind: 'agent', presence: 'online' }, []).statusLabel,
      '쉬는 중'
    );
  });

  // 6. hasUnsavedReplyDraft (+ optional .hm-inline-slot / .hm-inline-inp refresh guard)
  test('hasUnsavedReplyDraft: reply draft guard and optional hm-inline-slot guard', () => {
    ctx.document = createMockDocument([{ id: 'roomMsgInput', value: '   ', hidden: false }]);
    assert.equal(hasUnsavedReplyDraft(), false);

    ctx.document = createMockDocument([{ id: 'roomMsgInput', value: '임시 답글', hidden: false }]);
    assert.equal(hasUnsavedReplyDraft(), true);

    ctx.document = createMockDocument([{ id: 'roomMsgInput', value: '숨겨진 답글', hidden: true }]);
    assert.equal(hasUnsavedReplyDraft(), false);

    const hasInlineGuard = /hm-inline-(?:slot|inp)/.test(draftFn);
    if (hasInlineGuard) {
      const makeInlineSlot = ({ mode = 'reassign', innerHTML = '<div>다시 맡기기</div>', textContent = '다시 맡기기', lastTouchedAt, inputs = [] } = {}) => {
        const dataset = { mode };
        if (lastTouchedAt !== undefined) dataset.lastTouchedAt = String(lastTouchedAt);
        const slot = {
          classes: ['hm-inline-slot'],
          hidden: false,
          dataset,
          innerHTML,
          textContent,
          children: innerHTML ? [{}] : [],
          querySelector(sel) {
            if (sel && (sel.includes('.hm-inline-inp') || sel.includes('input') || sel.includes('textarea'))) {
              return inputs[0] || null;
            }
            return null;
          },
          querySelectorAll(sel) {
            if (sel && (sel.includes('.hm-inline-inp') || sel.includes('input') || sel.includes('textarea'))) {
              return inputs;
            }
            return [];
          },
          getAttribute(name) {
            if (name === 'data-last-touched-at') return dataset.lastTouchedAt ?? null;
            if (name === 'data-mode') return dataset.mode ?? null;
            return null;
          },
          setAttribute(name, val) {
            if (name === 'data-last-touched-at') dataset.lastTouchedAt = String(val);
            if (name === 'data-mode') dataset.mode = String(val);
          },
          removeAttribute(name) {
            if (name === 'data-last-touched-at') delete dataset.lastTouchedAt;
            if (name === 'data-mode') delete dataset.mode;
          },
          closest() {
            return null;
          },
        };
        for (const inp of inputs) {
          inp.closest = sel => (sel === '[hidden]' ? (slot.hidden ? slot : null) : null);
        }
        return slot;
      };

      const openSlot = makeInlineSlot({ mode: 'unblock', innerHTML: '<input class="hm-inline-inp">', textContent: '막힘 풀기' });
      const inp = {
        classes: ['hm-inline-inp'],
        hidden: false,
        value: '풀어 주는 이유',
        closest: sel => (sel === '[hidden]' ? (openSlot.hidden ? openSlot : null) : null),
      };
      ctx.document = createMockDocument([openSlot, inp]);
      assert.equal(hasUnsavedReplyDraft(), true, 'open .hm-inline-slot / .hm-inline-inp must block refresh');

      openSlot.hidden = true;
      assert.equal(hasUnsavedReplyDraft(), false, 'hidden .hm-inline-slot must not block refresh');

      const hasIdleTtl = /lastTouchedAt|last-touched-at/.test(draftFn);
      if (hasIdleTtl) {
        const realNow = Date.now;
        const fixedNow = NOW;
        Date.now = () => fixedNow;
        try {
          // Case 1a: Empty .hm-inline-slot idle for 1 min (60_000 ms) -> stays open, refresh deferred
          const activeEmptySlot = makeInlineSlot({
            mode: 'reassign',
            innerHTML: '<div>다시 맡기기 확인</div>',
            textContent: '다시 맡기기 확인',
            lastTouchedAt: fixedNow - 60_000,
            inputs: [],
          });
          ctx.document = createMockDocument([activeEmptySlot]);
          assert.equal(hasUnsavedReplyDraft(), true, 'empty .hm-inline-slot at 1m idle must still block refresh');
          assert.equal(activeEmptySlot.hidden, false, 'empty .hm-inline-slot at 1m idle must stay open');

          // Case 1b: Empty .hm-inline-slot idle > 2 min (120_001 ms) -> auto-closed, refresh resumes
          const staleEmptySlot = makeInlineSlot({
            mode: 'reassign',
            innerHTML: '<div>다시 맡기기 확인</div>',
            textContent: '다시 맡기기 확인',
            lastTouchedAt: fixedNow - 120_001,
            inputs: [],
          });
          ctx.document = createMockDocument([staleEmptySlot]);
          assert.equal(hasUnsavedReplyDraft(), false, 'empty .hm-inline-slot past 2m idle must auto-close and resume refresh');
          assert.equal(staleEmptySlot.hidden, true, 'stale empty .hm-inline-slot must be hidden after auto-close');
          assert.equal(String(staleEmptySlot.innerHTML || '').trim(), '', 'stale empty .hm-inline-slot innerHTML must be cleared');
          assert.equal(String(staleEmptySlot.dataset.mode || '').trim(), '', 'stale empty .hm-inline-slot mode must be cleared');

          // Case 1c: Whitespace-only .hm-inline-inp past 2 min idle -> also auto-closed, refresh resumes
          const blankInp = { classes: ['hm-inline-inp'], hidden: false, value: '   ' };
          const staleBlankSlot = makeInlineSlot({
            mode: 'unblock',
            innerHTML: '<input class="hm-inline-inp" value="   ">',
            textContent: '막힘 풀기',
            lastTouchedAt: fixedNow - 120_001,
            inputs: [blankInp],
          });
          ctx.document = createMockDocument([staleBlankSlot, blankInp]);
          assert.equal(hasUnsavedReplyDraft(), false, 'whitespace-only .hm-inline-slot past 2m idle must auto-close and resume refresh');
          assert.equal(staleBlankSlot.hidden, true, 'stale whitespace-only .hm-inline-slot must be hidden after auto-close');

          // Case 2: Non-empty .hm-inline-inp even at 30 min idle -> stays open, text intact, blocks refresh
          const draftInp = { classes: ['hm-inline-inp'], hidden: false, value: '재할당 사유 작성 중' };
          const staleDraftSlot = makeInlineSlot({
            mode: 'unblock',
            innerHTML: '<input class="hm-inline-inp" value="재할당 사유 작성 중">',
            textContent: '막힘 풀기',
            lastTouchedAt: fixedNow - 30 * 60_000,
            inputs: [draftInp],
          });
          ctx.document = createMockDocument([staleDraftSlot, draftInp]);
          assert.equal(hasUnsavedReplyDraft(), true, 'non-empty .hm-inline-inp must block refresh even after 30m idle');
          assert.equal(staleDraftSlot.hidden, false, 'non-empty .hm-inline-slot must stay open even after 30m idle');
          assert.equal(draftInp.value, '재할당 사유 작성 중', 'non-empty .hm-inline-inp text must stay intact');
          console.log('PASS hm-inline-slot idle-TTL checks (1m hold, >2m empty auto-close, 30m draft preserved)');
        } finally {
          Date.now = realNow;
        }
      } else {
        console.log('SKIP hm-inline-slot idle-TTL (lastTouchedAt) guard not present in target hasUnsavedReplyDraft');
      }
    } else {
      console.log('SKIP hm-inline-slot / hm-inline-inp guard not present in target hasUnsavedReplyDraft');
    }
  });

  // 7. userHoldsUi focused empty .hm-inline-inp idle release + draft preservation
  test('userHoldsUi: focused empty .hm-inline-inp releases hold after 2m idle while preserving drafts', () => {
    const hasFocusIdleGuard = /hm-inline-inp/.test(holdsFn) && /lastTouchedAt|last-touched-at/.test(holdsFn);
    if (!hasFocusIdleGuard) {
      console.log('SKIP userHoldsUi focused empty .hm-inline-inp idle guard not present in target');
      return;
    }
    const realNow = Date.now;
    const fixedNow = NOW;
    Date.now = () => fixedNow;
    try {
      const makeFocusedSlot = ({ lastTouchedAt, value = '' }) => {
        const dataset = { mode: 'unblock', lastTouchedAt: String(lastTouchedAt) };
        const inp = {
          tagName: 'INPUT',
          classes: ['hm-inline-inp'],
          classList: { contains: cls => cls === 'hm-inline-inp' },
          matches: sel => sel === '.hm-inline-inp',
          hidden: false,
          value,
        };
        const slot = {
          classes: ['hm-inline-slot'],
          hidden: false,
          dataset,
          innerHTML: `<input class="hm-inline-inp" value="${value}">`,
          textContent: '막힘 풀기',
          children: [inp],
          getAttribute: name => (name === 'data-last-touched-at' ? dataset.lastTouchedAt ?? null : name === 'data-mode' ? dataset.mode ?? null : null),
          setAttribute: (name, val) => {
            if (name === 'data-last-touched-at') dataset.lastTouchedAt = String(val);
            if (name === 'data-mode') dataset.mode = String(val);
          },
          removeAttribute: name => {
            if (name === 'data-last-touched-at') delete dataset.lastTouchedAt;
            if (name === 'data-mode') delete dataset.mode;
          },
          closest: () => null,
        };
        inp.closest = sel => (sel === '.hm-inline-slot' ? slot : sel === '[hidden]' ? (slot.hidden ? slot : null) : null);
        return { slot, inp };
      };

      // Case A: Focused empty .hm-inline-inp idle 1m -> userHoldsUi() stays true
      const active = makeFocusedSlot({ lastTouchedAt: fixedNow - 60_000, value: '' });
      ctx.document = createMockDocument([active.slot, active.inp]);
      ctx.document.activeElement = active.inp;
      assert.equal(userHoldsUi(), true, 'focused empty .hm-inline-inp at 1m idle must hold UI');

      // Case B: Focused empty .hm-inline-inp idle >2m -> userHoldsUi() returns false, hasUnsavedReplyDraft() auto-closes & returns false
      const stale = makeFocusedSlot({ lastTouchedAt: fixedNow - 120_001, value: '' });
      ctx.document = createMockDocument([stale.slot, stale.inp]);
      ctx.document.activeElement = stale.inp;
      assert.equal(userHoldsUi(), false, 'focused empty .hm-inline-inp past 2m idle must release UI hold');
      assert.equal(hasUnsavedReplyDraft(), false, 'hasUnsavedReplyDraft must auto-close stale empty slot and return false');
      assert.equal(stale.slot.hidden, true, 'stale empty slot must be hidden after auto-close');
      assert.equal(String(stale.slot.innerHTML || '').trim(), '', 'stale empty slot innerHTML must be cleared');
      assert.equal(String(stale.slot.dataset.mode || '').trim(), '', 'stale empty slot mode must be cleared');

      // Case C: Focused non-empty .hm-inline-inp idle 30m -> both userHoldsUi() and hasUnsavedReplyDraft() stay true, text intact
      const draft = makeFocusedSlot({ lastTouchedAt: fixedNow - 30 * 60_000, value: '재할당 사유 작성 중' });
      ctx.document = createMockDocument([draft.slot, draft.inp]);
      ctx.document.activeElement = draft.inp;
      assert.equal(userHoldsUi(), true, 'focused non-empty .hm-inline-inp must hold UI even after 30m idle');
      assert.equal(hasUnsavedReplyDraft(), true, 'focused non-empty .hm-inline-inp must block refresh even after 30m idle');
      assert.equal(draft.slot.hidden, false, 'focused non-empty slot must stay open even after 30m idle');
      assert.equal(draft.inp.value, '재할당 사유 작성 중', 'focused non-empty input text must stay intact');
    } finally {
      Date.now = realNow;
    }
  });

  // 8. 확인할 일 중복 표시 정리: link_unconfirmed가 있는 할일은 검증 기다림 행 생략
  test('link_unconfirmed deduplicates waiting_verify row for the same task', () => {
    const m = buildHomeModel({
      now: NOW,
      projectId: 'p1',
      milestones: [],
      tasks: [
        {
          task_id: 't-link-pending',
          project_id: 'p1',
          title: '증거 연결 대기 할일',
          status: 'verifying',
          updated_at: NOW - 10_000,
        },
        {
          task_id: 't-verify-only',
          project_id: 'p1',
          title: '일반 검증 기다림 할일',
          status: 'verifying',
          updated_at: NOW - 20_000,
        },
      ],
      inbox: [
        {
          id: 'ib-link-1',
          kind: 'link_unconfirmed',
          project_id: 'p1',
          task_id: 't-link-pending',
          ref_id: 't-link-pending',
          title: '통과가 왔는데 이 할일의 것인지 확실하지 않아요',
          created_at: NOW - 15_000,
          meta: {
            task_id: 't-link-pending',
            task_title: '증거 연결 대기 할일',
            evidence_id: 'ev-101',
            reporter_host_id: 'mac-dev',
            target_head: 'abcdef1234567890',
            fork_id: 'fork-abc',
          },
        },
        {
          id: 'ib-check-dup',
          kind: 'check_task',
          project_id: 'p1',
          task_id: 't-link-pending',
          ref_id: 't-link-pending',
          title: '검증 기다림: 증거 연결 대기 할일',
          created_at: NOW - 16_000,
        },
      ],
    });

    const linkPendingRows = m.inboxItems.filter(it => it.targetId === 't-link-pending');
    assert.equal(linkPendingRows.length, 1, 'task with link_unconfirmed must emit only 1 row');
    assert.equal(linkPendingRows[0].category, 'link_unconfirmed');
    assert.equal(linkPendingRows[0].kindLabel, '연결 확인');
    assert.deepEqual(
      Array.from(linkPendingRows[0].actions, a => a.label),
      ['이 할일의 통과가 맞아요', '아니에요']
    );

    const verifyOnlyRows = m.inboxItems.filter(it => it.targetId === 't-verify-only');
    assert.equal(verifyOnlyRows.length, 1, 'verifying task without link_unconfirmed must still emit 1 row');
    assert.equal(verifyOnlyRows[0].category, 'waiting_verify');
    assert.equal(verifyOnlyRows[0].kindLabel, '검증 기다림');

    assert.equal(m.inboxItems.length, 2);
    assert.equal(m.topInbox.length, 2);
    assert.equal(m.kpiMap.inboxCount, 2);
    assert.equal(m.kpis.find(k => k.key === 'inbox').display, '2');
  });

  console.log(`ALL_V024_HOME_MODEL_TESTS_PASS (${passed} checks, html=${htmlPath})`);
}

run();
